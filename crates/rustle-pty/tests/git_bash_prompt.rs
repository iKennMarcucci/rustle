#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/bash.rs"]
mod bash;
#[path = "support/console_host.rs"]
mod console_host;
#[path = "support/pane.rs"]
#[allow(dead_code)]
mod pane;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use bash::Start;
use rustle_term::Terminal;

const COSTLIEST: Duration = Duration::from_millis(50);
const MEASURED: usize = 40;

fn program() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap()).join(r"Git\bin\bash.exe")
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort_unstable();
    times[times.len() / 2]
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
