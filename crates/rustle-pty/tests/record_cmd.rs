#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/cmd_pane.rs"]
#[allow(dead_code)]
mod cmd_pane;
#[path = "support/console_host.rs"]
mod console_host;
#[path = "support/pane.rs"]
#[allow(dead_code)]
mod pane;

use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use cmd_pane::{CmdPane, CmdStart};
use rustle_term::Terminal;

const FOLDER: &str = r"C:\rustle-fixture";
const CALM: Duration = Duration::from_millis(150);
const SCRIPT: [(&str, &[(&str, &str)]); 21] = [
    ("echo hello", &[]),
    ("cmd /c exit 3", &[]),
    ("echo %errorlevel%", &[]),
    ("loud.bat", &[]),
    ("if", &[]),
    ("inner.cmd", &[]),
    ("waits.bat", &[(">pause", " "), ("Your name:", "kenn\r")]),
    ("errors.bat", &[]),
    ("dir /b", &[]),
    ("long.bat", &[]),
    (
        "echo a line that is longer than the eighty columns of this window, so that it has to wrap on two rows",
        &[],
    ),
    ("echo ñ 漢字 🙂", &[]),
    ("ping -n 2 127.0.0.1", &[("TTL", "echo typed early\r")]),
    (
        "powershell -NoProfile -Command \"[Console]::Write([char]27 + '[31mred' + [char]27 + '[0m')\"",
        &[],
    ),
    (
        "powershell -NoProfile -Command \"[Console]::Write('left' + [char]27 + '[?1049h' + [char]27 + '[?1000h' + [char]27 + '[2Jinside')\"",
        &[],
    ),
    ("echo after the full screen", &[]),
    ("cd sub", &[]),
    ("| dir", &[]),
    ("cls", &[]),
    ("echo after cls", &[]),
    ("nosuchcommand", &[]),
];

fn output() -> PathBuf {
    let folder = PathBuf::from(std::env::var_os("RUSTLE_RECORDINGS").expect("where to record"));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

fn save(name: &str, pane: &CmdPane) {
    let bytes = pane.console.reads.lock().unwrap().concat();
    let text = String::from_utf8_lossy(&bytes).to_lowercase();
    for name in ["USERNAME", "COMPUTERNAME"] {
        let word = std::env::var(name).unwrap().to_lowercase();
        assert!(!text.contains(&word), "{name} is in the recording");
    }
    let steps: Vec<String> = pane
        .steps
        .lock()
        .unwrap()
        .iter()
        .map(|step| {
            format!(
                "{} {} {}",
                step.offset,
                step.what,
                step.text.escape_default()
            )
        })
        .collect();
    std::fs::write(output().join(format!("{name}.bin")), bytes).unwrap();
    std::fs::write(output().join(format!("{name}.steps")), steps.join("\n")).unwrap();
}

#[test]
#[ignore = "records fixtures from the real shell"]
fn record_a_session_with_the_hidden_line_on_and_off() {
    for (name, exit_codes) in [("cmd", true), ("cmd-without-codes", false)] {
        let pane = CmdStart {
            folder: Some(PathBuf::from(FOLDER)),
            exit_codes,
            size: (80, 24),
            ..CmdStart::default()
        }
        .open();
        for (text, answers) in SCRIPT {
            thread::sleep(CALM);
            pane.submit(text);
            for (shown, keys) in answers {
                pane.wait_text(shown);
                thread::sleep(CALM);
                assert!(pane.press(keys.as_bytes()));
            }
            pane.wait("the end of the command", Terminal::editing);
        }
        thread::sleep(CALM);
        save(name, &pane);
    }
}
