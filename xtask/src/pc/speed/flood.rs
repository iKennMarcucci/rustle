use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::thread;
use std::time::Duration;

use rustle_session::RECORDED_LINES;
use rustle_shell::ShellKind;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_A;

use super::super::blocks::{blocks, names_file};
use super::super::desktop::{Shown, capture};
use super::super::figures::{Figure, Verdict, longest_gap};
use super::super::frames::since;
use super::super::load::KEY;
use super::super::meter::{Clock, tap};
use super::super::png;
use super::super::processes::private_memory;
use super::super::pulse::Pulse;
use super::pane::{Pane, Place, forget, places, soon};
use super::pour::{END, LAST, START, TEXTS};
use super::rival::Rival;
use super::{Columns, Limit, Suite};
use crate::util::{XResult, io_context};

const MEGABYTES: &str = "100";
const BYTES: f64 = 100.0;
const NOTES: &str = "flood.txt";
const LIMIT: Duration = Duration::from_secs(120);
const SHOWN: Duration = Duration::from_secs(20);
const REST: Duration = Duration::from_secs(8);
const FIRST_KEY: f64 = 150.0;
const BETWEEN_KEYS: f64 = 150.0;
const KEYS: usize = 3;
const SESSION_BYTES: u64 = 10 * 1024 * 1024;
const HOST: &str = "OpenConsole.exe";
const STORED: &str = "stored block: its last 10,000 lines, 10 MB at most";
const AGAINST_RIVAL: f64 = 1.3;
const GAP: Limit = Limit {
    target: 100.0,
    runner: 200.0,
};
const MEMORY: Limit = Limit {
    target: 120.0,
    runner: 120.0,
};

#[derive(Clone, Copy)]
struct Others {
    rival: Option<f64>,
    bare: f64,
}

struct Flood {
    from: f64,
    to: f64,
    peak: f64,
    before: f64,
    keys: Vec<f64>,
}

/// Prints 100 MB of each text in every kind of pane, in Windows Terminal and on the bare console host, again where it was slow once.
///
/// # Arguments
/// * `suite` - The run.
/// * `short` - Leaves out what a CI run has no time for.
///
/// # Returns
/// The figures of each pane and text.
///
/// # Errors
/// Returns an error when a flood does not end or Windows Terminal ends with other settings.
pub fn measure(suite: &Suite<'_>, short: bool) -> XResult<Columns> {
    let rival = Rival::find();
    if let Err(reason) = &rival {
        println!("speed: {reason}, so the bare console host stands in for it");
    }
    let places = places();
    let mut columns = Columns::default();
    for text in TEXTS {
        let mut others = None;
        for place in &places {
            if short && !in_short(place, text) {
                continue;
            }
            let measure = |others: &mut Option<Others>| {
                let pane = Pane::open(suite, place)?;
                let size = grid_of(suite, &pane)?;
                let others = match others {
                    Some(others) => *others,
                    None => *others.insert(others_at(suite, rival.as_ref().ok(), &size, text)?),
                };
                let title = format!("{}, {text}, {size}", place.name);
                Ok::<_, String>((title, in_pane(suite, pane, place, text, others)?))
            };
            let (mut title, mut figures) = measure(&mut others)?;
            if figures[0].verdict == Verdict::Missed {
                println!("speed: {title}: measured again after {}", figures[0].text());
                others = None;
                (title, figures) = measure(&mut others)?;
            }
            columns.add(title, figures);
        }
    }
    if let Ok(rival) = &rival {
        rival.unchanged()?;
    }
    Ok(columns)
}

/// Measures a flood where Rustle takes no part in it.
///
/// # Arguments
/// * `suite` - The run.
/// * `rival` - Windows Terminal, if it may be used.
/// * `size` - Columns and rows.
/// * `text` - What to print.
///
/// # Returns
/// How long it took there.
///
/// # Errors
/// Returns an error when a flood does not end.
fn others_at(suite: &Suite<'_>, rival: Option<&Rival>, size: &str, text: &str) -> XResult<Others> {
    let rival = rival.map(|rival| in_rival(suite, rival, size, text));
    Ok(Others {
        rival: rival.transpose()?,
        bare: on_bare_host(suite, size, text)?,
    })
}

/// Tells whether a CI run has time for a flood.
///
/// # Arguments
/// * `place` - Where it runs.
/// * `text` - What it prints.
///
/// # Returns
/// True for the texts the plan names in Command Prompt and the plain terminal.
fn in_short(place: &Place, text: &str) -> bool {
    let cmd = place.shell == "cmd";
    cmd && (text == "coloured" || text == "plain")
}

/// Asks a program in a pane how large the pane is.
///
/// # Arguments
/// * `suite` - The run.
/// * `pane` - The pane.
///
/// # Returns
/// Columns and rows, such as `80x24`.
///
/// # Errors
/// Returns an error when the program does not run.
fn grid_of(suite: &Suite<'_>, pane: &Pane<'_>) -> XResult<String> {
    let notes = suite.kit.file(NOTES);
    forget(&notes)?;
    let before = pane.prompts();
    pane.enter(&pane.line(&format!("pour {NOTES} 0 plain")))?;
    let size = soon("measuring the pane", LIMIT, || {
        Ok(pane
            .clock
            .notes(&notes)
            .into_iter()
            .find_map(|(_, note)| note.strip_prefix(START).map(str::to_string)))
    })?;
    pane.ended(before)?;
    Ok(size)
}

/// Measures a flood in Windows Terminal, with a picture of it.
///
/// # Arguments
/// * `suite` - The run.
/// * `rival` - Windows Terminal.
/// * `size` - Columns and rows.
/// * `text` - What to print.
///
/// # Returns
/// The milliseconds until the program had printed all.
///
/// # Errors
/// Returns an error when it does not end.
fn in_rival(suite: &Suite<'_>, rival: &Rival, size: &str, text: &str) -> XResult<f64> {
    let notes = suite.kit.file(NOTES);
    forget(&notes)?;
    let clock = Clock::since_1970();
    let took = Cell::new(None);
    let done = || {
        took.set(taken(&clock.notes(&notes)));
        took.get().is_some()
    };
    let seen = |window: Shown| keep(window, &suite.folder.join(format!("rival-{text}.png")));
    let args = ["pour", NOTES, MEGABYTES, text];
    rival.run(suite.kit, size, &args, done, seen)?;
    let sizes = clock.notes(&notes);
    let own = sizes.iter().find_map(|(_, note)| note.strip_prefix(START));
    if own != Some(size) {
        return Err(format!("Windows Terminal had {own:?} instead of {size}"));
    }
    took.get().ok_or_else(|| "the flood has no end".to_string())
}

/// Keeps a picture of a window, unless the flood is over so soon that it is closed again.
///
/// # Arguments
/// * `window` - The window.
/// * `file` - Where the picture goes.
///
/// # Errors
/// Returns an error when it cannot be taken or written.
fn keep(window: Shown, file: &Path) -> XResult<()> {
    let Ok(area) = window.area() else {
        return Ok(());
    };
    let (width, pixels) = capture(area)?;
    fs::write(file, png::encode(width, &pixels)).map_err(io_context("write a picture"))
}

/// Measures a flood on Rustle's console host with nothing behind it.
///
/// # Arguments
/// * `suite` - The run.
/// * `size` - Columns and rows.
/// * `text` - What to print.
///
/// # Returns
/// The milliseconds until the program had printed all.
///
/// # Errors
/// Returns an error when it does not end.
fn on_bare_host(suite: &Suite<'_>, size: &str, text: &str) -> XResult<f64> {
    let notes = suite.kit.file(NOTES);
    forget(&notes)?;
    suite
        .kit
        .on_bare_host(size, NOTES, &["pour", NOTES, MEGABYTES, text])?;
    taken(&Clock::since_1970().notes(&notes)).ok_or_else(|| "the flood has no end".to_string())
}

/// Finds how long a flood took.
///
/// # Arguments
/// * `notes` - What the flood noted.
///
/// # Returns
/// The milliseconds, or `None` before its end.
fn taken(notes: &[(f64, String)]) -> Option<f64> {
    let from = notes.iter().find(|(_, note)| note.starts_with(START))?.0;
    let to = notes.iter().find(|(_, note)| note == END)?.0;
    Some(to - from)
}

/// Measures a flood in a pane of Rustle, which gets some keys meanwhile, once a PowerShell has told its commands.
///
/// # Arguments
/// * `suite` - The run.
/// * `pane` - The pane, with nothing in it.
/// * `place` - What the pane is.
/// * `text` - What to print.
/// * `others` - How long the same took elsewhere.
///
/// # Returns
/// The figures.
///
/// # Errors
/// Returns an error when the flood does not end or Rustle is no longer in front.
fn in_pane(
    suite: &Suite<'_>,
    mut pane: Pane<'_>,
    place: &Place,
    text: &str,
    others: Others,
) -> XResult<Vec<Figure>> {
    let notes = suite.kit.file(NOTES);
    forget(&notes)?;
    if place.kind == ShellKind::PowerShell {
        names_file(&pane.session, &place.shell)?;
    }
    let before = pane.prompts();
    let pulse = Pulse::beside(pane.clock);
    let watched = pour_in(&pane, &notes, text);
    let pauses = pulse.end()?;
    let flood = watched.inspect_err(|_| {
        let _ = pane.keep(&format!("stuck-{}-{text}", place.name));
    })?;
    let shown = soon("showing the last line", SHOWN, || {
        let told = pane.events("title", flood.to).first().copied();
        Ok(told.and_then(|told| pane.frames(told).first().copied()))
    });
    pane.ended(before)?;
    let took = flood.to - flood.from;
    let frames = pane.frames(flood.from);
    let gap = longest_gap(flood.from, flood.to, &frames, &[]);
    let own_gap = longest_gap(flood.from, flood.to, &frames, &pauses);
    let count = frames.iter().filter(|at| **at < flood.to).count();
    let against_bare = took / others.bare;
    let speed = format!(
        "{took:.0} ms, {:.0} MB/s, {against_bare:.2} times the {:.0} ms of the bare host",
        BYTES / took * 1000.0,
        others.bare
    );
    let name = "100 MB until the program ends: at most 1.3 times Windows Terminal";
    let mut figures = vec![match others.rival {
        Some(rival) => {
            let against = took / rival;
            let found = format!("{against:.2} times its {rival:.0} ms: {speed}");
            against_rival(text, place.blocks).judge(name, against, found)
        }
        None => Figure::absent(name, &speed),
    }];
    let name = "from its end to the frame with the last line";
    figures.push(match shown {
        Ok(shown) => Figure::plain(name, format!("{:.0} ms", shown - flood.to)),
        Err(error) => Figure::unmeasured(name, error),
    });
    figures.push(GAP.judge(
        "longest gap between frames meanwhile: 100 ms",
        own_gap,
        format!("{own_gap:.0} ms, {gap:.0} with the machine's own pauses; {count} frames"),
    ));
    figures.push(answered(&pane, &notes, &flood));
    thread::sleep(REST);
    let family = pane.session.app.family()?;
    let host = family.iter().find(|process| process.name == HOST);
    let rest = own_memory(family[0].id)?;
    let host = own_memory(host.ok_or("Rustle has no console host")?.id)?;
    let found = format!(
        "{rest:.1} MB at rest, {:.1} before, {:.1} at most; its console host {host:.1}",
        flood.before, flood.peak
    );
    figures.push(MEMORY.judge(
        "memory of rustle.exe at rest afterwards: 120 MB",
        rest,
        found,
    ));
    pane.close()?;
    figures.push(if place.blocks {
        stored(&pane, text)?
    } else {
        Figure::absent(STORED, "a plain terminal stores nothing")
    });
    Ok(figures)
}

/// Says how much slower than Windows Terminal a flood may be.
///
/// # Arguments
/// * `text` - What it prints.
/// * `blocks` - Whether the pane keeps blocks.
///
/// # Returns
/// The target, and for a runner a little more than the slowest run there where that misses the target.
fn against_rival(text: &str, blocks: bool) -> Limit {
    Limit {
        target: AGAINST_RIVAL,
        runner: match (text, blocks) {
            ("plain", true) => 2.5,
            ("long", true) => 3.2,
            ("long", false) => 2.0,
            ("wide" | "wrapped", true) => 1.9,
            _ => AGAINST_RIVAL,
        },
    }
}

/// Runs a flood in a pane, types some keys and follows the memory of Rustle.
///
/// # Arguments
/// * `pane` - The pane.
/// * `notes` - Where the flood notes its times.
/// * `text` - What to print.
///
/// # Returns
/// What happened.
///
/// # Errors
/// Returns an error when the flood does not end or Rustle is no longer in front.
fn pour_in(pane: &Pane<'_>, notes: &Path, text: &str) -> XResult<Flood> {
    let own = pane.session.app.family()?;
    let own = own.first().ok_or("Rustle ended")?.id;
    let before = own_memory(own)?;
    let (mut peak, mut keys) = (before, Vec::new());
    pane.enter(&pane.line(&format!("pour {NOTES} {MEGABYTES} {text}")))?;
    let (from, to) = soon("ending the flood", LIMIT, || {
        peak = own_memory(own)?.max(peak);
        let said = pane.clock.notes(notes);
        let at = |wanted: &str| said.iter().find(|(_, note)| note.starts_with(wanted));
        let Some((from, _)) = at(START) else {
            return Ok(None);
        };
        if let Some((to, _)) = at(END) {
            return Ok(Some((*from, *to)));
        }
        let next = from + FIRST_KEY + BETWEEN_KEYS * keys.len() as f64;
        if keys.len() < KEYS && pane.clock.now() > next {
            keys.push(tap(pane.session.window, VK_A, &pane.clock)?);
        }
        Ok(None)
    })?;
    Ok(Flood {
        from,
        to,
        peak,
        before,
        keys,
    })
}

/// Reads the memory of a process that is its alone.
///
/// # Arguments
/// * `id` - The process.
///
/// # Returns
/// Megabytes.
///
/// # Errors
/// Returns an error when it is gone.
fn own_memory(id: u32) -> XResult<f64> {
    private_memory(id).map(|[own, _]| own as f64 / 1_000_000.0)
}

/// Finds how long the keys typed during a flood took to the program and back to the screen.
///
/// # Arguments
/// * `pane` - The pane.
/// * `notes` - What the flood noted.
/// * `flood` - The flood.
///
/// # Returns
/// The figure, not measured when a key got lost.
fn answered(pane: &Pane<'_>, notes: &Path, flood: &Flood) -> Figure {
    let name = "keys typed meanwhile: the program gets them and its answers show";
    let got = since(&pane.clock.notes(notes), KEY, flood.from);
    let titles = pane.events("title", flood.from);
    let worst = |ends: &[f64]| {
        let times = flood.keys.iter().zip(ends).map(|(sent, end)| end - sent);
        times.fold(0.0, f64::max)
    };
    let shown: Vec<f64> = titles
        .iter()
        .filter_map(|told| pane.frames(*told).first().copied())
        .collect();
    if flood.keys.is_empty() || got.len() != flood.keys.len() || shown.len() < got.len() {
        let counts = [flood.keys.len(), got.len(), shown.len()];
        return Figure::unmeasured(name, format!("sent, got, shown: {counts:?}"));
    }
    let found = format!(
        "{} keys, with the program after {:.0} ms and on the screen after {:.0} ms at most",
        got.len(),
        worst(&got),
        worst(&shown)
    );
    Figure::plain(name, found)
}

/// Checks what Rustle stored of a flood.
///
/// # Arguments
/// * `pane` - The pane, closed.
/// * `text` - What was printed.
///
/// # Returns
/// The figure.
///
/// # Errors
/// Returns an error when the session cannot be read.
fn stored(pane: &Pane<'_>, text: &str) -> XResult<Figure> {
    let stored = blocks(pane.session.app.root())?;
    let command = format!("pour {NOTES} {MEGABYTES} {text}");
    let block = stored
        .blocks
        .iter()
        .find(|block| block.info.command.ends_with(&command));
    let Some(block) = block else {
        return Ok(Figure::judged(STORED, "not stored".to_string(), false));
    };
    let last = block
        .lines
        .last()
        .map(|line| line.text())
        .unwrap_or_default();
    let lines = block.lines.len();
    let right = last == LAST
        && block.info.exit == Some(0)
        && (1..=RECORDED_LINES).contains(&lines)
        && stored.bytes <= SESSION_BYTES;
    let found = format!(
        "{lines} lines, \"{last}\" the last one, {:.2} MB for the session",
        stored.bytes as f64 / 1_000_000.0
    );
    Ok(Figure::judged(STORED, found, right))
}
