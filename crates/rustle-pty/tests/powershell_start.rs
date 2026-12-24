#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/console_host.rs"]
mod console_host;
#[path = "support/pane.rs"]
#[allow(dead_code)]
mod pane;

use std::time::{Duration, Instant};

use pane::{Edition, Start};

const STARTS: usize = 9;
const ADDED_AT_MOST: Duration = Duration::from_millis(150);

#[test]
fn the_integration_adds_little_to_the_first_prompt() {
    for edition in Edition::BOTH {
        let mut integrated = Start::new(edition);
        integrated.own_history = false;
        let mut plain = Start::new(edition);
        plain.own_history = false;
        plain.integrated = false;
        let mut times = [Vec::new(), Vec::new()];
        for _ in 0..STARTS {
            let begun = Instant::now();
            plain.launch().wait("the plain prompt", |terminal| {
                terminal
                    .live_lines()
                    .iter()
                    .any(|line| line.contains("PS "))
            });
            times[0].push(begun.elapsed());
            let begun = Instant::now();
            integrated.open();
            times[1].push(begun.elapsed());
        }
        let [plain, integrated] = times.map(|mut times| {
            times.sort_unstable();
            times[STARTS / 2]
        });
        let measured =
            format!("{edition:?}: first prompt {integrated:?}, of the bare shell {plain:?}");
        println!("{measured}");
        assert!(integrated <= plain + ADDED_AT_MOST, "{measured}");
    }
}
