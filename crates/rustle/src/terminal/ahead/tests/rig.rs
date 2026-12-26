use std::fs;
use std::ops::DerefMut;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::platform::Platform;
use rustle_core::shell::{ShellMarker, UNREAD_END};
use rustle_core::theme::{Appearance, Theme};
use rustle_pty::{PtyCallbacks, PtyHandle, Purpose, SpawnSpec};
use rustle_shell::{Delivery, LaunchRequest, ShellKind, launch, sanitize};
use rustle_term::{GridSize, OutputFeed, SharedTerminal, Terminal};

use crate::platform::{PLATFORM, SCREEN_OWNER};
use crate::terminal::command::CommandLine;
use crate::terminal::early::{EarlyKeys, QUIET};
use crate::terminal::git_bash::{delivery, is_git_bash, keys_that_run};
use crate::terminal::keys::EditKey;
use crate::terminal::pane::{Delivered, INTERRUPT, Relay, ResizeState, palette, pty_size};
use crate::terminal::shell::{install_integration, write_run_file};
use crate::test_git;

const NONCE: &str = "5ca1ab1e0ddba11c0ffee00d15ea5e01";
const SIZE: GridSize = GridSize {
    columns: 100,
    rows: 30,
    cell_width: 8,
    cell_height: 16,
};
const LIMIT: Duration = Duration::from_secs(40);
const TICK: Duration = Duration::from_millis(2);
const ROUND: Duration = Duration::from_millis(62);
static FOLDERS: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Zsh,
    Bash,
    PlainBash,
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
    run_file: PathBuf,
    late: Option<Instant>,
    early: EarlyKeys,
    quiet_at: Instant,
    sizes: ResizeState,
    wanted: GridSize,
    size_at: Instant,
    pub flushes: bool,
    signal: Option<(Instant, u8)>,
}

pub fn shells() -> Vec<Start> {
    let all: &[Start] = match PLATFORM {
        Platform::MacOs => &[Start::Zsh, Start::Bash],
        Platform::Windows => &[Start::PowerShell, Start::WindowsPowerShell, Start::Bash],
    };
    let (there, missing): (Vec<Start>, Vec<Start>) =
        (all.iter()).partition(|start| start.is_needed() || start.program().is_file());
    if !missing.is_empty() {
        println!("left out, not installed: {missing:?}");
    }
    there
}

fn takes_files(kind: ShellKind) -> bool {
    kind == ShellKind::PowerShell || is_git_bash(kind)
}

impl Start {
    fn is_needed(self) -> bool {
        self != Self::PowerShell || std::env::var_os("CI").is_some()
    }

    pub fn kind(self) -> ShellKind {
        match self {
            Self::Zsh => ShellKind::Zsh,
            Self::Bash => ShellKind::Bash,
            Self::PlainBash => ShellKind::Other,
            Self::PowerShell | Self::WindowsPowerShell => ShellKind::PowerShell,
        }
    }

    pub fn program(self) -> PathBuf {
        let under = |name: &str, path: &str| {
            PathBuf::from(std::env::var_os(name).unwrap_or_default()).join(path)
        };
        match self {
            Self::Zsh => PathBuf::from("/bin/zsh"),
            Self::Bash | Self::PlainBash if PLATFORM == Platform::Windows => {
                test_git::folder().join(r"bin\bash.exe")
            }
            Self::Bash | Self::PlainBash => PathBuf::from("/bin/bash"),
            Self::PowerShell => under("ProgramFiles", r"PowerShell\7\pwsh.exe"),
            Self::WindowsPowerShell => under(
                "SystemRoot",
                r"System32\WindowsPowerShell\v1.0\powershell.exe",
            ),
        }
    }
}

pub fn wait_for(kind: ShellKind, file: &Path) -> String {
    match kind {
        ShellKind::PowerShell => format!(
            "while (-not (Test-Path '{}')) {{ Start-Sleep -Milliseconds 5 }}",
            file.display()
        ),
        _ if is_git_bash(kind) => format!(
            "perl -e 'select undef, undef, undef, 0.01 until -e $ARGV[0]' '{}'",
            file.display()
        ),
        _ => format!("until [ -e '{}' ]; do sleep 0.01; done", file.display()),
    }
}

pub fn wait_for_gate(kind: ShellKind, folder: &Path) -> String {
    wait_for(kind, &folder.join("gate"))
}

pub fn say(kind: ShellKind, text: &str) -> String {
    match kind {
        ShellKind::PowerShell => format!("Write-Host '{text}'"),
        _ => format!("echo '{text}'"),
    }
}

impl Rig {
    pub fn launch(start: Start, profile: impl Fn(&Path) -> String) -> Self {
        Self::open(start, profile, Some(Duration::ZERO))
    }

    pub fn open(start: Start, profile: impl Fn(&Path) -> String, answer: Option<Duration>) -> Self {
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
        let run_file = folder.join("run");
        let mut launch = launch(LaunchRequest {
            program: &program,
            args: &args,
            integration_dir: &scripts,
            nonce: NONCE,
            inherited_zdotdir: None,
            aliases: None,
            run_file: takes_files(kind).then_some(run_file.as_path()),
        });
        if !kind.integrated() {
            launch.args = ["--login", "-i"].map(String::from).into();
            launch.env.clear();
        }
        let mut env = launch.env;
        if kind != ShellKind::PowerShell {
            env.push(("HOME".into(), folder.to_string_lossy().into_owned()));
            env.push(("LANG".into(), "en_US.UTF-8".into()));
            env.push(("BASH_SILENCE_DEPRECATION_WARNING".into(), "1".into()));
        }
        if is_git_bash(kind) {
            env.push(("CHERE_INVOKING".into(), "1".into()));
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
            size: pty_size(SIZE),
        };
        let mut terminal = Terminal::new(SIZE, palette(&Theme::builtin(Appearance::Dark)), 5_000)
            .with_owner(SCREEN_OWNER);
        if kind.integrated() {
            terminal.set_marker_nonce(NONCE);
            terminal.start_shell_blocks();
        }
        let terminal = SharedTerminal::new(terminal);
        let mut feed = OutputFeed::new(terminal.clone());
        let callbacks = PtyCallbacks {
            output: Box::new(move |bytes, writer| {
                let replies = feed.feed(bytes);
                if replies.starts_with(UNREAD_END) {
                    let Some(late) = answer else { return };
                    thread::sleep(late);
                }
                writer.write(replies);
            }),
            closed: Box::new(|| {}),
            exited: Box::new(|_| {}),
        };
        let mut early = EarlyKeys::default();
        let loses_keys = PLATFORM == Platform::Windows && kind == ShellKind::Other;
        early.shell_starts(is_git_bash(kind) || loses_keys);
        let mut command = CommandLine::new(kind);
        command.shell_started();
        let late = Some(Instant::now() + command.startup_grace());
        let mut sizes = ResizeState::default();
        sizes.apply(SIZE, &mut terminal.lock(), None);
        Self {
            command,
            kind,
            pty: PtyHandle::spawn(spec, callbacks).unwrap(),
            terminal,
            folder,
            run_file,
            late,
            early,
            quiet_at: Instant::now() + QUIET,
            sizes,
            wanted: SIZE,
            size_at: Instant::now(),
            flushes: false,
            signal: None,
        }
    }

    pub fn kind(&self) -> ShellKind {
        self.kind
    }

    pub fn keep_early_keys(&mut self) {
        self.early.shell_starts(true);
    }

    fn take_signal(&mut self) {
        if let Some((_, key)) = self.signal.take_if(|(at, _)| *at <= Instant::now()) {
            self.pty.write(vec![key]);
        }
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
                self.pump();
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

    pub fn see(&self, what: &str, there: impl Fn(&Terminal) -> bool) {
        let began = Instant::now();
        while !there(&self.terminal()) {
            assert!(began.elapsed() < LIMIT, "{what} did not come");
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
        self.press_unpumped(key);
    }

    pub fn press_unpumped(&mut self, key: &str) {
        match key {
            _ if !self.editor_active() => self.send(key.as_bytes()),
            "\r" => self.enter(),
            _ => self.command.insert(key),
        }
    }

    pub fn send(&mut self, bytes: &[u8]) {
        self.send_input(bytes.to_vec(), &mut ());
    }

    pub fn lay_out(&mut self, (columns, rows): (u16, u16)) {
        self.wanted = GridSize {
            columns,
            rows,
            ..SIZE
        };
        self.request_resize(self.wanted, &mut ());
    }

    pub fn has_its_size(&self) -> bool {
        self.terminal.lock().size() == self.wanted
    }

    pub fn turn_wheel(&mut self, lines: i32) {
        let keys = self.command.turn_wheel(lines, true);
        self.pty.write(keys);
    }

    fn submit(&mut self, text: &str) -> Delivered {
        if !self.terminal.lock().editing() {
            return Delivered::NotYet;
        }
        let bytes = match delivery(text, self.kind) {
            Delivery::Keys(bytes) => bytes,
            Delivery::File(body) => {
                write_run_file(&self.run_file, &body).unwrap();
                keys_that_run(&self.run_file, self.kind)
            }
        };
        let terminal = self.terminal.clone();
        let mut terminal = terminal.lock();
        assert!(terminal.submit(text));
        self.send_submission(bytes, &mut terminal, &mut ());
        Delivered::Sent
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
            EditKey::Interrupt => {
                self.command.take();
            }
            EditKey::Ignore => {}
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
        } else if self.submit(&text) != Delivered::Sent {
            self.command.restore(&text);
        }
    }

    pub fn pump(&mut self) {
        self.take_signal();
        let terminal = self.terminal.clone();
        let (markers, shown) = {
            let mut terminal = terminal.lock();
            self.send_early(&terminal);
            (terminal.take_markers(), terminal.take_dirty())
        };
        self.follow(&markers, &mut ());
        if shown {
            self.quiet_at = Instant::now() + QUIET;
        } else if self.quiet_at <= Instant::now() && self.early.loading() {
            self.went_quiet();
        }
        if self.late.is_some_and(|late| late <= Instant::now()) {
            self.late = None;
            self.send_waiting(&mut ());
        }
        if self.size_at <= Instant::now() {
            self.request_resize(self.wanted, &mut ());
        }
    }
}

impl Relay for Rig {
    type Cx<'a> = ();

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
        Some(&self.pty)
    }

    fn early(&mut self) -> &mut EarlyKeys {
        &mut self.early
    }

    fn transmit(&mut self, mut bytes: Vec<u8>) {
        self.take_signal();
        if self.signal.is_some() {
            return;
        }
        if self.flushes
            && let Some(at) = bytes.iter().position(|key| *key == INTERRUPT)
        {
            self.signal = Some((Instant::now() + ROUND, bytes[at]));
            bytes.truncate(at);
        }
        self.pty.write(bytes);
    }

    fn flushes_at_signals(&self) -> bool {
        self.flushes || self.pty.flushes_at_signals()
    }

    fn running(&self) -> bool {
        true
    }

    fn run_file(&self) -> Option<&Path> {
        takes_files(self.kind).then_some(self.run_file.as_path())
    }

    fn wait_for_prompt(&mut self, wait: Duration, _: &mut ()) {
        self.late = Some(Instant::now() + wait.saturating_sub(TICK));
    }

    fn reported(&mut self, _: &ShellMarker, _: &mut ()) {}

    fn sizes(&mut self) -> &mut ResizeState {
        &mut self.sizes
    }

    fn wait_to_resize(&mut self, wait: Duration, _: &mut ()) {
        self.size_at = Instant::now() + wait;
    }

    fn apply_size(&mut self, size: GridSize, terminal: &mut Terminal) {
        self.sizes.apply(size, terminal, None);
        self.pty.resize(pty_size(size)).unwrap();
    }

    fn deliver(&mut self, text: &str, _: &mut ()) -> Delivered {
        self.submit(text)
    }

    fn type_text(&mut self, text: &str, _: &mut ()) {
        self.command.insert(text);
    }

    fn type_key(&mut self, key: EditKey, _: &mut ()) {
        self.apply(key);
    }

    fn write(&mut self, bytes: Vec<u8>, terminal: &mut Terminal, _: &mut ()) {
        terminal.keys_sent(&bytes);
        self.early.push(bytes);
        self.send_early(terminal);
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.folder).ok();
    }
}
