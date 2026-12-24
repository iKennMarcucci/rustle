use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::i18n::Text;

use super::desktop::{Desktop, wait_for};
use super::hands::scale;
use super::live::{App, Profile, Session, label};
use super::processes::{Process, private_memory, processor_time};
use crate::util::XResult;

const STARTS: usize = 11;
const LIMIT: Duration = Duration::from_secs(30);
const QUIET: Duration = Duration::from_secs(8);
const WATCHED: Duration = Duration::from_secs(40);
const MINUTE_MS: f64 = 60_000.0;
const SHELL: &str = "cmd";

/// Opens the window, uses its buttons and closes it.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the picture goes.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn window(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let session = Session::open(program, SHELL, &desktop, folder)?;
    session.picture("window")?;
    let area = session.window.area()?;
    println!(
        "window: {} x {} pixels at {} % scale",
        area.right - area.left,
        area.bottom - area.top,
        scale(session.window)
    );
    session.press(label(Text::MaximizeWindow))?;
    wait_for("maximising", LIMIT, || {
        session.window.is_maximized().then_some(())
    })?;
    session.picture("window-maximised")?;
    session.press(label(Text::RestoreWindow))?;
    wait_for("restoring", LIMIT, || {
        (!session.window.is_maximized()).then_some(())
    })?;
    let ended = session.close()?;
    println!("window: maximised, restored and closed; {ended} programs ended");
    Ok(())
}

/// Starts Rustle several times and measures how long its window takes.
///
/// # Arguments
/// * `program` - The program.
///
/// # Errors
/// Returns an error when a start does not show a window.
pub fn start(program: &Path) -> XResult<()> {
    let mut times = Vec::new();
    for _ in 0..STARTS {
        let app = App::start(program, SHELL, Profile::None)?;
        let shown = wait_for("the first frame", LIMIT, || {
            app.trace("starts.txt")
                .into_iter()
                .find(|(_, event)| event == "window")
        })?;
        times.push(shown.0);
        app.window()?;
    }
    let first = times.remove(0);
    times.sort_by(f64::total_cmp);
    let (fastest, middle, slowest) = (times[0], times[times.len() / 2], times[times.len() - 1]);
    println!(
        "start: window after {middle:.0} ms (median of {}; {fastest:.0} to {slowest:.0}), {first:.0} ms the first time",
        times.len()
    );
    Ok(())
}

/// Leaves a session alone and measures the processor time it uses.
///
/// # Arguments
/// * `program` - The program.
///
/// # Errors
/// Returns an error when a process is gone.
pub fn idle(program: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let folder = std::env::temp_dir();
    let session = Session::open(program, SHELL, &desktop, &folder)?;
    thread::sleep(QUIET);
    let (family, frames) = (session.app.family()?, frames(&session.app));
    let before = spent(&family)?;
    let started = Instant::now();
    thread::sleep(WATCHED);
    let after = spent(&family)?;
    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
    for (process, (then, now)) in family.iter().zip(before.iter().zip(&after)) {
        let used = (*now - *then).as_secs_f64() * 1000.0;
        println!(
            "idle: {} used {:.0} ms of processor time per minute",
            process.name,
            used * MINUTE_MS / elapsed
        );
    }
    println!(
        "idle: {} frames in {:.0} s",
        self::frames(&session.app) - frames,
        elapsed / 1000.0
    );
    session.close().map(|_| ())
}

/// Reads the processor time of some processes.
///
/// # Arguments
/// * `family` - The processes.
///
/// # Returns
/// One time per process.
///
/// # Errors
/// Returns an error when one is gone.
fn spent(family: &[Process]) -> XResult<Vec<Duration>> {
    family
        .iter()
        .map(|process| processor_time(process.id))
        .collect()
}

/// Counts the frames drawn so far.
///
/// # Arguments
/// * `app` - The run.
///
/// # Returns
/// The count.
fn frames(app: &App) -> usize {
    app.trace("frames.txt")
        .iter()
        .filter(|(_, event)| event.starts_with("frame "))
        .count()
}

/// Measures the memory of Rustle, its shell and its console host with one quiet session.
///
/// # Arguments
/// * `program` - The program.
///
/// # Errors
/// Returns an error when a process is gone.
pub fn memory(program: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let folder = std::env::temp_dir();
    let session = Session::open(program, SHELL, &desktop, &folder)?;
    thread::sleep(QUIET);
    for process in session.app.family()? {
        let [private, reserved] =
            private_memory(process.id)?.map(|bytes| bytes as f64 / 1_000_000.0);
        println!(
            "memory: {} {private:.1} MB in memory of its own, {reserved:.1} MB reserved",
            process.name
        );
    }
    session.close().map(|_| ())
}
