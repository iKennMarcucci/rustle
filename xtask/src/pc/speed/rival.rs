use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;

use rustle_pty::own_environment;
use rustle_windows::{Folder, known_folder};

use super::super::desktop::{Shown, wait_for};
use super::super::hands::ask_to_close;
use super::super::processes::running;
use super::super::runner::on_a_runner;
use super::kit::{Kit, TOOL};
use crate::util::{XResult, io_context};

const STARTER: &str = r"Microsoft\WindowsApps\wt.exe";
const SETTINGS: &str = r"Packages\Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState\settings.json";
const PROGRAM: &str = "WindowsTerminal.exe";
const OPENS: Duration = Duration::from_secs(30);
const CLOSES: Duration = Duration::from_secs(3);
const PAINTS: Duration = Duration::from_millis(500);

pub struct Rival {
    starter: PathBuf,
    settings: PathBuf,
    before: Option<Vec<u8>>,
}

impl Rival {
    /// Finds Windows Terminal, leaving alone one that was never opened, because it would write its first settings.
    ///
    /// # Returns
    /// The program, or why it is not used.
    pub fn find() -> Result<Self, &'static str> {
        let local = known_folder(Folder::LocalData).ok_or("the user has no folder")?;
        let (starter, settings) = (local.join(STARTER), local.join(SETTINGS));
        if fs::symlink_metadata(&starter).is_err() {
            return Err("Windows Terminal is not installed");
        }
        let before = fs::read(&settings).ok();
        if before.is_none() && !on_a_runner() {
            return Err("Windows Terminal was never opened here");
        }
        let open = windows().map_or(0, |open| open.len());
        println!("speed: {open} windows of Windows Terminal were open before");
        Ok(Self {
            starter,
            settings,
            before,
        })
    }

    /// Runs one of the suite's inner programs in a new window, which closes with it.
    ///
    /// # Arguments
    /// * `kit` - The copy of this program to run.
    /// * `size` - Columns and rows, such as `80x24`.
    /// * `args` - The inner program and its arguments.
    /// * `done` - Tells whether it has ended.
    /// * `seen` - Gets the window while the program runs.
    ///
    /// # Errors
    /// Returns an error when the window does not open or the program does not end.
    pub fn run(
        &self,
        kit: &Kit,
        size: &str,
        args: &[&str],
        done: impl Fn() -> bool,
        seen: impl FnOnce(Shown) -> XResult<()>,
    ) -> XResult<()> {
        let before = windows()?;
        let status = Command::new(&self.starter)
            .env_clear()
            .envs(own_environment())
            .args(["-w", "new", "--size", &size.replace('x', ","), "new-tab"])
            .arg("--startingDirectory")
            .arg(kit.root())
            .arg(kit.file(TOOL))
            .args(["pc", "inside"])
            .args(args)
            .status()
            .map_err(io_context("start Windows Terminal"))?;
        if !status.success() {
            return Err(format!("Windows Terminal ended with {status}"));
        }
        let window = wait_for("opening Windows Terminal", OPENS, || {
            let now = windows().ok()?;
            now.into_iter().find(|window| !before.contains(window))
        })?;
        thread::sleep(PAINTS);
        let shown = seen(window);
        let ended = wait_for("the program in Windows Terminal", OPENS * 4, || {
            done().then_some(())
        });
        let closed = || (!window.is_open()).then_some(());
        if wait_for("", CLOSES, closed).is_err() {
            ask_to_close(window);
            wait_for("closing Windows Terminal", OPENS, closed)?;
        }
        ended.and(shown)
    }

    /// Checks that the settings of Windows Terminal are the ones it had.
    ///
    /// # Errors
    /// Returns an error when they changed.
    pub fn unchanged(&self) -> XResult<()> {
        match &self.before {
            Some(before) if fs::read(&self.settings).ok().as_ref() != Some(before) => {
                Err("the settings of Windows Terminal changed".to_string())
            }
            _ => Ok(()),
        }
    }
}

/// Lists the windows of Windows Terminal.
///
/// # Returns
/// The windows of every copy that runs.
///
/// # Errors
/// Returns an error when Windows does not list the processes.
fn windows() -> XResult<Vec<Shown>> {
    let copies = running()?;
    let copies = copies.iter().filter(|(_, (_, name))| name == PROGRAM);
    Ok(copies.flat_map(|(id, _)| Shown::all(*id)).collect())
}
