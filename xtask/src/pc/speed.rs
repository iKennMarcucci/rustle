mod bare;
mod ends;
mod flood;
mod interrupt;
mod kit;
mod pane;
mod pour;
mod prompts;
mod rival;

use std::path::Path;

use super::desktop::Desktop;
use super::figures::{Figure, Verdict, table};
use super::runner::on_a_runner;
use crate::measure::write_step_summary;
use crate::util::XResult;
use kit::Kit;

pub const PARTS: &str = "short|flood|interrupt|prompts|ends";

#[derive(Clone, Copy)]
struct Limit {
    target: f64,
    runner: f64,
}

struct Suite<'a> {
    program: &'a Path,
    folder: &'a Path,
    desktop: &'a Desktop,
    kit: &'a Kit,
}

type Columns = Vec<(String, Vec<Figure>)>;

impl Limit {
    /// Judges a figure by the target, and one that only misses it on a runner by the wider limit.
    ///
    /// # Arguments
    /// * `name` - What it measures, with the target.
    /// * `value` - The value to judge.
    /// * `found` - What was found.
    ///
    /// # Returns
    /// The figure.
    fn judge(self, name: &str, value: f64, found: String) -> Figure {
        if value > self.target && value <= self.runner && on_a_runner() {
            return Figure::allowed(name, format!("{found}, up to {} on a runner", self.runner));
        }
        Figure::judged(name, found, value <= self.target)
    }
}

/// Measures how fast Rustle takes output, stops it and shows prompts, in parts.
///
/// # Arguments
/// * `program` - The release build of the program.
/// * `folder` - Where the pictures go.
/// * `part` - One of `PARTS`; `short` takes the figures of every part that a CI run has time for.
///
/// # Errors
/// Returns an error for a debug build of this suite and when a figure misses its limit or could not be taken.
pub fn check(program: &Path, folder: &Path, part: &str) -> XResult<()> {
    if cfg!(debug_assertions) {
        return Err("speed: only a release build of xtask gives figures".to_string());
    }
    let desktop = Desktop::connect()?;
    let folder = folder.join("speed");
    let kit = Kit::unpack(program)?;
    let suite = Suite {
        program,
        folder: &folder,
        desktop: &desktop,
        kit: &kit,
    };
    let parts = match part {
        "short" => vec![
            ("flood", flood::measure(&suite, true)?),
            ("interrupt", interrupt::measure(&suite, true)?),
            ("prompts", prompts::measure(&suite, true)?),
            ("ends", ends::measure(&suite, true)?),
        ],
        "flood" => vec![(part, flood::measure(&suite, false)?)],
        "interrupt" => vec![(part, interrupt::measure(&suite, false)?)],
        "prompts" => vec![(part, prompts::measure(&suite, false)?)],
        "ends" => vec![(part, ends::measure(&suite, false)?)],
        _ => return Err(format!("{part} is not one of {PARTS}")),
    };
    parts
        .iter()
        .try_for_each(|(part, columns)| report(part, columns))?;
    let bad = |figure: &&Figure| matches!(figure.verdict, Verdict::Missed | Verdict::Unmeasured);
    let figures = parts.iter().flat_map(|(_, columns)| columns);
    match figures.flat_map(|(_, figures)| figures).filter(bad).count() {
        0 => Ok(()),
        count => Err(format!(
            "speed: {count} figures miss their limit or were not taken"
        )),
    }
}

/// Runs the programs that the suite starts inside panes and consoles.
///
/// # Arguments
/// * `part` - The program and its arguments.
///
/// # Errors
/// Returns what stopped it.
pub fn inside(part: &[&str]) -> XResult<()> {
    match part {
        ["pour", notes, megabytes, text] => pour::run(Path::new(notes), megabytes, text),
        ["bare", notes, columns, rows, program @ ..] => {
            bare::run(Path::new(notes), columns, rows, program)
        }
        ["ended", notes] => ends::note_end(Path::new(notes)),
        ["ask", notes] => ends::ask(Path::new(notes)),
        _ => Err("this only runs inside the suite speed".to_string()),
    }
}

/// Picks the middle and the longest of some times.
///
/// # Arguments
/// * `times` - The times, in any order.
///
/// # Returns
/// Both, zero without any time.
fn median_and_worst(times: &[f64]) -> (f64, f64) {
    let mut sorted = times.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.get(sorted.len() / 2);
    let worst = sorted.last();
    (
        middle.copied().unwrap_or_default(),
        worst.copied().unwrap_or_default(),
    )
}

/// Prints the figures of a part, also in the summary of a CI run.
///
/// # Arguments
/// * `part` - The part.
/// * `columns` - Each run's title and figures.
///
/// # Errors
/// Returns an error when the summary cannot be written.
fn report(part: &str, columns: &Columns) -> XResult<()> {
    for (title, figures) in columns {
        for figure in figures {
            println!("speed: {title}: {}: {}", figure.name, figure.text());
        }
    }
    write_step_summary(&format!("Rustle's speed: {part}"), &table(columns))
}
