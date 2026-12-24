use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rustle_pty::{PtySize, Purpose, SpawnSpec};
use rustle_shell::{LaunchRequest, ask_exit_code, cmd_submissions, expand_first_word, launch};
use rustle_term::{Block, CmdEffects, Phase, Terminal};

use crate::console_host::bring_console_host;
use crate::pane::{Console, LIMIT, NONCE, describe, grid, texts};

pub const LONG_BATCH_LINES: usize = 190;
const TICK: Duration = Duration::from_millis(1);
const BATCHES: [(&str, &str); 7] = [
    (
        "quiet.bat",
        "@echo off\r\necho quiet one\r\necho quiet two\r\n",
    ),
    ("loud.bat", "echo loud one\r\nset L=1\r\necho loud two\r\n"),
    ("errors.bat", "@echo off\r\necho failing\r\nexit /b 7\r\n"),
    (
        "waits.bat",
        "echo step 1\r\nping -n 2 127.0.0.1 >nul\r\necho step 2\r\npause\r\nset /p NAME=Your name: \r\nping -n 2 127.0.0.1 >nul\r\necho hello %NAME%\r\n",
    ),
    ("late.bat", "@ping -n 2 127.0.0.1 >nul\r\n@echo late\r\n"),
    ("inner.cmd", "call loud.bat\r\ncall quiet.bat\r\n"),
    (
        "asks.bat",
        "@echo off\r\nset /p A=Question? \r\necho got %A%\r\n",
    ),
];
static FOLDERS: AtomicU32 = AtomicU32::new(0);

pub struct CmdStart<'a> {
    pub before: &'a str,
    pub env: &'a [(&'a str, &'a str)],
    pub folder: Option<PathBuf>,
    pub exit_codes: bool,
    pub size: (u16, u16),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub offset: usize,
    pub what: &'static str,
    pub text: String,
}

pub struct CmdPane {
    pub console: Arc<Console>,
    pub folder: PathBuf,
    pub hidden_lines: Arc<AtomicUsize>,
    pub steps: Arc<Mutex<Vec<Step>>>,
    over: Arc<AtomicBool>,
}

impl Default for CmdStart<'_> {
    fn default() -> Self {
        Self {
            before: "",
            env: &[],
            folder: None,
            exit_codes: true,
            size: (100, 24),
        }
    }
}

impl CmdStart<'_> {
    pub fn open(&self) -> CmdPane {
        let pane = self.launch();
        pane.wait("the first prompt", Terminal::editing);
        pane
    }

    pub fn launch(&self) -> CmdPane {
        bring_console_host();
        let folder = self.folder.clone().unwrap_or_else(fresh_folder);
        fill(&folder);
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let program = system.join(r"System32\cmd.exe");
        let launch = launch(LaunchRequest {
            program: &program,
            args: &["/d".to_string()],
            integration_dir: &folder,
            nonce: NONCE,
            inherited_zdotdir: None,
            aliases: None,
            run_file: None,
        });
        let mut args = launch.args;
        if !self.before.is_empty() {
            let ready = args.pop().unwrap();
            args.push(format!("{}&{ready}", self.before));
        }
        let mut env = launch.env;
        env.extend(
            self.env
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string())),
        );
        let (cols, rows) = self.size;
        let spec = SpawnSpec {
            purpose: Purpose::Pane,
            program,
            argv0: None,
            args,
            cwd: folder.clone(),
            env,
            env_remove: Vec::new(),
            clear_env: false,
            size: PtySize {
                cols,
                rows,
                cell_width: 8,
                cell_height: 16,
            },
        };
        let exit_codes = self.exit_codes;
        let console = Arc::new(Console::open(spec, |terminal| {
            terminal.start_cmd_blocks(NONCE, exit_codes);
        }));
        let over = Arc::new(AtomicBool::new(false));
        let hidden_lines = Arc::new(AtomicUsize::new(0));
        let steps = Arc::new(Mutex::new(Vec::new()));
        let pane = CmdPane {
            console,
            folder,
            hidden_lines,
            steps,
            over,
        };
        thread::spawn(pane.settling());
        pane
    }
}

impl Drop for CmdPane {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
    }
}

impl CmdPane {
    fn settling(&self) -> impl FnOnce() + Send + 'static {
        let (console, over) = (Arc::clone(&self.console), Arc::clone(&self.over));
        let hidden_lines = Arc::clone(&self.hidden_lines);
        let steps = Arc::clone(&self.steps);
        move || {
            while !over.load(Ordering::Relaxed) {
                let mut terminal = console.terminal.lock();
                let edited = terminal.editing();
                if terminal.settle(Instant::now()) {
                    hidden_lines.fetch_add(1, Ordering::Relaxed);
                    note(&steps, &console, "ask", "");
                    console.handle.write(ask_exit_code());
                } else if !edited && terminal.editing() {
                    note(&steps, &console, "release", "");
                }
                drop(terminal);
                thread::sleep(TICK);
            }
        }
    }

    fn note(&self, what: &'static str, text: &str) {
        note(&self.steps, &self.console, what, text);
    }

    pub fn holds(&self, limit: Duration, done: impl Fn(&Terminal) -> bool) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            if done(&self.console.terminal.lock()) {
                return true;
            }
            if Instant::now() > deadline {
                return false;
            }
            thread::sleep(TICK);
        }
    }

    pub fn wait(&self, what: &str, done: impl Fn(&Terminal) -> bool) {
        assert!(
            self.holds(LIMIT, done),
            "{what} did not come, there is {}",
            self.shown()
        );
    }

    pub fn wait_text(&self, text: &str) {
        self.wait(&format!("{text:?}"), |terminal| shows(terminal, text));
    }

    pub fn shown(&self) -> String {
        let terminal = self.console.terminal.lock();
        let blocks: Vec<String> = terminal
            .blocks()
            .iter()
            .rev()
            .take(4)
            .map(describe)
            .collect();
        format!(
            "{:?} {:?} blocks {blocks:#?}",
            terminal.phase(),
            terminal.live_lines()
        )
    }

    pub fn press(&self, keys: &[u8]) -> bool {
        if keys != b"\x03" {
            self.wait("a settled prompt", |terminal| {
                let taken = terminal.editing() || terminal.phase() == Some(Phase::Running);
                taken && !terminal.holds_keys()
            });
        }
        let mut terminal = self.console.terminal.lock();
        let for_program = !terminal.editing();
        if for_program {
            self.note("keys", &String::from_utf8_lossy(keys));
            terminal.keys_sent(keys);
            self.console.handle.write(keys.to_vec());
        }
        for_program
    }

    pub fn submit(&self, text: &str) {
        self.submit_with(text, &[]);
    }

    pub fn submit_with(&self, text: &str, macros: &[(String, String)]) {
        for submission in cmd_submissions(text, |line| expand_first_word(line, macros))
            .expect("a line cmd accepts")
        {
            self.wait("a prompt", Terminal::editing);
            let effects = CmdEffects {
                clears_blocks: submission.clears_blocks,
                keeps_code: submission.keeps_code,
                types_ahead: submission.types_ahead,
            };
            let mut terminal = self.console.terminal.lock();
            self.note("submit", &submission.text);
            assert!(terminal.submit_to_cmd(&submission.text, effects));
            self.console.handle.write(submission.keys);
        }
    }

    pub fn count(&self) -> usize {
        self.console.terminal.lock().blocks().len()
    }

    pub fn finish(&self, before: usize) -> Vec<Block> {
        self.wait("the end of the command", Terminal::editing);
        let terminal = self.console.terminal.lock();
        let before = before.min(terminal.blocks().len());
        terminal.blocks()[before..].to_vec()
    }

    pub fn run(&self, text: &str) -> Vec<Block> {
        let before = self.count();
        self.submit(text);
        self.finish(before)
    }

    pub fn run_one(&self, text: &str) -> Block {
        let blocks = self.run(text);
        assert_eq!(blocks.len(), 1, "{text:?} gave {}", self.shown());
        assert_eq!(blocks[0].info.command, text);
        blocks[0].clone()
    }

    pub fn gives(&self, text: &str, lines: &[&str], exit: Option<i32>) {
        let block = self.run_one(text);
        assert_eq!(texts(&block), lines, "{text:?}");
        assert_eq!(block.info.exit, exit, "{text:?}");
    }

    pub fn resize(&self, size: (u16, u16)) {
        self.wait("a settled prompt", |terminal| !terminal.holds_keys());
        self.console.terminal.lock().resize(grid(size));
        self.console
            .handle
            .resize(PtySize {
                cols: size.0,
                rows: size.1,
                cell_width: 8,
                cell_height: 16,
            })
            .unwrap();
    }

    pub fn running(&self) {
        self.wait("the start of the command", |terminal| {
            terminal.phase() == Some(Phase::Running)
        });
    }
}

fn note(steps: &Mutex<Vec<Step>>, console: &Console, what: &'static str, text: &str) {
    let offset = console.reads.lock().unwrap().iter().map(Vec::len).sum();
    steps.lock().unwrap().push(Step {
        offset,
        what,
        text: text.to_string(),
    });
}

pub fn shows(terminal: &Terminal, text: &str) -> bool {
    terminal.live_lines().iter().any(|line| line.contains(text))
}

pub fn fresh_folder() -> PathBuf {
    let number = FOLDERS.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("rustle-cmd-{}-{number}", std::process::id()))
}

fn fill(folder: &Path) {
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::write(folder.join("three.txt"), "one\r\ntwo\r\nthree\r\n").unwrap();
    for (name, text) in BATCHES {
        std::fs::write(folder.join(name), text).unwrap();
    }
    let long: String = (1..=LONG_BATCH_LINES)
        .map(|line| format!("echo {line}\r\n"))
        .collect();
    std::fs::write(folder.join("long.bat"), long).unwrap();
}
