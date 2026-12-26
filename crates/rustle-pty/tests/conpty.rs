#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/probe.rs"]
#[allow(dead_code, unsafe_code)]
mod probe;

#[path = "support/console_host.rs"]
mod console_host;
#[path = "support/git.rs"]
mod git;
#[path = "support/random.rs"]
#[allow(dead_code)]
mod random;

#[path = "support/old_msys.rs"]
#[allow(unsafe_code)]
mod old_msys;

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use console_host::bring_console_host;
use random::rounds;
use rustle_core::color::Rgba;
use rustle_pty::{
    Capture, ConsoleHost, PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec, can_pause, capture,
    process_alive,
};
use rustle_term::{GridSize, Palette, Terminal};

const TIMEOUT: Duration = Duration::from_secs(30);
const FLOOD_LINES: usize = 80_000;
const INTERRUPTED: i32 = 0xC000_013A_u32.cast_signed();
const ENDED_BY_RUSTLE: i32 = 1;
const GRACE: Duration = Duration::from_secs(5);
const ACCESS_DENIED: u32 = 5;
const CREATE_NEW_CONSOLE: u32 = 0x10;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
const SLOW_ANSWER: Duration = Duration::from_millis(5);
const CHANGES: u16 = 60;
const TRIES: usize = 20;
const HOST_FAREWELL: &str = "\u{1b}[?1004l\u{1b}[?9001l";

struct Session {
    handle: PtyHandle,
    raw: Arc<Mutex<Vec<u8>>>,
    screen: Arc<Mutex<Terminal>>,
    closed: Receiver<()>,
    exited: Receiver<i32>,
}

impl Session {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.raw.lock().unwrap()).into_owned()
    }

    fn screen(&self) -> String {
        let screen = self.screen.lock().unwrap();
        (0..screen.size().rows)
            .map(|row| screen.row_text(row).trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn wait_for(&self, needle: &str) -> String {
        wait_until(|| self.text().contains(needle), || self.text());
        self.text()
    }

    fn wait_for_count(&self, needle: &str, count: usize) {
        wait_until(
            || self.text().matches(needle).count() >= count,
            || self.text(),
        );
    }

    fn wait_screen(&self, needle: &str) {
        wait_until(|| self.screen().contains(needle), || self.screen());
    }

    fn resize(&self, cols: u16, rows: u16) {
        self.screen.lock().unwrap().resize(GridSize {
            columns: cols,
            rows,
            cell_width: 8,
            cell_height: 16,
        });
        self.handle.resize(size(cols, rows)).unwrap();
    }

    fn exit_code(&self) -> i32 {
        self.exited.recv_timeout(TIMEOUT).unwrap_or_else(|_| {
            panic!("the program did not end: {:?}", self.screen());
        })
    }

    fn wait_closed(&self) {
        self.closed
            .recv_timeout(TIMEOUT)
            .expect("the output did not end");
    }

    fn pid(&self, name: &str) -> u32 {
        let needle = format!("{name}=");
        let text = self.wait_for(&needle);
        wait_until(
            || {
                self.text()
                    .split(&needle)
                    .nth(1)
                    .is_some_and(|rest| rest.contains(';'))
            },
            || self.text(),
        );
        drop(text);
        let text = self.text();
        let digits: String = text
            .split(&needle)
            .nth(1)
            .unwrap()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse().unwrap()
    }
}

fn wait_until(mut done: impl FnMut() -> bool, state: impl Fn() -> String) {
    let deadline = Instant::now() + TIMEOUT;
    while !done() {
        assert!(
            Instant::now() < deadline,
            "waited in vain, there is {:?}",
            tail(&state())
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn tail(text: &str) -> String {
    let skip = text.chars().count().saturating_sub(2_000);
    text.chars().skip(skip).collect()
}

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

fn probe_spec(words: &str) -> SpawnSpec {
    let (program, args, variable) = probe::command(words);
    SpawnSpec {
        args,
        env: vec![variable],
        ..spec(&program, &[])
    }
}

fn spec(program: &Path, args: &[&str]) -> SpawnSpec {
    SpawnSpec {
        purpose: Purpose::Pane,
        program: program.to_path_buf(),
        argv0: None,
        args: args.iter().map(|arg| arg.to_string()).collect(),
        cwd: std::env::temp_dir(),
        env: Vec::new(),
        env_remove: Vec::new(),
        clear_env: false,
        size: size(100, 30),
    }
}

fn start(spec: SpawnSpec) -> Session {
    start_answering(spec, Duration::ZERO)
}

fn start_answering(spec: SpawnSpec, delay: Duration) -> Session {
    bring_console_host();
    let raw = Arc::new(Mutex::new(Vec::new()));
    let screen = Arc::new(Mutex::new(terminal(spec.size)));
    let (raw_sink, screen_sink) = (Arc::clone(&raw), Arc::clone(&screen));
    let (closed_sender, closed) = mpsc::channel();
    let (exited_sender, exited) = mpsc::channel();
    let callbacks = PtyCallbacks {
        output: Box::new(move |bytes, writer| {
            raw_sink.lock().unwrap().extend_from_slice(bytes);
            let mut screen = screen_sink.lock().unwrap();
            screen.feed(bytes);
            let replies = screen.take_replies();
            drop(screen);
            if !replies.is_empty() {
                thread::sleep(delay);
            }
            writer.write(replies);
        }),
        closed: Box::new(move || {
            let _ = closed_sender.send(());
        }),
        exited: Box::new(move |code| {
            let _ = exited_sender.send(code);
        }),
    };
    let handle = PtyHandle::spawn(spec, callbacks).expect("the program did not start");
    Session {
        handle,
        raw,
        screen,
        closed,
        exited,
    }
}

fn run(words: &str) -> Session {
    start(probe_spec(words))
}

fn run_step(words: &str) -> Session {
    start(SpawnSpec {
        purpose: Purpose::JobStep,
        ..probe_spec(words)
    })
}

fn gone(pids: &[u32]) {
    wait_until(
        || !pids.iter().any(|pid| process_alive(*pid)),
        || format!("{pids:?}"),
    );
}

#[test]
fn probe_entry() {
    probe::run();
}

#[test]
fn the_bundled_console_host_runs() {
    let session = run("sleep");
    assert_eq!(session.handle.console_host(), ConsoleHost::Bundled);
    session.wait_for("ready");
}

#[test]
fn five_megabytes_arrive_whole_before_the_exit_code() {
    let session = run(&format!("flood {FLOOD_LINES} 7"));
    assert_eq!(session.exit_code(), 7);
    let at_exit = session.raw.lock().unwrap().len();
    session.wait_closed();
    let text = session.text();
    let mut expected = String::new();
    for index in 0..FLOOD_LINES {
        expected.push_str(&format!("{index:08} ñandú 🚀 {}\r\n", "x".repeat(40)));
    }
    expected.push_str("last byte");
    assert!(expected.len() > 5_000_000);
    let from = text.find("00000000 ").unwrap();
    let whole = text[from..].strip_prefix(expected.as_str());
    assert_eq!(whole, Some(HOST_FAREWELL), "{:?}", tail(&text));
    assert!(
        at_exit >= from + expected.len(),
        "{at_exit} bytes were delivered when the exit code came"
    );
    assert!(session.handle.has_exited());
    assert!(!session.handle.tree().alive());
}

#[test]
fn the_exit_code_waits_for_a_slow_reader() {
    bring_console_host();
    let shown = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&shown);
    let (sender, exited) = mpsc::channel();
    let callbacks = PtyCallbacks {
        output: Box::new(move |bytes, _| {
            thread::sleep(Duration::from_millis(200));
            sink.lock().unwrap().extend_from_slice(bytes);
        }),
        closed: Box::new(|| {}),
        exited: Box::new(move |code| sender.send(code).unwrap()),
    };
    let _handle = PtyHandle::spawn(probe_spec("flood 20 4"), callbacks).unwrap();
    assert_eq!(exited.recv_timeout(TIMEOUT), Ok(4));
    let shown = String::from_utf8(shown.lock().unwrap().clone()).unwrap();
    assert!(shown.contains("last byte"), "{shown:?}");
}

#[test]
fn exit_codes_keep_all_32_bits() {
    for (code, expected) in [
        ("0", 0),
        ("3", 3),
        ("259", 259),
        ("4294967295", -1),
        ("3221225786", INTERRUPTED),
    ] {
        let session = run(&format!("exit {code}"));
        assert_eq!(session.exit_code(), expected, "{code}");
        session.wait_closed();
    }
}

#[test]
fn a_missing_program_is_an_error() {
    bring_console_host();
    let missing = spec(Path::new(r"C:\no\such\program.exe"), &[]);
    let callbacks = PtyCallbacks {
        output: Box::new(|_, _| {}),
        closed: Box::new(|| {}),
        exited: Box::new(|_| {}),
    };
    let error = PtyHandle::spawn(missing, callbacks).err().unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn the_program_sees_its_size_and_every_change() {
    let session = run("size");
    session.wait_for("size 100x30");
    for (cols, rows) in [(132, 40), (60, 12), (100, 30)] {
        session.raw.lock().unwrap().clear();
        session.resize(cols, rows);
        session.wait_for(&format!("size {cols}x{rows}"));
    }
}

#[test]
fn environment_and_folder_reach_the_program() {
    let folder = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("rustle ñ pty {}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut wanted = probe_spec("show Rustle_Prueba");
    wanted.cwd = folder.clone();
    wanted.env.extend([
        ("RUSTLE_PRUEBA".to_string(), "acentos áé y 🚀".to_string()),
        (
            "SystemRoot".to_string(),
            std::env::var("SystemRoot").unwrap(),
        ),
    ]);
    wanted.clear_env = true;
    let session = start(wanted);
    assert_eq!(session.exit_code(), 0);
    session.wait_closed();
    let screen = session.screen();
    assert!(screen.contains("[acentos áé y 🚀]"), "{screen}");
    let name = folder.file_name().unwrap().to_str().unwrap();
    assert!(screen.contains(&format!("{name}]")), "{screen}");
    assert!(!screen.contains(r"\\?\"), "{screen}");
    assert!(screen.contains("[3]"), "{screen}");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn programs_do_not_learn_that_whoever_started_rustle_skips_the_own_folder() {
    const VARIABLE: &str = "NoDefaultCurrentDirectoryInExePath";
    if std::env::var_os(VARIABLE).is_none() {
        let inside = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "programs_do_not_learn_that_whoever_started_rustle_skips_the_own_folder",
            ])
            .env(VARIABLE, "1")
            .output()
            .unwrap();
        assert!(inside.status.success(), "{inside:?}");
        return;
    }
    let line = format!("if defined {VARIABLE} (echo seen) else echo unseen");
    let argv = ["cmd", "/d", "/c", &line].map(str::to_string);
    let (output, _) = captured_with(&argv, &[], TIMEOUT, 4096);
    assert_eq!(String::from_utf8(output.unwrap()).unwrap(), "unseen\r\n");
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let session = start(spec(&system.join("cmd.exe"), &["/d", "/c", &line]));
    assert_eq!(session.exit_code(), 0);
    session.wait_closed();
    assert!(
        session.screen().starts_with("unseen"),
        "{}",
        session.screen()
    );
}

#[test]
fn ctrl_c_interrupts_the_program() {
    let session = run("sleep");
    session.wait_for("ready");
    assert!(session.handle.write(vec![0x03]));
    assert_eq!(session.exit_code(), INTERRUPTED);
}

#[test]
fn typed_text_arrives_in_utf8() {
    let session = run("lines");
    session.wait_for("ready");
    assert!(session.handle.write("áéíóú ñ ¿ € 🚀\r".as_bytes().to_vec()));
    let bytes = "áéíóú ñ ¿ € 🚀".len();
    session.wait_screen(&format!("got áéíóú ñ ¿ € 🚀 in {bytes}"));
}

#[test]
fn killing_ends_a_tree_of_three_processes() {
    let session = run_step("tree 2");
    let pids = ["pid2", "pid1", "pid0"].map(|name| session.pid(name));
    let tree = session.handle.tree().clone();
    assert_eq!(pids[0], session.handle.pid());
    assert!(pids.iter().all(|pid| tree.contains(*pid)));
    assert!(!tree.contains(std::process::id()));
    assert!(tree.alive());
    tree.kill().unwrap();
    assert_eq!(session.exit_code(), ENDED_BY_RUSTLE);
    gone(&pids);
    session.wait_closed();
    assert!(!tree.alive());
    tree.kill().unwrap();
    tree.terminate().unwrap();
    tree.suspend().unwrap();
    tree.resume().unwrap();
}

#[test]
fn stopping_closes_every_program_that_listens() {
    let session = run_step("tree 2");
    let pids = ["pid2", "pid1", "pid0"].map(|name| session.pid(name));
    let started = Instant::now();
    session.handle.tree().terminate().unwrap();
    assert_eq!(session.exit_code(), INTERRUPTED);
    gone(&pids);
    assert!(started.elapsed() < GRACE, "{:?}", started.elapsed());
    session.wait_closed();
    session.handle.resize(size(80, 24)).unwrap();
}

#[test]
fn five_programs_that_ignore_the_close_are_killed_after_the_grace() {
    let session = run_step("stubborn 4");
    let first = session.pid("pid4");
    wait_until(
        || session.text().matches("pid0=").count() == 4,
        || session.text(),
    );
    let tree = session.handle.tree().clone();
    let started = Instant::now();
    tree.terminate().unwrap();
    thread::sleep(Duration::from_secs(2));
    assert!(tree.alive() && process_alive(first));
    while started.elapsed() < GRACE {
        thread::sleep(Duration::from_millis(20));
    }
    tree.kill().unwrap();
    session.exit_code();
    session.wait_closed();
    wait_until(|| !tree.alive(), || "the tree is alive".to_string());
    assert!(started.elapsed() < GRACE + Duration::from_secs(3));
}

#[test]
fn a_paused_tree_prints_nothing_and_goes_on_when_resumed() {
    let session = run_step("tree 2");
    session.pid("pid0");
    session.wait_for("tick0");
    let ticks = |level: usize| session.text().matches(&format!("tick{level}")).count();
    let tree = session.handle.tree();
    tree.suspend().unwrap();
    thread::sleep(Duration::from_millis(300));
    let paused = [ticks(0), ticks(1), ticks(2)];
    thread::sleep(Duration::from_secs(1));
    assert_eq!([ticks(0), ticks(1), ticks(2)], paused);
    tree.suspend().unwrap();
    tree.resume().unwrap();
    for (level, before) in paused.into_iter().enumerate() {
        wait_until(|| ticks(level) > before + 2, || session.text());
    }
    tree.suspend().unwrap();
    let started = Instant::now();
    tree.terminate().unwrap();
    assert_eq!(session.exit_code(), INTERRUPTED);
    assert!(started.elapsed() < GRACE);
}

#[test]
fn a_paused_tree_goes_on_when_rustle_dies() {
    assert!(can_pause());
    bring_console_host();
    let name = format!("rustle-pause-{}", std::process::id());
    let clocks = ["inside", "outside"].map(|place| probe::clock_file(&format!("{name}-{place}")));
    let (program, args, (variable, words)) = probe::command(&format!("hold {name}"));
    let mut rustle = Command::new(program)
        .args(args)
        .env(variable, words)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let length = |clock: &PathBuf| std::fs::metadata(clock).map_or(0, |file| file.len());
    let lengths = || [length(&clocks[0]), length(&clocks[1])];
    wait_until(
        || lengths().iter().all(|length| *length > 20),
        || format!("{:?}", lengths()),
    );
    rustle.stdin.as_mut().unwrap().write_all(b"\n").unwrap();
    let said = BufReader::new(rustle.stdout.take().unwrap()).lines();
    assert!(said.map_while(Result::ok).any(|line| line == "paused"));
    let paused = lengths();
    thread::sleep(Duration::from_secs(1));
    assert_eq!(lengths(), paused, "something ran while it was paused");
    rustle.kill().unwrap();
    rustle.wait().unwrap();
    wait_until(
        || length(&clocks[1]) > paused[1] + 5,
        || format!("{:?} after {paused:?}", lengths()),
    );
    let [inside, outside] = clocks.each_ref().map(|clock| {
        let text = std::fs::read_to_string(clock).unwrap();
        text.split(';').next().unwrap().parse::<u32>().unwrap()
    });
    gone(&[inside]);
    assert!(process_alive(outside), "the other window was closed");
    probe::end(outside);
    gone(&[outside]);
    for clock in &clocks {
        std::fs::remove_file(clock).unwrap();
    }
}

#[test]
fn closing_while_the_program_prints_never_hangs() {
    for _ in 0..5 {
        let session = run("forever");
        session.wait_for("yyyy");
        let Session {
            handle,
            closed,
            exited,
            ..
        } = session;
        let pid = handle.pid();
        let started = Instant::now();
        drop(handle);
        assert!(started.elapsed() < Duration::from_secs(1));
        closed.recv_timeout(TIMEOUT).expect("the output went on");
        exited.recv_timeout(TIMEOUT).expect("the program went on");
        assert!(!process_alive(pid));
    }
}

#[test]
fn closing_ends_the_first_program_in_time_while_others_keep_the_host_busy() {
    let session = run("stubborn 2");
    let first = session.pid("pid2");
    wait_until(
        || session.text().matches("pid0=").count() == 2,
        || session.text(),
    );
    let Session {
        handle,
        closed,
        exited,
        ..
    } = session;
    let started = Instant::now();
    drop(handle);
    let code = exited.recv_timeout(TIMEOUT).expect("the program went on");
    assert_eq!(code, ENDED_BY_RUSTLE, "after {:?}", started.elapsed());
    assert!(started.elapsed() < GRACE + Duration::from_secs(2));
    assert!(!process_alive(first));
    closed.recv_timeout(TIMEOUT).expect("the output went on");
}

#[test]
fn closing_leaves_programs_with_their_own_window_open_except_a_connections() {
    for (purpose, survives) in [
        (Purpose::Pane, true),
        (Purpose::JobStep, true),
        (Purpose::Connection, false),
    ] {
        let session = start(SpawnSpec {
            purpose,
            ..probe_spec(&format!("child {CREATE_NEW_CONSOLE}"))
        });
        let (first, other) = (session.handle.pid(), session.pid("child"));
        let Session {
            handle,
            closed,
            exited,
            ..
        } = session;
        drop(handle);
        exited.recv_timeout(TIMEOUT).expect("the program went on");
        closed.recv_timeout(TIMEOUT).expect("the output went on");
        gone(&[first]);
        if survives {
            thread::sleep(Duration::from_millis(500));
            assert!(process_alive(other), "{purpose:?} closed the other window");
            probe::end(other);
        }
        gone(&[other]);
    }
}

#[test]
fn only_a_pane_leaves_its_programs_free_to_leave_the_job() {
    probe::allow_leaving();
    let words = format!("child {CREATE_BREAKAWAY_FROM_JOB}");
    let pane = run(&words);
    let child = pane.pid("child");
    assert!(process_alive(child));
    let tree = pane.handle.tree();
    assert!(tree.contains(pane.handle.pid()) && !tree.contains(child));
    assert_eq!(
        tree.suspend().unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
    tree.kill().unwrap();
    assert_eq!(pane.exit_code(), ENDED_BY_RUSTLE);
    assert!(!tree.alive());
    tree.kill().unwrap();
    for purpose in [Purpose::JobStep, Purpose::Connection] {
        let strict = start(SpawnSpec {
            purpose,
            ..probe_spec(&words)
        });
        assert_eq!(strict.pid("refused"), ACCESS_DENIED, "{purpose:?}");
    }
}

fn system32(name: &str) -> PathBuf {
    PathBuf::from(std::env::var("SystemRoot").unwrap())
        .join("System32")
        .join(name)
}

fn git_bash() -> PathBuf {
    git::folder().join(r"bin\bash.exe")
}

fn git_bash_spec(args: &[&str]) -> SpawnSpec {
    let own = |name: &str, value: String| (name.to_string(), value);
    SpawnSpec {
        env: vec![
            own("HOME", std::env::temp_dir().to_string_lossy().into_owned()),
            own("HISTFILE", "/dev/null".to_string()),
        ],
        ..spec(&git_bash(), args)
    }
}

fn programs(rest: &str) -> PathBuf {
    let path = PathBuf::from(std::env::var("ProgramFiles").unwrap()).join(rest);
    assert!(path.is_file(), "{} is needed", path.display());
    path
}

fn plain_shell(mut wanted: SpawnSpec, line: &str, code: i32, leave: &str) {
    wanted.cwd = PathBuf::from(std::env::var("USERPROFILE").unwrap());
    let session = start(wanted);
    assert!(session.handle.write(format!("{line}\r").into_bytes()));
    session.wait_screen("=áéñ¿€🚀áéñ¿€=");
    assert!(session.handle.write(format!("{leave}\r").into_bytes()));
    assert_eq!(session.handle.console_host(), ConsoleHost::Bundled);
    assert_eq!(session.exit_code(), code, "{}", session.screen());
    session.wait_closed();
}

#[test]
fn command_prompt_speaks_utf8_both_ways() {
    plain_shell(
        spec(&system32("cmd.exe"), &["/d"]),
        "set A=áéñ¿€& call echo =%A%🚀%A%=",
        5,
        "exit 5",
    );
}

#[test]
fn windows_powershell_speaks_utf8_both_ways() {
    plain_shell(
        spec(
            &system32(r"WindowsPowerShell\v1.0\powershell.exe"),
            &["-NoLogo", "-NoProfile"],
        ),
        "$a = 'áéñ¿€'; '=' + $a + '🚀' + $a + '='",
        5,
        "exit 5",
    );
}

#[test]
fn clearing_moves_the_cursors_row_to_the_top_on_both_screens() {
    let session = start(spec(&system32("cmd.exe"), &["/d", "/k", "prompt $G"]));
    session.wait_screen(">");
    session
        .handle
        .write(b"for /l %i in (1,1,12) do @echo line %i\r".to_vec());
    session.wait_screen("\nline 12\n\n>");
    session.screen.lock().unwrap().clear_buffer();
    session.handle.clear();
    session
        .handle
        .write(b"powershell -noprofile -command \"'row ' + [Console]::CursorTop\"\r".to_vec());
    session.wait_screen("\nrow 1\n\n>");
    assert!(
        session.screen().starts_with(">powershell"),
        "{}",
        session.screen()
    );
    session.handle.write(b"exit 5\r".to_vec());
    assert_eq!(session.exit_code(), 5);
}

#[test]
fn powershell_7_speaks_utf8_both_ways() {
    plain_shell(
        spec(
            &programs(r"PowerShell\7\pwsh.exe"),
            &["-NoLogo", "-NoProfile"],
        ),
        "$a = 'áéñ¿€'; '=' + $a + '🚀' + $a + '='",
        5,
        "exit 5",
    );
}

#[test]
fn git_bash_speaks_utf8_both_ways() {
    plain_shell(
        git_bash_spec(&["--login", "-i"]),
        "a='áéñ¿€'; echo \"=${a}🚀${a}=\"",
        5,
        "exit 5",
    );
}

#[test]
fn git_bash_runs_every_line_typed_right_after_a_change_of_size() {
    let bash = git_bash_spec(&["--norc", "-i"]);
    let session = start_answering(bash, SLOW_ANSWER);
    session.wait_screen("$");
    for change in 1..=CHANGES * u16::try_from(rounds()).unwrap() {
        let widths: &[u16] = match change % 3 {
            0 => &[120, 100],
            1 => &[120],
            _ => &[100],
        };
        for width in widths {
            session.resize(*width, 30);
        }
        let line = format!("echo =$((1000 + {change}))=\r");
        assert!(session.handle.write(line.into_bytes()));
        session.wait_screen(&format!("={}=", 1000 + change));
    }
    session.handle.write(b"exit 5\r".to_vec());
    assert_eq!(session.exit_code(), 5);
}

#[test]
fn a_native_program_in_front_of_git_bash_gets_a_paste_and_ctrl_c_after_a_change_of_size() {
    let bash = git_bash_spec(&["--norc", "-i"]);
    let session = start_answering(bash, SLOW_ANSWER);
    session.wait_screen("$");
    let pasted = "pasted text ".repeat(40);
    for (round, width) in [90, 120, 60, 100].into_iter().enumerate() {
        let read = "cmd //v:on //c 'set /p A=as^k: & echo =!A!='";
        session.handle.write(format!("{read}\r").into_bytes());
        session.wait_for_count("ask: ", round + 1);
        session.resize(width, 30);
        let asked = Instant::now();
        session.handle.write(format!("{pasted}\r").into_bytes());
        session.wait_for_count(&format!("={pasted}="), round + 1);
        println!("a paste took {} ms", asked.elapsed().as_millis());
        session.handle.write(b"ping -t 127.0.0.1\r".to_vec());
        session.wait_for_count("TTL=", round + 1);
        session.resize(width + 7, 30);
        let asked = Instant::now();
        session.handle.write(b"\x03".to_vec());
        wait_until(
            || session.screen().trim_end().ends_with('$'),
            || session.screen(),
        );
        println!("Ctrl+C took {} ms", asked.elapsed().as_millis());
    }
}

#[test]
fn git_bash_runs_every_line_when_a_change_of_size_waits_until_it_was_read() {
    let bash = git_bash_spec(&["--norc", "-i"]);
    let session = start_answering(bash, SLOW_ANSWER);
    session.wait_screen("$");
    for change in 1..=CHANGES {
        let line = format!("echo =$((1000 + {change}))=\r");
        assert!(session.handle.write(line.into_bytes()));
        assert!(session.handle.unread());
        wait_until(|| !session.handle.unread(), || session.screen());
        session.resize(100 + 20 * (change % 2), 30);
        session.wait_screen(&format!("={}=", 1000 + change));
    }
    session.handle.write(b"exit 5\r".to_vec());
    assert_eq!(session.exit_code(), 5);
}

#[test]
fn a_line_typed_behind_ctrl_c_right_after_a_change_of_size_runs_whole() {
    let bash = git_bash_spec(&["--norc", "-i"]);
    let session = start_answering(bash, SLOW_ANSWER);
    session.wait_screen("$");
    for change in 1..=CHANGES {
        let line = format!("perl -e '$|=1; print 1000 + {change}, qq(=up\\n); sleep 600'\r");
        session.handle.write(line.into_bytes());
        session.wait_screen(&format!("{}=up", 1000 + change));
        session.resize(100 + 20 * (change % 2), 30);
        session.handle.write(b"\x03".to_vec());
        let line = format!("echo =$((1000 + {change}))=\r");
        session.handle.write(line.into_bytes());
        session.wait_screen(&format!("={}=", 1000 + change));
    }
    session.handle.write(b"exit 5\r".to_vec());
    assert_eq!(session.exit_code(), 5);
}

fn old_msys_gets_a_line(folder: &Path, waits: bool) -> bool {
    let (program, args, variable) = probe::command("old_msys");
    let copy = folder.join("shell.exe");
    if !copy.exists() {
        std::fs::copy(program, &copy).unwrap();
        std::fs::write(folder.join("msys-2.0.dll"), "").unwrap();
    }
    let session = start(SpawnSpec {
        args,
        env: vec![variable],
        ..spec(&copy, &[])
    });
    session.wait_screen("ready");
    thread::sleep(Duration::from_millis(200));
    assert!(session.handle.write(b"line\r".to_vec()));
    if waits {
        wait_until(|| !session.handle.unread(), || session.screen());
    } else {
        thread::sleep(Duration::from_millis(1));
    }
    session.resize(120, 30);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && !session.screen().contains("got line") {
        thread::sleep(Duration::from_millis(10));
    }
    session.screen().contains("got line")
}

#[test]
fn a_size_that_waits_until_a_line_was_read_does_not_make_an_old_msys2_runtime_lose_it() {
    let folder = std::env::temp_dir().join(format!("rustle-old-msys-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let lost = (0..TRIES).any(|_| !old_msys_gets_a_line(&folder, false));
    assert!(lost, "the stand-in never lost a line");
    for attempt in 0..TRIES {
        assert!(old_msys_gets_a_line(&folder, true), "line {attempt}");
    }
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_report_of_the_focus_does_not_make_a_change_of_size_wait() {
    let bash = git_bash_spec(&["--norc", "-i"]);
    let session = start(bash);
    session.wait_screen("$");
    wait_until(|| !session.handle.unread(), || session.screen());
    for report in [b"\x1b[I", b"\x1b[O"] {
        assert!(session.handle.write(report.to_vec()));
        for _ in 0..20 {
            assert!(!session.handle.unread(), "{report:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }
    session.handle.write(b"echo =$((40 + 2))=\r".to_vec());
    assert!(session.handle.unread());
    session.wait_screen("=42=");
    session.handle.write(b"exit 5\r".to_vec());
    assert_eq!(session.exit_code(), 5);
}

#[test]
fn only_an_msys2_program_makes_a_change_of_size_wait() {
    let session = start(spec(&system32("cmd.exe"), &["/d"]));
    session.wait_screen(">");
    assert!(session.handle.write(b"exit 5\r".to_vec()));
    assert!(!session.handle.unread());
    assert_eq!(session.exit_code(), 5);
}

fn captured(argv: &[&str], timeout: Duration, limit: usize) -> (Option<Vec<u8>>, Duration) {
    let argv: Vec<String> = argv.iter().map(|word| word.to_string()).collect();
    captured_with(&argv, &[], timeout, limit)
}

fn probed(words: &str, timeout: Duration, limit: usize) -> (Option<Vec<u8>>, Duration) {
    let (program, args, variable) = probe::command(words);
    let mut argv = vec![program.to_str().unwrap().to_string()];
    argv.extend(args);
    let env = [
        variable,
        ("RUSTLE_CAPTURE".to_string(), "sí 🚀".to_string()),
    ];
    captured_with(&argv, &env, timeout, limit)
}

fn captured_with(
    argv: &[String],
    env: &[(String, String)],
    timeout: Duration,
    limit: usize,
) -> (Option<Vec<u8>>, Duration) {
    let started = Instant::now();
    let output = capture(&Capture {
        argv,
        cwd: &std::env::temp_dir(),
        env,
        clear_env: false,
        timeout,
        limit,
    });
    (output, started.elapsed())
}

#[test]
fn hidden_programs_give_their_output_and_have_no_input() {
    let (output, _) = probed("show RUSTLE_CAPTURE", TIMEOUT, 4096);
    let output = String::from_utf8(output.unwrap()).unwrap();
    assert!(output.contains("[sí 🚀]\n["), "{output}");
    let (output, _) = probed("stdin", TIMEOUT, 4096);
    assert!(output.unwrap().ends_with(b"true 0\n"));
    let (failed, _) = probed("exit 3", TIMEOUT, 4096);
    assert!(failed.is_none());
    let (missing, _) = captured(&["no-such-tool-42"], TIMEOUT, 4096);
    assert!(missing.is_none());
    let (git, _) = captured(&["git", "--version"], TIMEOUT, 4096);
    assert!(git.unwrap().starts_with(b"git version "));
}

#[test]
fn hidden_programs_are_killed_with_their_tree_at_the_deadline() {
    let (output, elapsed) = probed("tree 2", Duration::from_millis(500), 1 << 20);
    assert!(output.is_none());
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
    let (output, elapsed) = probed("forever", TIMEOUT, 4096);
    assert_eq!(output.unwrap().len(), 4096);
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

#[test]
fn hidden_programs_end_when_rustle_is_killed() {
    let note = std::env::temp_dir().join(format!("rustle-hidden-{}", std::process::id()));
    let windows = system32(r"WindowsPowerShell\v1.0\powershell.exe");
    let seven = programs(r"PowerShell\7\pwsh.exe");
    let list = "Get-Command -CommandType Cmdlet, Function";
    for (program, work) in [
        (&windows, "Start-Sleep 60"),
        (&windows, list),
        (&seven, list),
    ] {
        let script = format!("Set-Content '{}' $PID; {work}", note.display());
        let hidden = [
            program.to_str().unwrap(),
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &script,
        ]
        .join("\n");
        let (probe, args, (name, value)) = probe::command("hide");
        let mut rustle = Command::new(probe)
            .args(args)
            .env(name, value)
            .env(probe::HIDDEN_VARIABLE, hidden)
            .spawn()
            .unwrap();
        let id = || {
            std::fs::read_to_string(&note)
                .ok()?
                .trim()
                .parse::<u32>()
                .ok()
        };
        wait_until(|| id().is_some(), || format!("no id from {script}"));
        let pid = id().unwrap();
        thread::sleep(Duration::from_secs(2));
        assert!(process_alive(pid), "{script}");
        rustle.kill().unwrap();
        rustle.wait().unwrap();
        let killed = Instant::now();
        gone(&[pid]);
        println!(
            "{} {work}: gone after {:?}",
            program.display(),
            killed.elapsed()
        );
        std::fs::remove_file(&note).unwrap();
    }
}

#[test]
fn hidden_programs_never_start_linux_by_name() {
    for name in ["bash", "bash.exe", "SH", "wsl", "wsl.exe"] {
        let (output, elapsed) = captured(&[name, "-c", "echo hi"], TIMEOUT, 4096);
        assert!(output.is_none(), "{name}");
        assert!(elapsed < Duration::from_secs(1), "{name}: {elapsed:?}");
    }
    let bash = git_bash();
    let (output, _) = captured(&[bash.to_str().unwrap(), "-c", "echo hi"], TIMEOUT, 4096);
    assert_eq!(output.unwrap(), b"hi\n");
}
