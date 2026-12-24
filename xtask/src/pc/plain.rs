use std::fs;
use std::path::Path;
use std::time::Duration;

use rustle_core::format;
use rustle_core::i18n::{Language, Text};
use rustle_shell::{ShellKind, ShellProfile};
use rustle_windows::shells;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_OEM_COMMA};

use super::desktop::{Desktop, Shown, click, point_at, wait_for};
use super::keyboard::stroke;
use super::live::{Session, label};
use crate::util::XResult;

const LIMIT: Duration = Duration::from_secs(45);
const REPLY: Duration = Duration::from_secs(10);
const SETTINGS_AREA: [i32; 4] = [120, 80, 800, 600];
const REFUSED: &str = "may not run its integration";

/// Finds the PowerShells of this PC.
///
/// # Returns
/// The shells.
fn powershells() -> Vec<ShellProfile> {
    let mut found = shells();
    found.retain(|shell| shell.kind == ShellKind::PowerShell);
    found
}

/// Turns the blocks of each PowerShell off in Settings and uses it as a plain terminal.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn chosen(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let session = Session::open(program, "", &desktop, folder)?;
    stroke(&[VK_CONTROL, VK_OEM_COMMA])?;
    let settings = wait_for("the Settings window", REPLY, || {
        Shown::find(session.app.id(), label(Text::SettingsWindowTitle))
    })?;
    settings.place(SETTINGS_AREA)?;
    for shell in powershells() {
        press_in(
            &desktop,
            settings,
            &format::shell_blocks(Language::En, &shell.name),
        )?;
    }
    session.picture("plain-settings")?;
    press_in(&desktop, settings, label(Text::Close))?;
    use_each(&session, "plain")
}

/// Uses each PowerShell where a policy limits it, which must show plain terminals and say so once.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn limited(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let session = Session::open(program, "", &desktop, folder)?;
    use_each(&session, "limited")?;
    let logs = fs::read_dir(session.app.root().join("logs"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| fs::read_to_string(file.path()).ok());
    let told: usize = logs.map(|text| text.matches(REFUSED).count()).sum();
    println!("plain: {told} sessions said that they are limited");
    if told < powershells().len() {
        return Err("no session said that PowerShell is limited".to_string());
    }
    Ok(())
}

/// Clicks a control of a window by its name.
///
/// # Arguments
/// * `desktop` - The connection to UI Automation.
/// * `window` - The window.
/// * `name` - The name.
///
/// # Errors
/// Returns an error when it does not appear.
fn press_in(desktop: &Desktop, window: Shown, name: &str) -> XResult<()> {
    let control = wait_for(&format!("showing \"{name}\""), REPLY, || {
        desktop
            .controls(window)
            .ok()?
            .into_iter()
            .filter(|control| control.name == name && control.area.right > control.area.left)
            .min_by_key(|control| (control.area.top, -control.area.left))
    })?;
    let area = control.area;
    point_at((area.left + area.right) / 2, (area.top + area.bottom) / 2)?;
    click()
}

/// Opens a session of each PowerShell and runs a typed command in it.
///
/// # Arguments
/// * `session` - The run.
/// * `name` - The start of the pictures' names.
///
/// # Errors
/// Returns an error when a command does not run.
fn use_each(session: &Session<'_>, name: &str) -> XResult<()> {
    for shell in powershells() {
        session.press(label(Text::NewSessionOptions))?;
        session.press(&shell.name)?;
        let proof = session.app.root().join(format!("{name}-{}.txt", shell.id));
        let line = format!(
            "\"$($ExecutionContext.SessionState.LanguageMode) {}\" | Tee-Object '{}'",
            shell.name,
            proof.display()
        );
        let said = session.prove(&line, &proof, LIMIT)?;
        println!("plain: {name}: \"{said}\"");
        session.picture(&format!("{name}-{}", shell.id))?;
    }
    Ok(())
}
