use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Attr, ClearMode, Handler, NamedPrivateMode, PrivateMode, Processor, StdSyncHandler,
};

use crate::scanner::{Marker, Scanner, Stop};

pub const CLEAR: &str = "\x1b[H\x1b[J\x1b[3J";
pub const RESET: &str = "\x1b[?1049l\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1l\x1b[?66l\x1b[?25h\x1b[m\x1b[r";
pub const HIDDEN_LINE: &str = "echo %RUSTLE_D%%errorlevel%%RUSTLE_E%";
const HISTORY: usize = 1_000_000;
const QUIET: Duration = Duration::from_millis(40);
const QUIET_BATCH: Duration = Duration::from_millis(150);
const QUIET_ASKED: Duration = Duration::from_millis(20);
pub const QUIET_LINE_AHEAD: Duration = Duration::from_millis(250);
const CODE_WAIT: Duration = Duration::from_millis(500);
const QUIET_WITHOUT_CODE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    PowerShell,
    Bash,
    Cmd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Idle,
    Editing,
    Submitted,
    Running,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub command: Option<String>,
    pub lines: Vec<String>,
    pub exit: Option<i32>,
    pub failed: bool,
    pub took: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub cursor: (usize, usize),
    pub rows: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    AskCode,
    Release,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    row: usize,
    column: usize,
}

#[derive(Debug, Clone, Copy)]
struct Candidate {
    alternate: bool,
    at: Instant,
    question: Option<Instant>,
    text: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Prompts {
    pub ends: usize,
    pub ends_asked: usize,
    pub lines: usize,
    pub lines_asked: usize,
    pub waits: Vec<Duration>,
    pub echoes: Vec<Duration>,
}

struct Running {
    command: String,
    since: Instant,
    rows: Kept,
    discard: bool,
    started: bool,
}

#[derive(Default)]
struct Kept {
    lines: Vec<String>,
    open: bool,
}

#[derive(Clone)]
struct Listener(Sender<Event>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

#[derive(Clone, Copy)]
struct Size {
    columns: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

pub struct Screen {
    pub shell: Family,
    pub phase: Phase,
    pub blocks: Vec<Block>,
    pub folder: String,
    pub hidden_line: bool,
    pub held: Vec<u8>,
    pub pictures: Vec<(u32, Picture)>,
    pub markers: Vec<(u8, Instant)>,
    pub cleared: usize,
    pub late_codes: usize,
    pub trust_question: bool,
    pub prompts: Prompts,
    term: Term<Listener>,
    parser: Processor<StdSyncHandler>,
    scanner: Scanner,
    events: Receiver<Event>,
    running: Option<Running>,
    submitted: Option<String>,
    early: Kept,
    base: usize,
    recorded: Place,
    prompt_row: usize,
    prompt_end: Place,
    candidate: Option<Candidate>,
    unanswered: Option<Candidate>,
    asked: Option<Instant>,
    without_code: bool,
    typed: String,
    last_text: Instant,
}

impl Screen {
    /// Creates the terminal side of a pane, waiting for the integration's first marker.
    ///
    /// # Arguments
    /// * `shell` - The shell family.
    /// * `nonce` - The session nonce.
    /// * `size` - Columns and rows.
    ///
    /// # Returns
    /// The screen, empty.
    pub fn new(shell: Family, nonce: &str, size: (u16, u16)) -> Self {
        let (sender, events) = mpsc::channel();
        let config = Config {
            scrolling_history: HISTORY,
            ..Config::default()
        };
        Self {
            shell,
            phase: Phase::Starting,
            blocks: Vec::new(),
            folder: String::new(),
            hidden_line: true,
            held: Vec::new(),
            pictures: Vec::new(),
            markers: Vec::new(),
            cleared: 0,
            late_codes: 0,
            trust_question: true,
            prompts: Prompts::default(),
            term: Term::new(config, &sized(size), Listener(sender)),
            parser: Processor::new(),
            scanner: Scanner::new(nonce, shell == Family::Cmd),
            events,
            running: None,
            submitted: None,
            early: Kept::default(),
            base: 0,
            recorded: Place::default(),
            prompt_row: 0,
            prompt_end: Place::default(),
            candidate: None,
            unanswered: None,
            asked: None,
            without_code: false,
            typed: String::new(),
            last_text: Instant::now(),
        }
    }

    /// Applies program output and every marker at its exact place.
    ///
    /// # Arguments
    /// * `bytes` - The bytes read from the pipe.
    ///
    /// # Returns
    /// What the terminal answers to the host.
    pub fn feed(&mut self, mut bytes: &[u8]) -> Vec<String> {
        while !bytes.is_empty() {
            let (read, stop) = self.scanner.next(bytes);
            let (piece, rest) = bytes.split_at(read);
            bytes = rest;
            if self.scanner.take_question()
                && let Some(candidate) = self.candidate.as_mut()
                && !candidate.text
            {
                candidate.question.get_or_insert_with(Instant::now);
            }
            if self.scanner.take_text() {
                self.last_text = Instant::now();
                if let Some(candidate) = self.candidate.as_mut() {
                    if let Some(question) = candidate.question
                        && self.asked.is_none()
                        && !candidate.text
                    {
                        self.prompts.echoes.push(question.elapsed());
                    }
                    candidate.text = true;
                }
            }
            match stop {
                Some(Stop::Alternate) => {
                    let (before, last) = piece.split_at(piece.len() - 1);
                    self.parser.advance(&mut self.term, before);
                    self.keep_history();
                    self.parser.advance(&mut self.term, last);
                }
                Some(Stop::Marker(marker)) => {
                    self.parser.advance(&mut self.term, piece);
                    self.markers.push((marker.kind, Instant::now()));
                    self.apply(&marker);
                }
                Some(Stop::Picture(id)) => {
                    self.parser.advance(&mut self.term, piece);
                    let picture = self.picture();
                    self.pictures.push((id, picture));
                }
                None => self.parser.advance(&mut self.term, piece),
            }
            self.check_candidate();
        }
        self.events
            .try_iter()
            .filter_map(|event| match event {
                Event::PtyWrite(text) => Some(text),
                _ => None,
            })
            .collect()
    }

    /// Applies a marker the way each shell needs it.
    ///
    /// # Arguments
    /// * `marker` - The marker.
    fn apply(&mut self, marker: &Marker) {
        match marker.kind {
            b'R' => {
                let lines = self.take_all();
                self.push_background(lines);
                self.phase = Phase::Idle;
            }
            b'P' => self.folder = marker.text(),
            b'p' => {
                self.folder = marker.text();
                self.prompt_row = self.cursor_row();
            }
            b'B' => self.editor_ready(),
            b'C' => self.command_start(&marker.text()),
            b'E' => {
                self.recorded.column = 0;
                let mut rows = std::mem::take(&mut self.early);
                rows.append(self.take_all());
                let text = self.submitted.take().unwrap_or_else(|| marker.text());
                if rows.lines.first().is_some_and(|line| line.contains(&text)) {
                    rows.lines.remove(0);
                }
                self.begin(text, true);
                if let Some(running) = self.running.as_mut() {
                    running.rows = rows;
                }
            }
            b'D' => self.end(marker.text().parse().ok()),
            b'L' => {
                self.clear_blocks();
                if let Some(running) = self.running.as_mut() {
                    running.discard = true;
                }
            }
            b'b' => self.prompt_seen(),
            b'd' => self.code_seen(marker.text().parse().ok()),
            _ => {}
        }
    }

    /// Forgets the finished blocks, as `clear` asks.
    fn clear_blocks(&mut self) {
        self.cleared += self.blocks.len();
        self.blocks.clear();
    }

    /// Handles the editor-ready marker of PowerShell and bash.
    fn editor_ready(&mut self) {
        if self.running.is_some() {
            self.end(None);
        }
        let mut rows = std::mem::take(&mut self.early);
        rows.append(self.take_all());
        self.push_background(rows.lines);
        self.submitted = None;
        self.phase = Phase::Editing;
    }

    /// Handles the command-start marker: what is on screen is the echo of the line.
    ///
    /// # Arguments
    /// * `reported` - The text the shell reports, used when the editor sent none.
    fn command_start(&mut self, reported: &str) {
        self.take_all();
        self.early = Kept::default();
        self.candidate = None;
        self.asked = None;
        let command = self
            .submitted
            .take()
            .unwrap_or_else(|| reported.to_string());
        if self.shell == Family::Cmd && command.trim().eq_ignore_ascii_case("cls") {
            self.clear_blocks();
        }
        self.begin(command, true);
    }

    /// Starts a block.
    ///
    /// # Arguments
    /// * `command` - The command text.
    /// * `started` - False when the shell never reached the command.
    fn begin(&mut self, command: String, started: bool) {
        self.running = Some(Running {
            discard: self.shell == Family::Cmd && command.trim().eq_ignore_ascii_case("cls"),
            command,
            since: Instant::now(),
            rows: Kept::default(),
            started,
        });
        self.phase = Phase::Running;
    }

    /// Ends the running block with everything on screen.
    ///
    /// # Arguments
    /// * `exit` - The exit code, when known.
    fn end(&mut self, exit: Option<i32>) {
        self.reset_modes();
        let lines = self.take_all();
        self.complete(exit, lines, Instant::now());
        self.phase = Phase::Idle;
    }

    /// Stores the running block.
    ///
    /// # Arguments
    /// * `exit` - The exit code, when known.
    /// * `lines` - Output that was still in the grid.
    /// * `ended` - When the command ended.
    fn complete(&mut self, exit: Option<i32>, lines: Vec<String>, ended: Instant) {
        let Some(mut running) = self.running.take() else {
            return;
        };
        running.rows.append(lines);
        let mut lines = running.rows.lines;
        if self.shell == Family::Cmd
            && running.started
            && lines.first().is_some_and(String::is_empty)
        {
            lines.remove(0);
        }
        trim_end(&mut lines);
        if !running.discard {
            self.blocks.push(Block {
                command: Some(running.command),
                lines,
                exit,
                failed: !running.started || exit.is_some_and(|code| code != 0),
                took: ended.saturating_duration_since(running.since),
            });
        }
    }

    /// Stores output that belongs to no command, when there is any.
    ///
    /// # Arguments
    /// * `lines` - The lines.
    fn push_background(&mut self, mut lines: Vec<String>) {
        trim_end(&mut lines);
        let first = lines.iter().position(|line| !line.is_empty());
        if let Some(first) = first {
            lines.drain(..first);
            self.blocks.push(Block {
                command: None,
                lines,
                exit: None,
                failed: false,
                took: Duration::ZERO,
            });
        }
    }

    /// Records the text the editor is about to send, without moving the grid.
    ///
    /// # Arguments
    /// * `text` - The submitted text.
    pub fn submit(&mut self, text: &str) {
        let mut above = self.rows_between(self.recorded, self.cursor_row() + 1);
        if let Some(last) = above.last()
            && self.typed.contains(last.as_str())
        {
            above.pop();
        }
        self.push_background(above);
        self.recorded = self.cursor_place();
        self.submitted = Some(text.to_string());
        self.phase = Phase::Submitted;
        self.without_code = false;
        self.typed.clear();
    }

    /// Notes keys that went to the program, because the shell may show or run what it did not read.
    ///
    /// # Arguments
    /// * `keys` - The keys.
    pub fn keys_sent(&mut self, keys: &[u8]) {
        self.typed.push_str(&String::from_utf8_lossy(keys));
    }

    /// Notes that the host's cursor question was answered now; only then does it echo a line.
    pub fn question_answered(&mut self) {
        if let Some(candidate) = self.candidate.as_mut()
            && candidate.question.is_some()
        {
            candidate.question = Some(Instant::now());
        }
    }

    /// Handles cmd's prompt: the command may have ended, or a batch file is about to echo a line.
    fn prompt_seen(&mut self) {
        self.prompt_end = self.cursor_place();
        match self.phase {
            Phase::Submitted | Phase::Running => {
                self.candidate = Some(Candidate {
                    alternate: self.alternate(),
                    at: Instant::now(),
                    question: None,
                    text: false,
                });
            }
            Phase::Starting | Phase::Idle | Phase::Editing => {
                let lines = self.rows_between(self.recorded, self.prompt_row);
                self.push_background(lines);
                self.recorded = self.prompt_end;
                self.phase = Phase::Editing;
            }
        }
    }

    /// Drops the candidate once the cursor has left the prompt's own line, as a batch line does.
    fn check_candidate(&mut self) {
        let Some(candidate) = self.candidate else {
            return;
        };
        let row = self.cursor_row();
        let same = candidate.alternate == self.alternate()
            && row >= self.prompt_row
            && row < self.after_line(self.prompt_row).max(self.prompt_row + 1);
        if !same && self.asked.is_none() {
            let dropped = self.candidate.take();
            if self.unanswered.is_some() {
                self.unanswered = dropped;
            }
            self.prompts.lines += 1;
            self.prompts.lines_asked += usize::from(candidate.question.is_some());
        }
    }

    /// Decides whether cmd is waiting for a line, once the stream has been quiet.
    ///
    /// # Arguments
    /// * `now` - The current time.
    ///
    /// # Returns
    /// What to send, if anything.
    pub fn tick(&mut self, now: Instant) -> Option<Action> {
        if let Some(asked) = self.asked
            && now.duration_since(asked) >= CODE_WAIT
        {
            self.asked = None;
            self.without_code = true;
            self.unanswered = self.candidate.take();
        }
        let candidate = self.candidate?;
        let since = self
            .last_text
            .max(candidate.question.unwrap_or(candidate.at));
        let patience = match candidate.question {
            _ if !self.trust_question || self.without_code => self.patience(),
            Some(_) if self.typed.contains('\r') => QUIET_LINE_AHEAD,
            Some(_) => QUIET_ASKED,
            None => QUIET_WITHOUT_CODE,
        };
        if self.asked.is_some() || now.duration_since(since) < patience {
            return None;
        }
        self.prompts.ends += 1;
        self.prompts.ends_asked += usize::from(candidate.question.is_some());
        self.prompts.waits.push(
            candidate
                .question
                .map_or(Duration::ZERO, |question| question - candidate.at),
        );
        if self.hidden_line && !self.without_code {
            self.asked = Some(now);
            return Some(Action::AskCode);
        }
        self.end_at_prompt(candidate, None);
        self.reset_modes();
        self.recorded = self.cursor_place();
        self.phase = Phase::Editing;
        Some(Action::Release)
    }

    /// Tells how long the stream must be quiet before cmd counts as waiting.
    ///
    /// # Returns
    /// Longer for batch files, and longest once a hidden line went unanswered.
    fn patience(&self) -> Duration {
        if self.without_code {
            return QUIET_WITHOUT_CODE;
        }
        let command = self
            .running
            .as_ref()
            .map(|running| running.command.as_str())
            .or(self.submitted.as_deref())
            .unwrap_or_default();
        if runs_batch(command) {
            QUIET_BATCH
        } else {
            QUIET
        }
    }

    /// Handles the answer of the hidden line.
    ///
    /// # Arguments
    /// * `code` - The value of `%errorlevel%`.
    fn code_seen(&mut self, code: Option<i32>) {
        if self.asked.take().is_none() {
            self.late_codes += 1;
        }
        self.without_code = false;
        let mut background = Vec::new();
        if let Some(candidate) = self.candidate.take().or(self.unanswered) {
            self.end_at_prompt(candidate, code);
        } else if self.recorded.row < self.prompt_row {
            background = self.rows_between(self.recorded, self.prompt_row);
            self.recorded = self.prompt_end;
        }
        self.reset_modes();
        background.extend(self.beside_hidden_line());
        self.push_background(background);
        self.take_all();
        self.phase = Phase::Idle;
    }

    /// Reads what others printed at cmd's prompt, without the echo of the hidden line.
    ///
    /// # Returns
    /// The lines, empty when only the hidden line was there.
    fn beside_hidden_line(&self) -> Vec<String> {
        self.rows_between(self.recorded, self.cursor_row())
            .into_iter()
            .map(|line| {
                if line == HIDDEN_LINE[1..] {
                    String::new()
                } else {
                    line.replace(HIDDEN_LINE, "")
                }
            })
            .collect()
    }

    /// Ends the block with the rows above cmd's latest prompt.
    ///
    /// # Arguments
    /// * `candidate` - The prompt.
    /// * `code` - The exit code, when known.
    fn end_at_prompt(&mut self, candidate: Candidate, code: Option<i32>) {
        let mut early = std::mem::take(&mut self.early);
        let first = if let Some(command) = self.submitted.take() {
            self.begin(command, false);
            if early.lines.is_empty() {
                let row = self.after_line(self.recorded.row);
                Place { row, column: 0 }
            } else {
                self.recorded
            }
        } else {
            self.recorded
        };
        let (lines, recorded) = if candidate.alternate {
            self.reset_modes();
            let row = self.bottom();
            (self.rows_between(first, row), Place { row, column: 0 })
        } else {
            (self.rows_between(first, self.prompt_row), self.prompt_end)
        };
        let lines = if early.lines.is_empty() {
            lines
        } else {
            early.append(lines);
            early.lines.split_off(1)
        };
        self.complete(code, lines, candidate.at);
        self.recorded = recorded;
        self.candidate = None;
        self.unanswered = None;
    }

    /// Tells whether a key or a new size must wait until cmd's prompt is settled.
    ///
    /// # Returns
    /// True while a candidate is pending.
    pub fn holds_keys(&self) -> bool {
        self.candidate.is_some() || self.asked.is_some()
    }

    /// Changes the size after moving live history out of the grid, so nothing is pulled back.
    ///
    /// # Arguments
    /// * `size` - Columns and rows.
    pub fn resize(&mut self, size: (u16, u16)) {
        let size = sized(size);
        if size.rows > self.term.screen_lines() || size.columns > self.term.columns() {
            self.keep_history();
        }
        if self.alternate() {
            self.term.resize(size);
            return;
        }
        let prompt = Place {
            row: self.prompt_row,
            column: 0,
        };
        let places = [self.recorded, prompt, self.prompt_end].map(|place| self.anchor(place));
        self.term.resize(size);
        let [recorded, prompt, end] = places.map(|anchor| self.anchored(anchor));
        self.recorded = recorded;
        self.prompt_row = prompt.row;
        self.prompt_end = end;
    }

    /// Describes a place in a way that survives a change of width.
    ///
    /// # Arguments
    /// * `place` - A place at or before the cursor's line.
    ///
    /// # Returns
    /// How many logical lines it is above the cursor's, and the cells from its line's start.
    fn anchor(&self, place: Place) -> (usize, usize) {
        let top = Place {
            row: self.base,
            column: 0,
        };
        let place = place.max(top);
        let row = place.row.min(self.bottom() - 1);
        let start = self.line_start(row);
        let lines = (start..self.line_start(self.cursor_row()))
            .filter(|row| !self.wraps(self.line_of(*row)))
            .count();
        (lines, (row - start) * self.term.columns() + place.column)
    }

    /// Finds a described place again.
    ///
    /// # Arguments
    /// * `anchor` - What `anchor` returned.
    ///
    /// # Returns
    /// The place.
    fn anchored(&self, (lines, cells): (usize, usize)) -> Place {
        let mut row = self.line_start(self.cursor_row());
        for _ in 0..lines {
            row = self.line_start(row.saturating_sub(1).max(self.base));
        }
        Place {
            row: row + cells / self.term.columns(),
            column: cells % self.term.columns(),
        }
    }

    /// Moves live history into the running block.
    fn keep_history(&mut self) {
        let history = self.term.grid().history_size();
        if self.alternate() || history == 0 {
            return;
        }
        let end = self.base + history;
        let lines = self.rows_between(self.recorded, end);
        let wraps = self.wraps(Line(-1));
        let rows = match self.running.as_mut() {
            Some(running) => Some(&mut running.rows),
            None => self.submitted.is_some().then_some(&mut self.early),
        };
        match rows {
            Some(rows) => {
                rows.append(lines);
                rows.open = wraps;
            }
            None => self.push_background(lines),
        }
        self.term.grid_mut().clear_history();
        self.base = end;
    }

    /// Takes every row that is in no block yet, then empties the grid as the shell empties the host's screen.
    ///
    /// # Returns
    /// The logical lines.
    fn take_all(&mut self) -> Vec<String> {
        if self.parser.sync_timeout().sync_timeout().is_some() {
            self.parser.stop_sync(&mut self.term);
        }
        let mut lines = self.rows_between(self.recorded, self.bottom());
        trim_end(&mut lines);
        self.term.clear_screen(ClearMode::All);
        self.term.clear_screen(ClearMode::Saved);
        self.term.goto(0, 0);
        self.base = 0;
        self.recorded = Place::default();
        self.prompt_row = 0;
        self.prompt_end = Place::default();
        lines
    }

    /// Leaves the alternate screen and undoes modes a program may have left on, keeping the cursor.
    fn reset_modes(&mut self) {
        if self.alternate() {
            self.term.unset_private_mode(PrivateMode::Named(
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
            self.term.unset_private_mode(PrivateMode::Named(mode));
        }
        self.term
            .set_private_mode(PrivateMode::Named(NamedPrivateMode::ShowCursor));
        self.term.unset_keypad_application_mode();
        self.term.terminal_attribute(Attr::Reset);
        let cursor = self.term.grid().cursor.point;
        self.term.set_scrolling_region(1, None);
        self.term.grid_mut().cursor.point = cursor;
    }

    /// Lists the terminal modes a program left on.
    ///
    /// # Returns
    /// Their names, empty after a clean end.
    pub fn leftover_modes(&self) -> Vec<&'static str> {
        let mode = self.term.mode();
        [
            (TermMode::ALT_SCREEN, "alternate screen"),
            (TermMode::MOUSE_MODE, "mouse"),
            (TermMode::APP_CURSOR, "cursor keys"),
            (TermMode::APP_KEYPAD, "keypad"),
        ]
        .into_iter()
        .filter(|(flag, _)| mode.intersects(*flag))
        .map(|(_, name)| name)
        .chain((!mode.contains(TermMode::SHOW_CURSOR)).then_some("hidden cursor"))
        .collect()
    }

    /// Tells whether a full-screen program is showing.
    ///
    /// # Returns
    /// True on the alternate screen.
    pub fn alternate(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// Reads what the screen shows, the way Windows can read it back from the host.
    ///
    /// # Returns
    /// The cursor and the visible rows without trailing blanks; `U+FFFD` stands for longer characters.
    pub fn picture(&self) -> Picture {
        let cursor = self.term.grid().cursor.point;
        Picture {
            cursor: (cursor.column.0, usize::try_from(cursor.line.0).unwrap_or(0)),
            rows: (0..self.term.screen_lines())
                .map(|row| {
                    self.cells(Line(signed(row)), 0)
                        .map(|cell| match cell.encode_utf16().count() {
                            1 => cell,
                            _ => "\u{fffd}".to_string(),
                        })
                        .collect::<String>()
                        .trim_end()
                        .to_string()
                })
                .collect(),
        }
    }

    /// Reads the characters of one row, blanks included, skipping the second half of wide ones.
    ///
    /// # Arguments
    /// * `line` - The grid line.
    /// * `from` - The first column.
    ///
    /// # Returns
    /// The text of each cell.
    fn cells(&self, line: Line, from: usize) -> impl Iterator<Item = String> {
        let row = &self.term.grid()[line];
        (from..self.term.columns())
            .map(move |column| &row[Column(column)])
            .filter(|cell| {
                !cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            })
            .map(|cell| {
                std::iter::once(if cell.c == '\t' { ' ' } else { cell.c })
                    .chain(cell.zerowidth().into_iter().flatten().copied())
                    .collect()
            })
    }

    /// Tells whether a row continues on the next one.
    ///
    /// # Arguments
    /// * `line` - The grid line.
    ///
    /// # Returns
    /// True for a soft wrap.
    fn wraps(&self, line: Line) -> bool {
        self.term.grid()[line][Column(self.term.columns() - 1)]
            .flags
            .contains(Flags::WRAPLINE)
    }

    /// Joins rows into logical lines, from a place counted from the last clear.
    ///
    /// # Arguments
    /// * `from` - The first cell.
    /// * `to` - The row after the last.
    ///
    /// # Returns
    /// The lines without trailing blanks, none for an empty range.
    fn rows_between(&self, from: Place, to: usize) -> Vec<String> {
        let top = Place {
            row: self.base,
            column: 0,
        };
        let from = from.max(top);
        let mut lines = Vec::new();
        let mut open = false;
        for row in from.row..to.min(self.bottom()) {
            let line = self.line_of(row);
            let column = if row == from.row { from.column } else { 0 };
            let text: String = self.cells(line, column).collect();
            let wraps = self.wraps(line);
            let text = if wraps {
                text.as_str()
            } else {
                text.trim_end()
            };
            match lines.last_mut() {
                Some(previous) if open => String::push_str(previous, text),
                _ => lines.push(text.to_string()),
            }
            open = wraps;
        }
        lines
    }

    /// Finds the row after a logical line.
    ///
    /// # Arguments
    /// * `row` - The row where the line starts, counted from the last clear.
    ///
    /// # Returns
    /// The first row that is not part of it.
    fn after_line(&self, row: usize) -> usize {
        let mut row = row.max(self.base);
        while row + 1 < self.bottom() && self.wraps(self.line_of(row)) {
            row += 1;
        }
        row + 1
    }

    /// Finds the row where a logical line starts.
    ///
    /// # Arguments
    /// * `row` - Any of its rows, counted from the last clear.
    ///
    /// # Returns
    /// The first row.
    fn line_start(&self, mut row: usize) -> usize {
        while row > self.base && self.wraps(self.line_of(row - 1)) {
            row -= 1;
        }
        row
    }

    /// Converts a row counted from the last clear to a grid line.
    ///
    /// # Arguments
    /// * `row` - The row.
    ///
    /// # Returns
    /// The grid line.
    fn line_of(&self, row: usize) -> Line {
        Line(signed(row - self.base) - signed(self.term.grid().history_size()))
    }

    /// Counts every row since the last clear.
    ///
    /// # Returns
    /// The row after the last one of the grid.
    fn bottom(&self) -> usize {
        self.base + self.term.grid().history_size() + self.term.screen_lines()
    }

    /// Finds where the next character goes.
    ///
    /// # Returns
    /// The cursor's place, past the row's end when the next character wraps.
    fn cursor_place(&self) -> Place {
        let cursor = &self.term.grid().cursor;
        Place {
            row: self.cursor_row(),
            column: cursor.point.column.0 + usize::from(cursor.input_needs_wrap),
        }
    }

    /// Counts the rows from the last clear to the cursor.
    ///
    /// # Returns
    /// The cursor's row.
    fn cursor_row(&self) -> usize {
        let line = self.term.grid().cursor.point.line.0;
        self.base + self.term.grid().history_size() + usize::try_from(line).unwrap_or(0)
    }
}

impl Kept {
    /// Adds lines, joining the first when the last one ended in the middle of a line.
    ///
    /// # Arguments
    /// * `lines` - The lines.
    fn append(&mut self, lines: Vec<String>) {
        let mut lines = lines.into_iter();
        if self.open
            && let (Some(last), Some(first)) = (self.lines.last_mut(), lines.next())
        {
            last.push_str(&first);
        }
        self.open = false;
        self.lines.extend(lines);
    }
}

/// Drops empty lines at the end.
///
/// # Arguments
/// * `lines` - The lines.
fn trim_end(lines: &mut Vec<String>) {
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
}

/// Tells whether a cmd line runs a batch file.
///
/// # Arguments
/// * `command` - The command text.
///
/// # Returns
/// True for `call` and for names ending in `.bat` or `.cmd`.
fn runs_batch(command: &str) -> bool {
    let command = command.to_ascii_lowercase();
    command.split_whitespace().any(|word| {
        let word = word.trim_matches('"');
        word == "call" || word.ends_with(".bat") || word.ends_with(".cmd")
    })
}

/// Converts a row count to a grid offset.
///
/// # Arguments
/// * `count` - The count.
///
/// # Returns
/// The same number, signed.
fn signed(count: usize) -> i32 {
    i32::try_from(count).unwrap_or(i32::MAX)
}

/// Converts a pane size to the grid's own type.
///
/// # Arguments
/// * `size` - Columns and rows.
///
/// # Returns
/// The size.
fn sized(size: (u16, u16)) -> Size {
    Size {
        columns: usize::from(size.0),
        rows: usize::from(size.1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONCE: &str = "ab";

    fn mark(kind: char, payload: &str) -> String {
        let payload = if kind.is_ascii_uppercase() {
            crate::scanner::encode_hex(payload.as_bytes())
        } else {
            payload.to_string()
        };
        format!("\x1b]7777;{NONCE};{kind};{payload}\x07")
    }

    fn prompt(folder: &str) -> String {
        format!("{}{folder}>{}\x1b[6n", mark('p', folder), mark('b', ""))
    }

    fn batch_line(folder: &str, text: &str) -> String {
        prompt(folder).replace("\x1b[6n", text)
    }

    fn screen(shell: Family) -> Screen {
        let mut screen = Screen::new(shell, NONCE, (40, 6));
        screen.feed(format!("{}{CLEAR}", mark('R', "")).as_bytes());
        if shell == Family::Cmd {
            screen.feed(format!("\r\n{}", prompt("C:\\a;b")).as_bytes());
        } else {
            screen.feed(format!("{}{CLEAR}", mark('B', "")).as_bytes());
        }
        assert_eq!(screen.phase, Phase::Editing);
        screen
    }

    fn later(milliseconds: u64) -> Instant {
        Instant::now() + Duration::from_millis(milliseconds)
    }

    fn start(screen: &mut Screen, text: &str) {
        screen.submit(text);
        let echo = format!("%RUSTLE_C%{text}\r\n");
        screen.feed(format!("{echo}{}{RESET}{CLEAR}\r\n", mark('C', "")).as_bytes());
    }

    fn answer(screen: &mut Screen, code: i32) {
        let echo = "echo %RUSTLE_D%%errorlevel%%RUSTLE_E%\r\n";
        let code = mark('d', &code.to_string());
        screen.feed(format!("{echo}{code}{RESET}{CLEAR}\r\n\r\n").as_bytes());
        screen.feed(prompt("C:\\").as_bytes());
    }

    #[test]
    fn powershell_output_becomes_one_block_and_leaves_an_empty_grid() {
        let mut screen = screen(Family::PowerShell);
        screen.submit("dir");
        screen.feed(format!("\r\n{}{CLEAR}", mark('C', "dir")).as_bytes());
        for row in 0..20 {
            screen.feed(format!("row {row}\r\n").as_bytes());
        }
        screen.feed(format!("{}{RESET}{CLEAR}", mark('D', "3")).as_bytes());
        screen.feed(format!("{}{CLEAR}\r", mark('B', "")).as_bytes());
        assert_eq!(screen.blocks.len(), 1);
        assert_eq!(screen.blocks[0].lines.len(), 20);
        assert_eq!(screen.blocks[0].exit, Some(3));
        assert_eq!(screen.picture().cursor, (0, 0));
        assert!(screen.picture().rows.iter().all(String::is_empty));
    }

    #[test]
    fn cmd_ends_a_block_with_the_hidden_line() {
        let mut screen = screen(Family::Cmd);
        assert_eq!(screen.folder, "C:\\a;b");
        start(&mut screen, "echo hi");
        screen.feed(format!("hi\r\n\r\n{}", prompt("C:\\")).as_bytes());
        assert!(screen.holds_keys());
        assert_eq!(screen.tick(later(10)), None);
        assert_eq!(screen.tick(later(60)), Some(Action::AskCode));
        answer(&mut screen, 5);
        assert_eq!(screen.phase, Phase::Editing);
        assert_eq!(screen.blocks.len(), 1);
        assert_eq!(screen.blocks[0].lines, ["hi"]);
        assert_eq!(screen.blocks[0].exit, Some(5));
    }

    #[test]
    fn a_prompt_longer_than_the_window_is_not_output() {
        let mut screen = screen(Family::Cmd);
        let long = "C:\\a folder with a name\\longer than the window";
        start(&mut screen, "echo hi");
        screen.feed(format!("hi\r\n\r\n{}", prompt(long)).as_bytes());
        assert_eq!(screen.tick(later(60)), Some(Action::AskCode));
        answer(&mut screen, 0);
        assert_eq!(screen.blocks[0].lines, ["hi"]);
    }

    #[test]
    fn the_hidden_line_after_a_prompt_as_wide_as_the_window_is_no_output() {
        for width in 38..=42_usize {
            let mut screen = screen(Family::Cmd);
            start(&mut screen, "echo hi");
            let folder = format!("C:\\{}", "f".repeat(width - 4));
            screen.feed(format!("hi\r\n\r\n{}", prompt(&folder)).as_bytes());
            let (column, row) = screen.picture().cursor;
            assert_eq!(screen.tick(later(60)), Some(Action::AskCode));
            screen.feed(format!("\x1b[{};{}H", row + 1, column + 1).as_bytes());
            answer(&mut screen, 0);
            assert_eq!(lines(&screen), [(Some("echo hi"), vec!["hi"])], "{width}");
        }
    }

    #[test]
    fn a_size_that_comes_while_the_screen_is_emptied_leaves_no_empty_line() {
        for shell in [Family::Bash, Family::PowerShell] {
            let started = format!("dir\r\n{}{CLEAR}", mark('C', "dir"));
            for cut in 0..started.len() {
                let (before, after) = started.as_bytes().split_at(cut);
                for size in [(60, 12), (20, 4), (100, 6)] {
                    let mut screen = screen(shell);
                    screen.submit("dir");
                    screen.feed(before);
                    screen.resize(size);
                    screen.feed(after);
                    screen.feed(format!("out\r\n{}", end_marker("0")).as_bytes());
                    let wanted = [(Some("dir"), vec!["out"])];
                    assert_eq!(lines(&screen), wanted, "{shell:?} {cut} {size:?}");
                }
            }
        }
    }

    #[test]
    fn cmd_holds_a_new_size_until_the_prompt_it_wrapped_is_settled() {
        let long = "C:\\a folder with a name\\longer than the window";
        for waits in [true, false] {
            let mut screen = screen(Family::Cmd);
            start(&mut screen, "echo hi");
            screen.feed(format!("hi\r\n\r\n{}", prompt(long)).as_bytes());
            let (column, row) = screen.picture().cursor;
            assert!(screen.holds_keys());
            if !waits {
                screen.resize((80, 6));
            }
            screen.feed(format!("\x1b[{};{}H", row + 1, column + 1).as_bytes());
            let asked = screen.tick(later(60)) == Some(Action::AskCode);
            assert_eq!(asked, waits);
        }
    }

    #[test]
    fn a_subshell_reported_late_loses_its_echo() {
        let mut screen = screen(Family::Bash);
        screen.submit("(echo a)");
        let late = format!("{}{CLEAR}", mark('E', "(echo a)"));
        let end = format!("{}{RESET}{CLEAR}", mark('D', "0"));
        screen.feed(format!("(echo a)\r\na\r\n{late}{end}").as_bytes());
        assert_eq!(screen.blocks[0].lines, ["a"]);
        assert_eq!(screen.blocks[0].command.as_deref(), Some("(echo a)"));
    }

    #[test]
    fn a_batch_line_is_not_the_end() {
        let mut screen = screen(Family::Cmd);
        start(&mut screen, "loud.bat");
        screen.feed(batch_line("C:\\", "").as_bytes());
        assert_eq!(screen.tick(later(500)), None);
        screen.feed(b"echo one\r\none\r\n");
        assert_eq!(screen.tick(later(5_000)), None);
        screen.feed(format!("\r\n{}typed", prompt("C:\\")).as_bytes());
        assert_eq!(screen.tick(later(5)), None);
        assert_eq!(screen.tick(later(60)), Some(Action::AskCode));
        answer(&mut screen, 0);
        assert_eq!(screen.blocks[0].lines, ["C:\\>echo one", "one"]);
    }

    #[test]
    fn background_text_at_the_prompt_is_kept_without_the_prompt() {
        let mut screen = screen(Family::Cmd);
        screen.feed(b"late\r\nand more\r\n");
        screen.submit("echo hi");
        assert_eq!(screen.blocks.len(), 1);
        assert_eq!(screen.blocks[0].command, None);
        assert_eq!(screen.blocks[0].lines, ["late", "and more"]);
    }

    #[test]
    fn a_line_cmd_cannot_parse_becomes_a_failed_block() {
        let mut screen = screen(Family::Cmd);
        screen.submit("if");
        let echo = "%RUSTLE_C%if\r\nThe syntax of the command is incorrect.\r\n\r\n";
        screen.feed(format!("{echo}{}", prompt("C:\\")).as_bytes());
        assert_eq!(screen.tick(later(60)), Some(Action::AskCode));
        answer(&mut screen, 0);
        assert_eq!(screen.blocks.len(), 1);
        assert_eq!(
            screen.blocks[0].lines,
            ["The syntax of the command is incorrect."]
        );
        assert!(screen.blocks[0].failed);
    }

    #[test]
    fn without_the_hidden_line_rows_are_stored_once() {
        let mut screen = screen(Family::Cmd);
        screen.hidden_line = false;
        for text in ["one", "two"] {
            start(&mut screen, &format!("echo {text}"));
            screen.feed(format!("{text}\r\n\r\n{}", prompt("C:\\")).as_bytes());
            assert_eq!(screen.tick(later(60)), Some(Action::Release));
        }
        assert_eq!(screen.blocks.len(), 2);
        assert_eq!(screen.blocks[1].lines, ["two"]);
        assert_eq!(screen.blocks[1].exit, None);
    }

    #[test]
    fn a_late_answer_still_ends_the_open_block() {
        let mut screen = screen(Family::Cmd);
        start(&mut screen, "slow");
        screen.feed(format!("out\r\n\r\n{}", prompt("C:\\")).as_bytes());
        assert_eq!(screen.tick(later(60)), Some(Action::AskCode));
        assert_eq!(screen.tick(later(700)), None);
        assert_eq!(screen.phase, Phase::Running);
        answer(&mut screen, 2);
        assert_eq!(screen.blocks[0].lines, ["out"]);
        assert_eq!(screen.blocks[0].exit, Some(2));
    }

    #[test]
    fn a_program_killed_in_full_screen_leaves_no_mode_and_keeps_its_rows() {
        let mut screen = screen(Family::Cmd);
        start(&mut screen, "vim");
        screen.feed(b"above\r\n\x1b[?1049h\x1b[?1000h\x1b[?25lfull");
        screen.feed(format!("\r\n{}", prompt("C:\\")).as_bytes());
        assert_eq!(screen.tick(later(60)), Some(Action::AskCode));
        answer(&mut screen, 1);
        assert_eq!(screen.blocks[0].lines, ["above"]);
        assert!(screen.leftover_modes().is_empty());
    }

    #[test]
    fn growing_the_window_pulls_nothing_back() {
        let mut screen = screen(Family::PowerShell);
        screen.submit("many");
        screen.feed(format!("{}{CLEAR}", mark('C', "many")).as_bytes());
        for row in 0..20 {
            screen.feed(format!("row {row}\r\n").as_bytes());
            if row == 12 {
                let before = screen.picture();
                screen.resize((40, 12));
                let after = screen.picture();
                assert_eq!(after.cursor, before.cursor);
                assert_eq!(after.rows[..6], before.rows[..]);
                screen.resize((40, 6));
            }
        }
        screen.feed(format!("{}{RESET}{CLEAR}", mark('D', "0")).as_bytes());
        let wanted: Vec<String> = (0..20).map(|row| format!("row {row}")).collect();
        assert_eq!(screen.blocks[0].lines, wanted);
    }

    fn end_marker(code: &str) -> String {
        format!("{}{RESET}{CLEAR}", mark('D', code))
    }

    fn lines(screen: &Screen) -> Vec<(Option<&str>, Vec<&str>)> {
        screen
            .blocks
            .iter()
            .map(|block| {
                (
                    block.command.as_deref(),
                    block.lines.iter().map(String::as_str).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn background_text_before_a_late_start_is_stored_once() {
        for (text, wanted) in [
            ("late\r\n", "late"),
            ("50 %", "50 %"),
            ("50 %\r", "50 %"),
            ("50 % of a long line\r", "50 % of a long line"),
        ] {
            let mut screen = screen(Family::Bash);
            screen.feed(text.as_bytes());
            screen.submit("(echo a)");
            let late = format!("{}{CLEAR}", mark('E', "(echo a)"));
            screen.feed(format!("(echo a)\r\na\r\n{late}{}", end_marker("0")).as_bytes());
            assert_eq!(
                lines(&screen),
                [(None, vec![wanted]), (Some("(echo a)"), vec!["a"])]
            );
        }
    }

    #[test]
    fn background_text_before_a_blank_line_is_stored_once() {
        let mut screen = screen(Family::PowerShell);
        screen.feed(b"late\r\n");
        screen.submit("");
        screen.feed(format!("\r\n{}{CLEAR}\r", mark('B', "")).as_bytes());
        assert_eq!(lines(&screen), [(None, vec!["late"])]);
        assert_eq!(screen.phase, Phase::Editing);
    }

    #[test]
    fn background_text_without_a_line_break_is_stored() {
        let mut screen = screen(Family::PowerShell);
        screen.feed(b"50 %");
        screen.submit("dir");
        screen.feed(format!("\r\n{}{CLEAR}", mark('C', "dir")).as_bytes());
        screen.feed(end_marker("0").as_bytes());
        assert_eq!(
            lines(&screen),
            [(None, vec!["50 %"]), (Some("dir"), vec![])]
        );
    }

    #[test]
    fn text_typed_ahead_in_the_shells_own_line_is_not_background() {
        for shell in [Family::PowerShell, Family::Bash] {
            let mut screen = screen(shell);
            screen.keys_sent(b"dir");
            screen.feed(b"late\r\ndir");
            screen.submit("echo a");
            assert_eq!(lines(&screen), [(None, vec!["late"])]);
        }
    }

    #[test]
    fn background_text_before_a_syntax_error_is_not_its_output() {
        let mut screen = screen(Family::Cmd);
        screen.feed(b"late\r\nand more\r\n");
        screen.submit("if");
        screen.feed(format!("%RUSTLE_C%if\r\nwrong\r\n\r\n{}", prompt("C:\\")).as_bytes());
        assert_eq!(screen.tick(later(60)), Some(Action::AskCode));
        answer(&mut screen, 0);
        assert_eq!(
            lines(&screen),
            [
                (None, vec!["late", "and more"]),
                (Some("if"), vec!["wrong"])
            ]
        );
    }

    #[test]
    fn text_before_an_answer_that_comes_after_the_block_is_stored() {
        let mut screen = screen(Family::Cmd);
        start(&mut screen, "slow");
        screen.feed(format!("out\r\n\r\n{}", prompt("C:\\")).as_bytes());
        assert_eq!(screen.tick(later(60)), Some(Action::AskCode));
        assert_eq!(screen.tick(later(700)), None);
        screen.feed(format!("\r\nrest\r\n{}", prompt("C:\\")).as_bytes());
        assert_eq!(screen.tick(later(2_000)), Some(Action::Release));
        screen.feed(b"late\r\n");
        answer(&mut screen, 2);
        assert_eq!(screen.blocks.len(), 2);
        assert_eq!(screen.blocks[0].lines.last().unwrap(), "rest");
        assert_eq!(lines(&screen)[1], (None, vec!["late"]));
    }

    #[test]
    fn a_late_answer_ends_the_block_at_the_last_prompt() {
        let mut screen = screen(Family::Cmd);
        start(&mut screen, "slow.bat");
        screen.feed(format!("one\r\n{}", prompt("C:\\")).as_bytes());
        assert_eq!(screen.tick(later(60)), Some(Action::AskCode));
        assert_eq!(screen.tick(later(700)), None);
        screen.feed(format!("\r\ntwo\r\n{}", prompt("C:\\")).as_bytes());
        answer(&mut screen, 2);
        assert_eq!(
            lines(&screen),
            [(Some("slow.bat"), vec!["one", "C:\\>", "two"])]
        );
        assert_eq!(screen.blocks[0].exit, Some(2));
    }

    #[test]
    fn text_printed_beside_the_hidden_line_is_stored() {
        let mut screen = screen(Family::Cmd);
        start(&mut screen, "start /b late");
        screen.feed(format!("\r\n{}", prompt("C:\\")).as_bytes());
        assert_eq!(screen.tick(later(60)), Some(Action::AskCode));
        screen.feed(b"late\r\n");
        answer(&mut screen, 0);
        assert_eq!(
            lines(&screen),
            [(Some("start /b late"), vec![]), (None, vec!["late"])]
        );
    }

    #[test]
    fn recorded_rows_stay_recorded_after_a_resize() {
        for size in [(40, 12), (12, 6), (60, 6)] {
            let mut screen = screen(Family::Cmd);
            screen.hidden_line = false;
            start(&mut screen, "many");
            let rows: String = (0..9)
                .map(|row| format!("a row with number {row}\r\n"))
                .collect();
            screen.feed(format!("{rows}\r\n{}", prompt("C:\\folder")).as_bytes());
            assert_eq!(screen.tick(later(60)), Some(Action::Release));
            screen.resize(size);
            screen.feed(b"late");
            screen.submit("echo hi");
            assert_eq!(screen.blocks.len(), 2, "{size:?} {:?}", lines(&screen));
            assert_eq!(screen.blocks[0].lines.len(), 9);
            assert_eq!(screen.blocks[1].lines, ["late"]);
        }
    }

    #[test]
    fn a_whole_line_typed_ahead_has_time_to_start() {
        let mut screen = screen(Family::Cmd);
        start(&mut screen, "ping");
        screen.keys_sent(b"python\r");
        screen.feed(format!("\r\n{}", prompt("C:\\")).as_bytes());
        screen.question_answered();
        assert_eq!(screen.tick(later(100)), None);
        screen.feed(b"python\r\n>>> ");
        assert_eq!(screen.tick(later(5_000)), None);
        assert_eq!(screen.prompts.echoes.len(), 1);
        screen.feed(format!("\r\n{}", prompt("C:\\")).as_bytes());
        assert_eq!(screen.tick(later(1_000)), Some(Action::AskCode));
    }

    #[test]
    fn the_echo_of_a_command_that_starts_late_is_no_output() {
        for family in [Family::Bash, Family::PowerShell, Family::Cmd] {
            let mut screen = screen(family);
            let text = format!("echo {}", "long words ".repeat(9));
            screen.submit(&text);
            screen.feed(text.as_bytes());
            for size in [(20, 6), (40, 6), (30, 3), (60, 8)] {
                screen.resize(size);
            }
            screen.feed(format!("\r\n{}{CLEAR}one\r\n", mark('C', "")).as_bytes());
            assert_eq!(screen.blocks, [], "{family:?}");
        }
    }

    #[test]
    fn output_after_an_early_echo_belongs_to_the_command() {
        let text = format!("(echo {})", "long words ".repeat(9));
        let output = "one\r\ntwo\r\n";
        let mut bash = screen(Family::Bash);
        bash.submit(&text);
        bash.feed(text.as_bytes());
        bash.resize((20, 6));
        bash.resize((40, 6));
        let late = format!("{}{CLEAR}", mark('E', &text));
        let end = format!("{}{RESET}{CLEAR}", mark('D', "0"));
        bash.feed(format!("\r\n{output}{late}{end}").as_bytes());
        let mut cmd = screen(Family::Cmd);
        cmd.submit(&text);
        cmd.feed(format!("%RUSTLE_C%{text}").as_bytes());
        cmd.resize((20, 6));
        cmd.resize((40, 6));
        cmd.feed(format!("\r\n{output}\r\n{}", prompt("C:\\")).as_bytes());
        assert_eq!(cmd.tick(later(60)), Some(Action::AskCode));
        answer(&mut cmd, 1);
        for screen in [bash, cmd] {
            assert_eq!(screen.blocks.len(), 1);
            assert_eq!(screen.blocks[0].lines, ["one", "two"]);
        }
    }
}
