use std::thread;
use std::time::Duration;

use rustle_shell::ShellKind;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_C, VK_CONTROL};

use super::super::figures::Figure;
use super::super::meter::{Clock, chord};
use super::super::processes::Watched;
use super::bare::{STOPPED, STOPS};
use super::kit::TOOL;
use super::pane::{Pane, RESTS, forget, places, soon};
use super::pour::{ENDLESS, START};
use super::{Columns, Limit, Suite, median_and_worst};
use crate::util::XResult;

const ROUNDS: usize = 10;
const NOTES: &str = "endless.txt";
const BEGUN: &str = "command";
const EARLY_STEP: Duration = Duration::from_millis(50);
const START_LIMIT: Duration = Duration::from_secs(30);
const RUNS: Duration = Duration::from_millis(400);
const LONGER_EACH: Duration = Duration::from_millis(17);
const PRINTS: f64 = 300.0;
const PATIENCE: Duration = Duration::from_secs(3);
const MOST_PRESSES: usize = 5;
const SETTLES: Duration = Duration::from_millis(700);
const STILL: f64 = 300.0;
const OUTPUT: Limit = Limit {
    target: 100.0,
    runner: 200.0,
};
const FOX: &str = "the quick brown fox jumps over the lazy dog and runs away";
pub const POWERSHELL_FLOOD: &str =
    "while ($true) { 'the quick brown fox jumps over the lazy dog and runs away' }";
const BARE_NOTES: &str = "stops.txt";
const BARE_SIZE: &str = "81x35";

#[derive(Clone, Copy)]
struct Flood<'a> {
    line: &'a str,
    source: &'a str,
    noted: bool,
}

struct Round {
    presses: usize,
    command: Option<f64>,
    ended: Option<f64>,
    last_line: f64,
    prompt: Option<f64>,
}

/// Stops floods with Ctrl+C in every kind of pane: one of a program and one of the shell itself.
///
/// # Arguments
/// * `suite` - The run.
/// * `short` - Leaves out the plain terminal and the shell's own floods.
///
/// # Returns
/// The figures of each pane.
///
/// # Errors
/// Returns an error when a flood goes on or Rustle is no longer in front.
pub fn measure(suite: &Suite<'_>, short: bool) -> XResult<Columns> {
    let mut columns = Columns::default();
    for place in places() {
        if short && !place.blocks {
            continue;
        }
        let mut pane = Pane::open(suite, &place)?;
        let mut figures = stop(
            suite,
            &pane,
            Flood {
                line: &pane.line(&format!("pour {NOTES} {ENDLESS} plain")),
                source: "a program",
                noted: true,
            },
        )?;
        if !short {
            let line = match place.kind {
                ShellKind::Cmd => format!("for /L %i in (0,0,1) do @echo {FOX}"),
                ShellKind::Bash => format!("yes '{FOX}'"),
                _ => POWERSHELL_FLOOD.to_string(),
            };
            let own = Flood {
                line: &line,
                source: "the shell itself",
                noted: false,
            };
            figures.extend(stop(suite, &pane, own)?);
            if place.blocks {
                figures.push(stop_early(suite, &pane, own)?);
            }
            if place.kind == ShellKind::PowerShell {
                figures.push(on_bare_host(suite, &place.shell)?);
            }
        }
        pane.session.picture(&format!("stopped-{}", place.name))?;
        pane.close()?;
        columns.add(place.name, figures);
    }
    Ok(columns)
}

/// Presses Ctrl+C in the first moments after Enter, for a while.
pub fn probe(suite: &Suite<'_>) -> XResult<Columns> {
    let mut columns = Columns::default();
    let lines = [
        (
            ShellKind::Cmd,
            format!("for /L %i in (0,0,1) do @echo {FOX}"),
        ),
        (ShellKind::Cmd, "ping -n 60 127.0.0.1".to_string()),
        (ShellKind::Cmd, "ping -n 60 127.0.0.1 >nul".to_string()),
        (ShellKind::PowerShell, POWERSHELL_FLOOD.to_string()),
        (ShellKind::PowerShell, "ping -n 60 127.0.0.1".to_string()),
    ];
    for (kind, line) in &lines {
        for place in places()
            .iter()
            .filter(|place| place.kind == *kind && place.blocks)
        {
            let mut pane = Pane::open(suite, place)?;
            let flood = Flood {
                line,
                source: "a probe",
                noted: false,
            };
            let mut lost = Vec::new();
            for round in 0..60 {
                let after = Duration::from_millis(round as u64 * 3);
                let one = stop_once(suite, &pane, flood, round, Some(after))?;
                if one.presses > 1 {
                    lost.push((
                        after.as_millis(),
                        one.presses,
                        one.command.map(|at| at.round()),
                    ));
                }
            }
            println!(
                "probe: {} `{line}`: lost {} of 60: {lost:?}",
                place.name,
                lost.len()
            );
            pane.close()?;
            columns.add(place.name.clone(), Vec::new());
        }
    }
    Ok(columns)
}

/// Says how long after Enter the key comes that does not wait for the command to start.
///
/// # Arguments
/// * `round` - The round.
///
/// # Returns
/// From 50 to 500 ms.
pub fn early(round: usize) -> Duration {
    EARLY_STEP * (round % ROUNDS + 1) as u32
}

/// Stops the flood of PowerShell itself where nothing of Rustle but its console host takes part.
///
/// # Arguments
/// * `suite` - The run.
/// * `shell` - The id of the PowerShell.
///
/// # Returns
/// How often a single Ctrl+C was enough there.
///
/// # Errors
/// Returns an error when the shell does not flood or never stops.
fn on_bare_host(suite: &Suite<'_>, shell: &str) -> XResult<Figure> {
    let notes = suite.kit.file(BARE_NOTES);
    forget(&notes)?;
    suite
        .kit
        .on_bare_host(BARE_SIZE, BARE_NOTES, &[STOPS, shell])?;
    let said = Clock::since_1970().notes(&notes);
    let stopped = said.iter().find_map(|(_, note)| note.strip_prefix(STOPPED));
    let name = "Ctrl+C on a flood of the shell itself: pressed once on the bare host";
    let found = stopped.ok_or("the bare host noted nothing")?;
    Ok(Figure::plain(name, format!("was enough {found}")))
}

/// Stops the same flood ten times, once it runs.
///
/// # Arguments
/// * `suite` - The run.
/// * `pane` - The pane, at a prompt.
/// * `flood` - What prints without end.
///
/// # Returns
/// How long the output went on and when the next prompt came.
///
/// # Errors
/// Returns an error when it goes on or Rustle is no longer in front.
fn stop(suite: &Suite<'_>, pane: &Pane<'_>, flood: Flood<'_>) -> XResult<Vec<Figure>> {
    let rounds = (0..ROUNDS)
        .map(|round| stop_once(suite, pane, flood, round, None))
        .collect::<XResult<Vec<_>>>()?;
    let source = flood.source;
    let last = times(&rounds, |round| Some(round.last_line));
    let (middle, _) = median_and_worst(&last);
    let name = format!("Ctrl+C on a flood of {source}: last new line within 100 ms");
    let mut figures = vec![OUTPUT.judge(&name, middle, spread(&last))];
    let once = pressed_once(&rounds);
    let name = format!("Ctrl+C on a flood of {source}: pressed once");
    let found = format!("was enough {once} of {ROUNDS} times");
    figures.push(Figure::judged(&name, found, once == ROUNDS));
    if flood.noted {
        let ended = times(&rounds, |round| round.ended);
        let name = format!("Ctrl+C on a flood of {source}: the program is gone");
        figures.push(Figure::judged(&name, spread(&ended), ended.len() == ROUNDS));
    }
    let prompts = times(&rounds, |round| round.prompt);
    let name = format!("Ctrl+C on a flood of {source}: next prompt on the screen");
    figures.push(if pane.has_blocks() {
        Figure::judged(&name, spread(&prompts), prompts.len() == ROUNDS)
    } else {
        Figure::absent(&name, "a plain terminal does not tell its prompts")
    });
    Ok(figures)
}

/// Stops the same flood ten times soon after Enter, whether the shell has started the command or not.
///
/// # Arguments
/// * `suite` - The run.
/// * `pane` - The pane, at a prompt.
/// * `flood` - What prints without end.
///
/// # Returns
/// How often the first Ctrl+C was enough, and after how long it was not.
///
/// # Errors
/// Returns an error when the flood goes on or Rustle is no longer in front.
fn stop_early(suite: &Suite<'_>, pane: &Pane<'_>, flood: Flood<'_>) -> XResult<Figure> {
    let rounds = (0..ROUNDS)
        .map(|round| stop_once(suite, pane, flood, round, Some(early(round))))
        .collect::<XResult<Vec<_>>>()?;
    let once = pressed_once(&rounds);
    let lost: Vec<u128> = (0..ROUNDS)
        .filter(|round| rounds[*round].presses > 1)
        .map(|round| early(round).as_millis())
        .collect();
    let found = format!(
        "was enough {once} of {ROUNDS} times, lost {lost:?} ms after Enter; the command starts after {}",
        spread(&times(&rounds, |round| round.command))
    );
    Ok(Figure::judged(
        "Ctrl+C on a flood of the shell itself: pressed once 50 to 500 ms after Enter",
        found,
        once == ROUNDS,
    ))
}

/// Starts a flood and stops it.
///
/// # Arguments
/// * `suite` - The run.
/// * `pane` - The pane, at a prompt.
/// * `flood` - What prints without end.
/// * `round` - The round, whose first one types the line.
/// * `early` - How long after Enter the key comes, or `None` to wait until the flood runs.
///
/// # Returns
/// What happened.
///
/// # Errors
/// Returns an error when it never runs, goes on or Rustle is no longer in front.
fn stop_once(
    suite: &Suite<'_>,
    pane: &Pane<'_>,
    flood: Flood<'_>,
    round: usize,
    early: Option<Duration>,
) -> XResult<Round> {
    let notes = suite.kit.file(NOTES);
    forget(&notes)?;
    let before = pane.prompts();
    let entered = if round == 0 {
        pane.enter(flood.line)?
    } else {
        pane.again()?
    };
    if early.is_none() {
        soon("starting the flood", START_LIMIT, || {
            let said = pane.clock.notes(&notes);
            let runs = if flood.noted {
                said.iter().any(|(_, note)| note.starts_with(START))
            } else if pane.has_blocks() {
                !pane.events(BEGUN, entered).is_empty()
            } else {
                !pane.rests(RESTS)
            };
            Ok(runs.then_some(()))
        })?;
    }
    let watched = if flood.noted {
        let family = pane.session.app.family()?;
        let own = family.iter().find(|process| process.name == TOOL);
        Some(Watched::of(own.ok_or("the flood has ended by itself")?.id)?)
    } else {
        None
    };
    thread::sleep(early.unwrap_or(RUNS + LONGER_EACH * round as u32));
    let quiet = || match pane.has_blocks() {
        true => pane.prompts() > before,
        false => pane.rests(PRINTS),
    };
    if early.is_none() && watched.is_none() && quiet() {
        pane.keep("not-running")?;
        return Err(format!("`{}` has ended by itself", flood.line));
    }
    let struck = strike(pane)?;
    let mut presses = 1;
    while !pane.stopped_within(before, watched.as_ref(), PATIENCE) {
        if presses == MOST_PRESSES {
            pane.keep("not-stopped")?;
            return Err(format!(
                "{presses} times Ctrl+C did not stop `{}`",
                flood.line
            ));
        }
        if presses == 1 {
            println!(
                "speed: round {round}: Ctrl+C {:.0} ms after Enter was not enough for `{}`",
                struck - entered,
                flood.line
            );
            pane.keep(&format!("missed-{round}"))?;
        }
        strike(pane)?;
        presses += 1;
    }
    thread::sleep(SETTLES);
    let command = pane.events(BEGUN, entered).first().map(|at| at - entered);
    Ok(Round {
        presses,
        command,
        ..look(pane, struck, watched.as_ref())
    })
}

/// Presses Ctrl+C.
///
/// # Arguments
/// * `pane` - The pane that floods.
///
/// # Returns
/// When C went down, on Rustle's clock.
///
/// # Errors
/// Returns an error when Rustle is no longer in front.
fn strike(pane: &Pane<'_>) -> XResult<f64> {
    chord(pane.session.window, VK_CONTROL, VK_C, &pane.clock)
}

/// Finds when the output stopped after Ctrl+C.
///
/// # Arguments
/// * `pane` - The pane.
/// * `struck` - When the key went down for the first time.
/// * `watched` - The program that printed, if it is the suite's.
///
/// # Returns
/// How long after the key the program ended, the last frame with output and the one with the prompt came.
fn look(pane: &Pane<'_>, struck: f64, watched: Option<&Watched>) -> Round {
    let prompt = pane.prompt_since(struck);
    let until = prompt.map_or(f64::INFINITY, |(prompt, _)| prompt);
    let mut last = struck;
    for frame in pane.frames(struck) {
        if frame > until || frame - last > STILL {
            break;
        }
        last = frame;
    }
    Round {
        presses: 1,
        command: None,
        ended: watched
            .and_then(Watched::ended)
            .map(|at| pane.clock.of_moment(at) - struck),
        last_line: last - struck,
        prompt: prompt.map(|(_, shown)| shown - struck),
    }
}

/// Counts the rounds in which one Ctrl+C was enough.
///
/// # Arguments
/// * `rounds` - The rounds.
///
/// # Returns
/// The count.
fn pressed_once(rounds: &[Round]) -> usize {
    rounds.iter().filter(|round| round.presses == 1).count()
}

/// Collects one of the times of every round that has it.
///
/// # Arguments
/// * `rounds` - The rounds.
/// * `time` - Picks the time.
///
/// # Returns
/// The times in milliseconds.
fn times(rounds: &[Round], time: fn(&Round) -> Option<f64>) -> Vec<f64> {
    rounds.iter().filter_map(time).collect()
}

/// Writes the middle and the ends of some times.
///
/// # Arguments
/// * `times` - The times in milliseconds.
///
/// # Returns
/// The text.
fn spread(times: &[f64]) -> String {
    let (middle, worst) = median_and_worst(times);
    format!("{middle:.0} ms, {worst:.0} at most; {} times", times.len())
}
