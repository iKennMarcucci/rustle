#[cfg(windows)]
#[path = "../../../../rustle-pty/tests/support/console_host.rs"]
mod console_host;
mod rig;

use std::thread;
use std::time::Duration;

use rustle_term::Phase;

use rig::{Rig, SHELLS, Start};

const LINE: &str = "echo hi";
const PROMPT: Duration = Duration::from_secs(40);
const RUN: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy)]
enum Prompt {
    OfASilentProfile,
    OfAProfileThatPrints,
    AfterACommand,
}

#[derive(Debug, Clone, Copy)]
enum Pace {
    AtOnce,
    AfterThePrompt,
    AfterMilliseconds(u64),
}

fn gated(prompt: Prompt, start: Start) -> Rig {
    let kind = start.kind();
    let gate = |rig: &std::path::Path| rig::wait_for_gate(kind, rig);
    match prompt {
        Prompt::OfASilentProfile => Rig::launch(start, gate),
        Prompt::OfAProfileThatPrints => {
            Rig::launch(start, |folder| format!("echo loading; {}", gate(folder)))
        }
        Prompt::AfterACommand => {
            let mut rig = Rig::launch(start, |_| String::new());
            assert!(rig.settle(PROMPT, |rig| rig.terminal().editing()));
            let text = gate(rig.folder());
            rig.press(&text);
            rig.press("\r");
            assert!(rig.settle(PROMPT, |rig| {
                rig.terminal().phase() == Some(Phase::Running)
            }));
            rig
        }
    }
}

fn typed_across(rig: &mut Rig, line: &str, at: usize, pace: Pace) -> Vec<String> {
    let keys: Vec<String> = line.chars().chain(['\r']).map(String::from).collect();
    let before = rig.commands().len();
    for index in 0..=keys.len() {
        if index == at {
            thread::sleep(Duration::from_millis(30));
            rig.open_gate();
            match pace {
                Pace::AtOnce => {}
                Pace::AfterThePrompt => assert!(rig.settle(PROMPT, |rig| {
                    rig.terminal().editing() || rig.commands().iter().any(|text| text == line)
                })),
                Pace::AfterMilliseconds(wait) => thread::sleep(Duration::from_millis(wait)),
            }
        }
        if let Some(key) = keys.get(index) {
            rig.press(key);
        }
    }
    rig.settle(PROMPT, |rig| {
        rig.terminal().editing() || rig.terminal().phase() == Some(Phase::Running)
    });
    rig.settle(RUN, |rig| {
        rig.commands().iter().any(|text| text == line) && rig.terminal().editing()
    });
    let gate = rig::wait_for_gate(rig.kind(), rig.folder());
    let ran = rig.commands().split_off(before).into_iter();
    ran.filter(|text| !text.is_empty() && *text != gate)
        .collect()
}

#[test]
fn a_line_typed_across_the_prompt_runs_once_and_whole() {
    let survey = |start: Start| {
        let mut wrong = Vec::new();
        for prompt in [
            Prompt::OfASilentProfile,
            Prompt::OfAProfileThatPrints,
            Prompt::AfterACommand,
        ] {
            for at in [0, 1, 5, 7, 8] {
                for pace in [
                    Pace::AtOnce,
                    Pace::AfterThePrompt,
                    Pace::AfterMilliseconds(3),
                ] {
                    let mut rig = gated(prompt, start);
                    let ran = typed_across(&mut rig, LINE, at, pace);
                    if ran != [LINE] {
                        let left = rig.command.buffer().text().to_string();
                        wrong.push(format!(
                            "{start:?} {prompt:?} prompt at {at} {pace:?}: ran {ran:?}, left {left:?}"
                        ));
                    }
                }
            }
        }
        wrong
    };
    let wrong: Vec<String> = thread::scope(|scope| {
        let runs = SHELLS.map(|start| scope.spawn(move || survey(start)));
        runs.into_iter()
            .flat_map(|run| run.join().unwrap())
            .collect()
    });
    assert!(
        wrong.is_empty(),
        "{} lines went wrong: {wrong:#?}",
        wrong.len()
    );
}
