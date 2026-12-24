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
fn interrupts() {
    for integrated in [false, true, false, true] {
        let mut start = Start::with("PS1='$ '");
        start.integrated = integrated;
        let pane = start.launch();
        thread::sleep(Duration::from_secs(3));
        let mut lost = Vec::new();
        for round in 0..40u64 {
            let file = pane.scratch.join(format!("ended-{round}"));
            let place = file.to_string_lossy().replace('\\', "/");
            let text = "while :; do sleep 0.1; done";
            if integrated {
                pane.submit(text);
            } else {
                pane.press(format!("{text}\r").as_bytes());
            }
            thread::sleep(Duration::from_millis(500 + round * 7));
            let ended = |pane: &pane::Pane| {
                if integrated {
                    return pane.holds(Duration::from_millis(1500), rustle_term::Terminal::editing);
                }
                thread::sleep(Duration::from_millis(500));
                pane.press(format!("echo > '{place}'\r").as_bytes());
                thread::sleep(Duration::from_millis(500));
                file.exists()
            };
            let mut pressed = 1;
            pane.press(b"\x03");
            while !ended(&pane) {
                pane.press(b"\x03");
                pressed += 1;
                assert!(pressed < 20);
            }
            if pressed > 1 {
                lost.push((round, pressed));
            }
        }
        println!(
            "integrated {integrated}: {} of 40 took more than one Ctrl+C: {lost:?}",
            lost.len()
        );
    }
}
