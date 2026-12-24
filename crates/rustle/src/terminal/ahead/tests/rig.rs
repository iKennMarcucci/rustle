use std::fs;
use std::ops::DerefMut;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::platform::Platform;
use rustle_core::shell::{MarkerKind, UNREAD_END};
use rustle_core::theme::{Appearance, Theme};
use rustle_pty::{PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec};
use rustle_shell::{Delivery, LaunchRequest, ShellKind, deliver, launch, run_file, sanitize};
use rustle_term::{GridSize, OutputFeed, Phase, SharedTerminal, Terminal};

use crate::platform::{PLATFORM, SCREEN_OWNER};
use crate::terminal::ahead::Typed;
use crate::terminal::blocks;
use crate::terminal::command::CommandLine;
use crate::terminal::keys::EditKey;
use crate::terminal::pane::palette;
use crate::terminal::shell::{install_integration, write_run_file};

const NONCE: &str = "5ca1ab1e0ddba11c0ffee00d15ea5e01";
const COLUMNS: u16 = 100;
const ROWS: u16 = 30;
const CELL: (u16, u16) = (8, 16);
const LIMIT: Duration = Duration::from_secs(40);
static FOLDERS: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Zsh,
    Bash,
    PowerShell,
    WindowsPowerShell,
}

pub type Ran = (String, Vec<String>);

pub struct Rig {
    pub command: CommandLine,
    kind: ShellKind,
    pty: PtyHandle,
    terminal: SharedTerminal,
    folder: PathBuf,
}

pub fn shells() -> [Start; 2] {
    match PLATFORM {
        Platform::MacOs => [Start::Zsh, Start::Bash],
        Platform::Windows => [Start::PowerShell, Start::WindowsPowerShell],
    }
}

impl Start {
    pub fn kind(self) -> ShellKind {
        match self {
            Self::Zsh => ShellKind::Zsh,
            Self::Bash => ShellKind::Bash,
            Self::PowerShell | Self::WindowsPowerShell => ShellKind::PowerShell,
        }
    }

    pub fn program(self) -> PathBuf {
        let under = |name: &str, path: &str| {
            PathBuf::from(std::env::var_os(name).unwrap_or_default()).join(path)
        };
        match self {
            Self::Zsh => PathBuf::from("/bin/zsh"),
            Self::Bash => PathBuf::from("/bin/bash"),
            Self::PowerShell => under("ProgramFiles", r"PowerShell\7\pwsh.exe"),
            Self::WindowsPowerShell => under(
                "SystemRoot",
                r"System32\WindowsPowerShell\v1.0\powershell.exe",
            ),
        }
    }
}

pub fn wait_for_gate(kind: ShellKind, folder: &Path) -> String {
    let gate = folder.join("gate");
    match kind {
        ShellKind::PowerShell => format!(
            "while (-not (Test-Path '{}')) {{ Start-Sleep -Milliseconds 5 }}",
            gate.display()
        ),
        _ => format!("until [ -e '{}' ]; do sleep 0.01; done", gate.display()),
    }
}

pub fn say(kind: ShellKind, text: &str) -> String {
    match kind {
        ShellKind::PowerShell => format!("Write-Host '{text}'"),
        _ => format!("echo '{text}'"),
    }
}

impl Rig {
    pub fn launch(start: Start, profile: impl Fn(&Path) -> String) -> Self {
        Self::open(start, profile, true)
    }

    pub fn open(start: Start, profile: impl Fn(&Path) -> String, answers: bool) -> Self {
        if PLATFORM == Platform::Windows {
            super::console_host::bring_console_host();
        }
        let number = FOLDERS.fetch_add(1, Ordering::Relaxed);
        let folder =
            std::env::temp_dir().join(format!("rustle-ahead-{}-{number}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let profile = profile(&folder);
        let kind = start.kind();
        let program = start.program();
        let mut args = Vec::new();
        if kind == ShellKind::PowerShell {
            let history = folder.join("history.txt");
            let quiet = format!(
                "Set-PSReadLineOption -HistorySavePath '{}'; {profile}",
                history.display()
            );
            args = ["-NoLogo", "-NoProfile", "-Command", &quiet]
                .map(String::from)
                .to_vec();
        } else {
            fs::write(folder.join(".zshrc"), &profile).unwrap();
            fs::write(folder.join(".bash_profile"), &profile).unwrap();
        }
        let scripts = install_integration(&folder).unwrap();
        let launch = launch(LaunchRequest {
            program: &program,
            args: &args,
            integration_dir: &scripts,
            nonce: NONCE,
            inherited_zdotdir: None,
            aliases: None,
            run_file: (kind == ShellKind::PowerShell)
                .then(|| folder.join("run"))
                .as_deref(),
        });
        let mut env = launch.env;
        if PLATFORM == Platform::MacOs {
            env.push(("HOME".into(), folder.to_string_lossy().into_owned()));
            env.push(("LANG".into(), "en_US.UTF-8".into()));
            env.push(("BASH_SILENCE_DEPRECATION_WARNING".into(), "1".into()));
        }
        env.push(("TERM".into(), "xterm-256color".into()));
        let spec = SpawnSpec {
            purpose: Purpose::Pane,
            program,
            argv0: Some(launch.argv0),
            args: launch.args,
            cwd: folder.clone(),
            env,
            env_remove: ["ZDOTDIR", "HISTFILE", "PROMPT_COMMAND", "PSModulePath"]
                .into_iter()
                .filter(|name| !launch.env_remove.iter().any(|known| known == name))
                .map(String::from)
                .collect(),
            clear_env: false,
            size: PtySize {
                cols: COLUMNS,
                rows: ROWS,
                cell_width: CELL.0,
                cell_height: CELL.1,
            },
        };
        let size = GridSize {
            columns: COLUMNS,
            rows: ROWS,
            cell_width: CELL.0,
            cell_height: CELL.1,
        };
        let mut terminal = Terminal::new(size, palette(&Theme::builtin(Appearance::Dark)), 5_000)
            .with_owner(SCREEN_OWNER);
        terminal.set_marker_nonce(NONCE);
        terminal.start_shell_blocks();
        let terminal = SharedTerminal::new(terminal);
        let mut feed = OutputFeed::new(terminal.clone());
        let callbacks = PtyCallbacks {
            output: Box::new(move |bytes, writer| {
                let replies = feed.feed(bytes);
                if answers || replies != UNREAD_END {
                    writer.write(replies);
                }
            }),
            closed: Box::new(|| {}),
            exited: Box::new(|_| {}),
        };
        let mut command = CommandLine::new(kind);
        command.shell_started();
        Self {
            command,
            kind,
            pty: PtyHandle::spawn(spec, callbacks).unwrap(),
            terminal,
            folder,
        }
    }

    pub fn kind(&self) -> ShellKind {
        self.kind
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn terminal(&self) -> impl DerefMut<Target = Terminal> + '_ {
        self.terminal.lock()
    }

    pub fn open_gate(&self) {
        fs::write(self.folder.join("gate"), "").unwrap();
    }

    pub fn close_gate(&self) {
        fs::remove_file(self.folder.join("gate")).ok();
    }

    pub fn blocks(&self) -> Vec<Ran> {
        let terminal = self.terminal.lock();
        let blocks = terminal.blocks().iter();
        blocks
            .map(|block| {
                let lines = block.lines.iter().map(|line| line.text().to_string());
                (block.info.command.clone(), lines.collect())
            })
            .collect()
    }

    pub fn hides_input(&self) -> bool {
        self.pty.hides_input()
    }

    pub fn runs(&self, text: &str) -> bool {
        let terminal = self.terminal.lock();
        let running = terminal.running_block();
        running.is_some_and(|(info, _)| info.command == text)
    }

    pub fn history(&mut self) -> Vec<String> {
        let draft = self.command.buffer().text().to_string();
        let mut entries: Vec<String> = Vec::new();
        loop {
            self.command.up(false);
            let text = self.command.buffer().text().to_string();
            if entries.last().unwrap_or(&draft) == &text {
                break;
            }
            entries.push(text);
        }
        while self.command.buffer().text() != draft {
            self.command.down(false);
        }
        entries
    }

    pub fn settle(&mut self, limit: Duration, done: impl Fn(&Self) -> bool) -> bool {
        let began = Instant::now();
        while began.elapsed() < limit {
            self.pump();
            if done(self) {
                return true;
            }
            thread::sleep(Duration::from_millis(1));
        }
        false
    }

    pub fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let came = self.settle(LIMIT, done);
        let (blocks, terminal) = (self.blocks(), self.terminal());
        assert!(
            came,
            "{what} did not come: {:?} {:?} {:?} {blocks:#?}",
            terminal.phase(),
            terminal.live_lines(),
            self.command.buffer().text(),
        );
    }

    pub fn see_prompt(&self) {
        let began = Instant::now();
        while began.elapsed() < LIMIT && !self.terminal().editing() {
            thread::sleep(Duration::from_micros(100));
        }
    }

    pub fn enter_line(&mut self, text: &str) {
        for key in text.chars().chain(['\r']) {
            self.press(&key.to_string());
        }
    }

    pub fn press(&mut self, key: &str) {
        self.pump();
        match key {
            _ if !self.visible() => self.send(key.as_bytes()),
            "\r" => self.enter(),
            _ => self.command.insert(key),
        }
    }

    fn visible(&self) -> bool {
        let terminal = self.terminal.lock();
        let starting = || {
            self.command.starting()
                && !terminal.modes().alt_screen
                && terminal.live_lines().is_empty()
        };
        !self.command.awaiting()
            && !self.command.sent_keys()
            && match terminal.phase() {
                Some(Phase::Idle) => {
                    blocks::active(&terminal) && (terminal.editing() || self.command.in_grace())
                }
                Some(Phase::Starting) => starting(),
                _ => false,
            }
    }

    pub fn send(&mut self, bytes: &[u8]) {
        let mut terminal = self.terminal.lock();
        let secret = self.pty.hides_input();
        let ended = !secret && self.command.sent_secret();
        if !bytes.is_empty()
            && let Some(bytes) = self.command.route(bytes.to_vec(), secret, &terminal)
        {
            if ended {
                self.pty.drop_unread();
            }
            terminal.keys_sent(&bytes);
            self.pty.write(bytes);
        }
    }

    fn send_waiting(&mut self) {
        let keys = self.command.release();
        self.send(&keys);
    }

    fn deliver(&mut self, text: &str) -> bool {
        if !self.terminal.lock().editing() {
            return false;
        }
        let bytes = match deliver(text, self.kind) {
            Delivery::Keys(bytes) => bytes,
            Delivery::File(body) => {
                let path = self.folder.join("run");
                write_run_file(&path, &body).unwrap();
                run_file(&path.to_string_lossy(), self.kind)
            }
        };
        assert!(self.terminal.lock().submit(text));
        self.pty.write(self.command.submission(bytes));
        true
    }

    fn apply(&mut self, key: EditKey) {
        let buffer = self.command.buffer_mut();
        match key {
            EditKey::Enter => self.enter(),
            EditKey::Newline => self.command.insert("\n"),
            EditKey::Delete(motion) => buffer.delete(motion),
            EditKey::Move(motion, extend) => buffer.move_to(motion, extend),
            EditKey::Up(extend) => self.command.up(extend),
            EditKey::Down(extend) => self.command.down(extend),
            EditKey::Complete => {
                self.command.suggest(&self.folder, &self.folder, true);
            }
            _ => panic!("the test typed {key:?}"),
        }
    }

    fn enter(&mut self) {
        if self.command.buffer().text().trim().is_empty() {
            return;
        }
        if !self.command.complete() {
            self.command.insert("\n");
            return;
        }
        let text = sanitize(&self.command.take());
        if !self.terminal.lock().editing() {
            self.command.queue(text);
        } else if !self.deliver(&text) {
            self.command.restore(&text);
        }
    }

    fn pump(&mut self) {
        let markers = self.terminal.lock().take_markers();
        let mut ready = false;
        for marker in markers {
            match marker.kind {
                MarkerKind::Ready | MarkerKind::CommandEnd => self.command.went_idle(),
                MarkerKind::CommandStart | MarkerKind::LateStart => {
                    self.command.command_started();
                    self.send_waiting();
                }
                MarkerKind::EditorReady => {
                    self.command.editor_ready();
                    self.command.give_back(&marker.payload);
                    ready = true;
                }
                _ => {}
            }
        }
        if ready
            && let Some(text) = self.command.take_queued()
            && !self.deliver(&text)
        {
            self.command.queue(text);
        }
        while ready
            && self.visible()
            && let Some(typed) = self.command.next_typed()
        {
            match typed {
                Typed::Text(text) => self.command.insert(&text),
                Typed::Key(key) => self.apply(key),
            }
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.folder).ok();
    }
}
