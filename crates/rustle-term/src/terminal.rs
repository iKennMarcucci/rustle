mod cmd;

use std::ops::Range;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side as GridSide};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    CursorShape as AnsiCursorShape, CursorStyle, Handler, NamedColor, Processor, StdSyncHandler,
};
use rustle_core::color::Rgba;
use rustle_core::platform::Platform;
use rustle_core::shell::{MarkerKind, ShellMarker, UNREAD_END};

use crate::blocks::{
    Block, BlockEngine, BlockId, BlockInfo, Limits, Phase, Shed, UNBOUNDED_HISTORY,
};
use crate::frozen::{self, FrozenLine};
use crate::input::{self, Key, KeyModes, Modifiers, MouseModes};
use crate::links::{LinkFinder, LinkKind};
use crate::markers::{MarkerScanner, Piece, Stop, Watch};
use crate::owner::{self, ScreenOwner};
use crate::palette::{ColorResolver, Palette, to_rgb};
use crate::reflow::Reflow;
use crate::snapshot::{
    self, CursorShape, CursorSnapshot, LinkMarks, Row, Snapshot, line_to_viewport, viewport_to_line,
};
use crate::swift::Swift;
use crate::utf8::{self, Utf8Carry};

const HIDE_CURSOR: &[u8] = b"\x1b[?25l";
const ANSWER_LIMIT: Duration = Duration::from_millis(400);
const UNREAD_LIMIT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveExtent {
    pub history: usize,
    pub used: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    pub columns: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows.max(1))
    }

    fn columns(&self) -> usize {
        usize::from(self.columns.max(2))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    Title(String),
    ResetTitle,
    Bell,
    Copy(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modes {
    pub alt_screen: bool,
    pub app_cursor: bool,
    pub bracketed_paste: bool,
    pub focus_reporting: bool,
    pub alternate_scroll: bool,
    pub mouse: MouseModes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewportPoint {
    pub row: u16,
    pub column: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    Simple,
    Block,
    Word,
    Line,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollTarget {
    Lines(i32),
    PageUp,
    PageDown,
    Top,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub target: String,
    pub kind: LinkKind,
    pub start: ViewportPoint,
    pub end: ViewportPoint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveLink {
    pub target: String,
    pub kind: LinkKind,
    pub start: (usize, u16),
    pub end: (usize, u16),
}

#[derive(Clone)]
struct Listener(Sender<Event>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

pub struct Terminal {
    owner: ScreenOwner,
    term: Term<Listener>,
    parser: Processor<StdSyncHandler>,
    swift: Swift,
    events: Receiver<Event>,
    carry: Utf8Carry,
    scanner: Option<MarkerScanner>,
    markers: Vec<ShellMarker>,
    unread: Option<Instant>,
    engine: Option<BlockEngine>,
    reflow: Reflow,
    told: Option<String>,
    replies: Vec<u8>,
    notices: Vec<TerminalEvent>,
    size: GridSize,
    palette: Palette,
    dirty: bool,
    links: LinkFinder,
    live_floor: Option<(BlockId, usize)>,
    history: usize,
}

impl Terminal {
    /// Creates a terminal with an empty grid.
    ///
    /// # Arguments
    /// * `size` - Grid size and cell size in pixels.
    /// * `palette` - Colors used for rendering and color queries.
    /// * `history` - Scrollback lines kept above the screen.
    ///
    /// # Returns
    /// The terminal, ready to be fed program output.
    pub fn new(size: GridSize, palette: Palette, history: usize) -> Self {
        let (sender, events) = mpsc::channel();
        let config = Config {
            scrolling_history: history,
            ..Config::default()
        };
        Self {
            owner: ScreenOwner::default(),
            term: Term::new(config, &size, Listener(sender)),
            parser: Processor::new(),
            swift: Swift::default(),
            events,
            carry: Utf8Carry::default(),
            scanner: None,
            markers: Vec::new(),
            unread: None,
            engine: None,
            reflow: Reflow::default(),
            told: None,
            replies: Vec::new(),
            notices: Vec::new(),
            size,
            palette,
            dirty: true,
            links: LinkFinder::default(),
            live_floor: None,
            history,
        }
    }

    /// Says who else keeps a copy of the screen, before any block starts.
    ///
    /// # Arguments
    /// * `owner` - `Host` for a terminal behind a Windows console host.
    ///
    /// # Returns
    /// The terminal.
    pub fn with_owner(mut self, owner: ScreenOwner) -> Self {
        self.owner = owner;
        self
    }

    /// Parses program output, never splitting a UTF-8 character across parser calls.
    ///
    /// # Arguments
    /// * `bytes` - Bytes read from the PTY.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.feed_since(bytes, Instant::now());
    }

    /// Parses program output that may have waited, leaving out answers a console host no longer expects.
    ///
    /// # Arguments
    /// * `bytes` - Bytes read from the PTY.
    /// * `arrived` - The earliest moment they can have been written.
    pub fn feed_since(&mut self, bytes: &[u8], arrived: Instant) {
        let mut rest = self.without_repeated_place(bytes);
        while let Some((at, redraw)) = self.reflow.redraw_in(rest) {
            self.parse(&rest[..at], arrived);
            let end = at + redraw.length();
            if self.reflow.follow(&mut self.term, &redraw) {
                self.parse(&rest[at..end], arrived);
            }
            rest = &rest[end..];
        }
        self.parse(rest, arrived);
        self.reflow.parsed(&self.term);
    }

    /// Leaves out the place a host repeats after an answer: in a block it is known, or of an older size.
    ///
    /// # Arguments
    /// * `bytes` - The first output after the answer.
    ///
    /// # Returns
    /// The output to parse; all of it in a plain pane and at cmd's prompt, where the host's place counts.
    fn without_repeated_place<'a>(&mut self, bytes: &'a [u8]) -> &'a [u8] {
        let known = self.owner == ScreenOwner::Host
            && self
                .engine
                .as_ref()
                .is_some_and(|engine| !engine.holds_keys());
        self.told
            .take()
            .filter(|_| known)
            .and_then(|place| bytes.strip_prefix(place.as_bytes()))
            .unwrap_or(bytes)
    }

    /// Parses program output and handles the markers in it.
    ///
    /// # Arguments
    /// * `bytes` - Bytes read from the PTY.
    /// * `arrived` - The earliest moment they can have been written.
    fn parse(&mut self, bytes: &[u8], arrived: Instant) {
        self.expire_sync();
        let Self {
            carry,
            parser,
            swift,
            term,
            scanner,
            markers,
            unread,
            engine,
            ..
        } = self;
        let mut asked = None;
        let mut keep = |marker: ShellMarker| match marker.kind {
            MarkerKind::Unread => {
                *unread = Some(Instant::now());
                asked = Some(!marker.payload.is_empty());
            }
            kind => {
                if matches!(kind, MarkerKind::EditorReady | MarkerKind::CommandStart) {
                    *unread = None;
                }
                markers.push(marker);
            }
        };
        let mut refused = false;
        let mut cleared = false;
        carry.split(bytes, |chunk| match engine {
            Some(engine) => bounded(chunk, engine.limits().chunk, |part| {
                scan(scanner, part, |piece| {
                    swift.advance(parser, term, piece.bytes);
                    engine.heard(piece.text, term);
                    match piece.stop {
                        Some(Stop::Marker(marker)) => {
                            refused |= marker.kind == MarkerKind::Refused
                                && engine.phase() == Phase::Starting;
                            cleared |= marker.kind == MarkerKind::Clear;
                            engine.apply(&marker, term, parser);
                            let prompt = marker.kind == MarkerKind::PromptEnd;
                            keep(marker);
                            if prompt && engine.editing() {
                                keep(cmd::editor_ready());
                            }
                        }
                        Some(Stop::Alternate) => engine.before_alternate(term, parser),
                        Some(Stop::Question) => engine.question_heard(),
                        None => {}
                    }
                });
                engine.spill(term);
            }),
            None => scan(scanner, chunk, |piece| {
                swift.advance(parser, term, piece.bytes);
                if let Some(Stop::Marker(marker)) = piece.stop {
                    keep(marker);
                }
            }),
        });
        if refused {
            self.stop_blocks();
        }
        if cleared {
            self.live_floor = None;
        }
        self.dirty |= self.parser.sync_bytes_count() < bytes.len();
        self.answer(self.owner == ScreenOwner::Host && arrived.elapsed() > ANSWER_LIMIT);
        if let Some(whole_line) = asked {
            self.replies.extend_from_slice(UNREAD_END);
            self.replies.extend(whole_line.then_some(b'\r'));
        }
        self.raise_live_floor();
    }

    /// Remembers the tallest live region of the running block so it never shrinks while it runs.
    fn raise_live_floor(&mut self) {
        if self.term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        let used = self.used_rows();
        let floor = self.running_block().map(|(info, _)| match self.live_floor {
            Some((id, floor)) if id == info.id => (id, floor.max(used)),
            _ => (info.id, used),
        });
        self.live_floor = floor;
    }

    /// Counts the screen rows down to the cursor or the last written row, without cmd's own lines.
    ///
    /// # Returns
    /// The rows in use.
    fn used_rows(&self) -> usize {
        let grid = self.term.grid();
        let history = grid.history_size();
        let cursor = usize::try_from(grid.cursor.point.line.0).unwrap_or(0) + 1;
        let written = owner::written_rows(&self.term) - history;
        let shown = self.shown_rows().saturating_sub(history);
        cursor.max(written).min(shown)
    }

    /// Counts the grid rows down to the first one that holds a line between Rustle and cmd.
    ///
    /// # Returns
    /// Every row of history and screen for other shells and while a command runs.
    fn shown_rows(&self) -> usize {
        let rows = self.term.grid().history_size() + self.term.screen_lines();
        let own = self.engine.as_ref();
        own.and_then(|engine| engine.own_row(&self.term))
            .map_or(rows, |row| row.min(rows))
    }

    /// Starts recognizing shell integration markers that carry this nonce.
    ///
    /// # Arguments
    /// * `nonce` - The nonce given to the shell; markers with any other nonce are ignored.
    pub fn set_marker_nonce(&mut self, nonce: &str) {
        let watch = match self.owner {
            ScreenOwner::Rustle => Watch::Markers,
            ScreenOwner::Host => Watch::Host,
        };
        self.scanner = Some(MarkerScanner::new(Some(nonce), watch));
    }

    /// Splits output into command blocks driven by the shell integration markers.
    pub fn start_shell_blocks(&mut self) {
        self.use_engine(BlockEngine::integrated(self.owner, Limits::DEFAULT));
    }

    /// Shows the whole output of a program as one block that ends when the program does.
    ///
    /// # Arguments
    /// * `title` - The block header.
    /// * `cwd` - The program's working directory.
    pub fn start_process_block(&mut self, title: &str, cwd: &str) {
        let engine = BlockEngine::process(self.owner, title, cwd, Limits::DEFAULT);
        self.use_engine(engine);
    }

    /// Shows stored blocks as finished blocks, with nothing running or blinking below them.
    ///
    /// # Arguments
    /// * `blocks` - The blocks, oldest first.
    pub fn show_stored_blocks(&mut self, blocks: Vec<Block>) {
        self.use_engine(BlockEngine::stored(blocks, Limits::DEFAULT));
        self.feed(HIDE_CURSOR);
    }

    /// Starts a process-lifetime block, resetting the terminal when an earlier one finished.
    ///
    /// # Arguments
    /// * `title` - The block header.
    /// * `cwd` - The folder the process runs in.
    ///
    /// # Returns
    /// False when a block is still running.
    pub fn begin_process_block(&mut self, title: &str, cwd: &str) -> bool {
        let Some(engine) = self.engine.as_mut() else {
            self.start_process_block(title, cwd);
            return true;
        };
        if engine.phase() != Phase::Idle {
            return false;
        }
        self.carry.take();
        self.parser.advance(&mut self.term, b"\x1bc");
        engine.begin_process(title, cwd);
        self.live_floor = None;
        self.dirty = true;
        self.drain_events();
        self.replies.clear();
        true
    }

    /// Sets the cursor shape used while the program has not asked for its own.
    ///
    /// # Arguments
    /// * `shape` - The shape; a program's own choice still wins while it runs.
    pub fn set_default_cursor(&mut self, shape: CursorShape) {
        let shape = match shape {
            CursorShape::Block => AnsiCursorShape::Block,
            CursorShape::HollowBlock => AnsiCursorShape::HollowBlock,
            CursorShape::Beam => AnsiCursorShape::Beam,
            CursorShape::Underline => AnsiCursorShape::Underline,
        };
        let history = self.history_limit();
        self.drain_events();
        self.term.set_options(Config {
            scrolling_history: history,
            default_cursor_style: CursorStyle {
                shape,
                blinking: false,
            },
            ..Config::default()
        });
        let _title_repeat = self.events.try_recv();
        self.dirty = true;
    }

    /// Changes how many history lines the live grid holds before moving the oldest ones into blocks.
    ///
    /// # Arguments
    /// * `spill_at` - History size that triggers a move.
    /// * `keep` - History size left after a move.
    pub fn set_spill_limits(&mut self, spill_at: usize, keep: usize) {
        if let Some(engine) = self.engine.as_mut() {
            let limits = engine.limits();
            engine.set_limits(Limits {
                spill_at: spill_at.max(1),
                keep: keep.min(spill_at.max(1) - 1),
                ..limits
            });
        }
    }

    /// Changes how much output the blocks may hold before the oldest lines go.
    ///
    /// # Arguments
    /// * `bytes` - The memory of the lines in all blocks.
    pub fn set_output_limit(&mut self, bytes: usize) {
        if let Some(engine) = self.engine.as_mut() {
            let limits = engine.limits();
            engine.set_limits(Limits {
                held: bytes,
                ..limits
            });
        }
    }

    /// Says how much history the grid may hold, which has no end once an engine moves it into blocks.
    ///
    /// # Returns
    /// The lines.
    fn history_limit(&self) -> usize {
        match &self.engine {
            Some(engine) if !engine.loading() => UNBOUNDED_HISTORY,
            _ => self.history,
        }
    }

    /// Installs a block engine; history is never dropped because the engine moves it into blocks.
    ///
    /// # Arguments
    /// * `engine` - The engine.
    fn use_engine(&mut self, engine: BlockEngine) {
        self.engine = Some(engine);
        let history = self.history_limit();
        self.term.grid_mut().update_history(history);
        if self.owner == ScreenOwner::Host && self.scanner.is_none() {
            self.scanner = Some(MarkerScanner::new(None, Watch::Host));
        }
        self.dirty = true;
    }

    /// Goes on as a classic terminal, for a shell that cannot run its integration.
    fn stop_blocks(&mut self) {
        self.engine = None;
        self.term.grid_mut().update_history(self.history);
    }

    /// Writes a dim line of Rustle's own into the output.
    ///
    /// # Arguments
    /// * `text` - The line.
    pub fn note(&mut self, text: &str) {
        let Self {
            engine,
            term,
            parser,
            ..
        } = self;
        match engine {
            Some(engine) => engine.note(text, term, parser),
            None => self.feed(format!("\x1b[2m{text}\x1b[0m\r\n").as_bytes()),
        }
        self.dirty = true;
    }

    /// Counts the oldest grid rows that are already shown in a block.
    ///
    /// # Returns
    /// The rows no live view may show again.
    fn recorded(&self) -> usize {
        match &self.engine {
            Some(engine) if !self.term.mode().contains(TermMode::ALT_SCREEN) => {
                engine.recorded(&self.term)
            }
            _ => 0,
        }
    }

    /// Returns the block lifecycle phase.
    ///
    /// # Returns
    /// The phase, or `None` for a classic terminal without blocks.
    pub fn phase(&self) -> Option<Phase> {
        self.engine.as_ref().map(BlockEngine::phase)
    }

    /// Returns the finished blocks, oldest first.
    ///
    /// # Returns
    /// The blocks; empty for a classic terminal.
    pub fn blocks(&self) -> &[Block] {
        self.engine.as_ref().map_or(&[], BlockEngine::blocks)
    }

    /// Shows blocks from an earlier session above the ones this terminal records.
    ///
    /// # Arguments
    /// * `blocks` - The earlier blocks, oldest first.
    ///
    /// # Returns
    /// False when there is no block engine or a block already started.
    pub fn restore_blocks(&mut self, blocks: Vec<Block>) -> bool {
        let restored = self
            .engine
            .as_mut()
            .is_some_and(|engine| engine.restore(blocks));
        self.dirty |= restored;
        restored
    }

    /// Tells whether a block came from an earlier session.
    ///
    /// # Arguments
    /// * `id` - The block.
    ///
    /// # Returns
    /// True for restored blocks.
    pub fn is_restored(&self, id: BlockId) -> bool {
        self.engine
            .as_ref()
            .is_some_and(|engine| engine.is_restored(id))
    }

    /// Returns the block whose output is in the live grid.
    ///
    /// # Returns
    /// Its header and the lines already moved out of the grid, or `None`.
    pub fn running_block(&self) -> Option<(&BlockInfo, &[FrozenLine])> {
        self.engine.as_ref().and_then(BlockEngine::running)
    }

    /// Counts what a block has let go of from its start since it began, because there was too much output.
    ///
    /// # Arguments
    /// * `id` - The block, finished or running.
    ///
    /// # Returns
    /// The lines and the rows they took, none for every block but the oldest.
    pub fn shed_by(&self, id: BlockId) -> Shed {
        self.engine
            .as_ref()
            .map_or_else(Shed::default, |engine| engine.shed_by(id))
    }

    /// Counts how often the blocks were cleared, by the user or by the shell.
    ///
    /// # Returns
    /// The count.
    pub fn clears(&self) -> u64 {
        self.engine.as_ref().map_or(0, BlockEngine::clears)
    }

    /// Returns the working directory the shell last reported.
    ///
    /// # Returns
    /// The path, empty when unknown.
    pub fn cwd(&self) -> &str {
        self.engine.as_ref().map_or("", BlockEngine::cwd)
    }

    /// Returns a counter that changes whenever blocks are added, removed or finished.
    ///
    /// # Returns
    /// The revision, zero for a classic terminal.
    pub fn blocks_revision(&self) -> u64 {
        self.engine.as_ref().map_or(0, BlockEngine::revision)
    }

    /// Tells whether the shell's line editor owns the live grid.
    ///
    /// # Returns
    /// True while the shell waits at its prompt.
    pub fn editing(&self) -> bool {
        self.engine.as_ref().is_some_and(BlockEngine::editing)
    }

    /// Tells whether the shell is taking back what was typed before its prompt.
    ///
    /// # Returns
    /// True from its question until the prompt that brings the text, for a short time at most.
    pub fn reads_ahead(&self) -> bool {
        self.unread
            .is_some_and(|since| since.elapsed() < UNREAD_LIMIT)
    }

    /// Records the exit status of a program shown as a process block.
    ///
    /// # Arguments
    /// * `code` - The exit status.
    pub fn process_exited(&mut self, code: i32) {
        if let Some(engine) = self.engine.as_mut() {
            engine.process_exited(code);
            self.dirty = true;
        }
    }

    /// Returns the live grid's logical lines, history included, for tests and diagnostics.
    ///
    /// # Returns
    /// The text of each logical line, without trailing empty lines.
    pub fn live_lines(&self) -> Vec<String> {
        let history = i32::try_from(self.term.grid().history_size()).unwrap_or(i32::MAX);
        let bottom = i32::try_from(self.term.screen_lines()).unwrap_or(i32::MAX) - 1;
        let mut lines = frozen::freeze(&self.term, Line(-history), 0, Line(bottom));
        frozen::trim_trailing_empty(&mut lines);
        lines.iter().map(|line| line.text().to_string()).collect()
    }

    /// Returns the default background and foreground, including program overrides.
    ///
    /// # Returns
    /// Background and foreground colors.
    pub fn default_colors(&self) -> (Rgba, Rgba) {
        let resolver = ColorResolver {
            palette: &self.palette,
            overrides: self.term.colors(),
        };
        (
            resolver.slot(NamedColor::Background as usize),
            resolver.slot(NamedColor::Foreground as usize),
        )
    }

    /// Measures the part of the live grid worth showing under the blocks.
    ///
    /// # Returns
    /// History lines, and screen rows down to the cursor or the last written row, without those in a block.
    pub fn live_extent(&self) -> LiveExtent {
        let floor = match (self.live_floor, self.running_block()) {
            (Some((id, floor)), Some((info, _)))
                if id == info.id && !self.term.mode().contains(TermMode::ALT_SCREEN) =>
            {
                floor.min(self.term.screen_lines())
            }
            _ => 0,
        };
        let history = self.term.grid().history_size();
        let recorded = self.recorded();
        LiveExtent {
            history: history.saturating_sub(recorded),
            used: (self.used_rows().max(floor)).saturating_sub(recorded.saturating_sub(history)),
        }
    }

    /// Counts the live rows above a row of the screen.
    ///
    /// # Arguments
    /// * `row` - The screen row.
    ///
    /// # Returns
    /// The index the live functions know it by.
    pub fn live_index(&self, row: u16) -> usize {
        (self.term.grid().history_size() + usize::from(row)).saturating_sub(self.recorded())
    }

    /// Finds the screen row of a live row.
    ///
    /// # Arguments
    /// * `index` - The row, counted from the oldest live line.
    ///
    /// # Returns
    /// The screen row, or `None` for a row in history.
    pub fn screen_row(&self, index: usize) -> Option<u16> {
        u16::try_from(self.live_line(index).0).ok()
    }

    /// Counts the rows the live functions can return.
    ///
    /// # Returns
    /// History and screen, without the rows that are already in a block.
    fn live_count(&self) -> usize {
        self.shown_rows().saturating_sub(self.recorded())
    }

    /// Builds paintable rows of the live grid, links underlined.
    ///
    /// # Arguments
    /// * `first` - First row, counted from the oldest history line.
    /// * `count` - Number of rows.
    /// * `hovered` - The hovered link, painted in the link color.
    ///
    /// # Returns
    /// The rows that exist and the cursor, with rows counted from `first`.
    pub fn live_rows(
        &mut self,
        first: usize,
        count: usize,
        hovered: Option<&LiveLink>,
    ) -> (Vec<Row>, Option<CursorSnapshot>) {
        let count = count.min(self.live_count().saturating_sub(first));
        let top = self.live_line(first);
        let bottom = top + signed(count) - 1;
        let marks = LinkMarks {
            visible: self.links.links_between(&self.term, top, bottom),
            hovered: hovered.map(|link| (self.live_point(link.start), self.live_point(link.end))),
        };
        snapshot::build_lines(&self.term, &self.palette, top, count, &marks)
    }

    /// Finds the link under a cell of the live grid.
    ///
    /// # Arguments
    /// * `index` - The row, counted from the oldest history line.
    /// * `column` - The column.
    ///
    /// # Returns
    /// The link and its cells, or `None`.
    pub fn live_link_at(&mut self, index: usize, column: u16) -> Option<LiveLink> {
        if index >= self.live_count() || usize::from(column) >= self.term.columns() {
            return None;
        }
        let top = self.live_line(0).0;
        let point = Point::new(self.live_line(index), Column(usize::from(column)));
        let link = self.links.link_at(&self.term, point)?;
        let cell = |point: Point| {
            (
                usize::try_from(point.line.0 - top).unwrap_or(0),
                u16::try_from(point.column.0).unwrap_or(u16::MAX),
            )
        };
        Some(LiveLink {
            target: link.target,
            kind: link.kind,
            start: cell(link.start),
            end: cell(link.end),
        })
    }

    /// Converts a live row index to a grid line.
    ///
    /// # Arguments
    /// * `index` - The row, counted from the oldest history line.
    ///
    /// # Returns
    /// The grid line; negative lines are history.
    fn live_line(&self, index: usize) -> Line {
        Line(signed(index + self.recorded()) - signed(self.term.grid().history_size()))
    }

    /// Converts a live cell to a grid point.
    ///
    /// # Arguments
    /// * `cell` - Row counted from the oldest history line, and column.
    ///
    /// # Returns
    /// The grid point.
    fn live_point(&self, cell: (usize, u16)) -> Point {
        Point::new(self.live_line(cell.0), Column(usize::from(cell.1)))
    }

    /// Returns the text of some cells of a live row.
    ///
    /// # Arguments
    /// * `index` - The row, counted from the oldest history line.
    /// * `cells` - The columns to copy.
    ///
    /// # Returns
    /// The text, without trailing blanks where the line ends, and whether the row continues on the next one.
    pub fn live_text(&self, index: usize, cells: Range<u16>) -> (String, bool) {
        if index >= self.live_count() {
            return (String::new(), false);
        }
        let line = self.live_line(index);
        let wraps = frozen::wraps(&self.term, line);
        let last = &self.term.grid()[line][Column(self.term.columns() - 1)];
        let spacer = last.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER);
        let end = usize::from(cells.end).min(self.term.columns() - usize::from(spacer));
        if usize::from(cells.start) >= end {
            return (String::new(), wraps);
        }
        let mut text = self.term.bounds_to_string(
            Point::new(line, Column(usize::from(cells.start))),
            Point::new(line, Column(end - 1)),
        );
        if !wraps {
            text.truncate(text.trim_end().len());
        }
        (text, wraps)
    }

    /// Builds paintable rows for wrapped rows of a frozen line.
    ///
    /// # Arguments
    /// * `line` - The frozen line.
    /// * `columns` - Row width in cells.
    /// * `rows` - The wrapped rows wanted.
    /// * `hovered` - Characters of the hovered link.
    ///
    /// # Returns
    /// One row per wanted row, in the current palette.
    pub fn frozen_rows(
        &self,
        line: &FrozenLine,
        columns: u16,
        rows: Range<usize>,
        hovered: Option<Range<usize>>,
    ) -> Vec<Row> {
        let resolver = ColorResolver {
            palette: &self.palette,
            overrides: self.term.colors(),
        };
        snapshot::frozen_rows(line, columns, rows, hovered, &resolver)
    }

    /// Takes the shell integration markers parsed since the last call.
    ///
    /// # Returns
    /// The markers in stream order.
    pub fn take_markers(&mut self) -> Vec<ShellMarker> {
        std::mem::take(&mut self.markers)
    }

    /// Tells whether the shell went idle and nobody took the marker that says so yet.
    ///
    /// # Returns
    /// True until the next `take_markers`, because the terminal is ahead of whoever follows its markers.
    pub fn just_idle(&self) -> bool {
        self.phase() == Some(Phase::Idle)
            && self.markers.iter().any(|marker| {
                matches!(
                    marker.kind,
                    MarkerKind::Ready | MarkerKind::CommandEnd | MarkerKind::ExitCode
                )
            })
    }

    /// Counts markers rejected for a wrong nonce or a malformed payload.
    ///
    /// # Returns
    /// Zero when markers are not being recognized.
    pub fn foreign_markers(&self) -> usize {
        self.scanner.as_ref().map_or(0, MarkerScanner::foreign)
    }

    /// Shows a carried partial character as U+FFFD once the PTY reaches end of file.
    pub fn finish(&mut self) {
        if !self.carry.take().is_empty() {
            self.parser.advance(
                &mut self.term,
                char::REPLACEMENT_CHARACTER.to_string().as_bytes(),
            );
        }
        self.parser.stop_sync(&mut self.term);
        if let Some(engine) = self.engine.as_mut() {
            engine.finish(&mut self.term, &mut self.parser);
        }
        self.dirty = true;
        self.drain_events();
    }

    /// Turns queued terminal events into PTY replies and UI notices.
    fn drain_events(&mut self) {
        self.answer(false);
    }

    /// Turns queued terminal events into PTY replies and UI notices.
    ///
    /// # Arguments
    /// * `late` - True to leave out cursor positions, which would move the host's cursor back.
    fn answer(&mut self, late: bool) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::PtyWrite(text) if late && text.ends_with('R') => {}
                Event::PtyWrite(text) => {
                    self.replies.extend_from_slice(text.as_bytes());
                    self.told = text.strip_suffix('R').map(|place| format!("{place}H"));
                }
                Event::ColorRequest(index, format) => {
                    let resolver = ColorResolver {
                        palette: &self.palette,
                        overrides: self.term.colors(),
                    };
                    let reply = format(to_rgb(resolver.slot(index)));
                    self.replies.extend_from_slice(reply.as_bytes());
                }
                Event::TextAreaSizeRequest(format) => {
                    let reply = format(WindowSize {
                        num_lines: self.size.rows,
                        num_cols: self.size.columns,
                        cell_width: self.size.cell_width,
                        cell_height: self.size.cell_height,
                    });
                    self.replies.extend_from_slice(reply.as_bytes());
                }
                Event::Title(title) if self.follow_title(&title) => {}
                Event::Title(title) => self.notices.push(TerminalEvent::Title(title)),
                Event::ResetTitle => self.notices.push(TerminalEvent::ResetTitle),
                Event::Bell => self.notices.push(TerminalEvent::Bell),
                Event::ClipboardStore(_, text) => self.notices.push(TerminalEvent::Copy(text)),
                _ => {}
            }
        }
    }

    /// Takes the bytes the terminal must send back to the program, in order.
    ///
    /// # Returns
    /// Replies to device, color and size queries; empty when there are none.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.replies)
    }

    /// Takes title, bell and clipboard notices raised by the program.
    ///
    /// # Returns
    /// The notices in arrival order.
    pub fn take_events(&mut self) -> Vec<TerminalEvent> {
        std::mem::take(&mut self.notices)
    }

    /// Reports and clears whether visible content changed since the last call.
    ///
    /// # Returns
    /// True when a redraw is needed.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Returns when buffered synchronized output must be shown even without its end marker.
    ///
    /// # Returns
    /// The deadline, or `None` when no synchronized update is pending.
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// Applies buffered synchronized output whose deadline has passed.
    pub fn expire_sync(&mut self) {
        if self
            .sync_deadline()
            .is_some_and(|deadline| deadline <= Instant::now())
        {
            self.parser.stop_sync(&mut self.term);
            self.dirty = true;
            self.drain_events();
        }
    }

    /// Resizes the grid, reflowing wrapped lines.
    ///
    /// # Arguments
    /// * `size` - The new grid and cell size.
    pub fn resize(&mut self, size: GridSize) {
        if size != self.size {
            self.size = size;
            match self.engine.as_mut() {
                Some(engine) => engine.resize(size, &mut self.term, &mut self.reflow),
                None if self.owner == ScreenOwner::Host => {
                    self.reflow.resize(&mut self.term, size, false, &mut []);
                }
                None => self.term.resize(size),
            }
            self.dirty = true;
        }
    }

    /// Returns the current grid size.
    ///
    /// # Returns
    /// Columns, rows and cell size.
    pub fn size(&self) -> GridSize {
        self.size
    }

    /// Replaces the theme palette.
    ///
    /// # Arguments
    /// * `palette` - The new colors.
    pub fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
        self.dirty = true;
    }

    /// Builds what the renderer paints, with every visible link underlined.
    ///
    /// # Arguments
    /// * `hover` - The cell under the mouse while ⌘ is held; its link takes the link color.
    ///
    /// # Returns
    /// The visible rows, cursor and selection.
    pub fn snapshot(&mut self, hover: Option<ViewportPoint>) -> Snapshot {
        let hovered = hover
            .map(|point| self.grid_point(point))
            .and_then(|point| self.links.link_at(&self.term, point))
            .map(|link| (link.start, link.end));
        let marks = LinkMarks {
            visible: self.links.visible_links(&self.term),
            hovered,
        };
        snapshot::build(&self.term, &self.palette, &marks)
    }

    /// Reads the modes that change input encoding and scrolling.
    ///
    /// # Returns
    /// The current modes.
    pub fn modes(&self) -> Modes {
        let mode = *self.term.mode();
        Modes {
            alt_screen: mode.contains(TermMode::ALT_SCREEN),
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            focus_reporting: mode.contains(TermMode::FOCUS_IN_OUT),
            alternate_scroll: mode.contains(TermMode::ALTERNATE_SCROLL),
            mouse: MouseModes {
                click: mode.contains(TermMode::MOUSE_REPORT_CLICK),
                drag: mode.contains(TermMode::MOUSE_DRAG),
                motion: mode.contains(TermMode::MOUSE_MOTION),
                sgr: mode.contains(TermMode::SGR_MOUSE),
                utf8: mode.contains(TermMode::UTF8_MOUSE),
            },
        }
    }

    /// Encodes a key press for the program using the current modes.
    ///
    /// # Arguments
    /// * `platform` - The system the keyboard belongs to.
    /// * `key` - The key.
    /// * `modifiers` - Modifiers held with it.
    ///
    /// # Returns
    /// The bytes to write, or `None` when the key produces no input.
    pub fn encode_key(
        &self,
        platform: Platform,
        key: Key,
        modifiers: Modifiers,
    ) -> Option<Vec<u8>> {
        if let Some(bytes) = self.encode_console_key(key, modifiers) {
            return Some(bytes);
        }
        let mode = *self.term.mode();
        let modes = KeyModes {
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            line_feed_new_line: mode.contains(TermMode::LINE_FEED_NEW_LINE),
        };
        input::encode_key(platform, key, modifiers, modes)
    }

    /// Encodes pasted text, bracketing it when the program asked for it.
    ///
    /// # Arguments
    /// * `text` - The clipboard text.
    ///
    /// # Returns
    /// The bytes to write.
    pub fn encode_paste(&self, text: &str) -> Vec<u8> {
        input::encode_paste(text, self.term.mode().contains(TermMode::BRACKETED_PASTE))
    }

    /// Records a focus change and builds the report the program asked for.
    ///
    /// # Arguments
    /// * `focused` - Whether the pane has keyboard focus.
    ///
    /// # Returns
    /// The focus report when mode 1004 is set and focus changed.
    pub fn set_focused(&mut self, focused: bool) -> Option<Vec<u8>> {
        if self.term.is_focused == focused {
            return None;
        }
        self.term.is_focused = focused;
        self.dirty = true;
        self.term
            .mode()
            .contains(TermMode::FOCUS_IN_OUT)
            .then(|| input::encode_focus(focused))
    }

    /// Scrolls the viewport through history.
    ///
    /// # Arguments
    /// * `target` - How far to scroll; positive lines move up into history.
    pub fn scroll(&mut self, target: ScrollTarget) {
        let scroll = match target {
            ScrollTarget::Lines(lines) => Scroll::Delta(lines),
            ScrollTarget::PageUp => Scroll::PageUp,
            ScrollTarget::PageDown => Scroll::PageDown,
            ScrollTarget::Top => Scroll::Top,
            ScrollTarget::Bottom => Scroll::Bottom,
        };
        self.term.scroll_display(scroll);
        self.dirty = true;
    }

    /// Converts a viewport point to a grid point.
    ///
    /// # Arguments
    /// * `point` - Row and column in the viewport.
    ///
    /// # Returns
    /// The grid point, clamped to the grid.
    fn grid_point(&self, point: ViewportPoint) -> Point {
        let rows = self.term.screen_lines().saturating_sub(1);
        let row = usize::from(point.row).min(rows);
        let column = usize::from(point.column).min(self.term.columns().saturating_sub(1));
        Point::new(
            viewport_to_line(row, self.term.grid().display_offset()),
            Column(column),
        )
    }

    /// Converts a grid point to a viewport point.
    ///
    /// # Arguments
    /// * `point` - The grid point.
    ///
    /// # Returns
    /// The viewport point, clamped to the first or last row when off screen.
    fn viewport_point(&self, point: Point) -> ViewportPoint {
        let offset = self.term.grid().display_offset();
        let rows = self.term.screen_lines();
        let row = line_to_viewport(point.line, offset, rows).unwrap_or_else(|| {
            if point.line < viewport_to_line(0, offset) {
                0
            } else {
                u16::try_from(rows.saturating_sub(1)).unwrap_or(u16::MAX)
            }
        });
        ViewportPoint {
            row,
            column: u16::try_from(point.column.0).unwrap_or(u16::MAX),
        }
    }

    /// Starts a selection at a viewport point.
    ///
    /// # Arguments
    /// * `kind` - Character, block, word or line selection.
    /// * `point` - Where the mouse went down.
    /// * `side` - Which half of the cell was hit.
    pub fn start_selection(&mut self, kind: SelectionKind, point: ViewportPoint, side: Side) {
        let kind = match kind {
            SelectionKind::Simple => SelectionType::Simple,
            SelectionKind::Block => SelectionType::Block,
            SelectionKind::Word => SelectionType::Semantic,
            SelectionKind::Line => SelectionType::Lines,
        };
        let point = self.grid_point(point);
        self.term.selection = Some(Selection::new(kind, point, grid_side(side)));
        self.dirty = true;
    }

    /// Moves the active end of the selection.
    ///
    /// # Arguments
    /// * `point` - The mouse position in the viewport.
    /// * `side` - Which half of the cell is under the mouse.
    pub fn extend_selection(&mut self, point: ViewportPoint, side: Side) {
        let point = self.grid_point(point);
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, grid_side(side));
            self.dirty = true;
        }
    }

    /// Removes the selection.
    pub fn clear_selection(&mut self) {
        if self.term.selection.take().is_some() {
            self.dirty = true;
        }
    }

    /// Selects the whole scrollback and screen.
    pub fn select_all(&mut self) {
        let start = Point::new(self.term.topmost_line(), Column(0));
        let end = Point::new(self.term.bottommost_line(), self.term.last_column());
        let mut selection = Selection::new(SelectionType::Simple, start, GridSide::Left);
        selection.update(end, GridSide::Right);
        self.term.selection = Some(selection);
        self.dirty = true;
    }

    /// Tells whether a non-empty selection exists.
    ///
    /// # Returns
    /// True when there is selected text.
    pub fn has_selection(&self) -> bool {
        self.term
            .selection
            .as_ref()
            .is_some_and(|selection| !selection.is_empty())
    }

    /// Returns the selected text with wrapped lines joined and no trailing newlines.
    ///
    /// # Returns
    /// The text, or `None` without a selection.
    pub fn selected_text(&self) -> Option<String> {
        self.term
            .selection_to_string()
            .map(|text| text.trim_end_matches('\n').to_string())
            .filter(|text| !text.is_empty())
    }

    /// Tells the block engine that the editor is sending a command, so the shell's echo is dropped.
    ///
    /// # Arguments
    /// * `text` - The submitted text, used as the block header.
    ///
    /// # Returns
    /// False when the shell is not idle with its line editor ready; nothing should be sent then.
    pub fn submit(&mut self, text: &str) -> bool {
        let Self {
            engine,
            term,
            parser,
            ..
        } = self;
        let accepted = engine
            .as_mut()
            .is_some_and(|engine| engine.submit(text, term, parser));
        self.dirty |= accepted;
        accepted
    }

    /// Notes keys that go to the shell or a program, because a shell may show those nobody read.
    ///
    /// # Arguments
    /// * `keys` - The bytes sent.
    pub fn keys_sent(&mut self, keys: &[u8]) {
        if let Some(engine) = self.engine.as_mut() {
            engine.keys_sent(keys);
        }
    }

    /// Clears finished blocks, or scrollback and screen in a classic terminal, keeping the cursor line.
    pub fn clear_buffer(&mut self) {
        if let Some(engine) = self.engine.as_mut() {
            engine.clear_blocks();
            self.dirty = true;
            return;
        }
        if !self.term.mode().contains(TermMode::ALT_SCREEN) {
            let cursor = self.term.grid().cursor.point;
            let above = usize::try_from(cursor.line.0).unwrap_or(0);
            if above > 0 {
                Handler::scroll_up(&mut self.term, above);
                Handler::goto(&mut self.term, 0, cursor.column.0);
            }
        }
        self.term.grid_mut().clear_history();
        self.term.scroll_display(Scroll::Bottom);
        self.term.selection = None;
        self.dirty = true;
    }

    /// Finds the link under a viewport point.
    ///
    /// # Arguments
    /// * `point` - Row and column in the viewport.
    ///
    /// # Returns
    /// The link target and the cells it spans, or `None`.
    pub fn link_at(&mut self, point: ViewportPoint) -> Option<Link> {
        let grid_point = self.grid_point(point);
        let link = self.links.link_at(&self.term, grid_point)?;
        Some(Link {
            target: link.target,
            kind: link.kind,
            start: self.viewport_point(link.start),
            end: self.viewport_point(link.end),
        })
    }

    /// Returns the text of a grid line, for tests and diagnostics.
    ///
    /// # Arguments
    /// * `row` - Row counted from the top of the viewport.
    ///
    /// # Returns
    /// The row's text without trailing blanks.
    pub fn row_text(&self, row: u16) -> String {
        let line = Line(i32::from(row));
        let end = Point::new(line, self.term.last_column());
        self.term
            .bounds_to_string(Point::new(line, Column(0)), end)
            .trim_end()
            .to_string()
    }

    /// Returns how many lines the viewport is scrolled back into history.
    ///
    /// # Returns
    /// Zero when the viewport shows the live screen.
    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// Returns the cursor position on the screen.
    ///
    /// # Returns
    /// The cursor's row and column, ignoring scrollback.
    pub fn cursor_position(&self) -> ViewportPoint {
        let point = self.term.grid().cursor.point;
        ViewportPoint {
            row: u16::try_from(point.line.0).unwrap_or(0),
            column: u16::try_from(point.column.0).unwrap_or(u16::MAX),
        }
    }
}

/// Converts a row count to a grid offset.
///
/// # Arguments
/// * `value` - The count.
///
/// # Returns
/// The count as a signed line offset, saturated.
fn signed(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// Feeds output to a sink in slices no longer than a limit, each ending on a character boundary.
///
/// # Arguments
/// * `bytes` - Output that ends on a character boundary.
/// * `limit` - Largest slice, at least four bytes.
/// * `sink` - Receives the slices in order.
fn bounded(mut bytes: &[u8], limit: usize, mut sink: impl FnMut(&[u8])) {
    while bytes.len() > limit {
        let cut = limit - utf8::incomplete_tail(&bytes[..limit]);
        let (head, rest) = bytes.split_at(cut.max(1));
        sink(head);
        bytes = rest;
    }
    if !bytes.is_empty() {
        sink(bytes);
    }
}

/// Splits output at shell markers when they are being recognized.
///
/// # Arguments
/// * `scanner` - The marker scanner, if any.
/// * `bytes` - The output slice.
/// * `sink` - Receives each piece with what must happen after it.
fn scan(scanner: &mut Option<MarkerScanner>, bytes: &[u8], mut sink: impl FnMut(Piece<'_>)) {
    match scanner {
        Some(scanner) => scanner.split(bytes, sink),
        None => sink(Piece {
            bytes,
            text: false,
            stop: None,
        }),
    }
}

/// Converts the public cell side to alacritty's.
///
/// # Arguments
/// * `side` - The side of the cell under the mouse.
///
/// # Returns
/// The grid side.
fn grid_side(side: Side) -> GridSide {
    match side {
        Side::Left => GridSide::Left,
        Side::Right => GridSide::Right,
    }
}
