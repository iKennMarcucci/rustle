use std::thread;
use std::time::Duration;

use rustle_shell::ShellKind;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_C, VK_CONTROL};

use super::super::figures::Figure;
use super::super::meter::{Clock, chord};
use super::super::processes::Watched;
use super::bare::{STOPPED, STOPS};
use super::kit::TOOL;
use super::pane::{Pane, forget, places, soon};
use super::pour::{ENDLESS, START};
use super::{Columns, Limit, Suite, median_and_worst};
use crate::util::XResult;

const ROUNDS: usize = 10;
const NOTES: &str = "endless.txt";
const BEGUN: &str = "command";
const START_LIMIT: Duration = Duration::from_secs(30);
const RUNS: Duration = Duration::from_millis(400);
const LONGER_EACH: Duration = Duration::from_millis(17);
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

struct Round {
    presses: usize,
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
        let program = pane.line(&format!("pour {NOTES} {ENDLESS} plain"));
        let mut figures = stop(suite, &pane, &program, true, "a program")?;
        if !short {
            let own = match place.kind {
                ShellKind::Cmd => format!("for /L %i in (0,0,1) do @echo {FOX}"),
                ShellKind::Bash => format!("yes '{FOX}'"),
                _ => POWERSHELL_FLOOD.to_string(),
            };
            figures.extend(stop(suite, &pane, &own, false, "the shell itself")?);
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
    Ok(Figure::plain(name, format!("was enough {found} times")))
}

/// Stops the same flood ten times.
///
/// # Arguments
/// * `suite` - The run.
/// * `pane` - The pane, at a prompt.
/// * `line` - What prints without end.
/// * `noted` - Whether it is the suite's own program, which notes its start.
/// * `source` - What prints, for the names of the figures.
///
/// # Returns
/// How long the output went on and when the next prompt came.
///
/// # Errors
/// Returns an error when it goes on or Rustle is no longer in front.
fn stop(
    suite: &Suite<'_>,
    pane: &Pane<'_>,
    line: &str,
    noted: bool,
    source: &str,
) -> XResult<Vec<Figure>> {
    let mut rounds = Vec::new();
    for round in 0..ROUNDS {
        let notes = suite.kit.file(NOTES);
        forget(&notes)?;
        let (before, begun) = (pane.prompts(), pane.clock.now());
        if round == 0 {
            pane.enter(line)?;
        } else {
            pane.again()?;
        }
        if pane.has_blocks() {
            soon("starting the flood", START_LIMIT, || {
                Ok(pane.events(BEGUN, begun).first().map(|_| ()))
            })?;
        }
        let watched = if noted {
            soon("starting the flood", START_LIMIT, || {
                let said = pane.clock.notes(&notes);
                Ok(said
                    .iter()
                    .any(|(_, note)| note.starts_with(START))
                    .then_some(()))
            })?;
            let family = pane.session.app.family()?;
            let own = family.iter().find(|process| process.name == TOOL);
            Some(Watched::of(own.ok_or("the flood has ended by itself")?.id)?)
        } else {
            None
        };
        thread::sleep(RUNS + LONGER_EACH * round as u32);
        let struck = strike(pane)?;
        let mut presses = 1;
        while !pane.ended_within(before, PATIENCE) {
            if presses == MOST_PRESSES {
                pane.keep("not-stopped")?;
                return Err(format!("{presses} times Ctrl+C did not stop `{line}`"));
            }
            if presses == 1 {
                let command = pane.events(BEGUN, begun).first().copied();
                println!(
                    "speed: round {round}: Ctrl+C {:.0} ms after the start of `{line}` was not enough",
                    struck - command.unwrap_or(begun)
                );
                pane.keep(&format!("missed-{round}"))?;
            }
            strike(pane)?;
            presses += 1;
        }
        thread::sleep(SETTLES);
        rounds.push(look(pane, struck, presses, watched.as_ref()));
    }
    let once = rounds.iter().filter(|round| round.presses == 1).count();
    let times =
        |time: fn(&Round) -> Option<f64>| -> Vec<f64> { rounds.iter().filter_map(time).collect() };
    let last = times(|round| Some(round.last_line));
    let (middle, _) = median_and_worst(&last);
    let name = format!("Ctrl+C on a flood of {source}: last new line within 100 ms");
    let mut figures = vec![OUTPUT.judge(&name, middle, spread(&last))];
    let name = format!("Ctrl+C on a flood of {source}: pressed once");
    let found = format!("was enough {once} of {ROUNDS} times");
    figures.push(Figure::judged(&name, found, once == ROUNDS));
    if noted {
        let name = format!("Ctrl+C on a flood of {source}: the program is gone");
        figures.push(Figure::plain(&name, spread(&times(|round| round.ended))));
    }
    let prompts = times(|round| round.prompt);
    let name = format!("Ctrl+C on a flood of {source}: next prompt on the screen");
    figures.push(if prompts.len() == ROUNDS {
        Figure::plain(&name, spread(&prompts))
    } else {
        Figure::absent(&name, "a plain terminal does not tell its prompts")
    });
    Ok(figures)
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
/// * `presses` - How often it did.
/// * `watched` - The program that printed, if it is the suite's.
///
/// # Returns
/// How long after the key the program ended, the last frame with output and the one with the prompt came.
fn look(pane: &Pane<'_>, struck: f64, presses: usize, watched: Option<&Watched>) -> Round {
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
        presses,
        ended: watched
            .and_then(Watched::ended)
            .map(|at| pane.clock.of_moment(at) - struck),
        last_line: last - struck,
        prompt: prompt.map(|(_, shown)| shown - struck),
    }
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
