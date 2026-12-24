#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Once};
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::color::Rgba;
use rustle_pty::{PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec};
use rustle_term::{GridSize, Palette, Terminal};

type Log = Arc<Mutex<Vec<(u128, char, String)>>>;

struct Bash {
    handle: PtyHandle,
    screen: Arc<Mutex<Terminal>>,
    log: Log,
    begun: Instant,
}

const SMALL: (u16, u16) = (60, 31);
const LARGE: (u16, u16) = (82, 40);

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols,
        rows,
        cell_width: 8,
        cell_height: 16,
    }
}

fn terminal(size: PtySize) -> Terminal {
    let gray = Rgba::from_hex(0x0080_8080);
    let palette = Palette {
        ansi: [gray; 16],
        foreground: gray,
        background: gray,
        cursor: gray,
        link: gray,
    };
    let grid = GridSize {
        columns: size.cols,
        rows: size.rows,
        cell_width: size.cell_width,
        cell_height: size.cell_height,
    };
    Terminal::new(grid, palette, 10_000)
}

fn bring_console_host() {
    static HOST: Once = Once::new();
    HOST.call_once(|| {
        let tests = std::env::current_exe().unwrap();
        let host = tests
            .ancestors()
            .skip(2)
            .map(|folder| folder.join("conpty"))
            .find(|folder| folder.is_dir())
            .expect("run `cargo xtask fetch-conpty` first");
        for version in std::fs::read_dir(host).unwrap().flatten() {
            let place = tests.with_file_name("conpty").join(version.file_name());
            std::fs::create_dir_all(&place).unwrap();
            for file in std::fs::read_dir(version.path()).unwrap().flatten() {
                let copy = place.join(file.file_name());
                if !copy.is_file() {
                    std::fs::copy(file.path(), copy).unwrap();
                }
            }
        }
    });
}

fn note(log: &Log, begun: Instant, kind: char, bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes).into_owned();
    log.lock()
        .unwrap()
        .push((begun.elapsed().as_millis(), kind, text));
}

impl Bash {
    fn start(folder: &Path, first: (u16, u16), early: Option<((u16, u16), u64)>) -> Self {
        if std::env::var_os("PROBE_SYSTEM_HOST").is_none() {
            bring_console_host();
        }
        let begun = Instant::now();
        let log: Log = Arc::default();
        let screen = Arc::new(Mutex::new(terminal(size(first.0, first.1))));
        let (sink, own) = (Arc::clone(&screen), Arc::clone(&log));
        let callbacks = PtyCallbacks {
            output: Box::new(move |bytes, writer| {
                note(&own, begun, '<', bytes);
                let mut screen = sink.lock().unwrap();
                screen.feed(bytes);
                let replies = screen.take_replies();
                if !replies.is_empty() {
                    note(&own, begun, '>', &replies);
                }
                writer.write(replies);
            }),
            closed: Box::new(|| {}),
            exited: Box::new(|_| {}),
        };
        let bash = PathBuf::from(std::env::var("ProgramFiles").unwrap()).join(r"Git\bin\bash.exe");
        let spec = SpawnSpec {
            purpose: Purpose::Pane,
            program: bash,
            argv0: None,
            args: vec!["--login".into(), "-i".into()],
            cwd: std::env::temp_dir(),
            env: [
                ("TERM", "xterm-256color"),
                ("COLORTERM", "truecolor"),
                ("CHERE_INVOKING", "1"),
                ("HOME", &folder.to_string_lossy()),
            ]
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .into(),
            env_remove: Vec::new(),
            clear_env: false,
            size: size(first.0, first.1),
        };
        let handle = PtyHandle::spawn(spec, callbacks).unwrap();
        let bash = Self {
            handle,
            screen,
            log,
            begun,
        };
        if let Some((to, after)) = early {
            thread::sleep(Duration::from_millis(after));
            bash.resize(to);
        }
        bash
    }

    fn resize(&self, to: (u16, u16)) {
        note(&self.log, self.begun, '#', format!("{to:?}").as_bytes());
        self.screen.lock().unwrap().resize(GridSize {
            columns: to.0,
            rows: to.1,
            cell_width: 8,
            cell_height: 16,
        });
        self.handle.resize(size(to.0, to.1)).unwrap();
    }

    fn write(&self, text: &str) {
        note(&self.log, self.begun, '>', text.as_bytes());
        self.handle.write(text.as_bytes().to_vec());
    }

    fn line(&self, text: &str) {
        for letter in text.chars() {
            self.write(&letter.to_string());
            thread::sleep(Duration::from_millis(8));
        }
        self.write("\r");
    }

    fn show(&self, from: usize) {
        for (time, kind, text) in &self.log.lock().unwrap()[from..] {
            println!("      {time:>6} {kind} {text:?}");
        }
    }
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn appears(path: &Path, limit: u64) -> Option<u128> {
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_millis(limit) {
        if std::fs::read_to_string(path).is_ok_and(|text| !text.is_empty()) {
            return Some(begun.elapsed().as_millis());
        }
        thread::sleep(Duration::from_millis(10));
    }
    None
}

fn scratch(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("probe-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

impl Bash {
    fn quiet(&self) {
        let mut seen = (self.log.lock().unwrap().len(), Instant::now());
        while seen.1.elapsed() < Duration::from_millis(500) {
            thread::sleep(Duration::from_millis(10));
            let now = self.log.lock().unwrap().len();
            if now != seen.0 {
                seen = (now, Instant::now());
            }
        }
    }
}

fn typed(name: &str, rounds: usize, idle: bool, resized: bool, extra: &str) {
    let folder = scratch(name);
    let bash = Bash::start(&folder, LARGE, None);
    thread::sleep(Duration::from_secs(2));
    bash.quiet();
    let mut lost = 0;
    for round in 0..rounds {
        let from = bash.log.lock().unwrap().len();
        if resized {
            bash.resize(if round % 2 == 0 { SMALL } else { LARGE });
        }
        thread::sleep(Duration::from_millis(250));
        if !extra.is_empty() {
            bash.write(extra);
        }
        thread::sleep(Duration::from_millis(250));
        let file = folder.join(format!("{round}.txt"));
        bash.line(&format!("echo {round} > '{}'", slashes(&file)));
        if appears(&file, 2_000).is_none() {
            lost += 1;
            if lost <= 1 {
                bash.show(from);
            }
        }
        if idle {
            bash.quiet();
        }
    }
    let host = bash.handle.console_host();
    println!("{name} ({host:?}): {lost} of {rounds} lines failed");
}

fn ahead(name: &str, starts: usize, wait: u64) {
    let mut lost = 0;
    for start in 0..starts {
        let folder = scratch(&format!("{name}-{start}"));
        let bash = Bash::start(&folder, LARGE, None);
        thread::sleep(Duration::from_millis(wait));
        let file = folder.join("first.txt");
        bash.line(&format!("echo first > '{}'", slashes(&file)));
        if appears(&file, 5_000).is_none() {
            lost += 1;
            if lost <= 1 {
                bash.show(0);
            }
        }
    }
    println!("{name}: {lost} of {starts} first lines failed");
}

#[test]
fn everything() {
    typed("idle-still", 10, true, false, "");
    typed("busy-resized", 15, false, true, "");
    typed("idle-resized", 20, true, true, "");
    typed("idle-resized-focus", 12, true, true, "\u{1b}[I");
    typed("idle-resized-space", 12, true, true, " ");
    ahead("ahead-0", 8, 0);
    ahead("ahead-300", 8, 300);
}
