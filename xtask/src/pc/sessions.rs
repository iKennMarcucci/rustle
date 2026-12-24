use std::fs;
use std::path::Path;
use std::time::Duration;

use rustle_core::dirs::CONFIG_DIR;
use rustle_core::i18n::Text;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_D, VK_OEM_COMMA, VK_SHIFT, VK_T};

use super::desktop::{Desktop, wait_for};
use super::keyboard::stroke;
use super::live::{Session, label};
use crate::util::XResult;

const DEFAULT: &str = "powershell";
const OTHER: &str = "Command Prompt";
const OTHER_PROGRAM: &str = "cmd.exe";
const LIMIT: Duration = Duration::from_secs(30);
const MAIN_AREA: [i32; 4] = [10, 10, 1000, 700];
const SETTINGS_AREA: [i32; 4] = [120, 80, 800, 600];

/// Checks that a shell other than the default one is kept on split and on reopening, then makes it the default in Settings.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn check(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let mut session = Session::open(program, DEFAULT, &desktop, folder)?;
    session.press(label(Text::NewSessionOptions))?;
    session.press(OTHER)?;
    runs_other(&session, "opened", 1)?;
    stroke(&[VK_CONTROL, VK_SHIFT, VK_D])?;
    runs_other(&session, "split", 2)?;
    session.picture("session-split")?;
    session.pin()?;
    session.press(label(Text::CloseSession))?;
    count(&session, 0)?;
    session.picture("session-closed")?;
    session.press(OTHER)?;
    runs_other(&session, "reopened", 2)?;
    session.picture("session-reopened")?;
    prefer(&mut session)?;
    stroke(&[VK_CONTROL, VK_SHIFT, VK_T])?;
    runs_other(&session, "preferred", 3)?;
    session.picture("session-preferred")?;
    let ended = session.close()?;
    println!("sessions: closing the window ended {ended} programs");
    Ok(())
}

/// Waits until a number of panes run the other shell.
///
/// # Arguments
/// * `session` - The run.
/// * `wanted` - How many.
///
/// # Errors
/// Returns an error when there are more or fewer.
fn count(session: &Session<'_>, wanted: usize) -> XResult<()> {
    wait_for(&format!("running {OTHER} {wanted} times"), LIMIT, || {
        let family = session.app.family().ok()?;
        let running = family
            .iter()
            .filter(|process| process.name.eq_ignore_ascii_case(OTHER_PROGRAM));
        (running.count() == wanted).then_some(())
    })
}

/// Checks that the pane with the keyboard runs the other shell.
///
/// # Arguments
/// * `session` - The run.
/// * `step` - What was just done, which names the proof.
/// * `panes` - How many panes run it now.
///
/// # Errors
/// Returns an error when another shell answers.
fn runs_other(session: &Session<'_>, step: &str, panes: usize) -> XResult<()> {
    count(session, panes)?;
    let proof = session.app.root().join(format!("{step}.txt"));
    let line = format!(
        "echo {step} %COMSPEC% > \"{0}\" & type \"{0}\"",
        proof.display()
    );
    let said = session.prove(&line, &proof, LIMIT)?;
    println!("sessions: {step}: \"{said}\", {panes} panes");
    if said.to_lowercase().ends_with(OTHER_PROGRAM) {
        Ok(())
    } else {
        Err(format!("the {step} session runs another shell"))
    }
}

/// Makes the other shell the default one in Settings.
///
/// # Arguments
/// * `session` - The run.
///
/// # Errors
/// Returns an error when the settings file does not say so.
fn prefer(session: &mut Session<'_>) -> XResult<()> {
    let main = session.window;
    stroke(&[VK_CONTROL, VK_OEM_COMMA])?;
    session.window = session
        .app
        .window_titled(label(Text::SettingsWindowTitle))?;
    session.window.place(SETTINGS_AREA)?;
    session.press(label(Text::DefaultShell))?;
    session.picture("settings-shells")?;
    session.press(OTHER)?;
    let settings = session.app.root().join(CONFIG_DIR).join("config.toml");
    wait_for("saving the default shell", LIMIT, || {
        let text = fs::read_to_string(&settings).ok()?;
        text.contains("default = \"cmd\"").then_some(())
    })?;
    session.picture("settings-shell-chosen")?;
    session.press(label(Text::Close))?;
    session.window = main;
    main.place(MAIN_AREA)?;
    println!("sessions: Settings made {OTHER} the default shell");
    Ok(())
}
