use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustle_alias::expand_alias;
use rustle_jobs::{
    Effect, Event, Outcome, Policy, ResolvedStep, Run, Signal, State, StepRecord, StepResult,
    StepShell, StepState,
};
use rustle_pty::{ProcessTree, PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec};
use rustle_term::{Block, GridSize, Palette, SharedTerminal, Terminal};

use super::step::step_command;
use crate::platform::SCREEN_OWNER;
use crate::terminal::{LONGEST_RESIZE_WAIT, RESIZE_INTERVAL};

const HISTORY_LINES: usize = 10_000;
const ZSH_SCRIPT: &str = "__c=$RUSTLE_JOB_COMMAND; __a=$RUSTLE_JOB_ALIASES; unset RUSTLE_JOB_COMMAND RUSTLE_JOB_ALIASES; [ -f \"$__a\" ] && . \"$__a\" 2>/dev/null; eval \"$__c\"";
const BASH_PREFIX: &str = "shopt -s expand_aliases; ";
const HANGUP_RETRIES: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
];
pub const DEFAULT_SIZE: GridSize = GridSize {
    columns: 120,
    rows: 32,
    cell_width: 8,
    cell_height: 16,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timings {
    pub grace: Duration,
    pub retry: Duration,
    pub drain: Duration,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            grace: Duration::from_secs(5),
            retry: Duration::from_secs(1),
            drain: Duration::from_millis(300),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RunSpec {
    pub steps: Vec<ResolvedStep>,
    pub kind: Option<StepShell>,
    pub shell: PathBuf,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub aliases: PathBuf,
    pub first_words: Vec<(String, String)>,
    pub notice: Option<String>,
    pub size: GridSize,
    pub palette: Palette,
    pub timings: Timings,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RunNotice {
    Output,
    Changed(State),
    Step {
        record: StepRecord,
        block: Option<Block>,
    },
    Finished(Outcome),
}

pub type RunObserver = Box<dyn FnMut(RunNotice) + Send>;

enum Input {
    Output {
        generation: u64,
        bytes: Vec<u8>,
        arrived: Instant,
    },
    Closed {
        generation: u64,
    },
    Exited {
        generation: u64,
        code: i32,
    },
    Control(Event),
    Write(Vec<u8>),
    Resize(GridSize),
}

#[derive(Clone)]
pub struct RunHandle {
    sender: Sender<Input>,
    terminal: SharedTerminal,
    program: PathBuf,
}

struct Attempt {
    step: usize,
    attempt: u8,
    started_ms: i64,
    clock: Instant,
    ended: Option<Instant>,
    code: Option<i32>,
    closed: bool,
}

struct Runner {
    spec: RunSpec,
    machine: Run,
    terminal: SharedTerminal,
    sender: Sender<Input>,
    observer: RunObserver,
    pty: Option<PtyHandle>,
    generation: u64,
    current: Option<Attempt>,
    block: Option<Block>,
    grace: Option<Instant>,
    retry: Option<Instant>,
    drain: Option<Instant>,
    size_asked: Option<Instant>,
    size_at: Option<Instant>,
    noticed: bool,
    last_state: Option<State>,
    finished: bool,
}

/// Converts a grid size to a PTY window size.
///
/// # Arguments
/// * `size` - The grid size.
///
/// # Returns
/// The same dimensions.
fn pty_size(size: GridSize) -> PtySize {
    PtySize {
        cols: size.columns,
        rows: size.rows,
        cell_width: size.cell_width,
        cell_height: size.cell_height,
    }
}

/// Returns the wall clock in Unix milliseconds.
///
/// # Returns
/// Milliseconds since 1970, 0 when the clock is before it.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Builds the fixed script that sources Rustle's aliases and runs the step command from the environment.
///
/// # Arguments
/// * `shell` - The step shell.
///
/// # Returns
/// The `-c` argument.
pub fn step_script(shell: &std::path::Path) -> String {
    let bash = shell
        .file_stem()
        .is_some_and(|name| name.to_string_lossy() == "bash");
    if bash {
        format!("{BASH_PREFIX}{ZSH_SCRIPT}")
    } else {
        ZSH_SCRIPT.to_string()
    }
}

/// Builds a step block's title.
///
/// # Arguments
/// * `steps` - The run's steps.
/// * `step` - The step index.
/// * `attempt` - The attempt, 0 for the first.
///
/// # Returns
/// `"<n>/<total> · <command>"`, plus `" · retry k/n"` on retries.
pub fn block_title(steps: &[ResolvedStep], step: usize, attempt: u8) -> String {
    let command = steps.get(step).map_or("", |step| step.command.as_str());
    let mut title = format!("{}/{} · {command}", step + 1, steps.len());
    if attempt > 0 {
        let retries = match steps.get(step).map(|step| step.policy) {
            Some(Policy::Retry(count)) => count,
            _ => attempt,
        };
        title.push_str(&format!(" · retry {attempt}/{retries}"));
    }
    title
}

/// Hangs up what a finished step left running, again a few times while processes remain.
///
/// # Arguments
/// * `tree` - The step's processes.
fn hang_up_leftovers(tree: ProcessTree) {
    tree.hang_up().ok();
    if !tree.alive() {
        return;
    }
    thread::Builder::new()
        .name("rustle-job-hangup".to_string())
        .spawn(move || {
            for pause in HANGUP_RETRIES {
                thread::sleep(pause);
                if !tree.alive() {
                    return;
                }
                tree.hang_up().ok();
            }
        })
        .ok();
}

/// Carries a machine signal to every process of a step.
///
/// # Arguments
/// * `tree` - The step's processes.
/// * `signal` - The machine's signal.
///
/// # Errors
/// Returns the OS error when the signal could not be sent.
fn send_signal(tree: &ProcessTree, signal: Signal) -> io::Result<()> {
    match signal {
        Signal::Suspend => tree.suspend(),
        Signal::Continue => tree.resume(),
        Signal::Terminate => tree.terminate(),
        Signal::Kill => tree.kill(),
    }
}

impl RunHandle {
    /// Starts a run on its own thread.
    ///
    /// # Arguments
    /// * `spec` - What to run and how.
    /// * `observer` - Called on the run thread for every change.
    ///
    /// # Returns
    /// The handle that controls the run.
    ///
    /// # Errors
    /// Returns the OS error when the thread cannot be created.
    pub fn start(spec: RunSpec, observer: RunObserver) -> io::Result<Self> {
        let terminal = Terminal::new(spec.size, spec.palette, HISTORY_LINES);
        let terminal = SharedTerminal::new(terminal.with_owner(SCREEN_OWNER));
        let (sender, receiver) = mpsc::channel();
        let runner_terminal = terminal.clone();
        let runner_sender = sender.clone();
        let program = spec.shell.clone();
        thread::Builder::new()
            .name("rustle-job-run".to_string())
            .spawn(move || {
                let policies = spec.steps.iter().map(|step| step.policy).collect();
                let (machine, effects) = Run::new(policies);
                let mut runner = Runner {
                    spec,
                    machine,
                    terminal: runner_terminal,
                    sender: runner_sender,
                    observer,
                    pty: None,
                    generation: 0,
                    current: None,
                    block: None,
                    grace: None,
                    retry: None,
                    drain: None,
                    size_asked: None,
                    size_at: None,
                    noticed: false,
                    last_state: None,
                    finished: false,
                };
                runner.apply(effects);
                runner.serve(&receiver);
            })?;
        Ok(Self {
            sender,
            terminal,
            program,
        })
    }

    /// Pauses the run.
    pub fn pause(&self) {
        self.sender.send(Input::Control(Event::Pause)).ok();
    }

    /// Resumes a paused run.
    pub fn resume(&self) {
        self.sender.send(Input::Control(Event::Resume)).ok();
    }

    /// Stops the run.
    pub fn stop(&self) {
        self.sender.send(Input::Control(Event::Stop)).ok();
    }

    /// Sends keyboard bytes to the running step.
    ///
    /// # Arguments
    /// * `bytes` - The bytes.
    pub fn write(&self, bytes: Vec<u8>) {
        self.sender.send(Input::Write(bytes)).ok();
    }

    /// Resizes the run's terminal and the running step's PTY.
    ///
    /// # Arguments
    /// * `size` - The new grid size.
    pub fn resize(&self, size: GridSize) {
        self.sender.send(Input::Resize(size)).ok();
    }

    /// Returns the run's terminal.
    ///
    /// # Returns
    /// A shared handle to it.
    pub fn terminal(&self) -> SharedTerminal {
        self.terminal.clone()
    }

    /// Returns the shell that runs the steps, whose path Windows gives a new console as its title.
    ///
    /// # Returns
    /// Its path.
    pub fn program(&self) -> &Path {
        &self.program
    }
}

impl Runner {
    /// Handles inputs and timers until the run finishes.
    ///
    /// # Arguments
    /// * `receiver` - Inputs from the PTY threads and the handle.
    fn serve(&mut self, receiver: &Receiver<Input>) {
        while !self.finished {
            let deadline = [self.drain, self.grace, self.retry, self.size_at]
                .into_iter()
                .flatten()
                .min();
            let input = match deadline {
                Some(deadline) => {
                    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    {
                        Ok(input) => Some(input),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                None => match receiver.recv() {
                    Ok(input) => Some(input),
                    Err(_) => return,
                },
            };
            match input {
                Some(input) => self.receive(input),
                None => self.expire(),
            }
        }
    }

    /// Handles one input.
    ///
    /// # Arguments
    /// * `input` - What arrived.
    fn receive(&mut self, input: Input) {
        match input {
            Input::Output {
                generation,
                bytes,
                arrived,
            } if generation == self.generation => {
                let replies = {
                    let mut terminal = self.terminal.lock();
                    terminal.feed_since(&bytes, arrived);
                    terminal.take_replies()
                };
                if let Some(pty) = &self.pty
                    && !replies.is_empty()
                {
                    pty.write(replies);
                }
                (self.observer)(RunNotice::Output);
            }
            Input::Closed { generation } if generation == self.generation => {
                if let Some(current) = self.current.as_mut() {
                    current.closed = true;
                }
                self.settle();
            }
            Input::Exited { generation, code } if generation == self.generation => {
                if let Some(current) = self.current.as_mut() {
                    current.code = Some(code);
                    current.ended = Some(Instant::now());
                }
                if !self.waits_for_tree() {
                    self.grace = None;
                }
                self.drain = Some(Instant::now() + self.spec.timings.drain);
                self.settle();
            }
            Input::Control(event) => {
                let effects = self.machine.handle(event);
                self.apply(effects);
            }
            Input::Write(bytes) => {
                if let Some(pty) = &self.pty {
                    pty.write(bytes);
                }
            }
            Input::Resize(size) => {
                self.spec.size = size;
                self.resize();
            }
            Input::Output { .. } | Input::Closed { .. } | Input::Exited { .. } => {}
        }
    }

    /// Gives the step the last size asked for, or looks again soon while Git Bash could lose what it has not read.
    fn resize(&mut self) {
        let now = Instant::now();
        let asked = *self.size_asked.get_or_insert(now);
        let unread = self.pty.as_ref().is_some_and(PtyHandle::unread);
        if unread && now < asked + LONGEST_RESIZE_WAIT {
            self.size_at = Some(now + RESIZE_INTERVAL);
            return;
        }
        (self.size_asked, self.size_at) = (None, None);
        let size = self.spec.size;
        self.terminal.lock().resize(size);
        if let Some(pty) = &self.pty {
            pty.resize(pty_size(size)).ok();
        }
        (self.observer)(RunNotice::Output);
    }

    /// Handles the timers whose deadline passed.
    fn expire(&mut self) {
        let now = Instant::now();
        if self.size_at.is_some_and(|at| at <= now) {
            self.resize();
        }
        if self.drain.is_some_and(|deadline| deadline <= now) {
            self.drain = self
                .waits_for_tree()
                .then_some(now + self.spec.timings.drain);
            if self.drain.is_none() {
                self.grace = None;
                self.end_attempt();
            }
        }
        if self.grace.is_some_and(|deadline| deadline <= now) {
            self.grace = None;
            let effects = self.machine.handle(Event::GraceElapsed);
            self.apply(effects);
        }
        if self.retry.is_some_and(|deadline| deadline <= now) {
            self.retry = None;
            let effects = self.machine.handle(Event::RetryDelayElapsed);
            self.apply(effects);
        }
    }

    /// Ends the attempt once its shell exited and its output reached end of file.
    fn settle(&mut self) {
        if self
            .current
            .as_ref()
            .is_some_and(|current| current.code.is_some() && current.closed)
            && !self.waits_for_tree()
        {
            self.drain = None;
            self.end_attempt();
        }
    }

    /// Tells whether a stopped step on Windows still has programs in its grace time, though its shell has ended.
    ///
    /// # Returns
    /// True until they end or the grace time does.
    fn waits_for_tree(&self) -> bool {
        self.spec.kind.is_some()
            && self.grace.is_some()
            && self.pty.as_ref().is_some_and(|pty| pty.tree().alive())
    }

    /// Freezes the attempt's block, closes its PTY and tells the machine how it ended.
    fn end_attempt(&mut self) {
        let Some(code) = self.current.as_ref().and_then(|current| current.code) else {
            return;
        };
        self.generation += 1;
        if let Some(pty) = self.pty.take() {
            hang_up_leftovers(pty.tree().clone());
        }
        self.block = {
            let mut terminal = self.terminal.lock();
            terminal.finish();
            terminal.process_exited(code);
            terminal.blocks().last().cloned()
        };
        (self.observer)(RunNotice::Output);
        let effects = self.machine.handle(Event::StepExited(code));
        self.apply(effects);
    }

    /// Carries out effects, including those that follow from spawning.
    ///
    /// # Arguments
    /// * `effects` - The machine's effects, in order.
    fn apply(&mut self, effects: Vec<Effect>) {
        let mut queue: VecDeque<Effect> = effects.into();
        while let Some(effect) = queue.pop_front() {
            match effect {
                Effect::Spawn { step, attempt } => {
                    let event = match self.spawn(step, attempt) {
                        Ok(()) => Event::Spawned,
                        Err(reason) => Event::SpawnFailed(reason),
                    };
                    queue.extend(self.machine.handle(event));
                }
                Effect::Signal(signal) => {
                    let reachable =
                        |pty: &&PtyHandle| self.spec.kind.is_some() || !pty.has_exited();
                    if let Some(pty) = self.pty.as_ref().filter(reachable) {
                        send_signal(pty.tree(), signal).ok();
                    }
                }
                Effect::ArmGrace => self.grace = Some(Instant::now() + self.spec.timings.grace),
                Effect::ArmRetryDelay => {
                    self.retry = Some(Instant::now() + self.spec.timings.retry);
                }
                Effect::RecordStep(result) => self.record(result),
                Effect::Finish(outcome) => {
                    self.finished = true;
                    self.grace = None;
                    self.retry = None;
                    self.notify_state();
                    (self.observer)(RunNotice::Finished(outcome));
                }
            }
        }
        if !self.finished {
            self.notify_state();
        }
    }

    /// Reports the machine's state when it changed.
    fn notify_state(&mut self) {
        let state = self.machine.state().clone();
        if self.last_state.as_ref() != Some(&state) {
            self.last_state = Some(state.clone());
            (self.observer)(RunNotice::Changed(state));
        }
    }

    /// Reports a recorded step with the block of the attempt it describes.
    ///
    /// # Arguments
    /// * `result` - The machine's record.
    fn record(&mut self, result: StepResult) {
        let ran = self
            .current
            .take_if(|current| current.step == result.step && current.attempt == result.attempt);
        let (block, started_ms, duration_ms) = match (result.state, ran) {
            (StepState::NotRun, _) | (_, None) => (None, None, None),
            (_, Some(current)) => (
                self.block.take(),
                Some(current.started_ms),
                current.ended.map(|ended| {
                    i64::try_from(ended.duration_since(current.clock).as_millis())
                        .unwrap_or(i64::MAX)
                }),
            ),
        };
        let command = self
            .spec
            .steps
            .get(result.step)
            .map(|step| step.command.clone())
            .unwrap_or_default();
        (self.observer)(RunNotice::Step {
            record: StepRecord {
                result,
                command,
                started_ms,
                duration_ms,
            },
            block,
        });
    }

    /// Starts a step attempt in a new block.
    ///
    /// # Arguments
    /// * `step` - The step.
    /// * `attempt` - The attempt.
    ///
    /// # Errors
    /// The reason the step could not start, also written into its block.
    fn spawn(&mut self, step: usize, attempt: u8) -> Result<(), String> {
        self.generation += 1;
        self.current = Some(Attempt {
            step,
            attempt,
            started_ms: now_ms(),
            clock: Instant::now(),
            ended: None,
            code: None,
            closed: false,
        });
        let title = block_title(&self.spec.steps, step, attempt);
        let cwd = self.spec.cwd.clone();
        {
            let mut terminal = self.terminal.lock();
            terminal.begin_process_block(&title, &cwd.to_string_lossy());
            if let Some(notice) = self.spec.notice.as_ref().filter(|_| !self.noticed) {
                terminal.note(notice);
            }
        }
        self.noticed = true;
        let result = self.start_pty(step);
        if let Err(reason) = &result {
            let mut terminal = self.terminal.lock();
            terminal.feed(format!("\x1b[31m{reason}\x1b[0m\r\n").as_bytes());
            terminal.finish();
            self.block = terminal.blocks().last().cloned();
        }
        (self.observer)(RunNotice::Output);
        result
    }

    /// Opens the step's PTY and starts its shell.
    ///
    /// # Arguments
    /// * `step` - The step.
    ///
    /// # Errors
    /// The missing folder or the spawn failure, as text.
    fn start_pty(&mut self, step: usize) -> Result<(), String> {
        let cwd = &self.spec.cwd;
        match fs::metadata(cwd) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(format!("{}: Not a directory", cwd.display())),
            Err(error) => return Err(format!("{}: {error}", cwd.display())),
        }
        let command = self
            .spec
            .steps
            .get(step)
            .map(|step| step.command.clone())
            .unwrap_or_default();
        let command = expand_alias(&command, &self.spec.first_words).unwrap_or(command);
        let started = step_command(
            self.spec.kind,
            &self.spec.shell,
            &command,
            &self.spec.aliases,
        );
        let mut env = self.spec.env.clone();
        env.push(("RUSTLE_JOB_STEP".to_string(), (step + 1).to_string()));
        env.extend(started.env);
        let spec = SpawnSpec {
            purpose: Purpose::JobStep,
            program: self.spec.shell.clone(),
            argv0: None,
            args: started.args,
            cwd: cwd.clone(),
            env,
            env_remove: Vec::new(),
            clear_env: true,
            size: pty_size(self.spec.size),
        };
        let generation = self.generation;
        let output = self.sender.clone();
        let closed = self.sender.clone();
        let exited = self.sender.clone();
        let callbacks = PtyCallbacks {
            output: Box::new(move |bytes, _| {
                output
                    .send(Input::Output {
                        generation,
                        bytes: bytes.to_vec(),
                        arrived: Instant::now(),
                    })
                    .ok();
            }),
            closed: Box::new(move || {
                closed.send(Input::Closed { generation }).ok();
            }),
            exited: Box::new(move |code| {
                exited.send(Input::Exited { generation, code }).ok();
            }),
        };
        let pty = PtyHandle::spawn(spec, callbacks)
            .map_err(|error| format!("{}: {error}", self.spec.shell.display()))?;
        self.pty = Some(pty);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod unix_tests;
    mod watch;
    #[cfg(windows)]
    mod windows_tests;

    use super::*;

    #[test]
    fn titles_number_steps_and_retries() {
        let steps = vec![
            ResolvedStep {
                command: "make".to_string(),
                policy: Policy::Retry(3),
            },
            ResolvedStep {
                command: "test".to_string(),
                policy: Policy::Stop,
            },
        ];
        assert_eq!(block_title(&steps, 0, 0), "1/2 · make");
        assert_eq!(block_title(&steps, 0, 2), "1/2 · make · retry 2/3");
        assert_eq!(block_title(&steps, 1, 0), "2/2 · test");
    }
}
