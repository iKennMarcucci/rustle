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
        "printf '\\e[5n'; read -r -s -d n -t 1 rest",
        "printf '\\e[6n'; read -r -s -d R -t 1 rest",
        "printf '\\e[c'; read -r -s -d c -t 1 rest",
        "printf '\\e]7777;%s;U;\\a' x; read -r -s -d '~' -t 1 rest",
        "read -r -s -n 1 -t 0.2 one; read -r -s -d '' -t 0.2 rest",
        "perl -MPOSIX -e 'POSIX::tcflush(0, TCIFLUSH)'; read -r -s -d '' -t 0.2 rest",
        "stty raw -echo; read -r -s -d '' -t 0.2 rest; stty sane",
    ]
    .into_iter()
    .enumerate()
    {
        let file = pane.scratch.join(format!("drain-{number}.txt"));
        let place = file.to_string_lossy().replace('\\', "/");
        let text = format!(
            "read -s -t 1 x; a=$? t0=$EPOCHREALTIME; {drain}; echo \"$a $? $t0 $EPOCHREALTIME <$x> <${{rest@Q}}>\" > '{place}'\r"
        );
        pane.press(text.as_bytes());
        thread::sleep(Duration::from_millis(500));
        pane.press(b"hunter2");
        thread::sleep(Duration::from_secs(3));
        println!("{drain}: {:?}", std::fs::read_to_string(&file));
        println!("left: {}", pane.shown());
        pane.press(b"\x15");
        thread::sleep(Duration::from_millis(300));
    }
}
