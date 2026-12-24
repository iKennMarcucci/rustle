mod aliases;
mod connect;
mod history;
mod host_form;
mod hosts;
mod job_form;
mod jobs;
mod opening;
mod play;
mod rc;
mod remotes;
mod run_history;
mod runs;
mod schedule;

use std::path::PathBuf;
use std::time::Duration;

use futures::channel::oneshot;
use gpui::{
    Animation, AnimationExt, AnyElement, App, AppContext, Axis, ClickEvent, Context, DragMoveEvent,
    Entity, FocusHandle, Focusable, FontWeight, IntoElement, KeyBinding, KeyDownEvent,
    ParentElement, Pixels, Render, SharedString, Styled, Subscription, Task, Window, WindowBounds,
    div, prelude::*, px, relative,
};
use rustle_alias::{Alias, same_name};
use rustle_core::config::{Frame, SavedWindow, WindowState};
use rustle_core::format;
use rustle_core::i18n::Text;
use rustle_core::ids::{IdAllocator, SessionId};
use rustle_core::metrics::{
    CubicBezier, Motion, TitleInsets, font_size, font_weight, size, spacing,
};
use rustle_core::opening::Opening;
use rustle_core::platform::Platform;
use rustle_jobs::RunUid;
use rustle_session::{
    Branch, CloseOutcome, Direction, PaneKey, PaneNode, PaneRecord, PaneTree, RESTORED_LINES,
    RestoredSession, SessionState, SessionUid, Snapshot, SplitAxis, StoreError, Tracker,
    pane_blocks, without_output,
};
use rustle_shell::{ShellKind, ShellProfile, runs_remote_in};
use rustle_term::Block;
use rustle_ui::button::{Button, ButtonSize, ButtonVariant, IconButton, PressKeepsFocus};
use rustle_ui::caption::CaptionButtons;
use rustle_ui::icon::Icon;
use rustle_ui::input::{InputEvent, TextInput};
use rustle_ui::layout::{ResizeDrag, ResizeHandle, clamp_panel};
use rustle_ui::list::{EmptyState, Status, TabSpec, TabStrip};
use rustle_ui::overlay::{ToastKind, ToastStack, dialog_has_keyboard, toast_stack};
use rustle_ui::state::{ToHsla, UiExt, UiState, appearance_of, set_system_appearance};
use rustle_update::UpdateState;

use crate::actions::{
    ClosePane, CloseSession, CloseWindow, Minimize, NewIncognitoSession, NewSession, OpenAppMenu,
    Quit, ResetAllData, SelectPaneAbove, SelectPaneBelow, SelectPaneLeft, SelectPaneRight,
    ShowAlias, ShowControl, ShowJobs, ShowSessions, SplitDown, SplitRight, ToggleFullScreen,
    ToggleSidebar,
};
use crate::aliases::AliasBook;
use crate::chrome::{
    TITLEBAR_HEIGHT, administrator_mark, drag_area, sidebar_beside_captions, title_insets,
    title_text,
};
use crate::jobs::center::JobCenter;
use crate::menu::MenuButton;
use crate::platform::is_elevated;
use crate::recorder::{Recorder, new_uid, now_ms};
use crate::remote::center::HostCenter;
use crate::settings::SettingsCenter;
use crate::settings_window;
use crate::shells::{Shells, shell_catalog};
use crate::terminal::{PaneEvent, PaneStatus, TerminalPane};
use crate::trace;
use crate::update::{ToastAction, UpdateCenter};

use aliases::AliasTab;
use history::History;
use host_form::HostSeed;
use hosts::HostsTab;
use job_form::Seed;
use jobs::JobsTab;
use remotes::{LinkKey, Links};
use runs::{RunConfirm, Runs};
use schedule::Schedules;

const SIDEBAR_DRAG: &str = "sidebar";
const SPLIT_DRAG_PREFIX: &str = "split:";
const MIN_PANE_WIDTH: f32 = 120.0;
const MIN_PANE_HEIGHT: f32 = 80.0;
const INACTIVE_SCRIM: f32 = 0.35;
const LAYOUT_SAVE_DELAY: Duration = Duration::from_millis(400);
const WINDOW_SAVE_DELAY: Duration = Duration::from_millis(500);
const MINIMIZED_X: f32 = -32_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    Sessions,
    Jobs,
    Control,
    Alias,
}

impl SidebarTab {
    const ALL: [SidebarTab; 4] = [
        SidebarTab::Sessions,
        SidebarTab::Jobs,
        SidebarTab::Control,
        SidebarTab::Alias,
    ];

    /// Returns the tab icon.
    ///
    /// # Returns
    /// The icon drawn in the tab strip.
    fn icon(self) -> Icon {
        match self {
            SidebarTab::Sessions => Icon::Sessions,
            SidebarTab::Jobs => Icon::Jobs,
            SidebarTab::Control => Icon::Control,
            SidebarTab::Alias => Icon::Alias,
        }
    }

    /// Returns the tab name key.
    ///
    /// # Returns
    /// The text key of the tab label.
    fn label(self) -> Text {
        match self {
            SidebarTab::Sessions => Text::TabSessions,
            SidebarTab::Jobs => Text::TabJobs,
            SidebarTab::Control => Text::TabControl,
            SidebarTab::Alias => Text::TabAlias,
        }
    }

    /// Returns the command that shows the tab.
    ///
    /// # Returns
    /// The id its shortcut is kept under.
    fn command(self) -> &'static str {
        match self {
            SidebarTab::Sessions => "sidebar.sessions",
            SidebarTab::Jobs => "sidebar.jobs",
            SidebarTab::Control => "sidebar.control",
            SidebarTab::Alias => "sidebar.alias",
        }
    }

    /// Returns the empty-state texts and the create action label.
    ///
    /// # Returns
    /// Title, body and action keys.
    fn empty_texts(self) -> (Text, Text, Text) {
        match self {
            SidebarTab::Sessions => (
                Text::SessionsEmptyTitle,
                Text::SessionsEmptyBody,
                Text::NewSession,
            ),
            SidebarTab::Jobs => (Text::JobsEmptyTitle, Text::JobsEmptyBody, Text::NewJob),
            SidebarTab::Control => (
                Text::ControlEmptyTitle,
                Text::ControlEmptyBody,
                Text::NewHost,
            ),
            SidebarTab::Alias => (Text::AliasEmptyTitle, Text::AliasEmptyBody, Text::NewAlias),
        }
    }
}

struct PaneSlot {
    key: PaneKey,
    view: Entity<TerminalPane>,
    _subscription: Subscription,
}

struct PaneStart {
    shell: ShellProfile,
    cwd: Option<PathBuf>,
    record: bool,
}

struct Session {
    id: SessionId,
    tree: PaneTree,
    panes: Vec<PaneSlot>,
    focused: PaneKey,
    tracker: Option<Tracker>,
    layout_save: Option<Task<()>>,
    name: Option<String>,
    pinned: bool,
    incognito: bool,
    run: Option<RunUid>,
    remote: Option<LinkKey>,
}

impl Session {
    /// Returns the title the session list shows.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The session's name, or its focused pane's title.
    fn display_title(&self, cx: &App) -> String {
        self.name.clone().unwrap_or_else(|| {
            self.focused_pane()
                .map(|pane| pane.read(cx).title(cx))
                .unwrap_or_default()
        })
    }

    /// Describes the session as the store keeps it.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The focused pane's title, the layout and each pane's folder and shell.
    fn snapshot(&self, cx: &App) -> Snapshot {
        let panes = self
            .panes
            .iter()
            .map(|slot| {
                let pane = slot.view.read(cx);
                PaneRecord {
                    key: slot.key,
                    cwd: pane
                        .cwd()
                        .map(|cwd| cwd.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    shell: pane.shell().id.clone(),
                    suggestions: pane.suggestions(),
                }
            })
            .collect();
        let title = match (&self.remote, &self.name) {
            (Some(_), Some(name)) => name.clone(),
            _ => self
                .focused_pane()
                .map(|pane| pane.read(cx).title(cx))
                .unwrap_or_default(),
        };
        Snapshot {
            title,
            layout: self.tree.to_layout(),
            panes,
        }
    }

    /// Returns the view of a pane.
    ///
    /// # Arguments
    /// * `key` - The pane.
    ///
    /// # Returns
    /// The view, if the pane exists.
    fn pane(&self, key: PaneKey) -> Option<&Entity<TerminalPane>> {
        self.panes
            .iter()
            .find(|slot| slot.key == key)
            .map(|slot| &slot.view)
    }

    /// Returns the view of the focused pane.
    ///
    /// # Returns
    /// The view, if the session has one.
    fn focused_pane(&self) -> Option<&Entity<TerminalPane>> {
        self.pane(self.focused)
            .or_else(|| self.panes.first().map(|slot| &slot.view))
    }

    /// Sums up the panes' shells for the session list.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// Running while any shell runs, else the focused pane's outcome.
    fn status(&self, cx: &gpui::App) -> Status {
        let running = self.panes.iter().any(|slot| {
            matches!(
                slot.view.read(cx).status(),
                PaneStatus::Starting | PaneStatus::Running
            )
        });
        if running {
            return Status::Running;
        }
        match self.focused_pane().map(|pane| pane.read(cx).status()) {
            Some(PaneStatus::Exited(0)) => Status::Stopped,
            _ => Status::Failed,
        }
    }
}

/// Builds the drag id of a split divider.
///
/// # Arguments
/// * `path` - The branches from the root to the split.
///
/// # Returns
/// `split:` followed by one digit per branch (1 first, 2 second).
fn split_drag_id(path: &[Branch]) -> SharedString {
    let digits: String = path
        .iter()
        .map(|branch| match branch {
            Branch::First => '1',
            Branch::Second => '2',
        })
        .collect();
    format!("{SPLIT_DRAG_PREFIX}{digits}").into()
}

type Work = Box<dyn FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

pub struct Workspace {
    focus: FocusHandle,
    sidebar_focus: FocusHandle,
    ids: IdAllocator,
    sessions: Vec<Session>,
    active: Option<SessionId>,
    tab: SidebarTab,
    sidebar_open: bool,
    sidebar_width: Pixels,
    sidebar_animating: bool,
    search: Entity<TextInput>,
    history: History,
    aliases: AliasTab,
    jobs: JobsTab,
    hosts: HostsTab,
    runs: Runs,
    links: Links,
    schedules: Schedules,
    toasts: Entity<ToastStack>,
    menu: Option<Entity<MenuButton>>,
    warned: Vec<Text>,
    waiting: Vec<Work>,
    ending: bool,
    elevated: bool,
    window_state: WindowState,
    window_save: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// Gives the fixed keys of the sidebar forms and dialogs.
///
/// # Arguments
/// * `platform` - The system.
///
/// # Returns
/// The bindings, each active only in its form.
pub fn bindings(platform: Platform) -> Vec<KeyBinding> {
    [
        history::bindings(),
        aliases::bindings(platform),
        job_form::bindings(platform),
        host_form::bindings(platform),
        play::bindings(platform),
        connect::bindings(),
    ]
    .concat()
}

impl Workspace {
    /// Creates the main window view.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    /// * `opened` - Says whether the session store opened.
    /// * `opening` - What Rustle was started to open.
    ///
    /// # Returns
    /// The workspace, observing the system appearance and the UI language.
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        opened: oneshot::Receiver<Result<(), StoreError>>,
        opening: Opening,
    ) -> Self {
        let placeholder = cx.tr(Text::Search);
        let search = cx.new(|cx| TextInput::new(placeholder, cx));
        let saved = cx.global::<SettingsCenter>().window_state().clone();
        let window_state = WindowState {
            window: saved_window(window, cx).or(saved.window),
            sidebar_width: saved.sidebar_width,
        };
        let mut subscriptions = vec![
            cx.observe_window_appearance(window, |_, window, cx| {
                set_system_appearance(cx, appearance_of(window.appearance()));
            }),
            cx.observe_window_bounds(window, |this: &mut Self, window, cx| {
                if let Some(saved) = saved_window(window, cx) {
                    this.window_state.window = Some(saved);
                    this.schedule_window_save(cx);
                }
            }),
            cx.observe_window_activation(window, |this: &mut Self, window, cx| {
                if window.is_window_active() {
                    SettingsCenter::reread(cx);
                    AliasBook::reload(cx);
                    if this.tab == SidebarTab::Alias {
                        this.refresh_rc(cx);
                    }
                    if this.tab == SidebarTab::Control {
                        HostCenter::reload_config(cx);
                        this.recheck_host_form(cx);
                    }
                }
            }),
            cx.observe_global::<SettingsCenter>(|this: &mut Self, cx| this.follow_limits(cx)),
            cx.observe_global::<UpdateCenter>(|_, cx| cx.notify()),
            cx.observe_global::<UiState>(|this: &mut Self, cx| {
                let placeholder = cx.tr(Text::Search);
                this.search
                    .update(cx, |input, cx| input.set_placeholder(placeholder, cx));
            }),
            cx.subscribe(&search, |this: &mut Self, _, event: &InputEvent, cx| {
                let InputEvent::Changed(text) = event;
                this.search_changed(text, cx);
            }),
            cx.observe_global_in::<JobCenter>(window, |this: &mut Self, window, cx| {
                this.sync_scheduler(window, cx);
                cx.notify();
            }),
            cx.observe_global::<HostCenter>(|_, cx| cx.notify()),
            cx.observe_global_in::<Shells>(window, |this: &mut Self, window, cx| {
                for work in std::mem::take(&mut this.waiting) {
                    work(this, window, cx);
                }
                cx.notify();
            }),
            cx.on_app_quit(|this: &mut Self, cx| {
                this.seal_link_records(cx);
                this.links.stop_broker();
                SettingsCenter::save_window(cx, this.window_state.clone());
                let settings = SettingsCenter::flush(cx);
                let flushed = cx
                    .try_global::<Recorder>()
                    .map(|recorder| recorder.query(|_| ()));
                async move {
                    if let Some(flushed) = flushed {
                        flushed.await.ok();
                    }
                    settings.await.ok();
                }
            }),
        ];
        if cx.platform() == Platform::Windows {
            subscriptions.push(cx.on_focus_lost(window, Self::recover_focus));
        }
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut workspace = Self {
            focus,
            sidebar_focus: cx.focus_handle(),
            ids: IdAllocator::new(),
            sessions: Vec::new(),
            active: None,
            tab: SidebarTab::Sessions,
            sidebar_open: true,
            sidebar_width: px(window_state.sidebar_width.unwrap_or(size::SIDEBAR_DEFAULT)),
            sidebar_animating: false,
            search,
            history: History::new(cx.focus_handle()),
            aliases: AliasTab::new(cx.focus_handle()),
            jobs: JobsTab::new(cx.focus_handle()),
            hosts: HostsTab::new(cx.focus_handle()),
            runs: Runs::new(cx.focus_handle()),
            links: Links::new(cx.focus_handle()),
            schedules: Schedules::default(),
            toasts: toast_stack(cx),
            menu: (cx.platform() == Platform::Windows).then(|| cx.new(|_| MenuButton::new())),
            warned: Vec::new(),
            waiting: Vec::new(),
            ending: false,
            elevated: is_elevated(),
            window_state,
            window_save: None,
            _subscriptions: subscriptions,
        };
        let notices = [
            SettingsCenter::problems_notice(cx),
            SettingsCenter::font_notice(cx),
        ];
        let notices: Vec<String> = notices
            .into_iter()
            .flatten()
            .chain(SettingsCenter::theme_notices(cx))
            .chain(SettingsCenter::keymap_notice(cx))
            .collect();
        for notice in notices {
            workspace.toast(ToastKind::Error, notice, cx);
        }
        workspace.watch_store(opened, cx);
        workspace.with_shells(|_, _, cx| JobCenter::start(cx), window, cx);
        workspace.open_first(opening, window, cx);
        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            entity
                .update(cx, |this, cx| this.window_should_close(window, cx))
                .unwrap_or(true)
        });
        workspace
    }

    /// Shows a notice at the bottom of the main window.
    ///
    /// # Arguments
    /// * `kind` - Info, success or error.
    /// * `message` - The text.
    /// * `cx` - The view's context.
    pub fn toast(
        &mut self,
        kind: ToastKind,
        message: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let message = message.into();
        self.toasts
            .update(cx, |toasts, cx| toasts.push(kind, message, cx));
    }

    /// Shows a toast, with a button when an action is given.
    ///
    /// # Arguments
    /// * `kind` - Info, success or error.
    /// * `message` - The text.
    /// * `action` - The button text and what it does, if any.
    /// * `cx` - The view's context.
    pub fn toast_with(
        &mut self,
        kind: ToastKind,
        message: String,
        action: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) {
        self.toasts.update(cx, |toasts, cx| match action {
            Some((label, run)) => {
                toasts.push_action(kind, message, label, move |_, cx| run(cx), cx)
            }
            None => toasts.push(kind, message, cx),
        });
    }

    /// Saves the window frame and sidebar width once they stop changing.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn schedule_window_save(&mut self, cx: &mut Context<Self>) {
        self.window_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WINDOW_SAVE_DELAY).await;
            this.update(cx, |this, cx| {
                SettingsCenter::save_window(cx, this.window_state.clone())
            })
            .ok();
        }));
    }

    /// Warns once when the session store could not open, since nothing will be saved.
    ///
    /// # Arguments
    /// * `opened` - The store's reply.
    /// * `cx` - The view's context.
    fn watch_store(
        &self,
        opened: oneshot::Receiver<Result<(), StoreError>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            if matches!(opened.await, Ok(Ok(()))) {
                this.update(cx, |this, cx| this.reload_history(cx)).ok();
                return;
            }
            this.update(cx, |this, cx| {
                let message = cx.tr(Text::HistoryUnavailable);
                this.toasts
                    .update(cx, |toasts, cx| toasts.push(ToastKind::Error, message, cx));
            })
            .ok();
        })
        .detach();
    }

    /// Does something that needs the shells, at once or when the first search for them ends.
    ///
    /// # Arguments
    /// * `work` - What to do.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn with_shells(
        &mut self,
        work: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if Shells::known(cx) {
            work(self, window, cx);
        } else {
            self.waiting.push(Box::new(work));
        }
    }

    /// Opens a session with the preferred shell among those installed now and focuses it.
    ///
    /// # Arguments
    /// * `incognito` - True to keep the session out of the store.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn new_session(&mut self, incognito: bool, window: &mut Window, cx: &mut Context<Self>) {
        Shells::refresh(cx);
        self.open_preferred(None, incognito, window, cx);
    }

    /// Opens a session with the preferred shell among those known and focuses it.
    ///
    /// # Arguments
    /// * `folder` - Where it starts, home when absent.
    /// * `incognito` - True to keep the session out of the store.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn open_preferred(
        &mut self,
        folder: Option<PathBuf>,
        incognito: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.with_shells(
            move |this, window, cx| {
                let shell = shell_catalog(cx).preferred();
                this.open_session_in(folder, shell, incognito, window, cx)
            },
            window,
            cx,
        );
    }

    /// Opens a session with a shell in the home folder and focuses it.
    ///
    /// # Arguments
    /// * `shell` - The shell.
    /// * `incognito` - True to keep the session out of the store.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn open_session(
        &mut self,
        shell: ShellProfile,
        incognito: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_session_in(None, shell, incognito, window, cx);
    }

    /// Opens a session with a shell in a folder and focuses it.
    ///
    /// # Arguments
    /// * `folder` - Where it starts, home when absent.
    /// * `shell` - The shell.
    /// * `incognito` - True to keep the session out of the store.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn open_session_in(
        &mut self,
        folder: Option<PathBuf>,
        shell: ShellProfile,
        incognito: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.ids.next_session();
        let tree = PaneTree::new();
        let key = tree.leaves()[0];
        let uid = if incognito { None } else { recording_uid(cx) };
        let start = PaneStart {
            shell,
            cwd: folder,
            record: uid.is_some(),
        };
        let slot = self.make_pane(id, key, start, window, cx);
        self.sessions.push(Session {
            id,
            tree,
            panes: vec![slot],
            focused: key,
            tracker: None,
            layout_save: None,
            name: None,
            pinned: false,
            incognito,
            run: None,
            remote: None,
        });
        if let Some(uid) = uid {
            self.start_record(id, uid, None, cx);
        }
        self.activate(id, window, cx);
    }

    /// Opens a stored session again: its layout, its blocks read-only and each pane's shell in its last folder.
    ///
    /// # Arguments
    /// * `restored` - The stored session.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn resume_session(
        &mut self,
        restored: RestoredSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let RestoredSession {
            summary,
            tree,
            panes,
            blocks,
            history,
        } = restored;
        let id = self.ids.next_session();
        let catalog = shell_catalog(cx);
        let mut stand_in = None;
        let mut slots = Vec::new();
        for (key, blocks) in pane_blocks(&tree, blocks, RESTORED_LINES) {
            let record = panes.iter().find(|pane| pane.key == key);
            let cwd = record
                .filter(|pane| !pane.cwd.is_empty())
                .map(|pane| PathBuf::from(&pane.cwd));
            let suggestions = record.is_none_or(|pane| pane.suggestions);
            let (shell, replaced) = catalog.reopen(record.map_or("", |pane| &pane.shell));
            if replaced {
                stand_in = Some(shell.name.clone());
            }
            let start = PaneStart {
                shell,
                cwd,
                record: true,
            };
            let slot = self.make_pane(id, key, start, window, cx);
            let commands = history.clone();
            slot.view.update(cx, |pane, cx| {
                pane.restore(blocks, commands);
                pane.set_suggestions(suggestions, cx);
            });
            slots.push(slot);
        }
        let Some(focused) = slots.first().map(|slot| slot.key) else {
            return;
        };
        if let Some(name) = stand_in {
            let notice = format::shell_replaced(cx.language(), &name);
            self.toast(ToastKind::Info, notice, cx);
        }
        let uid = summary.uid;
        self.sessions.push(Session {
            id,
            tree,
            panes: slots,
            focused,
            tracker: Some(Tracker::resume(uid)),
            layout_save: None,
            name: summary.custom_title,
            pinned: summary.pinned,
            incognito: false,
            run: None,
            remote: None,
        });
        if let Some(recorder) = cx.try_global::<Recorder>() {
            recorder.write(move |library| library.set_state(&uid, SessionState::Open, now_ms()));
        }
        self.sync_record(id, cx);
        self.reload_history(cx);
        self.activate(id, window, cx);
    }

    /// Creates the stored session and starts following its changes.
    ///
    /// # Arguments
    /// * `id` - The open session.
    /// * `uid` - Its new stored id.
    /// * `host` - The saved host an ssh session connects to.
    /// * `cx` - The view's context.
    fn start_record(
        &mut self,
        id: SessionId,
        uid: SessionUid,
        host: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self.session(id).map(|session| session.snapshot(cx)) else {
            return;
        };
        let (tracker, row) = Tracker::new(uid, &snapshot, now_ms(), host);
        if let Some(recorder) = cx.try_global::<Recorder>() {
            recorder.write(move |library| library.open(row));
        }
        if let Some(session) = self.session_mut(id) {
            session.tracker = Some(tracker);
        }
        self.sync_record(id, cx);
        self.schedule_reload(cx);
    }

    /// Stores what changed in a recorded session: title, layout, pane folders.
    ///
    /// # Arguments
    /// * `id` - The session.
    /// * `cx` - The view's context.
    fn sync_record(&mut self, id: SessionId, cx: &mut Context<Self>) {
        let Some(snapshot) = self
            .session(id)
            .filter(|session| session.tracker.is_some())
            .map(|session| session.snapshot(cx))
        else {
            return;
        };
        let Some(tracker) = self
            .session_mut(id)
            .and_then(|session| session.tracker.as_mut())
        else {
            return;
        };
        let changes = tracker.changes(snapshot);
        let uid = tracker.uid();
        if changes.is_empty() {
            return;
        }
        if let Some(recorder) = cx.try_global::<Recorder>() {
            recorder.write(move |library| {
                changes
                    .into_iter()
                    .try_for_each(|change| library.update(&uid, change))
            });
        }
    }

    /// Stores the blocks a pane finished, then the session's new state.
    ///
    /// # Arguments
    /// * `id` - The session.
    /// * `key` - The pane.
    /// * `view` - The pane's view.
    /// * `cx` - The view's context.
    fn record_blocks(
        &mut self,
        id: SessionId,
        key: PaneKey,
        view: &Entity<TerminalPane>,
        cx: &mut Context<Self>,
    ) {
        let blocks = view.update(cx, |pane, _| pane.take_finished());
        let Some((uid, remote)) = self.session(id).and_then(|session| {
            let uid = session.tracker.as_ref().map(Tracker::uid)?;
            Some((uid, session.remote.is_some()))
        }) else {
            return;
        };
        let blocks = if remote {
            blocks
        } else {
            let shell = view.read(cx).shell();
            local_blocks(
                shell.kind,
                blocks,
                &AliasBook::aliases_in(cx, shell),
                cx.tr(Text::RemoteOutputNotKept),
            )
        };
        if let Some(recorder) = cx.try_global::<Recorder>() {
            recorder.write(move |library| {
                blocks.into_iter().try_for_each(|(block, branch)| {
                    library.record(&uid, key, block, branch.as_deref(), now_ms())
                })
            });
        }
        self.sync_record(id, cx);
        self.schedule_reload(cx);
    }

    /// Stores a session's layout once its dividers stop moving.
    ///
    /// # Arguments
    /// * `id` - The session.
    /// * `cx` - The view's context.
    fn schedule_layout_save(&mut self, id: SessionId, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LAYOUT_SAVE_DELAY).await;
            this.update(cx, |this, cx| this.sync_record(id, cx)).ok();
        });
        if let Some(session) = self.session_mut(id)
            && session.tracker.is_some()
        {
            session.layout_save = Some(task);
        }
    }

    /// Creates a pane view and follows its events.
    ///
    /// # Arguments
    /// * `session` - The session that owns the pane.
    /// * `key` - The pane's key in the session tree.
    /// * `start` - Its shell, the folder it starts in and whether it is recorded.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The pane slot.
    fn make_pane(
        &mut self,
        session: SessionId,
        key: PaneKey,
        start: PaneStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneSlot {
        self.attach_pane(
            session,
            key,
            move |window, cx| {
                let mut pane = TerminalPane::new(start.shell, start.cwd, window, cx);
                pane.set_recording(start.record);
                pane
            },
            window,
            cx,
        )
    }

    /// Creates a pane view with a builder and follows its events.
    ///
    /// # Arguments
    /// * `session` - The session it belongs to.
    /// * `key` - The pane's key in the session tree.
    /// * `build` - Creates the pane.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The pane slot.
    fn attach_pane(
        &mut self,
        session: SessionId,
        key: PaneKey,
        build: impl FnOnce(&mut Window, &mut Context<TerminalPane>) -> TerminalPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneSlot {
        let view = cx.new(|cx| build(window, cx));
        let subscription = cx.subscribe(&view, move |this, view, event: &PaneEvent, cx| {
            match event {
                PaneEvent::Focused => {
                    this.pane_focused(session, key);
                    this.sync_record(session, cx);
                }
                PaneEvent::TitleChanged | PaneEvent::SuggestionsChanged => {
                    this.sync_record(session, cx)
                }
                PaneEvent::BlocksFinished => this.record_blocks(session, key, &view, cx),
                PaneEvent::ForeignConsole => this.warn_once(Text::ForeignConsole, cx),
                PaneEvent::LimitedShell => this.warn_once(Text::LimitedShell, cx),
                PaneEvent::LineTooLong => {
                    this.toast(ToastKind::Error, cx.tr(Text::CmdLineTooLong), cx)
                }
                PaneEvent::LinesLeft => this.toast(ToastKind::Info, cx.tr(Text::CmdLinesLeft), cx),
                PaneEvent::StatusChanged => {}
            }
            cx.notify();
        });
        PaneSlot {
            key,
            view,
            _subscription: subscription,
        }
    }

    /// Says once why sessions are plain terminals.
    ///
    /// # Arguments
    /// * `reason` - What happened.
    /// * `cx` - The view's context.
    fn warn_once(&mut self, reason: Text, cx: &mut Context<Self>) {
        if !self.warned.contains(&reason) {
            self.warned.push(reason);
            self.toast(ToastKind::Error, cx.tr(reason), cx);
        }
    }

    /// Remembers which pane of a session has keyboard focus.
    ///
    /// # Arguments
    /// * `session` - The session.
    /// * `key` - The pane that took focus.
    fn pane_focused(&mut self, session: SessionId, key: PaneKey) {
        if let Some(session) = self.session_mut(session)
            && session.tree.contains(key)
        {
            session.focused = key;
        }
    }

    /// Finds a session.
    ///
    /// # Arguments
    /// * `id` - The session.
    ///
    /// # Returns
    /// The session, if open.
    fn session(&self, id: SessionId) -> Option<&Session> {
        self.sessions.iter().find(|session| session.id == id)
    }

    /// Finds a session to change it.
    ///
    /// # Arguments
    /// * `id` - The session.
    ///
    /// # Returns
    /// The session, if open.
    fn session_mut(&mut self, id: SessionId) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|session| session.id == id)
    }

    /// Returns the visible session.
    ///
    /// # Returns
    /// The active session, if any.
    fn active_session(&self) -> Option<&Session> {
        let id = self.active?;
        self.sessions.iter().find(|session| session.id == id)
    }

    /// Shows a session and gives its focused terminal keyboard focus.
    ///
    /// # Arguments
    /// * `id` - The session to show.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn activate(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.iter().find(|session| session.id == id) else {
            return;
        };
        self.active = Some(id);
        if let Some(pane) = session.focused_pane() {
            pane.focus_handle(cx).focus(window, cx);
        }
        self.focus_dialog(window, cx);
        cx.notify();
    }

    /// Splits the focused pane of the visible session, starting the same shell in the same folder.
    ///
    /// # Arguments
    /// * `axis` - `Horizontal` puts the new pane on the right, `Vertical` below.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn split(&mut self, axis: SplitAxis, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self
            .active_session()
            .filter(|session| session.run.is_none() && session.remote.is_none())
        else {
            return;
        };
        let (id, target, record) = (session.id, session.focused, session.tracker.is_some());
        let Some(pane) = session.pane(target) else {
            return;
        };
        let pane = pane.read(cx);
        let roomy = pane.bounds().is_none_or(|bounds| match axis {
            SplitAxis::Horizontal => f32::from(bounds.size.width) >= MIN_PANE_WIDTH * 2.0,
            SplitAxis::Vertical => f32::from(bounds.size.height) >= MIN_PANE_HEIGHT * 2.0,
        });
        let start = PaneStart {
            shell: pane.shell().clone(),
            cwd: pane.cwd(),
            record,
        };
        if !roomy {
            return;
        }
        let Some(key) = self
            .session_mut(id)
            .and_then(|session| session.tree.split(target, axis))
        else {
            return;
        };
        let slot = self.make_pane(id, key, start, window, cx);
        let focus = slot.view.focus_handle(cx);
        if let Some(session) = self.session_mut(id) {
            session.panes.push(slot);
            session.focused = key;
        }
        self.sync_record(id, cx);
        focus.focus(window, cx);
        cx.notify();
    }

    /// Closes the focused pane; the last pane closes its session, and no session closes the window.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn close_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active else {
            self.close_window(window, cx);
            return;
        };
        let Some(session) = self.session_mut(id) else {
            return;
        };
        let target = session.focused;
        match session.tree.close(target) {
            CloseOutcome::Closed { focus } => {
                session.panes.retain(|slot| slot.key != target);
                session.focused = focus;
                if let Some(pane) = session.pane(focus) {
                    pane.focus_handle(cx).focus(window, cx);
                }
                self.sync_record(id, cx);
                cx.notify();
            }
            CloseOutcome::Last => self.close_session(id, window, cx),
            CloseOutcome::Missing => {}
        }
    }

    /// Moves keyboard focus to the pane next to the focused one; without one, Windows gives the key to the program.
    ///
    /// # Arguments
    /// * `direction` - Where to look.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn select_pane(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let neighbor = self.active_session().and_then(|session| {
            let key = session.tree.neighbor(session.focused, direction)?;
            session.pane(key)
        });
        match neighbor {
            Some(pane) => pane.focus_handle(cx).focus(window, cx),
            None if cx.platform() == Platform::Windows => cx.propagate(),
            None => {}
        }
    }

    /// Moves a split divider of the visible session while it is dragged.
    ///
    /// # Arguments
    /// * `path` - The branches from the root to the split.
    /// * `axis` - The split axis.
    /// * `event` - The drag move event, with the split's bounds.
    /// * `cx` - The view's context.
    fn drag_divider(
        &mut self,
        path: &[Branch],
        axis: SplitAxis,
        event: &DragMoveEvent<ResizeDrag>,
        cx: &mut Context<Self>,
    ) {
        if event.drag(cx).id != split_drag_id(path) {
            return;
        }
        let bounds = event.bounds;
        let position = event.event.position;
        let (offset, length, minimum) = match axis {
            SplitAxis::Horizontal => (
                position.x - bounds.left(),
                bounds.size.width,
                MIN_PANE_WIDTH,
            ),
            SplitAxis::Vertical => (
                position.y - bounds.top(),
                bounds.size.height,
                MIN_PANE_HEIGHT,
            ),
        };
        let length = f32::from(length);
        if length <= 0.0 {
            return;
        }
        let Some(id) = self.active else {
            return;
        };
        if let Some(session) = self.session_mut(id)
            && session
                .tree
                .set_ratio(path, f32::from(offset) / length, minimum / length)
        {
            self.schedule_layout_save(id, cx);
            cx.notify();
        }
    }

    /// Closes a session, asking first when it shows a job that is still running.
    ///
    /// # Arguments
    /// * `id` - The session to close.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn close_session(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let live = self
            .session(id)
            .and_then(|session| self.session_run(session))
            .is_some_and(|run| run.is_live());
        if live {
            self.ask_run(RunConfirm::Close(id), window, cx);
        } else if !self.ask_close_link(id, window, cx) {
            self.discard_session(id, window, cx);
        }
    }

    /// Closes a session, hanging up its shells, and shows a neighbor.
    ///
    /// # Arguments
    /// * `id` - The session to close.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn discard_session(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        self.seal_link_record(id, cx);
        self.sync_record(id, cx);
        let Some(index) = self.sessions.iter().position(|session| session.id == id) else {
            return;
        };
        let session = self.sessions.remove(index);
        if let Some(uid) = session.run {
            self.run_session_closed(uid);
        }
        if let Some(key) = session.remote {
            self.link_session_closed(key);
        }
        if let (Some(tracker), Some(recorder)) = (&session.tracker, cx.try_global::<Recorder>()) {
            let uid = tracker.uid();
            recorder.write(move |library| library.set_state(&uid, SessionState::Closed, now_ms()));
            self.reload_history(cx);
        }
        if self.active == Some(id) {
            self.active = None;
            let neighbor = self
                .sessions
                .get(index)
                .or_else(|| self.sessions.last())
                .map(|session| session.id);
            match neighbor {
                Some(neighbor) => self.activate(neighbor, window, cx),
                None => self.focus.focus(window, cx),
            }
        }
        cx.notify();
    }

    /// Closes the active session, or the window when no session is open.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active {
            Some(id) => self.close_session(id, window, cx),
            None => self.close_window(window, cx),
        }
    }

    /// Returns the focused pane of the visible session.
    ///
    /// # Returns
    /// The pane, if a session is open.
    fn active_pane(&self) -> Option<&Entity<TerminalPane>> {
        self.active_session().and_then(Session::focused_pane)
    }

    /// Holds terminal resizes while the sidebar animates, then applies the final size.
    ///
    /// # Arguments
    /// * `frozen` - True while the animation runs.
    /// * `cx` - The view's context.
    fn freeze_resizes(&self, frozen: bool, cx: &mut Context<Self>) {
        for slot in self.sessions.iter().flat_map(|session| &session.panes) {
            slot.view
                .update(cx, |pane, cx| pane.set_resize_frozen(frozen, cx));
        }
    }

    /// Opens or closes the sidebar; the terminal takes the keyboard from one that closes.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_open && self.sidebar_focus.contains_focused(window, cx) {
            self.focus_active(window, cx);
        }
        self.slide_sidebar(cx);
    }

    /// Opens or closes the sidebar with the slow motion step.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn slide_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        let duration = Motion::Slow.duration(cx.reduce_motion());
        self.sidebar_animating = !duration.is_zero();
        cx.notify();
        if self.sidebar_animating {
            self.freeze_resizes(true, cx);
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(duration + Duration::from_millis(16))
                    .await;
                this.update(cx, |this, cx| {
                    this.sidebar_animating = false;
                    this.freeze_resizes(false, cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// Shows a tab, opening the sidebar if needed.
    ///
    /// # Arguments
    /// * `tab` - The tab to show.
    /// * `cx` - The view's context.
    fn show_tab(&mut self, tab: SidebarTab, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == SidebarTab::Alias {
            AliasBook::reload(cx);
            self.refresh_rc(cx);
        }
        if tab == SidebarTab::Jobs {
            JobCenter::reload(cx);
        }
        if tab == SidebarTab::Control {
            HostCenter::reload(cx);
            HostCenter::reload_config(cx);
        }
        if !self.sidebar_open {
            self.slide_sidebar(cx);
        }
        cx.notify();
    }

    /// Shows a tab as its shortcut asks; on Windows the keyboard goes there too, unless a dialog has it.
    ///
    /// # Arguments
    /// * `tab` - The tab to show.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn show_tab_by_key(&mut self, tab: SidebarTab, window: &mut Window, cx: &mut Context<Self>) {
        self.show_tab(tab, cx);
        if cx.platform() == Platform::Windows && !dialog_has_keyboard(window) {
            self.focus_tab(window, cx);
        }
    }

    /// Puts the keyboard in the visible tab: on the first field of its open form, on its page or on the search.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn focus_tab(&self, window: &mut Window, cx: &mut Context<Self>) {
        let page = match self.tab {
            SidebarTab::Sessions => None,
            SidebarTab::Alias => self.aliases.name_focus(cx),
            SidebarTab::Control => self.hosts.form.as_ref().map(|form| form.name_focus(cx)),
            SidebarTab::Jobs => match (&self.jobs.form, self.jobs.detail) {
                (Some(form), _) => Some(form.name_focus(cx)),
                (None, Some(_)) => Some(self.sidebar_focus.clone()),
                (None, None) => None,
            },
        };
        page.unwrap_or_else(|| self.search.focus_handle(cx))
            .focus(window, cx);
    }

    /// Moves the keyboard from a control that is gone to what was around it, so that no key is lost.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn recover_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match window.focus_lost_restore_target(cx) {
            Some(around) if around != self.focus => around.focus(window, cx),
            _ => self.focus_active(window, cx),
        }
    }

    /// Walks the sidebar with Tab and goes back to the terminal with Escape, on Windows.
    ///
    /// # Arguments
    /// * `event` - A key that nothing inside the window took.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn walk(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let held = event.keystroke.modifiers;
        if cx.platform() != Platform::Windows || held.control || held.alt || held.platform {
            return;
        }
        match event.keystroke.key.as_str() {
            "tab" if held.shift => window.focus_prev(cx),
            "tab" => window.focus_next(cx),
            "escape" if self.sidebar_focus.contains_focused(window, cx) => {
                self.focus_active(window, cx)
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Runs the create action of the visible tab.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab {
            SidebarTab::Sessions => self.new_session(false, window, cx),
            SidebarTab::Alias => self.open_alias_form(None, window, cx),
            SidebarTab::Jobs => self.open_job_form(Seed::New, window, cx),
            SidebarTab::Control => self.open_host_form(HostSeed::New, window, cx),
        }
    }

    /// Resizes the sidebar while its divider is dragged.
    ///
    /// # Arguments
    /// * `event` - The drag move event.
    /// * `cx` - The view's context.
    fn on_resize(
        &mut self,
        event: &DragMoveEvent<ResizeDrag>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.drag(cx).id != SIDEBAR_DRAG {
            return;
        }
        let proposed = event.event.position.x - event.bounds.left();
        self.sidebar_width = clamp_panel(proposed, size::SIDEBAR_MIN, size::SIDEBAR_MAX);
        self.window_state.sidebar_width = Some(self.sidebar_width.as_f32());
        self.schedule_window_save(cx);
        cx.notify();
    }

    /// Renders the tab title and its create buttons.
    ///
    /// # Arguments
    /// * `action` - The create action's label key.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The header row.
    fn render_sidebar_header(&self, action: Text, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(size::TAB_STRIP))
            .pl(px(spacing::S12 + spacing::S6))
            .pr(px(spacing::S8))
            .child(
                div()
                    .text_size(px(font_size::BASE))
                    .font_weight(FontWeight(font_weight::SEMIBOLD))
                    .text_color(theme.text.primary.hsla())
                    .child(cx.tr(self.tab.label())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::S2))
                    .when(self.tab == SidebarTab::Sessions, |el| {
                        el.child(
                            IconButton::new(
                                "sidebar-new-menu",
                                Icon::ChevronDown,
                                cx.tr(Text::NewSessionOptions),
                            )
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(
                                |this, event: &ClickEvent, _, cx| {
                                    this.open_add_menu(event.position(), cx)
                                },
                            )),
                        )
                    })
                    .child(
                        IconButton::new("sidebar-new", Icon::Plus, cx.tr(action))
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                    ),
            )
            .into_any_element()
    }

    /// Renders the content of the visible tab below the search field.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The tab's list, or its empty state.
    fn render_tab_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        match self.tab {
            SidebarTab::Sessions if !self.sessions.is_empty() || self.history.has_closed() => {
                self.render_sessions(cx)
            }
            SidebarTab::Alias => self.render_aliases(cx),
            SidebarTab::Jobs => self.render_jobs(cx),
            SidebarTab::Control => self.render_hosts(cx),
            SidebarTab::Sessions => self.render_empty_state(cx),
        }
    }

    /// Renders the visible tab's empty state with its create button.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The centered empty state.
    fn render_empty_state(&self, cx: &mut Context<Self>) -> AnyElement {
        let (title, body, action) = self.tab.empty_texts();
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(
                EmptyState::new(self.tab.icon(), cx.tr(title), cx.tr(body)).action(
                    Button::new("sidebar-empty-action", cx.tr(action))
                        .icon(Icon::Plus)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                ),
            )
            .into_any_element()
    }

    /// Renders the sidebar: titlebar row, tab strip, header, search and tab content.
    ///
    /// # Arguments
    /// * `viewport` - The window's width.
    /// * `insets` - The room the window buttons take in the titlebar.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The sidebar, animated while opening or closing.
    fn render_sidebar(
        &mut self,
        viewport: Pixels,
        insets: TitleInsets,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let editing = match self.tab {
            SidebarTab::Jobs => self.jobs.form.is_some(),
            SidebarTab::Control => self.hosts.editing(),
            SidebarTab::Sessions | SidebarTab::Alias => false,
        };
        let width = jobs::drawn_sidebar_width(self.sidebar_width, editing, viewport);
        let width = sidebar_beside_captions(width, viewport, insets);
        let tabs = SidebarTab::ALL
            .iter()
            .map(|tab| TabSpec {
                icon: tab.icon(),
                label: cx.tr(tab.label()).into(),
                shortcut: SettingsCenter::shortcut_label(cx, tab.command()),
            })
            .collect();
        let (_, _, action) = self.tab.empty_texts();
        let entity = cx.entity().downgrade();
        let page = match self.tab {
            SidebarTab::Alias if self.aliases.editing() => Some(self.render_alias_form(cx)),
            SidebarTab::Jobs => self.render_job_page(cx),
            SidebarTab::Control => self.render_host_page(cx),
            SidebarTab::Sessions | SidebarTab::Alias => None,
        };
        let form_open = page.is_some();
        let inner = div()
            .w(width)
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(TITLEBAR_HEIGHT))
                    .pl(px(insets.left.max(spacing::S8)))
                    .pr(px(spacing::S8))
                    .children(self.menu.clone())
                    .child(drag_area("sidebar-titlebar"))
                    .child(
                        IconButton::new("hide-sidebar", Icon::Sidebar, cx.tr(Text::HideSidebar))
                            .size(ButtonSize::Small)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx)),
                            ),
                    ),
            )
            .child({
                let selected = SidebarTab::ALL.iter().position(|tab| *tab == self.tab);
                TabStrip::new("sidebar-tabs", tabs, selected.unwrap_or(0)).on_select(
                    move |index, _, cx| {
                        entity
                            .update(cx, |this, cx| this.show_tab(SidebarTab::ALL[*index], cx))
                            .ok();
                    },
                )
            })
            .children(page)
            .when(!form_open, |el| {
                el.child(self.render_sidebar_header(action, cx))
                    .child(
                        div()
                            .px(px(spacing::S12))
                            .pb(px(spacing::S8))
                            .child(self.search.clone()),
                    )
                    .child(self.render_tab_body(cx))
            });
        let outer = div()
            .when(cx.platform() == Platform::Windows, |el| {
                el.track_focus(&self.sidebar_focus).press_keeps_focus()
            })
            .flex_none()
            .h_full()
            .overflow_hidden()
            .bg(theme.surface[0].hsla())
            .child(inner);
        let open = self.sidebar_open;
        if self.sidebar_animating {
            let (from, to) = if open {
                (0.0, f32::from(width))
            } else {
                (f32::from(width), 0.0)
            };
            let easing = if open {
                CubicBezier::STANDARD
            } else {
                CubicBezier::EXIT
            };
            outer
                .with_animation(
                    ("sidebar-slide", open as u64),
                    Animation::new(Motion::Slow.duration(false))
                        .with_easing(move |t| easing.ease(t)),
                    move |el, delta| el.w(px(from + (to - from) * delta)),
                )
                .into_any_element()
        } else {
            outer.w(width).into_any_element()
        }
    }

    /// Renders the pane tree of the visible session.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The panes and their dividers, or `None` when no session is open.
    fn render_tree(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.active_session()?;
        let root = session.tree.root().clone();
        let panes: Vec<(PaneKey, Entity<TerminalPane>)> = session
            .panes
            .iter()
            .map(|slot| (slot.key, slot.view.clone()))
            .collect();
        let focused = (!session.tree.is_single()).then_some(session.focused);
        let mut path = Vec::new();
        Some(self.render_node(&root, &mut path, &panes, focused, cx))
    }

    /// Renders one node of a pane tree.
    ///
    /// # Arguments
    /// * `node` - The node.
    /// * `path` - The branches from the root to this node.
    /// * `panes` - The views of the session's panes.
    /// * `focused` - The focused pane when several are shown; the others are dimmed.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The pane, or the split with its divider.
    fn render_node(
        &mut self,
        node: &PaneNode,
        path: &mut Vec<Branch>,
        panes: &[(PaneKey, Entity<TerminalPane>)],
        focused: Option<PaneKey>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (axis, ratio, first, second) = match node {
            PaneNode::Leaf(key) => {
                let scrim = cx.theme().background.with_alpha(INACTIVE_SCRIM).hsla();
                let dimmed = focused.is_some_and(|focused| focused != *key);
                let view = panes
                    .iter()
                    .find(|(leaf, _)| leaf == key)
                    .map(|(_, view)| view.clone());
                return div()
                    .relative()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .children(view)
                    .when(dimmed, |el| {
                        el.child(div().absolute().top_0().left_0().size_full().bg(scrim))
                    })
                    .into_any_element();
            }
            PaneNode::Split {
                axis,
                ratio,
                first,
                second,
            } => (*axis, *ratio, first, second),
        };
        path.push(Branch::First);
        let first = self.render_node(first, path, panes, focused, cx);
        path.pop();
        path.push(Branch::Second);
        let second = self.render_node(second, path, panes, focused, cx);
        path.pop();
        let owned_path = path.clone();
        let id = split_drag_id(path);
        let container = div()
            .id(id.clone())
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .on_drag_move(cx.listener(move |this, event, _, cx| {
                this.drag_divider(&owned_path, axis, event, cx)
            }));
        match axis {
            SplitAxis::Horizontal => container
                .flex_row()
                .child(
                    div()
                        .flex_none()
                        .h_full()
                        .min_w_0()
                        .w(relative(ratio))
                        .child(first),
                )
                .child(ResizeHandle::new(id, Axis::Horizontal))
                .child(div().flex_1().h_full().min_w_0().child(second))
                .into_any_element(),
            SplitAxis::Vertical => container
                .flex_col()
                .child(
                    div()
                        .flex_none()
                        .w_full()
                        .min_h_0()
                        .h(relative(ratio))
                        .child(first),
                )
                .child(ResizeHandle::new(id, Axis::Vertical))
                .child(div().flex_1().w_full().min_h_0().child(second))
                .into_any_element(),
        }
    }

    /// Renders the title-bar button that shows an update is on offer, arriving or ready.
    ///
    /// # Arguments
    /// * `insets` - The room the window buttons take in the titlebar.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The button at the bar's right edge, or `None` when there is nothing to show or this copy cannot update itself.
    fn render_update_button(
        &self,
        insets: TitleInsets,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if UpdateCenter::refusal(cx).is_some() {
            return None;
        }
        let language = cx.language();
        let button = match UpdateCenter::state(cx) {
            UpdateState::Available(_) => Button::new("titlebar-update", cx.tr(Text::UpdateNow))
                .variant(ButtonVariant::Primary)
                .icon(Icon::Update)
                .on_click(|_, _, cx| UpdateCenter::update(cx)),
            UpdateState::Downloading { release, received } => Button::new(
                "titlebar-update",
                format::update_downloading(language, *received, release.asset.size),
            )
            .on_click(|_, _, cx| settings_window::open_updates(cx)),
            UpdateState::Verifying(release) => Button::new(
                "titlebar-update",
                format::update_downloading(language, release.asset.size, release.asset.size),
            )
            .on_click(|_, _, cx| settings_window::open_updates(cx)),
            UpdateState::Ready { .. } => {
                Button::new("titlebar-update", cx.tr(Text::RestartToUpdate))
                    .variant(ButtonVariant::Primary)
                    .icon(Icon::Update)
                    .on_click(|_, _, cx| UpdateCenter::restart(cx))
            }
            _ => return None,
        };
        Some(
            div()
                .when(cx.platform() == Platform::Windows, |el| el.occlude())
                .absolute()
                .top_0()
                .bottom_0()
                .right(px(spacing::S8 + insets.right))
                .flex()
                .items_center()
                .child(button.size(ButtonSize::Small))
                .into_any_element(),
        )
    }

    /// Renders the pane area placeholder with its titlebar row.
    ///
    /// # Arguments
    /// * `insets` - The room the window buttons take in the titlebar.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The pane area.
    fn render_pane(&mut self, insets: TitleInsets, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let collapsed = !self.sidebar_open && !self.sidebar_animating;
        let pane = self.active_pane().cloned();
        let title = pane
            .as_ref()
            .map(|pane| pane.read(cx).title(cx))
            .unwrap_or_else(|| cx.tr(Text::AppName).to_string());
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(TITLEBAR_HEIGHT))
                    .pl(px(spacing::S8))
                    .pr(px(spacing::S8 + insets.right))
                    .border_b_1()
                    .border_color(theme.border.subtle.hsla())
                    .when(collapsed, |el| {
                        el.pl(px(insets.left.max(spacing::S8)))
                            .children(self.menu.clone())
                            .child(
                                IconButton::new(
                                    "show-sidebar",
                                    Icon::Sidebar,
                                    cx.tr(Text::ShowSidebar),
                                )
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.toggle_sidebar(window, cx),
                                )),
                            )
                    })
                    .child(
                        drag_area("pane-titlebar")
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(spacing::S8))
                            .min_w_0()
                            .text_size(px(font_size::SM))
                            .text_color(theme.text.tertiary.hsla())
                            .children(self.elevated.then(|| administrator_mark(cx)))
                            .child(title_text(title)),
                    )
                    .when(collapsed, |el| el.child(div().w(px(size::CONTROL_SM))))
                    .relative()
                    .children(self.render_update_button(insets, cx)),
            )
            .children(self.render_run_header(cx))
            .child(match self.render_tree(cx) {
                Some(tree) => div().flex_1().min_h_0().child(tree).into_any_element(),
                None => div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        EmptyState::new(
                            Icon::Terminal,
                            cx.tr(Text::PaneWelcomeTitle),
                            cx.tr(Text::PaneWelcomeBody),
                        )
                        .logo()
                        .action(
                            Button::new("pane-new-session", cx.tr(Text::NewSession))
                                .variant(ButtonVariant::Primary)
                                .icon(Icon::Plus)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.new_session(false, window, cx)
                                })),
                        ),
                    )
                    .into_any_element(),
            })
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        trace::presented("frame", window, cx);
        let theme = cx.theme().clone();
        let room = window.viewport_size();
        let viewport = room.width;
        let insets = title_insets(window);
        let show_sidebar = self.sidebar_open || self.sidebar_animating;
        let show_handle = self.sidebar_open && !self.sidebar_animating;
        div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .press_keeps_focus()
            .on_action(
                cx.listener(|this, _: &ToggleSidebar, window, cx| this.toggle_sidebar(window, cx)),
            )
            .on_key_down(cx.listener(Self::walk))
            .on_action(cx.listener(|this, _: &ShowSessions, window, cx| {
                this.show_tab_by_key(SidebarTab::Sessions, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowJobs, window, cx| {
                this.show_tab_by_key(SidebarTab::Jobs, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowControl, window, cx| {
                this.show_tab_by_key(SidebarTab::Control, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowAlias, window, cx| {
                this.show_tab_by_key(SidebarTab::Alias, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &NewSession, window, cx| this.new_session(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &NewIncognitoSession, window, cx| {
                this.new_session(true, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &CloseSession, window, cx| this.close_active(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| this.close_pane(window, cx)))
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
                this.split(SplitAxis::Horizontal, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
                this.split(SplitAxis::Vertical, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectPaneLeft, window, cx| {
                this.select_pane(Direction::Left, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectPaneRight, window, cx| {
                this.select_pane(Direction::Right, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectPaneAbove, window, cx| {
                this.select_pane(Direction::Up, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectPaneBelow, window, cx| {
                this.select_pane(Direction::Down, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ResetAllData, window, cx| this.ask_reset(window, cx)))
            .on_action(
                cx.listener(|this, _: &CloseWindow, window, cx| this.close_window(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Quit, window, cx| this.request_quit(window, cx)))
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .on_action(|_: &ToggleFullScreen, window, _| window.toggle_fullscreen())
            .on_action(cx.listener(|this, _: &OpenAppMenu, window, cx| {
                if let Some(menu) = this.menu.as_ref().filter(|_| !dialog_has_keyboard(window)) {
                    menu.update(cx, |menu, cx| menu.show(window, cx));
                }
            }))
            .on_drag_move(cx.listener(Self::on_resize))
            .relative()
            .size_full()
            .flex()
            .bg(theme.background.hsla())
            .text_color(theme.text.primary.hsla())
            .text_size(px(font_size::BASE))
            .when(show_sidebar, |el| {
                el.child(self.render_sidebar(viewport, insets, cx))
            })
            .when(show_handle, |el| {
                el.child(ResizeHandle::new(SIDEBAR_DRAG, Axis::Horizontal))
            })
            .when(!show_handle && show_sidebar, |el| {
                el.child(
                    div()
                        .w(px(size::HAIRLINE))
                        .h_full()
                        .bg(theme.border.subtle.hsla()),
                )
            })
            .child(self.render_pane(insets, cx))
            .children(self.render_overlays(room.height, cx))
            .child(self.toasts.clone())
            .child(CaptionButtons)
    }
}

/// Draws an id for a new recorded session when the store runs.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// The id, or `None` without a store or a random source.
fn recording_uid(cx: &App) -> Option<SessionUid> {
    cx.try_global::<Recorder>()?;
    new_uid().ok()
}

/// Replaces the output of blocks that ran a remote program with a notice, for a normal session.
///
/// # Arguments
/// * `kind` - The shell that ran them.
/// * `blocks` - The finished blocks with their branch.
/// * `aliases` - Rustle's aliases, so an alias to `ssh` counts too.
/// * `notice` - The line stored in place of remote output.
///
/// # Returns
/// The blocks to store.
fn local_blocks(
    kind: ShellKind,
    blocks: Vec<(Block, Option<String>)>,
    aliases: &[Alias],
    notice: &str,
) -> Vec<(Block, Option<String>)> {
    let alias = |name: &str| {
        aliases
            .iter()
            .find(|alias| same_name(kind, &alias.name, name))
            .map(|alias| alias.value.clone())
    };
    blocks
        .into_iter()
        .map(|(block, branch)| {
            if runs_remote_in(kind, &block.info.command, &alias) {
                (without_output(&block, notice), branch)
            } else {
                (block, branch)
            }
        })
        .collect()
}

/// Reads where the window is, to open it there next time.
///
/// # Arguments
/// * `window` - The main window.
/// * `cx` - Application context.
///
/// # Returns
/// The windowed frame, the one before full screen or zoom included, and its display; `None` without a display or while minimised.
fn saved_window(window: &Window, cx: &App) -> Option<SavedWindow> {
    if window.bounds().origin.x.as_f32() * window.scale_factor() <= MINIMIZED_X {
        return None;
    }
    let bounds = match window.window_bounds() {
        WindowBounds::Windowed(bounds)
        | WindowBounds::Maximized(bounds)
        | WindowBounds::Fullscreen(bounds) => bounds,
    };
    let display = window.display(cx)?.uuid().ok()?.to_string();
    Some(SavedWindow {
        frame: Frame {
            x: bounds.origin.x.as_f32(),
            y: bounds.origin.y.as_f32(),
            width: bounds.size.width.as_f32(),
            height: bounds.size.height.as_f32(),
        },
        display: Some(display),
        maximized: matches!(window.window_bounds(), WindowBounds::Maximized(_)),
    })
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use rustle_alias::AliasShell;
    use rustle_term::{BlockId, BlockInfo, BlockKind, FrozenLine};

    use super::*;

    fn block(kind: BlockKind, command: &str) -> Block {
        Block {
            info: BlockInfo {
                id: BlockId(1),
                kind,
                command: command.to_string(),
                cwd: "/tmp".to_string(),
                exit: Some(0),
                started: SystemTime::UNIX_EPOCH,
                duration: None,
            },
            lines: vec![FrozenLine::notice("prod$ cat token")],
        }
    }

    fn output(blocks: &[(Block, Option<String>)]) -> Vec<String> {
        blocks
            .iter()
            .map(|(block, _)| block.lines[0].text().to_string())
            .collect()
    }

    #[test]
    fn a_normal_session_keeps_the_command_of_a_remote_block_but_not_its_output() {
        let aliases = [Alias {
            name: "prod".to_string(),
            value: "ssh deploy@prod".to_string(),
            description: None,
            shells: Vec::new(),
        }];
        let blocks = vec![
            (
                block(BlockKind::Command, "ssh prod"),
                Some("main".to_string()),
            ),
            (block(BlockKind::Command, "prod"), None),
            (block(BlockKind::Command, "git push"), None),
            (block(BlockKind::Command, "sshfs prod:/ /mnt"), None),
            (block(BlockKind::Process, "ssh prod"), None),
        ];
        let kept = local_blocks(
            ShellKind::Zsh,
            blocks,
            &aliases,
            "Remote output is not kept",
        );
        assert_eq!(
            output(&kept),
            [
                "Remote output is not kept",
                "Remote output is not kept",
                "prod$ cat token",
                "prod$ cat token",
                "Remote output is not kept",
            ]
        );
        assert_eq!(kept[0].0.info.command, "ssh prod");
        assert_eq!(kept[0].0.info.exit, Some(0));
        assert_eq!(kept[0].1.as_deref(), Some("main"));
    }

    #[test]
    fn an_alias_to_ssh_is_remote_in_any_case_where_the_shell_runs_it_so() {
        let aliases = [Alias::new("prod", "ssh deploy@prod", None).in_shells(&AliasShell::ALL)];
        let stored = |kind, line| {
            let blocks = vec![(block(BlockKind::Command, line), None)];
            output(&local_blocks(kind, blocks, &aliases, "not kept"))
        };
        for line in ["prod", "Prod", "PROD uptime"] {
            assert_eq!(stored(ShellKind::PowerShell, line), ["not kept"], "{line}");
            assert_eq!(stored(ShellKind::Cmd, line), ["not kept"], "{line}");
        }
        for kind in [ShellKind::Bash, ShellKind::Zsh] {
            assert_eq!(stored(kind, "prod"), ["not kept"]);
            assert_eq!(stored(kind, "Prod"), ["prod$ cat token"]);
        }
    }
}
