mod cmd;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable,
    FontWeight, HighlightStyle, IntoElement, KeyDownEvent, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render,
    ScrollEvent, Size, Styled, StyledText, Subscription, Task, UTF16Selection, UnderlineStyle,
    Window, div, point, prelude::*, px,
};
use rustle_core::format;
use rustle_core::i18n::Text;
use rustle_core::metrics::{font_size, radius, spacing};
use rustle_core::path_style;
use rustle_core::platform::Platform;
use rustle_core::ports::SystemPreferences;
use rustle_core::settings::CursorStyle;
use rustle_core::shell::{MarkerKind, NONCE_VARIABLE, ShellMarker};
use rustle_core::theme::Theme;
use rustle_editor::complete::{Commands, Kind};
use rustle_editor::{Motion, byte_to_utf16, utf16_to_byte, width};
use rustle_pty::{PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec, login_argv0};
use rustle_session::recordable;
use rustle_shell::{
    ALIASES_VARIABLE, CommandIndex, Delivery, LaunchRequest, PathExt, ShellKind, ShellMetadata,
    ShellProfile, USER_ZDOTDIR_VARIABLE, deliver, launch, run_file, sanitize,
};
use rustle_term::{
    Block, BlockId, GridSize, Link, Modes, MouseAction, MouseButton as TermButton, MouseEvent,
    OutputFeed, Palette, Phase, ScrollTarget, SelectionKind, SharedTerminal, Side, Terminal,
    TerminalEvent, ViewportPoint, encode_alternate_scroll, encode_mouse,
};
use rustle_ui::button::{Button, ButtonSize, ButtonVariant, IconButton};
use rustle_ui::icon::{Icon, IconView};
use rustle_ui::input;
use rustle_ui::overlay::{MenuAction, MenuEntry, PopoverMenu};
use rustle_ui::state::{ToHsla, UiExt, UiState};

use crate::aliases::{AliasBook, alias_file, described, with_managed};
use crate::jobs::runner::RunHandle;
use crate::logs;
use crate::platform::{PLATFORM, Preferences, SCREEN_OWNER, app_dirs, has_own_console, home_dir};
use crate::remote::connection::ConnectionHandle;
use crate::shells::{shell_name, wants_blocks};
use crate::trace;
use crate::{HOOK_VARIABLES, TEST_SHELL_VARIABLE};

use super::blocks::{self, BlockLink, BlockView, Composition, Interaction, Labels, git_branch};
use super::command::{CommandLine, SearchView, clean};
use super::element::TerminalElement;
use super::generators;
use super::key_record;
use super::keys::{
    EditKey, context, copied_text, editor_key, ends_with_eof, modifiers, opens_links, pressed_key,
};
use super::metrics::{FrameStats, PaneLayout};
use super::names::CommandNames;
use super::open::open_link;
use super::paths::{folder_of_disk, local_folders};
use super::shell::{
    install_integration, nonce, read_history, readable_title, run_path, shield_user_files,
    start_shell, terminal_variables, write_run_file,
};
use super::wake::{self, Wake};
use super::{
    ClearBuffer, ScrollPageDown, ScrollPageUp, ScrollToBottom, ScrollToTop, TerminalSettings,
    cursor_shape,
};

const HISTORY_LINES: usize = 10_000;
const MIN_FRAME_INTERVAL: Duration = Duration::from_micros(3_333);
const RESIZE_INTERVAL: Duration = Duration::from_millis(33);
const STATS_REFRESH: Duration = Duration::from_secs(1);
const CURSOR_BLINK: Duration = Duration::from_millis(530);
const MAX_WHEEL_REPORTS: i32 = 12;
const INITIAL_GRID: GridSize = GridSize {
    columns: 80,
    rows: 24,
    cell_width: 8,
    cell_height: 16,
};
pub(crate) const REMOVED_ENV: [&str; 11] = [
    "COLUMNS",
    "LINES",
    "TERM_SESSION_ID",
    "TMUX",
    "TMUX_PANE",
    "ITERM_SESSION_ID",
    "ITERM_PROFILE",
    "LC_TERMINAL",
    "LC_TERMINAL_VERSION",
    "VTE_VERSION",
    "WINDOWID",
];
const INTEGRATION_VARIABLES: [&str; 3] = [USER_ZDOTDIR_VARIABLE, ALIASES_VARIABLE, NONCE_VARIABLE];
pub(crate) const LOCALE_VARIABLES: [&str; 3] = ["LANG", "LC_ALL", "LC_CTYPE"];
const EOF: u8 = 0x04;
const GIT_BASH: &str = "git-bash";
const INTERRUPT: u8 = 0x03;
const SEARCH_ROWS: usize = 8;
const SEARCH_MAX_WIDTH: f32 = 720.0;
const SEARCH_ICON: f32 = 14.0;
const CARET_WIDTH: f32 = 1.5;
const MENU_ROWS: usize = 8;
const MENU_MAX_WIDTH: f32 = 560.0;
const MENU_ICON: f32 = 14.0;
const TOGGLE_SIZE: f32 = 24.0;
const FALLBACK_LOCALE: &str = "en_US.UTF-8";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneStatus {
    Starting,
    Running,
    Exited(i32),
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneEvent {
    TitleChanged,
    SuggestionsChanged,
    StatusChanged,
    Focused,
    BlocksFinished,
    ForeignConsole,
    LimitedShell,
    LineTooLong,
    LinesLeft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Delivered {
    Sent,
    NotYet,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImeState {
    pub text: String,
    pub selection: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Menu {
    Link(String),
    Block(BlockId),
}

#[derive(Default)]
struct MouseState {
    selecting: bool,
    editing: bool,
    reported: Option<TermButton>,
    last_report: Option<ViewportPoint>,
    hover: Option<ViewportPoint>,
    wheel_lines: f32,
}

enum Channel {
    Pty(PtyHandle),
    Run(RunHandle),
    Remote(ConnectionHandle),
}

#[derive(Default)]
struct ResizeState {
    applied: Option<GridSize>,
    applied_at: Option<Instant>,
    pending: Option<GridSize>,
    timer: Option<Task<()>>,
    frozen: bool,
}

pub struct TerminalPane {
    terminal: SharedTerminal,
    channel: Option<Channel>,
    run: bool,
    focus: FocusHandle,
    shell: ShellProfile,
    title: Option<String>,
    status: PaneStatus,
    ime: Option<ImeState>,
    hovered_link: Option<Link>,
    menu: Option<(Point<Pixels>, Menu)>,
    block_link: Option<BlockLink>,
    home: String,
    mouse: MouseState,
    view: BlockView,
    layout: Option<PaneLayout>,
    resize: ResizeState,
    frames: FrameStats,
    sync_timer: Option<Task<()>>,
    settle_timer: Option<Task<()>>,
    stats_timer: Option<Task<()>>,
    blink_timer: Option<Task<()>>,
    caret_visible: bool,
    has_focus: bool,
    cursor_style: CursorStyle,
    grace_timer: Option<Task<()>>,
    index_task: Option<Task<()>>,
    history_task: Option<Task<()>>,
    generator_tasks: HashMap<Vec<String>, Task<()>>,
    search_above: bool,
    completions_above: bool,
    search_anchor: Option<Point<Pixels>>,
    command: CommandLine,
    start_cwd: Option<PathBuf>,
    recording: bool,
    recorded_through: u64,
    finished: Vec<(Block, Option<String>)>,
    restored: Option<Vec<Block>>,
    typed_later: Option<String>,
    typed_early: Vec<u8>,
    run_file: Option<PathBuf>,
    plain: bool,
    launch: Option<Task<()>>,
    io: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PaneEvent> for TerminalPane {}

impl Focusable for TerminalPane {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Returns the id of the newest finished block.
///
/// # Arguments
/// * `terminal` - The terminal.
///
/// # Returns
/// The id, or 0 before any block finished.
fn last_block_id(terminal: &Terminal) -> u64 {
    terminal.blocks().last().map_or(0, |block| block.info.id.0)
}

/// Picks the menu icon for a kind of suggestion.
///
/// # Arguments
/// * `kind` - What the suggestion is.
///
/// # Returns
/// The icon.
fn kind_icon(kind: Kind) -> Icon {
    match kind {
        Kind::Subcommand => Icon::ChevronRight,
        Kind::Value => Icon::Value,
        Kind::Folder => Icon::Folder,
        Kind::File => Icon::File,
        Kind::Option => Icon::Flag,
        Kind::Alias => Icon::Alias,
        Kind::Function => Icon::Function,
        Kind::Keyword => Icon::Keyword,
        Kind::Command | Kind::Builtin => Icon::Terminal,
    }
}

/// Measures the part of a menu label that matches the typed word, ignoring ASCII case.
///
/// # Arguments
/// * `label` - The shown label.
/// * `query` - The typed word; for paths only the part after the last separator matches file names.
///
/// # Returns
/// The matched byte length, or `None`.
fn matched(label: &str, query: &str) -> Option<usize> {
    let (_, name) = path_style::split(PLATFORM, query);
    [query, name]
        .into_iter()
        .find(|part| {
            !part.is_empty()
                && label
                    .get(..part.len())
                    .is_some_and(|head| head.eq_ignore_ascii_case(part))
        })
        .map(str::len)
}

/// Builds the terminal palette from the UI theme.
///
/// # Arguments
/// * `theme` - The active theme.
///
/// # Returns
/// ANSI colors, foreground, background, the accent cursor and the link color.
pub fn palette(theme: &Theme) -> Palette {
    Palette {
        ansi: theme.ansi,
        foreground: theme.foreground,
        background: theme.background,
        cursor: theme.accent,
        link: theme.link,
    }
}

/// Picks a UTF-8 locale for shells started without one, as GUI apps on macOS are.
///
/// # Returns
/// `<region locale>.UTF-8` when the system has it, else `en_US.UTF-8`.
pub(crate) fn default_locale() -> String {
    Preferences
        .locale_identifier()
        .map(|identifier| format!("{identifier}.UTF-8"))
        .filter(|locale| Path::new("/usr/share/locale").join(locale).exists())
        .unwrap_or_else(|| FALLBACK_LOCALE.to_string())
}

/// Builds the environment added to every shell.
///
/// # Arguments
/// * `folder` - The folder the shell starts in.
///
/// # Returns
/// Terminal identification variables plus, on macOS, a locale when none is inherited.
fn session_env(folder: &Path) -> Vec<(String, String)> {
    let mut env = terminal_variables(PLATFORM, folder);
    if PLATFORM == Platform::MacOs
        && LOCALE_VARIABLES
            .iter()
            .all(|name| std::env::var_os(name).is_none_or(|value| value.is_empty()))
    {
        env.push(("LANG".to_string(), default_locale()));
    }
    env
}

/// Creates the terminal of a shell.
///
/// # Arguments
/// * `size` - The grid size.
/// * `theme` - The active theme.
///
/// # Returns
/// An empty terminal.
fn shell_terminal(size: GridSize, theme: &Theme) -> SharedTerminal {
    let terminal = Terminal::new(size, palette(theme), HISTORY_LINES);
    SharedTerminal::new(terminal.with_owner(SCREEN_OWNER))
}

/// Converts a terminal grid size to a PTY window size.
///
/// # Arguments
/// * `size` - The grid size.
///
/// # Returns
/// The same dimensions for `TIOCSWINSZ`.
fn pty_size(size: GridSize) -> PtySize {
    PtySize {
        cols: size.columns,
        rows: size.rows,
        cell_width: size.cell_width,
        cell_height: size.cell_height,
    }
}

impl Channel {
    /// Sends bytes to the program behind the pane.
    ///
    /// # Arguments
    /// * `bytes` - The bytes.
    fn write(&self, bytes: Vec<u8>) {
        match self {
            Channel::Pty(pty) => {
                pty.write(bytes);
            }
            Channel::Run(run) => run.write(bytes),
            Channel::Remote(remote) => remote.write(bytes),
        }
    }

    /// Resizes the program's terminal.
    ///
    /// # Arguments
    /// * `size` - The new grid size.
    fn resize(&self, size: GridSize) {
        match self {
            Channel::Pty(pty) => {
                pty.resize(pty_size(size)).ok();
            }
            Channel::Run(run) => run.resize(size),
            Channel::Remote(remote) => remote.resize(size),
        }
    }

    /// Clears the screen of the shell's console host as a plain terminal clears its own.
    fn clear(&self) {
        if let Channel::Pty(pty) = self {
            pty.clear();
        }
    }
}

impl ResizeState {
    /// Resizes the grid and the program's terminal, and records it in the frame trace.
    ///
    /// # Arguments
    /// * `size` - The new grid size.
    /// * `terminal` - The grid.
    /// * `channel` - The program, once it runs.
    fn apply(&mut self, size: GridSize, terminal: &SharedTerminal, channel: Option<&Channel>) {
        terminal.lock().resize(size);
        if let Some(channel) = channel {
            channel.resize(size);
        }
        trace::frame(format_args!("resize {}x{}", size.columns, size.rows));
        self.applied = Some(size);
        self.applied_at = Some(Instant::now());
    }
}

impl TerminalPane {
    /// Creates a pane; the shell starts once the first layout gives it a size.
    ///
    /// # Arguments
    /// * `shell` - The shell it runs.
    /// * `cwd` - The folder the shell starts in; home when absent or gone.
    /// * `window` - The window hosting the pane.
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// The pane.
    pub fn new(
        shell: ShellProfile,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let terminal = shell_terminal(INITIAL_GRID, cx.theme());
        let mut pane = Self::build(terminal, &shell.name, window, cx);
        pane.shell = shell;
        pane.start_cwd = cwd;
        pane
    }

    /// Creates a pane that shows a job run and sends the keys to its running step.
    ///
    /// # Arguments
    /// * `run` - The run.
    /// * `name` - The job's name, the pane's title while the step sets none.
    /// * `window` - The window hosting the pane.
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// The pane; it spawns nothing.
    pub fn for_run(
        run: RunHandle,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut pane = Self::build(run.terminal(), name, window, cx);
        pane.shell.program = run.program().to_path_buf();
        pane.channel = Some(Channel::Run(run));
        pane.run = true;
        pane.status = PaneStatus::Running;
        pane
    }

    /// Creates a pane that shows an ssh connection and sends the keys to it.
    ///
    /// # Arguments
    /// * `remote` - The connection.
    /// * `name` - The host's name, the pane's title while ssh sets none.
    /// * `window` - The window hosting the pane.
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// The pane; it spawns nothing.
    pub fn for_host(
        remote: ConnectionHandle,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut pane = Self::build(remote.terminal(), name, window, cx);
        pane.channel = Some(Channel::Remote(remote));
        pane.run = true;
        pane.status = PaneStatus::Running;
        pane
    }

    /// Creates a pane that shows a stored run's output and runs nothing.
    ///
    /// # Arguments
    /// * `terminal` - The terminal holding the run's blocks.
    /// * `name` - The job's name, shown as the pane's title.
    /// * `window` - The window hosting the pane.
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// The pane; keys typed into it go nowhere.
    pub fn for_log(
        terminal: SharedTerminal,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut pane = Self::build(terminal, name, window, cx);
        pane.run = true;
        pane.status = PaneStatus::Exited(0);
        pane
    }

    /// Creates a pane over a terminal.
    ///
    /// # Arguments
    /// * `terminal` - The terminal it shows.
    /// * `name` - The pane's title while the program sets none.
    /// * `window` - The window hosting the pane.
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// The pane, not started.
    fn build(
        terminal: SharedTerminal,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let settings = TerminalSettings::get(cx);
        let subscriptions = vec![
            cx.observe_global::<UiState>(|this: &mut Self, cx| {
                let palette = palette(cx.theme());
                this.terminal.lock().set_palette(palette);
                cx.notify();
            }),
            cx.observe_global::<AliasBook>(|this: &mut Self, cx| this.refresh_index(cx)),
            cx.observe_global::<CommandNames>(|this: &mut Self, cx| {
                if this.command.kind() == ShellKind::PowerShell {
                    this.refresh_index(cx);
                }
            }),
            cx.observe_global::<TerminalSettings>(|this: &mut Self, cx| {
                this.arm_stats_refresh(cx);
                this.settings_changed(cx);
                cx.notify();
            }),
            cx.on_focus_in(&focus, window, |this, window, cx| {
                this.focus_changed(window.is_window_active(), cx);
                cx.emit(PaneEvent::Focused);
            }),
            cx.on_focus_out(&focus, window, |this, _, _, cx| {
                this.focus_changed(false, cx)
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                let focused = this.focus.is_focused(window) && window.is_window_active();
                this.focus_changed(focused, cx);
            }),
        ];
        let shell = ShellProfile {
            id: name.to_string(),
            kind: ShellKind::Other,
            program: PathBuf::new(),
            args: Vec::new(),
            name: name.to_string(),
        };
        let mut pane = Self {
            terminal,
            channel: None,
            run: false,
            focus,
            shell,
            title: None,
            status: PaneStatus::Starting,
            ime: None,
            hovered_link: None,
            menu: None,
            block_link: None,
            home: home_dir().to_string_lossy().into_owned(),
            mouse: MouseState::default(),
            view: BlockView::default(),
            layout: None,
            resize: ResizeState::default(),
            frames: FrameStats::default(),
            sync_timer: None,
            settle_timer: None,
            stats_timer: None,
            blink_timer: None,
            caret_visible: true,
            has_focus: false,
            cursor_style: settings.cursor.terminal,
            grace_timer: None,
            index_task: None,
            history_task: None,
            generator_tasks: HashMap::new(),
            search_above: true,
            completions_above: true,
            search_anchor: None,
            command: CommandLine::new(ShellKind::Other),
            start_cwd: None,
            recording: false,
            recorded_through: 0,
            finished: Vec::new(),
            restored: None,
            typed_later: None,
            typed_early: Vec::new(),
            run_file: None,
            plain: false,
            launch: None,
            io: None,
            _subscriptions: subscriptions,
        };
        pane.terminal
            .lock()
            .set_default_cursor(cursor_shape(settings.cursor.terminal));
        pane.arm_stats_refresh(cx);
        pane.follow_folders(cx);
        pane
    }

    /// Refreshes the suggestions and the marks of unknown commands when a folder that took long was read.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn follow_folders(&mut self, cx: &mut Context<Self>) {
        let mut arrivals = self.command.read_folders_aside();
        cx.spawn(async move |this, cx| {
            while let Some(changed) = arrivals.next().await {
                let followed = this.update(cx, |this, cx| {
                    let waiting = this.command.folder_arrived(changed);
                    if let Some(explicit) = waiting {
                        this.suggest(explicit, cx);
                    }
                    if changed || waiting.is_some() {
                        cx.notify();
                    }
                });
                if followed.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Returns the folder the shell is in, or the last one it was in, or the folder it started in.
    ///
    /// # Returns
    /// The path, or `None` before the shell reports one for a pane started at home.
    pub fn cwd(&self) -> Option<PathBuf> {
        let reported = self.terminal.lock().cwd().to_string();
        folder_of_disk(PLATFORM, &reported).or_else(|| self.start_cwd.clone())
    }

    /// Returns where the relative paths of a line start.
    ///
    /// # Returns
    /// The shell's folder; an empty path while PowerShell is somewhere that is no folder, such as the registry.
    fn paths_start(&self) -> PathBuf {
        let reported = self.terminal.lock().cwd().to_string();
        if !reported.is_empty() && folder_of_disk(PLATFORM, &reported).is_none() {
            return PathBuf::new();
        }
        self.cwd().unwrap_or_else(|| PathBuf::from(&self.home))
    }

    /// Returns the shell the pane runs.
    ///
    /// # Returns
    /// The shell; only its name says something for a job run or a connection.
    pub fn shell(&self) -> &ShellProfile {
        &self.shell
    }

    /// Starts or stops handing finished blocks over for recording; blocks already shown are skipped.
    ///
    /// # Arguments
    /// * `recording` - True to collect blocks that finish from now on.
    pub fn set_recording(&mut self, recording: bool) {
        self.recording = recording;
        self.finished.clear();
        self.recorded_through = last_block_id(&self.terminal.lock());
    }

    /// Tells whether the pane suggests while typing.
    ///
    /// # Returns
    /// True when the menu, ghost text and generators are on.
    pub fn suggestions(&self) -> bool {
        self.command.suggestions()
    }

    /// Puts text in the command editor in place of what it holds, undoably, focuses the pane and suggests.
    ///
    /// # Arguments
    /// * `text` - The text to type.
    /// * `window` - The window hosting the pane.
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// False when the editor is not taking input, such as while a command runs.
    pub fn type_command(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.editor_active() || self.command.searching() {
            return false;
        }
        self.replace_editor_text(text, cx);
        self.focus.focus(window, cx);
        true
    }

    /// Types text into the command editor once the shell first waits for a command.
    ///
    /// # Arguments
    /// * `text` - The text to type.
    pub fn type_when_ready(&mut self, text: &str) {
        self.typed_later = Some(text.to_string());
    }

    /// Replaces the editor text as one undoable edit and refreshes the suggestions.
    ///
    /// # Arguments
    /// * `text` - The new text.
    /// * `cx` - The pane's context.
    fn replace_editor_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let length = self.command.input().text().len();
        self.command.input_mut().replace(0..length, text);
        self.menu = None;
        self.suggest(false, cx);
        self.view.scroll_to_bottom();
        cx.notify();
    }

    /// Returns the aliases the shell reported at its last prompt.
    ///
    /// # Returns
    /// Name and value pairs, empty before the shell reports or for shells without integration.
    pub fn shell_aliases(&self) -> Vec<(String, String)> {
        self.command
            .metadata()
            .map(|metadata| metadata.aliases.clone())
            .unwrap_or_default()
    }

    /// Tells whether a name already runs a command, builtin or function in this pane's shell.
    ///
    /// # Arguments
    /// * `name` - The name.
    ///
    /// # Returns
    /// True when an alias of that name would hide it.
    pub fn names_command(&self, name: &str) -> bool {
        self.command.names_command(name)
    }

    /// Turns the menu, ghost text and generators on or off for this pane.
    ///
    /// # Arguments
    /// * `enabled` - True to suggest.
    /// * `cx` - The pane's context.
    pub fn set_suggestions(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.command.suggestions() == enabled {
            return;
        }
        self.command.set_suggestions(enabled);
        self.generator_tasks.clear();
        cx.emit(PaneEvent::SuggestionsChanged);
        cx.notify();
    }

    /// Shows a stored session's blocks above the new shell and offers its commands in the editor history.
    ///
    /// # Arguments
    /// * `blocks` - The pane's stored blocks, oldest first, shown read-only once the shell starts.
    /// * `history` - The session's commands, oldest first, put above the shell's saved history.
    pub fn restore(&mut self, blocks: Vec<Block>, history: Vec<String>) {
        self.restored = (!blocks.is_empty()).then_some(blocks);
        self.command.seed(history);
    }

    /// Takes the blocks that finished since the last call, for recording.
    ///
    /// # Returns
    /// Each block, cut to its last lines, with its folder's git branch when known.
    pub fn take_finished(&mut self) -> Vec<(Block, Option<String>)> {
        std::mem::take(&mut self.finished)
    }

    /// Collects blocks that finished since the last check while recording.
    ///
    /// # Arguments
    /// * `terminal` - The locked terminal.
    ///
    /// # Returns
    /// True when new blocks were collected.
    fn collect_finished(&mut self, terminal: &Terminal) -> bool {
        let through = self.recorded_through;
        self.recorded_through = through.max(last_block_id(terminal));
        if !self.recording {
            return false;
        }
        let before = self.finished.len();
        for block in terminal
            .blocks()
            .iter()
            .filter(|block| block.info.id.0 > through)
        {
            let branch = self.view.known_branch(&block.info.cwd);
            self.finished.push((recordable(block), branch));
        }
        self.finished.len() > before
    }

    /// Returns the grid size the program was last given.
    ///
    /// # Returns
    /// The size, or `None` before the first layout.
    pub fn grid_size(&self) -> Option<GridSize> {
        self.resize.applied
    }

    /// Redraws after a job run wrote output or changed its terminal.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    pub fn run_output(&mut self, cx: &mut Context<Self>) {
        self.sync_terminal(cx);
    }

    /// Returns where the pane was last laid out.
    ///
    /// # Returns
    /// The bounds in window coordinates, or `None` before the first layout.
    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.layout.map(|layout| layout.bounds)
    }

    /// Returns the title for the session list and the titlebar.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The program-set title, or the shell name.
    pub fn title(&self, cx: &App) -> String {
        let name = shell_name(&self.shell, cx);
        match self.title.as_deref() {
            Some(title) if !title.trim().is_empty() => readable_title(title, &self.shell, &name),
            _ => name,
        }
    }

    /// Returns the shell's lifecycle state.
    ///
    /// # Returns
    /// Starting, running, exited with a code, or failed to start.
    pub fn status(&self) -> PaneStatus {
        self.status
    }

    /// Returns the shared terminal state for rendering.
    ///
    /// # Returns
    /// The terminal handle.
    pub(super) fn terminal(&self) -> &SharedTerminal {
        &self.terminal
    }

    /// Returns the IME composition shown at the cursor.
    ///
    /// # Returns
    /// The marked text and its selected range, if composing.
    pub(super) fn ime(&self) -> Option<&ImeState> {
        self.ime.as_ref()
    }

    /// Returns the cell under the mouse when it sits on a link and ⌘ is held.
    ///
    /// # Returns
    /// The hovered link cell, if any.
    pub(super) fn link_hover(&self) -> Option<ViewportPoint> {
        self.hovered_link.as_ref().and(self.mouse.hover)
    }

    /// Tells whether the mouse sits on a link in the block list while ⌘ is held.
    ///
    /// # Returns
    /// True over a hovered block link.
    pub(super) fn block_link_hovered(&self) -> bool {
        self.block_link.is_some()
    }

    /// Composes the block list for painting.
    ///
    /// # Arguments
    /// * `layout` - The pane grid.
    /// * `cx` - The pane's context, for theme, language and branch reads.
    ///
    /// # Returns
    /// The composed rows and decorations, or `None` while the raw grid shows.
    pub(super) fn compose_blocks(
        &mut self,
        layout: &PaneLayout,
        cx: &mut Context<Self>,
    ) -> Option<Composition> {
        let composition = {
            let mut terminal = self.terminal.lock();
            let visible = self.editor_visible(&terminal);
            if !blocks::active(&terminal) && !visible {
                return None;
            }
            let settings = TerminalSettings::get(cx);
            self.view.set_compact(settings.compact_blocks);
            let editor = visible.then(|| {
                let cwd = terminal.cwd().to_string();
                let caret = cursor_shape(settings.cursor.editor);
                self.command.rows(layout.columns, cx.theme(), &cwd, caret)
            });
            let labels = Labels {
                language: cx.language(),
                running: cx.tr(Text::Running),
                home: &self.home,
            };
            self.view.compose(
                &mut terminal,
                layout.rows,
                layout.columns,
                cx.theme(),
                &labels,
                Interaction {
                    hover: self.block_link.as_ref(),
                    editor: editor.as_ref(),
                },
            )
        };
        for cwd in self.view.take_branch_requests() {
            self.read_branch(cwd, cx);
        }
        Some(composition)
    }

    /// Reads a folder's git branch on a background thread, since it may wait on a privacy prompt.
    ///
    /// # Arguments
    /// * `cwd` - The folder.
    /// * `cx` - The pane's context.
    fn read_branch(&mut self, cwd: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let folder = cwd.clone();
            let branch = cx
                .background_executor()
                .spawn(async move { git_branch(&folder_of_disk(PLATFORM, &folder)?) })
                .await;
            this.update(cx, |this, cx| {
                if this.view.set_branch(&cwd, branch) {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Tells whether the pane shows blocks instead of the raw grid.
    ///
    /// # Returns
    /// True once the shell integration runs and no full-screen program owns the screen.
    fn blocks_active(&self) -> bool {
        blocks::active(&self.terminal.lock())
    }

    /// Tells whether the command editor takes the keys instead of the shell.
    ///
    /// # Arguments
    /// * `terminal` - The locked terminal.
    ///
    /// # Returns
    /// True while the shell is idle at its prompt, or about to be, and no submission is in flight.
    fn editor_visible(&self, terminal: &Terminal) -> bool {
        if self.status != PaneStatus::Running
            || !self.command.kind().integrated()
            || self.command.awaiting()
        {
            return false;
        }
        match terminal.phase() {
            Some(Phase::Idle) => blocks::active(terminal) && self.command.at_prompt(terminal),
            Some(Phase::Starting) => {
                self.command.starting()
                    && !terminal.modes().alt_screen
                    && terminal.live_lines().is_empty()
            }
            Some(Phase::Running) => false,
            None => self.run_file.is_some() && self.command.starting(),
        }
    }

    /// Tells whether the command editor is shown and takes the keys.
    ///
    /// # Returns
    /// True while the shell waits for a command.
    pub(super) fn editor_active(&self) -> bool {
        self.editor_visible(&self.terminal.lock())
    }

    /// Returns the frame statistics recorder.
    ///
    /// # Returns
    /// The statistics.
    pub(super) fn frames_mut(&mut self) -> &mut FrameStats {
        &mut self.frames
    }

    /// Formats the frame statistics overlay text.
    ///
    /// # Returns
    /// Frames per second and the last frame's build time.
    pub(super) fn frames_label(&self) -> String {
        self.frames.label()
    }

    /// Returns the focus handle of the terminal grid.
    ///
    /// # Returns
    /// The focus handle.
    pub(super) fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    /// Records the laid-out grid, starting the shell on the first layout and resizing afterwards.
    ///
    /// # Arguments
    /// * `layout` - The pane bounds and cell grid.
    /// * `cx` - The pane's context.
    pub(super) fn set_layout(&mut self, layout: PaneLayout, cx: &mut Context<Self>) {
        self.layout = Some(layout);
        let size = layout.grid_size();
        if self.status == PaneStatus::Starting && self.channel.is_none() {
            self.resize.apply(size, &self.terminal, None);
            self.spawn(size, cx);
            return;
        }
        self.request_resize(size, cx);
    }

    /// Freezes or releases PTY resizes, used while the sidebar animates.
    ///
    /// # Arguments
    /// * `frozen` - True to hold resizes until released.
    /// * `cx` - The pane's context.
    pub fn set_resize_frozen(&mut self, frozen: bool, cx: &mut Context<Self>) {
        self.resize.frozen = frozen;
        if !frozen && let Some(size) = self.resize.pending {
            self.request_resize(size, cx);
            cx.notify();
        }
    }

    /// Applies a grid size now, or after the resize interval when resizes come quickly.
    ///
    /// # Arguments
    /// * `size` - The wanted grid size.
    /// * `cx` - The pane's context.
    fn request_resize(&mut self, size: GridSize, cx: &mut Context<Self>) {
        if self.resize.applied == Some(size) {
            self.resize.pending = None;
            return;
        }
        self.resize.pending = Some(size);
        if self.resize.frozen || self.resize.timer.is_some() {
            return;
        }
        let elapsed = self
            .resize
            .applied_at
            .map_or(RESIZE_INTERVAL, |applied| applied.elapsed());
        if elapsed >= RESIZE_INTERVAL {
            self.apply_pending_resize();
            return;
        }
        let wait = RESIZE_INTERVAL - elapsed;
        self.resize.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.resize.timer = None;
                if !this.resize.frozen {
                    this.apply_pending_resize();
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Resizes the terminal grid and the PTY to the pending size, which waits while cmd's prompt is not settled.
    fn apply_pending_resize(&mut self) {
        if self.terminal.lock().holds_keys() {
            return;
        }
        if let Some(size) = self.resize.pending.take() {
            self.resize
                .apply(size, &self.terminal, self.channel.as_ref());
        }
    }

    /// Starts the shell away from the main thread and the task that turns its output into redraws.
    ///
    /// # Arguments
    /// * `size` - The initial grid size.
    /// * `cx` - The pane's context.
    fn spawn(&mut self, size: GridSize, cx: &mut Context<Self>) {
        self.run_file = None;
        self.command.set_kind(ShellKind::Other);
        let mut shell = self.shell.clone();
        let blocks = shell.kind.integrated() && !self.plain && wants_blocks(&shell, cx);
        let home = home_dir();
        let mut env = session_env(&home);
        if std::env::var_os(TEST_SHELL_VARIABLE).is_some_and(|value| value == "1") {
            shield_user_files(&mut shell, &mut env, &app_dirs().state);
        }
        let mut spec = SpawnSpec {
            purpose: Purpose::Pane,
            argv0: Some(login_argv0(&shell.program)),
            program: shell.program,
            args: shell.args,
            cwd: home,
            env,
            env_remove: REMOVED_ENV
                .iter()
                .chain(HOOK_VARIABLES.iter())
                .chain(INTEGRATION_VARIABLES.iter())
                .map(|name| name.to_string())
                .collect(),
            clear_env: false,
            size: pty_size(size),
        };
        if blocks {
            self.integrate(&mut spec, cx);
        }
        let (sender, mut receiver) = wake::channel();
        let mut feed = OutputFeed::new(self.terminal.clone());
        let output_sender = sender.clone();
        let closed_terminal = self.terminal.clone();
        let seen_terminal = self.terminal.clone();
        let mut seen = String::new();
        key_record::note("spawn");
        let closed_sender = sender.clone();
        let callbacks = PtyCallbacks {
            output: Box::new(move |bytes, writer| {
                writer.write(feed.feed(bytes));
                let state = {
                    let terminal = seen_terminal.lock();
                    format!("{:?} editing={}", terminal.phase(), terminal.editing())
                };
                if state != seen {
                    key_record::note(format_args!("reader {state}"));
                    seen = state;
                }
                output_sender.output();
            }),
            closed: Box::new(move || {
                closed_terminal.lock().finish();
                closed_sender.output();
            }),
            exited: Box::new(move |code| sender.exited(code)),
        };
        self.status = PaneStatus::Running;
        self.command.shell_launches();
        let folder = self.start_cwd.clone();
        let starting =
            cx.background_executor()
                .spawn(start_shell(spec, folder, Path::is_dir, callbacks));
        self.launch = Some(cx.spawn(async move |this, cx| {
            let started = starting.await;
            this.update(cx, |this, cx| this.launched(started, size, cx))
                .ok();
        }));
        cx.emit(PaneEvent::StatusChanged);
        self.io = Some(cx.spawn(async move |this, cx| {
            let mut last = Instant::now() - MIN_FRAME_INTERVAL;
            while let Some(first) = receiver.next().await {
                let elapsed = last.elapsed();
                if elapsed < MIN_FRAME_INTERVAL {
                    cx.background_executor()
                        .timer(MIN_FRAME_INTERVAL - elapsed)
                        .await;
                }
                let wakes = receiver.drain(first);
                last = Instant::now();
                if this
                    .update(cx, |this, cx| this.on_wakes(wakes, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    /// Starts the shell again without blocks, which only Rustle's own console host can carry.
    ///
    /// # Arguments
    /// * `size` - The grid size.
    /// * `cx` - The pane's context.
    fn start_plain(&mut self, size: GridSize, cx: &mut Context<Self>) {
        self.plain = true;
        self.terminal = shell_terminal(size, cx.theme());
        let typed = self.command.hand_over();
        self.typed_early.extend(typed);
        self.spawn(size, cx);
    }

    /// Connects the pane to the shell that started, with what was typed and resized meanwhile, or says that it could not start.
    ///
    /// # Arguments
    /// * `started` - The shell, or why it did not start.
    /// * `size` - The size it started with.
    /// * `cx` - The pane's context.
    fn launched(&mut self, started: io::Result<PtyHandle>, size: GridSize, cx: &mut Context<Self>) {
        match started {
            Ok(pty) => {
                key_record::note("launched");
                if !has_own_console(&pty) {
                    logs::note("Rustle's console host is missing or was blocked");
                    cx.emit(PaneEvent::ForeignConsole);
                    if self.command.kind().integrated() {
                        drop(pty);
                        self.start_plain(self.resize.applied.unwrap_or(size), cx);
                        return;
                    }
                }
                let channel = Channel::Pty(pty);
                if let Some(current) = self.resize.applied.filter(|current| *current != size) {
                    channel.resize(current);
                }
                self.channel = Some(channel);
                self.command.shell_started();
                self.arm_grace(self.command.startup_grace(), cx);
                self.send_early();
            }
            Err(error) => {
                logs::note(format_args!("{} could not start: {error}", self.shell.name));
                self.status = PaneStatus::Failed;
                cx.emit(PaneEvent::StatusChanged);
                cx.notify();
            }
        }
    }

    /// Adds Rustle's shell integration to a spawn spec and turns on blocks when the shell has one.
    ///
    /// # Arguments
    /// * `spec` - The spawn spec, changed in place.
    /// * `cx` - The pane's context.
    fn integrate(&mut self, spec: &mut SpawnSpec, cx: &mut Context<Self>) {
        let dirs = app_dirs();
        let state = &dirs.state;
        let (Ok(folder), Ok(nonce)) = (install_integration(state), nonce()) else {
            return;
        };
        self.run_file = match self.shell.kind {
            ShellKind::PowerShell => run_path(state).ok(),
            _ => None,
        };
        let zdotdir = std::env::var("ZDOTDIR")
            .ok()
            .filter(|value| !value.is_empty());
        let aliases = alias_file(&dirs, &self.shell);
        let launch = launch(LaunchRequest {
            program: &spec.program,
            args: &spec.args,
            integration_dir: &folder,
            nonce: &nonce,
            inherited_zdotdir: zdotdir.as_deref(),
            aliases: Some(&aliases),
            run_file: self.run_file.as_deref(),
        });
        if launch.kind == ShellKind::Cmd {
            self.learn_names(spec, cx);
        }
        spec.argv0 = Some(launch.argv0);
        spec.args = launch.args;
        spec.env.extend(launch.env);
        spec.env_remove.extend(launch.env_remove);
        spec.env_remove
            .retain(|key| !spec.env.iter().any(|(name, _)| name == key));
        if launch.kind.integrated() {
            self.command.set_kind(launch.kind);
            let mut terminal = self.terminal.lock();
            if launch.kind == ShellKind::Cmd {
                terminal.start_cmd_blocks(&nonce, TerminalSettings::get(cx).cmd_exit_codes);
            } else {
                terminal.set_marker_nonce(&nonce);
                terminal.start_shell_blocks();
            }
            if let Some(blocks) = self.restored.take() {
                terminal.restore_blocks(blocks);
                self.recorded_through = last_block_id(&terminal);
            }
        }
    }

    /// Handles output and exit notices coming from the PTY threads.
    ///
    /// # Arguments
    /// * `wakes` - Notices collected since the last frame.
    /// * `cx` - The pane's context.
    fn on_wakes(&mut self, wakes: Vec<Wake>, cx: &mut Context<Self>) {
        for wake in wakes {
            if let Wake::Exited(code) = wake {
                self.status = PaneStatus::Exited(code);
                self.ime = None;
                self.command.reset();
                cx.emit(PaneEvent::StatusChanged);
                cx.notify();
            }
        }
        self.sync_terminal(cx);
    }

    /// Pulls title, clipboard and redraw requests out of the terminal.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn sync_terminal(&mut self, cx: &mut Context<Self>) {
        self.settle_prompt(cx);
        let terminal = self.terminal.clone();
        let (events, dirty, deadline, markers, finished) = {
            let mut terminal = terminal.lock();
            let finished = self.collect_finished(&terminal);
            (
                terminal.take_events(),
                terminal.take_dirty(),
                terminal.sync_deadline(),
                terminal.take_markers(),
                finished,
            )
        };
        if finished {
            cx.emit(PaneEvent::BlocksFinished);
        }
        self.on_markers(markers, cx);
        self.release_held(cx);
        self.send_early();
        for event in events {
            match event {
                TerminalEvent::Title(title) => {
                    trace::frame("title");
                    self.title = Some(title);
                    cx.emit(PaneEvent::TitleChanged);
                }
                TerminalEvent::ResetTitle => {
                    self.title = None;
                    cx.emit(PaneEvent::TitleChanged);
                }
                TerminalEvent::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                TerminalEvent::Bell => {}
            }
        }
        if let Some(deadline) = deadline {
            self.arm_sync_timer(deadline, cx);
        }
        if dirty {
            self.refresh_hover(cx);
            cx.notify();
        }
    }

    /// Follows the shell's lifecycle: idle and ready states, new metadata and held submissions.
    ///
    /// # Arguments
    /// * `markers` - Markers parsed since the last call, in stream order.
    /// * `cx` - The pane's context.
    fn on_markers(&mut self, markers: Vec<ShellMarker>, cx: &mut Context<Self>) {
        let mut ready = false;
        let mut rescan = false;
        for marker in markers {
            key_record::note(format_args!("marker {:?}", marker.kind));
            match marker.kind {
                MarkerKind::Ready | MarkerKind::CommandEnd => {
                    self.command.went_idle();
                    self.arm_grace(self.command.grace(), cx);
                }
                MarkerKind::CommandStart | MarkerKind::LateStart => {
                    trace::frame("command");
                    self.command.command_started();
                }
                MarkerKind::EditorReady => {
                    trace::start("prompt");
                    self.command.editor_ready();
                    ready = true;
                    rescan = true;
                }
                MarkerKind::Metadata => {
                    self.command
                        .set_metadata(ShellMetadata::parse(&marker.payload));
                    self.load_history(cx);
                    if self.command.kind() == ShellKind::PowerShell
                        && let Some(metadata) = self.command.metadata()
                    {
                        CommandNames::learn(&self.shell, &metadata.version, cx);
                    }
                    rescan = true;
                }
                MarkerKind::ExitCode => {
                    self.command.command_started();
                    self.command.went_idle();
                    self.arm_grace(self.command.grace(), cx);
                }
                MarkerKind::Refused => self.go_plain(cx),
                MarkerKind::State => {
                    if let Some(folder) = folder_of_disk(PLATFORM, &marker.text()) {
                        self.start_cwd = Some(folder);
                    }
                }
                MarkerKind::Clear | MarkerKind::PromptStart | MarkerKind::PromptEnd => {}
            }
        }
        if ready && let Some(text) = self.typed_later.take() {
            self.replace_editor_text(&text, cx);
        }
        if ready {
            self.deliver_queued(cx);
        }
        if rescan {
            self.refresh_index(cx);
        }
    }

    /// Sends the submission that waited for the shell's line editor, and the keys typed after it.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn deliver_queued(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.command.take_queued() else {
            return;
        };
        match self.deliver_submission(&text, cx) {
            Delivered::Sent => {
                let keys = self.command.take_held();
                self.send_input(keys, cx);
            }
            Delivered::NotYet => self.command.queue(text),
            Delivered::Refused => self.give_back(&text, cx),
        }
    }

    /// Goes on without the editor when the shell may not run its integration, handing over what was typed.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn go_plain(&mut self, cx: &mut Context<Self>) {
        let typed = self.command.hand_over();
        logs::note(format_args!(
            "{} may not run its integration",
            self.shell.name
        ));
        cx.emit(PaneEvent::LimitedShell);
        self.send_input(typed, cx);
    }

    /// Redraws once a grace period for the shell's line editor ends, falling back to raw keys.
    ///
    /// # Arguments
    /// * `wait` - The grace period.
    /// * `cx` - The pane's context.
    fn arm_grace(&mut self, wait: Duration, cx: &mut Context<Self>) {
        self.grace_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.grace_timer = None;
                this.send_early();
                cx.notify();
            })
            .ok();
        }));
    }

    /// Reads the shell's history file off the main thread the first time the shell names it.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn load_history(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.command.history_source() else {
            return;
        };
        let kind = self.command.kind();
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let entries = cx
                .background_executor()
                .spawn(async move { read_history(kind, &path) })
                .await;
            this.update(cx, |this, cx| {
                this.history_task = None;
                this.command.seed(entries);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Rebuilds the command index off the main thread with the managed aliases, rereading only changed `PATH` folders.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn refresh_index(&mut self, cx: &mut Context<Self>) {
        let Some(metadata) = self.command.metadata().cloned() else {
            return;
        };
        let paths = self.command.paths();
        let kind = self.command.kind();
        let managed = if kind.integrated() {
            AliasBook::aliases_in(cx, &self.shell)
        } else {
            Arc::default()
        };
        let names = match kind {
            ShellKind::PowerShell => CommandNames::get(&self.shell, &metadata.version, cx),
            _ => None,
        };
        self.index_task = Some(cx.spawn(async move |this, cx| {
            let (index, commands) = cx
                .background_executor()
                .spawn(async move {
                    let mut metadata = with_managed(&metadata, &managed, kind);
                    let path = local_folders(kind, &metadata.path);
                    let mut complete = path == metadata.path;
                    metadata.path = path;
                    let (index, commands) =
                        if matches!(kind, ShellKind::PowerShell | ShellKind::Cmd) {
                            complete &= kind == ShellKind::Cmd || names.is_some();
                            metadata
                                .builtins
                                .extend(names.iter().flat_map(|names| names.iter().cloned()));
                            let endings = PathExt::parse(&metadata.endings);
                            let scanner = paths.as_ref();
                            let commands =
                                Commands::windows(kind, &metadata, endings.clone(), scanner);
                            let index = CommandIndex::windows(kind, &metadata, endings, scanner);
                            (index, commands)
                        } else {
                            (
                                CommandIndex::new(&metadata, paths.as_ref()),
                                Commands::new(&metadata, paths.as_ref()),
                            )
                        };
                    let rules = commands.rules().clone();
                    let commands = described(commands, &managed, kind).with_rules(rules);
                    (complete.then_some(index), commands)
                })
                .await;
            this.update(cx, |this, cx| {
                this.index_task = None;
                this.command.set_index(index, commands);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Shows synchronized output once its deadline passes without an end marker.
    ///
    /// # Arguments
    /// * `deadline` - When the buffered update must be shown.
    /// * `cx` - The pane's context.
    fn arm_sync_timer(&mut self, deadline: Instant, cx: &mut Context<Self>) {
        if self.sync_timer.is_some() {
            return;
        }
        let wait = deadline.saturating_duration_since(Instant::now());
        self.sync_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.sync_timer = None;
                this.terminal.lock().expire_sync();
                this.sync_terminal(cx);
            })
            .ok();
        }));
    }

    /// Follows a change of the terminal settings: the default cursor shape, blinking and cmd's exit codes.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let settings = TerminalSettings::get(cx);
        self.terminal.lock().set_exit_codes(settings.cmd_exit_codes);
        let cursor = settings.cursor;
        if cursor.terminal != self.cursor_style {
            self.cursor_style = cursor.terminal;
            self.terminal
                .lock()
                .set_default_cursor(cursor_shape(cursor.terminal));
        }
        self.restart_blink(cx);
    }

    /// Shows the cursor and starts it blinking again while the pane has focus and blinking is on.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn restart_blink(&mut self, cx: &mut Context<Self>) {
        if !self.caret_visible {
            self.caret_visible = true;
            cx.notify();
        }
        let blinking =
            self.has_focus && TerminalSettings::get(cx).cursor.blink && !cx.reduce_motion();
        if !blinking {
            self.blink_timer = None;
            return;
        }
        self.blink_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CURSOR_BLINK).await;
                let blinked = this.update(cx, |this, cx| {
                    this.caret_visible = !this.caret_visible;
                    cx.notify();
                });
                if blinked.is_err() {
                    break;
                }
            }
        }));
    }

    /// Tells whether the cursor is in the shown half of its blink.
    ///
    /// # Returns
    /// True while it should be painted.
    pub(super) fn caret_visible(&self) -> bool {
        self.caret_visible
    }

    /// Repaints once a second while the frame stats overlay is visible.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn arm_stats_refresh(&mut self, cx: &mut Context<Self>) {
        if !TerminalSettings::get(cx).show_stats {
            self.stats_timer = None;
            return;
        }
        if self.stats_timer.is_some() {
            return;
        }
        self.stats_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(STATS_REFRESH).await;
                let visible = this
                    .update(cx, |_, cx| {
                        cx.notify();
                        TerminalSettings::get(cx).show_stats
                    })
                    .unwrap_or(false);
                if !visible {
                    break;
                }
            }
            this.update(cx, |this, _| this.stats_timer = None).ok();
        }));
    }

    /// Sends bytes to the shell, or keeps them behind a submission it has not taken yet, and shows the live screen.
    ///
    /// # Arguments
    /// * `bytes` - The input bytes.
    /// * `cx` - The pane's context.
    fn send_input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if self.status != PaneStatus::Running || bytes.is_empty() {
            return;
        }
        self.forget_interrupted(&bytes);
        {
            let mut terminal = self.terminal.lock();
            let waits = terminal.holds_keys() || self.command.holds_keys(&terminal);
            if bytes != [INTERRUPT] && waits {
                self.command.hold(&bytes);
                return;
            }
            terminal.keys_sent(&bytes);
            if terminal.display_offset() > 0 {
                terminal.scroll(ScrollTarget::Bottom);
                cx.notify();
            }
        }
        self.leave_waiting(&bytes, cx);
        if !self.view.following() {
            self.view.scroll_to_bottom();
            cx.notify();
        }
        self.transmit(bytes);
    }

    /// Writes bytes to the shell, or keeps them until it can take them in order.
    ///
    /// # Arguments
    /// * `bytes` - The bytes.
    fn transmit(&mut self, bytes: Vec<u8>) {
        self.typed_early.extend(bytes);
        self.send_early();
    }

    /// Writes what was typed before the shell could take it, unless it still cannot.
    fn send_early(&mut self) {
        if self.typed_early.is_empty() {
            return;
        }
        let waits = self.shell.id == GIT_BASH
            && self.command.starting()
            && loads_unseen(&self.typed_early, &self.terminal.lock());
        if !waits && let Some(channel) = &self.channel {
            if self.typed_early.len() > 1 {
                key_record::note(format_args!("flush {}", self.typed_early.len()));
            }
            channel.write(std::mem::take(&mut self.typed_early));
        }
    }

    /// Sends bytes the program asked for, such as focus reports, without scrolling.
    ///
    /// # Arguments
    /// * `bytes` - The report bytes.
    fn send_report(&self, bytes: Vec<u8>) {
        if self.status == PaneStatus::Running
            && let Some(channel) = &self.channel
        {
            channel.write(bytes);
        }
    }

    /// Reports focus changes to programs that asked for them and redraws the cursor.
    ///
    /// # Arguments
    /// * `focused` - Whether the pane has keyboard focus in the active window.
    /// * `cx` - The pane's context.
    fn focus_changed(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.has_focus = focused;
        self.restart_blink(cx);
        let report = self.terminal.lock().set_focused(focused);
        if let Some(bytes) = report {
            self.send_report(bytes);
        }
        if !focused {
            self.command.close_menu();
        }
        cx.notify();
    }

    /// Encodes named keys, control combinations and ⌘ editing keys; leaves text to the IME and a button inside the pane its keys.
    ///
    /// # Arguments
    /// * `event` - The key event.
    /// * `window` - The window.
    /// * `cx` - The pane's context.
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        self.restart_blink(cx);
        self.release_held(cx);
        self.note_key(format_args!("key {}", event.keystroke.key));
        if self.editor_active() {
            if self.command.input().marked().is_some() {
                return;
            }
            if let Some(key) = editor_key(PLATFORM, event) {
                self.menu = None;
                self.edit(key, cx);
                cx.stop_propagation();
            }
            return;
        }
        if self.ime.is_some() {
            return;
        }
        let Some((key, held)) = pressed_key(PLATFORM, event) else {
            return;
        };
        let bytes = self.terminal.lock().encode_key(PLATFORM, key, held);
        if let Some(bytes) = bytes {
            self.menu = None;
            self.send_input(bytes, cx);
            cx.stop_propagation();
        }
    }

    /// Applies an editing key to the command editor.
    ///
    /// # Arguments
    /// * `key` - The action.
    /// * `cx` - The pane's context.
    fn edit(&mut self, key: EditKey, cx: &mut Context<Self>) {
        if self.command.searching() {
            self.search_key(key, cx);
            return;
        }
        if self.menu_key(key, cx) || self.ghost_key(key) {
            self.view.scroll_to_bottom();
            cx.notify();
            return;
        }
        let buffer = self.command.buffer_mut();
        match key {
            EditKey::Enter => {
                self.enter(cx);
                return;
            }
            EditKey::Newline => self.command.insert("\n"),
            EditKey::Delete(motion) => {
                buffer.delete(motion);
                self.suggest(false, cx);
            }
            EditKey::Move(motion, extend) => buffer.move_to(motion, extend),
            EditKey::Complete => self.suggest(true, cx),
            EditKey::Up(extend) => self.command.up(extend),
            EditKey::Down(extend) => self.command.down(extend),
            EditKey::Clear | EditKey::Interrupt => {
                buffer.select_all();
                buffer.delete(Motion::Left);
            }
            EditKey::Search(true) => self.command.open_search(),
            EditKey::EndOfInput if buffer.is_empty() => {
                if ends_with_eof(PLATFORM, self.command.kind()) {
                    self.send_input(vec![EOF], cx);
                }
                return;
            }
            EditKey::EndOfInput => buffer.delete(Motion::Right),
            EditKey::ClearScreen => {
                self.clear_buffer(cx);
                return;
            }
            EditKey::Collapse => {
                let cursor = buffer.cursor();
                buffer.set_cursor(cursor, false);
            }
            EditKey::Page(up) => {
                let target = if up {
                    ScrollTarget::PageUp
                } else {
                    ScrollTarget::PageDown
                };
                self.scroll(target, cx);
                return;
            }
            EditKey::Search(false) | EditKey::Ignore => return,
        }
        self.view.scroll_to_bottom();
        cx.notify();
    }

    /// Lets the open completion menu take a key: arrows select, Tab accepts and Escape closes.
    ///
    /// # Arguments
    /// * `key` - The action.
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// True when the menu used the key; any other key closes it.
    fn menu_key(&mut self, key: EditKey, cx: &mut Context<Self>) -> bool {
        if !self.command.menu_open() {
            return false;
        }
        match key {
            EditKey::Up(false) => self
                .command
                .select_completion(self.completions_above, MENU_ROWS),
            EditKey::Down(false) => self
                .command
                .select_completion(!self.completions_above, MENU_ROWS),
            EditKey::Complete => {
                self.command.accept_completion(None);
                self.suggest(false, cx);
            }
            EditKey::Collapse => self.command.close_menu(),
            _ => {
                self.command.close_menu();
                return false;
            }
        }
        true
    }

    /// Takes the history ghost text on → or End, or its next word on ⌥→.
    ///
    /// # Arguments
    /// * `key` - The action.
    ///
    /// # Returns
    /// True when ghost text went in.
    fn ghost_key(&mut self, key: EditKey) -> bool {
        match key {
            EditKey::Move(Motion::Right | Motion::LineEnd, false) => {
                self.command.accept_ghost(false)
            }
            EditKey::Move(Motion::WordRight, false) => self.command.accept_ghost(true),
            _ => false,
        }
    }

    /// Recomputes the completion menu for the word at the caret and starts the generators it is missing.
    ///
    /// # Arguments
    /// * `explicit` - True for Tab, which opens for any suggestion and takes a lone one at once.
    /// * `cx` - The pane's context.
    fn suggest(&mut self, explicit: bool, cx: &mut Context<Self>) {
        if !self.editor_active() {
            return;
        }
        let home = PathBuf::from(&self.home);
        let cwd = self.paths_start();
        let scripts = self.command.suggest(&cwd, &home, explicit);
        for script in scripts {
            self.run_generator(script, cwd.clone(), cx);
        }
    }

    /// Runs a generator off the main thread and refreshes the suggestions when its output changes them.
    ///
    /// # Arguments
    /// * `script` - The generator's command line.
    /// * `cwd` - The folder to run it in.
    /// * `cx` - The pane's context.
    fn run_generator(&mut self, script: Vec<String>, cwd: PathBuf, cx: &mut Context<Self>) {
        if self.generator_tasks.contains_key(&script) {
            return;
        }
        let home = PathBuf::from(&self.home);
        let path = self
            .command
            .metadata()
            .map(|metadata| local_folders(self.command.kind(), &metadata.path));
        let key = script.clone();
        let task = cx.spawn(async move |this, cx| {
            let (script, cwd, output) = cx
                .background_executor()
                .spawn(async move {
                    let output = generators::run(&script, &cwd, &home, path.as_deref());
                    (script, cwd, output)
                })
                .await;
            this.update(cx, |this, cx| {
                this.generator_tasks.remove(&script);
                let changed = this.command.store_output(&cwd, &script, output);
                if changed && this.paths_start() == cwd && this.command.is_as_suggested() {
                    this.suggest(false, cx);
                    cx.notify();
                }
            })
            .ok();
        });
        self.generator_tasks.insert(key, task);
    }

    /// Applies a key to the history search: edits the query, moves between matches, accepts or closes.
    ///
    /// # Arguments
    /// * `key` - The action.
    /// * `cx` - The pane's context.
    fn search_key(&mut self, key: EditKey, cx: &mut Context<Self>) {
        let query = self.command.input_mut();
        match key {
            EditKey::Enter | EditKey::Newline => {
                self.command.accept_search();
            }
            EditKey::Collapse | EditKey::Interrupt => self.command.close_search(),
            EditKey::Search(older) => self.command.search_step(older),
            EditKey::Up(_) => self.command.search_step(self.search_above),
            EditKey::Down(_) => self.command.search_step(!self.search_above),
            EditKey::Delete(motion) => query.delete(motion),
            EditKey::Move(motion, extend) => query.move_to(motion, extend),
            EditKey::Clear => {
                query.select_all();
                query.delete(Motion::Left);
            }
            EditKey::EndOfInput => query.delete(Motion::Right),
            EditKey::ClearScreen => {
                self.clear_buffer(cx);
                return;
            }
            EditKey::Page(_) | EditKey::Complete | EditKey::Ignore => return,
        }
        self.view.scroll_to_bottom();
        cx.notify();
    }

    /// Runs the editor text when the shell would accept it as it stands, else starts a new line.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn enter(&mut self, cx: &mut Context<Self>) {
        if self.command.buffer().text().trim().is_empty() {
            return;
        }
        if !self.command.complete() {
            self.command.insert("\n");
            self.view.scroll_to_bottom();
            cx.notify();
            return;
        }
        let text = sanitize(&self.command.take());
        self.note_key(format_args!("enter {text:?}"));
        if !self.terminal.lock().editing() || self.learning() {
            self.command.queue(text);
        } else if self.deliver_submission(&text, cx) != Delivered::Sent {
            self.command.restore(&text);
        }
        self.view.clear_selection();
        self.view.scroll_to_bottom();
        cx.notify();
    }

    /// Hands a submission to the shell's line editor and tells the block engine about it.
    ///
    /// # Arguments
    /// * `text` - The sanitized text.
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// `NotYet` when the line editor is not ready or a long text could not be saved, `Refused` when the shell can never take it.
    fn deliver_submission(&mut self, text: &str, cx: &mut Context<Self>) -> Delivered {
        if !self.terminal.lock().editing() {
            return Delivered::NotYet;
        }
        if self.command.kind() == ShellKind::Cmd {
            return self.deliver_to_cmd(text, cx);
        }
        let (bytes, file) = match deliver(text, self.command.kind()) {
            Delivery::Keys(bytes) => (bytes, None),
            Delivery::File(body) => {
                let own = self.run_file.clone();
                let Some(path) = own.or_else(|| run_path(&app_dirs().state).ok()) else {
                    return Delivered::NotYet;
                };
                if write_run_file(&path, &body).is_err() {
                    return Delivered::NotYet;
                }
                (
                    run_file(&path.to_string_lossy(), self.command.kind()),
                    Some(path),
                )
            }
        };
        if !self.terminal.lock().submit(text) {
            if let Some(path) = file {
                fs::remove_file(path).ok();
            }
            return Delivered::NotYet;
        }
        self.command.submitted();
        key_record::note(format_args!("pane submit {text:?}"));
        self.send_input(bytes, cx);
        trace::frame("submit");
        Delivered::Sent
    }

    fn note_key(&self, what: impl std::fmt::Display) {
        if !key_record::on() {
            return;
        }
        let terminal = self.terminal.lock();
        key_record::note(format_args!(
            "pane {what} phase={:?} editing={} grace={} starting={} awaiting={} empty={} kind={:?} channel={} text={:?}",
            terminal.phase(),
            terminal.editing(),
            self.command.in_grace(),
            self.command.starting(),
            self.command.awaiting(),
            terminal.live_lines().is_empty(),
            self.command.kind(),
            self.channel.is_some(),
            self.command.buffer().text(),
        ));
    }

    /// Commits text typed or composed through the input method.
    ///
    /// # Arguments
    /// * `text` - The committed text.
    /// * `cx` - The pane's context.
    pub(super) fn commit_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.note_key(format_args!("raw {text:?}"));
        let composed = self.ime.take().is_some();
        let had_menu = self.menu.take().is_some();
        if composed || had_menu {
            cx.notify();
        }
        self.send_input(text.as_bytes().to_vec(), cx);
    }

    /// Shows or clears the IME composition.
    ///
    /// # Arguments
    /// * `text` - The marked text; empty ends the composition.
    /// * `selection` - The selected range inside it, in UTF-16 units.
    /// * `cx` - The pane's context.
    pub(super) fn set_marked_text(
        &mut self,
        text: &str,
        selection: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let length = text.encode_utf16().count();
        self.ime = (!text.is_empty()).then(|| ImeState {
            text: text.to_string(),
            selection: selection.unwrap_or(length..length),
        });
        cx.notify();
    }

    /// Commits any marked text when the input method gives up on it.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    pub(super) fn unmark_text(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.ime.as_ref().map(|ime| ime.text.clone()) {
            self.commit_text(&text, cx);
        }
    }

    /// Returns the editor selection as the input method counts it.
    ///
    /// # Returns
    /// The selected UTF-16 range and whether the caret sits at its start.
    pub(super) fn editor_selection(&self) -> UTF16Selection {
        let buffer = self.command.input();
        let text = buffer.text();
        let selection = buffer.selection();
        let range = selection.range();
        UTF16Selection {
            range: byte_to_utf16(text, range.start)..byte_to_utf16(text, range.end),
            reversed: selection.head < selection.anchor,
        }
    }

    /// Returns the editor's composition as the input method counts it.
    ///
    /// # Returns
    /// The marked UTF-16 range, if composing.
    pub(super) fn editor_marked(&self) -> Option<Range<usize>> {
        let buffer = self.command.input();
        let text = buffer.text();
        buffer
            .marked()
            .map(|range| byte_to_utf16(text, range.start)..byte_to_utf16(text, range.end))
    }

    /// Reads editor text for the input method.
    ///
    /// # Arguments
    /// * `range` - The UTF-16 range asked for.
    ///
    /// # Returns
    /// The text and the UTF-16 range actually covered.
    pub(super) fn editor_text(&self, range: Range<usize>) -> (String, Range<usize>) {
        let text = self.command.input().text();
        let start = utf16_to_byte(text, range.start);
        let end = utf16_to_byte(text, range.end).max(start);
        (
            text[start..end].to_string(),
            byte_to_utf16(text, start)..byte_to_utf16(text, end),
        )
    }

    /// Types committed input-method text into the editor, over a given range when there is one.
    ///
    /// # Arguments
    /// * `range` - UTF-16 range to replace, or `None` for the composition or selection.
    /// * `text` - The committed text.
    /// * `cx` - The pane's context.
    pub(super) fn editor_replace(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        match range {
            Some(range) if self.command.input().marked().is_none() => {
                let current = self.command.input().text();
                let bytes = utf16_to_byte(current, range.start)..utf16_to_byte(current, range.end);
                let mut text = clean(text);
                if self.command.searching() {
                    text = text.replace(['\n', '\t'], " ");
                }
                self.command.input_mut().replace(bytes, &text);
            }
            _ => self.command.insert(text),
        }
        self.note_key(format_args!("editor {text:?}"));
        self.menu = None;
        self.suggest(false, cx);
        self.view.scroll_to_bottom();
        cx.notify();
    }

    /// Shows the input method's composition inside the editor text.
    ///
    /// # Arguments
    /// * `range` - UTF-16 range the composition replaces, or `None` for the selection.
    /// * `text` - The marked text.
    /// * `selected` - UTF-16 range selected inside the marked text.
    /// * `cx` - The pane's context.
    pub(super) fn editor_mark(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let text = clean(text);
        let buffer = self.command.input_mut();
        if let Some(range) = range
            && buffer.marked().is_none()
        {
            let current = buffer.text();
            let (start, end) = (
                utf16_to_byte(current, range.start),
                utf16_to_byte(current, range.end),
            );
            buffer.set_cursor(start, false);
            buffer.set_cursor(end, true);
        }
        let selected = selected
            .map(|range| utf16_to_byte(&text, range.start)..utf16_to_byte(&text, range.end));
        buffer.set_marked(&text, selected);
        self.view.scroll_to_bottom();
        cx.notify();
    }

    /// Keeps the composition as typed text.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    pub(super) fn editor_unmark(&mut self, cx: &mut Context<Self>) {
        self.command.input_mut().unmark();
        cx.notify();
    }

    /// Finds where a character of the editor text is drawn, for the input method's candidate window.
    ///
    /// # Arguments
    /// * `range` - UTF-16 range whose start is wanted.
    ///
    /// # Returns
    /// The cell bounds, or `None` when the editor is not on screen.
    pub(super) fn editor_bounds(&self, range: &Range<usize>) -> Option<Bounds<Pixels>> {
        let layout = self.layout?;
        if self.command.searching() {
            let anchor = self.search_anchor?;
            let query = self.command.input().text();
            let offset = utf16_to_byte(query, range.start);
            let cells = width(&query[..offset]) as f32;
            return Some(Bounds::new(
                point(anchor.x + layout.metrics.width * cells, anchor.y),
                Size::new(layout.metrics.width, layout.metrics.height),
            ));
        }
        let origin = self.view.editor_origin()?;
        let offset = utf16_to_byte(self.command.buffer().text(), range.start);
        let (row, column) = self.command.locate(offset);
        let row = u16::try_from(origin + i64::try_from(row).ok()?).ok()?;
        Some(layout.cell_bounds(row, u16::try_from(column).ok()?, 1))
    }

    /// Finds the editor character under a point, for the input method.
    ///
    /// # Arguments
    /// * `position` - The point in window coordinates.
    ///
    /// # Returns
    /// The UTF-16 offset, or `None` outside the editor rows.
    pub(super) fn editor_index_at(&self, position: Point<Pixels>) -> Option<usize> {
        if self.command.searching() {
            return None;
        }
        let (cell, side) = self.layout?.cell_at(position);
        let row = self.view.editor_row(cell.row)?;
        let column = usize::from(cell.column) + usize::from(side == Side::Right);
        let offset = self.command.offset_at(row, column);
        Some(byte_to_utf16(self.command.buffer().text(), offset))
    }

    /// Tells whether copying would put something on the clipboard.
    ///
    /// # Returns
    /// True with text selected.
    fn copyable(&self) -> bool {
        if self.editor_active() && !self.command.input().selection().is_empty() {
            return true;
        }
        let terminal = self.terminal.lock();
        if blocks::active(&terminal) {
            self.view.has_selection()
        } else {
            terminal.has_selection()
        }
    }

    /// Copies the selection to the clipboard.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn copy(&mut self, cx: &mut Context<Self>) {
        if self.editor_active() && !self.command.input().selection().is_empty() {
            let text = copied_text(PLATFORM, self.command.input_mut());
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            cx.notify();
            return;
        }
        let text = {
            let terminal = self.terminal.lock();
            if !blocks::active(&terminal) {
                terminal.selected_text()
            } else if self.view.has_selection() {
                self.view.selected_text(&terminal)
            } else {
                self.view
                    .selected_block()
                    .and_then(|id| BlockView::block_text(&terminal, id))
                    .map(|(_, output)| output)
            }
        };
        if let Some(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        if PLATFORM == Platform::Windows {
            self.terminal.lock().clear_selection();
            self.view.clear_selection();
            cx.notify();
        }
    }

    /// Pastes the clipboard text, bracketed when the program asked for it.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        if self.editor_active() {
            self.command.insert(&text);
            self.view.scroll_to_bottom();
            cx.notify();
            return;
        }
        let bytes = self.terminal.lock().encode_paste(&text);
        self.send_input(bytes, cx);
    }

    /// Cuts the editor selection to the clipboard.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn cut(&mut self, cx: &mut Context<Self>) {
        if !self.editor_active() || self.command.input().selection().is_empty() {
            return;
        }
        let input = self.command.input_mut();
        cx.write_to_clipboard(ClipboardItem::new_string(input.selected_text().to_string()));
        input.delete(Motion::Left);
        cx.notify();
    }

    /// Undoes or redoes the last edit group in the editor.
    ///
    /// # Arguments
    /// * `redo` - True to redo.
    /// * `cx` - The pane's context.
    fn undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        if !self.editor_active() {
            return;
        }
        let buffer = self.command.input_mut();
        let changed = if redo { buffer.redo() } else { buffer.undo() };
        if changed {
            cx.notify();
        }
    }

    /// Selects all scrollback and screen text.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn select_all(&mut self, cx: &mut Context<Self>) {
        if self.editor_active() && (self.command.searching() || !self.command.buffer().is_empty()) {
            self.view.clear_selection();
            self.command.input_mut().select_all();
        } else if self.blocks_active() {
            self.view.select_all();
        } else {
            self.terminal.lock().select_all();
        }
        cx.notify();
    }

    /// Clears scrollback and screen, keeping the prompt line.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn clear_buffer(&mut self, cx: &mut Context<Self>) {
        let mut terminal = self.terminal.lock();
        let plain = terminal.phase().is_none() && !terminal.modes().alt_screen;
        terminal.clear_buffer();
        drop(terminal);
        if plain && let Some(channel) = &self.channel {
            channel.clear();
        }
        self.view.clear_selection();
        self.view.scroll_to_bottom();
        cx.notify();
    }

    /// Scrolls the viewport through history.
    ///
    /// # Arguments
    /// * `target` - How far to scroll.
    /// * `cx` - The pane's context.
    fn scroll(&mut self, target: ScrollTarget, cx: &mut Context<Self>) {
        if !self.blocks_active() {
            self.terminal.lock().scroll(target);
        } else {
            let rows = self.layout.map_or(1, |layout| layout.rows);
            let page = i64::from(rows.saturating_sub(1).max(1));
            match target {
                ScrollTarget::Lines(lines) => self.view.scroll_by(i64::from(lines), rows),
                ScrollTarget::PageUp => self.view.scroll_by(page, rows),
                ScrollTarget::PageDown => self.view.scroll_by(-page, rows),
                ScrollTarget::Top => self.view.scroll_to_top(),
                ScrollTarget::Bottom => self.view.scroll_to_bottom(),
            }
        }
        cx.notify();
    }

    /// Restarts the shell after it exited, on a fresh screen.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn restart(&mut self, cx: &mut Context<Self>) {
        if self.run {
            return;
        }
        let size = self.resize.applied.unwrap_or(INITIAL_GRID);
        self.start_cwd = self.cwd();
        self.terminal = shell_terminal(size, cx.theme());
        self.recorded_through = 0;
        self.channel = None;
        self.launch = None;
        self.typed_early.clear();
        self.io = None;
        self.title = None;
        self.hovered_link = None;
        self.block_link = None;
        self.view = BlockView::default();
        self.menu = None;
        self.command.reset();
        self.status = PaneStatus::Starting;
        cx.emit(PaneEvent::TitleChanged);
        if self.layout.is_some() {
            self.spawn(size, cx);
        }
        cx.notify();
    }

    /// Builds a mouse report for programs that enabled mouse tracking.
    ///
    /// # Arguments
    /// * `action` - Press, release or motion.
    /// * `button` - The button, or `None` for plain motion.
    /// * `cell` - The cell under the mouse.
    /// * `held` - Modifiers held during the event.
    /// * `modes` - The program's mouse modes.
    fn report_mouse(
        &mut self,
        action: MouseAction,
        button: Option<TermButton>,
        cell: ViewportPoint,
        held: &gpui::Modifiers,
        modes: Modes,
    ) {
        let event = MouseEvent {
            action,
            button,
            modifiers: modifiers(held),
            column: u32::from(cell.column),
            row: u32::from(cell.row),
        };
        if let Some(bytes) = encode_mouse(event, modes.mouse) {
            self.mouse.last_report = Some(cell);
            self.send_report(bytes);
        }
    }

    /// Handles a mouse press on the grid: reporting, link opening, selection or right-click.
    ///
    /// # Arguments
    /// * `event` - The mouse event.
    /// * `window` - The window.
    /// * `cx` - The pane's context.
    pub(super) fn mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        self.menu = None;
        if self.command.searching() {
            self.command.close_search();
            cx.notify();
        }
        let Some(layout) = self.layout else {
            return;
        };
        let (cell, side) = layout.cell_at(event.position);
        let modes = self.terminal.lock().modes();
        let reporting = modes.mouse.any() && !event.modifiers.shift;
        let button = match event.button {
            gpui::MouseButton::Left => TermButton::Left,
            gpui::MouseButton::Right => TermButton::Right,
            gpui::MouseButton::Middle => TermButton::Middle,
            _ => return,
        };
        if let Some(row) = self.view.editor_row(cell.row)
            && self.editor_active()
        {
            let column = usize::from(cell.column) + usize::from(side == Side::Right);
            self.editor_mouse_down(event, button, row, column, cx);
            return;
        }
        if self.blocks_active() {
            self.block_mouse_down(event, button, cell, modes, cx);
            return;
        }
        if button == TermButton::Left && opens_links(PLATFORM, &event.modifiers) {
            let link = self.terminal.lock().link_at(cell);
            if let Some(link) = link {
                open_link(&link.target, cx);
                return;
            }
        }
        if reporting {
            self.mouse.reported = Some(button);
            self.report_mouse(
                MouseAction::Press,
                Some(button),
                cell,
                &event.modifiers,
                modes,
            );
            return;
        }
        match button {
            TermButton::Left => self.start_selection(event, cell, side, cx),
            TermButton::Right => self.right_click(event.position, cell, cx),
            _ => {}
        }
    }

    /// Handles a press over the block list: links, reports to inline programs, selection and menus.
    ///
    /// # Arguments
    /// * `event` - The mouse event.
    /// * `button` - The pressed button.
    /// * `cell` - The viewport cell under the mouse.
    /// * `modes` - The program's mouse modes.
    /// * `cx` - The pane's context.
    fn block_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        button: TermButton,
        cell: ViewportPoint,
        modes: Modes,
        cx: &mut Context<Self>,
    ) {
        let link = self
            .view
            .link_at(&mut self.terminal.lock(), cell.row, cell.column);
        if button == TermButton::Left
            && opens_links(PLATFORM, &event.modifiers)
            && let Some(link) = &link
        {
            open_link(link.target(), cx);
            return;
        }
        let screen = self.view.screen_row(&self.terminal.lock(), cell.row);
        if modes.mouse.any()
            && !event.modifiers.shift
            && let Some(row) = screen
        {
            self.mouse.reported = Some(button);
            let point = ViewportPoint { row, ..cell };
            self.report_mouse(
                MouseAction::Press,
                Some(button),
                point,
                &event.modifiers,
                modes,
            );
            return;
        }
        let position = self.view.position(cell.row, cell.column);
        match button {
            TermButton::Left => {
                let caret = self.command.buffer().cursor();
                self.command.buffer_mut().set_cursor(caret, false);
                if event.modifiers.shift && self.view.has_selection() {
                    self.view.extend_selection(position);
                } else {
                    let terminal = self.terminal.lock();
                    self.view
                        .start_selection(&terminal, position, event.click_count);
                }
                self.mouse.selecting = true;
            }
            TermButton::Right => {
                let block = self.clicked_block(cell.row);
                if let Some(link) = link {
                    self.menu = Some((event.position, Menu::Link(link.target().to_string())));
                } else if self.view.has_selection() {
                    self.copy(cx);
                } else if let Some(id) = block {
                    self.view.select_block(id);
                    self.menu = Some((event.position, Menu::Block(id)));
                } else {
                    self.paste(cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Handles a press over the command editor: caret, word or line selection, copy or paste.
    ///
    /// # Arguments
    /// * `event` - The mouse event.
    /// * `button` - The pressed button.
    /// * `row` - The editor row under the mouse.
    /// * `column` - The cell boundary nearest the mouse.
    /// * `cx` - The pane's context.
    fn editor_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        button: TermButton,
        row: usize,
        column: usize,
        cx: &mut Context<Self>,
    ) {
        let offset = self.command.offset_at(row, column);
        match button {
            TermButton::Left => {
                self.view.clear_selection();
                let buffer = self.command.buffer_mut();
                match event.click_count {
                    2 => buffer.select_word_at(offset),
                    count if count >= 3 => buffer.select_line_at(offset),
                    _ => buffer.set_cursor(offset, event.modifiers.shift),
                }
                self.mouse.editing = true;
            }
            TermButton::Right if self.command.buffer().selection().is_empty() => self.paste(cx),
            TermButton::Right => self.copy(cx),
            _ => {}
        }
        cx.notify();
    }

    /// Extends the editor selection while the mouse drags, past the first or last row included.
    ///
    /// # Arguments
    /// * `cell` - The viewport cell under the mouse.
    /// * `side` - The half of the cell under the mouse.
    fn editor_drag(&mut self, cell: ViewportPoint, side: Side) {
        let Some(origin) = self.view.editor_origin() else {
            return;
        };
        let row = i64::from(cell.row) - origin;
        let offset = match usize::try_from(row) {
            Err(_) => 0,
            Ok(row) if row >= self.command.row_count() => self.command.buffer().text().len(),
            Ok(row) => {
                let column = usize::from(cell.column) + usize::from(side == Side::Right);
                self.command.offset_at(row, column)
            }
        };
        self.command.buffer_mut().set_cursor(offset, true);
    }

    /// Finds the finished block shown on a viewport row.
    ///
    /// # Arguments
    /// * `row` - Viewport row.
    ///
    /// # Returns
    /// The block's id, if the row shows a finished block.
    fn clicked_block(&self, row: u16) -> Option<BlockId> {
        let source = self.view.source_at(row)?;
        BlockView::block_of(&self.terminal.lock(), source)
    }

    /// Starts or extends a selection from a left click.
    ///
    /// # Arguments
    /// * `event` - The mouse event, for click count and modifiers.
    /// * `cell` - The clicked cell.
    /// * `side` - The clicked half of the cell.
    /// * `cx` - The pane's context.
    fn start_selection(
        &mut self,
        event: &MouseDownEvent,
        cell: ViewportPoint,
        side: rustle_term::Side,
        cx: &mut Context<Self>,
    ) {
        let mut terminal = self.terminal.lock();
        if event.modifiers.shift && terminal.has_selection() {
            terminal.extend_selection(cell, side);
        } else {
            let kind = match event.click_count {
                2 => SelectionKind::Word,
                count if count >= 3 => SelectionKind::Line,
                _ if event.modifiers.alt => SelectionKind::Block,
                _ => SelectionKind::Simple,
            };
            terminal.start_selection(kind, cell, side);
        }
        drop(terminal);
        self.mouse.selecting = true;
        cx.notify();
    }

    /// Right-click: link menu on a link, copy with a selection, paste otherwise.
    ///
    /// # Arguments
    /// * `position` - Where the menu opens.
    /// * `cell` - The clicked cell.
    /// * `cx` - The pane's context.
    fn right_click(
        &mut self,
        position: Point<Pixels>,
        cell: ViewportPoint,
        cx: &mut Context<Self>,
    ) {
        let link = self.terminal.lock().link_at(cell);
        if let Some(link) = link {
            self.menu = Some((position, Menu::Link(link.target)));
            cx.notify();
            return;
        }
        if self.terminal.lock().has_selection() {
            self.copy(cx);
        } else {
            self.paste(cx);
        }
    }

    /// Tracks the mouse: drag reports, selection extension, motion reports and link hover.
    ///
    /// # Arguments
    /// * `event` - The mouse event.
    /// * `hovered` - Whether the mouse is over the grid.
    /// * `cx` - The pane's context.
    pub(super) fn mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(layout) = self.layout else {
            return;
        };
        let (cell, side) = layout.cell_at(event.position);
        let blocks = self.blocks_active();
        if let Some(button) = self.mouse.reported {
            let report = self.report_cell(cell, blocks);
            if event.pressed_button.is_some()
                && let Some(report) = report
                && self.mouse.last_report != Some(report)
            {
                let modes = self.terminal.lock().modes();
                self.report_mouse(
                    MouseAction::Motion,
                    Some(button),
                    report,
                    &event.modifiers,
                    modes,
                );
            }
            return;
        }
        if self.mouse.editing && event.pressed_button == Some(gpui::MouseButton::Left) {
            self.editor_drag(cell, side);
            cx.notify();
            return;
        }
        if self.mouse.selecting && event.pressed_button == Some(gpui::MouseButton::Left) {
            let origin = layout.origin();
            let bottom = origin.y + layout.metrics.height * f32::from(layout.rows);
            if blocks {
                if event.position.y < origin.y {
                    self.view.scroll_by(1, layout.rows);
                } else if event.position.y > bottom {
                    self.view.scroll_by(-1, layout.rows);
                }
                let position = self.view.position(cell.row, cell.column);
                self.view.extend_selection(position);
                cx.notify();
                return;
            }
            let mut terminal = self.terminal.lock();
            if event.position.y < origin.y {
                terminal.scroll(ScrollTarget::Lines(1));
            } else if event.position.y > bottom {
                terminal.scroll(ScrollTarget::Lines(-1));
            }
            terminal.extend_selection(cell, side);
            drop(terminal);
            cx.notify();
            return;
        }
        let hover = hovered.then_some(cell);
        if hover != self.mouse.hover {
            self.mouse.hover = hover;
            let modes = self.terminal.lock().modes();
            if let Some(cell) = hover.and_then(|cell| self.report_cell(cell, blocks))
                && modes.mouse.motion
                && !event.modifiers.shift
            {
                self.report_mouse(MouseAction::Motion, None, cell, &event.modifiers, modes);
            }
            self.update_hover(opens_links(PLATFORM, &event.modifiers), cx);
        }
    }

    /// Ends a reported press or a selection drag.
    ///
    /// # Arguments
    /// * `event` - The mouse event.
    /// * `cx` - The pane's context.
    pub(super) fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let blocks = self.blocks_active();
        if let Some(button) = self.mouse.reported.take() {
            if let Some(layout) = self.layout {
                let (cell, _) = layout.cell_at(event.position);
                let report = self.report_cell(cell, blocks).or(self.mouse.last_report);
                let modes = self.terminal.lock().modes();
                if let Some(report) = report {
                    self.report_mouse(
                        MouseAction::Release,
                        Some(button),
                        report,
                        &event.modifiers,
                        modes,
                    );
                }
            }
            return;
        }
        if self.mouse.editing {
            self.mouse.editing = false;
            return;
        }
        if self.mouse.selecting && blocks {
            self.mouse.selecting = false;
            let clicked = self.layout.and_then(|layout| {
                let (cell, _) = layout.cell_at(event.position);
                self.clicked_block(cell.row)
            });
            self.view.finish_selection(clicked);
            cx.notify();
            return;
        }
        if self.mouse.selecting {
            self.mouse.selecting = false;
            let mut terminal = self.terminal.lock();
            if !terminal.has_selection() {
                terminal.clear_selection();
            }
            drop(terminal);
            cx.notify();
        }
    }

    /// Scrolls history, reports the wheel, or sends arrows to full-screen programs.
    ///
    /// # Arguments
    /// * `event` - The wheel event.
    /// * `cx` - The pane's context.
    pub(super) fn scroll_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(layout) = self.layout else {
            return;
        };
        let line_height = layout.metrics.height;
        let delta = event.delta.pixel_delta(line_height).y;
        self.mouse.wheel_lines += f32::from(delta) / f32::from(line_height);
        let lines = self.mouse.wheel_lines.trunc() as i32;
        if lines == 0 {
            return;
        }
        self.mouse.wheel_lines -= lines as f32;
        let modes = self.terminal.lock().modes();
        let (cell, _) = layout.cell_at(event.position);
        let blocks = self.blocks_active();
        let report = self.report_cell(cell, blocks);
        if blocks && (report.is_none() || !modes.mouse.any() || event.modifiers.shift) {
            self.scroll(ScrollTarget::Lines(lines), cx);
        } else if modes.mouse.any()
            && !event.modifiers.shift
            && let Some(cell) = report
        {
            let button = if lines > 0 {
                TermButton::WheelUp
            } else {
                TermButton::WheelDown
            };
            for _ in 0..lines.abs().min(MAX_WHEEL_REPORTS) {
                self.report_mouse(
                    MouseAction::Press,
                    Some(button),
                    cell,
                    &event.modifiers,
                    modes,
                );
            }
        } else if modes.alt_screen && modes.alternate_scroll {
            self.send_report(encode_alternate_scroll(lines, modes.app_cursor));
        } else {
            self.scroll(ScrollTarget::Lines(lines), cx);
        }
    }

    /// Recomputes the hovered link when ⌘ is pressed or released.
    ///
    /// # Arguments
    /// * `event` - The modifiers event.
    /// * `cx` - The pane's context.
    fn on_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_hover(opens_links(PLATFORM, &event.modifiers), cx);
    }

    /// Highlights the link under the mouse while ⌘ is held.
    ///
    /// # Arguments
    /// * `command` - Whether ⌘ is held.
    /// * `cx` - The pane's context.
    fn update_hover(&mut self, command: bool, cx: &mut Context<Self>) {
        let cell = self.mouse.hover.filter(|_| command);
        self.set_hover(cell, cx);
    }

    /// Stores the link under a cell, in the raw grid or the block list.
    ///
    /// # Arguments
    /// * `cell` - The hovered cell, or `None` to clear the hover.
    /// * `cx` - The pane's context.
    fn set_hover(&mut self, cell: Option<ViewportPoint>, cx: &mut Context<Self>) {
        let (link, block_link) = match cell {
            Some(cell) if self.blocks_active() => (
                None,
                self.view
                    .link_at(&mut self.terminal.lock(), cell.row, cell.column),
            ),
            Some(cell) => (self.terminal.lock().link_at(cell), None),
            None => (None, None),
        };
        if link != self.hovered_link || block_link != self.block_link {
            self.hovered_link = link;
            self.block_link = block_link;
            cx.notify();
        }
    }

    /// Converts a viewport cell to the screen cell reported to programs.
    ///
    /// # Arguments
    /// * `cell` - The viewport cell.
    /// * `blocks` - Whether the block list is shown.
    ///
    /// # Returns
    /// The screen cell, or `None` over block rows that are not on the live screen.
    fn report_cell(&self, cell: ViewportPoint, blocks: bool) -> Option<ViewportPoint> {
        if !blocks {
            return Some(cell);
        }
        let row = self.view.screen_row(&self.terminal.lock(), cell.row)?;
        Some(ViewportPoint { row, ..cell })
    }

    /// Re-reads the hovered link after the screen changed under it.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    fn refresh_hover(&mut self, cx: &mut Context<Self>) {
        if self.hovered_link.is_some() || self.block_link.is_some() {
            self.set_hover(self.mouse.hover, cx);
        }
    }

    /// Renders the suggestions switch at the right end of the row above the command editor.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// The switch, or `None` while the editor is hidden.
    fn render_suggestions_toggle(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.editor_active() || self.command.searching() {
            return None;
        }
        let layout = self.layout?;
        let origin = self.view.editor_origin()?;
        let metrics = layout.metrics;
        let grid_left = layout.origin().x - layout.bounds.left();
        let grid_top = layout.origin().y - layout.bounds.top();
        let chip_top = grid_top + metrics.height * (origin - 1) as f32;
        let side = px(TOGGLE_SIZE);
        if chip_top < px(0.0) {
            return None;
        }
        let enabled = self.command.suggestions();
        let label = cx.tr(if enabled {
            Text::SuggestionsOn
        } else {
            Text::SuggestionsOff
        });
        let pane = cx.entity().downgrade();
        Some(
            div()
                .absolute()
                .right(grid_left)
                .top(chip_top + (metrics.height - side) / 2.0)
                .child(
                    IconButton::new("suggestions-toggle", Icon::Suggest, label.to_string())
                        .size(ButtonSize::Small)
                        .selected(enabled)
                        .on_click(move |_, _, cx| {
                            pane.update(cx, |pane, cx| pane.set_suggestions(!enabled, cx))
                                .ok();
                        }),
                )
                .into_any_element(),
        )
    }

    /// Renders the banner shown after the shell exits or fails to start.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// The banner, or `None` while the shell runs.
    fn render_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.run {
            return None;
        }
        let message = match self.status {
            PaneStatus::Exited(code) => format!(
                "{} · {} {}",
                cx.tr(Text::SessionEnded),
                cx.tr(Text::ExitCode),
                format::exit_code(cx.language(), code)
            ),
            PaneStatus::Failed => cx.tr(Text::SpawnFailed).to_string(),
            PaneStatus::Starting | PaneStatus::Running => return None,
        };
        let theme = cx.theme().clone();
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(spacing::S12))
                .px(px(spacing::S12))
                .py(px(spacing::S8))
                .bg(theme.surface[1].hsla())
                .border_t_1()
                .border_color(theme.border.subtle.hsla())
                .text_size(px(font_size::SM))
                .text_color(theme.text.secondary.hsla())
                .child(message)
                .child(
                    Button::new("terminal-restart", cx.tr(Text::Restart))
                        .variant(ButtonVariant::Secondary)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
                )
                .into_any_element(),
        )
    }

    /// Renders the history search beside the command editor, above it when there is room.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// The overlay, or `None` while not searching.
    fn render_search(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.search_anchor = None;
        if !self.command.searching() || !self.editor_active() {
            return None;
        }
        let layout = self.layout?;
        let view = self.command.search_view(SEARCH_ROWS)?;
        let theme = cx.theme().clone();
        let metrics = layout.metrics;
        let item_height = metrics.height + px(spacing::S8);
        let frame = px(spacing::S4 + 1.0);
        let listed = view.items.len().max(1) + 1;
        let estimate = item_height * listed as f32 + frame * 2.0 + px(1.0);
        let pane_height = layout.bounds.size.height;
        let grid_top = layout.origin().y - layout.bounds.top();
        let row_top = |row: i64| grid_top + metrics.height * row as f32;
        let (chip_top, editor_bottom) = match self.view.editor_origin() {
            Some(origin) => {
                let rows = i64::try_from(self.command.row_count()).unwrap_or(1);
                (row_top(origin - 1), row_top(origin + rows))
            }
            None => (pane_height, pane_height),
        };
        let gap = px(spacing::S4);
        let space_above = chip_top - gap;
        let space_below = pane_height - editor_bottom - gap;
        let above = space_above >= estimate || space_above > space_below;
        self.search_above = above;
        let left = layout.origin().x - layout.bounds.left();
        let width = (layout.bounds.size.width - left * 2.0).min(px(SEARCH_MAX_WIDTH));
        let text_offset = px(spacing::S8 + SEARCH_ICON + spacing::S8) + frame;
        let text_inset = (item_height - metrics.height) / 2.0;
        let query_top = if above {
            space_above - frame - item_height + text_inset
        } else {
            editor_bottom + gap + frame + text_inset
        };
        self.search_anchor = Some(point(
            layout.bounds.left() + left + text_offset,
            layout.bounds.top() + query_top,
        ));
        let count = view
            .selected
            .map(|selected| format!("{}/{}", selected + 1, view.total));
        let query = div()
            .flex()
            .items_center()
            .gap(px(spacing::S8))
            .h(item_height)
            .px(px(spacing::S8))
            .child(IconView::new(Icon::Search, theme.text.tertiary.hsla()).size(SEARCH_ICON))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .children(self.query_elements(&view, metrics.height, cx)),
            )
            .children(count.map(|count| {
                div()
                    .flex_none()
                    .text_size(px(font_size::SM))
                    .text_color(theme.text.tertiary.hsla())
                    .child(count)
            }));
        let hover = theme.overlay.hover.hsla();
        let mut items: Vec<AnyElement> =
            view.items
                .iter()
                .map(|item| {
                    let position = item.position;
                    let selected = view.selected == Some(position);
                    let highlights = item.highlight.clone().map(|range| {
                        (
                            range,
                            HighlightStyle {
                                color: Some(theme.accent.hsla()),
                                font_weight: Some(FontWeight::BOLD),
                                ..HighlightStyle::default()
                            },
                        )
                    });
                    div()
                        .id(("history-match", position))
                        .flex()
                        .items_center()
                        .h(item_height)
                        .px(px(spacing::S8))
                        .rounded(px(radius::CONTROL))
                        .when(selected, |el| el.bg(theme.overlay.selected.hsla()))
                        .hover(move |style| style.bg(hover))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.command.accept_match(position);
                                this.view.scroll_to_bottom();
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .child(
                            div().flex_1().min_w(px(0.0)).truncate().child(
                                StyledText::new(item.text.clone()).with_highlights(highlights),
                            ),
                        )
                        .into_any_element()
                })
                .collect();
        if items.is_empty() {
            items.push(
                div()
                    .flex()
                    .items_center()
                    .h(item_height)
                    .px(px(spacing::S8))
                    .text_color(theme.text.tertiary.hsla())
                    .child(cx.tr(Text::NoMatches).to_string())
                    .into_any_element(),
            );
        }
        let divider = div()
            .my(px(spacing::S2))
            .h(px(1.0))
            .bg(theme.border.subtle.hsla())
            .into_any_element();
        let mut children = Vec::with_capacity(items.len() + 2);
        if above {
            children.extend(items.into_iter().rev());
            children.push(divider);
            children.push(query.into_any_element());
        } else {
            children.push(query.into_any_element());
            children.push(divider);
            children.extend(items);
        }
        let room = if above { space_above } else { space_below };
        Some(
            div()
                .id("history-search")
                .absolute()
                .left(left)
                .w(width)
                .when(above, |el| el.bottom(pane_height - space_above))
                .when(!above, |el| el.top(editor_bottom + gap))
                .max_h(room.max(item_height * 2.0))
                .occlude()
                .flex()
                .flex_col()
                .when(above, |el| el.justify_end())
                .overflow_hidden()
                .p(px(spacing::S4))
                .rounded(px(radius::MENU))
                .bg(theme.surface[1].hsla())
                .border_1()
                .border_color(theme.border.normal.hsla())
                .shadow_lg()
                .font_family(TerminalSettings::get(cx).family)
                .text_size(metrics.font_size)
                .line_height(metrics.height)
                .text_color(theme.text.primary.hsla())
                .children(children)
                .into_any_element(),
        )
    }

    /// Renders the completion menu at the completed word, above it when there is room.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// The overlay, or `None` while the menu is closed.
    fn render_completions(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.editor_active() {
            return None;
        }
        let layout = self.layout?;
        let view = self.command.menu_view(MENU_ROWS)?;
        let origin = self.view.editor_origin()?;
        let theme = cx.theme().clone();
        let metrics = layout.metrics;
        let (row, column) = self.command.locate(view.start);
        let item_height = metrics.height + px(spacing::S4);
        let frame = px(spacing::S4 + 1.0);
        let estimate = item_height * view.items.len() as f32 + frame * 2.0;
        let pane = layout.bounds.size;
        let grid_left = layout.origin().x - layout.bounds.left();
        let grid_top = layout.origin().y - layout.bounds.top();
        let word_row = origin.saturating_add(i64::try_from(row).unwrap_or(i64::MAX));
        let word_top = grid_top + metrics.height * word_row as f32;
        let gap = px(spacing::S2);
        let space_above = word_top - gap;
        let space_below = pane.height - word_top - metrics.height - gap;
        let above = space_above >= estimate || space_above > space_below;
        self.completions_above = above;
        let width = px(MENU_MAX_WIDTH).min(pane.width - grid_left * 2.0);
        let lead = frame + px(spacing::S8 + MENU_ICON + spacing::S8);
        let left = (grid_left + metrics.width * column as f32 - lead)
            .min(pane.width - width - grid_left)
            .max(px(0.0));
        let hover = theme.overlay.hover.hsla();
        let mut rows: Vec<AnyElement> =
            view.items
                .iter()
                .enumerate()
                .map(|(offset, item)| {
                    let index = view.first + offset;
                    let selected = index == view.selected;
                    let highlight = matched(&item.label, &view.query).map(|length| {
                        (
                            0..length,
                            HighlightStyle {
                                color: Some(theme.accent.hsla()),
                                font_weight: Some(FontWeight::BOLD),
                                ..HighlightStyle::default()
                            },
                        )
                    });
                    let icon_color = if selected {
                        theme.accent.hsla()
                    } else {
                        theme.text.tertiary.hsla()
                    };
                    div()
                        .id(("completion", index))
                        .flex()
                        .items_center()
                        .gap(px(spacing::S8))
                        .h(item_height)
                        .flex_none()
                        .px(px(spacing::S8))
                        .rounded(px(radius::CONTROL))
                        .when(selected, |el| el.bg(theme.overlay.selected.hsla()))
                        .hover(move |style| style.bg(hover))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.command.accept_completion(Some(index));
                                this.suggest(false, cx);
                                this.view.scroll_to_bottom();
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .child(IconView::new(kind_icon(item.kind), icon_color).size(MENU_ICON))
                        .child(
                            div().flex_none().max_w(width * 0.6).truncate().child(
                                StyledText::new(item.label.clone()).with_highlights(highlight),
                            ),
                        )
                        .children(item.detail.as_ref().map(|detail| {
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_color(theme.text.tertiary.hsla())
                                .child(detail.replace(['\n', '\t'], " "))
                        }))
                        .into_any_element()
                })
                .collect();
        if above {
            rows.reverse();
        }
        let room = if above { space_above } else { space_below };
        Some(
            div()
                .id("completions")
                .absolute()
                .left(left)
                .w(width)
                .when(above, |el| el.bottom(pane.height - space_above))
                .when(!above, |el| el.top(word_top + metrics.height + gap))
                .max_h(room.max(item_height * 2.0))
                .occlude()
                .flex()
                .flex_col()
                .when(above, |el| el.justify_end())
                .overflow_hidden()
                .p(px(spacing::S4))
                .rounded(px(radius::MENU))
                .bg(theme.surface[1].hsla())
                .border_1()
                .border_color(theme.border.normal.hsla())
                .shadow_lg()
                .font_family(TerminalSettings::get(cx).family)
                .text_size(metrics.font_size)
                .line_height(metrics.height)
                .text_color(theme.text.primary.hsla())
                .children(rows)
                .into_any_element(),
        )
    }

    /// Lays out the search query with its selection, composition and caret.
    ///
    /// # Arguments
    /// * `view` - The search state.
    /// * `height` - The caret height.
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// Text pieces and the caret, or the placeholder while the query is empty.
    fn query_elements(
        &self,
        view: &SearchView,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let caret = div()
            .flex_none()
            .w(px(CARET_WIDTH))
            .h(height)
            .bg(theme.accent.hsla())
            .into_any_element();
        if view.query.is_empty() {
            return vec![
                caret,
                div()
                    .text_color(theme.text.tertiary.hsla())
                    .child(cx.tr(Text::SearchHistory).to_string())
                    .into_any_element(),
            ];
        }
        let styled = |range: Range<usize>| {
            let mut highlights = Vec::new();
            let clip = |part: &Range<usize>| {
                let start = part.start.clamp(range.start, range.end);
                let end = part.end.clamp(range.start, range.end);
                (start < end).then(|| start - range.start..end - range.start)
            };
            if let Some(part) = clip(&view.selection) {
                highlights.push((
                    part,
                    HighlightStyle {
                        background_color: Some(theme.selection.hsla()),
                        ..HighlightStyle::default()
                    },
                ));
            }
            if let Some(part) = view.marked.as_ref().and_then(clip) {
                highlights.push((
                    part,
                    HighlightStyle {
                        underline: Some(UnderlineStyle {
                            thickness: px(1.0),
                            color: Some(theme.accent.hsla()),
                            wavy: false,
                        }),
                        ..HighlightStyle::default()
                    },
                ));
            }
            StyledText::new(view.query[range].to_string())
                .with_highlights(highlights)
                .into_any_element()
        };
        let end = view.query.len();
        if !view.selection.is_empty() {
            return vec![styled(0..end)];
        }
        let cursor = view.cursor.min(end);
        let mut pieces = Vec::with_capacity(3);
        if cursor > 0 {
            pieces.push(styled(0..cursor));
        }
        pieces.push(caret);
        if cursor < end {
            pieces.push(styled(cursor..end));
        }
        pieces
    }

    /// Renders the link context menu.
    ///
    /// # Arguments
    /// * `cx` - The pane's context.
    ///
    /// # Returns
    /// The menu, or `None` when closed.
    fn render_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (position, menu) = self.menu.clone()?;
        let entries = match menu {
            Menu::Link(target) => {
                let copy_target = target.clone();
                vec![
                    MenuEntry::Action(
                        MenuAction::new(cx.tr(Text::OpenLink), move |_, cx| open_link(&target, cx))
                            .icon(Icon::ChevronRight),
                    ),
                    MenuEntry::Action(
                        MenuAction::new(cx.tr(Text::CopyLink), move |_, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_target.clone()))
                        })
                        .icon(Icon::Copy),
                    ),
                ]
            }
            Menu::Block(id) => {
                let (command, output) = BlockView::block_text(&self.terminal.lock(), id)?;
                vec![
                    MenuEntry::Action(
                        MenuAction::new(cx.tr(Text::CopyCommand), move |_, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(command.clone()))
                        })
                        .icon(Icon::Copy),
                    ),
                    MenuEntry::Action(
                        MenuAction::new(cx.tr(Text::CopyOutput), move |_, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(output.clone()))
                        })
                        .icon(Icon::Copy),
                    ),
                ]
            }
        };
        let entity = cx.entity().downgrade();
        Some(
            PopoverMenu::new("terminal-menu", entries, move |_, cx| {
                entity
                    .update(cx, |this, cx| {
                        this.menu = None;
                        cx.notify();
                    })
                    .ok();
            })
            .label(cx.tr(Text::MenuTerminal))
            .at(position)
            .into_any_element(),
        )
    }
}

impl Render for TerminalPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let background = cx.theme().background.hsla();
        let banner = self.render_banner(cx);
        let search = self.render_search(cx);
        let completions = self.render_completions(cx);
        let toggle = self.render_suggestions_toggle(cx);
        let menu = self.render_menu(cx);
        div()
            .id("terminal-pane")
            .key_context(context(self.editor_active(), self.copyable()))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .on_action(cx.listener(|this, _: &input::Copy, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &input::Paste, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &input::SelectAll, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &input::Cut, _, cx| this.cut(cx)))
            .on_action(cx.listener(|this, _: &input::Undo, _, cx| this.undo(false, cx)))
            .on_action(cx.listener(|this, _: &input::Redo, _, cx| this.undo(true, cx)))
            .on_action(cx.listener(|this, _: &ClearBuffer, _, cx| this.clear_buffer(cx)))
            .on_action(
                cx.listener(|this, _: &ScrollPageUp, _, cx| this.scroll(ScrollTarget::PageUp, cx)),
            )
            .on_action(cx.listener(|this, _: &ScrollPageDown, _, cx| {
                this.scroll(ScrollTarget::PageDown, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ScrollToTop, _, cx| this.scroll(ScrollTarget::Top, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ScrollToBottom, _, cx| {
                    this.scroll(ScrollTarget::Bottom, cx)
                }),
            )
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(background)
            .child(TerminalElement::new(cx.entity()))
            .children(search)
            .children(completions)
            .children(toggle)
            .children(banner)
            .children(menu)
    }
}

/// Tells whether a shell that starts has to show something before it gets what was typed.
///
/// # Arguments
/// * `typed` - The bytes that wait.
/// * `terminal` - The locked terminal.
///
/// # Returns
/// True on an empty screen, because Git Bash mixes up the keys it finds waiting while it loads; an interrupt lets them go.
fn loads_unseen(typed: &[u8], terminal: &Terminal) -> bool {
    typed.last() != Some(&INTERRUPT) && terminal.live_lines().is_empty()
}

#[cfg(test)]
mod tests {
    use rustle_core::theme::Appearance;

    use super::*;

    #[test]
    fn keys_wait_until_a_loading_shell_shows_something_or_is_interrupted() {
        let palette = palette(&Theme::builtin(Appearance::Dark));
        let mut terminal = Terminal::new(INITIAL_GRID, palette, 0);
        terminal.feed(b"\x1b[2J\x1b[H\x1b]0;Git Bash\x07");
        assert!(loads_unseen(b"ls", &terminal));
        assert!(!loads_unseen(b"ls\x03", &terminal));
        terminal.feed(b"\r\nuser@pc ~\r\n$ ");
        assert!(!loads_unseen(b"ls", &terminal));
    }

    #[test]
    fn every_applied_size_reaches_the_grid_and_the_frame_trace() {
        if let Some(path) = std::env::var_os(trace::FRAMES_VARIABLE) {
            let palette = palette(&Theme::builtin(Appearance::Dark));
            let terminal = SharedTerminal::new(Terminal::new(INITIAL_GRID, palette, 0));
            let mut resize = ResizeState::default();
            for columns in [100, 120] {
                let size = GridSize {
                    columns,
                    ..INITIAL_GRID
                };
                resize.apply(size, &terminal, None);
                assert_eq!(terminal.lock().size(), size);
                assert_eq!(resize.applied, Some(size));
            }
            trace::tests::written(Path::new(&path), 2);
            return;
        }
        let path = std::env::temp_dir().join(format!("rustle-resizes-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "terminal::pane::tests::every_applied_size_reaches_the_grid_and_the_frame_trace",
            ])
            .env(trace::FRAMES_VARIABLE, &path)
            .output()
            .unwrap();
        assert!(ran.status.success(), "{ran:?}");
        let text = std::fs::read_to_string(&path).unwrap();
        let events: Vec<&str> = text
            .lines()
            .filter_map(|line| Some(line.split_once(' ')?.1))
            .collect();
        assert_eq!(events, ["resize 100x24", "resize 120x24"]);
        std::fs::remove_file(&path).unwrap();
    }
}
