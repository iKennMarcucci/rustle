use std::path::Path;
use std::time::{Duration, Instant};

use gpui::Context;
use rustle_core::shell::{MarkerKind, ShellMarker};
use rustle_pty::PtyHandle;
use rustle_term::{GridSize, Phase, SharedTerminal, Terminal};

use super::{
    Channel, INTERRUPT, LONGEST_RESIZE_WAIT, PaneStatus, RESIZE_INTERVAL, ResizeState,
    TerminalPane, folder_of_disk,
};
use crate::platform::PLATFORM;
use crate::terminal::ahead::Typed;
use crate::terminal::blocks;
use crate::terminal::command::{CommandLine, START_GRACE};
use crate::terminal::early::EarlyKeys;
use crate::terminal::git_bash::is_git_bash;
use crate::terminal::keys::EditKey;
use crate::trace;

const SUSPEND: u8 = 0x1a;
const QUIT: u8 = 0x1c;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivered {
    Sent,
    NotYet,
    Refused,
}

pub trait Relay {
    type Cx<'a>;

    /// Returns the command line.
    ///
    /// # Returns
    /// The editor and what waits for the shell.
    fn command(&self) -> &CommandLine;

    /// Returns the command line to change it.
    ///
    /// # Returns
    /// The editor and what waits for the shell.
    fn command_mut(&mut self) -> &mut CommandLine;

    /// Returns the terminal the shell writes to.
    ///
    /// # Returns
    /// The terminal handle.
    fn terminal(&self) -> &SharedTerminal;

    /// Returns the terminal device of a local shell.
    ///
    /// # Returns
    /// The device, or `None` before the shell started and for programs elsewhere.
    fn pty(&self) -> Option<&PtyHandle>;

    /// Tells whether the program's runtime throws away the keys right behind one that sends a signal.
    ///
    /// # Returns
    /// True for the programs of Git Bash.
    fn flushes_at_signals(&self) -> bool {
        self.pty().is_some_and(PtyHandle::flushes_at_signals)
    }

    /// Returns the keys that wait until the shell can take them in order.
    ///
    /// # Returns
    /// The keys and the rule that lets them go.
    fn early(&mut self) -> &mut EarlyKeys;

    /// Writes bytes to the shell, or keeps them until it has started.
    ///
    /// # Arguments
    /// * `bytes` - The bytes.
    fn transmit(&mut self, bytes: Vec<u8>);

    /// Tells whether something takes the keys at all.
    ///
    /// # Returns
    /// False once the program ended.
    fn running(&self) -> bool;

    /// Returns the file that brings PowerShell and Git Bash their submissions.
    ///
    /// # Returns
    /// The path, or `None` for other shells.
    fn run_file(&self) -> Option<&Path>;

    /// Calls `send_waiting` after a while, for a prompt that is late.
    ///
    /// # Arguments
    /// * `wait` - How long the editor may wait for the prompt.
    /// * `cx` - The context.
    fn wait_for_prompt(&mut self, wait: Duration, cx: &mut Self::Cx<'_>);

    /// Does what only a window needs when the shell reports something.
    ///
    /// # Arguments
    /// * `marker` - What it reported, already followed.
    /// * `cx` - The context.
    fn reported(&mut self, marker: &ShellMarker, cx: &mut Self::Cx<'_>);

    /// Hands a submission to the shell's line editor.
    ///
    /// # Arguments
    /// * `text` - The sanitized text.
    /// * `cx` - The context.
    ///
    /// # Returns
    /// `NotYet` when the shell does not wait for it, `Refused` when it can never take it.
    fn deliver(&mut self, text: &str, cx: &mut Self::Cx<'_>) -> Delivered;

    /// Types text into the editor.
    ///
    /// # Arguments
    /// * `text` - The text.
    /// * `cx` - The context.
    fn type_text(&mut self, text: &str, cx: &mut Self::Cx<'_>);

    /// Presses an editing key in the editor.
    ///
    /// # Arguments
    /// * `key` - The action.
    /// * `cx` - The context.
    fn type_key(&mut self, key: EditKey, cx: &mut Self::Cx<'_>);

    /// Writes bytes to the shell while the terminal is locked, so that its question for unread keys comes after them.
    ///
    /// # Arguments
    /// * `bytes` - The bytes.
    /// * `terminal` - The locked terminal.
    /// * `cx` - The context.
    fn write(&mut self, bytes: Vec<u8>, terminal: &mut Terminal, cx: &mut Self::Cx<'_>);

    /// Returns the size the pane has and the one that waits.
    ///
    /// # Returns
    /// The sizes, to change them.
    fn sizes(&mut self) -> &mut ResizeState;

    /// Calls `request_resize` for the waiting size after a while.
    ///
    /// # Arguments
    /// * `wait` - How long it waits at least.
    /// * `cx` - The context.
    fn wait_to_resize(&mut self, wait: Duration, cx: &mut Self::Cx<'_>);

    /// Gives a size to the terminal grid and the program, without letting go of the grid in between.
    ///
    /// # Arguments
    /// * `size` - The new grid size.
    /// * `terminal` - The locked terminal, whose shell asks for nothing until both have the size.
    fn apply_size(&mut self, size: GridSize, terminal: &mut Terminal);

    /// Applies a grid size now, or later when sizes come quickly or the shell could lose what it has not read.
    ///
    /// # Arguments
    /// * `size` - The wanted grid size.
    /// * `cx` - The context.
    fn request_resize(&mut self, size: GridSize, cx: &mut Self::Cx<'_>) {
        let Some(asked) = self.sizes().ask(size) else {
            return;
        };
        let terminal = self.terminal().clone();
        let mut terminal = terminal.lock();
        let wait = if self.loses_input(asked, &terminal) {
            RESIZE_INTERVAL
        } else {
            self.sizes().pause()
        };
        if !wait.is_zero() {
            self.wait_to_resize(wait, cx);
        } else if !terminal.holds_keys() {
            self.apply_size(size, &mut terminal);
        }
    }

    /// Tells whether the shell could lose what it has not read yet if it got a new size now.
    ///
    /// # Arguments
    /// * `asked` - When a new size was asked for first.
    /// * `terminal` - The locked terminal.
    ///
    /// # Returns
    /// True while Git Bash reads a submission or an answer of Rustle and, for three seconds at most, other input.
    fn loses_input(&self, asked: Instant, terminal: &Terminal) -> bool {
        let Some(pty) = self.pty() else {
            return false;
        };
        let submits = self.command().on_its_way();
        is_git_bash(self.command().kind()) && (submits || terminal.reads_ahead())
            || asked.elapsed() < LONGEST_RESIZE_WAIT && (submits || pty.unread())
    }

    /// Tells whether the editor is on screen.
    ///
    /// # Arguments
    /// * `terminal` - The locked terminal.
    ///
    /// # Returns
    /// True while the shell is idle at its prompt, or about to be, and no submission is in flight.
    fn editor_visible(&self, terminal: &Terminal) -> bool {
        let command = self.command();
        if !self.running() || !command.kind().integrated() || command.awaiting() {
            return false;
        }
        match terminal.phase() {
            Some(Phase::Idle) => blocks::active(terminal) && command.at_prompt(terminal),
            Some(Phase::Starting) => {
                command.starting()
                    && !terminal.modes().alt_screen
                    && terminal.live_lines().is_empty()
            }
            Some(Phase::Running) => false,
            None => self.run_file().is_some() && command.starting(),
        }
    }

    /// Tells whether the editor takes the keys instead of the shell.
    ///
    /// # Returns
    /// True while the shell waits for a command and has given back what was typed before its prompt.
    fn editor_active(&self) -> bool {
        !self.command().sent_keys() && self.editor_visible(&self.terminal().lock())
    }

    /// Follows the shell's reports, runs the submission that waited for its prompt and types the keys that did.
    ///
    /// # Arguments
    /// * `markers` - What it reported since the last call, in order.
    /// * `cx` - The context.
    fn follow(&mut self, markers: &[ShellMarker], cx: &mut Self::Cx<'_>) {
        let mut ready = false;
        for marker in markers {
            match marker.kind {
                MarkerKind::Ready | MarkerKind::CommandEnd => {
                    self.command_mut().went_idle();
                    self.wait_for_prompt(self.command().grace(), cx);
                }
                MarkerKind::LineTaken => {
                    self.note_read();
                    self.command_mut().line_taken();
                    self.wait_for_prompt(START_GRACE, cx);
                }
                MarkerKind::CommandStart | MarkerKind::LateStart => {
                    self.note_read();
                    self.command_mut().command_started();
                    match self.command().interrupt_wait() {
                        Some(wait) => self.wait_for_prompt(wait, cx),
                        None => self.send_waiting(cx),
                    }
                }
                MarkerKind::ExitCode => {
                    self.command_mut().command_started();
                    self.command_mut().went_idle();
                    self.wait_for_prompt(self.command().grace(), cx);
                }
                MarkerKind::EditorReady => {
                    let waits = self.terminal().lock().editing();
                    if waits {
                        let mut unread = marker.payload.clone();
                        unread.extend(self.early().give_back());
                        self.command_mut().editor_ready();
                        self.command_mut().take_unread(&unread);
                    }
                    ready |= waits;
                }
                _ => {}
            }
            self.reported(marker, cx);
        }
        if ready {
            self.go_on(cx);
        }
        let terminal = self.terminal().clone();
        let reads = self.command_mut().reads_after_signal(&terminal.lock());
        if reads {
            self.send_waiting(cx);
        }
    }

    /// Notes that the shell has read everything when it reports about a submission that nothing followed yet.
    fn note_read(&self) {
        if self.command().on_its_way()
            && let Some(pty) = self.pty()
        {
            pty.all_read();
        }
    }

    /// Runs the submission that waited for its prompt and types the keys that did.
    ///
    /// # Arguments
    /// * `cx` - The context.
    fn go_on(&mut self, cx: &mut Self::Cx<'_>) {
        if let Some(text) = self.command_mut().take_queued() {
            match self.deliver(&text, cx) {
                Delivered::Sent => {}
                Delivered::NotYet => self.command_mut().queue(text),
                Delivered::Refused => self.command_mut().give_back(&text),
            }
        }
        self.type_waiting(cx);
    }

    /// Types the keys that waited into the editor, until one of them runs a command.
    ///
    /// # Arguments
    /// * `cx` - The context.
    fn type_waiting(&mut self, cx: &mut Self::Cx<'_>) {
        while self.editor_active()
            && let Some(typed) = self.command_mut().next_typed()
        {
            match typed {
                Typed::Text(text) => self.type_text(&text, cx),
                Typed::Key(key) => self.type_key(key, cx),
            }
        }
    }

    /// Writes what was typed before the shell could take it in order, unless it still cannot.
    ///
    /// # Arguments
    /// * `terminal` - The locked terminal.
    fn send_early(&mut self, terminal: &Terminal) {
        let starting = self.command().starting();
        let keys = self.early().take(terminal, starting);
        if !keys.is_empty() {
            self.transmit(keys);
        }
    }

    /// Looks at a shell that has shown nothing new for a while and may ask something.
    fn went_quiet(&mut self) {
        let terminal = self.terminal().clone();
        let terminal = terminal.lock();
        self.early().went_quiet(&terminal);
        self.send_early(&terminal);
    }

    /// Sends a submission to a shell at its prompt, which has loaded even if its report was not followed yet.
    ///
    /// # Arguments
    /// * `keys` - The keys of the submission.
    /// * `terminal` - The locked terminal.
    /// * `cx` - The context.
    fn send_submission(&mut self, keys: Vec<u8>, terminal: &mut Terminal, cx: &mut Self::Cx<'_>) {
        let mut bytes = self.early().give_back();
        bytes.extend(self.command_mut().submission(keys));
        self.write(bytes, terminal, cx);
        if let Some(grace) = self.command().reading_grace() {
            self.wait_for_prompt(grace, cx);
        }
    }

    /// Sends the keys that waited for a command to start, or for a prompt that is late.
    ///
    /// # Arguments
    /// * `cx` - The context.
    fn send_waiting(&mut self, cx: &mut Self::Cx<'_>) {
        let keys = self.command_mut().release();
        if keys.is_empty() {
            self.look_again(self.command().next_limit(), cx);
        } else {
            self.send_input(keys, cx);
        }
    }

    /// Looks at the keys that wait once more when the next limit of their wait is over, also after a timer that came early.
    ///
    /// # Arguments
    /// * `left` - The time until then, if anything waits by the clock.
    /// * `cx` - The context.
    fn look_again(&mut self, left: Option<Duration>, cx: &mut Self::Cx<'_>) {
        if let Some(wait) = left {
            self.wait_for_prompt(wait, cx);
        }
    }

    /// Sends bytes to the shell, or keeps them behind what it has not taken yet.
    ///
    /// # Arguments
    /// * `bytes` - The input bytes.
    /// * `cx` - The context.
    fn send_input(&mut self, bytes: Vec<u8>, cx: &mut Self::Cx<'_>) {
        if !self.running() || bytes.is_empty() {
            return;
        }
        let terminal = self.terminal().clone();
        let mut terminal = terminal.lock();
        let secret = self.pty().is_some_and(PtyHandle::hides_input);
        let ended = !secret && self.command().sent_secret();
        let length = bytes.len();
        let mut bytes = match self.command_mut().send_or_wait(bytes, secret, &terminal) {
            Ok(bytes) => bytes,
            Err(left) => {
                trace::frame(format_args!("hold {length}"));
                return self.look_again(left, cx);
            }
        };
        if ended && let Some(pty) = self.pty() {
            pty.drop_unread();
        }
        let flushed = self.flushed_from(&bytes, &terminal);
        let later = flushed.map(|at| bytes.split_off(at));
        self.write(bytes, &mut terminal, cx);
        if let Some(later) = later {
            self.command_mut().signalled(later, &terminal);
        }
        self.look_again(self.command().next_limit(), cx);
    }

    /// Finds the keys that a signal key before them would take along.
    ///
    /// # Arguments
    /// * `bytes` - The input bytes.
    /// * `terminal` - The locked terminal.
    ///
    /// # Returns
    /// Where they begin, only for a key of Git Bash that interrupts, suspends or quits, and not for a full-screen program, which reads its keys.
    fn flushed_from(&self, bytes: &[u8], terminal: &Terminal) -> Option<usize> {
        if !self.flushes_at_signals() || terminal.modes().alt_screen {
            return None;
        }
        let signal = |key: &u8| matches!(*key, INTERRUPT | SUSPEND | QUIT);
        bytes.iter().position(signal).map(|at| at + 1)
    }
}

impl Relay for TerminalPane {
    type Cx<'a> = Context<'a, Self>;

    fn command(&self) -> &CommandLine {
        &self.command
    }

    fn command_mut(&mut self) -> &mut CommandLine {
        &mut self.command
    }

    fn terminal(&self) -> &SharedTerminal {
        &self.terminal
    }

    fn pty(&self) -> Option<&PtyHandle> {
        match &self.channel {
            Some(Channel::Pty(pty)) => Some(pty),
            _ => None,
        }
    }

    fn early(&mut self) -> &mut EarlyKeys {
        &mut self.early
    }

    fn transmit(&mut self, bytes: Vec<u8>) {
        trace::frame(format_args!("send {}", bytes.len()));
        match &self.channel {
            Some(channel) => channel.write(bytes),
            None => self.early.push(bytes),
        }
    }

    fn running(&self) -> bool {
        self.status == PaneStatus::Running
    }

    fn run_file(&self) -> Option<&Path> {
        self.run_file.as_deref()
    }

    fn wait_for_prompt(&mut self, wait: Duration, cx: &mut Context<Self>) {
        self.arm_grace(wait, cx);
    }

    fn reported(&mut self, marker: &ShellMarker, cx: &mut Context<Self>) {
        trace::frame(format_args!(
            "mark {:?} {}",
            marker.kind,
            marker.payload.len()
        ));
        match marker.kind {
            MarkerKind::LineTaken | MarkerKind::CommandStart | MarkerKind::LateStart => {
                trace::frame("command");
            }
            MarkerKind::EditorReady => {
                trace::start("prompt");
                if let Some(text) = self.typed_later.take() {
                    self.replace_editor_text(&text, cx);
                }
            }
            MarkerKind::Metadata => self.learn(&marker.payload, cx),
            MarkerKind::State => {
                if let Some(folder) = folder_of_disk(PLATFORM, &marker.text()) {
                    self.start_cwd = Some(folder);
                }
            }
            MarkerKind::Refused => self.go_plain(cx),
            _ => {}
        }
    }

    fn sizes(&mut self) -> &mut ResizeState {
        &mut self.resize
    }

    fn wait_to_resize(&mut self, wait: Duration, cx: &mut Context<Self>) {
        self.resize.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.resize.timer = None;
                if !this.resize.frozen
                    && let Some(size) = this.resize.pending
                {
                    this.request_resize(size, cx);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn apply_size(&mut self, size: GridSize, terminal: &mut Terminal) {
        self.resize.apply(size, terminal, self.channel.as_ref());
    }

    fn deliver(&mut self, text: &str, cx: &mut Context<Self>) -> Delivered {
        self.deliver_submission(text, cx)
    }

    fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.editor_replace(None, text, cx);
    }

    fn type_key(&mut self, key: EditKey, cx: &mut Context<Self>) {
        self.apply(key, cx);
    }

    fn write(&mut self, bytes: Vec<u8>, terminal: &mut Terminal, cx: &mut Context<Self>) {
        self.send_now(bytes, terminal, cx);
    }
}
