use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::color::Rgba;
use rustle_core::shell::encode_hex;
use rustle_pty::{PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec};
use rustle_shell::{
    Delivery, GIT_BASH_RUN, INTEGRATION_FILES, LaunchRequest, ShellKind, deliver,
    deliver_to_git_bash, launch, run_file,
};
use rustle_term::{
    Block, GridSize, OutputFeed, Palette, Phase, ScreenOwner, SharedTerminal, Terminal,
};

use crate::console_host::bring_console_host;

pub const LIMIT: Duration = Duration::from_secs(40);
pub const NONCE: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";
const TICK: Duration = Duration::from_millis(1);
const OLD_BASH_RACE: &str = "bash: child setpgid (";
const UNIX_STTY: &str = "/bin/stty";
const READS_KEYS: &str = "-icanon";
static PANES: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edition {
    Seven,
    Windows,
}

pub struct Start<'a> {
    pub edition: Edition,
    pub before: &'a str,
    pub env: &'a [(&'a str, &'a str)],
    pub folder: PathBuf,
    pub scripts: Option<PathBuf>,
    pub aliases: Option<PathBuf>,
    pub profile: bool,
    pub own_history: bool,
    pub integrated: bool,
    pub size: (u16, u16),
}

pub struct Console {
    pub handle: PtyHandle,
    pub terminal: SharedTerminal,
    pub reads: Arc<Mutex<Vec<Vec<u8>>>>,
}

pub struct Pane {
    pub handle: PtyHandle,
    pub terminal: SharedTerminal,
    pub reads: Arc<Mutex<Vec<Vec<u8>>>>,
    pub scratch: PathBuf,
    run_file: PathBuf,
    kind: ShellKind,
}

impl Edition {
    pub const BOTH: [Self; 2] = [Self::Seven, Self::Windows];

    pub fn program(self) -> PathBuf {
        let folder = |name: &str| PathBuf::from(std::env::var_os(name).unwrap());
        match self {
            Self::Seven => folder("ProgramFiles").join(r"PowerShell\7\pwsh.exe"),
            Self::Windows => {
                folder("SystemRoot").join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
            }
        }
    }
}

impl<'a> Start<'a> {
    pub fn new(edition: Edition) -> Self {
        Self {
            edition,
            before: "",
            env: &[],
            folder: std::env::temp_dir(),
            scripts: None,
            aliases: None,
            profile: false,
            own_history: true,
            integrated: true,
            size: (100, 30),
        }
    }

    pub fn before(edition: Edition, before: &'a str) -> Self {
        Self {
            before,
            ..Self::new(edition)
        }
    }

    pub fn open(&self) -> Pane {
        let pane = self.launch();
        pane.wait("the first prompt", Terminal::editing);
        pane
    }

    pub fn launch(&self) -> Pane {
        let scratch = new_scratch();
        let run_file = scratch.join("run it's here");
        let history = scratch.join("history.txt");
        let mut args = vec!["-NoLogo".to_string()];
        if !self.profile {
            args.push("-NoProfile".to_string());
        }
        if self.own_history {
            args.push("-Command".to_string());
            args.push(format!(
                "if (Get-Module PSReadLine) {{ Set-PSReadLineOption -HistorySavePath '{}' }}; {}",
                history.display(),
                self.before
            ));
        }
        let program = self.edition.program();
        let mut env = Vec::new();
        if self.integrated {
            let launch = launch(LaunchRequest {
                program: &program,
                args: &args,
                integration_dir: self.scripts.as_deref().unwrap_or(&scratch),
                nonce: NONCE,
                inherited_zdotdir: None,
                aliases: self.aliases.as_deref(),
                run_file: Some(&run_file),
            });
            args = launch.args;
            env = launch.env;
        }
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
            cwd: self.folder.clone(),
            env,
            env_remove: vec!["PSModulePath".to_string()],
            clear_env: false,
            size: PtySize {
                cols,
                rows,
                cell_width: 8,
                cell_height: 16,
            },
        };
        Pane::open(spec, true, scratch, run_file, ShellKind::PowerShell)
    }
}

/// Makes a folder for one pane with Rustle's scripts inside.
///
/// # Returns
/// Its path.
pub fn new_scratch() -> PathBuf {
    bring_console_host();
    let number = PANES.fetch_add(1, Ordering::Relaxed);
    let scratch = std::env::temp_dir().join(format!("rustle-pane-{}-{number}", std::process::id()));
    std::fs::remove_dir_all(&scratch).ok();
    std::fs::create_dir_all(&scratch).unwrap();
    for file in INTEGRATION_FILES {
        let path = scratch.join(file.path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, file.contents).unwrap();
    }
    scratch
}

impl Console {
    pub fn open(spec: SpawnSpec, prepare: impl FnOnce(&mut Terminal)) -> Self {
        let gray = Rgba::from_hex(0x0080_8080);
        let palette = Palette {
            ansi: [gray; 16],
            foreground: gray,
            background: gray,
            cursor: gray,
            link: gray,
        };
        let size = grid((spec.size.cols, spec.size.rows));
        let mut terminal = Terminal::new(size, palette, 10_000).with_owner(ScreenOwner::Host);
        prepare(&mut terminal);
        let terminal = SharedTerminal::new(terminal);
        let reads = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&reads);
        let mut feed = OutputFeed::new(terminal.clone());
        let closing = terminal.clone();
        let callbacks = PtyCallbacks {
            output: Box::new(move |bytes, writer| {
                recorded.lock().unwrap().push(bytes.to_vec());
                writer.write(feed.feed(bytes));
            }),
            closed: Box::new(move || closing.lock().finish()),
            exited: Box::new(|_| {}),
        };
        Self {
            handle: PtyHandle::spawn(spec, callbacks).expect("the shell did not start"),
            terminal,
            reads,
        }
    }
}

impl Pane {
    pub fn open(
        spec: SpawnSpec,
        blocks: bool,
        scratch: PathBuf,
        run_file: PathBuf,
        kind: ShellKind,
    ) -> Self {
        let Console {
            handle,
            terminal,
            reads,
        } = Console::open(spec, |terminal| {
            if blocks {
                terminal.set_marker_nonce(NONCE);
                terminal.start_shell_blocks();
            }
        });
        Self {
            handle,
            terminal,
            reads,
            scratch,
            run_file,
            kind,
        }
    }

    pub fn holds(&self, limit: Duration, done: impl Fn(&Terminal) -> bool) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            if done(&self.terminal.lock()) {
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

    pub fn shown(&self) -> String {
        let terminal = self.terminal.lock();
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

    pub fn press(&self, keys: &[u8]) {
        self.terminal.lock().keys_sent(keys);
        self.handle.write(keys.to_vec());
    }

    pub fn submit(&self, text: &str) {
        if self.kind == ShellKind::Bash {
            self.submit_to_bash(text);
        } else {
            self.prepare(text);
            self.take();
        }
    }

    fn submit_to_bash(&self, text: &str) {
        let keys = match deliver_to_git_bash(text) {
            Delivery::Keys(keys) => keys,
            Delivery::File(body) => {
                std::fs::write(&self.run_file, body).unwrap();
                GIT_BASH_RUN.to_vec()
            }
        };
        assert!(
            self.terminal.lock().submit(text),
            "not ready for {text:?}: {}",
            self.shown()
        );
        self.wait_for_line_editor();
        self.press(&keys);
    }

    pub fn wait_for_line_editor(&self) {
        if !Path::new(UNIX_STTY).exists() {
            return;
        }
        let said = |program: &str, words: &[&str]| {
            let output = std::process::Command::new(program).args(words).output();
            String::from_utf8(output.unwrap().stdout).unwrap()
        };
        let pid = self.handle.pid().to_string();
        let modes = || {
            let device = format!("/dev/{}", said("ps", &["-o", "tty=", "-p", &pid]).trim());
            said(UNIX_STTY, &["-f", &device, "-a"])
        };
        let begun = Instant::now();
        while !modes().contains(READS_KEYS) {
            assert!(begun.elapsed() < LIMIT, "no line editor: {}", self.shown());
        }
    }

    pub fn prepare(&self, text: &str) {
        let Delivery::File(body) = deliver(text, ShellKind::PowerShell) else {
            panic!("PowerShell takes its text from a file");
        };
        std::fs::write(&self.run_file, body).unwrap();
        assert!(
            self.terminal.lock().submit(text),
            "not ready for {text:?}: {}",
            self.shown()
        );
    }

    pub fn take(&self) {
        self.press(&run_file(
            &self.run_file.to_string_lossy(),
            ShellKind::PowerShell,
        ));
    }

    pub fn finish(&self, before: usize) -> Vec<Block> {
        self.wait("the end of the command", |terminal| {
            terminal.editing() && terminal.blocks().len() > before
        });
        self.terminal.lock().blocks()[before..].to_vec()
    }

    pub fn count(&self) -> usize {
        self.terminal.lock().blocks().len()
    }

    pub fn run(&self, text: &str) -> Vec<Block> {
        let before = self.count();
        self.submit(text);
        self.finish(before)
    }

    pub fn gives(&self, text: &str, lines: &[&str], exit: i32) {
        let blocks = self.run(text);
        let [block] = blocks.as_slice() else {
            panic!(
                "{text:?} gave {:?}",
                blocks.iter().map(describe).collect::<Vec<_>>()
            );
        };
        assert_eq!(texts(block), lines, "{text:?}");
        assert_eq!(block.info.exit, Some(exit), "{text:?}");
        assert_eq!(block.info.command, text);
    }

    pub fn answer(&self, text: &str) -> String {
        self.run(text)
            .iter()
            .flat_map(texts)
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn resize(&self, size: (u16, u16)) {
        self.terminal.lock().resize(grid(size));
        self.handle
            .resize(PtySize {
                cols: size.0,
                rows: size.1,
                cell_width: 8,
                cell_height: 16,
            })
            .unwrap();
    }

    pub fn screen(&self) -> Vec<String> {
        let terminal = self.terminal.lock();
        (0..terminal.size().rows)
            .map(|row| terminal.row_text(row).trim_end().to_string())
            .collect()
    }

    pub fn running(&self) {
        self.wait("the start of the command", |terminal| {
            terminal.phase() == Some(Phase::Running)
        });
    }
}

pub fn texts(block: &Block) -> Vec<&str> {
    let lines = block.lines.iter().map(|line| line.text());
    lines
        .filter(|line| !line.starts_with(OLD_BASH_RACE))
        .collect()
}

pub fn describe(block: &Block) -> String {
    let lines = texts(block).join(" / ");
    let lines: String = lines.chars().take(600).collect();
    format!(
        "{:?} exit {:?}: {lines}",
        block.info.command, block.info.exit
    )
}

pub fn quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "''"))
}

pub fn scrub(bytes: &[u8], prefix: &str, payload: &[u8]) -> Vec<u8> {
    let prefix = format!("\x1b]7777;{NONCE};{prefix};").into_bytes();
    let mut scrubbed = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(start) = rest.windows(prefix.len()).position(|part| part == prefix) {
        let end = start + rest[start..].iter().position(|byte| *byte == 7).unwrap();
        scrubbed.extend_from_slice(&rest[..start + prefix.len()]);
        scrubbed.extend_from_slice(encode_hex(payload).as_bytes());
        rest = &rest[end..];
    }
    scrubbed.extend_from_slice(rest);
    scrubbed
}

pub fn grid(size: (u16, u16)) -> GridSize {
    GridSize {
        columns: size.0,
        rows: size.1,
        cell_width: 8,
        cell_height: 16,
    }
}
