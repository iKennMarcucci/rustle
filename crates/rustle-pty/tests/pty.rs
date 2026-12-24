#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rustle_pty::{
    Capture, ProcessTree, PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec, capture, home_dir,
    login_argv0, process_alive, user_shell,
};

const TIMEOUT: Duration = Duration::from_secs(10);
const LATE: Duration = Duration::from_millis(1500);
const WRITES_TWICE: &str =
    r#"$| = 1; print "first\n"; select undef, undef, undef, 0.2; print "last\n""#;
const SIGTERM: i32 = 15;
const SIGHUP: i32 = 1;

struct Session {
    handle: PtyHandle,
    output: Arc<Mutex<Vec<u8>>>,
    closed: Receiver<()>,
    exited: Receiver<i32>,
}

impl Session {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }

    fn wait_for(&self, needle: &str) -> String {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let text = self.text();
            if text.contains(needle) {
                return text;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {needle:?}, got {text:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn exit_code(&self) -> i32 {
        self.exited
            .recv_timeout(TIMEOUT)
            .expect("program did not exit")
    }
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols,
        rows,
        cell_width: 8,
        cell_height: 16,
    }
}

fn spawn(program: &str, args: &[&str], pty: PtySize) -> Session {
    spawn_with(
        program,
        args,
        pty,
        vec![("TERM".into(), "xterm-256color".into())],
        false,
    )
}

fn spawn_with(
    program: &str,
    args: &[&str],
    pty: PtySize,
    env: Vec<(String, String)>,
    clear_env: bool,
) -> Session {
    let output = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&output);
    let (closed_tx, closed) = mpsc::channel();
    let (exited_tx, exited) = mpsc::channel();
    let spec = SpawnSpec {
        purpose: Purpose::Pane,
        program: PathBuf::from(program),
        argv0: None,
        args: args.iter().map(|arg| arg.to_string()).collect(),
        cwd: home_dir(),
        env,
        env_remove: vec![],
        clear_env,
        size: pty,
    };
    let callbacks = PtyCallbacks {
        output: Box::new(move |bytes, _| sink.lock().unwrap().extend_from_slice(bytes)),
        closed: Box::new(move || {
            let _ = closed_tx.send(());
        }),
        exited: Box::new(move |code| {
            let _ = exited_tx.send(code);
        }),
    };
    let handle = PtyHandle::spawn(spec, callbacks).expect("spawn failed");
    Session {
        handle,
        output,
        closed,
        exited,
    }
}

#[test]
fn output_exit_code_and_close() {
    let session = spawn(
        "/bin/sh",
        &["-c", "printf 'hello pty'; exit 3"],
        size(80, 24),
    );
    assert_eq!(session.exit_code(), 3);
    session
        .closed
        .recv_timeout(TIMEOUT)
        .expect("reader did not close");
    assert!(session.text().contains("hello pty"));
    assert!(session.handle.has_exited());
}

#[test]
fn initial_size_and_resize_reach_the_program() {
    let script =
        "trap 'stty size; exit 0' WINCH; stty size; echo ready; while :; do sleep 0.05; done";
    let session = spawn("/bin/sh", &["-c", script], size(101, 33));
    session.wait_for("ready");
    assert!(session.text().contains("33 101"));
    session.handle.resize(size(120, 40)).expect("resize failed");
    session.wait_for("40 120");
    assert_eq!(session.exit_code(), 0);
}

#[test]
fn input_is_echoed_and_eof_ends_cat() {
    let session = spawn("/bin/cat", &[], size(80, 24));
    assert!(session.handle.write(b"ping\n".to_vec()));
    let text = session.wait_for("ping\r\nping");
    assert!(text.starts_with("ping"));
    assert!(session.handle.write(vec![0x04]));
    assert_eq!(session.exit_code(), 0);
}

#[test]
fn half_a_password_can_be_dropped_before_the_terminal_shows_it() {
    let script = "stty -echo; echo asks; sleep 0.5; stty echo; echo gave up; cat";
    let session = spawn("/bin/sh", &["-c", script], size(80, 24));
    assert!(!session.handle.hides_input());
    session.wait_for("asks");
    assert!(session.handle.hides_input());
    session.handle.write(b"hunter2".to_vec());
    session.wait_for("gave up");
    assert!(!session.handle.hides_input());
    session.handle.drop_unread();
    session.handle.write(b"shown\r\x04".to_vec());
    assert_eq!(session.exit_code(), 0);
    session.closed.recv_timeout(TIMEOUT).unwrap();
    let text = session.text();
    assert_eq!(text.matches("shown").count(), 2, "{text:?}");
    assert!(!text.contains("hunter2"), "{text:?}");
    let raw = spawn(
        "/bin/sh",
        &["-c", "stty raw -echo; echo raw; sleep 5"],
        size(80, 24),
    );
    raw.wait_for("raw");
    assert!(!raw.handle.hides_input());
}

#[test]
fn ctrl_c_interrupts_with_default_signal_dispositions() {
    let session = spawn(
        "/bin/sh",
        &["-c", "echo ready; exec sleep 30"],
        size(80, 24),
    );
    session.wait_for("ready");
    thread::sleep(Duration::from_millis(100));
    assert!(session.handle.write(vec![0x03]));
    assert_eq!(session.exit_code(), 130);
}

#[test]
fn child_owns_the_terminal_and_inherits_no_extra_descriptors() {
    let script = "tty; ps -o tpgid= -o pgid= -p $$; ls /dev/fd | tr '\\n' ' '";
    let session = spawn("/bin/sh", &["-c", script], size(80, 24));
    assert_eq!(session.exit_code(), 0);
    session
        .closed
        .recv_timeout(TIMEOUT)
        .expect("reader did not close");
    let text = session.text();
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    assert!(lines[0].starts_with("/dev/ttys"), "{text:?}");
    let groups: Vec<&str> = lines[1].split_whitespace().collect();
    assert_eq!(
        groups[0], groups[1],
        "program must be the foreground group: {text:?}"
    );
    let descriptors: Vec<&str> = lines[2].split_whitespace().collect();
    assert_eq!(
        descriptors,
        ["0", "1", "2", "3", "4"],
        "stdio plus the two ls opens itself: {text:?}"
    );
}

#[test]
fn dropping_the_handle_hangs_up_the_process_group() {
    let script = "sleep 60 & echo bg=$!; echo fg=$$; wait";
    let session = spawn("/bin/sh", &["-c", script], size(80, 24));
    let text = session.wait_for("fg=");
    let pid_of = |key: &str| -> u32 {
        text.lines()
            .find_map(|line| line.trim().strip_prefix(key))
            .and_then(|value| value.trim().parse().ok())
            .expect("pid missing")
    };
    let background = pid_of("bg=");
    let shell = pid_of("fg=");
    assert!(process_alive(background) && process_alive(shell));
    let Session { handle, exited, .. } = session;
    drop(handle);
    exited
        .recv_timeout(TIMEOUT)
        .expect("shell did not exit after hangup");
    let deadline = Instant::now() + TIMEOUT;
    while process_alive(background) {
        assert!(
            Instant::now() < deadline,
            "background job survived the hangup"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn login_shell_helpers() {
    let shell = user_shell();
    assert!(shell.is_absolute() && shell.exists());
    assert_eq!(login_argv0(&PathBuf::from("/bin/zsh")), "-zsh");
    assert!(home_dir().is_absolute());
}

fn captured(argv: &[&str], timeout: Duration, limit: usize) -> (Option<Vec<u8>>, Duration) {
    let argv: Vec<String> = argv.iter().map(|word| word.to_string()).collect();
    let env = vec![("RUSTLE_CAPTURE".to_string(), "yes".to_string())];
    let started = Instant::now();
    let output = capture(&Capture {
        argv: &argv,
        cwd: std::path::Path::new("/tmp"),
        env: &env,
        clear_env: false,
        timeout,
        limit,
    });
    (output, started.elapsed())
}

#[test]
fn captures_output_in_the_folder_with_the_extra_environment() {
    let (output, _) = captured(
        &[
            "/bin/sh",
            "-c",
            "pwd -P; echo $RUSTLE_CAPTURE; read x; echo \"[$x]\"",
        ],
        Duration::from_secs(5),
        1024,
    );
    assert_eq!(
        String::from_utf8(output.unwrap()).unwrap(),
        "/private/tmp\nyes\n[]\n"
    );
    let (failed, _) = captured(
        &["/bin/sh", "-c", "echo partial; exit 3"],
        Duration::from_secs(5),
        1024,
    );
    assert!(failed.is_none(), "a failed run gives nothing");
    let (missing, _) = captured(&["/nonexistent/tool"], Duration::from_secs(5), 1024);
    assert!(missing.is_none());
}

#[test]
fn a_whole_environment_leaves_out_the_variables_of_this_process() {
    let output = capture(&Capture {
        argv: &["/usr/bin/env".to_string()],
        cwd: std::path::Path::new("/tmp"),
        env: &[("ONLY".to_string(), "this".to_string())],
        clear_env: true,
        timeout: TIMEOUT,
        limit: 1024,
    });
    assert_eq!(output.unwrap(), b"ONLY=this\n");
}

#[test]
fn timeouts_kill_the_whole_group_and_long_output_is_cut() {
    let marker = std::env::temp_dir().join(format!("rustle-capture-{}", std::process::id()));
    let script = format!("(sleep 1; touch {}) & sleep 5", marker.display());
    let (output, elapsed) = captured(
        &["/bin/sh", "-c", &script],
        Duration::from_millis(300),
        1024,
    );
    assert!(output.is_none());
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    thread::sleep(Duration::from_millis(1500));
    assert!(!marker.exists(), "the background child was killed too");
    let (output, elapsed) = captured(&["/usr/bin/yes"], Duration::from_secs(5), 4096);
    assert_eq!(output.unwrap().len(), 4096);
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
}

fn ticks(text: &str) -> usize {
    text.matches("tick").count()
}

fn wait_until(mut condition: impl FnMut() -> bool, what: &str) {
    let deadline = Instant::now() + TIMEOUT;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn group_signals_pause_resume_and_stop_every_member() {
    let script = "sleep 30 & echo child=$!; while :; do echo tick; sleep 0.05; done";
    let session = spawn("/bin/sh", &["-c", script], size(80, 24));
    session.wait_for("tick\r\ntick");
    let text = session.text();
    let child: u32 = text
        .split("child=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|pid| pid.parse().ok())
        .expect("no child pid");
    session.handle.tree().suspend().unwrap();
    thread::sleep(Duration::from_millis(150));
    let paused = ticks(&session.text());
    thread::sleep(Duration::from_millis(500));
    assert_eq!(
        ticks(&session.text()),
        paused,
        "output went on while paused"
    );
    let state = std::process::Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &child.to_string()])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&state.stdout)
            .trim_start()
            .starts_with('T')
    );
    session.handle.tree().resume().unwrap();
    wait_until(|| ticks(&session.text()) > paused + 2, "ticks after resume");
    session.handle.tree().terminate().unwrap();
    session.handle.tree().resume().unwrap();
    assert_eq!(session.exit_code(), 128 + SIGTERM);
    wait_until(|| !process_alive(child), "the background child to end");
    wait_until(|| !session.handle.tree().alive(), "the group to empty");
    session.handle.tree().kill().unwrap();
}

#[test]
fn a_tree_holds_the_program_and_its_children_only() {
    let script = "sleep 30 & echo child=$!; echo ready; wait";
    let session = spawn("/bin/sh", &["-c", script], size(80, 24));
    let text = session.wait_for("ready");
    let child: u32 = text
        .split("child=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|pid| pid.parse().ok())
        .expect("no child pid");
    let tree = session.handle.tree().clone();
    assert!(tree.alive());
    assert!(tree.contains(session.handle.pid()));
    assert!(tree.contains(child));
    assert!(!tree.contains(std::process::id()));
    assert!(!tree.contains(u32::MAX));
    tree.hang_up().unwrap();
    assert_eq!(session.exit_code(), 128 + SIGHUP);
    wait_until(|| !tree.alive(), "the tree to empty");
    assert!(!tree.contains(child));
}

#[test]
fn a_cleared_environment_holds_only_what_the_spec_gives() {
    let session = spawn_with(
        "/usr/bin/env",
        &[],
        size(80, 24),
        vec![("ONLY_THIS".into(), "yes".into())],
        true,
    );
    assert_eq!(session.exit_code(), 0);
    session.closed.recv_timeout(TIMEOUT).unwrap();
    let text = session.text();
    assert_eq!(text.trim(), "ONLY_THIS=yes", "{text:?}");
}

#[test]
fn the_last_words_of_a_program_wait_for_a_reader_that_is_late() {
    let output = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&output);
    let (closed_tx, closed) = mpsc::channel();
    let spec = SpawnSpec {
        purpose: Purpose::Pane,
        program: "/usr/bin/perl".into(),
        argv0: None,
        args: vec!["-e".into(), WRITES_TWICE.into()],
        cwd: home_dir(),
        env: vec![],
        env_remove: vec![],
        clear_env: false,
        size: size(80, 24),
    };
    let callbacks = PtyCallbacks {
        output: Box::new(move |bytes, _| {
            let mut kept = sink.lock().unwrap();
            if kept.is_empty() {
                thread::sleep(LATE);
            }
            kept.extend_from_slice(bytes);
        }),
        closed: Box::new(move || {
            let _ = closed_tx.send(());
        }),
        exited: Box::new(|_| {}),
    };
    let _handle = PtyHandle::spawn(spec, callbacks).unwrap();
    closed.recv_timeout(TIMEOUT).unwrap();
    let text = String::from_utf8(output.lock().unwrap().clone()).unwrap();
    assert_eq!(text, "first\r\nlast\r\n");
}

#[test]
fn output_held_back_with_control_s_never_keeps_a_program_that_is_hung_up() {
    for ends in [
        ProcessTree::hang_up,
        ProcessTree::terminate,
        ProcessTree::kill,
    ] {
        let script = "echo ready; read line; echo held; exec sleep 30";
        let session = spawn("/bin/sh", &["-c", script], size(80, 24));
        session.wait_for("ready");
        assert!(session.handle.write(b"\n\x13".to_vec()));
        thread::sleep(Duration::from_millis(200));
        ends(session.handle.tree()).unwrap();
        session.exited.recv_timeout(LATE).expect("still there");
    }
}
