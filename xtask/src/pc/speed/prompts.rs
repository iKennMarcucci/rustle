use std::time::Duration;

use rustle_shell::{ShellKind, ShellProfile};
use rustle_windows::shells;

use super::super::figures::Figure;
use super::super::frames::since;
use super::super::hands::ask_to_close;
use super::super::live::{App, Profile, all_gone};
use super::super::meter::Clock;
use super::super::processes::{created, of_sessions};
use super::bare::{CREATED, MARKED_PROMPT, PROMPT};
use super::pane::{forget, soon};
use super::{Columns, Limit, Suite, median_and_worst};
use crate::util::XResult;

const ROUNDS: usize = 10;
const FEWER: usize = 5;
const NOTES: &str = "prompt.txt";
const SIZE: &str = "81x35";
const LIMIT: Duration = Duration::from_secs(60);
const ADDED: Limit = Limit {
    target: 150.0,
    runner: 250.0,
};
const COMMAND_PROMPT: Limit = Limit {
    target: 500.0,
    runner: 500.0,
};

struct First {
    from_rustle: f64,
    from_shell: f64,
}

/// Starts Rustle and the bare shell in turns and compares how long their first prompts take.
///
/// # Arguments
/// * `suite` - The run.
/// * `short` - Takes fewer rounds, and leaves out the shells whose first prompt has no target.
///
/// # Returns
/// The figures of each shell.
///
/// # Errors
/// Returns an error when a prompt does not come.
pub fn measure(suite: &Suite<'_>, short: bool) -> XResult<Columns> {
    let rounds = if short { FEWER } else { ROUNDS };
    let mut columns = Columns::default();
    for shell in shells() {
        if short && shell.kind == ShellKind::Bash {
            continue;
        }
        println!(
            "speed: {}: {:.0} ms to a first prompt on the bare host before any other",
            shell.name,
            on_bare_host(suite, &shell, PROMPT)?
        );
        let (mut ours, mut bare, mut marked) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..rounds {
            ours.push(in_rustle(suite, &shell)?);
            bare.push(on_bare_host(suite, &shell, PROMPT)?);
            marked.push(on_bare_host(suite, &shell, MARKED_PROMPT)?);
        }
        let shown: Vec<f64> = ours.iter().map(|first| first.from_shell).collect();
        for (where_from, times) in [
            ("Rustle", &shown),
            ("the bare host", &bare),
            ("the bare host with the integration", &marked),
        ] {
            println!(
                "speed: {}: first prompts in {where_from}, one after another: {times:.0?}",
                shell.name
            );
        }
        let figures = compared(&shell, &ours, &bare, &marked);
        columns.add(shell.name, figures);
    }
    Ok(columns)
}

/// Judges the first prompts of a shell.
///
/// # Arguments
/// * `shell` - The shell.
/// * `ours` - Those in Rustle.
/// * `bare` - Those of the bare shell, in milliseconds since it started.
/// * `marked` - Those of the bare shell with Rustle's integration.
///
/// # Returns
/// The figures.
fn compared(shell: &ShellProfile, ours: &[First], bare: &[f64], marked: &[f64]) -> Vec<Figure> {
    let times = |time: fn(&First) -> f64| ours.iter().map(time).collect::<Vec<f64>>();
    let (shown, latest) = median_and_worst(&times(|first| first.from_shell));
    let (alone, slowest) = median_and_worst(bare);
    let (whole, longest) = median_and_worst(&times(|first| first.from_rustle));
    let added = shown - alone;
    let found = format!(
        "{added:.0} ms more, {:.0} of them for the integration: {shown:.0} ({latest:.0} at most) against {alone:.0} ({slowest:.0}), {} times",
        median_and_worst(marked).0 - alone,
        bare.len()
    );
    let name = "first prompt, from the start of the shell: 150 ms more than bare (PowerShell)";
    let added = if shell.kind == ShellKind::PowerShell {
        ADDED.judge(name, added, found)
    } else {
        Figure::plain(name, found)
    };
    let name = "first prompt, from the start of Rustle (500 ms for Command Prompt)";
    let found = format!("{whole:.0} ms, {longest:.0} at most");
    let whole = if shell.kind == ShellKind::Cmd {
        COMMAND_PROMPT.judge(name, whole, found)
    } else {
        Figure::plain(name, found)
    };
    vec![added, whole]
}

/// Starts Rustle with a shell and waits for the frame with its first prompt.
///
/// # Arguments
/// * `suite` - The run.
/// * `shell` - The shell.
///
/// # Returns
/// How long it took, counted from Rustle and from the shell.
///
/// # Errors
/// Returns an error when the prompt does not come or something stays when Rustle closes.
fn in_rustle(suite: &Suite<'_>, shell: &ShellProfile) -> XResult<First> {
    let mut app = App::start(suite.program, &shell.id, Profile::None)?;
    let clock = Clock::of(&app)?;
    let shown = soon("the first prompt", LIMIT, || {
        let starts = app.trace("starts.txt");
        let prompt = starts.iter().find(|(_, event)| event == "prompt");
        let frames = app.trace("frames.txt");
        Ok(prompt.and_then(|(at, _)| since(&frames, "frame ", *at).first().copied()))
    })?;
    let family = app.family()?;
    let (own, name) = (family[0].id, shell.program.file_name().unwrap_or_default());
    let started = of_sessions(&family)
        .iter()
        .filter(|process| process.parent == own && name.eq_ignore_ascii_case(&process.name))
        .filter_map(|process| created(process.id).ok())
        .min()
        .ok_or("the shell has ended")?;
    ask_to_close(app.window()?);
    app.ended()?;
    all_gone(&family)?;
    Ok(First {
        from_rustle: shown,
        from_shell: shown - clock.of_moment(started),
    })
}

/// Starts a shell on the bare console host and waits for its first prompt.
///
/// # Arguments
/// * `suite` - The run.
/// * `shell` - The shell.
/// * `prompt` - `PROMPT`, or `MARKED_PROMPT` for the shell with Rustle's integration.
///
/// # Returns
/// How long it took from the start of the shell.
///
/// # Errors
/// Returns an error when the prompt does not come.
fn on_bare_host(suite: &Suite<'_>, shell: &ShellProfile, prompt: &str) -> XResult<f64> {
    let notes = suite.kit.file(NOTES);
    forget(&notes)?;
    suite.kit.on_bare_host(SIZE, NOTES, &[prompt, &shell.id])?;
    let said = Clock::since_1970().notes(&notes);
    let at = |wanted: &str| {
        said.iter()
            .find(|(_, note)| note == wanted)
            .map(|(at, _)| *at)
    };
    match (at(CREATED), at(PROMPT)) {
        (Some(created), Some(prompt)) => Ok(prompt - created),
        _ => Err("the bare shell noted no prompt".to_string()),
    }
}
