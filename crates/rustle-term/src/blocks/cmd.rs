use std::time::{Duration, Instant};

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Handler, NamedPrivateMode, PrivateMode};
use rustle_core::shell::CMD_EXIT_CODE_LINE;

use super::{
    BlockEngine, BlockKind, Limits, Parser, Phase, UNBOUNDED_HISTORY, flush_sync, reset_modes,
};
use crate::frozen::{self, FrozenLine};
use crate::owner::{self, Place, ScreenOwner};
use crate::terminal::GridSize;

const QUIET_AFTER_QUESTION: Duration = Duration::from_millis(20);
const QUIET_AFTER_ENTER: Duration = Duration::from_millis(250);
const QUIET_WITHOUT_QUESTION: Duration = Duration::from_secs(1);
const CODE_WAIT: Duration = Duration::from_millis(500);
const NEVER_STARTED: i32 = 1;
const TITLE_JOINT: &str = " - ";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CmdEffects {
    pub clears_blocks: bool,
    pub keeps_code: bool,
    pub types_ahead: bool,
}

#[derive(Debug, Clone, Copy)]
struct Prompt {
    alternate: bool,
    start: Place,
    end: Place,
    at: Instant,
    question: Option<Instant>,
    text: bool,
}

pub(super) struct CmdPrompt {
    asks_code: bool,
    start: Option<Place>,
    end: Place,
    candidate: Option<Prompt>,
    owed: Option<Prompt>,
    asked: Option<Instant>,
    silent: bool,
    entered: bool,
    blank: bool,
    effects: CmdEffects,
    code: Option<i32>,
    last_text: Instant,
    title: String,
    runs_line: bool,
}

impl CmdPrompt {
    /// Starts before cmd's first prompt.
    ///
    /// # Arguments
    /// * `asks_code` - Whether a hidden line reads each exit code.
    ///
    /// # Returns
    /// The state, with nothing seen.
    fn new(asks_code: bool) -> Self {
        Self {
            asks_code,
            start: None,
            end: Place::default(),
            candidate: None,
            owed: None,
            asked: None,
            silent: false,
            entered: false,
            blank: false,
            effects: CmdEffects::default(),
            code: None,
            last_text: Instant::now(),
            title: String::new(),
            runs_line: false,
        }
    }

    /// Notes an Enter that went to the program, because it may leave a whole line for cmd.
    ///
    /// # Arguments
    /// * `keys` - The bytes sent.
    pub(super) fn keys_sent(&mut self, keys: &[u8]) {
        self.entered |= keys.contains(&b'\r') || keys.contains(&b'\n');
    }

    /// Follows the places of the prompts when the oldest rows leave the grid.
    ///
    /// # Arguments
    /// * `count` - How many rows leave.
    pub(super) fn rows_lost(&mut self, count: usize) {
        for place in self.places() {
            *place = place.after_losing(count);
        }
    }

    /// Drops the empty line that the start marker's own `echo` leaves above the output.
    ///
    /// # Arguments
    /// * `lines` - The first lines read since the command started.
    pub(super) fn drop_blank_line(&mut self, lines: &mut Vec<FrozenLine>) {
        if self.blank && !lines.is_empty() {
            self.blank = false;
            if lines[0].is_empty() {
                lines.remove(0);
            }
        }
    }

    /// Lists every place that has to follow its row.
    ///
    /// # Returns
    /// The places of the latest prompt, of the candidate and of the one a hidden line was sent for.
    fn places(&mut self) -> Vec<&mut Place> {
        [&mut self.candidate, &mut self.owed]
            .into_iter()
            .flatten()
            .flat_map(|prompt| [&mut prompt.start, &mut prompt.end])
            .chain(&mut self.start)
            .chain([&mut self.end])
            .collect()
    }

    /// Finds when the candidate counts as a prompt that waits for a line.
    ///
    /// # Returns
    /// The moment, if nothing more is printed until then; `None` without a candidate.
    fn settles_at(&self) -> Option<Instant> {
        let candidate = self.candidate?;
        let (since, quiet) = match candidate.question {
            Some(question) if self.silent => (question, QUIET_WITHOUT_QUESTION),
            Some(question) if self.entered => (question, QUIET_AFTER_ENTER),
            Some(question) => (question, QUIET_AFTER_QUESTION),
            None => (candidate.at, QUIET_WITHOUT_QUESTION),
        };
        Some(since.max(self.last_text) + quiet)
    }

    /// Finds when an exit code is no longer awaited.
    ///
    /// # Returns
    /// The moment, or `None` when no hidden line is on its way.
    fn gives_up_at(&self) -> Option<Instant> {
        self.asked.map(|asked| asked + CODE_WAIT)
    }

    /// Decides which exit code a block shows.
    ///
    /// # Arguments
    /// * `started` - False when cmd refused the line before running any of it.
    /// * `code` - The value of `errorlevel` after the command, when known.
    ///
    /// # Returns
    /// The code; none for a failure that may be of an earlier command.
    fn shown_code(&mut self, started: bool, code: Option<i32>) -> Option<i32> {
        let last = std::mem::replace(&mut self.code, code);
        let failed = code.filter(|code| *code != 0);
        if !started {
            return failed.filter(|_| last != code).or(Some(NEVER_STARTED));
        }
        let stale = failed.is_some() && (last.is_none() || last == code);
        if self.effects.keeps_code && stale {
            None
        } else {
            code
        }
    }
}

impl BlockEngine {
    /// Creates an engine for cmd, whose prompts only may end a command.
    ///
    /// # Arguments
    /// * `owner` - Who may move the grid.
    /// * `limits` - Live history bounds.
    /// * `asks_code` - Whether a hidden line reads each exit code.
    ///
    /// # Returns
    /// The engine, waiting for the ready marker.
    pub fn for_cmd(owner: ScreenOwner, limits: Limits, asks_code: bool) -> Self {
        let mut engine = Self::integrated(owner, limits);
        engine.cmd = Some(CmdPrompt::new(asks_code));
        engine
    }

    /// Tells whether the shell is cmd.
    ///
    /// # Returns
    /// True for a session of cmd, whatever it shows.
    pub fn is_cmd(&self) -> bool {
        self.cmd.is_some()
    }

    /// Turns the hidden line that reads exit codes on or off, from the next command's end on.
    ///
    /// # Arguments
    /// * `on` - True to send it.
    pub fn set_exit_codes(&mut self, on: bool) {
        if let Some(cmd) = self.cmd.as_mut() {
            cmd.asks_code = on;
        }
    }

    /// Records what is known about the line just submitted.
    ///
    /// # Arguments
    /// * `effects` - What it does that its output does not tell.
    pub fn submitted_to_cmd(&mut self, effects: CmdEffects) {
        if let Some(cmd) = self.cmd.as_mut() {
            cmd.effects = effects;
            cmd.silent = false;
            cmd.entered = effects.types_ahead;
            cmd.candidate = None;
            cmd.owed = None;
        }
    }

    /// Follows the window title, which is cmd's own and then the command it runs, while it runs one.
    ///
    /// # Arguments
    /// * `title` - The new title.
    /// * `before_nonce` - For a line of Rustle, the title up to the nonce.
    pub fn title_heard(&mut self, title: &str, before_nonce: Option<&str>) {
        let Some(cmd) = self.cmd.as_mut() else {
            return;
        };
        if let Some((own, _)) = before_nonce.and_then(|text| text.rsplit_once(TITLE_JOINT)) {
            cmd.title = own.to_string();
        }
        let command = title.strip_prefix(cmd.title.as_str());
        cmd.runs_line = command.is_some_and(|command| command.starts_with(TITLE_JOINT));
    }

    /// Tells whether the window title says that cmd still runs the line it was sent.
    ///
    /// # Returns
    /// False while cmd waits for a line, and when a program chose the title.
    pub fn runs_line(&self) -> bool {
        self.cmd.as_ref().is_some_and(|cmd| cmd.runs_line)
    }

    /// Tells whether keys and a new size must wait until cmd's prompt is settled.
    ///
    /// # Returns
    /// True while it is not known whether cmd waits for a line, or a hidden line is on its way.
    pub fn holds_keys(&self) -> bool {
        self.cmd
            .as_ref()
            .is_some_and(|cmd| cmd.candidate.is_some() || cmd.asked.is_some())
    }

    /// Finds when [`BlockEngine::settle`] has something to decide.
    ///
    /// # Returns
    /// The moment, or `None` while only more output can change anything.
    pub fn settles_at(&self) -> Option<Instant> {
        let cmd = self.cmd.as_ref()?;
        [cmd.settles_at(), cmd.gives_up_at()]
            .into_iter()
            .flatten()
            .min()
    }

    /// Finds the row from which the grid holds nothing but lines between Rustle and cmd.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    ///
    /// # Returns
    /// The row counted from the oldest history row, or `None` when every row may be output.
    pub fn own_row<T>(&self, term: &Term<T>) -> Option<usize> {
        let cmd = self.cmd.as_ref()?;
        if self.phase == Phase::Idle && !self.editing && !self.echoing() {
            return Some(
                cmd.start
                    .map_or_else(|| owner::written_rows(term), |start| start.row),
            );
        }
        let prompt = cmd.asked.and(cmd.owed).or(cmd.candidate)?;
        (prompt.alternate == is_alternate(term)).then_some(prompt.start.row)
    }

    /// Notes what a piece of output held and drops a candidate the cursor has left, as it does on a line of a batch file.
    ///
    /// # Arguments
    /// * `text` - Whether characters or line breaks were printed.
    /// * `term` - The terminal, already fed the piece.
    pub fn heard<T>(&mut self, text: bool, term: &Term<T>) {
        let Some(cmd) = self.cmd.as_mut() else {
            return;
        };
        if text {
            cmd.last_text = Instant::now();
        }
        let Some(candidate) = cmd.candidate.as_mut() else {
            return;
        };
        candidate.text |= text;
        let row = owner::cursor_place(term).row;
        let stays = candidate.alternate == is_alternate(term)
            && (candidate.start.row..owner::line_end(term, candidate.start.row)).contains(&row);
        if !stays {
            let left = cmd.candidate.take();
            if cmd.owed.is_some() {
                cmd.owed = left;
            }
        }
    }

    /// Notes the cursor question the host asks when cmd is about to read a line.
    pub fn question_heard(&mut self) {
        if let Some(cmd) = self.cmd.as_mut()
            && let Some(candidate) = cmd.candidate.as_mut()
            && !candidate.text
        {
            candidate.question.get_or_insert_with(Instant::now);
        }
    }

    /// Decides whether cmd waits for a line, once nothing was printed for long enough.
    ///
    /// # Arguments
    /// * `now` - The current time.
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    ///
    /// # Returns
    /// True when the hidden line that asks for the exit code must be sent.
    pub fn settle<T: EventListener>(
        &mut self,
        now: Instant,
        term: &mut Term<T>,
        parser: &mut Parser,
    ) -> bool {
        let Some(cmd) = self.cmd.as_mut() else {
            return false;
        };
        if cmd.gives_up_at().is_some_and(|end| now >= end) {
            cmd.asked = None;
            cmd.silent = true;
        }
        if cmd.settles_at().is_none_or(|at| now < at) {
            return false;
        }
        let Some(candidate) = cmd.candidate.take() else {
            return false;
        };
        if cmd.asks_code && !cmd.silent && cmd.asked.is_none() {
            cmd.owed = Some(candidate);
            cmd.asked = Some(now);
            return true;
        }
        let end = cmd.asked.take().and(cmd.owed).unwrap_or(candidate);
        cmd.owed = None;
        flush_sync(term, parser);
        self.end_at(end, None, term);
        self.reset_in_place(term);
        self.recorded = owner::cursor_place(term);
        self.editing = true;
        false
    }

    /// Tells whether the shell's echo of a submission may be in the grid.
    ///
    /// # Returns
    /// True in cmd between a submission and its start marker.
    pub(super) fn echoing(&self) -> bool {
        self.cmd.is_some() && self.submitted.is_some()
    }

    /// Counts the rows above cmd's output that no view should show.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    ///
    /// # Returns
    /// The rows down to the echo of a submission, or the one the start marker's `echo` leaves.
    pub(super) fn rows_above_output<T>(&self, term: &Term<T>) -> usize {
        match &self.cmd {
            Some(_) if self.submitted.is_some() => owner::line_end(term, self.place(term).row),
            Some(cmd) => usize::from(cmd.blank && owner::first_row_is_clear(term)),
            None => 0,
        }
    }

    /// Changes the size and finds the recorded place and the prompts again.
    ///
    /// # Arguments
    /// * `size` - The new size.
    /// * `term` - The terminal.
    pub(super) fn resize_cmd<T: EventListener>(&mut self, size: GridSize, term: &mut Term<T>) {
        if is_alternate(term) {
            term.resize(size);
            return;
        }
        let rows = term.grid().history_size() + term.screen_lines();
        let cursor = owner::cursor_place(term);
        let mut places = self.cmd.as_mut().map_or_else(Vec::new, |cmd| cmd.places());
        places.push(&mut self.recorded);
        let anchors: Vec<(usize, usize)> = places
            .iter()
            .map(|place| if place.row < rows { **place } else { cursor })
            .map(|place| owner::anchor(term, place))
            .collect();
        term.resize(size);
        for (place, anchor) in places.into_iter().zip(anchors) {
            *place = owner::anchored(term, anchor);
        }
    }

    /// Handles the start marker: what is on screen is the echo of the line.
    ///
    /// # Arguments
    /// * `term` - The terminal; the host clears its screen right after the marker.
    /// * `parser` - The parser.
    pub(super) fn cmd_started<T: EventListener>(
        &mut self,
        term: &mut Term<T>,
        parser: &mut Parser,
    ) {
        match self.phase {
            Phase::Starting => self.ready(term, parser),
            Phase::Running => self.end(None, term, parser),
            Phase::Idle => {}
        }
        flush_sync(term, parser);
        self.clear_rows(term);
        self.pending.clear();
        let command = self.submitted.take().unwrap_or_default();
        let clears = self.cmd.as_mut().is_some_and(|cmd| {
            cmd.candidate = None;
            cmd.owed = None;
            cmd.asked = None;
            cmd.blank = true;
            cmd.effects.clears_blocks
        });
        if clears {
            self.clear_blocks();
        }
        self.begin(BlockKind::Command, command);
        if let Some(running) = self.running.as_mut() {
            running.cleared = clears;
        }
    }

    /// Notes the folder and the row where cmd starts to print its prompt.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    /// * `term` - The terminal.
    pub(super) fn prompt_started<T>(&mut self, folder: String, term: &Term<T>) {
        self.cwd = folder;
        if let Some(cmd) = self.cmd.as_mut() {
            cmd.start = Some(Place {
                row: owner::cursor_place(term).row,
                column: 0,
            });
        }
    }

    /// Handles the end of cmd's prompt: the command may have ended, or a batch file is about to echo a line.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    pub(super) fn prompt_seen<T>(&mut self, term: &mut Term<T>) {
        let Some(cmd) = self.cmd.as_mut() else {
            return;
        };
        cmd.end = owner::cursor_place(term);
        let prompt = Prompt {
            alternate: is_alternate(term),
            start: cmd.start.unwrap_or(cmd.end),
            end: cmd.end,
            at: Instant::now(),
            question: None,
            text: false,
        };
        if self.submitted.is_some() || self.phase == Phase::Running {
            cmd.candidate = Some(prompt);
            return;
        }
        if self.phase == Phase::Starting {
            self.phase = Phase::Idle;
            term.grid_mut().update_history(UNBOUNDED_HISTORY);
        }
        let lines = self.unrecorded(prompt.start.row, term);
        self.pending.extend(lines);
        self.push_background();
        self.recorded = prompt.end;
        self.editing = true;
    }

    /// Handles the answer of the hidden line, which clears both screens.
    ///
    /// # Arguments
    /// * `code` - The value of `errorlevel`.
    /// * `term` - The terminal.
    /// * `parser` - The parser.
    pub(super) fn code_seen<T: EventListener>(
        &mut self,
        code: Option<i32>,
        term: &mut Term<T>,
        parser: &mut Parser,
    ) {
        flush_sync(term, parser);
        let Some(cmd) = self.cmd.as_mut() else {
            return;
        };
        cmd.asked = None;
        cmd.silent = false;
        let owed = cmd.owed.take();
        let end = cmd.candidate.take().or(owed);
        let (start, after) = (cmd.start.take(), cmd.end);
        if let Some(end) = end {
            self.end_at(end, code, term);
        } else if let Some(start) = start
            && self.recorded.row < start.row
        {
            let lines = self.unrecorded(start.row, term);
            self.pending.extend(lines);
            self.recorded = after;
        }
        let row = owner::cursor_place(term).row;
        let beside = self.unrecorded(row, term).into_iter();
        self.pending.extend(beside.map(without_hidden_line));
        self.push_background();
        reset_modes(self.owner, term);
        self.clear_rows(term);
        self.phase = Phase::Idle;
        self.editing = false;
    }

    /// Ends the block with the rows above a prompt, starting it first when cmd refused the line.
    ///
    /// # Arguments
    /// * `prompt` - The prompt.
    /// * `code` - The exit code, when known.
    /// * `term` - The terminal.
    fn end_at<T: EventListener>(&mut self, prompt: Prompt, code: Option<i32>, term: &mut Term<T>) {
        let (to, recorded) = if prompt.alternate {
            self.reset_in_place(term);
            let row = term.grid().history_size() + term.screen_lines();
            (row, Place { row, column: 0 })
        } else {
            (prompt.start.row, prompt.end)
        };
        let started = self.submitted.is_none();
        let mut lines = Vec::new();
        if let Some(command) = self.submitted.take() {
            lines = std::mem::take(&mut self.pending);
            self.begin(BlockKind::Command, command);
            self.ahead.clear();
        }
        lines.extend(self.unrecorded(to, term));
        if !started {
            frozen::join_cut_lines(&mut lines);
            lines.drain(..lines.len().min(1));
        }
        let shown = self
            .cmd
            .as_mut()
            .and_then(|cmd| cmd.shown_code(started, code));
        self.complete(shown, lines, prompt.at);
        self.recorded = recorded;
        self.phase = Phase::Idle;
        self.editing = false;
    }

    /// Leaves the alternate screen and turns off modes a killed program left on, with the cursor where it was.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    fn reset_in_place<T: EventListener>(&self, term: &mut Term<T>) {
        if is_alternate(term) {
            term.unset_private_mode(PrivateMode::Named(
                NamedPrivateMode::SwapScreenAndSetRestoreCursor,
            ));
        }
        let cursor = term.grid().cursor.point;
        reset_modes(self.owner, term);
        term.grid_mut().cursor.point = cursor;
    }
}

/// Takes the echo of the hidden line out of text that was printed around it.
///
/// # Arguments
/// * `line` - A line between cmd's prompt and the answer.
///
/// # Returns
/// The line as it was, or what is left of it in plain text.
fn without_hidden_line(line: FrozenLine) -> FrozenLine {
    if line.text().contains(CMD_EXIT_CODE_LINE) {
        let rest = line.text().replace(CMD_EXIT_CODE_LINE, "");
        FrozenLine::styled(rest.trim_end(), frozen::PLAIN)
    } else if line.text().trim_end() == &CMD_EXIT_CODE_LINE[1..] {
        FrozenLine::styled("", frozen::PLAIN)
    } else {
        line
    }
}

/// Tells whether a full-screen program is showing.
///
/// # Arguments
/// * `term` - The terminal.
///
/// # Returns
/// True on the alternate screen.
fn is_alternate<T>(term: &Term<T>) -> bool {
    term.mode().contains(TermMode::ALT_SCREEN)
}
