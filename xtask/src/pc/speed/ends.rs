#![allow(unsafe_code)]

use std::fs::OpenOptions;
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use rustle_shell::ShellKind;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    ENABLE_WRAP_AT_EOL_OUTPUT, GetConsoleScreenBufferInfo,
};

use super::super::desktop::failed;
use super::super::figures::{Figure, delays};
use super::super::load::{console, set_mode, stamped};
use super::super::meter::Clock;
use super::bare::ASKED;
use super::pane::{Pane, Place, forget, places};
use super::{Columns, Limit, Suite, median_and_worst};
use crate::util::{XResult, io_context};

const RUNS: usize = 100;
const FEWER_RUNS: usize = 30;
const ENDED: &str = "ended";
const ENDS: &str = "ends.txt";
const QUESTIONS: &str = "questions.txt";
const SIZE: &str = "81x35";
const ROUNDS: usize = 100;
const PAUSE: Duration = Duration::from_millis(4);
const NOTHING_NEW: &str = "without a question";
const AT_REST: &str = "at rest";
const BEHIND_OUTPUT: &str = "behind 100 KB";
const UNKNOWN_SEQUENCE: &[u8] = b"\x1b]7777;speed\x07";
const LINE: &[u8] = b"the quick brown fox jumps over the lazy dog\r\n";
const LINES: usize = 100_000 / LINE.len();
const BLOCK_END: Limit = Limit {
    target: 150.0,
    runner: 150.0,
};
const ANSWER: Limit = Limit {
    target: 20.0,
    runner: 60.0,
};

/// Measures how long Command Prompt's blocks take to end and how fast the console host gets its cursor.
///
/// # Arguments
/// * `suite` - The run.
/// * `short` - Runs fewer commands.
///
/// # Returns
/// The figures of each pane.
///
/// # Errors
/// Returns an error when a command does not end or Rustle is no longer in front.
pub fn measure(suite: &Suite<'_>, short: bool) -> XResult<Columns> {
    let bare = on_bare_host(suite)?;
    let runs = if short { FEWER_RUNS } else { RUNS };
    let mut columns = Columns::new();
    for place in places()
        .into_iter()
        .filter(|place| place.kind == ShellKind::Cmd)
    {
        let mut pane = Pane::open(suite, &place)?;
        let mut figures = vec![if place.blocks {
            ends(suite, &pane, runs)?
        } else {
            Figure::absent(BLOCK_END_NAME, "a plain terminal has no blocks")
        }];
        figures.extend(questions(suite, &pane, &place, &bare)?);
        pane.close()?;
        columns.push((place.name, figures));
    }
    Ok(columns)
}

const BLOCK_END_NAME: &str = "from the end of a command to its ended block on the screen: 150 ms";

/// Runs a short program many times and measures how long its block takes to end.
///
/// # Arguments
/// * `suite` - The run.
/// * `pane` - Command Prompt with blocks.
/// * `runs` - How often.
///
/// # Returns
/// The figure, judged by the slowest.
///
/// # Errors
/// Returns an error when a command does not end.
fn ends(suite: &Suite<'_>, pane: &Pane<'_>, runs: usize) -> XResult<Figure> {
    let notes = suite.kit.file(ENDS);
    forget(&notes)?;
    for run in 0..runs {
        let before = pane.prompts();
        if run == 0 {
            pane.enter(&pane.line(&format!("{ENDED} {ENDS}")))?;
        } else {
            pane.again()?;
        }
        pane.ended(before)?;
    }
    thread::sleep(Duration::from_millis(200));
    let ends: Vec<f64> = pane.clock.notes(&notes).iter().map(|(at, _)| *at).collect();
    let shown: Vec<f64> = ends
        .iter()
        .filter_map(|end| pane.prompt_since(*end).map(|(_, shown)| shown))
        .collect();
    if ends.len() != runs || shown.len() != runs {
        let counts = [runs, ends.len(), shown.len()];
        let found = format!("commands, ends, prompts: {counts:?}");
        return Ok(Figure::unmeasured(BLOCK_END_NAME, found));
    }
    let times: Vec<f64> = ends
        .iter()
        .zip(&shown)
        .map(|(end, shown)| shown - end)
        .collect();
    let (middle, worst) = median_and_worst(&times);
    let late = delays(&ends, &shown).map_or(worst, |(_, late)| late);
    let found = format!("{middle:.0} ms, 95 % {late:.0}, {worst:.0} at most; {runs} commands");
    Ok(BLOCK_END.judge(BLOCK_END_NAME, worst, found))
}

/// Lets a program in a pane ask for its cursor, which the console host passes on when it is not sure of it.
///
/// # Arguments
/// * `suite` - The run.
/// * `pane` - The pane.
/// * `place` - What the pane is.
/// * `bare` - How long the same took on the bare host.
///
/// # Returns
/// How long the program waited, at rest and behind output.
///
/// # Errors
/// Returns an error when the program does not end.
fn questions(
    suite: &Suite<'_>,
    pane: &Pane<'_>,
    place: &Place,
    bare: &[(f64, String)],
) -> XResult<Vec<Figure>> {
    let notes = suite.kit.file(QUESTIONS);
    forget(&notes)?;
    let before = pane.prompts();
    pane.enter(&pane.line(&format!("ask {QUESTIONS}")))?;
    let said = super::pane::soon("asking for the cursor", Duration::from_secs(60), || {
        let said = pane.clock.notes(&notes);
        Ok((said.len() >= ROUNDS * 3).then_some(said))
    })?;
    pane.ended(before)?;
    let figures = [AT_REST, BEHIND_OUTPUT].map(|when| {
        let name = format!("answer to the host's cursor question {when}: 20 ms");
        let (own, alone, control) = (waits(&said, when), waits(bare, when), waits(&said, NOTHING_NEW));
        let (middle, worst) = median_and_worst(&own);
        let mut sorted = own.clone();
        sorted.sort_by(f64::total_cmp);
        let late = sorted.get(own.len() * 95 / 100).copied().unwrap_or(worst);
        let found = format!(
            "{middle:.2} ms, 95 % {late:.2}, {worst:.2} at most; {:.2} on the bare host, {:.2} without a question",
            median_and_worst(&alone).0,
            median_and_worst(&control).0
        );
        ANSWER.judge(&name, late, found)
    });
    println!("speed: {}: {} questions asked", place.name, 2 * ROUNDS);
    Ok(figures.into())
}

/// Asks for the cursor on the bare console host, which proves that the question is passed on.
///
/// # Arguments
/// * `suite` - The run.
///
/// # Returns
/// What the program noted.
///
/// # Errors
/// Returns an error when the host answered by itself.
fn on_bare_host(suite: &Suite<'_>) -> XResult<Vec<(f64, String)>> {
    let notes = suite.kit.file(QUESTIONS);
    forget(&notes)?;
    suite
        .kit
        .on_bare_host(SIZE, QUESTIONS, &["ask", QUESTIONS])?;
    let said = Clock::since_1970().notes(&notes);
    let asked = said
        .iter()
        .find_map(|(_, note)| note.strip_prefix(ASKED)?.parse().ok());
    let asked: usize = asked.unwrap_or_default();
    println!(
        "speed: the console host passed {asked} of {} questions on",
        2 * ROUNDS
    );
    if asked < 2 * ROUNDS {
        return Err("the console host answered for the terminal".to_string());
    }
    Ok(said)
}

/// Picks how long a program waited.
///
/// # Arguments
/// * `said` - What it noted.
/// * `when` - What it did before it asked.
///
/// # Returns
/// The milliseconds of each question.
fn waits(said: &[(f64, String)], when: &str) -> Vec<f64> {
    said.iter()
        .filter_map(|(_, note)| note.strip_prefix(when)?.trim().parse().ok())
        .collect()
}

/// Runs inside a pane and notes when it ends.
///
/// # Arguments
/// * `notes` - The file, which gets a line more.
///
/// # Errors
/// Returns an error when it cannot be written.
pub fn note_end(notes: &Path) -> XResult<()> {
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .open(notes)
        .map_err(io_context("open the notes"))?;
    file.write_all(stamped(ENDED).as_bytes())
        .map_err(io_context("write the notes"))
}

/// Runs inside a pane and asks for the cursor when the host knows it, when it does not and behind some output.
///
/// # Arguments
/// * `notes` - Where the times go.
///
/// # Errors
/// Returns an error without a console.
pub fn ask(notes: &Path) -> XResult<()> {
    let mut output = console("CONOUT$")?;
    let screen = HANDLE(output.as_raw_handle());
    set_mode(
        screen,
        ENABLE_PROCESSED_OUTPUT | ENABLE_WRAP_AT_EOL_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    )?;
    let behind = [LINE.repeat(LINES), UNKNOWN_SEQUENCE.to_vec()].concat();
    let mut said = String::new();
    let kinds: [(&str, &[u8]); 3] = [
        (NOTHING_NEW, b""),
        (AT_REST, UNKNOWN_SEQUENCE),
        (BEHIND_OUTPUT, &behind),
    ];
    for (when, before) in kinds {
        for _ in 0..ROUNDS {
            output
                .write_all(before)
                .map_err(io_context("write to the console"))?;
            let mut facts = CONSOLE_SCREEN_BUFFER_INFO::default();
            let asked = Instant::now();
            unsafe { GetConsoleScreenBufferInfo(screen, &mut facts) }
                .map_err(failed("ask for the cursor"))?;
            let waited = asked.elapsed().as_secs_f64() * 1000.0;
            said.push_str(&stamped(&format!("{when} {waited:.3}")));
            thread::sleep(PAUSE);
        }
    }
    std::fs::write(notes, said).map_err(io_context("write the notes"))
}
