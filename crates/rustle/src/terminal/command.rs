use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedReceiver;
use rustle_core::color::Rgba;
use rustle_core::path_style;
use rustle_core::theme::Theme;
use rustle_editor::complete::{Commands, Completion, Item, Kind, Request, complete_in};
use rustle_editor::{Buffer, Editor, History, Layout, cells, width};
use rustle_shell::{
    Analysis, CommandIndex, Dialect, Language, ShellKind, ShellMetadata, Span, SpanKind, analyze,
    sanitize,
};
use rustle_term::{
    CursorShape, CursorSnapshot, Phase, Row, SelectionSpan, Terminal, TextRun, UnderlineStyle,
    encode_alternate_scroll,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::platform::{PLATFORM, is_remote};

use super::ahead::{Typed, first_typed, without_wheel};
use super::completion::AppSources;
use super::folders::{Ask, CurrentFolder, FileCache};
use super::generators::Outputs;
use super::git_bash;
use super::pane::INTERRUPT;
use super::paths::PathCache;

const READY_GRACE: Duration = Duration::from_millis(150);
const STARTUP_GRACE: Duration = Duration::from_secs(5);
const CONSOLE_READY_GRACE: Duration = Duration::from_secs(3);
const SLOW_STARTUP_GRACE: Duration = Duration::from_secs(20);
const BUSY_READING_GRACE: Duration = Duration::from_secs(10);
pub const START_GRACE: Duration = Duration::from_millis(300);
const INTERRUPT_GRACE: Duration = Duration::from_secs(3);
const LAUNCH_TIME: Duration = Duration::from_millis(100);
const ITEM_CHARS: usize = 240;
const LINE_MARK: &str = " ↵ ";
const ELLIPSIS: char = '…';

pub struct EditorRows {
    pub rows: Vec<Row>,
    pub cursor: Option<CursorSnapshot>,
    pub selection: Vec<SelectionSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchItem {
    pub position: usize,
    pub text: String,
    pub highlight: Option<Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchView {
    pub query: String,
    pub cursor: usize,
    pub selection: Range<usize>,
    pub marked: Option<Range<usize>>,
    pub items: Vec<SearchItem>,
    pub selected: Option<usize>,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuView {
    pub start: usize,
    pub query: String,
    pub items: Vec<Item>,
    pub first: usize,
    pub selected: usize,
    pub total: usize,
}

struct Menu {
    completion: Completion,
    selected: usize,
    first: usize,
    explicit: bool,
    chosen: bool,
    text: String,
    cursor: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LintKey {
    revision: u64,
    cursor: usize,
    generation: u64,
    cwd: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Style {
    color: Rgba,
    bold: bool,
    italic: bool,
    underline: UnderlineStyle,
    underline_color: Rgba,
}

#[derive(Default)]
struct RowBuilder {
    row: Row,
    column: u16,
}

impl RowBuilder {
    /// Appends one grapheme, joining narrow cells of the same style into one run.
    ///
    /// # Arguments
    /// * `grapheme` - The grapheme; a tab is drawn as blank cells.
    /// * `style` - Its colors and decorations.
    fn push(&mut self, grapheme: &str, style: &Style) {
        let size = cells(grapheme);
        if size == 0 {
            return;
        }
        let tab = grapheme == "\t";
        let text = if tab {
            " ".repeat(size)
        } else {
            grapheme.to_string()
        };
        let wide = !tab && (size > 1 || grapheme.chars().nth(1).is_some());
        let size = u16::try_from(size).unwrap_or(u16::MAX);
        let column = self.column;
        self.column = self.column.saturating_add(size);
        if !wide
            && let Some(last) = self.row.text.last_mut()
            && !last.wide
            && last.column + last.cells == column
            && same_style(last, style)
        {
            last.text.push_str(&text);
            last.cells += size;
            return;
        }
        self.row.text.push(TextRun {
            column,
            cells: size,
            text,
            color: style.color,
            bold: style.bold,
            italic: style.italic,
            underline: style.underline,
            underline_color: style.underline_color,
            strikethrough: false,
            wide,
        });
    }
}

struct Stop {
    until: Instant,
    prompt_from: Option<usize>,
}

pub struct CommandLine {
    editor: Editor,
    history: History,
    kind: ShellKind,
    git_root: Option<String>,
    metadata: Option<ShellMetadata>,
    index: Option<CommandIndex>,
    commands: Commands,
    files: FileCache,
    outputs: Outputs,
    menu: Option<Menu>,
    suggested: Option<(String, usize)>,
    waiting: Option<bool>,
    arrived: bool,
    dismissed: bool,
    enabled: bool,
    generation: u64,
    paths: Arc<PathCache>,
    analysis: Option<(String, Language, Analysis)>,
    revision: u64,
    lint: Option<(LintKey, Vec<Range<usize>>)>,
    layout: Layout,
    queued: Option<(String, Instant)>,
    held: Vec<u8>,
    sent: Option<usize>,
    secret: bool,
    wheel: bool,
    stopped: Option<Stop>,
    on_its_way: Option<Instant>,
    launches_until: Option<Instant>,
    awaiting: bool,
    idle_since: Option<Instant>,
    launching: bool,
    started_at: Option<Instant>,
    seeded: bool,
}

impl CommandLine {
    /// Creates an empty command line for a shell.
    ///
    /// # Arguments
    /// * `kind` - The shell family, which picks the grammar.
    ///
    /// # Returns
    /// The command line, with no history and no command index yet.
    pub fn new(kind: ShellKind) -> Self {
        Self {
            editor: Editor::new(),
            history: History::new(),
            kind,
            git_root: None,
            metadata: None,
            index: None,
            commands: Commands::default(),
            files: FileCache::default(),
            outputs: Outputs::default(),
            menu: None,
            suggested: None,
            waiting: None,
            arrived: false,
            dismissed: false,
            enabled: true,
            generation: 0,
            paths: Arc::new(PathCache::default()),
            analysis: None,
            revision: 0,
            lint: None,
            layout: Layout::default(),
            queued: None,
            held: Vec::new(),
            sent: None,
            secret: false,
            wheel: false,
            stopped: None,
            on_its_way: None,
            launches_until: None,
            awaiting: false,
            idle_since: None,
            launching: false,
            started_at: None,
            seeded: false,
        }
    }

    /// Returns the shell family.
    ///
    /// # Returns
    /// The kind the command line was set up for.
    pub fn kind(&self) -> ShellKind {
        self.kind
    }

    /// Switches to another shell, forgetting what the previous one reported.
    ///
    /// # Arguments
    /// * `kind` - The new shell family.
    pub fn set_kind(&mut self, kind: ShellKind) {
        self.kind = kind;
        self.git_root = None;
        self.reset();
    }

    /// Reads the paths of the shell from now on as Git Bash writes them.
    ///
    /// # Arguments
    /// * `root` - The folder it shows as `/`.
    pub fn set_git_root(&mut self, root: String) {
        self.git_root = Some(root);
    }

    /// Tells whether the shell reports a search path of Windows, where a file is a command by its ending.
    ///
    /// # Returns
    /// True for PowerShell, cmd and Git Bash.
    pub fn has_windows_path(&self) -> bool {
        matches!(self.kind, ShellKind::PowerShell | ShellKind::Cmd) || self.git_root.is_some()
    }

    /// Rewrites a link of a program so that this system can open it.
    ///
    /// # Arguments
    /// * `link` - The link as it was printed.
    ///
    /// # Returns
    /// The link; one from Git Bash with a path of Windows.
    pub fn local_link(&self, link: &str) -> String {
        match &self.git_root {
            Some(root) => git_bash::link(link, root),
            None => link.to_string(),
        }
    }

    /// Tells whether the shell reads its lines through the console of Windows and takes one at a time.
    ///
    /// # Returns
    /// True for PowerShell and Git Bash; cmd has rules of its own.
    fn behind_a_console(&self) -> bool {
        self.kind == ShellKind::PowerShell || git_bash::is_git_bash(self.kind)
    }

    /// Forgets the shell's names and any submission in flight, keeping the text and history.
    pub fn reset(&mut self) {
        self.metadata = None;
        self.index = None;
        self.commands = Commands::default();
        self.menu = None;
        self.generation += 1;
        self.queued = None;
        self.held.clear();
        self.sent = None;
        self.secret = false;
        self.wheel = false;
        self.stopped = None;
        self.on_its_way = None;
        self.launches_until = None;
        self.awaiting = false;
        self.idle_since = None;
        self.launching = false;
        self.started_at = None;
    }

    /// Returns the text buffer.
    ///
    /// # Returns
    /// The text, selection and composition.
    pub fn buffer(&self) -> &Buffer {
        self.editor.buffer()
    }

    /// Returns the text buffer for editing.
    ///
    /// # Returns
    /// The mutable buffer.
    pub fn buffer_mut(&mut self) -> &mut Buffer {
        self.editor.buffer_mut()
    }

    /// Returns the buffer that takes typing: the search query while searching, else the command text.
    ///
    /// # Returns
    /// The focused buffer.
    pub fn input(&self) -> &Buffer {
        self.editor.input()
    }

    /// Returns the buffer that takes typing, for editing.
    ///
    /// # Returns
    /// The focused buffer.
    pub fn input_mut(&mut self) -> &mut Buffer {
        self.editor.input_mut()
    }

    /// Types text at the caret after dropping control characters and normalizing line breaks.
    ///
    /// # Arguments
    /// * `text` - Typed, composed or pasted text; the one-line search query gets spaces for breaks.
    pub fn insert(&mut self, text: &str) {
        let mut text = clean(text);
        if self.editor.searching() {
            text = text.replace(['\n', '\t'], " ");
        }
        if !text.is_empty() || self.input().marked().is_some() {
            self.editor.input_mut().insert(&text);
        }
    }

    /// Hands out the shell's history file the first time the shell names one.
    ///
    /// # Returns
    /// The absolute path to read, once per command line.
    pub fn history_source(&mut self) -> Option<PathBuf> {
        if self.seeded {
            return None;
        }
        let path = path_style::native(PLATFORM, &self.metadata.as_ref()?.history_file);
        if !path_style::is_absolute(PLATFORM, &path) {
            return None;
        }
        self.seeded = true;
        Some(PathBuf::from(path))
    }

    /// Puts the shell's saved commands below the ones typed in this session.
    ///
    /// # Arguments
    /// * `entries` - The commands, oldest first.
    pub fn seed(&mut self, entries: Vec<String>) {
        let added = self.history.prepend(entries);
        self.editor.history_grew(added);
    }

    /// Tells whether the history search is open.
    ///
    /// # Returns
    /// True while searching.
    pub fn searching(&self) -> bool {
        self.editor.searching()
    }

    /// Opens the history search.
    pub fn open_search(&mut self) {
        self.editor.open_search(&self.history);
    }

    /// Closes the history search, leaving the command text as it was.
    pub fn close_search(&mut self) {
        self.editor.close_search();
    }

    /// Closes the history search and puts the selected match in the editor.
    ///
    /// # Returns
    /// True when a match replaced the command text.
    pub fn accept_search(&mut self) -> bool {
        self.editor.accept_search(&self.history)
    }

    /// Closes the history search and puts a given match in the editor.
    ///
    /// # Arguments
    /// * `position` - The match, zero for the newest.
    ///
    /// # Returns
    /// True when the match replaced the command text.
    pub fn accept_match(&mut self, position: usize) -> bool {
        if let Some((search, _)) = self.editor.search(&self.history) {
            search.select(position);
        }
        self.editor.accept_search(&self.history)
    }

    /// Selects the next older or newer match.
    ///
    /// # Arguments
    /// * `older` - True to step towards older entries.
    pub fn search_step(&mut self, older: bool) {
        if let Some((search, _)) = self.editor.search(&self.history) {
            if older {
                search.older();
            } else {
                search.newer();
            }
        }
    }

    /// Describes the history search for drawing: the query and a window of matches around the selected one.
    ///
    /// # Arguments
    /// * `limit` - How many matches to list.
    ///
    /// # Returns
    /// The view, or `None` when not searching.
    pub fn search_view(&mut self, limit: usize) -> Option<SearchView> {
        let history = &self.history;
        let (search, query) = self.editor.search(history)?;
        let matches = search.matches();
        let selected = search.selected();
        let limit = limit.max(1);
        let needle = query.text().to_lowercase();
        let items = matches
            .iter()
            .enumerate()
            .skip((selected + 1).saturating_sub(limit))
            .take(limit)
            .filter_map(|(position, index)| {
                let text = one_line(history.get(*index)?);
                let highlight = find(&text, &needle);
                Some(SearchItem {
                    position,
                    text,
                    highlight,
                })
            })
            .collect();
        Some(SearchView {
            query: query.text().to_string(),
            cursor: query.cursor(),
            selection: query.selection().range(),
            marked: query.marked(),
            items,
            selected: (!matches.is_empty()).then_some(selected),
            total: matches.len(),
        })
    }

    /// Moves up a line, or back through history from the first line.
    ///
    /// # Arguments
    /// * `extend` - True to extend the selection instead.
    pub fn up(&mut self, extend: bool) {
        self.editor.up(&self.history, extend);
    }

    /// Moves down a line, or forward through history from the last line.
    ///
    /// # Arguments
    /// * `extend` - True to extend the selection instead.
    pub fn down(&mut self, extend: bool) {
        self.editor.down(&self.history, extend);
    }

    /// Records metadata the shell sent.
    ///
    /// # Arguments
    /// * `metadata` - The parsed metadata.
    pub fn set_metadata(&mut self, metadata: ShellMetadata) {
        self.metadata = Some(match &self.git_root {
            Some(root) => git_bash::on_windows(metadata, root),
            None => metadata,
        });
    }

    /// Returns the latest metadata.
    ///
    /// # Returns
    /// Aliases, functions, builtins, options and `PATH`, or `None` before the shell sent any.
    pub fn metadata(&self) -> Option<&ShellMetadata> {
        self.metadata.as_ref()
    }

    /// Tells whether a name runs a command, builtin or function in this shell.
    ///
    /// # Arguments
    /// * `name` - The name.
    ///
    /// # Returns
    /// True when the latest command list knows it as one of those.
    pub fn names_command(&self, name: &str) -> bool {
        let entries = self.commands.entries();
        entries
            .binary_search_by(|entry| entry.name.as_str().cmp(name))
            .is_ok_and(|index| {
                matches!(
                    entries[index].kind,
                    Kind::Command | Kind::Builtin | Kind::Function
                )
            })
    }

    /// Returns the cached `PATH` reader shared with background scans.
    ///
    /// # Returns
    /// The cache.
    pub fn paths(&self) -> Arc<PathCache> {
        Arc::clone(&self.paths)
    }

    /// Installs a freshly built command index and command list, which re-lints the text.
    ///
    /// # Arguments
    /// * `index` - The index, or `None` while too few names are known to call one wrong.
    /// * `commands` - The names to suggest, with their kinds.
    pub fn set_index(&mut self, index: Option<CommandIndex>, commands: Commands) {
        self.index = index;
        self.commands = commands;
        self.generation += 1;
    }

    /// Computes suggestions for the word at the caret and opens the menu when they add something, or refreshes it as it was asked for and picked from.
    ///
    /// # Arguments
    /// * `cwd` - The shell's folder.
    /// * `home` - The user's home folder.
    /// * `explicit` - True for Tab, which opens for any suggestion and takes a lone one at once.
    ///
    /// # Returns
    /// The generators whose output is missing or old in this folder, to run off the main thread.
    pub fn suggest(&mut self, cwd: &Path, home: &Path, explicit: bool) -> Vec<Vec<String>> {
        let answered = self.has_answered();
        let chosen = self.chosen();
        let explicit = explicit || (self.is_as_suggested() && self.follows_tab());
        self.menu = None;
        self.waiting = None;
        self.dismissed = false;
        self.files.begin(match std::mem::take(&mut self.arrived) {
            true => Ask::Arrival,
            false if explicit => Ask::Tab,
            false => Ask::Typing,
        });
        let comments = matches!(
            self.language(),
            Language::Posix(Dialect { comments: true, .. })
        );
        let buffer = self.editor.buffer();
        if !self.enabled
            || self.editor.searching()
            || buffer.marked().is_some()
            || !buffer.selection().is_empty()
            || (buffer.text().is_empty() && !explicit)
        {
            return Vec::new();
        }
        let (text, cursor) = (buffer.text(), buffer.cursor());
        let sources = AppSources {
            commands: &self.commands,
            files: &self.files,
            outputs: &self.outputs,
            cwd,
            git_root: self.git_root.as_deref(),
        };
        let request = Request {
            text,
            cursor,
            cwd,
            home,
            comments,
        };
        let Some(completion) = complete_in(self.kind, &request, &sources) else {
            return Vec::new();
        };
        let late = self.files.is_late();
        self.suggested = Some((text.to_string(), cursor));
        self.waiting = late.then_some(explicit);
        let mut stale: Vec<Vec<String>> = Vec::new();
        let asked = !cwd.as_os_str().is_empty() && (explicit || !is_remote(cwd));
        for generator in completion.generators.iter().filter(|_| asked) {
            if !stale.contains(&generator.script) && self.outputs.stale(cwd, &generator.script) {
                stale.push(generator.script.clone());
            }
        }
        if completion.items.is_empty() || !(explicit || worth_showing(&completion, text)) {
            return stale;
        }
        if explicit && !late && !answered && completion.items.len() == 1 {
            self.apply(&completion, 0);
            return self.suggest(cwd, home, false);
        }
        let text = text.to_string();
        let items = &completion.items;
        let found = chosen.and_then(|(insert, row)| {
            let place = items.iter().position(|item| item.insert == insert)?;
            Some((place, place.saturating_sub(row)))
        });
        let (selected, first) = found.unwrap_or_default();
        self.menu = Some(Menu {
            completion,
            selected,
            first,
            explicit,
            chosen: found.is_some(),
            text,
            cursor,
        });
        stale
    }

    /// Tells whether the last suggestions were asked for with Tab and are open or still to come.
    ///
    /// # Returns
    /// True when Tab was the last key.
    fn follows_tab(&self) -> bool {
        self.waiting == Some(true) || self.live_menu().is_some_and(|menu| menu.explicit)
    }

    /// Tells whether the open menu is an answer to Tab that only another listing changes.
    ///
    /// # Returns
    /// False without a menu, and for a lone item that Tab takes once its folder was read.
    fn has_answered(&self) -> bool {
        self.live_menu()
            .is_some_and(|menu| menu.chosen || menu.completion.items.len() > 1)
    }

    /// Tells which item of the open menu was picked with the arrows.
    ///
    /// # Returns
    /// What it inserts and its row on the screen, or `None` when nobody picked one.
    fn chosen(&self) -> Option<(String, usize)> {
        let menu = self.live_menu().filter(|menu| menu.chosen)?;
        let item = menu.completion.items.get(menu.selected)?;
        Some((item.insert.clone(), menu.selected - menu.first))
    }

    /// Keeps a generator's output for the folder it ran in.
    ///
    /// # Arguments
    /// * `cwd` - The folder.
    /// * `script` - The generator's command line.
    /// * `output` - What it printed.
    ///
    /// # Returns
    /// True when the output changed.
    pub fn store_output(&self, cwd: &Path, script: &[String], output: Arc<str>) -> bool {
        self.outputs.store(cwd, script, output)
    }

    /// Reads folders on other threads from now on, so that none holds up a key.
    ///
    /// # Returns
    /// Gets a message after each reading, true when it brought something new.
    pub fn read_folders_aside(&mut self) -> UnboundedReceiver<bool> {
        self.files.read_aside()
    }

    /// Takes a folder that was read, which may settle whether a command exists and what goes on from the text.
    ///
    /// # Arguments
    /// * `changed` - Whether it holds something else than before.
    ///
    /// # Returns
    /// How the suggestions waiting for it were asked for; `None` when nothing waits for it, the text is another one or the menu already shows what it holds.
    pub fn folder_arrived(&mut self, changed: bool) -> Option<bool> {
        self.generation += u64::from(changed);
        let answered = self.has_answered();
        let explicit = self
            .waiting
            .take_if(|explicit| changed || (*explicit && !answered))?;
        self.arrived = self.is_as_suggested();
        self.arrived.then_some(explicit)
    }

    /// Tells whether the text and caret are still those of the last suggestions, so that more may join them.
    ///
    /// # Returns
    /// False after an edit, a move of the caret or Escape.
    pub fn is_as_suggested(&self) -> bool {
        let suggested = self.suggested.as_ref();
        suggested.is_some_and(|(text, cursor)| self.wants_refresh(text, *cursor))
    }

    /// Tells whether fresh generator output should refresh the suggestions for a text and caret.
    ///
    /// # Arguments
    /// * `text` - The text when the generator started.
    /// * `cursor` - The caret then.
    ///
    /// # Returns
    /// True while nothing changed and the menu was not dismissed.
    pub fn wants_refresh(&self, text: &str, cursor: usize) -> bool {
        let buffer = self.editor.buffer();
        self.enabled
            && !self.dismissed
            && !self.editor.searching()
            && buffer.text() == text
            && buffer.cursor() == cursor
    }

    /// Turns the menu, ghost text and generators on or off for this command line.
    ///
    /// # Arguments
    /// * `enabled` - True to suggest.
    pub fn set_suggestions(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.menu = None;
    }

    /// Tells whether suggestions are on.
    ///
    /// # Returns
    /// True when the menu, ghost text and generators work.
    pub fn suggestions(&self) -> bool {
        self.enabled
    }

    /// Tells whether the completion menu is showing for the text and caret as they stand.
    ///
    /// # Returns
    /// True while the menu is open.
    pub fn menu_open(&self) -> bool {
        self.live_menu().is_some()
    }

    /// Closes the completion menu until the next edit.
    pub fn close_menu(&mut self) {
        self.menu = None;
        self.dismissed = true;
    }

    /// Moves the menu selection one item, wrapping at both ends.
    ///
    /// # Arguments
    /// * `forward` - True for the next, lower-ranked item.
    /// * `rows` - How many items the menu shows at once.
    pub fn select_completion(&mut self, forward: bool, rows: usize) {
        if !self.menu_open() {
            return;
        }
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        let total = menu.completion.items.len().max(1);
        let rows = rows.max(1);
        menu.chosen = true;
        menu.selected = if forward {
            (menu.selected + 1) % total
        } else {
            (menu.selected + total - 1) % total
        };
        if menu.selected < menu.first {
            menu.first = menu.selected;
        } else if menu.selected >= menu.first + rows {
            menu.first = menu.selected + 1 - rows;
        }
    }

    /// Returns the menu items to draw.
    ///
    /// # Arguments
    /// * `rows` - How many items the menu shows at once.
    ///
    /// # Returns
    /// The visible window of items, or `None` while the menu is closed.
    pub fn menu_view(&self, rows: usize) -> Option<MenuView> {
        let menu = self.live_menu()?;
        let items = &menu.completion.items;
        let end = (menu.first + rows).min(items.len());
        Some(MenuView {
            start: menu.completion.range.start,
            query: menu.completion.query.clone(),
            items: items.get(menu.first..end)?.to_vec(),
            first: menu.first,
            selected: menu.selected,
            total: items.len(),
        })
    }

    /// Puts a menu item in place of the word at the caret and closes the menu.
    ///
    /// # Arguments
    /// * `index` - The item, or `None` for the selected one.
    ///
    /// # Returns
    /// True when an item went in.
    pub fn accept_completion(&mut self, index: Option<usize>) -> bool {
        if !self.menu_open() {
            return false;
        }
        let Some(menu) = self.menu.take() else {
            return false;
        };
        let index = index.unwrap_or(menu.selected);
        if index >= menu.completion.items.len() {
            return false;
        }
        self.apply(&menu.completion, index);
        true
    }

    /// Returns the rest of the newest history entry that starts with the text, for the caret at its end.
    ///
    /// # Returns
    /// The dimmed text to draw after the caret, or `None`.
    pub fn ghost(&self) -> Option<&str> {
        let buffer = self.editor.buffer();
        if !self.enabled
            || self.editor.searching()
            || buffer.marked().is_some()
            || !buffer.selection().is_empty()
            || buffer.cursor() != buffer.text().len()
        {
            return None;
        }
        self.history.extension(buffer.text())
    }

    /// Types the ghost text, or only its next word.
    ///
    /// # Arguments
    /// * `word` - True to take one word.
    ///
    /// # Returns
    /// True when there was ghost text to take.
    pub fn accept_ghost(&mut self, word: bool) -> bool {
        let Some(tail) = self.ghost() else {
            return false;
        };
        let take = if word { next_word(tail) } else { tail.len() };
        let piece = tail[..take].to_string();
        self.menu = None;
        self.editor.buffer_mut().insert(&piece);
        true
    }

    /// Returns the menu when it still matches the text and caret.
    ///
    /// # Returns
    /// The menu, or `None`.
    fn live_menu(&self) -> Option<&Menu> {
        let menu = self.menu.as_ref()?;
        let buffer = self.editor.buffer();
        (!self.editor.searching()
            && buffer.marked().is_none()
            && buffer.selection().is_empty()
            && buffer.cursor() == menu.cursor
            && buffer.text() == menu.text)
            .then_some(menu)
    }

    /// Replaces the completed word with an item and puts the caret where the item asks.
    ///
    /// # Arguments
    /// * `completion` - The completion the item belongs to.
    /// * `index` - The item.
    fn apply(&mut self, completion: &Completion, index: usize) {
        let Some(item) = completion.items.get(index) else {
            return;
        };
        let start = completion.range.start;
        let buffer = self.editor.buffer_mut();
        buffer.replace(completion.range.clone(), &item.insert);
        buffer.set_cursor(start + item.caret.unwrap_or(item.insert.len()), false);
    }

    /// Picks the grammar details for the shell's current options.
    ///
    /// # Returns
    /// The language.
    fn language(&self) -> Language {
        match &self.metadata {
            Some(metadata) => Language::new(self.kind, metadata),
            None => Language::new(self.kind, &ShellMetadata::default()),
        }
    }

    /// Tells whether the shell would run the text as it stands.
    ///
    /// # Returns
    /// False while a quote, block, heredoc or continuation is open.
    pub fn complete(&mut self) -> bool {
        self.refresh_analysis();
        self.analysis
            .as_ref()
            .is_some_and(|(_, _, analysis)| analysis.complete)
    }

    /// Empties the editor and records the text in the history.
    ///
    /// # Returns
    /// The submitted text.
    pub fn take(&mut self) -> String {
        self.editor.submit(&mut self.history)
    }

    /// Puts text back after a submission could not be sent.
    ///
    /// # Arguments
    /// * `text` - The text.
    pub fn restore(&mut self, text: &str) {
        self.editor.accept(text);
    }

    /// Finds the offset a click on a cell of the last drawn rows puts the caret at.
    ///
    /// # Arguments
    /// * `row` - Editor row.
    /// * `column` - Cell boundary on that row.
    ///
    /// # Returns
    /// The byte offset.
    pub fn offset_at(&self, row: usize, column: usize) -> usize {
        self.layout.offset_at(self.buffer().text(), row, column)
    }

    /// Finds the cell where an offset is drawn in the last drawn rows.
    ///
    /// # Arguments
    /// * `offset` - Byte offset.
    ///
    /// # Returns
    /// Editor row and column.
    pub fn locate(&self, offset: usize) -> (usize, usize) {
        self.layout.locate(self.buffer().text(), offset)
    }

    /// Counts the rows the editor takes at the last drawn width.
    ///
    /// # Returns
    /// At least one.
    pub fn row_count(&self) -> usize {
        self.layout.rows().len()
    }

    /// Builds the painted rows: highlighted text, lint marks, the composition, the caret and the selection.
    ///
    /// # Arguments
    /// * `columns` - The pane width in cells.
    /// * `theme` - The UI theme.
    /// * `cwd` - The shell's directory, for `autocd` lint.
    /// * `caret` - The caret shape.
    ///
    /// # Returns
    /// Rows, caret and selection counted from the first editor row.
    pub fn rows(
        &mut self,
        columns: u16,
        theme: &Theme,
        cwd: &str,
        caret: CursorShape,
    ) -> EditorRows {
        self.refresh_analysis();
        self.refresh_lint(cwd);
        let buffer = self.editor.buffer();
        let text = buffer.text();
        self.layout = Layout::new(text, columns);
        let spans = self
            .analysis
            .as_ref()
            .map_or(&[][..], |(_, _, analysis)| analysis.spans.as_slice());
        let unknown = self
            .lint
            .as_ref()
            .map_or(&[][..], |(_, ranges)| ranges.as_slice());
        let marked = buffer.marked();
        let rows = self
            .layout
            .rows()
            .iter()
            .map(|range| {
                let mut builder = RowBuilder::default();
                for (index, grapheme) in text[range.clone()].grapheme_indices(true) {
                    let at = range.start + index;
                    builder.push(
                        grapheme,
                        &style_at(at, spans, unknown, marked.as_ref(), theme),
                    );
                }
                builder.row
            })
            .collect::<Vec<Row>>();
        let (row, column) = self.layout.locate(text, buffer.cursor());
        let mut rows = rows;
        if let Some(tail) = self.ghost()
            && let Some(last) = rows.get_mut(row)
        {
            append_ghost(last, column, tail, columns, theme);
        }
        let under = text[buffer.cursor()..]
            .graphemes(true)
            .next()
            .filter(|grapheme| !grapheme.contains('\n'));
        let glyph = under
            .filter(|_| caret == CursorShape::Block)
            .map(|grapheme| caret_glyph(grapheme, cell(column), theme));
        let cursor = (!self.editor.searching()).then_some(CursorSnapshot {
            row: cell(row),
            column: cell(column),
            cells: cell(under.map_or(1, cells).max(1)),
            shape: caret,
            color: theme.accent,
            glyph,
        });
        let selection = buffer.selection();
        let selection = if selection.is_empty() {
            Vec::new()
        } else {
            selection_spans(text, &self.layout, selection.range())
        };
        EditorRows {
            rows,
            cursor,
            selection,
        }
    }

    /// Re-analyzes the text when it or the dialect changed.
    fn refresh_analysis(&mut self) {
        let language = self.language();
        let text = self.editor.buffer().text();
        let fresh = self
            .analysis
            .as_ref()
            .is_some_and(|(cached, cached_language, _)| {
                cached == text && *cached_language == language
            });
        if !fresh {
            self.analysis = Some((text.to_string(), language, analyze(text, language)));
            self.revision += 1;
        }
    }

    /// Re-lints command words when the text, the caret, the index or the directory changed.
    ///
    /// # Arguments
    /// * `cwd` - The shell's directory.
    fn refresh_lint(&mut self, cwd: &str) {
        let Some(index) = &self.index else {
            self.lint = None;
            return;
        };
        let key = LintKey {
            revision: self.revision,
            cursor: self.editor.buffer().cursor(),
            generation: self.generation,
            cwd: cwd.to_string(),
        };
        if self.lint.as_ref().is_some_and(|(cached, _)| *cached == key) {
            return;
        }
        let commands = self
            .analysis
            .as_ref()
            .map_or(&[][..], |(_, _, analysis)| analysis.commands.as_slice());
        let directory = (!cwd.is_empty()).then(|| Path::new(cwd));
        self.files.begin(Ask::Typing);
        let here = CurrentFolder {
            files: &self.files,
            paths: self.paths.as_ref(),
        };
        let ranges = index.unknown(commands, Some(key.cursor), directory, &here);
        self.lint = Some((key, ranges));
    }

    /// Tells whether a submission was sent and the shell has not started or refused it yet.
    ///
    /// # Returns
    /// True between the submission and the next start or ready marker.
    pub fn awaiting(&self) -> bool {
        self.awaiting
    }

    /// Tells whether the shell may still be reading a submission.
    ///
    /// # Returns
    /// True from the moment it went to PowerShell or Git Bash until the shell starts or refuses it, or the wait gets long.
    fn reads_a_line(&self) -> bool {
        self.on_its_way.is_some_and(|until| Instant::now() < until)
    }

    /// Tells whether the shell may still be reading a submission or taking a signal key.
    ///
    /// # Returns
    /// True while what is typed waits behind one of them.
    pub fn on_its_way(&self) -> bool {
        let stop = self.stopped.as_ref();
        self.reads_a_line() || stop.is_some_and(|stop| Instant::now() < stop.until)
    }

    /// Records that the shell has read a submission, whose start it reports at once or, for a subshell of bash, never.
    pub fn line_taken(&mut self) {
        if self.reads_a_line() {
            self.on_its_way = Some(Instant::now() + START_GRACE);
        }
    }

    /// Records that a signal key went to a program whose runtime throws away the keys that come right behind it.
    ///
    /// # Arguments
    /// * `later` - Those already typed, which wait before all others.
    /// * `terminal` - The locked terminal.
    pub fn signalled(&mut self, later: Vec<u8>, terminal: &Terminal) {
        let at_prompt = terminal.modes().bracketed_paste;
        let next_row = if at_prompt {
            cursor_row(terminal) + 1
        } else {
            0
        };
        self.stopped = Some(Stop {
            until: Instant::now() + START_GRACE,
            prompt_from: (!self.awaiting).then_some(next_row),
        });
        self.held.splice(..0, later);
    }

    /// Ends the wait behind a signal key when a shell without marks shows its next prompt.
    ///
    /// # Arguments
    /// * `terminal` - The locked terminal.
    ///
    /// # Returns
    /// True when it does, which bracketed paste tells: a line editor turns it on when it begins to read.
    pub fn reads_after_signal(&mut self, terminal: &Terminal) -> bool {
        let reads = terminal.modes().bracketed_paste;
        let shown = |from: usize| reads && from <= cursor_row(terminal);
        self.stopped
            .take_if(|stop| stop.prompt_from.is_some_and(shown))
            .is_some()
    }

    /// Finds when the next wait is over that ends without a report of the shell.
    ///
    /// # Returns
    /// The time left, or `None` when nothing waits by the clock.
    pub fn next_limit(&self) -> Option<Duration> {
        let now = Instant::now();
        let queued = self.queued.as_ref().map(|(_, since)| *since);
        [
            self.on_its_way,
            self.launches_until,
            self.stopped.as_ref().map(|stop| stop.until),
            self.idle_since.map(|since| since + self.grace()),
            self.started_at.map(|since| since + self.startup_grace()),
            queued.map(|since| since + self.startup_grace()),
        ]
        .into_iter()
        .flatten()
        .filter(|until| now < *until)
        .min()
        .map(|until| until - now)
    }

    /// Returns how long keys wait for a shell that does not say whether it started a submission.
    ///
    /// # Returns
    /// The limit, or `None` for shells that take keys at any time.
    pub fn reading_grace(&self) -> Option<Duration> {
        match self.kind {
            ShellKind::PowerShell => Some(SLOW_STARTUP_GRACE),
            kind => git_bash::is_git_bash(kind).then_some(BUSY_READING_GRACE),
        }
    }

    /// Records that a submission went to the shell.
    pub fn submitted(&mut self) {
        self.awaiting = true;
        self.idle_since = None;
    }

    /// Holds a submission until the shell's line editor is ready.
    ///
    /// # Arguments
    /// * `text` - The submitted text.
    pub fn queue(&mut self, text: String) {
        self.queued = Some((text, Instant::now()));
        self.submitted();
    }

    /// Takes the submission held for the line editor.
    ///
    /// # Returns
    /// The text, if one is waiting.
    pub fn take_queued(&mut self) -> Option<String> {
        self.queued.take().map(|(text, _)| text)
    }

    /// Tells whether keys wait behind a held submission or for the prompt, so that everything runs in the order it was typed.
    ///
    /// # Arguments
    /// * `terminal` - The locked terminal.
    ///
    /// # Returns
    /// False once the wait is long, and for a program that asks something while the shell loads.
    pub fn holds_keys(&self, terminal: &Terminal) -> bool {
        let recent = |since: &Instant| {
            let since = self.started_at.map_or(*since, |start| start.max(*since));
            self.launching || since.elapsed() < self.startup_grace()
        };
        let behind = self.queued.as_ref().is_some_and(|(_, since)| recent(since))
            && match terminal.phase() {
                Some(Phase::Starting) => {
                    !terminal.modes().alt_screen && terminal.cursor_position().column == 0
                }
                Some(Phase::Running) => false,
                Some(Phase::Idle) | None => true,
            };
        let at_prompt = terminal.phase() == Some(Phase::Idle)
            && !terminal.modes().alt_screen
            && (terminal.editing() || (self.sent.is_some() && self.in_grace()));
        behind || at_prompt || terminal.holds_keys() || terminal.reads_ahead() || self.on_its_way()
    }

    /// Decides where keys go: to the shell, after those that waited, or behind what it has not taken yet.
    ///
    /// # Arguments
    /// * `keys` - The bytes for the shell.
    /// * `secret` - True while a program asks for something without showing it.
    /// * `terminal` - The locked terminal.
    ///
    /// # Returns
    /// The bytes to send now, or `None` when they wait; an interrupt drops the waiting ones and only waits for a line that starts.
    pub fn route(&mut self, keys: Vec<u8>, secret: bool, terminal: &Terminal) -> Option<Vec<u8>> {
        let interrupts = keys == [INTERRUPT] && !terminal.reads_ahead();
        if interrupts && let Some(until) = self.interrupt_limit() {
            self.on_its_way = Some(until);
            self.held = keys;
            return None;
        }
        if !interrupts && self.holds_keys(terminal) {
            if self.queued.is_none() && (terminal.reads_ahead() || terminal.editing()) {
                self.sent.get_or_insert(self.held.len());
            }
            self.hold(&keys);
            return None;
        }
        if interrupts && self.kind == ShellKind::Cmd {
            self.queued = None;
        }
        let mut waited = self.release();
        if interrupts {
            waited.clear();
        }
        waited.extend(keys);
        if !terminal.editing() {
            self.sent.get_or_insert(self.held.len());
        }
        self.secret = secret;
        Some(waited)
    }

    /// Decides where keys go as `route` does, and when to look again at those that wait.
    ///
    /// # Arguments
    /// * `keys` - The bytes for the shell.
    /// * `secret` - True while a program asks for something without showing it.
    /// * `terminal` - The locked terminal.
    ///
    /// # Returns
    /// The bytes to send now.
    ///
    /// # Errors
    /// Returns the time until the next limit of the wait, also of one that ends just now, or `None` when only the shell ends it.
    pub fn send_or_wait(
        &mut self,
        keys: Vec<u8>,
        secret: bool,
        terminal: &Terminal,
    ) -> Result<Vec<u8>, Option<Duration>> {
        let before = self.next_limit();
        let sent = self.route(keys, secret, terminal);
        sent.ok_or_else(|| before.into_iter().chain(self.next_limit()).min())
    }

    /// Tells whether keys went to the shell or its programs since the last prompt and may come back, or wait for the next one.
    ///
    /// # Returns
    /// True until that prompt, when what nobody read and what waited is typed into the editor.
    pub fn sent_keys(&self) -> bool {
        self.sent.is_some()
    }

    /// Tells whether the last keys answered a question that hides them, so that no part of them may show up later.
    ///
    /// # Returns
    /// True until other keys or the next prompt.
    pub fn sent_secret(&self) -> bool {
        self.secret
    }

    /// Puts what the shell gave back where it was typed among the keys that wait, unless it is the rest of a password.
    ///
    /// # Arguments
    /// * `unread` - The bytes no program read, where a line break stands for Enter.
    pub fn take_unread(&mut self, unread: &[u8]) {
        let secret = std::mem::take(&mut self.secret);
        let wheel = std::mem::take(&mut self.wheel);
        let at = self.sent.take().unwrap_or(0).min(self.held.len());
        if secret {
            return;
        }
        let mut typed = unread.to_vec();
        for byte in &mut typed {
            if *byte == b'\n' {
                *byte = b'\r';
            }
        }
        if wheel {
            typed = without_wheel(&typed);
        }
        self.held.splice(at..at, typed);
    }

    /// Encodes the wheel as arrow keys for a full-screen program that does not follow the mouse.
    ///
    /// # Arguments
    /// * `lines` - Lines to scroll; positive scrolls up.
    /// * `app_cursor` - Whether the program wants its arrows in application mode.
    ///
    /// # Returns
    /// The bytes for the program, which do not come back as keys when it leaves them unread.
    pub fn turn_wheel(&mut self, lines: i32, app_cursor: bool) -> Vec<u8> {
        self.wheel = true;
        encode_alternate_scroll(lines, app_cursor)
    }

    /// Takes the next waiting key, or the text up to it, to type it into the editor.
    ///
    /// # Returns
    /// What was typed, or `None` when nothing waits.
    pub fn next_typed(&mut self) -> Option<Typed> {
        let (typed, length) = first_typed(&self.held)?;
        self.held.drain(..length);
        Some(typed)
    }

    /// Records that a submission goes to the shell and adds the keys that were typed after it.
    ///
    /// # Arguments
    /// * `keys` - The keys of the submission.
    ///
    /// # Returns
    /// The bytes to send at once; behind a console of Windows the others wait for the command, because its line editor may swallow them.
    pub fn submission(&mut self, mut keys: Vec<u8>) -> Vec<u8> {
        self.submitted();
        if let Some(grace) = self.reading_grace() {
            self.on_its_way = Some(Instant::now() + grace);
            return keys;
        }
        let waited = self.release();
        if !waited.is_empty() {
            self.sent = Some(0);
        }
        keys.extend(waited);
        keys
    }

    /// Takes the keys that wait, except those behind a submission that goes before them.
    ///
    /// # Returns
    /// The bytes for the shell.
    pub fn release(&mut self) -> Vec<u8> {
        match self.queued {
            Some(_) => {
                let waiting = self.held.len();
                let behind = self.sent.map_or(waiting, |first| first.min(waiting));
                self.held.split_off(behind)
            }
            None => self.take_held(),
        }
    }

    /// Keeps keys behind the held submission.
    ///
    /// # Arguments
    /// * `keys` - The bytes for the shell.
    pub fn hold(&mut self, keys: &[u8]) {
        self.held.extend_from_slice(keys);
    }

    /// Takes the keys typed after the held submission.
    ///
    /// # Returns
    /// The bytes for the shell.
    pub fn take_held(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.held)
    }

    /// Puts a held submission that the shell can never take back in the editor, where the keys typed after it belong too.
    ///
    /// # Arguments
    /// * `text` - The submission.
    pub fn give_back(&mut self, text: &str) {
        self.editor_ready();
        self.restore(text);
    }

    /// Gives up the editor for good, for a shell that turned out to be a plain terminal.
    ///
    /// # Returns
    /// Everything typed so far, in order, as keys for the shell.
    pub fn hand_over(&mut self) -> Vec<u8> {
        let typed = match self.take_queued() {
            Some(text) => format!("{text}\r"),
            None => self.take(),
        };
        let mut keys = typed.replace('\n', "\r").into_bytes();
        keys.append(&mut self.held);
        self.set_kind(ShellKind::Other);
        keys
    }

    /// Records that the shell went idle and its line editor should be ready soon.
    pub fn went_idle(&mut self) {
        self.idle_since = Some(Instant::now());
    }

    /// Finds how long an interrupt has to wait, which the shell loses while it reads a line and a program while it starts.
    ///
    /// # Returns
    /// When it goes at the latest, or `None` when it can go now.
    fn interrupt_limit(&self) -> Option<Instant> {
        let now = Instant::now();
        let until = match self.on_its_way {
            Some(until) => until.min(now + INTERRUPT_GRACE),
            None => self.launches_until?,
        };
        (now < until).then_some(until)
    }

    /// Tells how much longer an interrupt waits.
    ///
    /// # Returns
    /// The time left, or `None` when none waits.
    pub fn interrupt_wait(&self) -> Option<Duration> {
        let interrupts = self.held.first() == Some(&INTERRUPT);
        let until = self.on_its_way.filter(|_| interrupts)?;
        until.checked_duration_since(Instant::now())
    }

    /// Records that a command started, whose program takes an interrupt only after a moment.
    pub fn command_started(&mut self) {
        self.awaiting = false;
        let launched = Instant::now() + LAUNCH_TIME;
        self.on_its_way = self.interrupt_wait().map(|_| launched);
        self.launches_until = self.reading_grace().map(|_| launched);
        self.idle_since = None;
    }

    /// Records that the shell's line editor is ready again.
    pub fn editor_ready(&mut self) {
        self.awaiting = false;
        self.stopped = None;
        self.on_its_way = None;
        self.launches_until = None;
        self.idle_since = None;
    }

    /// Tells whether the shell went idle so recently that its line editor is about to be ready.
    ///
    /// # Returns
    /// True within the grace period after a command ended.
    fn in_grace(&self) -> bool {
        self.idle_since
            .is_some_and(|since| since.elapsed() < self.grace())
    }

    /// Tells whether the editor takes the keys of an idle shell.
    ///
    /// # Arguments
    /// * `terminal` - The locked terminal, which can be ahead of the markers followed so far.
    ///
    /// # Returns
    /// True at the prompt, and from the moment the shell went idle for as long as its prompt may take.
    pub fn at_prompt(&self, terminal: &Terminal) -> bool {
        terminal.editing() || terminal.just_idle() || self.in_grace()
    }

    /// Records that the shell is about to start, which takes long while its folder is on a server that does not answer.
    pub fn shell_launches(&mut self) {
        self.launching = true;
    }

    /// Records that the shell process started.
    pub fn shell_started(&mut self) {
        self.launching = false;
        self.started_at = Some(Instant::now());
    }

    /// Tells whether the shell is about to start, or started so recently that its integration may still be loading.
    ///
    /// # Returns
    /// True until the startup grace period is over.
    pub fn starting(&self) -> bool {
        self.launching
            || self
                .started_at
                .is_some_and(|since| since.elapsed() < self.startup_grace())
    }

    /// Returns how long the shell may load its startup files without getting the keys.
    ///
    /// # Returns
    /// The startup grace period, longer behind a console of Windows, where profiles are slow and Git Bash loses the keys it finds.
    pub fn startup_grace(&self) -> Duration {
        if self.behind_a_console() || self.kind == ShellKind::Other {
            SLOW_STARTUP_GRACE
        } else {
            STARTUP_GRACE
        }
    }

    /// Returns how long the editor stays up while the shell's line editor is not ready.
    ///
    /// # Returns
    /// The grace period, longer for PowerShell and Git Bash, whose prompts may run programs, and for cmd, which would lose the keys.
    pub fn grace(&self) -> Duration {
        if self.behind_a_console() || self.kind == ShellKind::Cmd {
            CONSOLE_READY_GRACE
        } else {
            READY_GRACE
        }
    }
}

/// Counts the rows above the cursor, those that left the screen included.
///
/// # Arguments
/// * `terminal` - The terminal.
///
/// # Returns
/// The rows.
fn cursor_row(terminal: &Terminal) -> usize {
    terminal.live_extent().history + usize::from(terminal.cursor_position().row)
}

/// Tells whether a completion is worth opening the menu for while typing.
///
/// # Arguments
/// * `completion` - The completion.
/// * `text` - The editor text.
///
/// # Returns
/// True when an item adds to the typed word and something was typed or the spec offers subcommands or values.
fn worth_showing(completion: &Completion, text: &str) -> bool {
    let typed = text.get(completion.range.clone()).unwrap_or_default();
    let adds = completion
        .items
        .iter()
        .any(|item| item.insert.trim_end() != typed);
    let offered = completion
        .items
        .iter()
        .any(|item| matches!(item.kind, Kind::Subcommand | Kind::Value));
    adds && (!completion.query.is_empty() || offered)
}

/// Finds where the next word of a text ends, leading blanks included.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// The byte length of the blanks and the word after them.
fn next_word(text: &str) -> usize {
    let start = text.len() - text.trim_start().len();
    text[start..]
        .find(char::is_whitespace)
        .map_or(text.len(), |end| start + end)
}

/// Draws the first line of the ghost text dimmed after the caret, cut with an ellipsis at the edge.
///
/// # Arguments
/// * `row` - The caret's row.
/// * `column` - The caret's column.
/// * `tail` - The ghost text.
/// * `columns` - The pane width in cells.
/// * `theme` - The UI theme.
fn append_ghost(row: &mut Row, column: usize, tail: &str, columns: u16, theme: &Theme) {
    let style = Style {
        color: theme.text.tertiary,
        bold: false,
        italic: false,
        underline: UnderlineStyle::None,
        underline_color: theme.text.tertiary,
    };
    let mut builder = RowBuilder {
        row: std::mem::take(row),
        column: cell(column),
    };
    let limit = usize::from(columns).saturating_sub(1);
    let line = tail.split('\n').next().unwrap_or_default();
    let mut cut = line.len() < tail.len();
    for grapheme in line.graphemes(true) {
        if usize::from(builder.column) + cells(grapheme) > limit {
            cut = true;
            break;
        }
        builder.push(grapheme, &style);
    }
    if cut && usize::from(builder.column) < usize::from(columns) {
        builder.push(&ELLIPSIS.to_string(), &style);
    }
    *row = builder.row;
}

/// Normalizes text for the editor: line breaks become newlines and other control characters go.
///
/// # Arguments
/// * `text` - Typed, composed or pasted text.
///
/// # Returns
/// The text with only tabs, newlines and printable characters.
pub fn clean(text: &str) -> String {
    sanitize(&text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Flattens a history entry to one short line for the search list.
///
/// # Arguments
/// * `entry` - The command.
///
/// # Returns
/// The command with line breaks shown as `↵` and long text cut with an ellipsis.
fn one_line(entry: &str) -> String {
    let flat = entry.replace('\t', " ").replace('\n', LINE_MARK);
    match flat.char_indices().nth(ITEM_CHARS) {
        Some((end, _)) => format!("{}{ELLIPSIS}", &flat[..end]),
        None => flat,
    }
}

/// Finds where a lowercase query first appears in a text, ignoring case.
///
/// # Arguments
/// * `text` - The shown text.
/// * `needle` - The lowercase query.
///
/// # Returns
/// The byte range in `text`, or `None` when empty, absent or when case folding moves offsets.
fn find(text: &str, needle: &str) -> Option<Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    let lower = text.to_lowercase();
    if lower.len() != text.len() {
        return None;
    }
    let start = lower.find(needle)?;
    let end = start + needle.len();
    (text.is_char_boundary(start) && text.is_char_boundary(end)).then_some(start..end)
}

/// Builds the character drawn inside a block caret, in the background colour.
///
/// # Arguments
/// * `grapheme` - The character under the caret.
/// * `column` - The caret's column.
/// * `theme` - The UI theme.
///
/// # Returns
/// A one-character run.
fn caret_glyph(grapheme: &str, column: u16, theme: &Theme) -> TextRun {
    let size = cells(grapheme).max(1);
    let text = if grapheme == "\t" {
        " ".to_string()
    } else {
        grapheme.to_string()
    };
    TextRun {
        column,
        cells: cell(size),
        text,
        color: theme.background,
        bold: false,
        italic: false,
        underline: UnderlineStyle::None,
        underline_color: theme.background,
        strikethrough: false,
        wide: size > 1,
    }
}

/// Converts a count to a cell coordinate.
///
/// # Arguments
/// * `value` - The count.
///
/// # Returns
/// The value, saturated at `u16::MAX`.
fn cell(value: usize) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

/// Compares the style of a run with the style of the next cell.
///
/// # Arguments
/// * `run` - The run.
/// * `style` - The next cell's style.
///
/// # Returns
/// True when they can share a run.
fn same_style(run: &TextRun, style: &Style) -> bool {
    run.color == style.color
        && run.bold == style.bold
        && run.italic == style.italic
        && run.underline == style.underline
        && run.underline_color == style.underline_color
}

/// Picks the color, weight and slant of a highlighted span.
///
/// # Arguments
/// * `kind` - The span's role, or `None` for plain text.
/// * `theme` - The UI theme.
///
/// # Returns
/// Color, bold and italic.
fn paint(kind: Option<SpanKind>, theme: &Theme) -> (Rgba, bool, bool) {
    match kind {
        Some(SpanKind::Command | SpanKind::Function) => (theme.foreground, true, false),
        Some(SpanKind::Keyword) => (theme.foreground, false, true),
        Some(SpanKind::Option) => (theme.ansi[4], false, false),
        Some(SpanKind::String) => (theme.ansi[2], false, false),
        Some(SpanKind::Expansion) => (theme.ansi[6], false, false),
        Some(SpanKind::Assignment) => (theme.ansi[5], false, false),
        Some(SpanKind::Operator | SpanKind::Redirection | SpanKind::Heredoc) => {
            (theme.text.secondary, false, false)
        }
        Some(SpanKind::Comment) => (theme.text.tertiary, false, true),
        Some(SpanKind::Argument) | None => (theme.foreground, false, false),
    }
}

/// Styles the grapheme at an offset.
///
/// # Arguments
/// * `at` - Byte offset.
/// * `spans` - Highlight spans, ordered and disjoint.
/// * `unknown` - Command words the shell would not find.
/// * `marked` - The input method's composition.
/// * `theme` - The UI theme.
///
/// # Returns
/// The cell style.
fn style_at(
    at: usize,
    spans: &[Span],
    unknown: &[Range<usize>],
    marked: Option<&Range<usize>>,
    theme: &Theme,
) -> Style {
    let index = spans.partition_point(|span| span.range.end <= at);
    let kind = spans
        .get(index)
        .filter(|span| span.range.start <= at)
        .map(|span| span.kind);
    let (color, bold, italic) = paint(kind, theme);
    let (underline, underline_color) = if marked.is_some_and(|range| range.contains(&at)) {
        (UnderlineStyle::Single, theme.accent)
    } else if unknown.iter().any(|range| range.contains(&at)) {
        (UnderlineStyle::Curly, theme.lint_error)
    } else {
        (UnderlineStyle::None, color)
    };
    Style {
        color,
        bold,
        italic,
        underline,
        underline_color,
    }
}

/// Highlights the selected cells of each row, plus one cell for a selected line break.
///
/// # Arguments
/// * `text` - The text.
/// * `layout` - Its rows.
/// * `selected` - The selected bytes.
///
/// # Returns
/// One span per row that holds part of the selection.
fn selection_spans(text: &str, layout: &Layout, selected: Range<usize>) -> Vec<SelectionSpan> {
    layout
        .rows()
        .iter()
        .enumerate()
        .filter_map(|(row, range)| {
            if selected.end < range.start || selected.start > range.end {
                return None;
            }
            let first = selected.start.clamp(range.start, range.end);
            let last = selected.end.clamp(range.start, range.end);
            let line_break = text.as_bytes().get(range.end) == Some(&b'\n');
            let extra = usize::from(line_break && selected.end > range.end);
            let cells = width(&text[first..last]) + extra;
            (cells > 0).then(|| SelectionSpan {
                row: cell(row),
                column: cell(width(&text[range.start..first])),
                cells: cell(cells),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod unix_tests;

    use super::*;
    use rustle_core::shell::{MarkerKind, encode_marker};
    use rustle_core::theme::Appearance;
    use rustle_editor::Motion;
    use rustle_shell::PathScanner;
    use rustle_term::{GridSize, ScreenOwner};
    use std::fs;

    use crate::terminal::pane::palette;

    const NONCE: &str = "0123456789abcdef";

    struct Names(&'static [&'static str]);

    impl PathScanner for Names {
        fn executables(&self, _directory: &Path) -> Vec<String> {
            self.0.iter().map(|name| name.to_string()).collect()
        }

        fn is_directory(&self, _path: &Path) -> bool {
            false
        }
    }

    fn line(kind: ShellKind, text: &str) -> CommandLine {
        let mut command = CommandLine::new(kind);
        command.insert(text);
        command
    }

    fn texts(rows: &EditorRows) -> Vec<String> {
        rows.rows
            .iter()
            .map(|row| row.text.iter().map(|run| run.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn input_is_cleaned_and_completeness_follows_the_shell() {
        let mut command = line(ShellKind::Zsh, "echo 'a\r\nb\x1b[0m");
        assert_eq!(command.buffer().text(), "echo 'a\nb[0m");
        assert!(!command.complete());
        command.insert("'");
        assert!(command.complete());
        assert_eq!(command.take(), "echo 'a\nb[0m'");
        assert!(command.buffer().is_empty());
        assert!(line(ShellKind::Zsh, "{ echo hi }").complete());
        assert!(!line(ShellKind::Bash, "{ echo hi }").complete());
    }

    fn with_commands(names: &'static [&'static str]) -> CommandLine {
        let mut command = CommandLine::new(ShellKind::Zsh);
        command.set_metadata(ShellMetadata {
            path: "/bin".to_string(),
            ..ShellMetadata::default()
        });
        let metadata = command.metadata().cloned().unwrap_or_default();
        command.set_index(
            Some(CommandIndex::new(&metadata, &Names(names))),
            Commands::new(&metadata, &Names(names)),
        );
        command
    }

    #[test]
    fn names_command_knows_commands_builtins_and_functions_only() {
        let mut command = CommandLine::new(ShellKind::Zsh);
        command.set_metadata(ShellMetadata {
            path: "/bin".to_string(),
            builtins: vec!["cd".to_string()],
            functions: vec!["mkcd".to_string()],
            reserved: vec!["if".to_string()],
            aliases: vec![("ll".to_string(), "ls -la".to_string())],
            ..ShellMetadata::default()
        });
        let metadata = command.metadata().cloned().unwrap_or_default();
        command.set_index(
            Some(CommandIndex::new(&metadata, &Names(&["ls"]))),
            Commands::new(&metadata, &Names(&["ls"])),
        );
        assert!(command.names_command("ls"));
        assert!(command.names_command("cd"));
        assert!(command.names_command("mkcd"));
        assert!(!command.names_command("if"));
        assert!(!command.names_command("ll"));
        assert!(!command.names_command("nothing"));
    }

    fn labels(command: &CommandLine) -> Vec<String> {
        command
            .menu_view(MAX_ROWS)
            .map(|view| view.items.into_iter().map(|item| item.label).collect())
            .unwrap_or_default()
    }

    const MAX_ROWS: usize = 8;

    #[test]
    fn typing_opens_the_menu_and_tab_takes_the_selection() {
        let folder = std::env::temp_dir();
        let mut command = with_commands(&["git", "gitk", "grep"]);
        command.insert("gi");
        command.suggest(&folder, &folder, false);
        assert!(command.menu_open());
        assert_eq!(labels(&command), vec!["git", "gitk"]);
        command.select_completion(true, MAX_ROWS);
        assert_eq!(command.menu_view(MAX_ROWS).unwrap().selected, 1);
        command.select_completion(true, MAX_ROWS);
        assert_eq!(command.menu_view(MAX_ROWS).unwrap().selected, 0);
        command.select_completion(false, MAX_ROWS);
        assert_eq!(command.menu_view(MAX_ROWS).unwrap().selected, 1);
        command.select_completion(false, MAX_ROWS);
        assert!(command.accept_completion(None));
        assert_eq!(command.buffer().text(), "git ");
        assert!(!command.menu_open());
        command.suggest(&folder, &folder, false);
        assert!(labels(&command).contains(&"add".to_string()));
        let total = command.menu_view(MAX_ROWS).unwrap().total;
        for _ in 0..MAX_ROWS + 1 {
            command.select_completion(true, MAX_ROWS);
        }
        let view = command.menu_view(MAX_ROWS).unwrap();
        assert!(total > MAX_ROWS);
        assert_eq!(
            (view.selected, view.first, view.items.len()),
            (MAX_ROWS + 1, 2, MAX_ROWS)
        );
        command.insert("x");
        assert!(!command.menu_open());
        assert!(!command.accept_completion(None));
        command.buffer_mut().delete(Motion::Left);
        command.insert("-");
        command.suggest(&folder, &folder, false);
        assert!(command.menu_open(), "a typed dash lists options");
        command.close_menu();
        assert!(!command.menu_open());
    }

    #[test]
    fn cd_lists_folders_while_typing_and_tab_completes_them() {
        let folder = std::env::temp_dir().join(format!("rustle-cd-menu-{}", std::process::id()));
        fs::create_dir_all(folder.join("Applications")).unwrap();
        fs::create_dir_all(folder.join("Archive")).unwrap();
        fs::write(folder.join("Apple notes.txt"), "x").unwrap();
        let mut command = with_commands(&["git"]);
        command.insert("cd Ap");
        command.suggest(&folder, &folder, false);
        assert!(command.menu_open(), "folders show while typing");
        assert_eq!(labels(&command), vec!["Applications/"]);
        assert!(command.accept_completion(None));
        assert_eq!(command.buffer().text(), "cd Applications/");
        let mut tab = with_commands(&["git"]);
        tab.insert("cd Ar");
        tab.suggest(&folder, &folder, true);
        assert_eq!(tab.buffer().text(), "cd Archive/");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_folder_that_was_read_late_goes_on_with_what_was_asked() {
        let folder = std::env::temp_dir().join(format!("rustle-late-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("only.txt"), "").unwrap();
        let mut command = line(ShellKind::Zsh, "cat on");
        let mut arrivals = command.read_folders_aside();
        let mut next = || {
            futures::executor::block_on(futures::StreamExt::next(&mut arrivals)).unwrap();
        };
        command.suggest(&folder, &folder, false);
        next();
        command.waiting = Some(true);
        assert_eq!(command.folder_arrived(false), Some(true));
        command.suggest(&folder, &folder, true);
        assert_eq!(command.buffer().text(), "cat only.txt ");
        command.waiting = Some(true);
        command.insert("x");
        assert_eq!(
            command.folder_arrived(true),
            None,
            "the text is another one"
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn what_arrives_late_keeps_the_picked_item_and_the_answer_to_tab() {
        let folder = std::env::temp_dir().join(format!("rustle-picked-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        for name in ["b.txt", "c.txt", "d.txt"] {
            fs::write(folder.join(name), "").unwrap();
        }
        let mut command = line(ShellKind::Zsh, "cat ");
        let mut arrivals = command.read_folders_aside();
        let mut news = |command: &CommandLine| {
            let asked = Instant::now();
            while asked.elapsed() < Duration::from_secs(10) {
                match arrivals.try_recv() {
                    Ok(true) => return true,
                    Ok(false) => {}
                    Err(_) => {
                        command.files.begin(Ask::Typing);
                        command.files.look(&folder);
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }
            false
        };
        command.suggest(&folder, &folder, false);
        assert!(news(&command));
        assert!(!command.menu_open(), "a bare file list waits for Tab");
        command.waiting = Some(true);
        command.suggest(&folder, &folder, false);
        assert!(command.menu_open(), "other news leave Tab its answer");
        command.suggest(&folder, &folder, false);
        assert!(command.menu_open(), "and do not take it back");
        let picked = |command: &CommandLine| {
            let view = command.menu_view(2).unwrap();
            let row = view.selected - view.first;
            (view.items[row].label.clone(), row, view.total)
        };
        for _ in 0..2 {
            command.select_completion(true, 2);
        }
        assert_eq!(picked(&command), ("d.txt".to_string(), 1, 3));
        command.waiting = Some(true);
        assert_eq!(command.folder_arrived(false), None, "nothing new to show");
        assert_eq!(picked(&command), ("d.txt".to_string(), 1, 3));
        fs::write(folder.join("a.txt"), "").unwrap();
        fs::remove_file(folder.join("b.txt")).unwrap();
        fs::write(folder.join("c1.txt"), "").unwrap();
        std::thread::sleep(Duration::from_millis(150));
        assert!(news(&command));
        assert_eq!(command.folder_arrived(true), Some(true));
        command.suggest(&folder, &folder, true);
        assert_eq!(picked(&command), ("d.txt".to_string(), 1, 4));
        for name in ["a.txt", "c.txt", "c1.txt"] {
            fs::remove_file(folder.join(name)).unwrap();
        }
        std::thread::sleep(Duration::from_millis(150));
        assert!(news(&command));
        command.waiting = Some(true);
        assert_eq!(command.folder_arrived(true), Some(true));
        command.suggest(&folder, &folder, true);
        assert_eq!(command.buffer().text(), "cat ", "Tab was answered before");
        assert!(command.accept_completion(None));
        assert_eq!(command.buffer().text(), "cat d.txt ");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn tab_takes_a_lone_suggestion_and_files_wait_for_typing() {
        let folder = std::env::temp_dir().join(format!("rustle-menu-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("notes.txt"), "x").unwrap();
        let mut command = with_commands(&["zzlocal", "git"]);
        command.insert("zzl");
        command.suggest(&folder, &folder, true);
        assert_eq!(command.buffer().text(), "zzlocal ");
        assert!(!command.menu_open(), "a bare file list waits for typing");
        command.suggest(&folder, &folder, true);
        assert_eq!(command.buffer().text(), "zzlocal notes.txt ");
        command.insert("no");
        command.suggest(&folder, &folder, false);
        assert_eq!(labels(&command), vec!["notes.txt"]);
        command.insert("x");
        command.suggest(&folder, &folder, false);
        assert!(!command.menu_open(), "nothing starts with the word");
        let mut exact = with_commands(&["git"]);
        exact.insert("git");
        exact.suggest(&folder, &folder, false);
        assert!(!exact.menu_open(), "an exact lone match adds nothing");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn generator_output_refreshes_the_menu_and_the_toggle_turns_everything_off() {
        let folder = std::env::temp_dir().join(format!("rustle-gen-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let mut command = with_commands(&["git"]);
        command.insert("git checkout ");
        let scripts = command.suggest(&folder, &folder, false);
        let branches = scripts
            .iter()
            .find(|script| script.iter().any(|word| word == "branch"))
            .cloned()
            .expect("git checkout asks for branches");
        assert!(command.wants_refresh("git checkout ", 13));
        assert!(!command.wants_refresh("git checkout", 12));
        assert!(command.store_output(&folder, &branches, Arc::from("* main\n  feature/x\n")));
        assert!(!command.store_output(&folder, &branches, Arc::from("* main\n  feature/x\n")));
        let again = command.suggest(&folder, &folder, false);
        assert!(!again.contains(&branches), "fresh output is not run again");
        let shown = labels(&command);
        assert!(shown.contains(&"main".to_string()) && shown.contains(&"feature/x".to_string()));
        assert!(
            command
                .suggest(&std::env::temp_dir(), &folder, false)
                .contains(&branches),
            "another folder has its own output"
        );
        command.close_menu();
        assert!(
            !command.wants_refresh("git checkout ", 13),
            "a dismissed menu stays closed"
        );
        command.set_suggestions(false);
        assert!(!command.suggestions());
        assert!(command.suggest(&folder, &folder, true).is_empty());
        assert!(!command.menu_open());
        assert!(!command.wants_refresh("git checkout ", 13));
        command.take();
        command.insert("git");
        assert_eq!(command.ghost(), None);
        command.set_suggestions(true);
        assert_eq!(command.ghost(), Some(" checkout "));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn ghost_text_comes_from_history_and_goes_in_by_word() {
        let theme = Theme::builtin(Appearance::Dark);
        let mut command = line(ShellKind::Zsh, "git commit -m 'first'");
        command.take();
        command.insert("git c");
        assert_eq!(command.ghost(), Some("ommit -m 'first'"));
        let rows = command.rows(80, &theme, "", CursorShape::Beam);
        assert_eq!(texts(&rows), vec!["git commit -m 'first'"]);
        let ghost = rows.rows[0].text.last().unwrap();
        assert_eq!(ghost.color, theme.text.tertiary);
        assert_eq!(rows.cursor.unwrap().column, 5);
        command.buffer_mut().set_cursor(1, false);
        let block = command
            .rows(80, &theme, "", CursorShape::Block)
            .cursor
            .unwrap();
        assert_eq!(block.shape, CursorShape::Block);
        let glyph = block.glyph.unwrap();
        assert_eq!((glyph.text.as_str(), glyph.column), ("i", 1));
        assert_eq!(glyph.color, theme.background);
        let end = command.buffer().text().len();
        command.buffer_mut().set_cursor(end, false);
        let underline = command.rows(80, &theme, "", CursorShape::Underline);
        assert!(underline.cursor.unwrap().glyph.is_none());
        let narrow = command.rows(10, &theme, "", CursorShape::Beam);
        assert_eq!(texts(&narrow), vec!["git commi…"]);
        command.buffer_mut().set_cursor(0, false);
        assert_eq!(command.ghost(), None);
        assert!(!command.accept_ghost(false));
        let end = command.buffer().text().len();
        command.buffer_mut().set_cursor(end, false);
        assert!(command.accept_ghost(true));
        assert_eq!(command.buffer().text(), "git commit");
        assert!(command.accept_ghost(true));
        assert_eq!(command.buffer().text(), "git commit -m");
        assert!(command.accept_ghost(false));
        assert_eq!(command.buffer().text(), "git commit -m 'first'");
        assert_eq!(command.ghost(), None);
        assert!(command.buffer_mut().undo());
        assert_eq!(command.buffer().text(), "git commit -m");
    }

    #[test]
    fn rows_paint_roles_lint_and_the_caret() {
        let theme = Theme::builtin(Appearance::Dark);
        let mut command = line(ShellKind::Zsh, "gti -v 'x' && ls\tok");
        command.set_metadata(ShellMetadata {
            path: "/bin".to_string(),
            ..ShellMetadata::default()
        });
        let metadata = command.metadata().cloned().unwrap_or_default();
        command.set_index(
            Some(CommandIndex::new(&metadata, &Names(&["ls"]))),
            Commands::default(),
        );
        command.buffer_mut().set_cursor(0, false);
        let rows = command.rows(80, &theme, "", CursorShape::Beam);
        assert_eq!(texts(&rows), vec!["gti -v 'x' && ls    ok"]);
        let runs = &rows.rows[0].text;
        assert_eq!(runs[0].text, "gti");
        assert!(runs[0].bold);
        assert_eq!(runs[0].underline, UnderlineStyle::None);
        assert!(
            runs.iter()
                .any(|run| run.text == "-v" && run.color == theme.ansi[4])
        );
        assert!(
            runs.iter()
                .any(|run| run.text == "'x'" && run.color == theme.ansi[2])
        );
        let end = command.buffer().text().len();
        command.buffer_mut().set_cursor(end, false);
        let rows = command.rows(80, &theme, "", CursorShape::Beam);
        let first = &rows.rows[0].text[0];
        assert_eq!(
            (first.text.as_str(), first.underline),
            ("gti", UnderlineStyle::Curly)
        );
        assert_eq!(first.underline_color, theme.lint_error);
        assert!(
            rows.rows[0]
                .text
                .iter()
                .all(|run| run.text != "ls" || run.underline == UnderlineStyle::None)
        );
        let cursor = rows.cursor.unwrap();
        assert_eq!(
            (cursor.row, cursor.column, cursor.shape),
            (0, 22, CursorShape::Beam)
        );
    }

    #[test]
    fn wide_text_wraps_and_selection_covers_line_breaks() {
        let theme = Theme::builtin(Appearance::Light);
        let mut command = line(ShellKind::Bash, "echo 日本\nab");
        let rows = command.rows(7, &theme, "", CursorShape::Beam);
        assert_eq!(texts(&rows), vec!["echo 日", "本", "ab"]);
        assert!(
            rows.rows[0]
                .text
                .iter()
                .any(|run| run.text == "日" && run.wide)
        );
        command.buffer_mut().set_cursor(5, false);
        let end = command.buffer().text().len() - 1;
        command.buffer_mut().set_cursor(end, true);
        let rows = command.rows(7, &theme, "", CursorShape::Beam);
        let spans: Vec<(u16, u16, u16)> = rows
            .selection
            .iter()
            .map(|span| (span.row, span.column, span.cells))
            .collect();
        assert_eq!(spans, vec![(0, 5, 2), (1, 0, 3), (2, 0, 1)]);
        assert_eq!(command.locate(command.buffer().cursor()), (2, 1));
        assert_eq!(command.offset_at(1, 9), "echo 日本".len());
        assert_eq!(command.row_count(), 3);
    }

    #[test]
    fn submissions_wait_for_the_line_editor_within_the_grace_period() {
        let mut command = CommandLine::new(ShellKind::Zsh);
        command.went_idle();
        assert!(command.in_grace());
        command.queue("ls".to_string());
        assert!(command.awaiting());
        assert!(!command.in_grace());
        command.editor_ready();
        assert!(!command.awaiting());
        assert_eq!(command.take_queued().as_deref(), Some("ls"));
        assert_eq!(command.take_queued(), None);
        command.submitted();
        command.command_started();
        assert!(!command.awaiting());
        command.went_idle();
        command.editor_ready();
        assert!(!command.awaiting() && !command.in_grace());
        assert!(!command.starting());
        command.shell_started();
        assert!(command.starting());
        command.reset();
        assert!(!command.starting());
    }

    #[test]
    fn a_submission_is_on_its_way_from_sending_it_until_the_shell_starts_or_refuses_it() {
        let mut command = CommandLine::new(ShellKind::PowerShell);
        command.queue("dir".to_string());
        assert!(!command.on_its_way());
        command.take_queued();
        command.submission(b"dir\r".to_vec());
        assert!(command.on_its_way());
        command.command_started();
        assert!(!command.on_its_way());
        command.submission(b"dir\r".to_vec());
        command.editor_ready();
        assert!(!command.on_its_way());
        command.line_taken();
        assert!(!command.on_its_way());
        command.submission(b"dir\r".to_vec());
        command.line_taken();
        assert!(command.on_its_way());
        std::thread::sleep(START_GRACE);
        assert!(!command.on_its_way());
    }

    #[test]
    fn keys_behind_a_signal_wait_for_the_prompt_and_not_for_the_start_of_a_command() {
        let mut terminal = starting_shell();
        let mut command = CommandLine::new(ShellKind::Bash);
        assert_eq!(command.next_limit(), None);
        command.submitted();
        command.hold(b"s");
        command.signalled(b"l".to_vec(), &terminal);
        assert!(command.next_limit().is_some_and(|left| left <= START_GRACE));
        command.line_taken();
        command.command_started();
        terminal.feed(b"\x1b[?2004h$ ");
        assert!(!command.reads_after_signal(&terminal));
        assert!(command.on_its_way() && command.holds_keys(&terminal));
        assert_eq!(command.route(b" -a".to_vec(), false, &terminal), None);
        command.editor_ready();
        assert!(!command.on_its_way());
        assert_eq!(command.release(), b"ls -a");
        command.signalled(Vec::new(), &terminal);
        std::thread::sleep(START_GRACE);
        assert!(!command.on_its_way() && command.next_limit().is_none());
    }

    #[test]
    fn keys_that_wait_by_the_clock_always_know_when_to_be_looked_at_again() {
        let terminal = starting_shell();
        for keys in [&b"k"[..], &[INTERRUPT]] {
            for _ in 0..2_000 {
                let mut command = CommandLine::new(ShellKind::PowerShell);
                command.launches_until = Some(Instant::now() + Duration::from_micros(20));
                command.on_its_way = command.launches_until.filter(|_| keys != [INTERRUPT]);
                while let Err(left) = command.send_or_wait(keys.to_vec(), false, &terminal) {
                    assert!(left.is_some(), "{keys:?} would wait for good");
                }
            }
        }
    }

    #[test]
    fn keys_behind_a_signal_wait_until_a_shell_without_marks_shows_its_next_prompt() {
        for (before, stops) in [
            (&b"\x1b[?2004h$ half"[..], &b"^C\x1b[?2004l\r\n"[..]),
            (b"up\r\n", b"^C\r\n"),
        ] {
            let mut terminal = starting_shell();
            let mut command = CommandLine::new(ShellKind::Bash);
            assert!(!command.reads_after_signal(&terminal));
            terminal.feed(before);
            command.signalled(b"ls".to_vec(), &terminal);
            assert!(!command.reads_after_signal(&terminal));
            terminal.feed(stops);
            assert!(!command.reads_after_signal(&terminal));
            terminal.feed(b"\x1b[?2004h$ ");
            assert!(command.reads_after_signal(&terminal));
            assert!(!command.on_its_way() && !command.reads_after_signal(&terminal));
        }
    }

    #[test]
    fn a_key_between_the_shells_marker_and_the_panes_next_turn_goes_to_the_editor() {
        let mut terminal = starting_shell();
        for (kind, ends) in [
            (ShellKind::PowerShell, MarkerKind::Ready),
            (ShellKind::PowerShell, MarkerKind::CommandEnd),
            (ShellKind::Cmd, MarkerKind::CommandEnd),
        ] {
            let mut command = CommandLine::new(kind);
            terminal.feed(&mark(ends));
            assert!(
                command.at_prompt(&terminal),
                "{ends:?} was not followed yet"
            );
            terminal.take_markers();
            assert!(!command.at_prompt(&terminal));
            command.went_idle();
            assert!(command.at_prompt(&terminal));
            terminal.feed(&mark(MarkerKind::EditorReady));
            terminal.take_markers();
            command.editor_ready();
            assert!(command.at_prompt(&terminal));
            terminal.feed(&mark(MarkerKind::CommandStart));
            assert!(!command.at_prompt(&terminal));
        }
    }

    #[test]
    fn a_shell_that_waits_for_its_folder_has_its_whole_grace_period_once_it_starts() {
        let mut command = CommandLine::new(ShellKind::Zsh);
        command.shell_launches();
        assert!(command.starting());
        let long_ago = Instant::now() - STARTUP_GRACE;
        command.queued = Some(("ls".to_string(), long_ago));
        let terminal = starting_shell();
        assert!(command.holds_keys(&terminal));
        command.shell_started();
        assert!(command.starting() && command.holds_keys(&terminal));
        command.started_at = Some(long_ago);
        assert!(!command.starting() && !command.holds_keys(&terminal));
    }

    #[test]
    fn a_shell_that_loses_early_keys_may_load_for_longer_than_the_others() {
        for (kind, loads) in [
            (ShellKind::Zsh, false),
            (ShellKind::PowerShell, true),
            (ShellKind::Other, true),
        ] {
            let mut command = CommandLine::new(kind);
            command.started_at = Some(Instant::now() - STARTUP_GRACE);
            assert_eq!(command.starting(), loads, "{kind:?}");
        }
    }

    #[test]
    fn a_plain_shell_gets_everything_typed_early_in_order() {
        let mut command = line(ShellKind::PowerShell, "dir C:\\\ndir D:\\");
        assert_eq!(command.hand_over(), b"dir C:\\\rdir D:\\");
        assert_eq!(command.kind(), ShellKind::Other);
        let mut command = CommandLine::new(ShellKind::PowerShell);
        command.shell_started();
        command.queue("cd C:\\work".to_string());
        command.hold(b"del *.log");
        command.hold(b"\r");
        assert_eq!(command.hand_over(), b"cd C:\\work\rdel *.log\r");
        assert!(command.take_queued().is_none() && command.take_held().is_empty());
        assert!(!command.awaiting() && command.buffer().is_empty());
    }

    fn starting_shell() -> Terminal {
        let size = GridSize {
            columns: 40,
            rows: 6,
            cell_width: 8,
            cell_height: 16,
        };
        let mut terminal = Terminal::new(size, palette(&Theme::builtin(Appearance::Dark)), 100)
            .with_owner(ScreenOwner::Host);
        terminal.set_marker_nonce(NONCE);
        terminal.start_shell_blocks();
        terminal
    }

    fn mark(kind: MarkerKind) -> Vec<u8> {
        encode_marker(NONCE, kind, b"")
    }

    #[test]
    fn a_submission_the_shell_cannot_take_goes_back_with_the_keys_typed_after_it() {
        let mut command = line(ShellKind::Cmd, "echo too long");
        let text = command.take();
        command.queue(text);
        command.hold(b"dir\r");
        let text = command.take_queued().unwrap();
        assert!(command.awaiting() && command.buffer().is_empty());
        command.give_back(&text);
        assert_eq!(command.buffer().text(), "echo too long");
        assert_eq!(command.buffer().cursor(), text.len());
        assert!(!command.awaiting());
        assert_eq!(command.take_held(), b"dir\r");
    }

    #[test]
    fn an_interrupt_drops_the_lines_that_wait_for_cmd() {
        let terminal = starting_shell();
        for (kind, waits) in [(ShellKind::Cmd, false), (ShellKind::Zsh, true)] {
            let mut command = CommandLine::new(kind);
            command.queue("dir".to_string());
            command.hold(b"cls\r");
            let sent = command.route(vec![INTERRUPT], false, &terminal);
            assert_eq!(sent.as_deref(), Some(&[INTERRUPT][..]));
            assert_eq!(command.take_queued().is_some(), waits);
            assert_eq!(command.take_held().is_empty(), !waits);
        }
    }

    #[test]
    fn an_interrupt_waits_until_the_line_before_it_has_started() {
        let terminal = starting_shell();
        let mut command = CommandLine::new(ShellKind::PowerShell);
        let route =
            |command: &mut CommandLine, keys: &[u8]| command.route(keys.to_vec(), false, &terminal);
        let soon = || Some(Instant::now() + LAUNCH_TIME);
        command.submission(b"dir\r".to_vec());
        for keys in [&b"ab"[..], &[INTERRUPT], &[INTERRUPT], b"cls\r"] {
            assert_eq!(route(&mut command, keys), None);
        }
        assert!(command.interrupt_wait() > Some(LAUNCH_TIME));
        assert!(command.interrupt_wait() <= Some(INTERRUPT_GRACE));
        command.command_started();
        assert!(!command.awaiting());
        assert!(command.on_its_way.is_some() && command.on_its_way <= soon());
        command.on_its_way = Some(Instant::now() + INTERRUPT_GRACE);
        assert_eq!(route(&mut command, b"dir\r"), None);
        command.on_its_way = Some(Instant::now() - LAUNCH_TIME);
        assert_eq!(command.interrupt_wait(), None);
        let waited = command.release();
        assert_eq!(waited, b"\x03cls\rdir\r");
        assert_eq!(route(&mut command, &waited), Some(waited.clone()));
    }

    #[test]
    fn an_interrupt_waits_while_the_program_of_a_line_is_being_started() {
        let terminal = starting_shell();
        let mut command = CommandLine::new(ShellKind::PowerShell);
        let route =
            |command: &mut CommandLine, keys: &[u8]| command.route(keys.to_vec(), false, &terminal);
        command.submission(b"dir\r".to_vec());
        command.command_started();
        let until = command.launches_until.unwrap();
        assert!(until <= Instant::now() + LAUNCH_TIME);
        assert!(!command.on_its_way());
        command.launches_until = Some(until + INTERRUPT_GRACE);
        assert_eq!(route(&mut command, b"y"), Some(b"y".to_vec()));
        assert_eq!(route(&mut command, &[INTERRUPT]), None);
        assert!(command.interrupt_wait().is_some());
        command.editor_ready();
        assert_eq!(command.release(), [INTERRUPT]);
        assert_eq!(route(&mut command, &[INTERRUPT]), Some(vec![INTERRUPT]));
    }

    #[test]
    fn an_interrupt_waits_neither_for_long_nor_for_a_shell_that_takes_it_at_any_time() {
        let terminal = starting_shell();
        let sent = Some(vec![INTERRUPT]);
        let mut late = CommandLine::new(ShellKind::PowerShell);
        late.submission(b"dir\r".to_vec());
        assert_eq!(late.route(vec![INTERRUPT], false, &terminal), None);
        late.on_its_way = Some(Instant::now() - LAUNCH_TIME);
        let waited = late.release();
        assert_eq!(late.route(waited, false, &terminal), sent);
        late.submission(b"dir\r".to_vec());
        late.line_taken();
        let left = late.on_its_way;
        assert_eq!(late.route(vec![INTERRUPT], false, &terminal), None);
        assert_eq!(late.on_its_way, left);
        for kind in [ShellKind::Zsh, ShellKind::Cmd] {
            let mut command = CommandLine::new(kind);
            command.submission(b"ls\r".to_vec());
            assert_eq!(command.route(vec![INTERRUPT], false, &terminal), sent);
            command.command_started();
            assert_eq!(command.route(vec![INTERRUPT], false, &terminal), sent);
        }
    }

    #[test]
    fn keys_wait_behind_a_held_submission_unless_a_program_asks_for_them() {
        let mut terminal = starting_shell();
        let mut command = CommandLine::new(ShellKind::PowerShell);
        assert!(!command.holds_keys(&terminal));
        command.queue("cd C:\\work".to_string());
        assert!(command.holds_keys(&terminal));
        terminal.feed(b"Loading took 900 ms.\r\n");
        assert!(command.holds_keys(&terminal));
        terminal.feed(b"[R] Run once: ");
        assert!(!command.holds_keys(&terminal));
        terminal.feed(b"\r\n\x1b[?1049h");
        assert!(!command.holds_keys(&terminal));
        terminal.feed(b"\x1b[?1049l");
        assert!(command.holds_keys(&terminal));
        terminal.feed(&mark(MarkerKind::Ready));
        terminal.feed(b"half a prompt");
        assert!(command.holds_keys(&terminal));
        terminal.feed(&mark(MarkerKind::CommandStart));
        assert!(!command.holds_keys(&terminal));
        assert_eq!(command.take_queued().as_deref(), Some("cd C:\\work"));
        terminal.feed(&mark(MarkerKind::CommandEnd));
        assert!(!command.holds_keys(&terminal));
    }

    #[test]
    fn keys_that_went_to_the_shell_come_back_where_they_were_typed() {
        let mut terminal = starting_shell();
        let mut command = CommandLine::new(ShellKind::Zsh);
        let sent = |command: &mut CommandLine, terminal: &Terminal, keys: &str| {
            let sent = command.route(keys.into(), false, terminal)?;
            String::from_utf8(sent).ok()
        };
        command.queue("one".to_string());
        assert_eq!(sent(&mut command, &terminal, "two\r"), None);
        terminal.feed(b"Loading ");
        assert_eq!(sent(&mut command, &terminal, "th").as_deref(), Some("th"));
        terminal.feed(b"\r\n");
        assert_eq!(sent(&mut command, &terminal, "ree\r"), None);
        terminal.feed(b"Still ");
        let released = sent(&mut command, &terminal, "four\r");
        assert_eq!(released.as_deref(), Some("ree\rfour\r"));
        terminal.feed(b"\r\n");
        assert_eq!(sent(&mut command, &terminal, "five\r"), None);
        assert!(command.sent_keys());
        command.take_unread(b"three\nfour\n");
        assert!(!command.sent_keys());
        assert_eq!(command.take_queued().as_deref(), Some("one"));
        assert_eq!(command.release(), b"two\rthree\rfour\rfive\r");
    }

    #[test]
    fn keys_wait_while_a_busy_shell_still_reads_what_was_typed_before_its_prompt() {
        let mut terminal = starting_shell();
        let mut command = CommandLine::new(ShellKind::PowerShell);
        assert!(command.route(b"ec".to_vec(), false, &terminal).is_some());
        terminal.feed(&mark(MarkerKind::Ready));
        command.went_idle();
        terminal.feed(&mark(MarkerKind::Unread));
        assert_eq!(command.route(b"ho".to_vec(), false, &terminal), None);
        std::thread::sleep(command.grace());
        let late = command.release();
        assert_eq!(command.route(late, false, &terminal), None);
        assert_eq!(command.route(b" hi\r".to_vec(), false, &terminal), None);
        terminal.feed(&mark(MarkerKind::EditorReady));
        command.editor_ready();
        command.take_unread(b"ec");
        assert_eq!(command.release(), b"echo hi\r");
    }

    #[test]
    fn only_keys_that_were_typed_and_may_be_seen_come_back() {
        let mut terminal = starting_shell();
        let mut command = CommandLine::new(ShellKind::Zsh);
        assert!(command.route(b"a".to_vec(), true, &terminal).is_some());
        command.take_unread(b"secret");
        assert!(command.take_held().is_empty());
        assert!(command.route(b"a".to_vec(), false, &terminal).is_some());
        assert_eq!(command.turn_wheel(-1, false), b"\x1b[B");
        command.take_unread(b"\x1b[Aa\x1b[1;2A\x10\x1bOB");
        assert_eq!(command.take_held(), b"a\x1b[1;2A\x10");
        assert!(
            command
                .route(b"\x1b[A".to_vec(), false, &terminal)
                .is_some()
        );
        command.take_unread(b"\x1b[A");
        assert_eq!(command.take_held(), b"\x1b[A");
        terminal.feed(&mark(MarkerKind::Ready));
        terminal.feed(&mark(MarkerKind::EditorReady));
        terminal.feed(b"\x1b[?1049h");
        assert!(command.route(b"x".to_vec(), false, &terminal).is_some());
        assert!(!command.sent_keys());
    }

    #[test]
    fn the_search_lists_one_line_matches_around_the_selection() {
        let theme = Theme::builtin(Appearance::Dark);
        let mut command = line(ShellKind::Zsh, "draft");
        command.seed(
            [
                "Git log",
                "for a in 1\ndo git add $a\ndone",
                "ls",
                "git status",
            ]
            .map(String::from)
            .to_vec(),
        );
        assert_eq!(command.search_view(3), None);
        command.open_search();
        assert!(command.searching());
        assert!(
            command
                .rows(80, &theme, "", CursorShape::Beam)
                .cursor
                .is_none()
        );
        command.insert("GIT\nx");
        let view = command.search_view(2).unwrap();
        assert_eq!(view.query, "GIT x");
        assert_eq!((view.total, view.selected), (0, None));
        command.input_mut().delete(Motion::Left);
        command.input_mut().delete(Motion::Left);
        let view = command.search_view(2).unwrap();
        assert_eq!((view.total, view.selected, view.cursor), (3, Some(0), 3));
        let items: Vec<(usize, &str, Option<Range<usize>>)> = view
            .items
            .iter()
            .map(|item| (item.position, item.text.as_str(), item.highlight.clone()))
            .collect();
        assert_eq!(
            items,
            vec![
                (0, "git status", Some(0..3)),
                (1, "for a in 1 ↵ do git add $a ↵ done", Some(18..21)),
            ]
        );
        command.search_step(true);
        command.search_step(true);
        let view = command.search_view(2).unwrap();
        assert_eq!(view.selected, Some(2));
        assert_eq!(
            view.items
                .iter()
                .map(|item| item.position)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        command.search_step(false);
        assert!(command.accept_search());
        assert!(!command.searching());
        assert_eq!(command.buffer().text(), "for a in 1\ndo git add $a\ndone");
        command.open_search();
        assert!(command.accept_match(3));
        assert_eq!(command.buffer().text(), "Git log");
        command.open_search();
        command.close_search();
        assert_eq!(command.buffer().text(), "Git log");
        assert_eq!(one_line(&"x".repeat(300)).chars().count(), ITEM_CHARS + 1);
        assert_eq!(find("İstanbul", "i"), None);
        assert_eq!(find("abc", ""), None);
    }
}
