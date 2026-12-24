#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/bash.rs"]
#[allow(dead_code)]
mod bash;
#[path = "support/console_host.rs"]
mod console_host;
#[path = "support/pane.rs"]
#[allow(dead_code)]
mod pane;

use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;

use bash::Start;

fn program() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap()).join(r"Git\bin\bash.exe")
}

#[test]
fn drains() {
    let mut start = Start::with("PS1='$ '");
    start.integrated = false;
    let pane = start.launch();
    thread::sleep(Duration::from_secs(3));
    for (number, drain) in [
        "read -r -s -d '' -t 0.01 rest",
        "read -r -s -d '' -t 0.05 rest",
        "read -r -s -d '' -t 0.2 rest",
        "read -r -s -d '' -t 1 rest",
        "read -r -s -t 0.2 rest",
        "read -r -s -N 100 -t 0.2 rest",
        "read -t 0; echo $?; read -r -s -d '' -t 0.2 rest",
        "sleep 0.2; read -r -s -d '' -t 0.01 rest",
        "rest=$(stty -icanon min 0 time 1; cat; stty icanon)",
        "stty -icanon; read -r -s -d '' -t 0.05 rest; stty icanon",
    ]
    .into_iter()
    .enumerate()
    {
        let file = pane.scratch.join(format!("drain-{number}.txt"));
        let place = file.to_string_lossy().replace('\\', "/");
        let text = format!(
            "read -s -t 1 x; a=$? t0=$EPOCHREALTIME; {drain}; echo \"$a $? $t0 $EPOCHREALTIME <$x> <$rest>\" > '{place}'\r"
        );
        pane.press(text.as_bytes());
        thread::sleep(Duration::from_millis(500));
        pane.press(b"hunter2");
        thread::sleep(Duration::from_secs(3));
        println!("{drain}: {:?}", std::fs::read_to_string(&file));
        pane.press(b"\x15");
        thread::sleep(Duration::from_millis(300));
    }
}

#[test]
fn killed() {
    for integrated in [false, true] {
        let mut start = Start::with("PS1='$ '");
        start.integrated = integrated;
        let pane = start.launch();
        thread::sleep(Duration::from_secs(3));
        for (name, line) in [
            ("sleep.exe", "sleep 100"),
            ("vim.exe", "vim -u NONE"),
            ("less.exe", "less /etc/profile"),
            ("ping.exe", "ping -t 127.0.0.1"),
        ] {
            let file = pane.scratch.join("code.txt");
            let place = file.to_string_lossy().replace('\\', "/");
            let text = format!("{line}; echo \"code $?\" > '{place}'");
            if integrated {
                pane.submit(&text);
            } else {
                pane.press(format!("{text}\r").as_bytes());
            }
            thread::sleep(Duration::from_secs(2));
            let list = Command::new("tasklist")
                .args(["/FI", &format!("IMAGENAME eq {name}")])
                .output()
                .unwrap();
            println!("{}", String::from_utf8_lossy(&list.stdout));
            let killed = Command::new("taskkill").args(["/F", "/IM", name]).output();
            println!("{killed:?}");
            thread::sleep(Duration::from_secs(2));
            println!("{integrated} {line}: {:?}", std::fs::read_to_string(&file));
            std::fs::remove_file(&file).ok();
        }
    }
}

#[test]
fn trace() {
    let pane = Start::new().open();
    let file = pane.scratch.join("trace.txt");
    let place = file.to_string_lossy().replace('\\', "/");
    pane.run(&format!(
        "exec 9>'{place}'; BASH_XTRACEFD=9; PS4='+$EPOCHREALTIME '"
    ));
    pane.run("set -x");
    for _ in 0..3 {
        pane.run(":");
    }
    pane.run("cd /c/Windows");
    pane.run("set +x");
    println!("{}", std::fs::read_to_string(&file).unwrap());
}
