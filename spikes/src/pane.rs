use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Result, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::console::HostView;
use crate::host::{Pty, Spec};
use crate::screen::{Action, Block, Family, Phase, Screen};
use crate::settle::{Settling, Step};
use crate::shells::{self, Launch, Program, Request};

pub const LIMIT: Duration = Duration::from_secs(20);
const TICK: Duration = Duration::from_millis(5);
const LONGEST_HOLD: Duration = Duration::from_secs(1);
const STORM: Duration = Duration::from_secs(1);
const QUIET_KEYS: Duration = Duration::from_millis(100);
const LONGEST_QUIET_KEYS: Duration = Duration::from_millis(400);
const QUIET_PER_DELAY: u32 = 3;
const LONGEST_READ: Duration = Duration::from_secs(3);
const LONGEST_START: Duration = Duration::from_secs(10);
const START_GRACE: Duration = Duration::from_millis(300);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
static PANES: AtomicU32 = AtomicU32::new(0);

pub struct Start<'a> {
    pub host: Option<&'a Path>,
    pub program: Program,
    pub path: Option<&'a Path>,
    pub command: Option<&'a str>,
    pub folder: &'a Path,
    pub size: (u16, u16),
    pub before: &'a str,
    pub env: &'a [(String, String)],
    pub profile: bool,
    pub job: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repair {
    Nothing,
    InputWaits,
    BothWait,
}

struct Prober {
    child: Child,
    answers: Receiver<String>,
}

pub enum Event {
    Sent(Vec<u8>, Duration),
    Received(Vec<u8>),
    Resized((u16, u16), Duration),
    Nudged,
}

pub struct Pane {
    pub pty: Pty,
    pub screen: Screen,
    pub record: Vec<u8>,
    pub trace: Vec<(Instant, Event)>,
    pub mute: bool,
    pub answer_after: Duration,
    pub repair: Repair,
    pub storm: bool,
    pub cursor_questions: usize,
    pub size: (u16, u16),
    pub closed: bool,
    pub returned: Vec<u8>,
    pub prefix: bool,
    pub key: Vec<u8>,
    pub held: Vec<Duration>,
    run_file: PathBuf,
    prober: Option<Prober>,
    answers: VecDeque<(Instant, String)>,
    later: Option<((u16, u16), Instant)>,
    submitted: Instant,
    settling: Option<Settling>,
    resized: Instant,
    input: Vec<u8>,
    last_input: Instant,
    last_output: Instant,
    slowest_answer: Duration,
}

impl<'a> Start<'a> {
    /// Describes a pane with a standard size and nothing special.
    ///
    /// # Arguments
    /// * `host` - The bundled host's folder, or `None` for the inbox one.
    /// * `program` - The shell.
    /// * `folder` - The working folder.
    ///
    /// # Returns
    /// The description.
    pub fn new(host: Option<&'a Path>, program: Program, folder: &'a Path) -> Self {
        Self {
            host,
            program,
            path: None,
            command: None,
            folder,
            size: (100, 24),
            before: "",
            env: &[],
            profile: false,
            job: false,
        }
    }

    /// Starts the shell and waits for its first prompt.
    ///
    /// # Returns
    /// The pane, ready for a command.
    ///
    /// # Errors
    /// Returns the system error, or a message when no prompt comes.
    pub fn open(&self) -> Result<Pane> {
        let mut pane = self.launch()?;
        if pane.wait(LIMIT, |screen| screen.phase == Phase::Editing) {
            Ok(pane)
        } else {
            let shown = pane.screen.picture().rows.join("\n");
            Err(std::io::Error::other(format!(
                "no prompt from {:?}, it shows:\n{shown}",
                self.program
            )))
        }
    }

    /// Starts the shell without waiting for it.
    ///
    /// # Returns
    /// The pane.
    ///
    /// # Errors
    /// Returns the system error.
    pub fn launch(&self) -> Result<Pane> {
        let number = PANES.fetch_add(1, Ordering::Relaxed);
        let nonce = shells::nonce(number);
        let scripts = std::env::temp_dir().join(format!("rustle-check-{}", std::process::id()));
        std::fs::create_dir_all(&scripts)?;
        let run_file = scripts.join(format!("run-{number}"));
        let path = self
            .path
            .map_or_else(|| self.program.path(), Path::to_path_buf);
        let launch = match self.command {
            Some(command) => Launch {
                command_line: command.to_string(),
                env: Vec::new(),
            },
            None => shells::launch(&Request {
                program: self.program,
                path: &path,
                nonce: &nonce,
                scripts: &scripts,
                run_file: &run_file,
                before: self.before,
                profile: self.profile,
            })?,
        };
        let mut env = launch.env;
        env.extend_from_slice(self.env);
        let pty = Pty::start(
            self.host,
            &Spec {
                command_line: &launch.command_line,
                folder: self.folder,
                env: &env,
                size: self.size,
                job: self.job,
            },
        )?;
        Ok(Pane {
            pty,
            screen: Screen::new(self.program.shell(), &nonce, self.size),
            record: Vec::new(),
            trace: Vec::new(),
            mute: false,
            answer_after: Duration::ZERO,
            repair: Repair::BothWait,
            storm: false,
            cursor_questions: 0,
            size: self.size,
            closed: false,
            returned: Vec::new(),
            prefix: true,
            key: shells::POWERSHELL_KEY.to_vec(),
            held: Vec::new(),
            run_file,
            prober: None,
            answers: VecDeque::new(),
            later: None,
            submitted: Instant::now(),
            settling: None,
            resized: Instant::now(),
            input: Vec::new(),
            last_input: Instant::now(),
            last_output: Instant::now(),
            slowest_answer: Duration::ZERO,
        })
    }
}

impl Pane {
    /// Handles the next output, or lets time pass.
    ///
    /// # Arguments
    /// * `until` - When to give up.
    pub fn pump(&mut self, until: Instant) {
        let until = self
            .settling
            .as_ref()
            .map_or(until, |settling| settling.due().min(until));
        let left = until.saturating_duration_since(Instant::now());
        let waits = !self.answers.is_empty() || self.later.is_some();
        let wait = if self.screen.shell == Family::Cmd || waits {
            left.min(TICK)
        } else {
            left
        };
        match self.pty.output.recv_timeout(wait) {
            Ok((at, bytes)) => {
                let delay = self.last_input.max(self.last_output).elapsed();
                self.slowest_answer = self.slowest_answer.max(delay);
                self.last_output = Instant::now();
                self.record.extend_from_slice(&bytes);
                let replies = self.screen.feed(&bytes);
                self.trace.push((at, Event::Received(bytes)));
                for reply in replies {
                    let position = reply.starts_with("\x1b[") && reply.ends_with('R');
                    self.cursor_questions += usize::from(position);
                    if !position {
                        self.write(reply.as_bytes());
                    } else if !self.mute {
                        let due = Instant::now() + self.answer_after;
                        self.answers.push_back((due, reply));
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                self.closed = true;
                std::thread::sleep(left.min(TICK));
            }
        }
        while let Some((_, reply)) = self.answers.pop_front_if(|(due, _)| *due <= Instant::now()) {
            if self.storm && self.resized.elapsed() < STORM {
                self.nudge();
            }
            self.write(reply.as_bytes());
            self.screen.question_answered();
            if let Some(settling) = self.settling.as_mut() {
                settling.answered(Instant::now());
            }
        }
        match self.screen.tick(Instant::now()) {
            Some(Action::AskCode) => {
                self.returned.append(&mut self.screen.held);
                self.send(&shells::ask_code());
            }
            Some(Action::Release) => self.returned.append(&mut self.screen.held),
            None if !self.screen.held.is_empty() && !self.screen.holds_keys() => {
                let held = std::mem::take(&mut self.screen.held);
                self.screen.keys_sent(&held);
                self.send(&held);
            }
            None => {}
        }
        self.apply_size();
        self.settle();
    }

    /// Sends input to the shell, which waits until an MSYS2 program has taken a new size.
    ///
    /// # Arguments
    /// * `bytes` - The bytes.
    pub fn send(&mut self, bytes: &[u8]) {
        self.last_input = Instant::now();
        self.slowest_answer = Duration::ZERO;
        self.input.extend_from_slice(bytes);
        self.settle();
    }

    /// Nudges a program that may be stuck after a new size and lets the input go once it reads.
    fn settle(&mut self) {
        let now = Instant::now();
        match self.settling.as_mut().map(|settling| settling.step(now)) {
            Some(Step::Nudge) => self.nudge(),
            Some(Step::Finished) => self.settling = None,
            Some(Step::Wait) | None => {}
        }
        if self.settling.is_none() && !self.input.is_empty() {
            let input = std::mem::take(&mut self.input);
            self.last_input = now;
            self.slowest_answer = Duration::ZERO;
            self.write(&input);
        }
    }

    /// Adds a row and takes it away, which gives the program two events and no new size.
    fn nudge(&mut self) {
        let (columns, rows) = self.size;
        self.trace.push((Instant::now(), Event::Nudged));
        self.pty.resize((columns, rows + 1));
        self.pty.resize((columns, rows));
    }

    /// Writes bytes to the console host at once and notes how long the pipe took.
    ///
    /// # Arguments
    /// * `bytes` - The bytes.
    fn write(&mut self, bytes: &[u8]) {
        let begun = Instant::now();
        let _ = self.pty.write(bytes);
        let sent = Event::Sent(bytes.to_vec(), begun.elapsed());
        self.trace.push((begun, sent));
    }

    /// Handles output until a condition holds.
    ///
    /// # Arguments
    /// * `limit` - The longest wait.
    /// * `holds` - The condition.
    ///
    /// # Returns
    /// False when time ran out or the shell closed.
    pub fn wait(&mut self, limit: Duration, holds: impl Fn(&Screen) -> bool) -> bool {
        let until = Instant::now() + limit;
        while !holds(&self.screen) {
            if Instant::now() >= until || self.closed {
                return false;
            }
            self.pump(until);
        }
        true
    }

    /// Handles output for an exact time without sleeping, because a sleep ends with the system's clock tick.
    ///
    /// # Arguments
    /// * `time` - How long.
    pub fn spin(&mut self, time: Duration) {
        let until = Instant::now() + time;
        while Instant::now() < until {
            self.pump(Instant::now());
        }
    }

    /// Handles output for a time, whatever comes.
    ///
    /// # Arguments
    /// * `time` - How long.
    pub fn idle(&mut self, time: Duration) {
        self.wait(time, |_| false);
    }

    /// Sends a command from the editor.
    ///
    /// # Arguments
    /// * `text` - The command text.
    pub fn submit(&mut self, text: &str) {
        self.screen.submit(text);
        self.submitted = Instant::now();
        let keys = match self.screen.shell {
            Family::Cmd if !self.prefix => shells::cmd_line(text),
            shell => {
                let keys = shells::deliver(shell, text, &self.run_file).unwrap_or_default();
                if shell == Family::PowerShell {
                    self.key.clone()
                } else {
                    keys
                }
            }
        };
        self.send(&keys);
    }

    /// Finds how long the shell took to start the last submission.
    ///
    /// # Returns
    /// The time, or `None` when it did not start it.
    pub fn started_after(&self) -> Option<Duration> {
        let started = |(kind, at): &&(u8, Instant)| *kind == b'C' && *at >= self.submitted;
        let (_, at) = self.screen.markers.iter().rev().find(started)?;
        Some(*at - self.submitted)
    }

    /// Types keys the way the pane does while a program runs.
    ///
    /// # Arguments
    /// * `bytes` - The keys; Ctrl+C is never held.
    pub fn press(&mut self, bytes: &[u8]) {
        if self.screen.holds_keys() && bytes != b"\x03" {
            self.screen.held.extend_from_slice(bytes);
        } else {
            self.screen.keys_sent(bytes);
            self.send(bytes);
        }
    }

    /// Runs a command and waits for the next prompt.
    ///
    /// # Arguments
    /// * `text` - The command text.
    ///
    /// # Returns
    /// The blocks it produced, or what was on screen when no prompt came.
    pub fn run(&mut self, text: &str) -> std::result::Result<Vec<Block>, String> {
        self.run_for(text, LIMIT)
    }

    /// Runs a command that may take long.
    ///
    /// # Arguments
    /// * `text` - The command text.
    /// * `limit` - The longest wait.
    ///
    /// # Returns
    /// The blocks it produced, or what was on screen when no prompt came.
    pub fn run_for(
        &mut self,
        text: &str,
        limit: Duration,
    ) -> std::result::Result<Vec<Block>, String> {
        let before = self.screen.blocks.len();
        self.submit(text);
        self.finish(before, limit)
    }

    /// Waits for the prompt after a submission.
    ///
    /// # Arguments
    /// * `before` - How many blocks there were.
    /// * `limit` - The longest wait.
    ///
    /// # Returns
    /// The new blocks, or what was on screen when no prompt came.
    pub fn finish(
        &mut self,
        before: usize,
        limit: Duration,
    ) -> std::result::Result<Vec<Block>, String> {
        if !self.wait(limit, |screen| screen.phase == Phase::Editing) {
            let phase = self.screen.phase;
            let rows = self.screen.picture().rows;
            let shown: Vec<&String> = rows.iter().filter(|row| !row.is_empty()).collect();
            return Err(format!("no prompt, {phase:?}, screen {shown:?}"));
        }
        let start = before.min(self.screen.blocks.len());
        Ok(self.screen.blocks[start..].to_vec())
    }

    /// Asks for another size, which waits while the shell may have input it has not read.
    ///
    /// # Arguments
    /// * `size` - Columns and rows.
    pub fn resize(&mut self, size: (u16, u16)) {
        let asked = self.later.map_or_else(Instant::now, |(_, asked)| asked);
        self.later = Some((size, asked));
        self.apply_size();
    }

    /// Tells whether a size still waits or the shell is still taking the last one.
    ///
    /// # Returns
    /// True until input goes to the shell at once again.
    pub fn resizing(&self) -> bool {
        self.later.is_some() || self.settling.is_some()
    }

    /// Tells whether a new size must wait, because an MSYS2 program may throw away what it has not read when one comes.
    ///
    /// # Arguments
    /// * `asked` - When the size was asked for, which bounds the wait for keys of Git Bash.
    ///
    /// # Returns
    /// True until typed keys were answered, and for Git Bash also from a submission until the shell starts or has read it.
    fn holds_size(&self, asked: Instant) -> bool {
        let silence = self.last_input.max(self.last_output).elapsed();
        let typed = self.last_input.elapsed();
        let unread = match self.screen.shell {
            Family::PowerShell => typed < LONGEST_HOLD && silence < QUIET_KEYS,
            Family::Bash => {
                let last = |kinds: &[u8]| {
                    let mut markers = self.screen.markers.iter().rev();
                    let marker = markers.find(|(kind, _)| kinds.contains(kind));
                    marker.map(|(_, at)| *at)
                };
                let on_its_way = self.screen.phase == Phase::Submitted
                    && match last(b"A").filter(|taken| *taken >= self.submitted) {
                        Some(taken) => taken.elapsed() < START_GRACE,
                        None => self.submitted.elapsed() < LONGEST_START,
                    };
                let all_read = last(b"AC").is_some_and(|at| at > self.last_input);
                let pause = self.slowest_answer * QUIET_PER_DELAY;
                let reads = if self.last_output > self.last_input {
                    typed < LONGEST_READ && silence < pause.clamp(QUIET_KEYS, LONGEST_QUIET_KEYS)
                } else {
                    typed < LONGEST_HOLD
                };
                let unread = !self.input.is_empty() || reads && !all_read;
                self.repair == Repair::BothWait
                    && (on_its_way || unread && asked.elapsed() < LONGEST_READ)
            }
            Family::Cmd => false,
        };
        self.repair != Repair::Nothing && (unread || self.screen.holds_keys())
    }

    /// Changes the size on both sides, Rustle's first, once nothing is on its way.
    fn apply_size(&mut self) {
        let Some((size, asked)) = self.later else {
            return;
        };
        if self.holds_size(asked) {
            return;
        }
        self.later = None;
        self.held.push(asked.elapsed());
        self.size = size;
        self.screen.resize(size);
        let begun = Instant::now();
        self.resized = begun;
        self.pty.resize(size);
        let resized = Event::Resized(size, begun.elapsed());
        self.trace.push((begun, resized));
        if self.repair != Repair::Nothing && self.screen.shell == Family::Bash {
            self.settling = Some(Settling::new(begun));
        }
    }

    /// Reads the console host's own idea of the screen from outside.
    ///
    /// # Arguments
    /// * `mute` - True to leave the host's cursor question unanswered, so it shows its own cursor.
    ///
    /// # Returns
    /// The host's view, or `None` when it cannot be read.
    pub fn host_view(&mut self, mute: bool) -> Option<HostView> {
        self.mute = mute;
        let answer = self.ask_watcher(b"look\n");
        self.mute = false;
        HostView::decode(&answer?)
    }

    /// Lists the programs that run in the console beside the shell.
    ///
    /// # Returns
    /// Their process ids, none when they cannot be read.
    pub fn programs(&mut self) -> Vec<u32> {
        let answer = self.ask_watcher(b"programs\n").unwrap_or_default();
        let watcher = self.prober.as_ref().map(|prober| prober.child.id());
        answer
            .lines()
            .filter_map(|line| line.parse().ok())
            .filter(|id| *id != self.pty.pid && Some(*id) != watcher)
            .collect()
    }

    /// Reads what waits in the console's input, without taking it.
    ///
    /// # Returns
    /// The characters and other events in order, or nothing when it cannot be read.
    pub fn waiting_input(&mut self) -> String {
        self.ask_watcher(b"input\n").unwrap_or_default()
    }

    /// Asks the process that watches the console from outside, starting it when needed.
    ///
    /// # Arguments
    /// * `request` - One line.
    ///
    /// # Returns
    /// The answer, or `None` when none comes.
    fn ask_watcher(&mut self, request: &[u8]) -> Option<String> {
        if self.prober.is_none() {
            self.prober = Prober::start(self.pty.pid).ok();
        }
        let mut answer = None;
        if let Some(prober) = self.prober.as_mut()
            && let Some(requests) = prober.child.stdin.as_mut()
            && requests.write_all(request).is_ok()
        {
            let until = Instant::now() + LIMIT;
            while answer.is_none() && Instant::now() < until {
                self.pump(Instant::now() + TICK);
                answer = self
                    .prober
                    .as_ref()
                    .and_then(|prober| prober.answers.try_recv().ok());
            }
        }
        answer
    }

    /// Compares both screens now, at rest.
    ///
    /// # Arguments
    /// * `mute` - True to compare the host's own cursor.
    ///
    /// # Returns
    /// `None` when they are equal, else both.
    pub fn difference(&mut self, mute: bool) -> Option<String> {
        let Some(view) = self.host_view(mute) else {
            return Some("the host's screen could not be read".to_string());
        };
        let own = self.screen.picture();
        (own != view.picture).then(|| describe(&own, &view))
    }
}

impl Drop for Pane {
    /// Ends the watcher before the console closes.
    fn drop(&mut self) {
        if let Some(prober) = self.prober.as_mut() {
            let _ = prober.child.kill();
            let _ = prober.child.wait();
        }
    }
}

impl Prober {
    /// Starts the process that reads a pane's console from outside.
    ///
    /// # Arguments
    /// * `pid` - A process of the pane.
    ///
    /// # Returns
    /// The watcher, attached.
    ///
    /// # Errors
    /// Returns the system error.
    fn start(pid: u32) -> Result<Self> {
        let mut child = Command::new(std::env::current_exe()?)
            .args(["watch", &pid.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        let output = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("no output pipe"))?;
        let (sender, answers) = mpsc::channel();
        let (ready, attached) = mpsc::channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if line == "ready" {
                    let _ = ready.send(());
                    continue;
                }
                text.push_str(&line);
                text.push('\n');
                if line == "end" && sender.send(std::mem::take(&mut text)).is_err() {
                    break;
                }
            }
        });
        attached
            .recv_timeout(LIMIT)
            .map_err(std::io::Error::other)?;
        Ok(Self { child, answers })
    }
}

/// Puts two different screens side by side.
///
/// # Arguments
/// * `own` - Rustle's screen.
/// * `view` - The host's.
///
/// # Returns
/// The cursors and the rows that differ.
pub fn describe(own: &crate::screen::Picture, view: &HostView) -> String {
    let rows: Vec<String> = (0..own.rows.len().max(view.picture.rows.len()))
        .filter(|row| own.rows.get(*row) != view.picture.rows.get(*row))
        .take(4)
        .map(|row| {
            format!(
                "row {row}: {:?} against {:?}",
                own.rows.get(row),
                view.picture.rows.get(row)
            )
        })
        .collect();
    format!(
        "cursor {:?} against {:?}; {}",
        own.cursor,
        view.picture.cursor,
        rows.join("; ")
    )
}

/// Creates a folder with the files and the git history the checks use.
///
/// # Arguments
/// * `name` - The folder's name.
///
/// # Returns
/// Its path.
///
/// # Errors
/// Returns the file or git error.
pub fn fixture(name: &str) -> Result<PathBuf> {
    let folder = std::env::temp_dir()
        .join(format!("rustle-check-{}", std::process::id()))
        .join(name);
    std::fs::create_dir_all(folder.join("sub"))?;
    std::fs::write(folder.join("three.txt"), "one\r\ntwo\r\nthree\r\n")?;
    let git = |args: &[&str]| -> Result<()> {
        let output = Command::new("git")
            .args(["-c", "user.name=check", "-c", "user.email=check@localhost"])
            .args(args)
            .current_dir(&folder)
            .output()?;
        if output.status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ))
        }
    };
    git(&["init", "--quiet"])?;
    for number in 1..=3 {
        git(&[
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            &format!("commit {number}"),
        ])?;
    }
    Ok(folder)
}
