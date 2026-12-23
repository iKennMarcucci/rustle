use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use rustle_pty::{PtyCallbacks, PtyHandle, PtySize, SpawnSpec};
use rustle_term::{GridSize, Palette, SharedTerminal, Terminal};

use crate::jobs::live::Notice;

const HISTORY_LINES: usize = 10_000;
const GRACE: Duration = Duration::from_secs(5);
const DRAIN: Duration = Duration::from_millis(300);
pub const FAILED_TO_START: i32 = -1;

pub type ExitHook = Box<dyn FnOnce(i32) + Send>;
pub type SpawnHook = Box<dyn FnOnce(&PtyHandle) + Send>;

pub struct Attempt {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    pub title: String,
    pub spawned: SpawnHook,
    pub ended: ExitHook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionNotice {
    Output,
    Started,
    Ended(i32),
}

pub type ConnectionObserver = Box<dyn FnMut(ConnectionNotice) + Send>;

impl Notice for ConnectionNotice {
    fn is_output(&self) -> bool {
        matches!(self, ConnectionNotice::Output)
    }
}

enum Input {
    Output { generation: u64, bytes: Vec<u8> },
    Closed { generation: u64 },
    Exited { generation: u64, code: i32 },
    Write(Vec<u8>),
    Resize(GridSize),
    Disconnect,
    Connect(Attempt),
    Fail { title: String, reason: String },
    Close,
}

#[derive(Clone)]
pub struct ConnectionHandle {
    sender: Sender<Input>,
    terminal: SharedTerminal,
}

struct Link {
    terminal: SharedTerminal,
    sender: Sender<Input>,
    observer: ConnectionObserver,
    size: GridSize,
    pty: Option<PtyHandle>,
    generation: u64,
    code: Option<i32>,
    closed: bool,
    ended: Option<ExitHook>,
    grace: Option<Instant>,
    drain: Option<Instant>,
    closing: bool,
    hung_up: bool,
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

impl ConnectionHandle {
    /// Starts a connection's thread, idle until an attempt is given.
    ///
    /// # Arguments
    /// * `size` - The terminal size.
    /// * `palette` - The terminal colors.
    /// * `observer` - Called on the connection thread for every change.
    ///
    /// # Returns
    /// The handle that controls the connection.
    ///
    /// # Errors
    /// Returns the OS error when the thread cannot be created.
    pub fn start(
        size: GridSize,
        palette: Palette,
        observer: ConnectionObserver,
    ) -> std::io::Result<Self> {
        let terminal = SharedTerminal::new(Terminal::new(size, palette, HISTORY_LINES));
        let (sender, receiver) = mpsc::channel();
        let link_terminal = terminal.clone();
        let link_sender = sender.clone();
        thread::Builder::new()
            .name("rustle-ssh".to_string())
            .spawn(move || {
                let mut link = Link {
                    terminal: link_terminal,
                    sender: link_sender,
                    observer,
                    size,
                    pty: None,
                    generation: 0,
                    code: None,
                    closed: false,
                    ended: None,
                    grace: None,
                    drain: None,
                    closing: false,
                    hung_up: false,
                };
                link.serve(&receiver);
            })?;
        Ok(Self { sender, terminal })
    }

    /// Sends keyboard bytes to ssh.
    ///
    /// # Arguments
    /// * `bytes` - The bytes.
    pub fn write(&self, bytes: Vec<u8>) {
        self.sender.send(Input::Write(bytes)).ok();
    }

    /// Resizes the terminal and ssh's PTY.
    ///
    /// # Arguments
    /// * `size` - The new grid size.
    pub fn resize(&self, size: GridSize) {
        self.sender.send(Input::Resize(size)).ok();
    }

    /// Hangs up ssh, then kills it if it is still there after the grace period.
    pub fn disconnect(&self) {
        self.sender.send(Input::Disconnect).ok();
    }

    /// Starts ssh in a new block under the blocks of the ended attempts.
    ///
    /// # Arguments
    /// * `attempt` - The ssh process to start.
    pub fn connect(&self, attempt: Attempt) {
        if let Err(mpsc::SendError(Input::Connect(attempt))) =
            self.sender.send(Input::Connect(attempt))
        {
            (attempt.ended)(FAILED_TO_START);
        }
    }

    /// Ends an attempt that could not be prepared, showing why in its own block.
    ///
    /// # Arguments
    /// * `title` - The block's title.
    /// * `reason` - Why ssh was not started.
    pub fn fail(&self, title: &str, reason: &str) {
        self.sender
            .send(Input::Fail {
                title: title.to_string(),
                reason: reason.to_string(),
            })
            .ok();
    }

    /// Freezes the running attempt's block now as a clean end, so it can be stored before its session goes.
    pub fn seal(&self) {
        let mut terminal = self.terminal.lock();
        terminal.finish();
        terminal.process_exited(0);
    }

    /// Ends the connection for good: hangs up a live ssh and stops the thread.
    pub fn close(&self) {
        self.sender.send(Input::Close).ok();
    }

    /// Returns the connection's terminal.
    ///
    /// # Returns
    /// A shared handle to it.
    pub fn terminal(&self) -> SharedTerminal {
        self.terminal.clone()
    }
}

impl Link {
    /// Handles inputs and timers until the connection is closed and ssh is gone.
    ///
    /// # Arguments
    /// * `receiver` - Inputs from the PTY threads and the handle.
    fn serve(&mut self, receiver: &Receiver<Input>) {
        while !(self.closing && self.pty.is_none()) {
            let deadline = [self.drain, self.grace].into_iter().flatten().min();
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
            Input::Output { generation, bytes } if generation == self.generation => {
                let replies = {
                    let mut terminal = self.terminal.lock();
                    terminal.feed(&bytes);
                    terminal.take_replies()
                };
                if let Some(pty) = &self.pty
                    && !replies.is_empty()
                {
                    pty.write(replies);
                }
                (self.observer)(ConnectionNotice::Output);
            }
            Input::Closed { generation } if generation == self.generation => {
                self.closed = true;
                self.settle();
            }
            Input::Exited { generation, code } if generation == self.generation => {
                self.code = Some(code);
                self.grace = None;
                self.drain = Some(Instant::now() + DRAIN);
                self.settle();
            }
            Input::Write(bytes) => {
                if let Some(pty) = &self.pty {
                    pty.write(bytes);
                }
            }
            Input::Resize(size) => {
                self.size = size;
                self.terminal.lock().resize(size);
                if let Some(pty) = &self.pty {
                    pty.resize(pty_size(size)).ok();
                }
                (self.observer)(ConnectionNotice::Output);
            }
            Input::Disconnect => self.hang_up(),
            Input::Connect(attempt) => {
                if self.pty.is_none() && !self.closing {
                    self.begin(attempt);
                } else {
                    (attempt.ended)(FAILED_TO_START);
                }
            }
            Input::Fail { title, reason } => {
                if self.pty.is_none() {
                    self.refuse(&title, &reason);
                }
            }
            Input::Close => {
                self.closing = true;
                self.hang_up();
            }
            Input::Output { .. } | Input::Closed { .. } | Input::Exited { .. } => {}
        }
    }

    /// Hangs up ssh and what it started and arms the kill; the attempt then ends as a clean disconnect.
    fn hang_up(&mut self) {
        if let Some(pty) = &self.pty
            && self.code.is_none()
        {
            self.hung_up = true;
            if !pty.has_exited() {
                pty.tree().hang_up().ok();
            }
            self.grace.get_or_insert(Instant::now() + GRACE);
        }
    }

    /// Handles the timers whose deadline passed.
    fn expire(&mut self) {
        let now = Instant::now();
        if self.drain.is_some_and(|deadline| deadline <= now) {
            self.drain = None;
            self.end_attempt();
        }
        if self.grace.is_some_and(|deadline| deadline <= now) {
            self.grace = None;
            if let Some(pty) = self.pty.as_ref().filter(|pty| !pty.has_exited()) {
                pty.tree().kill().ok();
            }
        }
    }

    /// Ends the attempt once ssh exited and its output reached end of file.
    fn settle(&mut self) {
        if self.code.is_some() && self.closed {
            self.drain = None;
            self.end_attempt();
        }
    }

    /// Freezes the attempt's block, closes its PTY and reports how ssh ended, as 0 after a hang-up asked here.
    fn end_attempt(&mut self) {
        let Some(code) = self.code else {
            return;
        };
        let code = if self.hung_up { 0 } else { code };
        self.generation += 1;
        self.grace = None;
        if let Some(pty) = self.pty.take() {
            pty.tree().hang_up().ok();
        }
        {
            let mut terminal = self.terminal.lock();
            terminal.finish();
            terminal.process_exited(code);
        }
        if let Some(ended) = self.ended.take() {
            ended(code);
        }
        (self.observer)(ConnectionNotice::Ended(code));
    }

    /// Starts an attempt in a new block.
    ///
    /// # Arguments
    /// * `attempt` - The ssh process to start.
    fn begin(&mut self, attempt: Attempt) {
        self.generation += 1;
        self.code = None;
        self.closed = false;
        self.hung_up = false;
        self.terminal
            .lock()
            .begin_process_block(&attempt.title, &attempt.cwd.to_string_lossy());
        let spec = SpawnSpec {
            program: attempt.program.clone(),
            argv0: None,
            args: attempt.args,
            cwd: attempt.cwd,
            env: attempt.env,
            env_remove: Vec::new(),
            clear_env: true,
            size: pty_size(self.size),
        };
        match PtyHandle::spawn(spec, self.callbacks()) {
            Ok(pty) => {
                (attempt.spawned)(&pty);
                self.ended = Some(attempt.ended);
                self.pty = Some(pty);
                (self.observer)(ConnectionNotice::Started);
            }
            Err(error) => {
                (attempt.ended)(FAILED_TO_START);
                self.close_block(&format!("{}: {error}", attempt.program.display()));
            }
        }
    }

    /// Shows why an attempt did not start, in a block of its own.
    ///
    /// # Arguments
    /// * `title` - The block's title.
    /// * `reason` - Why ssh was not started.
    fn refuse(&mut self, title: &str, reason: &str) {
        self.terminal.lock().begin_process_block(title, "");
        self.close_block(reason);
    }

    /// Writes a failure into the open block, freezes it and reports the attempt as not started.
    ///
    /// # Arguments
    /// * `reason` - The failure.
    fn close_block(&mut self, reason: &str) {
        {
            let mut terminal = self.terminal.lock();
            terminal.feed(format!("\x1b[31m{reason}\x1b[0m\r\n").as_bytes());
            terminal.finish();
            terminal.process_exited(FAILED_TO_START);
        }
        (self.observer)(ConnectionNotice::Ended(FAILED_TO_START));
    }

    /// Builds the PTY callbacks of the current attempt.
    ///
    /// # Returns
    /// Callbacks that forward output, end of file and the exit status to the thread.
    fn callbacks(&self) -> PtyCallbacks {
        let generation = self.generation;
        let output = self.sender.clone();
        let closed = self.sender.clone();
        let exited = self.sender.clone();
        PtyCallbacks {
            output: Box::new(move |bytes, _| {
                output
                    .send(Input::Output {
                        generation,
                        bytes: bytes.to_vec(),
                    })
                    .ok();
            }),
            closed: Box::new(move || {
                closed.send(Input::Closed { generation }).ok();
            }),
            exited: Box::new(move |code| {
                exited.send(Input::Exited { generation, code }).ok();
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::{Arc, Mutex};

    use rustle_core::color::Rgba;

    use super::*;

    const SIZE: GridSize = GridSize {
        columns: 80,
        rows: 24,
        cell_width: 8,
        cell_height: 16,
    };
    const WAIT: Duration = Duration::from_secs(10);

    fn attempt(script: &str, log: &Arc<Mutex<Vec<String>>>) -> Attempt {
        let spawned = Arc::clone(log);
        let ended = Arc::clone(log);
        Attempt {
            program: PathBuf::from("/bin/sh"),
            args: vec!["-c".to_string(), script.to_string()],
            env: vec![("PATH".to_string(), "/usr/bin:/bin".to_string())],
            cwd: PathBuf::from("/"),
            title: "test".to_string(),
            spawned: Box::new(move |pty| {
                assert!(pty.pid() > 0);
                spawned.lock().unwrap().push("spawned".to_string());
            }),
            ended: Box::new(move |code| ended.lock().unwrap().push(format!("ended {code}"))),
        }
    }

    fn start(first: Attempt) -> (ConnectionHandle, mpsc::Receiver<ConnectionNotice>) {
        let (handle, receiver) = idle();
        handle.connect(first);
        (handle, receiver)
    }

    fn idle() -> (ConnectionHandle, mpsc::Receiver<ConnectionNotice>) {
        let (sender, receiver) = mpsc::channel();
        let observer: ConnectionObserver = Box::new(move |notice| {
            if notice != ConnectionNotice::Output {
                sender.send(notice).ok();
            }
        });
        let palette = Palette {
            ansi: [Rgba::from_hex(0x808080); 16],
            foreground: Rgba::from_hex(0xE8EAED),
            background: Rgba::from_hex(0x0A0C0F),
            cursor: Rgba::from_hex(0x1597C1),
            link: Rgba::from_hex(0x3DB6E0),
        };
        let handle = ConnectionHandle::start(SIZE, palette, observer).unwrap();
        (handle, receiver)
    }

    fn ended(receiver: &mpsc::Receiver<ConnectionNotice>) -> i32 {
        loop {
            match receiver.recv_timeout(WAIT).expect("no notice") {
                ConnectionNotice::Ended(code) => return code,
                ConnectionNotice::Started | ConnectionNotice::Output => {}
            }
        }
    }

    #[test]
    fn an_attempt_reports_its_exit_and_a_reconnect_adds_a_block() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (handle, receiver) = start(attempt("echo first; exit 3", &log));
        assert_eq!(receiver.recv_timeout(WAIT), Ok(ConnectionNotice::Started));
        assert_eq!(ended(&receiver), 3);
        handle.connect(attempt("echo second", &log));
        assert_eq!(ended(&receiver), 0);
        let blocks = handle.terminal().lock().blocks().len();
        assert_eq!(blocks, 2);
        assert_eq!(
            *log.lock().unwrap(),
            ["spawned", "ended 3", "spawned", "ended 0"]
        );
        handle.close();
    }

    #[test]
    fn disconnect_hangs_up_and_a_reconnect_while_alive_is_refused() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (handle, receiver) = start(attempt("sleep 30", &log));
        assert_eq!(receiver.recv_timeout(WAIT), Ok(ConnectionNotice::Started));
        handle.connect(attempt("echo never", &log));
        handle.disconnect();
        assert_eq!(ended(&receiver), 0);
        assert_eq!(
            *log.lock().unwrap(),
            [
                "spawned".to_string(),
                format!("ended {FAILED_TO_START}"),
                "ended 0".to_string()
            ]
        );
        handle.close();
    }

    #[test]
    fn a_program_that_cannot_start_ends_the_attempt_with_its_reason() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut first = attempt("", &log);
        first.program = PathBuf::from("/nonexistent/ssh");
        let (handle, receiver) = start(first);
        assert_eq!(ended(&receiver), FAILED_TO_START);
        assert_eq!(*log.lock().unwrap(), [format!("ended {FAILED_TO_START}")]);
        let text: String = handle.terminal().lock().blocks()[0]
            .lines
            .iter()
            .map(|line| line.text().to_string())
            .collect();
        assert!(text.contains("/nonexistent/ssh"), "{text}");
        handle.close();
    }

    #[test]
    fn an_attempt_that_could_not_be_prepared_leaves_a_block_with_the_reason() {
        let (handle, receiver) = idle();
        handle.fail("Web · someone@10.0.0.5", "The jump host is missing");
        assert_eq!(ended(&receiver), FAILED_TO_START);
        let terminal = handle.terminal();
        let terminal = terminal.lock();
        let block = &terminal.blocks()[0];
        let text: String = block
            .lines
            .iter()
            .map(|line| line.text().to_string())
            .collect();
        assert!(text.contains("The jump host is missing"), "{text}");
        drop(terminal);
        handle.close();
    }
}
