use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::i18n::Language;
use rustle_shell::ShellKind;
use rustle_windows::shells;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_RETURN, VK_UP};

use super::super::blocks::{prompt_after, prompt_count};
use super::super::frames::since;
use super::super::hands::write;
use super::super::keyboard::stroke;
use super::super::live::{App, Profile, Session, settings_with};
use super::super::meter::{Clock, tap};
use super::super::processes::Watched;
use super::Suite;
use super::kit::TOOL;
use crate::util::{XResult, io_context};

const LIMIT: Duration = Duration::from_secs(60);
const MOMENT: Duration = Duration::from_millis(5);
const RECALL: Duration = Duration::from_millis(60);
const READY: &str = "ready.txt";
const FRAMES: &str = "frames.txt";
const STARTS: &str = "starts.txt";
pub const RESTS: f64 = 500.0;
const BLINKS: usize = 2;
const AREA: [i32; 4] = [10, 10, 1000, 620];
const FRAME: &str = "frame ";
const CMD: &str = "cmd";

pub struct Place {
    pub name: String,
    pub shell: String,
    pub kind: ShellKind,
    pub blocks: bool,
}

pub struct Pane<'a> {
    pub session: Session<'a>,
    pub clock: Clock,
    kind: ShellKind,
    blocks: bool,
    folder: &'a Path,
}

/// Lists where a flood may run: Command Prompt, the first PowerShell and Git Bash with blocks, and a plain terminal.
///
/// # Returns
/// Those this PC has.
pub fn places() -> Vec<Place> {
    let found = shells();
    let with_blocks = [ShellKind::Cmd, ShellKind::PowerShell, ShellKind::Bash]
        .into_iter()
        .filter_map(|kind| found.iter().find(|shell| shell.kind == kind))
        .map(|shell| Place {
            name: shell.name.clone(),
            shell: shell.id.clone(),
            kind: shell.kind,
            blocks: true,
        });
    let plain = Place {
        name: "plain terminal".to_string(),
        shell: CMD.to_string(),
        kind: ShellKind::Cmd,
        blocks: false,
    };
    with_blocks.chain([plain]).collect()
}

impl<'a> Pane<'a> {
    /// Opens Rustle with one shell in the folder of the suite's programs.
    ///
    /// # Arguments
    /// * `suite` - The run.
    /// * `place` - The shell, with blocks or without.
    ///
    /// # Returns
    /// The pane, at a prompt.
    ///
    /// # Errors
    /// Returns an error when the shell does not get there.
    pub fn open(suite: &Suite<'a>, place: &Place) -> XResult<Self> {
        let classic = if place.blocks { "" } else { "\"cmd\"" };
        let root = settings_with(&format!(
            "[shell]\ndefault = \"{}\"\nclassic = [{classic}]\n",
            place.shell
        ))?;
        let app = App::start_on(suite.program, root, Profile::None)?;
        let session = Session::of(app, suite.desktop, suite.folder)?;
        let pane = Self {
            clock: Clock::of(&session.app)?,
            session,
            kind: place.kind,
            blocks: place.blocks,
            folder: suite.folder,
        };
        pane.session.window.place(AREA)?;
        let ready = suite.kit.file(READY);
        let _ = fs::remove_file(&ready);
        let folder = suite.kit.root().display();
        let line = match pane.kind {
            ShellKind::Cmd => format!("cd /d \"{folder}\"&echo ready>{READY}"),
            ShellKind::Bash => format!("cd '{folder}'; echo ready >{READY}"),
            _ => format!("cd '{folder}'; 'ready' >{READY}"),
        };
        pane.ended(0)?;
        let before = pane.prompts();
        pane.enter(&line)?;
        soon("going to the suite's folder", LIMIT, || {
            Ok(ready.is_file().then_some(()))
        })
        .inspect_err(|_| {
            let _ = pane.keep("not-ready");
        })?;
        pane.ended(before)?;
        Ok(pane)
    }

    /// Writes the line that runs one of the suite's inner programs in this shell.
    ///
    /// # Arguments
    /// * `args` - The program and its arguments, none of which needs quotes.
    ///
    /// # Returns
    /// The line.
    pub fn line(&self, args: &str) -> String {
        let here = if self.kind == ShellKind::Bash {
            "./"
        } else {
            r".\"
        };
        format!("{here}{TOOL} pc inside {args}")
    }

    /// Types a line and presses Enter.
    ///
    /// # Arguments
    /// * `line` - The line.
    ///
    /// # Returns
    /// When Enter went down, on Rustle's clock.
    ///
    /// # Errors
    /// Returns an error when Rustle is not in front or Windows does not take the keys.
    pub fn enter(&self, line: &str) -> XResult<f64> {
        write(line)?;
        tap(self.session.window, VK_RETURN, &self.clock)
    }

    /// Runs the last line again, from the history.
    ///
    /// # Returns
    /// When Enter went down, on Rustle's clock.
    ///
    /// # Errors
    /// Returns an error when Rustle is not in front or Windows does not take the keys.
    pub fn again(&self) -> XResult<f64> {
        stroke(&[VK_UP])?;
        thread::sleep(RECALL);
        tap(self.session.window, VK_RETURN, &self.clock)
    }

    /// Counts the prompts so far.
    ///
    /// # Returns
    /// The count, always zero in a plain terminal.
    pub fn prompts(&self) -> usize {
        prompt_count(&self.session)
    }

    /// Waits for the prompt after a command, which only shells with blocks announce.
    ///
    /// # Arguments
    /// * `before` - The prompts seen before the command.
    ///
    /// # Errors
    /// Returns an error when it does not come.
    pub fn ended(&self, before: usize) -> XResult<()> {
        if self.blocks {
            prompt_after(&self.session, before, "a prompt")
        } else {
            Ok(())
        }
    }

    /// Tells whether the shell announces its commands and prompts.
    ///
    /// # Returns
    /// False in a plain terminal.
    pub fn has_blocks(&self) -> bool {
        self.blocks
    }

    /// Waits a while for a flood to stop: for the next prompt or, where none is told, for its program to end or the window to rest.
    ///
    /// # Arguments
    /// * `before` - The prompts seen before the command.
    /// * `watched` - The program that prints, unless it is the shell.
    /// * `limit` - How long.
    ///
    /// # Returns
    /// Whether it stopped.
    pub fn stopped_within(
        &self,
        before: usize,
        watched: Option<&Watched>,
        limit: Duration,
    ) -> bool {
        let stopped = || match watched {
            _ if self.blocks => self.prompts() > before,
            Some(program) => program.ended().is_some(),
            None => self.rests(RESTS),
        };
        soon("a stop", limit, || Ok(stopped().then_some(()))).is_ok()
    }

    /// Tells whether the window has shown nothing new for a while but the blinking cursor.
    ///
    /// # Arguments
    /// * `time` - How long, in milliseconds.
    ///
    /// # Returns
    /// False while something prints.
    pub fn rests(&self, time: f64) -> bool {
        self.frames(self.clock.now() - time).len() <= BLINKS
    }

    /// Keeps a picture and Rustle's traces of something that went wrong.
    ///
    /// # Arguments
    /// * `name` - What they are called.
    ///
    /// # Errors
    /// Returns an error when they cannot be written.
    pub fn keep(&self, name: &str) -> XResult<()> {
        self.session.picture(name)?;
        for trace in [FRAMES, STARTS] {
            fs::copy(
                self.session.app.root().join(trace),
                self.folder.join(format!("{name}-{trace}")),
            )
            .map_err(io_context("keep a trace"))?;
        }
        Ok(())
    }

    /// Lists when frames were presented.
    ///
    /// # Arguments
    /// * `from` - Since when, on Rustle's clock.
    ///
    /// # Returns
    /// The moments, in order.
    pub fn frames(&self, from: f64) -> Vec<f64> {
        self.events(FRAME, from)
    }

    /// Lists when something of the frame trace happened.
    ///
    /// # Arguments
    /// * `event` - Its first words.
    /// * `from` - Since when, on Rustle's clock.
    ///
    /// # Returns
    /// The moments, in order.
    pub fn events(&self, event: &str, from: f64) -> Vec<f64> {
        since(&self.session.app.trace(FRAMES), event, from)
    }

    /// Finds the first prompt after a moment and the frame that shows it.
    ///
    /// # Arguments
    /// * `from` - The moment, on Rustle's clock.
    ///
    /// # Returns
    /// Both moments, or `None` when one is missing.
    pub fn prompt_since(&self, from: f64) -> Option<(f64, f64)> {
        let prompts = since(&self.session.app.trace(STARTS), "prompt", from);
        let prompt = *prompts.first()?;
        Some((prompt, *self.frames(prompt).first()?))
    }

    /// Closes Rustle and keeps its folders.
    ///
    /// # Errors
    /// Returns an error when something it started stays.
    pub fn close(&mut self) -> XResult<()> {
        self.session.finish(Language::En).map(|_| ())
    }
}

/// Waits until something is there, looking far more often than `wait_for`.
///
/// # Arguments
/// * `what` - What is awaited, for the error.
/// * `limit` - How long to wait.
/// * `ready` - Gives the value once it is there.
///
/// # Returns
/// The value.
///
/// # Errors
/// Returns an error when the time runs out.
pub fn soon<T>(
    what: &str,
    limit: Duration,
    mut ready: impl FnMut() -> XResult<Option<T>>,
) -> XResult<T> {
    let start = Instant::now();
    loop {
        if let Some(value) = ready()? {
            return Ok(value);
        }
        if start.elapsed() > limit {
            return Err(format!("{what} did not happen in {limit:?}"));
        }
        thread::sleep(MOMENT);
    }
}

/// Removes a file of an earlier round, so that only the next one can write it.
///
/// # Arguments
/// * `file` - The file.
///
/// # Errors
/// Returns an error when it is there and stays.
pub fn forget(file: &Path) -> XResult<()> {
    if file.exists() {
        fs::remove_file(file).map_err(io_context("remove old notes"))?;
    }
    Ok(())
}
