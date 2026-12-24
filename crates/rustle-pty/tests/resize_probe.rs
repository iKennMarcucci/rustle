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

fn typed(name: &str, rounds: usize, pause: u64, resized: bool) {
    let folder = scratch(name);
    let bash = Bash::start(&folder, LARGE, None);
    let mut lost = 0;
    let first = folder.join("first.txt");
    bash.line(&format!("echo first > '{}'", slashes(&first)));
    assert!(appears(&first, 30_000).is_some());
    for round in 0..rounds {
        let from = bash.log.lock().unwrap().len();
        if resized {
            bash.resize(if round % 2 == 0 { SMALL } else { LARGE });
        }
        thread::sleep(Duration::from_millis(pause));
        let file = folder.join(format!("{round}.txt"));
        bash.line(&format!("echo {round} > '{}'", slashes(&file)));
        if appears(&file, 4_000).is_none() {
            lost += 1;
            println!("   {name}: round {round} failed");
            if lost <= 3 {
                bash.show(from);
            }
        }
    }
    println!("{name}: {lost} of {rounds} lines failed");
}

fn vims(name: &str, early: Option<((u16, u16), u64)>, starts: usize, each: usize) {
    let mut failed = 0;
    for start in 0..starts {
        let folder = scratch(&format!("{name}-{start}"));
        let bash = Bash::start(&folder, LARGE, early);
        let first = folder.join("first.txt");
        bash.line(&format!("echo first > '{}'", slashes(&first)));
        assert!(appears(&first, 30_000).is_some());
        for turn in 0..each {
            bash.resize(if turn % 2 == 0 { SMALL } else { LARGE });
            thread::sleep(Duration::from_millis(500));
            let ready = folder.join(format!("ready-{turn}.txt"));
            bash.line(&format!("echo ready > '{}'", slashes(&ready)));
            let resized = appears(&ready, 4_000);
            thread::sleep(Duration::from_millis(100));
            let from = bash.log.lock().unwrap().len();
            let file = folder.join(format!("notes-{turn}.txt"));
            bash.line(&format!("vim '{}'", slashes(&file)));
            thread::sleep(Duration::from_millis(1_200));
            bash.line("iwritten in vim");
            thread::sleep(Duration::from_millis(600));
            bash.write("\u{1b}");
            thread::sleep(Duration::from_millis(50));
            bash.line(":wq");
            let took = appears(&file, 8_000);
            println!("   {name}: start {start} turn {turn}: line {resized:?}, vim {took:?}");
            if took.is_none() {
                failed += 1;
                bash.show(from);
                break;
            }
        }
    }
    println!("{name}: {failed} of {starts} starts failed");
}

#[test]
fn everything() {
    typed("still", 30, 500, false);
    typed("resized", 40, 500, true);
    typed("resized-slow", 20, 2_000, true);
    vims("vim", None, 4, 4);
    vims("vim-early-0", Some((SMALL, 0)), 4, 4);
    vims("vim-early-60", Some((SMALL, 60)), 4, 4);
}
