use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, IntoElement, ParentElement, Pixels, Point,
    Styled, Window, div, prelude::*, px,
};
use rustle_alias::{
    Alias, AliasFs, AliasShell, POLICY_COMMAND, RC_LINE, RcShell, RcState, RcStatus, Refusal,
    ScriptPolicy, StartupError, StartupFs, WindowsAliases, loader_line, offer_rc, policy_question,
    set_rc, set_startup,
};
use rustle_core::format;
use rustle_core::i18n::{Language, Text, text};
use rustle_core::metrics::{font_size, radius, size, spacing, terminal_font};
use rustle_core::platform::Platform;
use rustle_pty::{Capture, capture};
use rustle_store::FileAliasFs;
use rustle_ui::button::{Button, ButtonSize, ButtonVariant};
use rustle_ui::icon::Icon;
use rustle_ui::layout::ScrollArea;
use rustle_ui::overlay::{Modal, ToastKind};
use rustle_ui::state::{ToHsla, UiExt};
use rustle_ui::switch::Switch;

use super::Workspace;
use crate::aliases::{
    AliasBook, RcEntry, bash_login, profile_id, read_rc, read_startup, refusal_text, user_zdotdir,
};
use crate::platform::{PLATFORM, app_dirs, home_dir, session_environment, shells, startup_folders};
use crate::terminal::display_path;

const POLICY_TIMEOUT: Duration = Duration::from_secs(10);
const POLICY_LIMIT: usize = 4096;
const RC_FRAME: f32 = 240.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RcDialog {
    choices: Vec<bool>,
    errors: Vec<(PathBuf, String)>,
    applying: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct RcPanel {
    entries: Vec<RcEntry>,
    policies: Option<Vec<(RcShell, ScriptPolicy)>>,
    dialog: Option<RcDialog>,
}

impl RcPanel {
    /// Replaces the startup files' states with a fresh read.
    ///
    /// # Arguments
    /// * `entries` - The files and their states.
    pub(super) fn set_entries(&mut self, entries: Vec<RcEntry>) {
        self.entries = entries;
    }

    /// Returns the startup files as last read.
    ///
    /// # Returns
    /// The entries, zsh first.
    pub(super) fn entries(&self) -> &[RcEntry] {
        &self.entries
    }

    /// Tells which policy keeps a shell from running its profile.
    ///
    /// # Arguments
    /// * `shell` - The shell.
    ///
    /// # Returns
    /// The policy, or `None` when there is none or the shell has not told.
    fn blocked(&self, shell: RcShell) -> Option<ScriptPolicy> {
        self.policies
            .iter()
            .flatten()
            .find(|(asked, policy)| *asked == shell && *policy != ScriptPolicy::Allowed)
            .map(|(_, policy)| *policy)
    }

    /// Tells whether a file can be switched: not one that Rustle or a policy leaves without the line.
    ///
    /// # Arguments
    /// * `entry` - The file.
    ///
    /// # Returns
    /// True when the line can go in or out.
    fn switchable(&self, entry: &RcEntry) -> bool {
        match entry.state() {
            Some(RcState::Installed) => true,
            Some(RcState::Absent | RcState::Missing) => self.blocked(entry.target.shell).is_none(),
            Some(RcState::Manual | RcState::Refused(_)) | None => false,
        }
    }

    /// Tells whether setting up could change anything.
    ///
    /// # Returns
    /// True unless every file is left alone; one that could not be read still counts, to show why.
    pub(super) fn can_change(&self) -> bool {
        let shown = |entry: &RcEntry| entry.status.is_err() || self.switchable(entry);
        self.entries.iter().any(shown)
    }

    /// Counts the files that bring the aliases to their shell, which one kept back by a policy does not.
    ///
    /// # Returns
    /// How many files do.
    fn in_use(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.state(), Some(RcState::Installed | RcState::Manual)))
            .filter(|entry| self.blocked(entry.target.shell).is_none())
            .count()
    }

    /// Switches off, in the open dialog, the files a policy keeps from working.
    fn respect_policies(&mut self) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        for (choice, entry) in dialog.choices.iter_mut().zip(&self.entries) {
            let kept = !matches!(entry.state(), Some(RcState::Absent | RcState::Missing));
            *choice = *choice && (kept || self.switchable(entry));
        }
        self.dialog = Some(dialog);
    }
}

/// Reads the user's startup files with the user's own `ZDOTDIR` and login shell, or on Windows those of its shells.
///
/// # Returns
/// One entry per file to offer.
pub(super) fn read_user_rc() -> Vec<RcEntry> {
    match PLATFORM {
        Platform::MacOs => read_rc(
            &FileAliasFs,
            &home_dir(),
            user_zdotdir().as_deref(),
            bash_login(),
        ),
        Platform::Windows => startup_folders().map_or_else(Vec::new, |(documents, home)| {
            read_startup(&FileAliasFs, &documents, &home, &shells())
        }),
    }
}

/// Asks each PowerShell of this PC whether it runs its profile, which changes nothing.
///
/// # Returns
/// The policies of those that answered; none on macOS.
fn ask_policies() -> Vec<(RcShell, ScriptPolicy)> {
    if PLATFORM == Platform::MacOs {
        return Vec::new();
    }
    let environment = session_environment();
    let (home, env) = (home_dir(), environment.as_deref().unwrap_or_default());
    let ask = |program: PathBuf| {
        let program = program.to_string_lossy().into_owned();
        let argv: Vec<String> = std::iter::once(program).chain(policy_question()).collect();
        let answer = capture(&Capture {
            argv: &argv,
            cwd: &home,
            env,
            clear_env: environment.is_some(),
            timeout: POLICY_TIMEOUT,
            limit: POLICY_LIMIT,
        })?;
        ScriptPolicy::parse(&String::from_utf8_lossy(&answer))
    };
    let installed = shells();
    thread::scope(|scope| {
        let asked: Vec<_> = [RcShell::PowerShell, RcShell::WindowsPowerShell]
            .into_iter()
            .filter_map(|shell| {
                let mut found = installed.iter();
                let found = found.find(|found| Some(found.id.as_str()) == profile_id(shell))?;
                let (ask, program) = (&ask, found.program.clone());
                Some((shell, scope.spawn(move || ask(program))))
            })
            .collect();
        asked
            .into_iter()
            .filter_map(|(shell, answer)| Some((shell, answer.join().ok()??)))
            .collect()
    })
}

/// Writes the line that loads the aliases in a shell's startup file.
///
/// # Arguments
/// * `shell` - The shell.
///
/// # Returns
/// The line, naming the folder of an isolated run in full.
fn line_for(shell: RcShell) -> String {
    match shell {
        RcShell::Zsh | RcShell::Bash => RC_LINE.to_string(),
        _ => {
            let dirs = app_dirs();
            let file = WindowsAliases::powershell_file(&dirs.state);
            loader_line(shell, file.parent().filter(|_| !dirs.is_default()))
        }
    }
}

/// Summarizes the startup files for the tab footer.
///
/// # Arguments
/// * `entries` - The files and their states.
///
/// # Returns
/// Text such as `zsh ✓ · bash —`, with `!` for a file that could not be read.
pub(super) fn rc_summary(entries: &[RcEntry]) -> String {
    entries
        .iter()
        .map(|entry| {
            let mark = match entry.state() {
                Some(RcState::Installed | RcState::Manual) => "✓",
                Some(RcState::Absent | RcState::Missing) => "—",
                Some(RcState::Refused(_)) | None => "!",
            };
            format!("{} {mark}", shell_name(entry.target.shell))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Picks the switch positions the dialog opens with.
///
/// # Arguments
/// * `entries` - The files and their states.
/// * `offered` - The aliases when the dialog offers the line after the first one, or none.
///
/// # Returns
/// On for files that load the aliases, and for the readable files of the shells that have one of those offered.
pub(super) fn initial_choices(entries: &[RcEntry], offered: &[Alias]) -> Vec<bool> {
    entries
        .iter()
        .map(|entry| match entry.state() {
            Some(RcState::Installed | RcState::Manual) => true,
            Some(RcState::Absent | RcState::Missing) => has_alias(offered, entry.target.shell),
            Some(RcState::Refused(_)) | None => false,
        })
        .collect()
}

/// Tells whether a shell has any of some aliases.
///
/// # Arguments
/// * `aliases` - The aliases.
/// * `shell` - The shell whose startup file would load them.
///
/// # Returns
/// True when one of them is meant for it; on macOS each is meant for both.
fn has_alias(aliases: &[Alias], shell: RcShell) -> bool {
    let marked = match shell {
        RcShell::Zsh | RcShell::Bash => None,
        RcShell::PowerShell | RcShell::WindowsPowerShell => Some(AliasShell::PowerShell),
        RcShell::GitBash => Some(AliasShell::GitBash),
    };
    let meant = |alias: &Alias| marked.is_none_or(|shell| alias.works_in(shell));
    aliases.iter().any(meant)
}

/// Lists the writes Apply makes: the line added where switched on, removed where switched off.
///
/// # Arguments
/// * `entries` - The files and their states.
/// * `choices` - The switch positions.
///
/// # Returns
/// Each file to change and whether the line goes in; lines of the user's own are never touched.
pub(super) fn rc_changes(entries: &[RcEntry], choices: &[bool]) -> Vec<(PathBuf, bool)> {
    entries
        .iter()
        .zip(choices)
        .filter_map(|(entry, on)| match entry.state()? {
            RcState::Manual | RcState::Refused(_) => None,
            RcState::Installed => (!on).then(|| (entry.target.path.clone(), false)),
            RcState::Absent | RcState::Missing => on.then(|| (entry.target.path.clone(), true)),
        })
        .collect()
}

/// Tells whether a save should offer the line: the first alias, a shell to load it and no file that does yet.
///
/// # Arguments
/// * `before` - How many aliases there were.
/// * `after` - The aliases there are now.
/// * `entries` - The startup files and their states.
///
/// # Returns
/// True to open the dialog.
pub(super) fn should_offer(before: usize, after: &[Alias], entries: &[RcEntry]) -> bool {
    let statuses: Vec<RcStatus> = entries
        .iter()
        .filter_map(|entry| entry.status.clone().ok())
        .collect();
    let wanted = |entry: &RcEntry| has_alias(after, entry.target.shell);
    entries.iter().any(wanted) && offer_rc(before, after.len(), &statuses)
}

/// Returns the shell's name as the user types it.
///
/// # Arguments
/// * `shell` - The shell.
///
/// # Returns
/// Such as `zsh` or `bash`, or on Windows the name of the shell.
fn shell_name(shell: RcShell) -> &'static str {
    match shell {
        RcShell::Zsh => "zsh",
        RcShell::Bash => "bash",
        RcShell::PowerShell => "PowerShell 7",
        RcShell::WindowsPowerShell => "Windows PowerShell",
        RcShell::GitBash => "Git Bash",
    }
}

/// Names a startup file the way the dialog shows it.
///
/// # Arguments
/// * `entry` - The file.
/// * `home` - The home folder.
///
/// # Returns
/// The shell and the path under `~`, with the real file after an arrow when it is a link.
pub(super) fn rc_label(entry: &RcEntry, home: &str) -> String {
    format!(
        "{} · {}",
        shell_name(entry.target.shell),
        rc_path(entry, home)
    )
}

/// Shows where a startup file is.
///
/// # Arguments
/// * `entry` - The file.
/// * `home` - The home folder.
///
/// # Returns
/// The path under `~`, with the real file after an arrow when it is a link.
fn rc_path(entry: &RcEntry, home: &str) -> String {
    let path = display_path(&entry.target.path.to_string_lossy(), home);
    let real = entry
        .status
        .as_ref()
        .ok()
        .map(|status| status.real.clone())
        .filter(|real| *real != entry.target.path)
        .map(|real| display_path(&real.to_string_lossy(), home));
    match real {
        Some(real) => format!("{path} → {real}"),
        None => path,
    }
}

/// Adds or removes Rustle's line in each file.
///
/// # Arguments
/// * `fs` - The file system.
/// * `changes` - The files to change and whether the line goes in.
///
/// # Returns
/// The files that could not be changed, with the reason.
pub(super) fn apply_rc_changes(
    fs: &dyn AliasFs,
    changes: &[(PathBuf, bool)],
) -> Vec<(PathBuf, String)> {
    changes
        .iter()
        .filter_map(|(path, on)| {
            set_rc(fs, path, *on)
                .err()
                .map(|error| (path.clone(), error.message))
        })
        .collect()
}

/// Adds or removes the line of each shell in its startup file on Windows.
///
/// # Arguments
/// * `fs` - The file system.
/// * `language` - The display language.
/// * `entries` - The files.
/// * `changes` - The files to change and whether the line goes in.
///
/// # Returns
/// The files that could not be changed, with the reason.
fn apply_startup_changes(
    fs: &dyn StartupFs,
    language: Language,
    entries: &[RcEntry],
    changes: &[(PathBuf, bool)],
) -> Vec<(PathBuf, String)> {
    changes
        .iter()
        .filter_map(|(path, on)| {
            let entry = entries.iter().find(|entry| entry.target.path == *path)?;
            let line = on.then(|| line_for(entry.target.shell));
            let message = match set_startup(fs, &entry.target, line.as_deref()).err()? {
                StartupError::Fs(error) => error.message,
                StartupError::Refused(refusal) => {
                    text(PLATFORM, language, refusal_text(refusal)).to_string()
                }
            };
            Some((path.clone(), message))
        })
        .collect()
}

/// Writes every change to the user's files, then reads them again.
///
/// # Arguments
/// * `language` - The display language.
/// * `entries` - The files.
/// * `changes` - The files to change and whether the line goes in.
///
/// # Returns
/// The files that could not be changed with the reason, and the fresh states.
fn run_rc_changes(
    language: Language,
    entries: &[RcEntry],
    changes: &[(PathBuf, bool)],
) -> (Vec<(PathBuf, String)>, Vec<RcEntry>) {
    let errors = match PLATFORM {
        Platform::MacOs => apply_rc_changes(&FileAliasFs, changes),
        Platform::Windows => apply_startup_changes(&FileAliasFs, language, entries, changes),
    };
    (errors, read_user_rc())
}

impl Workspace {
    /// Rereads the startup files off the main thread, leaving an open dialog's files alone.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    pub(super) fn refresh_rc(&mut self, cx: &mut Context<Self>) {
        if self.aliases.rc().policies.is_none() {
            self.refresh_policies(cx);
        }
        cx.spawn(async move |this, cx| {
            let entries = cx
                .background_executor()
                .spawn(async { read_user_rc() })
                .await;
            this.update(cx, |this, cx| {
                if this.aliases.rc().dialog.is_none() {
                    this.aliases.rc_mut().set_entries(entries);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Asks off the main thread whether each PowerShell runs its profile.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn refresh_policies(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let policies = cx
                .background_executor()
                .spawn(async { ask_policies() })
                .await;
            this.update(cx, |this, cx| {
                let rc = this.aliases.rc_mut();
                rc.policies = Some(policies);
                rc.respect_policies();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads the startup files again, then opens the dialog on what they hold now.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn set_up_rc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_policies(cx);
        cx.spawn_in(window, async move |this, cx| {
            let entries = cx
                .background_executor()
                .spawn(async { read_user_rc() })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.aliases.rc_mut().set_entries(entries);
                this.open_rc_dialog(false, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Opens the startup-file dialog.
    ///
    /// # Arguments
    /// * `offer` - True after the first alias, which switches on the readable files of its shells.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn open_rc_dialog(
        &mut self,
        offer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offered = if offer {
            AliasBook::aliases(cx)
        } else {
            Default::default()
        };
        let choices = initial_choices(self.aliases.rc().entries(), &offered);
        self.aliases.rc_scroll().set_offset(Point::default());
        self.aliases.rc_mut().dialog = Some(RcDialog {
            choices,
            errors: Vec::new(),
            applying: false,
        });
        self.aliases.rc_mut().respect_policies();
        self.aliases.focus_modal(window, cx);
        cx.notify();
    }

    /// Closes the startup-file dialog, unless it is still writing.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn close_rc_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rc = self.aliases.rc_mut();
        if rc.dialog.as_ref().is_some_and(|dialog| dialog.applying) {
            return;
        }
        rc.dialog = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Flips one switch of the dialog.
    ///
    /// # Arguments
    /// * `index` - The file's position.
    /// * `on` - The new position.
    /// * `cx` - The view's context.
    fn set_rc_choice(&mut self, index: usize, on: bool, cx: &mut Context<Self>) {
        if let Some(choice) = self
            .aliases
            .rc_mut()
            .dialog
            .as_mut()
            .and_then(|dialog| dialog.choices.get_mut(index))
        {
            *choice = on;
            cx.notify();
        }
    }

    /// Writes the dialog's choices, closing it when every file changed.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn apply_rc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.aliases.rc().dialog.as_ref() else {
            return;
        };
        if dialog.applying {
            return;
        }
        let changes = rc_changes(self.aliases.rc().entries(), &dialog.choices);
        if changes.is_empty() {
            self.close_rc_dialog(window, cx);
            return;
        }
        if let Some(dialog) = self.aliases.rc_mut().dialog.as_mut() {
            dialog.applying = true;
            dialog.errors.clear();
        }
        let (language, entries) = (cx.language(), self.aliases.rc().entries().to_vec());
        cx.spawn_in(window, async move |this, cx| {
            let (errors, entries) = cx
                .background_executor()
                .spawn(async move { run_rc_changes(language, &entries, &changes) })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.rc_applied(errors, entries, window, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Shows what Apply did: closes the dialog, or keeps it open with each file's error.
    ///
    /// # Arguments
    /// * `errors` - The files that could not be changed.
    /// * `entries` - The fresh states.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn rc_applied(
        &mut self,
        errors: Vec<(PathBuf, String)>,
        entries: Vec<RcEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rc = self.aliases.rc_mut();
        rc.set_entries(entries);
        if let Some(dialog) = rc.dialog.as_mut() {
            dialog.applying = false;
        }
        if errors.is_empty() {
            self.close_rc_dialog(window, cx);
            let message = cx.tr(Text::RcUpdated);
            self.toasts.update(cx, |toasts, cx| {
                toasts.push(ToastKind::Success, message, cx)
            });
            return;
        }
        if let Some(dialog) = self.aliases.rc_mut().dialog.as_mut() {
            dialog.errors = errors;
        }
        cx.notify();
    }

    /// Copies a line the user can paste or run by hand.
    ///
    /// # Arguments
    /// * `line` - The line.
    /// * `cx` - The view's context.
    fn copy_rc_line(&mut self, line: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(line.to_string()));
        let message = cx.tr(Text::Copied);
        self.toasts.update(cx, |toasts, cx| {
            toasts.push(ToastKind::Success, message, cx)
        });
    }

    /// Renders the footer with the startup files' states and the Set up button.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The footer.
    pub(super) fn render_rc_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let rc = self.aliases.rc();
        let summary = match PLATFORM {
            Platform::MacOs => rc_summary(rc.entries()),
            Platform::Windows => format::part_of(cx.language(), rc.in_use(), rc.entries().len()),
        };
        let label = if summary.is_empty() {
            cx.tr(Text::OtherTerminals).to_string()
        } else {
            format!("{}: {summary}", cx.tr(Text::OtherTerminals))
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(spacing::S8))
            .px(px(spacing::S12 + spacing::S6))
            .py(px(spacing::S8))
            .border_t_1()
            .border_color(theme.border.subtle.hsla())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(font_size::SM))
                    .text_color(theme.text.tertiary.hsla())
                    .child(label),
            )
            .child(
                Button::new("rc-set-up", cx.tr(Text::SetUp))
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(|this, _, window, cx| this.set_up_rc(window, cx))),
            )
            .into_any_element()
    }

    /// Renders one startup file of the dialog: its switch and why it cannot or could not change.
    ///
    /// # Arguments
    /// * `index` - The file's position.
    /// * `entry` - The file.
    /// * `dialog` - The dialog's choices and errors.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The row.
    fn render_rc_row(
        &self,
        index: usize,
        entry: &RcEntry,
        dialog: &RcDialog,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let home = home_dir().to_string_lossy().into_owned();
        let on = dialog.choices.get(index).copied().unwrap_or(false);
        let state = entry.state();
        let failure = match &entry.status {
            Err(error) => Some(error.message.clone()),
            Ok(_) => dialog
                .errors
                .iter()
                .find(|(path, _)| *path == entry.target.path)
                .map(|(_, message)| message.clone()),
        };
        let note = match state {
            Some(RcState::Manual) => Some(Text::RcAddedByYou),
            Some(RcState::Missing) if on => Some(Text::RcCreatesFile),
            Some(RcState::Refused(refusal)) => Some(refusal_text(refusal)),
            _ => None,
        };
        let by_hand =
            matches!(state, Some(RcState::Refused(refusal)) if refusal != Refusal::Unanswered);
        let policy = self.aliases.rc().blocked(entry.target.shell);
        let line = line_for(entry.target.shell);
        let copy_line = |id: &'static str| copy_button((id, index), Text::CopyLine, &line, cx);
        let entity = cx.entity().downgrade();
        let dim = |text: String| {
            div()
                .text_size(px(font_size::SM))
                .text_color(theme.text.tertiary.hsla())
                .child(text)
        };
        let small = |text: Text| dim(cx.tr(text).to_string());
        let (name, path) = match PLATFORM {
            Platform::MacOs => (rc_label(entry, &home), None),
            Platform::Windows => (
                shell_name(entry.target.shell).to_string(),
                Some(rc_path(entry, &home)),
            ),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S4))
            .child(
                Switch::new(("rc-switch", index), on)
                    .label(name)
                    .named(rc_label(entry, &home))
                    .disabled(dialog.applying || !self.aliases.rc().switchable(entry))
                    .on_toggle(move |on, _, cx| {
                        let on = *on;
                        entity
                            .update(cx, |this, cx| this.set_rc_choice(index, on, cx))
                            .ok();
                    }),
            )
            .children(path.map(dim))
            .children(note.map(small))
            .when(by_hand, |el| {
                el.child(small(Text::RcByHand))
                    .child(div().flex().child(copy_line("rc-by-hand")))
            })
            .when_some(policy, |el, policy| {
                el.child(
                    div()
                        .text_size(px(font_size::SM))
                        .text_color(theme.status.warn.hsla())
                        .child(cx.tr(Text::PolicyBlocked)),
                )
                .map(|el| match policy {
                    ScriptPolicy::BlockedByOrganization => {
                        el.child(small(Text::PolicyOrganization))
                    }
                    _ => el
                        .child(small(Text::PolicyCommand))
                        .child(code_box(POLICY_COMMAND, cx))
                        .child(div().flex().child(copy_button(
                            ("rc-copy-command", index),
                            Text::CopyCommand,
                            POLICY_COMMAND,
                            cx,
                        ))),
                })
                .child(small(Text::AliasesStillWork))
            })
            .when_some(failure, |el, message| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::S4))
                        .child(
                            div()
                                .text_size(px(font_size::SM))
                                .text_color(theme.status.error.hsla())
                                .child(cx.tr(Text::RcEditFailed)),
                        )
                        .child(
                            div()
                                .text_size(px(font_size::XS))
                                .text_color(theme.text.secondary.hsla())
                                .child(message),
                        )
                        .child(div().flex().child(copy_line("rc-copy-line"))),
                )
            })
            .into_any_element()
    }

    /// Renders the startup-file dialog when it is open.
    ///
    /// # Arguments
    /// * `height` - The window's height.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The dialog, or `None`.
    pub(super) fn render_rc_dialog(
        &self,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let dialog = self.aliases.rc().dialog.clone()?;
        let entries = self.aliases.rc().entries();
        let mut lines: Vec<String> = Vec::new();
        for entry in entries {
            let line = line_for(entry.target.shell);
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        let rows: Vec<AnyElement> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| self.render_rc_row(index, entry, &dialog, cx))
            .collect();
        let lines = lines.iter().map(|line| code_box(line, cx));
        let content = div().flex().flex_col().gap(px(spacing::S12));
        let content = match PLATFORM {
            Platform::MacOs => content.children(lines).children(rows).into_any_element(),
            Platform::Windows => {
                let files = content
                    .p(px(size::FOCUS_RING))
                    .children(rows)
                    .children(lines);
                let area = ScrollArea::new("rc-files", self.aliases.rc_scroll(), files);
                div()
                    .m(px(-size::FOCUS_RING))
                    .child(area.max_height(height - px(RC_FRAME)))
                    .into_any_element()
            }
        };
        let dismiss = cx.entity().downgrade();
        Some(
            Modal::new(
                "rc-dialog",
                cx.tr(Text::RcTitle),
                cx.tr(Text::RcBody),
                move |window, cx| {
                    dismiss
                        .update(cx, |this, cx| this.close_rc_dialog(window, cx))
                        .ok();
                },
            )
            .focus(self.aliases.modal_focus())
            .content(content)
            .action(
                Button::new("rc-not-now", cx.tr(Text::NotNow))
                    .variant(ButtonVariant::Secondary)
                    .disabled(dialog.applying)
                    .on_click(cx.listener(|this, _, window, cx| this.close_rc_dialog(window, cx))),
            )
            .action(
                Button::new("rc-apply", cx.tr(Text::Apply))
                    .variant(ButtonVariant::Primary)
                    .disabled(dialog.applying)
                    .on_click(cx.listener(|this, _, window, cx| this.apply_rc(window, cx))),
            )
            .into_any_element(),
        )
    }
}

/// Draws a line of code the user can read before it is written or run.
///
/// # Arguments
/// * `line` - The line.
/// * `cx` - Application context.
///
/// # Returns
/// The box.
fn code_box(line: &str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .p(px(spacing::S8))
        .rounded(px(radius::CONTROL))
        .bg(theme.surface[1].hsla())
        .border_1()
        .border_color(theme.border.subtle.hsla())
        .font_family(terminal_font::FAMILY)
        .text_size(px(font_size::XS))
        .text_color(theme.text.primary.hsla())
        .child(line.to_string())
}

/// Builds a button that copies a line.
///
/// # Arguments
/// * `id` - The button's id.
/// * `label` - What it says.
/// * `line` - The line to copy.
/// * `cx` - The workspace's context.
///
/// # Returns
/// The button.
fn copy_button(
    id: (&'static str, usize),
    label: Text,
    line: &str,
    cx: &Context<Workspace>,
) -> Button {
    let line = line.to_string();
    Button::new(id, cx.tr(label))
        .variant(ButtonVariant::Secondary)
        .size(ButtonSize::Small)
        .icon(Icon::Copy)
        .on_click(cx.listener(move |this, _, _, cx| this.copy_rc_line(&line, cx)))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rustle_alias::{FsError, FsErrorKind, RcTarget};
    use rustle_shell::{ShellKind, ShellProfile};

    use super::*;

    fn entry(shell: RcShell, path: &str, state: Option<RcState>) -> RcEntry {
        let target = RcTarget {
            shell,
            path: PathBuf::from(path),
        };
        let status = match state {
            Some(state) => Ok(RcStatus {
                target: target.clone(),
                real: PathBuf::from(path),
                state,
            }),
            None => Err(FsError {
                path: PathBuf::from(path),
                kind: FsErrorKind::Denied,
                message: "denied".into(),
            }),
        };
        RcEntry { target, status }
    }

    fn one() -> Vec<Alias> {
        vec![Alias::new("gp", "git push", None).in_shells(&AliasShell::ALL)]
    }

    #[test]
    fn the_footer_marks_each_file() {
        let entries = vec![
            entry(RcShell::Zsh, "/h/.zshrc", Some(RcState::Installed)),
            entry(RcShell::Bash, "/h/.bash_profile", Some(RcState::Missing)),
        ];
        assert_eq!(rc_summary(&entries), "zsh ✓ · bash —");
        let manual = vec![entry(RcShell::Zsh, "/h/.zshrc", Some(RcState::Manual))];
        assert_eq!(rc_summary(&manual), "zsh ✓");
        let broken = vec![entry(RcShell::Zsh, "/h/.zshrc", None)];
        assert_eq!(rc_summary(&broken), "zsh !");
        assert_eq!(rc_summary(&[]), "");
    }

    #[test]
    fn the_offer_switches_readable_files_on_and_set_up_shows_the_current_state() {
        let entries = vec![
            entry(RcShell::Zsh, "/h/.zshrc", Some(RcState::Absent)),
            entry(RcShell::Bash, "/h/.bashrc", Some(RcState::Installed)),
            entry(RcShell::Bash, "/h/.profile", Some(RcState::Manual)),
            entry(RcShell::Bash, "/h/.bash_login", None),
        ];
        assert_eq!(initial_choices(&entries, &one()), [true, true, true, false]);
        assert_eq!(initial_choices(&entries, &[]), [false, true, true, false]);
    }

    #[test]
    fn the_offer_is_only_for_the_shells_that_have_the_alias() {
        let entries = [
            (RcShell::PowerShell, "/d/a.ps1"),
            (RcShell::WindowsPowerShell, "/d/b.ps1"),
            (RcShell::GitBash, "/h/.bashrc"),
        ]
        .map(|(shell, path)| entry(shell, path, Some(RcState::Absent)));
        for (shells, expected) in [
            (vec![AliasShell::PowerShell], [true, true, false]),
            (vec![AliasShell::GitBash], [false, false, true]),
            (vec![AliasShell::CommandPrompt], [false, false, false]),
        ] {
            let aliases = [Alias::new("gp", "git push", None).in_shells(&shells)];
            assert_eq!(initial_choices(&entries, &aliases), expected);
            assert_eq!(
                should_offer(0, &aliases, &entries),
                expected.contains(&true)
            );
        }
    }

    #[test]
    fn apply_adds_and_removes_only_what_changed() {
        let entries = vec![
            entry(RcShell::Zsh, "/h/.zshrc", Some(RcState::Absent)),
            entry(RcShell::Bash, "/h/.bashrc", Some(RcState::Installed)),
            entry(RcShell::Bash, "/h/.profile", Some(RcState::Manual)),
            entry(RcShell::Bash, "/h/.bash_login", None),
        ];
        assert_eq!(
            rc_changes(&entries, &[true, false, false, true]),
            vec![
                (PathBuf::from("/h/.zshrc"), true),
                (PathBuf::from("/h/.bashrc"), false)
            ]
        );
        assert!(rc_changes(&entries, &[false, true, true, false]).is_empty());
    }

    #[test]
    fn the_offer_needs_the_first_alias_and_no_file_loading_them() {
        let absent = vec![entry(RcShell::Zsh, "/h/.zshrc", Some(RcState::Absent))];
        let two = [one(), one()].concat();
        assert!(should_offer(0, &one(), &absent));
        assert!(!should_offer(1, &two, &absent));
        assert!(!should_offer(0, &[], &absent));
        let manual = vec![entry(RcShell::Zsh, "/h/.zshrc", Some(RcState::Manual))];
        assert!(!should_offer(0, &one(), &manual));
        let unreadable = vec![entry(RcShell::Zsh, "/h/.zshrc", None)];
        assert!(should_offer(0, &one(), &unreadable));
    }

    #[test]
    fn a_policy_or_a_refusal_keeps_the_line_out_but_never_in() {
        use RcShell::{GitBash, PowerShell, WindowsPowerShell};
        let mut panel = RcPanel {
            entries: vec![
                entry(PowerShell, "/d/a.ps1", Some(RcState::Absent)),
                entry(WindowsPowerShell, "/d/b.ps1", Some(RcState::Installed)),
                entry(GitBash, "/h/.bashrc", Some(RcState::Refused(Refusal::Link))),
            ],
            policies: Some(vec![
                (PowerShell, ScriptPolicy::Blocked),
                (WindowsPowerShell, ScriptPolicy::BlockedByOrganization),
            ]),
            dialog: None,
        };
        let switchable = |panel: &RcPanel| -> Vec<bool> {
            let entries = panel.entries.iter();
            entries.map(|entry| panel.switchable(entry)).collect()
        };
        assert_eq!(switchable(&panel), [false, true, false]);
        assert!(panel.can_change());
        assert_eq!(panel.in_use(), 0);
        let choices = initial_choices(&panel.entries, &one());
        assert_eq!(choices, [true, true, false]);
        panel.dialog = Some(RcDialog {
            choices,
            errors: Vec::new(),
            applying: false,
        });
        panel.respect_policies();
        let kept = panel.dialog.as_ref().unwrap().choices.clone();
        assert_eq!(kept, [false, true, false]);
        assert!(rc_changes(&panel.entries, &kept).is_empty());
        panel.policies = Some(vec![(PowerShell, ScriptPolicy::Allowed)]);
        assert_eq!(switchable(&panel), [true, true, false]);
        assert_eq!(panel.in_use(), 1);
        panel.entries.drain(..2);
        assert!(!panel.can_change());
    }

    #[test]
    fn the_line_goes_in_and_out_of_the_file_of_each_shell() {
        use std::collections::HashMap;
        use std::sync::Mutex;

        #[derive(Default)]
        struct Files(Mutex<HashMap<PathBuf, Vec<u8>>>);

        impl StartupFs for Files {
            fn read_bytes(&self, path: &Path) -> Result<Option<Vec<u8>>, StartupError> {
                if path.ends_with(".bashrc") {
                    return Err(StartupError::Refused(Refusal::ReadOnly));
                }
                Ok(self.0.lock().unwrap().get(path).cloned())
            }

            fn write_bytes(&self, path: &Path, bytes: &[u8]) -> Result<(), FsError> {
                let mut files = self.0.lock().unwrap();
                files.insert(path.to_path_buf(), bytes.to_vec());
                Ok(())
            }
        }

        let shell = |id: &str| ShellProfile {
            id: id.to_string(),
            kind: ShellKind::Other,
            program: PathBuf::from(id),
            args: Vec::new(),
            name: id.to_string(),
        };
        let shells = [shell("powershell"), shell("cmd"), shell("git-bash")];
        let files = Files::default();
        let read = || read_startup(&files, Path::new("/docs"), Path::new("/home"), &shells);
        let entries = read();
        let states: Vec<_> = entries.iter().map(RcEntry::state).collect();
        assert_eq!(
            states,
            [
                Some(RcState::Missing),
                Some(RcState::Refused(Refusal::ReadOnly))
            ]
        );
        let apply = |entries: &[RcEntry], choices: &[bool]| {
            let changes = rc_changes(entries, choices);
            apply_startup_changes(&files, Language::En, entries, &changes)
        };
        assert!(apply(&entries, &initial_choices(&entries, &one())).is_empty());
        assert_eq!(read()[0].state(), Some(RcState::Installed));
        assert!(apply(&read(), &[false, false]).is_empty());
        assert_eq!(read()[0].state(), Some(RcState::Absent));
        let forced = [(entries[1].target.path.clone(), true)];
        let failed = apply_startup_changes(&files, Language::En, &entries, &forced);
        assert!(failed[0].1.contains("read-only"), "{failed:?}");
    }

    #[test]
    fn labels_shorten_the_home_and_show_where_a_link_points() {
        let plain = entry(RcShell::Zsh, "/Users/a/.zshrc", Some(RcState::Absent));
        assert_eq!(rc_label(&plain, "/Users/a"), "zsh · ~/.zshrc");
        let mut linked = plain.clone();
        if let Ok(status) = linked.status.as_mut() {
            status.real = Path::new("/Users/a/dotfiles/zshrc").to_path_buf();
        }
        assert_eq!(
            rc_label(&linked, "/Users/a"),
            "zsh · ~/.zshrc → ~/dotfiles/zshrc"
        );
    }
}
