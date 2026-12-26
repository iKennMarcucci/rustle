use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use super::*;

const ROUNDS_VARIABLE: &str = "TESTED_ROUNDS";
const ROUNDS: usize = 40;
const PANES: usize = 4;
const ENOUGH: usize = 25;
const PATIENCE: Duration = Duration::from_secs(10);
const KEY: Duration = Duration::from_millis(8);
const SIZES: [(u16, u16); 2] = [(90, 28), (100, 30)];
const PROGRAM: &str = "perl -e '$|=1; print qq(up\\n); sleep 600'";

type Wrong = Option<String>;

fn play(shape: &str, round: impl Fn(&mut Rig, usize) -> Wrong + Sync) {
    let rounds = std::env::var(ROUNDS_VARIABLE).map_or(ROUNDS, |text| text.parse().unwrap());
    let began = Instant::now();
    let next = AtomicUsize::new(0);
    let wrong = Mutex::new(Vec::new());
    let slowest = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..PANES {
            scope.spawn(|| {
                let mut rig = open(Start::Bash, "");
                while wrong.lock().unwrap().len() < ENOUGH {
                    let number = next.fetch_add(1, Ordering::Relaxed);
                    if number >= rounds {
                        break;
                    }
                    let asked = Instant::now();
                    let told = catch_unwind(AssertUnwindSafe(|| round(&mut rig, number)))
                        .unwrap_or_else(|_| Some("it stood still".to_string()));
                    let took = asked.elapsed().as_millis() as usize;
                    slowest.fetch_max(took, Ordering::Relaxed);
                    if let Some(told) = told {
                        wrong
                            .lock()
                            .unwrap()
                            .push(format!("round {number}: {told}"));
                        rig = open(Start::Bash, "");
                    }
                }
            });
        }
    });
    let wrong = wrong.into_inner().unwrap();
    let played = next.into_inner().min(rounds);
    println!(
        "\n{shape}: {} of {played} rounds wrong, the slowest took {} ms, {} s in all",
        wrong.len(),
        slowest.into_inner(),
        began.elapsed().as_secs()
    );
    assert!(wrong.is_empty(), "{shape}: {wrong:#?}");
}

fn told(rig: &mut Rig, before: usize, lines: &[Ran]) -> Wrong {
    let came = rig.settle(PATIENCE, |rig| {
        rig.terminal().editing() && commands(&rig.blocks()) >= before + lines.len()
    });
    let done = titled(rig).split_off(before);
    let left = rig.command.buffer().text().to_string();
    if came && done == lines && left.is_empty() {
        return None;
    }
    let terminal = rig.terminal();
    Some(format!(
        "{} {done:?}, in the editor {left:?}, {:?} {:?}",
        if came { "ran" } else { "no prompt after" },
        terminal.phase(),
        terminal.live_lines()
    ))
}

fn type_behind(rig: &mut Rig, line: &str, round: usize) {
    thread::sleep(Duration::from_millis((round % 16 * 4) as u64));
    for letter in line.chars().chain(['\r']) {
        rig.press(&letter.to_string());
        thread::sleep(KEY * (round / 16 % 2) as u32);
    }
}

fn last_is_whole(rig: &mut Rig, line: &str, output: &str) -> Wrong {
    let came = rig.settle(PATIENCE, |rig| {
        let last = titled(rig).pop();
        rig.terminal().editing() && last.is_some_and(|(text, _)| text == line)
    });
    let last = titled(rig).pop();
    let whole = last
        .as_ref()
        .is_some_and(|(_, lines)| lines.iter().any(|shown| shown == output));
    let (left, terminal) = (rig.command.buffer().text(), rig.terminal());
    (!came || !whole).then(|| {
        let (phase, shown) = (terminal.phase(), terminal.live_lines());
        format!("{last:?} instead of {line:?}, in the editor {left:?}, {phase:?} {shown:?}")
    })
}

fn after_a_signal(rig: &mut Rig, key: &str, round: usize) -> Wrong {
    rig.enter_line(PROGRAM);
    rig.until("the program", |rig| {
        rig.runs(PROGRAM) && rig.terminal().live_lines() == ["up"]
    });
    thread::sleep(Duration::from_millis((round * 7 % 50) as u64));
    let line = format!("kill -9 %% 2> /dev/null; echo after {round}");
    if round.is_multiple_of(5) {
        rig.send(format!("{key}{line}\r").as_bytes());
    } else {
        rig.press(key);
        type_behind(rig, &line, round);
    }
    last_is_whole(rig, &line, &format!("after {round}"))
}

fn after_an_early_signal(rig: &mut Rig, round: usize) -> Wrong {
    rig.enter_line("sleep 2");
    let gap = Duration::from_millis((round * 7 % 200) as u64);
    if round % 4 < 2 {
        rig.settle(gap, |_| false);
    } else {
        thread::sleep(gap);
    }
    rig.press_unpumped("\x03");
    let line = format!("echo after {round}");
    type_behind(rig, &line, round);
    last_is_whole(rig, &line, &format!("after {round}"))
}

#[test]
fn a_line_typed_right_after_ctrl_c_runs_whole() {
    play("typed after Ctrl+C", |rig, round| {
        if round.is_multiple_of(2) {
            after_a_signal(rig, "\x03", round)
        } else {
            after_an_early_signal(rig, round)
        }
    });
}

#[test]
fn a_line_typed_right_after_a_key_that_suspends_or_quits_runs_whole() {
    let mut rig = open(Start::Bash, "");
    for round in 0..ROUNDS {
        let key = ["\x1a", "\x1c"][round % 2];
        assert_eq!(after_a_signal(&mut rig, key, round), None);
    }
}

#[test]
fn a_line_typed_behind_another_runs_with_its_letters_in_order() {
    play("typed behind a line", |rig, round| {
        let before = commands(&rig.blocks());
        let first = format!("first={round}");
        let second = "echo \"$first, two\" 'three | four'; true";
        rig.enter_line(&first);
        for (place, letter) in second.chars().chain(['\r']).enumerate() {
            if place % (1 + round % 5) == 0 {
                rig.press(&letter.to_string());
            } else {
                rig.press_unpumped(&letter.to_string());
            }
            thread::sleep(KEY);
        }
        let shown = format!("{round}, two three | four");
        told(rig, before, &[ran(&first, &[]), ran(second, &[&shown])])
    });
}

#[test]
fn the_prompt_comes_back_when_the_size_changes_right_after_a_line() {
    play("a new size after Enter", |rig, round| {
        let before = commands(&rig.blocks());
        let line = format!("echo line {round}");
        rig.enter_line(&line);
        if round % 2 == 0 {
            rig.see("the end of the line", |terminal| {
                terminal.reads_ahead() || terminal.editing()
            });
            thread::sleep(Duration::from_micros(200) * (round as u32 / 2 % 20));
            rig.pump();
        } else {
            let gap = Duration::from_millis((round / 2 % 60) as u64);
            rig.settle(gap, |_| false);
        }
        let narrow = rig.terminal().size().columns == SIZES[0].0;
        rig.lay_out(SIZES[usize::from(narrow)]);
        let shown = format!("line {round}");
        told(rig, before, &[ran(&line, &[&shown])])
            .or_else(|| (!rig.settle(SOON, Rig::has_its_size)).then(|| "no new size".into()))
    });
}
