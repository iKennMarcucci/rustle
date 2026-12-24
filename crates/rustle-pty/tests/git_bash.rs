#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/bash.rs"]
mod bash;
#[path = "support/bash_session.rs"]
mod bash_session;
#[path = "support/console_host.rs"]
mod console_host;
#[path = "support/pane.rs"]
#[allow(dead_code)]
mod pane;
#[path = "support/probe.rs"]
#[allow(dead_code, unsafe_code)]
mod probe;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use bash::Start;
use bash_session::{commands, exit_of};
use pane::{LIMIT, Pane, texts};
use rustle_term::{Phase, Terminal};

const COSTLIEST: Duration = Duration::from_millis(50);
const MEASURED: usize = 40;
const PROMPTS: usize = 200;
const ROUNDS: usize = 1_200;
const SIZES: [(u16, u16); 5] = [(100, 30), (90, 30), (120, 24), (100, 45), (80, 40)];
const LINES: [&str; 4] = ["first", "second", "third", "fourth"];

fn program() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap()).join(r"Git\bin\bash.exe")
}

fn git_root() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap()).join("Git")
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn real(path: impl AsRef<Path>) -> PathBuf {
    let path = std::fs::canonicalize(path).unwrap();
    let text = path.to_string_lossy();
    PathBuf::from(text.strip_prefix(r"\\?\").unwrap())
}

fn repository(folder: &Path, commits: usize) {
    std::fs::create_dir_all(folder).unwrap();
    let git = |arguments: &[&str]| {
        let done = Command::new("git")
            .args(["-c", "user.name=Ana", "-c", "user.email=ana@example.com"])
            .args(arguments)
            .current_dir(folder)
            .output()
            .unwrap();
        assert!(done.status.success(), "{arguments:?} {done:?}");
    };
    git(&["init", "-q", "-b", "trunk"]);
    for number in 0..commits {
        let message = format!("commit number {number}");
        git(&["commit", "-q", "--allow-empty", "-m", &message]);
    }
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort_unstable();
    times[times.len() / 2]
}

#[test]
fn probe_entry() {
    probe::run();
}

#[test]
fn programs_of_windows_give_their_code_and_their_text() {
    let pane = Start::new().open();
    println!(
        "{}",
        pane.answer("echo $BASH_VERSION; uname -r; echo $LANG")
    );
    for (text, code) in [
        ("cmd //c exit 5", 5),
        ("cmd //c exit 0", 0),
        ("cmd //c exit 259", 3),
        ("powershell -NoProfile -Command 'exit 9'", 9),
        ("no-such-program", 127),
        ("git nosuch", 1),
    ] {
        assert_eq!(exit_of(&pane, text), Some(code), "{text}");
    }
    pane.gives("cmd //c echo native", &["native"], 0);
    pane.gives(
        "cmd //c 'echo no line end>nul& <nul set /p=half'",
        &["half"],
        1,
    );
    let version = pane.answer("git --version");
    assert!(version.starts_with("git version"), "{version}");
}

#[test]
fn the_folder_is_told_the_way_windows_writes_it() {
    let pane = Start::new().open();
    let folder = |path: &str| PathBuf::from(path);
    let cwd = || PathBuf::from(pane.terminal.lock().cwd());
    let scratch = real(&pane.scratch);
    assert_eq!(real(cwd()), scratch.join("casa de Ana Ñandú"));
    for name in ["with spaces", "ñandú é", "a & b", "it's (1) $x", "漢字"] {
        let path = scratch.join(name);
        std::fs::create_dir_all(&path).unwrap();
        pane.run(&format!("cd \"{}\"", slashes(&path).replace('$', "\\$")));
        assert_eq!(cwd(), path, "{}", pane.shown());
        pane.run("cd ..");
        assert_eq!(cwd(), scratch);
    }
    for (go, place) in [
        ("cd /", git_root()),
        ("cd /usr/bin", git_root().join(r"usr\bin")),
        ("cd /etc", git_root().join("etc")),
        ("cd /c", folder(r"C:\")),
        ("cd /c/Windows", folder(r"C:\Windows")),
        ("cd 'C:\\Windows\\System32'", folder(r"C:\Windows\System32")),
        (
            "cd //localhost/c$/Windows",
            folder(r"\\localhost\c$\Windows"),
        ),
    ] {
        pane.run(go);
        assert_eq!(cwd(), place, "{go}: {}", pane.shown());
    }
    pane.run("cd /tmp");
    assert_eq!(real(cwd()), real(std::env::temp_dir()));
    let mut start = Start::new();
    start.folder = Some(scratch.join("a & b"));
    let other = start.open();
    assert_eq!(
        PathBuf::from(other.terminal.lock().cwd()),
        scratch.join("a & b")
    );
    other.gives("basename \"$PWD\"", &["a & b"], 0);
}

#[test]
fn a_full_screen_program_of_git_leaves_the_pane_as_it_was() {
    let mut start = Start::new();
    let folder = std::env::temp_dir().join(format!("rustle-log-{}", std::process::id()));
    repository(&folder, 80);
    start.folder = Some(folder.clone());
    let pane = start.open();
    let shows = |text: &str| {
        pane.wait(text, |terminal| {
            (0..terminal.size().rows).any(|row| terminal.row_text(row).contains(text))
        });
    };
    let before = pane.count();
    pane.submit("git log");
    shows("commit number 79");
    pane.resize((110, 40));
    pane.press(b" ");
    shows("commit number 70");
    pane.press(b"q");
    assert_eq!(
        pane.finish(before)[0].info.exit,
        Some(0),
        "{}",
        pane.shown()
    );
    let before = pane.count();
    pane.submit("vim -u NONE notes.txt");
    pane.wait("vim", |terminal| terminal.modes().alt_screen);
    pane.resize((100, 30));
    pane.press("iwritten in vim ñ €".as_bytes());
    shows("written in vim ñ €");
    pane.press(b"\x1b");
    thread::sleep(Duration::from_millis(300));
    pane.press(b":wq\r");
    let blocks = pane.finish(before);
    assert_eq!(blocks[0].info.exit, Some(0));
    assert_eq!(texts(&blocks[0]), [""; 0]);
    pane.gives("cat notes.txt", &["written in vim ñ €"], 0);
    let before = pane.count();
    pane.submit("vim -u NONE");
    pane.wait("vim again", |terminal| terminal.modes().alt_screen);
    let killed = Command::new("taskkill")
        .args(["/F", "/IM", "vim.exe"])
        .output()
        .unwrap();
    assert!(killed.status.success(), "{killed:?}");
    let blocks = pane.finish(before);
    assert_ne!(blocks[0].info.exit, Some(0));
    assert!(!pane.terminal.lock().modes().alt_screen);
    pane.gives("echo after", &["after"], 0);
    drop(pane);
    std::fs::remove_dir_all(&folder).ok();
}

#[test]
fn a_python_prompt_takes_its_lines_and_gives_the_rest_back() {
    let python = Command::new("python").arg("--version").output();
    if !python.is_ok_and(|output| output.status.success()) {
        println!("not run, Python is missing");
        return;
    }
    let pane = Start::new().open();
    let before = pane.count();
    pane.submit("python -q");
    let ends = |text: &'static str| {
        move |terminal: &Terminal| {
            let lines = terminal.live_lines();
            lines.iter().any(|line| line.trim_end().ends_with(text))
        }
    };
    pane.wait("Python's prompt", ends(">>>"));
    pane.press("print('ñ' * 3)\r".as_bytes());
    pane.wait("Python's answer", ends("ñññ"));
    pane.press(b"raise SystemExit(4)\r");
    assert_eq!(pane.finish(before)[0].info.exit, Some(4));
    pane.gives("python -c 'print(input())' <<< hi", &["hi"], 0);
}

#[test]
fn the_prompt_of_git_for_windows_and_a_lone_bashrc_work() {
    let folder = std::env::temp_dir().join(format!("rustle-prompt-{}", std::process::id()));
    repository(&folder, 1);
    let own = "PROMPT_COMMAND='__git_ps1 \"\\w\" \"\\\\\\$ \"'; GIT_PS1_SHOWDIRTYSTATE=1";
    for (name, text) in [
        (".bashrc", "alias hey='echo from the rc'"),
        (
            ".bash_profile",
            ". /etc/profile.d/git-prompt.sh; alias hey='echo from the rc'",
        ),
        (".profile", "alias hey='echo from the rc'"),
        (
            ".bash_profile",
            &format!("alias hey='echo from the rc'; {own}"),
        ),
    ] {
        let mut start = Start::new();
        let files = [(name, text)];
        start.files = &files;
        start.folder = Some(folder.clone());
        let pane = start.open();
        pane.gives("hey", &["from the rc"], 0);
        assert_eq!(exit_of(&pane, "(exit 3)"), Some(3), "{name}");
        pane.gives("git symbolic-ref --short HEAD", &["trunk"], 0);
    }
    std::fs::remove_dir_all(&folder).ok();
}

#[test]
fn both_screens_are_the_same_at_every_prompt() {
    let name = format!("rustle-watch-{}", std::process::id());
    let (watch, args, (variable, words)) = probe::command(&format!("watch {name}"));
    let mut start = Start::new();
    let env = [(variable.as_str(), words.as_str())];
    start.env = &env;
    let pane = start.open();
    pane.run(&format!(
        "'{}' {} >/dev/null 2>&1 </dev/null & disown",
        slashes(&watch),
        args.join(" ")
    ));
    for number in 0..PROMPTS {
        let text = match number % 8 {
            0 => format!("seq {}", number + 1),
            1 => "printf 'no end'".to_string(),
            2 => "echo ñandú 漢字 🙂".to_string(),
            3 => "cmd //c echo native".to_string(),
            4 => "nosuchcommand".to_string(),
            5 => "fi".to_string(),
            6 => "echo one\necho two".to_string(),
            _ => "printf '\\033[?1049h\\033[5;5Hinside'; sh -c 'kill -9 $$'".to_string(),
        };
        pane.run(&text);
        let (host, cursor) = probe::watched(&name);
        assert_eq!(pane.screen(), host, "after {text:?}");
        let own = pane.terminal.lock().cursor_position();
        assert_eq!(cursor, (own.column, own.row), "after {text:?}");
    }
    assert_eq!(commands(&pane).len(), PROMPTS + 1);
    probe::stop_watching(&name);
}

#[test]
fn a_closed_pane_ends_what_ran_in_it() {
    let name = format!("rustle-closed-{}", std::process::id());
    let (clock, args, (variable, words)) = probe::command(&format!("clock {name}"));
    let mut start = Start::new();
    let env = [(variable.as_str(), words.as_str())];
    start.env = &env;
    let pane = start.open();
    pane.submit(&format!("'{}' {}", slashes(&clock), args.join(" ")));
    let written = || std::fs::metadata(probe::clock_file(&name)).map_or(0, |file| file.len());
    let begun = Instant::now();
    while written() < 20 {
        assert!(begun.elapsed() < LIMIT, "{}", pane.shown());
        thread::sleep(Duration::from_millis(20));
    }
    drop(pane);
    thread::sleep(Duration::from_secs(3));
    let last = written();
    thread::sleep(Duration::from_secs(1));
    assert_eq!(written(), last, "the program goes on");
    std::fs::remove_file(probe::clock_file(&name)).ok();
}

#[test]
fn the_integration_adds_little_to_a_prompt() {
    let profile = "PS1='<\\#>'; many() { :; }; alias ll='ls -l'";
    let mut plain = Start::with(profile);
    plain.integrated = false;
    let plain = plain.launch();
    let answered = |number: usize| {
        let wanted = format!("<{number}>");
        move |terminal: &Terminal| {
            let place = terminal.cursor_position();
            terminal.row_text(place.row).trim_end() == wanted
        }
    };
    plain.wait("the usual prompt", answered(1));
    let without: Vec<Duration> = (2..MEASURED + 2)
        .map(|number| {
            let begun = Instant::now();
            plain.press(b":\r");
            plain.wait("the next prompt", answered(number));
            begun.elapsed()
        })
        .collect();
    let pane = Start::with(profile).open();
    let timed = |text: &str| {
        let begun = Instant::now();
        pane.run(text);
        begun.elapsed()
    };
    let with: Vec<Duration> = (0..MEASURED).map(|_| timed(":")).collect();
    let folders: Vec<Duration> = (0..MEASURED)
        .map(|number| timed(["cd /c/Windows", "cd /usr/bin"][number % 2]))
        .collect();
    let (without, with, folders) = (median(without), median(with), median(folders));
    println!(
        "a prompt takes {without:?} without the integration, {with:?} with it and {folders:?} in a new folder"
    );
    assert!(with.saturating_sub(without) <= COSTLIEST);
    assert!(folders.saturating_sub(without) <= COSTLIEST);
}

#[test]
fn no_line_is_lost_beside_a_change_of_size() {
    let mut lost = 0;
    let mut sent = 0;
    let per_pane = ROUNDS / 4;
    let run = |pane: &Pane, number: usize, sent: &mut usize, lost: &mut usize| {
        let size = SIZES[number % SIZES.len()];
        let text = format!("echo '{} {number}'", LINES[number % LINES.len()]);
        let before = pane.count();
        let started = |terminal: &Terminal| {
            terminal.phase() == Some(Phase::Running) || terminal.blocks().len() > before
        };
        match number % 3 {
            0 => {
                pane.resize(size);
                pane.submit(&text);
            }
            1 => {
                pane.submit(&text);
                pane.wait("the start", started);
                pane.resize(size);
            }
            _ => {
                pane.resize((size.0 + 3, size.1 + 2));
                pane.resize(size);
                pane.submit(&text);
                pane.wait("the start", started);
                pane.resize((size.0 + 1, size.1));
            }
        }
        *sent += 1;
        let blocks = pane.finish(before);
        let wanted = format!("{} {number}", LINES[number % LINES.len()]);
        if blocks.len() != 1 || texts(&blocks[0]) != [wanted.as_str()] {
            println!("round {number}: {}", pane.shown());
            *lost += 1;
        }
    };
    thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|worker| {
                scope.spawn(move || {
                    let pane = Start::new().open();
                    let (mut sent, mut lost) = (0, 0);
                    for number in 0..per_pane {
                        run(&pane, worker * per_pane + number, &mut sent, &mut lost);
                    }
                    (sent, lost)
                })
            })
            .collect();
        for worker in workers {
            let (its_sent, its_lost) = worker.join().unwrap();
            sent += its_sent;
            lost += its_lost;
        }
    });
    println!("{sent} lines beside a change of size, {lost} lost");
    assert_eq!(lost, 0);
}
