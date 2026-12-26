mod cmd;

use std::time::{Duration, Instant, SystemTime};

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::Line;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Attr, ClearMode, Handler, NamedPrivateMode, PrivateMode, Processor, StdSyncHandler,
};
use rustle_core::shell::{MarkerKind, ShellMarker};

use crate::frozen::{self, FrozenLine};
use crate::owner::{self, Place, ScreenOwner};
use crate::reflow::Reflow;
use crate::terminal::GridSize;

pub use cmd::CmdEffects;
use cmd::CmdPrompt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Command,
    Background,
    Process,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockInfo {
    pub id: BlockId,
    pub kind: BlockKind,
    pub command: String,
    pub cwd: String,
    pub exit: Option<i32>,
    pub started: SystemTime,
    pub duration: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub info: BlockInfo,
    pub lines: Vec<FrozenLine>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shed {
    pub lines: usize,
    pub rows: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Idle,
    Running,
}

const TYPED_BYTES: usize = 4 * 1024;
pub(crate) const UNBOUNDED_HISTORY: usize = usize::MAX / 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    pub spill_at: usize,
    pub keep: usize,
    pub chunk: usize,
    pub held: usize,
}

impl Limits {
    pub const DEFAULT: Self = Self {
        spill_at: 3_000,
        keep: 2_100,
        chunk: 1_000,
        held: 40_000_000,
    };
}

struct Running {
    info: BlockInfo,
    clock: Instant,
    spilled: Vec<FrozenLine>,
    cleared: bool,
    unnamed: bool,
}

pub(crate) struct BlockEngine {
    owner: ScreenOwner,
    recorded: Place,
    ahead: String,
    typed: String,
    phase: Phase,
    blocks: Vec<Block>,
    running: Option<Running>,
    pending: Vec<FrozenLine>,
    cwd: String,
    editing: bool,
    submitted: Option<String>,
    next_id: u64,
    revision: u64,
    limits: Limits,
    held: usize,
    shed: Option<(BlockId, Shed)>,
    clears: u64,
    restored: u64,
    cmd: Option<CmdPrompt>,
}

type Parser = Processor<StdSyncHandler>;

impl BlockEngine {
    /// Creates an engine driven by shell integration markers.
    ///
    /// # Arguments
    /// * `owner` - Who may move the grid.
    /// * `limits` - Live history bounds.
    ///
    /// # Returns
    /// The engine, waiting for the integration's ready marker.
    pub fn integrated(owner: ScreenOwner, limits: Limits) -> Self {
        Self {
            owner,
            recorded: Place::default(),
            ahead: String::new(),
            typed: String::new(),
            phase: Phase::Starting,
            blocks: Vec::new(),
            running: None,
            pending: Vec::new(),
            cwd: String::new(),
            editing: false,
            submitted: None,
            next_id: 1,
            revision: 0,
            limits,
            held: 0,
            shed: None,
            clears: 0,
            restored: 0,
            cmd: None,
        }
    }

    /// Creates an idle engine that shows stored blocks as finished ones.
    ///
    /// # Arguments
    /// * `blocks` - The blocks, oldest first.
    /// * `limits` - Live history bounds.
    ///
    /// # Returns
    /// The engine, with nothing running.
    pub fn stored(blocks: Vec<Block>, limits: Limits) -> Self {
        let mut engine = Self::integrated(ScreenOwner::Rustle, limits);
        engine.phase = Phase::Idle;
        for mut block in blocks {
            block.info.id = BlockId(engine.next_id);
            engine.next_id += 1;
            engine.blocks.push(block);
        }
        engine.revision += 1;
        engine
    }

    /// Creates an engine whose single block lasts as long as the process.
    ///
    /// # Arguments
    /// * `owner` - Who may move the grid.
    /// * `title` - The block header, such as a job step or an SSH host.
    /// * `cwd` - The process's working directory.
    /// * `limits` - Live history bounds.
    ///
    /// # Returns
    /// The engine, already running the block.
    pub fn process(owner: ScreenOwner, title: &str, cwd: &str, limits: Limits) -> Self {
        let mut engine = Self::integrated(owner, limits);
        engine.cwd = cwd.to_string();
        engine.begin(BlockKind::Process, title.to_string());
        engine
    }

    /// Returns the lifecycle phase.
    ///
    /// # Returns
    /// Starting, idle or running.
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Returns the finished blocks, oldest first.
    ///
    /// # Returns
    /// The blocks.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// Returns the block whose output is in the live grid.
    ///
    /// # Returns
    /// Its header and the lines already moved out of the grid, or `None` when idle.
    pub fn running(&self) -> Option<(&BlockInfo, &[FrozenLine])> {
        self.running
            .as_ref()
            .map(|running| (&running.info, running.spilled.as_slice()))
    }

    /// Counts what a block has let go of from its start since it began, because there was too much output.
    ///
    /// # Arguments
    /// * `id` - The block, finished or running.
    ///
    /// # Returns
    /// The lines and the rows they took, none for every block but the oldest.
    pub fn shed_by(&self, id: BlockId) -> Shed {
        self.shed
            .filter(|(oldest, _)| *oldest == id)
            .map_or_else(Shed::default, |(_, shed)| shed)
    }

    /// Counts how often the blocks were cleared.
    ///
    /// # Returns
    /// The count.
    pub fn clears(&self) -> u64 {
        self.clears
    }

    /// Returns the working directory the shell last reported.
    ///
    /// # Returns
    /// The path, empty before the first report.
    pub fn cwd(&self) -> &str {
        &self.cwd
    }

    /// Returns a counter that changes whenever blocks are added, removed or finished.
    ///
    /// # Returns
    /// The revision.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Tells whether the shell is waiting at its prompt with the input rows at the top of the grid.
    ///
    /// # Returns
    /// True between the editor-ready marker and the next command.
    pub fn editing(&self) -> bool {
        self.phase == Phase::Idle && self.editing
    }

    /// Returns the live history bounds.
    ///
    /// # Returns
    /// The limits.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Replaces the live history bounds.
    ///
    /// # Arguments
    /// * `limits` - The new bounds.
    pub fn set_limits(&mut self, limits: Limits) {
        self.limits = limits;
    }

    /// Counts the oldest grid rows that a block already holds, because the grid could not be moved then.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    ///
    /// # Returns
    /// The rows to skip; always none when Rustle owns the screen.
    pub fn recorded<T>(&self, term: &Term<T>) -> usize {
        let place = self.place(term);
        (place.row + usize::from(place.column > 0)).max(self.rows_above_output(term))
    }

    /// Finds the end of what a block already holds, which is the cursor once a program erased those rows.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    ///
    /// # Returns
    /// A place inside the grid.
    fn place<T>(&self, term: &Term<T>) -> Place {
        let rows = term.grid().history_size() + term.screen_lines();
        if self.recorded.row < rows {
            self.recorded
        } else {
            owner::cursor_place(term)
        }
    }

    /// Tells whether a shell that a host serves is still loading and may yet go on without blocks.
    ///
    /// # Returns
    /// True while every row has to stay in the grid.
    pub fn loading(&self) -> bool {
        self.owner == ScreenOwner::Host && self.phase == Phase::Starting
    }

    /// Notes keys sent past the editor; a host's shell shows those no program read, and they are not output.
    ///
    /// # Arguments
    /// * `keys` - The bytes sent.
    pub fn keys_sent(&mut self, keys: &[u8]) {
        if let Some(cmd) = self.cmd.as_mut() {
            cmd.keys_sent(keys);
        }
        if self.owner == ScreenOwner::Rustle || self.submitted.is_some() {
            return;
        }
        let last = &keys[keys.len().saturating_sub(TYPED_BYTES)..];
        self.typed.push_str(&String::from_utf8_lossy(last));
        let old = self.typed.len().saturating_sub(TYPED_BYTES);
        self.typed.drain(..self.typed.ceil_char_boundary(old));
    }

    /// Applies a marker at its exact position in the output.
    ///
    /// # Arguments
    /// * `marker` - The marker.
    /// * `term` - The terminal, already fed every byte before the marker.
    /// * `parser` - The parser, flushed when it buffers synchronized output.
    pub fn apply<T: EventListener>(
        &mut self,
        marker: &ShellMarker,
        term: &mut Term<T>,
        parser: &mut Parser,
    ) {
        match marker.kind {
            MarkerKind::Ready => self.ready(term, parser),
            MarkerKind::State => self.cwd = marker.text(),
            MarkerKind::EditorReady => self.editor_ready(&marker.text(), term, parser),
            MarkerKind::CommandStart if self.cmd.is_some() => self.cmd_started(term, parser),
            MarkerKind::CommandStart => self.command_start(marker.text(), term, parser),
            MarkerKind::LateStart => self.late_start(marker.text(), term, parser),
            MarkerKind::CommandEnd => {
                if self.phase == Phase::Running {
                    self.end(marker.exit_code(), term, parser);
                }
            }
            MarkerKind::Clear => self.clear(term, parser),
            MarkerKind::PromptStart => self.prompt_started(marker.text(), term),
            MarkerKind::PromptEnd => self.prompt_seen(term),
            MarkerKind::ExitCode => self.code_seen(marker.exit_code(), term, parser),
            MarkerKind::LineTaken => self.line_taken(term, parser),
            MarkerKind::Metadata | MarkerKind::Refused | MarkerKind::Unread => {}
        }
    }

    /// Records a command the editor is about to send: output above the cursor becomes a background block.
    ///
    /// # Arguments
    /// * `text` - The submitted text, used as the next block's header.
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    ///
    /// # Returns
    /// False unless the shell is idle with its line editor ready.
    pub fn submit<T: EventListener>(
        &mut self,
        text: &str,
        term: &mut Term<T>,
        parser: &mut Parser,
    ) -> bool {
        if self.phase != Phase::Idle || !self.editing {
            return false;
        }
        let lines = match self.owner {
            ScreenOwner::Rustle => take_above_cursor(term, parser),
            ScreenOwner::Host => self.record(term, parser),
        };
        self.pending.extend(lines);
        self.push_background();
        self.submitted = Some(text.to_string());
        self.editing = false;
        self.revision += 1;
        true
    }

    /// Starts another process-lifetime block once the previous one finished.
    ///
    /// # Arguments
    /// * `title` - The block header.
    /// * `cwd` - The folder shown with it.
    ///
    /// # Returns
    /// False when a block is still running.
    pub fn begin_process(&mut self, title: &str, cwd: &str) -> bool {
        if self.phase != Phase::Idle {
            return false;
        }
        self.cwd = cwd.to_string();
        self.begin(BlockKind::Process, title.to_string());
        true
    }

    /// Finishes the running block when the program's output ends.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    pub fn finish<T: EventListener>(&mut self, term: &mut Term<T>, parser: &mut Parser) {
        if self.phase == Phase::Running {
            self.end(None, term, parser);
        }
    }

    /// Records the exit status of a process-lifetime block finished at end of output.
    ///
    /// # Arguments
    /// * `code` - The process's exit status.
    pub fn process_exited(&mut self, code: i32) {
        if let Some(block) = self.blocks.last_mut()
            && block.info.kind == BlockKind::Process
            && block.info.exit.is_none()
        {
            block.info.exit = Some(code);
            self.revision += 1;
        }
    }

    /// Shows blocks from an earlier session above everything this engine records.
    ///
    /// # Arguments
    /// * `blocks` - The earlier blocks, oldest first; they get fresh ids.
    ///
    /// # Returns
    /// False, and nothing changes, once a block has started or finished.
    pub fn restore(&mut self, blocks: Vec<Block>) -> bool {
        if !self.blocks.is_empty() || self.running.is_some() {
            return false;
        }
        for mut block in blocks {
            block.info.id = BlockId(self.next_id);
            self.next_id += 1;
            self.held += weight(&block.lines);
            self.blocks.push(block);
        }
        self.restored = self.next_id - 1;
        self.revision += 1;
        true
    }

    /// Tells whether a block came from an earlier session.
    ///
    /// # Arguments
    /// * `id` - The block.
    ///
    /// # Returns
    /// True for restored blocks.
    pub fn is_restored(&self, id: BlockId) -> bool {
        id.0 <= self.restored
    }

    /// Removes finished blocks, keeping the running one.
    pub fn clear_blocks(&mut self) {
        self.blocks.clear();
        self.pending.clear();
        self.clears += 1;
        self.revision += 1;
    }

    /// Handles the shell's clear marker: the blocks go, and so does what the running command printed so far.
    ///
    /// # Arguments
    /// * `term` - The terminal; the shell clears a host's screen right after the marker.
    /// * `parser` - The parser.
    fn clear<T: EventListener>(&mut self, term: &mut Term<T>, parser: &mut Parser) {
        flush_sync(term, parser);
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        self.clear_blocks();
        self.clear_rows(term);
        if let Some(running) = self.running.as_mut() {
            running.spilled.clear();
            running.cleared = true;
        }
    }

    /// Moves the oldest complete history lines out of the grid once history passes the threshold.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    pub fn spill<T>(&mut self, term: &mut Term<T>) {
        let history = term.grid().history_size();
        if history < self.limits.spill_at || self.loading() {
            return;
        }
        let top = -offset(history);
        let wanted = history - self.limits.keep;
        let required = history + 1 - self.limits.spill_at;
        let count = (required..=wanted)
            .rev()
            .find(|&count| !frozen::wraps(term, Line(top + offset(count) - 1)))
            .unwrap_or(wanted);
        self.move_out(count, term);
    }

    /// Moves the oldest history rows into the running block or the pending output.
    ///
    /// # Arguments
    /// * `count` - How many rows leave the grid; those recorded before are only dropped.
    /// * `term` - The terminal.
    fn move_out<T>(&mut self, count: usize, term: &mut Term<T>) {
        self.recorded = self.place(term);
        let lines = self.unrecorded(count, term);
        self.recorded = self.recorded.after_losing(count);
        if let Some(cmd) = self.cmd.as_mut() {
            cmd.rows_lost(count);
        }
        let added = weight(&lines);
        self.target().extend(lines);
        let grid = term.grid_mut();
        grid.update_history(grid.history_size() - count);
        grid.update_history(UNBOUNDED_HISTORY);
        self.shed(added, term.columns());
    }

    /// Lets go of the oldest output once the terminal holds too much, or an endless command would fill the memory.
    ///
    /// # Arguments
    /// * `added` - The bytes of the lines just added; what was removed meanwhile is only counted when it matters.
    /// * `columns` - The width of the grid.
    fn shed(&mut self, added: usize, columns: usize) {
        self.held += added;
        if self.held <= self.limits.held {
            return;
        }
        let live = weight(self.target());
        self.held = live
            + self
                .blocks
                .iter()
                .map(|block| weight(&block.lines))
                .sum::<usize>();
        if self.held <= self.limits.held {
            return;
        }
        let columns = u16::try_from(columns).unwrap_or(u16::MAX);
        let mut excess = self.held - self.limits.held / 4 * 3;
        let mut emptied = 0;
        let mut cut = None;
        for block in &mut self.blocks {
            if excess == 0 {
                break;
            }
            let gone = drop_oldest(&mut block.lines, &mut excess, columns);
            if !block.lines.is_empty() {
                cut = Some((block.info.id, gone));
                break;
            }
            emptied += 1;
        }
        self.blocks.drain(..emptied);
        if excess > 0 {
            let gone = drop_oldest(self.target(), &mut excess, columns);
            cut = self.running.as_ref().map(|running| (running.info.id, gone));
        }
        self.shed = cut.map(|(id, gone)| {
            let before = self.shed_by(id);
            let shed = Shed {
                lines: before.lines + gone.lines,
                rows: before.rows + gone.rows,
            };
            (id, shed)
        });
        self.held = self.limits.held / 4 * 3;
        self.revision += 1;
    }

    /// Changes the grid size, reflowing wrapped lines.
    ///
    /// # Arguments
    /// * `size` - The new size.
    /// * `term` - The terminal.
    /// * `reflow` - How a host's screen follows a new size.
    pub(crate) fn resize<T: EventListener>(
        &mut self,
        size: GridSize,
        term: &mut Term<T>,
        reflow: &mut Reflow,
    ) {
        match self.owner {
            ScreenOwner::Rustle => term.resize(size),
            ScreenOwner::Host if term.mode().contains(TermMode::ALT_SCREEN) => {
                reflow.resize(term, size, true, &mut []);
            }
            ScreenOwner::Host => {
                self.empty_history(term);
                let mut places = self.cmd.as_mut().map_or_else(Vec::new, CmdPrompt::places);
                places.push(&mut self.recorded);
                reflow.resize(term, size, true, &mut places);
            }
        }
        self.spill(term);
    }

    /// Prepares for a program that is about to enter the alternate screen, which hides the main grid.
    ///
    /// # Arguments
    /// * `term` - The terminal, fed up to the last byte of the sequence.
    /// * `parser` - The parser.
    pub fn before_alternate<T: EventListener>(&mut self, term: &mut Term<T>, parser: &mut Parser) {
        flush_sync(term, parser);
        self.empty_history(term);
    }

    /// Moves the whole history out of the main grid once the shell has loaded, because a host keeps none.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    fn empty_history<T>(&mut self, term: &mut Term<T>) {
        let history = term.grid().history_size();
        if history == 0 || self.loading() || term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        self.move_out(history, term);
        if self.phase == Phase::Idle && self.submitted.is_none() {
            self.push_background();
        }
    }

    /// Writes a line of Rustle's own into the running block, outside the grid when a host owns it.
    ///
    /// # Arguments
    /// * `text` - The line.
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    pub fn note<T: EventListener>(&mut self, text: &str, term: &mut Term<T>, parser: &mut Parser) {
        match self.owner {
            ScreenOwner::Rustle => {
                parser.advance(term, format!("\x1b[2m{text}\x1b[0m\r\n").as_bytes());
            }
            ScreenOwner::Host => self.target().push(FrozenLine::notice(text)),
        }
    }

    /// Handles the integration's ready marker: rows before it are startup output, or belong to the command that runs in cmd.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    fn ready<T: EventListener>(&mut self, term: &mut Term<T>, parser: &mut Parser) {
        if self.phase == Phase::Running && self.is_cmd() {
            self.move_all(term, parser);
        }
        if self.phase != Phase::Starting {
            return;
        }
        let lines = self.take_all(term, parser);
        self.pending.extend(lines);
        self.push_background();
        self.phase = Phase::Idle;
        self.editing = false;
        term.grid_mut().update_history(UNBOUNDED_HISTORY);
    }

    /// Handles the editor-ready marker: output above the prompt becomes a background block.
    ///
    /// # Arguments
    /// * `unread` - What was typed before the prompt and comes back, whose echo is no output.
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    fn editor_ready<T: EventListener>(
        &mut self,
        unread: &str,
        term: &mut Term<T>,
        parser: &mut Parser,
    ) {
        if let Some(text) = self.submitted.take()
            && self.phase == Phase::Idle
        {
            let above = self.take_finished(term, parser);
            if self.owner == ScreenOwner::Host {
                self.keep_above(above, &text);
            }
            self.editing = true;
            return;
        }
        match self.phase {
            Phase::Starting => self.ready(term, parser),
            Phase::Running => {
                self.goes_on(None);
                let lines = self.take_finished(term, parser);
                self.complete(None, lines, Instant::now(), term.columns());
                self.phase = Phase::Idle;
                self.editing = true;
                return;
            }
            Phase::Idle => {}
        }
        if self.editing && self.owner == ScreenOwner::Rustle && !blank_above_cursor(term) {
            return;
        }
        let lines = self.take_finished(term, parser);
        if self.editing && lines.iter().all(|line| bare_prompt(line.text())) {
            return;
        }
        if !echoes_unread(&lines, unread) {
            self.pending.extend(lines);
        }
        self.push_background();
        self.editing = true;
    }

    /// Starts the block of a submission the shell has read, because bash never tells the start of a subshell.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    fn line_taken<T: EventListener>(&mut self, term: &mut Term<T>, parser: &mut Parser) {
        if self.phase != Phase::Idle || self.submitted.is_none() {
            return;
        }
        self.take_input(term, parser);
        let text = self.submitted.take().unwrap_or_default();
        self.begin(BlockKind::Command, text);
        if let Some(running) = self.running.as_mut() {
            running.unnamed = true;
        }
    }

    /// Goes on with the block that began when the shell had read its line, behind what was printed before.
    ///
    /// # Arguments
    /// * `command` - What the shell reports, such as the text `!!` stood for; `None` when it told nothing.
    ///
    /// # Returns
    /// False when the shell reports the start of another block.
    fn goes_on(&mut self, command: Option<&str>) -> bool {
        let Some(mut running) = self.running.take_if(|running| running.unnamed) else {
            return false;
        };
        let stored = self.blocks.len();
        self.keep_input(command, &running.info.command);
        running.unnamed = false;
        if self.blocks.len() > stored {
            running.info.id = self.fresh_id();
        }
        self.running = Some(running);
        true
    }

    /// Takes the rows above a command's output, which hold nothing but its echo when Rustle owns the screen.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    fn take_input<T: EventListener>(&mut self, term: &mut Term<T>, parser: &mut Parser) {
        let above = self.take_finished(term, parser);
        if self.submitted.is_none() || self.owner == ScreenOwner::Host {
            self.pending.extend(above);
        }
        clear_grid(term);
    }

    /// Stores what was printed before a command, without the shell's echo of the text and of what it made of it.
    ///
    /// # Arguments
    /// * `command` - What the shell reports, if it told anything.
    /// * `text` - The submitted text.
    fn keep_input(&mut self, command: Option<&str>, text: &str) {
        if let Some(command) = command.filter(|command| *command != text) {
            self.drop_echo(command);
        }
        self.keep_above(Vec::new(), text);
    }

    /// Handles the command-start marker: the input rows are discarded and a block starts.
    ///
    /// # Arguments
    /// * `command` - The command text.
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    fn command_start<T: EventListener>(
        &mut self,
        command: String,
        term: &mut Term<T>,
        parser: &mut Parser,
    ) {
        if self.goes_on(Some(&command)) {
            return self.move_all(term, parser);
        }
        match self.phase {
            Phase::Starting => self.ready(term, parser),
            Phase::Running => self.end(None, term, parser),
            Phase::Idle => {}
        }
        self.take_input(term, parser);
        let text = self.submitted.take().unwrap_or_else(|| command.clone());
        self.keep_input(Some(&command), &text);
        self.begin(BlockKind::Command, text);
    }

    /// Stores what was printed before a command as a background block, without the shell's echo of the command.
    ///
    /// # Arguments
    /// * `above` - The lines above the command's output.
    /// * `command` - The command text.
    fn keep_above(&mut self, above: Vec<FrozenLine>, command: &str) {
        self.pending.extend(above);
        self.drop_echo(command);
        self.push_background();
    }

    /// Leaves the shell's echo of a command, or of what it made of one, out of the pending output.
    ///
    /// # Arguments
    /// * `command` - The command text.
    fn drop_echo(&mut self, command: &str) {
        let echo = echo_lines(self.pending.iter().rev(), command);
        self.pending.truncate(self.pending.len() - echo);
    }

    /// Handles a command the shell reports only after it ran: its output is already on screen.
    ///
    /// # Arguments
    /// * `command` - The command text.
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    fn late_start<T: EventListener>(
        &mut self,
        command: String,
        term: &mut Term<T>,
        parser: &mut Parser,
    ) {
        if self.goes_on(Some(&command)) {
            return self.move_all(term, parser);
        }
        match self.phase {
            Phase::Starting => self.ready(term, parser),
            Phase::Running => self.end(None, term, parser),
            Phase::Idle => {}
        }
        let text = self.submitted.take().unwrap_or_else(|| command.clone());
        let mut output = std::mem::take(&mut self.pending);
        output.extend(self.take_all(term, parser));
        let echo = |command: &str| self.first_echo(&output, command);
        let echo = echo(&text).max(echo(&command));
        output.drain(..echo);
        self.begin(BlockKind::Command, text);
        if let Some(running) = self.running.as_mut() {
            running.spilled = output;
        }
    }

    /// Counts the lines at the start of a block's output that hold the shell's echo of its command.
    ///
    /// # Arguments
    /// * `output` - The lines.
    /// * `command` - The command text.
    ///
    /// # Returns
    /// How many lines to drop; a host may have put other text beside the echo.
    fn first_echo(&self, output: &[FrozenLine], command: &str) -> usize {
        match output.first() {
            Some(line) if self.owner == ScreenOwner::Host && line.text().contains(command) => 1,
            _ => echo_lines(output.iter(), command),
        }
    }

    /// Ends the running block with all live output.
    ///
    /// # Arguments
    /// * `exit` - The exit status, when known.
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    fn end<T: EventListener>(
        &mut self,
        exit: Option<i32>,
        term: &mut Term<T>,
        parser: &mut Parser,
    ) {
        flush_sync(term, parser);
        reset_modes(self.owner, term);
        self.goes_on(None);
        let lines = self.take_all(term, parser);
        self.complete(exit, lines, Instant::now(), term.columns());
        self.phase = Phase::Idle;
        self.editing = false;
    }

    /// Starts a block.
    ///
    /// # Arguments
    /// * `kind` - Command or process block.
    /// * `command` - The header text.
    fn begin(&mut self, kind: BlockKind, command: String) {
        let info = self.info(kind, command);
        self.running = Some(Running {
            info,
            clock: Instant::now(),
            spilled: Vec::new(),
            cleared: false,
            unnamed: false,
        });
        self.phase = Phase::Running;
        self.editing = false;
        self.revision += 1;
    }

    /// Stores the running block as finished, unless it did nothing but clear the screen.
    ///
    /// # Arguments
    /// * `exit` - The exit status, when known.
    /// * `lines` - Output still in the grid.
    /// * `ended` - When the command ended.
    /// * `columns` - The width of the grid.
    fn complete(
        &mut self,
        exit: Option<i32>,
        lines: Vec<FrozenLine>,
        ended: Instant,
        columns: usize,
    ) {
        if self.running.is_none() {
            return;
        }
        let added = weight(&lines);
        self.target().extend(lines);
        self.shed(added, columns);
        let Some(running) = self.running.take() else {
            return;
        };
        let mut output = running.spilled;
        if self.owner == ScreenOwner::Host {
            frozen::join_cut_lines(&mut output);
        }
        frozen::trim_trailing_empty(&mut output);
        if running.cleared {
            frozen::trim_leading_empty(&mut output);
        }
        let mut info = running.info;
        info.exit = exit;
        info.duration = Some(ended.saturating_duration_since(running.clock));
        let only_cleared = running.cleared && output.is_empty() && exit.unwrap_or(0) == 0;
        if !only_cleared {
            self.blocks.push(Block {
                info,
                lines: output,
            });
        }
        self.revision += 1;
    }

    /// Stores pending idle output as a background block when it has content.
    fn push_background(&mut self) {
        let mut lines = std::mem::take(&mut self.pending);
        frozen::trim_trailing_empty(&mut lines);
        frozen::trim_leading_empty(&mut lines);
        if lines.is_empty() {
            return;
        }
        let mut info = self.info(BlockKind::Background, String::new());
        info.duration = Some(Duration::ZERO);
        self.blocks.push(Block { info, lines });
        self.revision += 1;
    }

    /// Builds a header for a new block.
    ///
    /// # Arguments
    /// * `kind` - The block kind.
    /// * `command` - The header text.
    ///
    /// # Returns
    /// The header with a fresh id, the current directory and the start time.
    fn info(&mut self, kind: BlockKind, command: String) -> BlockInfo {
        BlockInfo {
            id: self.fresh_id(),
            kind,
            command,
            cwd: self.cwd.clone(),
            exit: None,
            started: SystemTime::now(),
            duration: None,
        }
    }

    /// Numbers a block behind all others.
    ///
    /// # Returns
    /// The number.
    fn fresh_id(&mut self) -> BlockId {
        let id = BlockId(self.next_id);
        self.next_id += 1;
        id
    }

    /// Copies what no block holds yet without what the user typed, leaving the grid as the host knows it.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    ///
    /// # Returns
    /// The logical lines.
    fn record<T: EventListener>(
        &mut self,
        term: &mut Term<T>,
        parser: &mut Parser,
    ) -> Vec<FrozenLine> {
        flush_sync(term, parser);
        let cursor = owner::cursor_place(term);
        let mut lines = self.unrecorded(cursor.row + 1, term);
        lines.pop_if(|last| self.typed.contains(last.text()));
        self.recorded = cursor;
        self.ahead = owner::rows_between(term, cursor, cursor.row + 1)
            .iter()
            .map(FrozenLine::text)
            .collect();
        self.typed.clear();
        lines
    }

    /// Reads rows from the recorded place on, without text the cursor went back over after it was recorded.
    ///
    /// # Arguments
    /// * `to` - The row after the last one, counted from the oldest history row.
    /// * `term` - The terminal.
    ///
    /// # Returns
    /// The logical lines no block holds yet.
    fn unrecorded<T>(&mut self, to: usize, term: &Term<T>) -> Vec<FrozenLine> {
        let mut lines = owner::rows_between(term, self.place(term), to);
        if let Some(first) = lines.first() {
            let ahead = std::mem::take(&mut self.ahead);
            if !ahead.is_empty() && first.text() == ahead {
                lines.remove(0);
            }
        }
        if let Some(cmd) = self.cmd.as_mut() {
            cmd.drop_blank_line(&mut lines);
        }
        lines
    }

    /// Empties the grid, which leaves nothing recorded in it.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    fn clear_rows<T: EventListener>(&mut self, term: &mut Term<T>) {
        clear_grid(term);
        self.recorded = Place::default();
        self.ahead.clear();
    }

    /// Takes the rows a marker closes: those above the cursor, or all of them when the host clears its screen too.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    ///
    /// # Returns
    /// The logical lines.
    fn take_finished<T: EventListener>(
        &mut self,
        term: &mut Term<T>,
        parser: &mut Parser,
    ) -> Vec<FrozenLine> {
        match self.owner {
            ScreenOwner::Rustle => take_above_cursor(term, parser),
            ScreenOwner::Host => self.take_all(term, parser),
        }
    }

    /// Freezes history and screen, then clears the grid.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    ///
    /// # Returns
    /// The logical lines no block holds yet, without trailing empty ones.
    fn take_all<T: EventListener>(
        &mut self,
        term: &mut Term<T>,
        parser: &mut Parser,
    ) -> Vec<FrozenLine> {
        flush_sync(term, parser);
        let mut lines = self.unrecorded(usize::MAX, term);
        frozen::trim_trailing_empty(&mut lines);
        self.clear_rows(term);
        lines
    }

    /// Moves everything in the grid into the running block.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    fn move_all<T: EventListener>(&mut self, term: &mut Term<T>, parser: &mut Parser) {
        let lines = self.take_all(term, parser);
        self.target().extend(lines);
    }

    /// Picks where spilled lines go.
    ///
    /// # Returns
    /// The running block's lines, or pending idle output.
    fn target(&mut self) -> &mut Vec<FrozenLine> {
        match self.running.as_mut() {
            Some(running) => &mut running.spilled,
            None => &mut self.pending,
        }
    }
}

/// Adds up the memory of some lines.
///
/// # Arguments
/// * `lines` - The lines.
///
/// # Returns
/// The bytes.
fn weight(lines: &[FrozenLine]) -> usize {
    lines.iter().map(FrozenLine::weight).sum()
}

/// Drops lines from the front until enough bytes are gone.
///
/// # Arguments
/// * `lines` - The lines, oldest first.
/// * `excess` - The bytes that have to go, less those of the dropped lines afterwards.
/// * `columns` - The width of the grid.
///
/// # Returns
/// What went.
fn drop_oldest(lines: &mut Vec<FrozenLine>, excess: &mut usize, columns: u16) -> Shed {
    let mut gone = Shed::default();
    for line in lines.iter() {
        if *excess == 0 {
            break;
        }
        *excess = excess.saturating_sub(line.weight());
        gone.lines += 1;
        gone.rows += line.visual_rows(columns);
    }
    lines.drain(..gone.lines);
    gone
}

/// Counts the lines, from one end of the input area, that hold the shell's echo of a command.
///
/// # Arguments
/// * `lines` - The lines, starting at the end where the echo is.
/// * `command` - The command text.
///
/// # Returns
/// How many lines to drop; stops once the echo covers the whole command.
fn echo_lines<'a>(lines: impl Iterator<Item = &'a FrozenLine>, command: &str) -> usize {
    let needed = significant(command);
    let mut covered = 0;
    let mut count = 0;
    for line in lines {
        if covered >= needed || !echoes(line.text(), command) {
            break;
        }
        covered += significant(line.text());
        count += 1;
    }
    count
}

/// Tells whether lines are the terminal's echo of text that was typed before the prompt.
///
/// # Arguments
/// * `lines` - What stands above the prompt.
/// * `unread` - The text no program read.
///
/// # Returns
/// True for the start of the text or the end of one of its lines, whatever the whitespace.
fn echoes_unread(lines: &[FrozenLine], unread: &str) -> bool {
    let shown: String = lines
        .iter()
        .flat_map(|line| line.text().split_whitespace())
        .collect();
    let mut typed = String::new();
    !shown.is_empty()
        && unread.split(['\r', '\n']).any(|line| {
            typed.extend(line.split_whitespace());
            typed.starts_with(&shown) || typed.ends_with(&shown)
        })
}

/// Counts the characters that survive the shell's reformatting of a command line.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// Characters other than whitespace and `;`.
fn significant(text: &str) -> usize {
    text.chars()
        .filter(|c| !c.is_whitespace() && *c != ';')
        .count()
}

/// Tells whether a line left in the input area is the shell's echo of the command.
///
/// # Arguments
/// * `line` - The line's text.
/// * `command` - The command the shell reported.
///
/// # Returns
/// True for parts of the command, also behind a one or two symbol prompt such as `❯`.
fn echoes(line: &str, command: &str) -> bool {
    let unprompted = line
        .split_once(' ')
        .filter(|(prompt, _)| bare_prompt(prompt))
        .map_or(line, |(_, rest)| rest);
    command.contains(line) || (!unprompted.trim().is_empty() && command.contains(unprompted))
}

/// Tells whether text is nothing but a one or two symbol prompt such as `❯`, or nothing at all.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// True for empty text and short runs of symbols.
fn bare_prompt(text: &str) -> bool {
    let text = text.trim();
    text.chars().count() <= 2 && !text.chars().any(char::is_alphanumeric)
}

/// Converts a line count to a grid offset.
///
/// # Arguments
/// * `count` - Number of lines.
///
/// # Returns
/// The count as a signed offset.
fn offset(count: usize) -> i32 {
    i32::try_from(count).unwrap_or(i32::MAX)
}

/// Applies buffered synchronized output so markers see every byte before them.
///
/// # Arguments
/// * `term` - The terminal.
/// * `parser` - The parser.
fn flush_sync<T: EventListener>(term: &mut Term<T>, parser: &mut Parser) {
    if parser.sync_timeout().sync_timeout().is_some() {
        parser.stop_sync(term);
    }
}

/// Leaves the alternate screen and turns off modes a finished program may have left on.
///
/// # Arguments
/// * `owner` - Who owns the screen; a console host keeps the focus reports it asked for.
/// * `term` - The terminal.
fn reset_modes<T: EventListener>(owner: ScreenOwner, term: &mut Term<T>) {
    if term.mode().contains(TermMode::ALT_SCREEN) {
        term.unset_private_mode(PrivateMode::Named(
            NamedPrivateMode::SwapScreenAndSetRestoreCursor,
        ));
    }
    for mode in [
        NamedPrivateMode::ReportMouseClicks,
        NamedPrivateMode::ReportCellMouseMotion,
        NamedPrivateMode::ReportAllMouseMotion,
        NamedPrivateMode::SgrMouse,
        NamedPrivateMode::Utf8Mouse,
        NamedPrivateMode::CursorKeys,
    ] {
        term.unset_private_mode(PrivateMode::Named(mode));
    }
    if owner == ScreenOwner::Rustle {
        term.unset_private_mode(PrivateMode::Named(NamedPrivateMode::ReportFocusInOut));
    }
    term.set_private_mode(PrivateMode::Named(NamedPrivateMode::ShowCursor));
    term.unset_keypad_application_mode();
    term.pop_keyboard_modes(u16::MAX);
    term.terminal_attribute(Attr::Reset);
    term.set_scrolling_region(1, None);
}

/// Empties screen and history and homes the cursor.
///
/// # Arguments
/// * `term` - The terminal.
fn clear_grid<T: EventListener>(term: &mut Term<T>) {
    term.clear_screen(ClearMode::All);
    term.clear_screen(ClearMode::Saved);
    term.goto(0, 0);
    term.selection = None;
    term.scroll_display(Scroll::Bottom);
}

/// Tells whether history and the rows above the cursor hold nothing but bare prompts.
///
/// # Arguments
/// * `term` - The terminal.
///
/// # Returns
/// True when they are blank or bare prompts.
fn blank_above_cursor<T>(term: &Term<T>) -> bool {
    let history = offset(term.grid().history_size());
    let row = term.grid().cursor.point.line.0;
    history + row <= 0
        || frozen::freeze(term, Line(-history), 0, Line(row - 1))
            .iter()
            .all(|line| bare_prompt(line.text()))
}

/// Freezes history and the rows above the cursor, then scrolls them away so the cursor row is first.
///
/// # Arguments
/// * `term` - The terminal.
/// * `parser` - The parser.
///
/// # Returns
/// The logical lines above the cursor.
fn take_above_cursor<T: EventListener>(term: &mut Term<T>, parser: &mut Parser) -> Vec<FrozenLine> {
    flush_sync(term, parser);
    let history = offset(term.grid().history_size());
    let row = term.grid().cursor.point.line.0.max(0);
    if history == 0 && row == 0 {
        return Vec::new();
    }
    let lines = frozen::freeze(term, Line(-history), 0, Line(row - 1));
    if row > 0 {
        term.scroll_up(usize::try_from(row).unwrap_or(0));
        term.grid_mut().cursor.point.line = Line(0);
    }
    term.grid_mut().clear_history();
    term.selection = None;
    term.scroll_display(Scroll::Bottom);
    lines
}
