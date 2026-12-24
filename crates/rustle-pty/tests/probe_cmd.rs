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

use std::thread;
use std::time::Duration;

use cmd_pane::{CmdPane, CmdStart};
use pane::NONCE;

const SCENES: [(&str, &[&str]); 27] = [
    ("prompt mine$G", &["dir /b sub\r", "%RUSTLE_R%\r"]),
    ("@echo off", &["cd sub\r", "echo on\r"]),
    ("echo off", &["echo x\r", "echo on\r"]),
    ("sets.bat", &["dir /b sub\r", "back.bat\r"]),
    ("call sets.bat", &["dir /b sub\r", "back.bat\r"]),
    ("call sets.bat & echo more", &["dir /b sub\r"]),
    ("call echo called", &[]),
    ("call quiet.bat", &[]),
    ("quiet.bat", &[]),
    ("waits.bat", &[" ", "kenn\r"]),
    ("asks.bat", &["yes\r"]),
    ("call asks.bat", &["yes\r"]),
    ("set /p A=Question?", &["yes\r"]),
    ("set /p A=One? & set /p B=Two?", &["yes\r", "no\r"]),
    ("if 1==1 set /p A=Question?", &["yes\r"]),
    ("for %i in (a b) do @set /p A=Question?", &["yes\r", "no\r"]),
    ("(set /p A=Question?)", &["yes\r"]),
    ("pause", &["\r"]),
    ("dir /b | more", &[]),
    ("type three.txt | find \"two\"", &[]),
    (
        "powershell -NoProfile -Command \"$Host.UI.RawUI.WindowTitle='other'; Read-Host\"",
        &["yes\r"],
    ),
    ("cmd /d /q", &["echo x\r", "exit\r"]),
    ("cmd /d", &["exit\r"]),
    ("title mine", &[]),
    (
        "title mine&prompt mine$G",
        &["title other\r", "dir /b sub\r"],
    ),
    ("powershell -NoProfile -Command Read-Host", &["yes\r"]),
    ("copy con made.txt", &["one\r", "\u{1a}\r"]),
];

fn read(pane: &CmdPane) -> usize {
    pane.console
        .reads
        .lock()
        .unwrap()
        .iter()
        .map(Vec::len)
        .sum()
}

fn told(pane: &CmdPane, from: usize) -> String {
    let bytes = pane.console.reads.lock().unwrap().concat();
    let text = String::from_utf8_lossy(&bytes[from..]).replace(NONCE, "N");
    text.replace("\x1b[?1049l\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1l\x1b[?66l\x1b[?25h\x1b[m\x1b[r", "<RESET>")
        .replace("\u{2190}[?1049l\u{2190}[?9l\u{2190}[?1000l\u{2190}[?1002l\u{2190}[?1003l\u{2190}[?1005l\u{2190}[?1006l\u{2190}[?1l\u{2190}[?66l\u{2190}[?25h\u{2190}[m\u{2190}[r", "<R>")
        .replace("Administrator: C:\\Windows\\System32\\cmd.exe", "BASE")
}

#[test]
fn look_at_what_the_host_says() {
    for (line, answers) in SCENES {
        let pane = CmdStart::default().open();
        std::fs::write(pane.folder.join("sets.bat"), "@set RUSTLE_KEEP=%PROMPT%\r\n@set PROMPT=mine$G\r\n").unwrap();
        std::fs::write(pane.folder.join("back.bat"), "@set PROMPT=%RUSTLE_KEEP%\r\n").unwrap();
        println!("=== {line}");
        let mut from = read(&pane);
        pane.submit(line);
        thread::sleep(Duration::from_millis(2_500));
        println!("  start: {:?}", told(&pane, from));
        for keys in answers {
            from = read(&pane);
            let sent = pane.press(keys.as_bytes());
            thread::sleep(Duration::from_millis(1_500));
            println!("  {keys:?} {sent}: {:?}", told(&pane, from));
        }
        println!("  {}", pane.shown());
    }
}
