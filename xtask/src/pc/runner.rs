use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use rustle_core::format;
use rustle_core::i18n::{Language, Text};
use rustle_windows::shells;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;

use super::desktop::{Desktop, wait_for};
use super::keyboard::stroke;
use super::live::{Profile, Session, label};
use super::processes::of_sessions;
use super::resize::after_resize;
use super::shells::{self as greetings, greeting};
use crate::util::{XResult, io_context, run};

const RUNNER_VARIABLE: &str = "GITHUB_ACTIONS";
const GIT_BASH: &str = "git-bash";
const GIT_BASH_NAME: &str = "Git Bash";
const GIT_BASH_TITLE: &str = "64:/";
const LIMIT: Duration = Duration::from_secs(45);
const ANSWER: Duration = Duration::from_secs(3);
const SEARCH: Duration = Duration::from_secs(150);
const SILENT_FOLDER: &str = r"\\192.0.2.1\tools";
const USER_VARIABLES: &str = r"HKCU\Environment";

struct Away {
    place: PathBuf,
    hidden: PathBuf,
}

impl Away {
    /// Takes a program away until this is dropped.
    ///
    /// # Arguments
    /// * `place` - The program.
    ///
    /// # Errors
    /// Returns an error when Windows does not let it move.
    fn hide(place: PathBuf) -> XResult<Self> {
        let hidden = place.with_extension("away");
        fs::rename(&place, &hidden).map_err(io_context("take Git Bash away"))?;
        Ok(Self { place, hidden })
    }
}

impl Drop for Away {
    fn drop(&mut self) {
        let _ = fs::rename(&self.hidden, &self.place);
    }
}

/// Refuses to go on where a change to the PC, or a purge that missed its folder, would matter to somebody.
///
/// # Errors
/// Returns an error outside a CI runner.
pub fn only_on_a_runner() -> XResult<()> {
    match std::env::var_os(RUNNER_VARIABLE) {
        Some(_) => Ok(()),
        None => {
            Err("this suite only runs on a CI runner, where nobody can lose anything".to_string())
        }
    }
}

/// Uses every shell as a user's double click starts it, with their own profile, home and history.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn as_user(program: &Path, folder: &Path) -> XResult<()> {
    only_on_a_runner()?;
    greetings::check(program, folder, Profile::User)
}

/// Uses Rustle on a PC that has just lost Git Bash, then on one whose search path names a server that does not answer.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn broken(program: &Path, folder: &Path) -> XResult<()> {
    only_on_a_runner()?;
    let desktop = Desktop::connect()?;
    without_git_bash(program, &desktop, folder)?;
    with_a_silent_server(program, &desktop, folder)
}

/// Reopens a Git Bash session once Git Bash is gone and looks for it in the menu.
///
/// # Arguments
/// * `program` - The program.
/// * `desktop` - The connection to UI Automation.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
fn without_git_bash(program: &Path, desktop: &Desktop, folder: &Path) -> XResult<()> {
    let found = shells();
    let bash = found
        .iter()
        .find(|shell| shell.id == GIT_BASH)
        .ok_or("Git Bash is not installed")?;
    let stand_in = &found[0];
    let mut session = Session::open(program, GIT_BASH, desktop, folder)?;
    let proof = session.app.root().join("before.txt");
    session.prove(&after_resize(&greeting(GIT_BASH, &proof)), &proof, LIMIT)?;
    session.pin()?;
    let _away = Away::hide(bash.program.clone())?;
    session.restart(program)?;
    let stored = session.matching("the Git Bash session", |name| name.contains(GIT_BASH_TITLE))?;
    session.press(&stored[0].name)?;
    session.named(&format::shell_replaced(Language::En, &stand_in.name))?;
    session.picture("shell-replaced")?;
    let proof = session.app.root().join("after.txt");
    let said = session.prove(&greeting(&stand_in.id, &proof), &proof, LIMIT)?;
    println!("broken: the Git Bash session reopened with a notice: \"{said}\"");
    session.press(label(Text::NewSessionOptions))?;
    session.named(&format::install(Language::En, GIT_BASH_NAME))?;
    session.picture("git-bash-missing")?;
    let before = of_sessions(&session.app.family()?).len();
    session.press(GIT_BASH_NAME)?;
    if of_sessions(&session.app.family()?).len() != before {
        return Err("the entry of the missing Git Bash started something".to_string());
    }
    println!("broken: the menu shows Git Bash disabled, with where to get it");
    stroke(&[VK_ESCAPE])?;
    session.close().map(|_| ())
}

/// Starts Rustle and uses its window while the search for shells waits for a server that never answers.
///
/// # Arguments
/// * `program` - The program.
/// * `desktop` - The connection to UI Automation.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns an error when the window waits too or no session opens at the end.
fn with_a_silent_server(program: &Path, desktop: &Desktop, folder: &Path) -> XResult<()> {
    run(Command::new("reg.exe").args([
        "add",
        USER_VARIABLES,
        "/v",
        "Path",
        "/d",
        SILENT_FOLDER,
        "/f",
    ]))?;
    let started = Instant::now();
    let session = Session::open(program, "cmd", desktop, folder)?;
    let opened = started.elapsed();
    let asked = Instant::now();
    session.press(label(Text::NewSessionOptions))?;
    session.named(label(Text::NewIncognitoSession))?;
    let answered = asked.elapsed();
    session.picture("searching")?;
    let searching = session.app.family()?.len() == 1;
    stroke(&[VK_ESCAPE])?;
    wait_for("starting the shell", SEARCH, || {
        (session.app.family().ok()?.len() > 1).then_some(())
    })?;
    let found = started.elapsed();
    let proof = session.app.root().join("found.txt");
    let said = session.prove(&greeting("cmd", &proof), &proof, LIMIT)?;
    println!(
        "broken: with a silent server on the search path the window took {} ms, its menu {} ms and the shell {} ms: \"{said}\"",
        opened.as_millis(),
        answered.as_millis(),
        found.as_millis()
    );
    session.picture("searched")?;
    session.close()?;
    if !searching {
        return Err("the server answered at once, so this proved nothing".to_string());
    }
    if opened > ANSWER || answered > ANSWER {
        return Err("the window waited for the server".to_string());
    }
    Ok(())
}
