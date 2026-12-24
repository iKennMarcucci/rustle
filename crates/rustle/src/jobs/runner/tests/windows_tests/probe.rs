#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, exit};
use std::thread;
use std::time::Duration;

use rustle_jobs::StepShell;

const ENTRY: &str = "jobs::runner::tests::windows_tests::probe::probe_entry";
const FLAGS: [&str; 4] = ["--exact", "--nocapture", "--test-threads=1", "--"];
const TICK: Duration = Duration::from_millis(50);
const LONG: Duration = Duration::from_secs(120);

/// Writes the command that makes this very program act as a probe.
///
/// # Arguments
/// * `shell` - The shell that reads the command.
/// * `words` - What the probe does.
///
/// # Returns
/// The command.
pub fn line(shell: StepShell, words: &str) -> String {
    let program = std::env::current_exe().unwrap();
    let program = program.to_string_lossy();
    let program = match shell {
        StepShell::PowerShell | StepShell::WindowsPowerShell => format!("& '{program}'"),
        StepShell::CommandPrompt => format!("\"{program}\""),
        StepShell::GitBash => format!("'{}'", program.replace('\\', "/")),
    };
    format!("{program} {ENTRY} {} {words}", FLAGS.join(" "))
}

/// Drops what the test harness prints before a probe.
///
/// # Arguments
/// * `lines` - A block's lines.
///
/// # Returns
/// The probe's own lines.
pub fn said(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .map(|line| line.trim_end().to_string())
        .filter(|line| !line.is_empty() && line != "running 1 test")
        .filter(|line| !line.starts_with(&format!("test {ENTRY}")))
        .collect()
}

#[test]
fn probe_entry() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [entry, _, _, _, _, words @ ..] = args.as_slice() else {
        return;
    };
    if entry != ENTRY {
        return;
    }
    println!();
    act(words);
    exit(0);
}

/// Does what the words say.
///
/// # Arguments
/// * `words` - The words after the harness's own.
fn act(words: &[String]) {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["exit", code] => exit(code.parse().unwrap()),
        ["args", rest @ ..] => rest.iter().for_each(|word| println!("{word}")),
        ["show", names @ ..] => show(names),
        ["same", name, given] => {
            let own = std::env::var(name).unwrap();
            let verdict = if own == *given { "same" } else { "different" };
            println!("{verdict}");
        }
        ["count", enough] => count(enough.parse().unwrap()),
        ["ask"] => ask(),
        ["wait", name, ..] => {
            File::create("waits").unwrap();
            while !Path::new(name).exists() {
                thread::sleep(TICK);
            }
        }
        ["tick"] => {
            for tick in 0..=u32::MAX {
                println!("tick {tick}");
                thread::sleep(TICK);
            }
        }
        ["stay", name] => stay(name),
        ["family"] => {
            start_others();
            stay("parent");
        }
        ["leave"] => {
            start_others();
            for name in ["attached", "windowed"] {
                while !Path::new(name).exists() {
                    thread::sleep(TICK);
                }
            }
        }
        ["modes"] => {
            print!("kept\r\n\x1b[?1049h\x1b[?1000h\x1b[?2004h\x1b[?1hfull screen");
            io::stdout().flush().unwrap();
            thread::sleep(TICK);
        }
        _ => panic!("{words:?}"),
    }
}

/// Prints variables and the folder the probe runs in.
///
/// # Arguments
/// * `names` - The variables.
fn show(names: &[&str]) {
    for name in names {
        match std::env::var(name) {
            Ok(value) => println!("{name}={value}"),
            Err(_) => println!("{name} unset"),
        }
    }
    println!("in {}", std::env::current_dir().unwrap().display());
}

/// Fails until it has run a number of times in this folder.
///
/// # Arguments
/// * `enough` - The run that works.
fn count(enough: usize) {
    let runs = fs::read_to_string("count").unwrap_or_default().len() + 1;
    fs::write("count", ".".repeat(runs)).unwrap();
    println!("attempt {runs}");
    exit(i32::from(runs < enough));
}

/// Asks for a name and greets.
fn ask() {
    println!("name?");
    let mut name = String::new();
    io::stdin().read_line(&mut name).unwrap();
    println!("hello {}", name.trim());
}

/// Writes its id to a file and stays.
///
/// # Arguments
/// * `name` - The file.
fn stay(name: &str) {
    fs::write(name, format!("{};", std::process::id())).unwrap();
    thread::sleep(LONG);
}

/// Starts a probe in this console and, with `start`, one in a window of its own.
fn start_others() {
    let program = std::env::current_exe().unwrap();
    let start = |command: &mut Command, name: &str| {
        let command = command.arg(ENTRY).args(FLAGS).args(["stay", name]);
        assert!(command.spawn().is_ok(), "{name}");
    };
    start(&mut Command::new(&program), "attached");
    let mut own_window = Command::new("cmd");
    own_window
        .args(["/d", "/c", "start", "", "/min"])
        .arg(&program);
    start(&mut own_window, "windowed");
}
