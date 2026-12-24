use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::channel::oneshot;
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    IntoElement, KeyBinding, ParentElement, Pixels, Point, Role, SharedString, Styled,
    Subscription, Task, Window, actions, div, prelude::*, px,
};
use rustle_core::format;
use rustle_core::i18n::{Language, Text};
use rustle_core::metrics::{font_size, font_weight, size, spacing};
use rustle_core::path_style;
use rustle_core::platform::Platform;
use rustle_core::secret::{Secret, SecretProblem};
use rustle_remote::{
    Auth, ConfigHost, Field, Host, HostUid, Problem, identity_problem, parse_port,
};
use rustle_ui::button::{Button, ButtonSize, ButtonVariant, IconButton};
use rustle_ui::field::{Field as LabeledField, FieldMessage};
use rustle_ui::icon::Icon;
use rustle_ui::input::{InputEvent, TextInput};
use rustle_ui::list::Segmented;
use rustle_ui::overlay::ToastKind;
use rustle_ui::picker::{PathField, Picker};
use rustle_ui::state::{ToHsla, UiExt};
use rustle_ui::switch::Switch;

use super::Workspace;
use super::hosts::{Busy, HostChange, HostConfirm};
use super::job_form::{form_label, message_line};
use crate::keymap::submit_key;
use crate::platform::{PLATFORM, agent_is_running, choose_file, home_dir, key_readers};
use crate::recorder::now_ms;
use crate::remote::center::{HostCenter, SecretChange, new_host_uid};
use crate::remote::plan::local_user;

const FORM_CONTEXT: &str = "HostForm";
const MAX_TAB_HOPS: usize = 512;
const AUTHS: [Auth; 3] = [Auth::Agent, Auth::Key, Auth::Password];
const PORT_WIDTH: f32 = 88.0;
const KEY_LOOK_DELAY: Duration = Duration::from_millis(300);

actions!(
    hosts,
    [SaveHost, CancelHost, NextHostField, PreviousHostField]
);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum HostSeed {
    New,
    Edit(Host),
    Duplicate(Host),
    Config(ConfigHost),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Name,
    Address,
    User,
    Port,
    Identity,
    Secret,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum KeyTrouble {
    Missing,
    Exposed(String),
}

#[derive(Default)]
struct KeyCheck {
    path: Option<String>,
    trouble: Option<KeyTrouble>,
    look: Option<Task<()>>,
}

impl KeyCheck {
    /// Forgets what was found when the form names another key.
    ///
    /// # Arguments
    /// * `path` - The full path the form names now, if any.
    ///
    /// # Returns
    /// True when that key was not looked at yet.
    fn moves_to(&mut self, path: Option<String>) -> bool {
        let moved = self.path != path;
        if moved {
            *self = Self {
                path,
                ..Self::default()
            };
        }
        moved
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Touched {
    pub(super) tried: bool,
    pub(super) name: bool,
    pub(super) address: bool,
    pub(super) identity: bool,
}

impl Touched {
    /// Tells whether a problem shows yet: empty-field errors wait for an edit or a save attempt.
    ///
    /// # Arguments
    /// * `problem` - The problem.
    ///
    /// # Returns
    /// True when the form shows it.
    pub(super) fn shows(&self, problem: Problem) -> bool {
        self.tried
            || match problem {
                Problem::NameEmpty => self.name,
                Problem::AddressEmpty => self.address,
                Problem::IdentityEmpty => self.identity,
                _ => true,
            }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Typed<'a> {
    pub(super) name: &'a str,
    pub(super) address: &'a str,
    pub(super) user: &'a str,
    pub(super) port: &'a str,
    pub(super) identity: &'a str,
}

/// Picks the host a form starts from.
///
/// # Arguments
/// * `seed` - New, edit, duplicate or a copy of a config entry.
/// * `fresh` - The id for a new or copied host.
/// * `language` - Names the copy.
///
/// # Returns
/// The host being edited (if any), whether it is a copy, and the starting host.
pub(super) fn seed_host(
    seed: HostSeed,
    fresh: HostUid,
    language: Language,
) -> (Option<HostUid>, bool, Host) {
    match seed {
        HostSeed::New => (None, false, Host::new(fresh, "", "", 0)),
        HostSeed::Config(entry) => (None, false, entry.to_host(PLATFORM, fresh, 0)),
        HostSeed::Edit(host) => (Some(host.uid), false, host),
        HostSeed::Duplicate(mut host) => {
            host.uid = fresh;
            host.name = format::host_copy(language, &host.name);
            host.created_ms = 0;
            host.updated_ms = 0;
            (None, true, host)
        }
    }
}

/// Builds the host the form describes.
///
/// # Arguments
/// * `base` - The starting host, for its id and times.
/// * `typed` - The field texts.
/// * `auth` - The chosen method.
/// * `jump` - The chosen jump host.
/// * `save_output` - The switch.
///
/// # Returns
/// The host; a port that is not a number becomes 0, which the host reports as invalid.
pub(super) fn draft_host(
    base: &Host,
    typed: Typed<'_>,
    auth: Auth,
    jump: Option<HostUid>,
    save_output: bool,
) -> Host {
    let mut host = base.clone();
    host.name = typed.name.trim().to_string();
    host.address = typed.address.trim().to_string();
    host.user = typed.user.trim().to_string();
    host.port = parse_port(typed.port.trim()).unwrap_or(Some(0));
    host.auth = auth;
    host.identity = match auth {
        Auth::Key => typed.identity.trim().to_string(),
        Auth::Agent | Auth::Password => String::new(),
    };
    host.jump = jump;
    host.save_output = save_output;
    host
}

/// Tells whether the stored secret no longer fits the host.
///
/// # Arguments
/// * `draft` - The host as edited.
/// * `before` - The saved host, when editing.
///
/// # Returns
/// True when the method or the key file changed.
pub(super) fn secret_is_stale(draft: &Host, before: Option<&Host>) -> bool {
    before.is_none_or(|before| !draft.keeps_secret_of(before))
}

/// Decides what saving does to the host's Keychain item.
///
/// # Arguments
/// * `draft` - The host as edited.
/// * `before` - The saved host, when editing.
/// * `stored` - Whether a secret is stored for it.
/// * `typed` - The secret field's text.
/// * `remove` - Whether "Remove" was chosen.
///
/// # Returns
/// Keep, set or remove.
///
/// # Errors
/// Returns the problem of a typed secret that cannot be stored.
pub(super) fn secret_change(
    draft: &Host,
    before: Option<&Host>,
    stored: bool,
    typed: &str,
    remove: bool,
) -> Result<SecretChange, SecretProblem> {
    if draft.secret_kind().is_some() && !typed.is_empty() {
        return Secret::from_text(typed).map(SecretChange::Set);
    }
    if stored && (remove || secret_is_stale(draft, before)) {
        Ok(SecretChange::Remove)
    } else {
        Ok(SecretChange::Keep)
    }
}

/// Picks the note shown about the host's saved secret.
///
/// # Arguments
/// * `draft` - The host as edited.
/// * `before` - The saved host, when editing.
/// * `stored` - Whether a secret is stored for it.
/// * `typed` - Whether something is typed in the secret field.
/// * `remove` - Whether "Remove" was chosen.
/// * `copy` - Whether the form edits a duplicate.
///
/// # Returns
/// The note, or `None`.
pub(super) fn secret_note(
    draft: &Host,
    before: Option<&Host>,
    stored: bool,
    typed: bool,
    remove: bool,
    copy: bool,
) -> Option<Text> {
    if copy && draft.secret_kind().is_some() {
        return Some(Text::CopyHasNoSecret);
    }
    if !stored || (typed && draft.secret_kind().is_some()) {
        return None;
    }
    if secret_is_stale(draft, before) {
        Some(Text::SecretStale)
    } else if remove {
        Some(Text::SecretWillBeRemoved)
    } else {
        None
    }
}

/// Writes a path under the home folder with `~`.
///
/// # Arguments
/// * `path` - An absolute path.
/// * `home` - The home folder.
///
/// # Returns
/// The path, shortened when it is inside the home folder.
pub(super) fn collapse_home(path: &Path, home: &str) -> String {
    path_style::shorten_home(PLATFORM, &path.to_string_lossy(), home)
}

fn home() -> String {
    home_dir().to_string_lossy().into_owned()
}

/// # Arguments
/// * `home` - The home folder.
///
/// # Returns
/// `~/.ssh` when it is a folder, the home folder otherwise.
fn key_folder(home: &Path) -> PathBuf {
    let ssh = home.join(".ssh");
    if ssh.is_dir() {
        ssh
    } else {
        home.to_path_buf()
    }
}

/// Looks at the key file a form names, unless its path names a computer, which each letter typed would call.
///
/// # Arguments
/// * `platform` - Whose path it is.
/// * `key` - The file's full path. A slow drive makes this wait.
///
/// # Returns
/// Why ssh would not use it, `None` when it would.
fn look_at_key(platform: Platform, key: &str) -> Option<KeyTrouble> {
    let elsewhere = platform == Platform::Windows
        && key.starts_with(|character| path_style::is_separator(platform, character));
    if elsewhere {
        return None;
    }
    let key = Path::new(key);
    if !key.exists() {
        return Some(KeyTrouble::Missing);
    }
    let readers = key_readers(key);
    (!readers.is_empty()).then(|| KeyTrouble::Exposed(readers.join(", ")))
}

/// Looks at a key away from the window's thread once its path rests, because a network drive may not answer.
///
/// # Arguments
/// * `key` - The file's full path.
/// * `cx` - The view's context.
///
/// # Returns
/// The work, which tells the form what it found; dropping it gives up.
fn look_later(key: String, cx: &Context<Workspace>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(KEY_LOOK_DELAY).await;
        let found = cx
            .background_executor()
            .spawn(async move { look_at_key(PLATFORM, &key) })
            .await;
        this.update(cx, |this, cx| {
            if let Some(form) = this.hosts.form.as_mut() {
                form.key.trouble = found;
                cx.notify();
            }
        })
        .ok();
    })
}

/// Renders a message of the form that screen readers find by its text.
///
/// # Arguments
/// * `id` - Names the element.
/// * `message` - The message.
/// * `cx` - Application context.
///
/// # Returns
/// The line.
fn spoken_line(id: &'static str, message: FieldMessage, cx: &App) -> AnyElement {
    let (role, text) = match &message {
        FieldMessage::Error(text) => (Role::Alert, text.clone()),
        FieldMessage::Hint(text) => (Role::Status, text.clone()),
    };
    div()
        .id(id)
        .role(role)
        .aria_label(text)
        .children(message_line(Some(message), cx))
        .into_any_element()
}

fn source_label(source: Source) -> Text {
    match source {
        Source::Name => Text::Name,
        Source::Address => Text::HostAddress,
        Source::User => Text::HostUser,
        Source::Port => Text::HostPort,
        Source::Identity => Text::IdentityFile,
        Source::Secret => Text::AuthPassword,
    }
}

fn secret_label(auth: Auth) -> Text {
    match auth {
        Auth::Key => Text::Passphrase,
        Auth::Agent | Auth::Password => Text::AuthPassword,
    }
}

fn auth_label(auth: Auth) -> Text {
    match auth {
        Auth::Agent => Text::AuthAgent,
        Auth::Key => Text::AuthKey,
        Auth::Password => Text::AuthPassword,
    }
}

pub(super) struct HostForm {
    focus: FocusHandle,
    editing: Option<HostUid>,
    copy: bool,
    base: Host,
    initial: Host,
    name: Entity<TextInput>,
    address: Entity<TextInput>,
    user: Entity<TextInput>,
    port: Entity<TextInput>,
    identity: Entity<TextInput>,
    secret: Entity<TextInput>,
    auth: Auth,
    jump: Option<HostUid>,
    save_output: bool,
    remove_secret: bool,
    key: KeyCheck,
    agent_off: bool,
    touched: Touched,
    _subscriptions: Vec<Subscription>,
}

impl HostForm {
    /// Returns the host being edited.
    ///
    /// # Returns
    /// Its id, or `None` for a new host or a copy.
    pub(super) fn editing(&self) -> Option<HostUid> {
        self.editing
    }

    /// Returns the focus handle of the name field.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The handle.
    pub(super) fn name_focus(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }

    /// Returns the chosen jump host.
    ///
    /// # Returns
    /// Its id, or `None`.
    pub(super) fn jump(&self) -> Option<HostUid> {
        self.jump
    }

    /// Builds the host the form describes.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The draft host.
    pub(super) fn draft(&self, cx: &App) -> Host {
        let typed = Typed {
            name: self.name.read(cx).text(),
            address: self.address.read(cx).text(),
            user: self.user.read(cx).text(),
            port: self.port.read(cx).text(),
            identity: self.identity.read(cx).text(),
        };
        draft_host(&self.base, typed, self.auth, self.jump, self.save_output)
    }

    fn before(&self) -> Option<&Host> {
        self.editing.map(|_| &self.base)
    }

    fn stored(&self, cx: &App) -> bool {
        self.editing.is_some_and(|uid| HostCenter::stored(cx, &uid))
    }

    fn typed_secret<'a>(&self, cx: &'a App) -> &'a str {
        self.secret.read(cx).text()
    }

    fn dirty(&self, cx: &App) -> bool {
        self.draft(cx) != self.initial || !self.typed_secret(cx).is_empty() || self.remove_secret
    }
}

/// Gives the host form's keys.
///
/// # Arguments
/// * `platform` - The system.
///
/// # Returns
/// The bindings.
pub fn bindings(platform: Platform) -> Vec<KeyBinding> {
    vec![
        KeyBinding::new(submit_key(platform), SaveHost, Some(FORM_CONTEXT)),
        KeyBinding::new("escape", CancelHost, Some(FORM_CONTEXT)),
        KeyBinding::new("tab", NextHostField, Some(FORM_CONTEXT)),
        KeyBinding::new("shift-tab", PreviousHostField, Some(FORM_CONTEXT)),
    ]
}

fn host_input(
    placeholder: SharedString,
    value: &str,
    source: Source,
    cx: &mut Context<Workspace>,
) -> (Entity<TextInput>, Subscription) {
    let name = cx.tr(source_label(source));
    let input = cx.new(|cx| {
        let input = TextInput::new(placeholder, cx);
        let mut input = match source {
            Source::Secret => input.masked(),
            Source::Identity => input.mono(),
            Source::Name | Source::Address | Source::User | Source::Port => input,
        };
        input.set_text(value, cx);
        input.set_name(name, cx);
        input
    });
    let subscription = cx.subscribe(
        &input,
        move |this: &mut Workspace, _, _: &InputEvent, cx| this.host_input_changed(source, cx),
    );
    (input, subscription)
}

impl Workspace {
    /// Opens the host form in place of the list.
    ///
    /// # Arguments
    /// * `seed` - New, edit or duplicate.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn open_host_form(
        &mut self,
        seed: HostSeed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fresh = match &seed {
            HostSeed::Edit(host) => Some(host.uid),
            HostSeed::New | HostSeed::Duplicate(_) | HostSeed::Config(_) => new_host_uid(),
        };
        let Some(fresh) = fresh else {
            let message = cx.tr(Text::HostSaveFailed);
            self.toasts
                .update(cx, |toasts, cx| toasts.push(ToastKind::Error, message, cx));
            return;
        };
        let (editing, copy, base) = seed_host(seed, fresh, cx.language());
        let port = base.port.map(|port| port.to_string()).unwrap_or_default();
        let local_user = local_user(PLATFORM);
        let (name, on_name) = host_input(
            cx.tr(Text::HostNamePlaceholder).into(),
            &base.name,
            Source::Name,
            cx,
        );
        let (address, on_address) = host_input(
            cx.tr(Text::HostAddressPlaceholder).into(),
            &base.address,
            Source::Address,
            cx,
        );
        let (user, on_user) = host_input(local_user.into(), &base.user, Source::User, cx);
        user.update(cx, |user, cx| user.set_name(cx.tr(Text::HostUser), cx));
        let (port, on_port) = host_input("22".into(), &port, Source::Port, cx);
        let (identity, on_identity) = host_input(
            cx.tr(Text::IdentityPlaceholder).into(),
            &base.identity,
            Source::Identity,
            cx,
        );
        let (secret, on_secret) = host_input(
            cx.tr(Text::SecretOptionalPlaceholder).into(),
            "",
            Source::Secret,
            cx,
        );
        name.focus_handle(cx).focus(window, cx);
        let mut form = HostForm {
            focus: cx.focus_handle(),
            editing,
            copy,
            initial: base.clone(),
            auth: base.auth,
            jump: base.jump,
            save_output: base.save_output,
            base,
            name,
            address,
            user,
            port,
            identity,
            secret,
            remove_secret: false,
            key: KeyCheck::default(),
            agent_off: false,
            touched: Touched::default(),
            _subscriptions: vec![
                on_name,
                on_address,
                on_user,
                on_port,
                on_identity,
                on_secret,
            ],
        };
        form.initial = form.draft(cx);
        self.hosts.form = Some(form);
        self.hosts.failure = None;
        self.hosts.row_menu = None;
        self.refresh_host_form(cx);
        cx.notify();
    }

    fn host_input_changed(&mut self, source: Source, cx: &mut Context<Self>) {
        let Some(form) = self.hosts.form.as_mut() else {
            return;
        };
        match source {
            Source::Name => form.touched.name = true,
            Source::Address => form.touched.address = true,
            Source::Identity => form.touched.identity = true,
            Source::User | Source::Port | Source::Secret => {}
        }
        self.refresh_host_form(cx);
        cx.notify();
    }

    /// Updates error marks, the secret's name and placeholder, and what is wrong with the key file or the agent.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn refresh_host_form(&mut self, cx: &mut Context<Self>) {
        let all = HostCenter::hosts(cx);
        let Some(form) = self.hosts.form.as_mut() else {
            return;
        };
        let draft = form.draft(cx);
        let touched = form.touched;
        let shown: Vec<Problem> = draft
            .problems(PLATFORM, &all)
            .into_iter()
            .filter(|problem| touched.shows(*problem))
            .collect();
        let owns = |field: Field| shown.iter().any(|problem| problem.field() == field);
        let marks = [
            (form.name.clone(), owns(Field::Name)),
            (form.address.clone(), owns(Field::Address)),
            (form.user.clone(), owns(Field::User)),
            (form.port.clone(), owns(Field::Port)),
            (form.identity.clone(), owns(Field::Identity)),
        ];
        let stored = form.stored(cx);
        let typed = form.typed_secret(cx).to_string();
        let secret_bad = Secret::from_text(&typed).is_err() && !typed.is_empty();
        let keeps = stored && !form.remove_secret && !secret_is_stale(&draft, form.before());
        let placeholder = if keeps {
            Text::SecretSavedPlaceholder
        } else {
            Text::SecretOptionalPlaceholder
        };
        let usable =
            draft.auth == Auth::Key && identity_problem(PLATFORM, &draft.identity).is_none();
        let key = usable.then(|| draft.identity_path(PLATFORM, &home()));
        if form.key.moves_to(key.clone()) {
            form.key.look = key.map(|key| look_later(key, cx));
        }
        form.agent_off = draft.auth == Auth::Agent && !agent_is_running();
        let secret = form.secret.clone();
        for (input, invalid) in marks {
            input.update(cx, |input, cx| input.set_invalid(invalid, cx));
        }
        let placeholder = cx.tr(placeholder);
        let label = cx.tr(secret_label(draft.auth));
        secret.update(cx, |input, cx| {
            input.set_name(label, cx);
            input.set_invalid(secret_bad, cx);
            input.set_placeholder(placeholder, cx);
        });
    }

    /// Looks again at the key and the agent, which the user may have changed in another program.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    pub(super) fn recheck_host_form(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.hosts.form.as_mut() {
            form.key.look = form.key.path.clone().map(|key| look_later(key, cx));
        }
        self.refresh_host_form(cx);
        cx.notify();
    }

    fn set_host_auth(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(form) = self.hosts.form.as_mut() else {
            return;
        };
        let auth = AUTHS.get(index).copied().unwrap_or_default();
        if form.auth == auth {
            return;
        }
        form.auth = auth;
        form.remove_secret = false;
        let secret = form.secret.clone();
        secret.update(cx, |input, cx| input.set_text("", cx));
        self.refresh_host_form(cx);
        cx.notify();
    }

    fn toggle_remove_secret(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.hosts.form.as_mut() {
            form.remove_secret = !form.remove_secret;
        }
        self.refresh_host_form(cx);
        cx.notify();
    }

    /// Sets the jump host chosen in the picker's menu.
    ///
    /// # Arguments
    /// * `jump` - The chosen host, or `None`.
    /// * `cx` - The view's context.
    pub(super) fn set_host_jump(&mut self, jump: Option<HostUid>, cx: &mut Context<Self>) {
        if let Some(form) = self.hosts.form.as_mut() {
            form.jump = jump;
        }
        self.hosts.jump_menu = None;
        self.refresh_host_form(cx);
        cx.notify();
    }

    fn open_jump_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.hosts.jump_menu = Some(position);
        cx.notify();
    }

    fn set_host_save_output(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(form) = self.hosts.form.as_mut() {
            form.save_output = on;
        }
        cx.notify();
    }

    fn choose_identity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (sender, chosen) = oneshot::channel();
        choose_file(
            &key_folder(&home_dir()),
            cx.tr(Text::ChooseKeyPrompt),
            move |path| {
                let _ = sender.send(path);
            },
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(path)) = chosen.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| this.chose_identity(path, window, cx))
                .ok();
        })
        .detach();
    }

    fn chose_identity(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.hosts.form.as_mut() else {
            return;
        };
        form.touched.identity = true;
        let input = form.identity.clone();
        let text = collapse_home(&path, &home());
        input.update(cx, |input, cx| input.set_text(&text, cx));
        input.focus_handle(cx).focus(window, cx);
        self.refresh_host_form(cx);
        cx.notify();
    }

    fn save_host_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.hosts.form.as_mut() else {
            return;
        };
        form.touched.tried = true;
        self.refresh_host_form(cx);
        cx.notify();
        let Some(form) = self.hosts.form.as_ref() else {
            return;
        };
        let mut host = form.draft(cx);
        let problems = host.problems(PLATFORM, &HostCenter::hosts(cx));
        if !problems.is_empty() || self.hosts.busy != Busy::Idle {
            return;
        }
        let change = secret_change(
            &host,
            form.before(),
            form.stored(cx),
            form.typed_secret(cx),
            form.remove_secret,
        );
        let Ok(secret) = change else {
            return;
        };
        let now = now_ms();
        if form.editing.is_none() {
            host.created_ms = now;
        }
        host.updated_ms = now;
        self.apply_host_change(HostChange::Save { host, secret }, window, cx);
    }

    fn cancel_host_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dirty = self.hosts.form.as_ref().is_some_and(|form| form.dirty(cx));
        if dirty {
            self.ask_host(HostConfirm::Discard, window, cx);
        } else {
            self.close_host_form(window, cx);
        }
    }

    /// Closes the form and drops what was typed in it.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn close_host_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hosts.form = None;
        self.hosts.jump_menu = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    fn move_host_field(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scope) = self.hosts.form.as_ref().map(|form| form.focus.clone()) else {
            return;
        };
        for _ in 0..MAX_TAB_HOPS {
            if forward {
                window.focus_next(cx);
            } else {
                window.focus_prev(cx);
            }
            if scope.contains_focused(window, cx) {
                return;
            }
        }
    }

    fn render_secret_field(&self, form: &HostForm, draft: &Host, cx: &Context<Self>) -> AnyElement {
        let language = cx.language();
        let typed = form.typed_secret(cx);
        let stored = form.stored(cx);
        let stale = secret_is_stale(draft, form.before());
        let label = secret_label(draft.auth);
        let note = secret_note(
            draft,
            form.before(),
            stored,
            !typed.is_empty(),
            form.remove_secret,
            form.copy,
        );
        let message = match Secret::from_text(typed) {
            Err(problem) if !typed.is_empty() => {
                FieldMessage::Error(problem.message(language).into())
            }
            _ => match (note, HostCenter::keychain_problem(cx)) {
                (Some(note), _) => FieldMessage::Hint(cx.tr(note).into()),
                (None, Some(problem)) => {
                    FieldMessage::Hint(problem.message(PLATFORM, language).into())
                }
                (None, None) => FieldMessage::Hint(cx.tr(Text::SecretKeychainHint).into()),
            },
        };
        let toggle = (stored && !stale && typed.is_empty()).then(|| {
            let label = if form.remove_secret {
                Text::KeepSaved
            } else {
                Text::RemoveSaved
            };
            Button::new("host-secret-remove", cx.tr(label))
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_remove_secret(cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S4))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .min_h(px(size::CONTROL_SM))
                    .child(form_label(cx.tr(label), cx))
                    .children(toggle),
            )
            .child(form.secret.clone())
            .children(message_line(Some(message), cx))
            .into_any_element()
    }

    /// Renders the host form: fields, method, secret, jump host and footer.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The form page.
    pub(super) fn render_host_form(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let banner = self.render_hosts_banner(cx);
        let Some(form) = self.hosts.form.as_ref() else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let language = cx.language();
        let all = HostCenter::hosts(cx);
        let draft = form.draft(cx);
        let problems = draft.problems(PLATFORM, &all);
        let secret_ok =
            Secret::from_text(form.typed_secret(cx)).is_ok() || form.typed_secret(cx).is_empty();
        let busy = self.hosts.busy;
        let can_save = problems.is_empty() && secret_ok && busy == Busy::Idle;
        let shown: Vec<Problem> = problems
            .into_iter()
            .filter(|problem| form.touched.shows(*problem))
            .collect();
        let message = |field: Field| {
            shown
                .iter()
                .find(|problem| problem.field() == field)
                .map(|problem| FieldMessage::Error(problem.message(language).into()))
        };
        let identity_message = message(Field::Identity).or_else(|| {
            form.key.trouble.as_ref().map(|trouble| match trouble {
                KeyTrouble::Missing => FieldMessage::Hint(cx.tr(Text::IdentityMissing).into()),
                KeyTrouble::Exposed(accounts) => {
                    FieldMessage::Error(format::key_exposed(language, accounts).into())
                }
            })
        });
        let auths = AUTHS
            .iter()
            .map(|auth| SharedString::from(cx.tr(auth_label(*auth))))
            .collect();
        let auth_index = AUTHS
            .iter()
            .position(|auth| *auth == form.auth)
            .unwrap_or(0);
        let jump_name = form
            .jump
            .and_then(|uid| all.iter().find(|host| host.uid == uid))
            .map(|host| host.name.clone());
        let jump_invalid = shown.iter().any(|problem| problem.field() == Field::Jump);
        let editing = form.editing;
        let title = if editing.is_some() {
            Text::EditHost
        } else {
            Text::NewHost
        };
        let secret_field =
            (form.auth != Auth::Agent).then(|| self.render_secret_field(form, &draft, cx));
        let agent_note = (form.auth == Auth::Agent).then(|| {
            let stored_note =
                secret_note(&draft, form.before(), form.stored(cx), false, false, false);
            let hint = if form.agent_off {
                Text::AgentOff
            } else {
                Text::AgentHint
            };
            let text = stored_note.unwrap_or(hint);
            spoken_line(
                "host-agent-note",
                FieldMessage::Hint(cx.tr(text).into()),
                cx,
            )
        });
        let save_hint = if form.save_output {
            Text::SaveOutputOnHint
        } else {
            Text::SaveOutputOffHint
        };
        let on_auth = cx.entity().downgrade();
        let waiting = busy == Busy::Keychain;
        div()
            .key_context(FORM_CONTEXT)
            .track_focus(&form.focus)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .on_action(
                cx.listener(|this, _: &SaveHost, window, cx| this.save_host_form(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CancelHost, window, cx| this.cancel_host_form(window, cx)),
            )
            .on_action(cx.listener(|this, _: &NextHostField, window, cx| {
                this.move_host_field(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PreviousHostField, window, cx| {
                this.move_host_field(false, window, cx)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::S4))
                    .h(px(size::TAB_STRIP))
                    .px(px(spacing::S8))
                    .child(
                        IconButton::new("host-form-back", Icon::ChevronLeft, cx.tr(Text::Back))
                            .size(ButtonSize::Small)
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.cancel_host_form(window, cx)
                                }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(font_size::BASE))
                            .font_weight(FontWeight(font_weight::SEMIBOLD))
                            .text_color(theme.text.primary.hsla())
                            .child(cx.tr(title)),
                    ),
            )
            .children(banner)
            .child(
                div()
                    .id("host-form")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::S12))
                    .px(px(spacing::S12))
                    .pb(px(spacing::S12))
                    .child(
                        LabeledField::new(cx.tr(Text::Name), form.name.clone())
                            .message(message(Field::Name)),
                    )
                    .child(
                        LabeledField::new(cx.tr(Text::HostAddress), form.address.clone())
                            .message(message(Field::Address)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(spacing::S8))
                            .child(
                                div().flex_1().min_w_0().child(
                                    LabeledField::new(cx.tr(Text::HostUser), form.user.clone())
                                        .message(message(Field::User)),
                                ),
                            )
                            .child(
                                div().w(px(PORT_WIDTH)).flex_none().child(
                                    LabeledField::new(cx.tr(Text::HostPort), form.port.clone())
                                        .message(message(Field::Port)),
                                ),
                            ),
                    )
                    .child(LabeledField::new(
                        cx.tr(Text::Authentication),
                        Segmented::new("host-auth", auths, auth_index)
                            .named(cx.tr(Text::Authentication))
                            .on_select(move |index, _, cx| {
                                on_auth
                                    .update(cx, |this, cx| this.set_host_auth(*index, cx))
                                    .ok();
                            }),
                    ))
                    .children(agent_note)
                    .when(form.auth == Auth::Key, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(spacing::S4))
                                .child(LabeledField::new(
                                    cx.tr(Text::IdentityFile),
                                    PathField::new(
                                        "host-identity-choose",
                                        form.identity.clone(),
                                        cx.tr(Text::ChooseFile),
                                    )
                                    .on_choose(cx.listener(
                                        |this, _, window, cx| this.choose_identity(window, cx),
                                    )),
                                ))
                                .children(identity_message.map(|message| {
                                    spoken_line("host-identity-message", message, cx)
                                })),
                        )
                    })
                    .children(secret_field)
                    .child(
                        LabeledField::new(
                            cx.tr(Text::JumpHost),
                            Picker::new(
                                "host-jump",
                                jump_name
                                    .clone()
                                    .unwrap_or_else(|| cx.tr(Text::JumpNone).to_string()),
                            )
                            .named(cx.tr(Text::JumpHost))
                            .icon(Icon::Jump)
                            .muted(jump_name.is_none())
                            .invalid(jump_invalid)
                            .on_click(cx.listener(
                                |this, event: &ClickEvent, _, cx| {
                                    this.open_jump_menu(event.position(), cx)
                                },
                            )),
                        )
                        .message(message(Field::Jump)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(spacing::S4))
                            .child(
                                Switch::new("host-save-output", form.save_output)
                                    .label(cx.tr(Text::SaveOutput))
                                    .on_toggle(cx.listener(|this, on, _, cx| {
                                        this.set_host_save_output(*on, cx)
                                    })),
                            )
                            .children(message_line(
                                Some(FieldMessage::Hint(cx.tr(save_hint).into())),
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(spacing::S8))
                    .px(px(spacing::S12))
                    .py(px(spacing::S8))
                    .border_t_1()
                    .border_color(theme.border.subtle.hsla())
                    .child(div().when_some(editing, |el, uid| {
                        el.child(
                            Button::new("host-delete", cx.tr(Text::Delete))
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::Small)
                                .icon(Icon::Trash)
                                .disabled(busy != Busy::Idle)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.ask_host(HostConfirm::Delete(uid), window, cx)
                                })),
                        )
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(spacing::S6))
                            .when(waiting, |el| {
                                el.child(
                                    div()
                                        .text_size(px(font_size::SM))
                                        .text_color(theme.text.tertiary.hsla())
                                        .child(cx.tr(Text::WaitingForKeychain)),
                                )
                            })
                            .child(
                                Button::new("host-cancel", cx.tr(Text::Cancel))
                                    .variant(ButtonVariant::Secondary)
                                    .size(ButtonSize::Small)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_host_form(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("host-save", cx.tr(Text::Save))
                                    .variant(ButtonVariant::Primary)
                                    .size(ButtonSize::Small)
                                    .disabled(!can_save)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_host_form(window, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn uid(byte: u8) -> HostUid {
        HostUid::from_bytes([byte; 16])
    }

    fn key_host() -> Host {
        let mut host = Host::new(uid(1), "Web", "web.example.com", 5);
        host.auth = Auth::Key;
        host.identity = "~/.ssh/id_ed25519".into();
        host
    }

    fn typed<'a>(name: &'a str, address: &'a str, port: &'a str, identity: &'a str) -> Typed<'a> {
        Typed {
            name,
            address,
            user: " deploy ",
            port,
            identity,
        }
    }

    #[test]
    fn a_key_that_is_not_there_is_named_and_one_on_another_computer_is_not_looked_at() {
        let nowhere = std::env::temp_dir().join("rustle-no-such-key");
        assert_eq!(
            look_at_key(PLATFORM, &nowhere.to_string_lossy()),
            Some(KeyTrouble::Missing)
        );
        assert_eq!(
            look_at_key(Platform::Windows, r"\\server.invalid\keys\id_web"),
            None
        );
    }

    #[test]
    fn a_key_is_looked_at_again_only_when_the_form_names_another() {
        let mut check = KeyCheck::default();
        assert!(!check.moves_to(None));
        assert!(check.moves_to(Some("/keys/a".into())));
        check.trouble = Some(KeyTrouble::Missing);
        assert!(!check.moves_to(Some("/keys/a".into())));
        assert_eq!(check.trouble, Some(KeyTrouble::Missing));
        assert!(check.moves_to(Some("/keys/ab".into())));
        assert_eq!(check.trouble, None);
        check.trouble = Some(KeyTrouble::Exposed("Users".into()));
        assert!(check.moves_to(None));
        assert_eq!(check.trouble, None);
    }

    #[test]
    fn the_draft_trims_fields_reads_the_port_and_drops_unused_keys() {
        let base = key_host();
        let host = draft_host(
            &base,
            typed(" Web ", " web.example.com ", " 2222 ", "~/.ssh/k"),
            Auth::Key,
            Some(uid(2)),
            true,
        );
        assert_eq!(
            (
                host.name.as_str(),
                host.address.as_str(),
                host.user.as_str()
            ),
            ("Web", "web.example.com", "deploy")
        );
        assert_eq!(host.port, Some(2222));
        assert_eq!(host.identity, "~/.ssh/k");
        assert_eq!((host.jump, host.save_output), (Some(uid(2)), true));
        assert_eq!((host.uid, host.created_ms), (base.uid, base.created_ms));
        let agent = draft_host(
            &base,
            typed("Web", "web", "", "~/.ssh/k"),
            Auth::Agent,
            None,
            false,
        );
        assert_eq!((agent.port, agent.identity.as_str()), (None, ""));
        let bad = draft_host(
            &base,
            typed("Web", "web", "ssh", ""),
            Auth::Agent,
            None,
            false,
        );
        assert_eq!(bad.port, Some(0));
        assert!(bad.field_problems(PLATFORM).contains(&Problem::PortInvalid));
    }

    #[test]
    fn empty_field_errors_wait_for_an_edit_or_a_save_attempt() {
        let quiet = Touched::default();
        for problem in [
            Problem::NameEmpty,
            Problem::AddressEmpty,
            Problem::IdentityEmpty,
        ] {
            assert!(!quiet.shows(problem));
            assert!(
                Touched {
                    tried: true,
                    ..quiet
                }
                .shows(problem)
            );
        }
        assert!(
            Touched {
                name: true,
                ..quiet
            }
            .shows(Problem::NameEmpty)
        );
        assert!(
            Touched {
                address: true,
                ..quiet
            }
            .shows(Problem::AddressEmpty)
        );
        assert!(
            Touched {
                identity: true,
                ..quiet
            }
            .shows(Problem::IdentityEmpty)
        );
        for problem in [
            Problem::PortInvalid,
            Problem::AddressDash,
            Problem::JumpSelf,
        ] {
            assert!(quiet.shows(problem));
        }
    }

    #[test]
    fn seeds_keep_an_edit_and_make_a_copy_with_a_new_id() {
        let host = key_host();
        let (editing, copy, kept) = seed_host(HostSeed::Edit(host.clone()), uid(9), Language::En);
        assert_eq!((editing, copy, kept), (Some(host.uid), false, host.clone()));
        let (editing, copy, made) =
            seed_host(HostSeed::Duplicate(host.clone()), uid(9), Language::Es);
        assert_eq!((editing, copy), (None, true));
        assert_eq!(made.uid, uid(9));
        assert_eq!(made.name, "Web (copia)");
        assert_eq!((made.created_ms, made.updated_ms), (0, 0));
        assert_eq!(
            (made.auth, made.identity.as_str()),
            (Auth::Key, "~/.ssh/id_ed25519")
        );
        let (editing, copy, fresh) = seed_host(HostSeed::New, uid(8), Language::En);
        assert_eq!(
            (editing, copy, fresh.uid, fresh.auth),
            (None, false, uid(8), Auth::Agent)
        );
        let entry = ConfigHost {
            alias: "prod".into(),
            hostname: Some("10.0.0.5".into()),
            user: Some("deploy".into()),
            port: Some("2222".into()),
            identity: Some("~/.ssh/id_prod".into()),
            jump: Some("gate".into()),
            file: std::path::PathBuf::from("/Users/someone/.ssh/config"),
            line: 3,
        };
        let (editing, copy, copied) = seed_host(HostSeed::Config(entry), uid(7), Language::En);
        assert_eq!((editing, copy), (None, false));
        assert_eq!(
            (
                copied.uid,
                copied.name.as_str(),
                copied.address.as_str(),
                copied.user.as_str(),
                copied.port,
                copied.auth,
                copied.identity.as_str(),
                copied.jump
            ),
            (
                uid(7),
                "prod",
                "prod",
                "",
                None,
                Auth::Key,
                "~/.ssh/id_prod",
                None
            )
        );
    }

    #[test]
    fn saving_keeps_sets_or_removes_the_secret() {
        let before = key_host();
        let same = before.clone();
        let set = |secret: &str| SecretChange::Set(Secret::from_text(secret).unwrap());
        assert_eq!(
            secret_change(&same, Some(&before), true, "", false),
            Ok(SecretChange::Keep)
        );
        assert_eq!(
            secret_change(&same, Some(&before), true, "pw", false),
            Ok(set("pw"))
        );
        assert_eq!(
            secret_change(&same, Some(&before), true, "", true),
            Ok(SecretChange::Remove)
        );
        assert_eq!(
            secret_change(&same, Some(&before), false, "", true),
            Ok(SecretChange::Keep)
        );
        let mut moved = before.clone();
        moved.identity = "~/.ssh/other".into();
        assert_eq!(
            secret_change(&moved, Some(&before), true, "", false),
            Ok(SecretChange::Remove)
        );
        assert_eq!(
            secret_change(&moved, Some(&before), true, "new", false),
            Ok(set("new"))
        );
        let mut agent = before.clone();
        agent.auth = Auth::Agent;
        agent.identity.clear();
        assert_eq!(
            secret_change(&agent, Some(&before), true, "pw", false),
            Ok(SecretChange::Remove)
        );
        assert_eq!(
            secret_change(&agent, Some(&before), false, "pw", false),
            Ok(SecretChange::Keep)
        );
        let mut password = before.clone();
        password.auth = Auth::Password;
        assert_eq!(
            secret_change(&password, Some(&before), true, "", false),
            Ok(SecretChange::Remove)
        );
        assert_eq!(
            secret_change(&password, None, false, "", false),
            Ok(SecretChange::Keep)
        );
        assert_eq!(
            secret_change(&password, None, false, "pw", false),
            Ok(set("pw"))
        );
        let long = "x".repeat(4097);
        assert_eq!(
            secret_change(&password, None, false, &long, false),
            Err(SecretProblem::TooLong)
        );
    }

    #[test]
    fn notes_say_what_happens_to_the_saved_secret() {
        let before = key_host();
        let same = before.clone();
        assert_eq!(
            secret_note(&same, Some(&before), true, false, false, false),
            None
        );
        assert_eq!(
            secret_note(&same, Some(&before), true, false, true, false),
            Some(Text::SecretWillBeRemoved)
        );
        assert_eq!(
            secret_note(&same, Some(&before), true, true, true, false),
            None
        );
        let mut moved = before.clone();
        moved.identity = "~/.ssh/other".into();
        assert_eq!(
            secret_note(&moved, Some(&before), true, false, false, false),
            Some(Text::SecretStale)
        );
        assert_eq!(
            secret_note(&moved, Some(&before), false, false, false, false),
            None
        );
        let mut agent = before.clone();
        agent.auth = Auth::Agent;
        assert_eq!(
            secret_note(&agent, Some(&before), true, false, false, false),
            Some(Text::SecretStale)
        );
        assert_eq!(
            secret_note(&same, None, false, false, false, true),
            Some(Text::CopyHasNoSecret)
        );
        assert_eq!(secret_note(&agent, None, false, false, false, true), None);
    }

    #[test]
    fn chosen_paths_under_home_use_a_tilde() {
        let home = "/Users/someone";
        assert_eq!(
            collapse_home(Path::new("/Users/someone/.ssh/id_ed25519"), home),
            "~/.ssh/id_ed25519"
        );
        assert_eq!(
            collapse_home(Path::new("/Users/someonex/k"), home),
            "/Users/someonex/k"
        );
        assert_eq!(
            collapse_home(Path::new("/Volumes/keys/k"), home),
            "/Volumes/keys/k"
        );
        assert_eq!(collapse_home(Path::new("/k"), ""), "/k");
    }

    #[test]
    fn the_key_chooser_opens_in_dot_ssh_or_else_home() {
        let home = std::env::temp_dir().join(format!("rustle-key-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        assert_eq!(key_folder(&home), home);
        std::fs::write(home.join(".ssh"), "not a folder").unwrap();
        assert_eq!(key_folder(&home), home);
        std::fs::remove_file(home.join(".ssh")).unwrap();
        std::fs::create_dir(home.join(".ssh")).unwrap();
        assert_eq!(key_folder(&home), home.join(".ssh"));
        std::fs::remove_dir_all(&home).unwrap();
    }
}
