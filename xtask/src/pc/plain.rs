use std::fs;
use std::path::Path;
use std::time::Duration;

use rustle_core::format;
use rustle_core::i18n::{Language, Text};
use rustle_shell::{ShellKind, ShellProfile};
use rustle_windows::shells;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_OEM_COMMA};

use super::desktop::Desktop;
use super::keyboard::stroke;
use super::live::{Session, label};
use crate::util::XResult;

const LIMIT: Duration = Duration::from_secs(45);
const SETTINGS_AREA: [i32; 4] = [120, 80, 800, 600];
const PROMPTS: &str = "starts.txt";
const OTHER: &str = "cmd";
const REFUSED: &str = "may not run its integration";
const FOREIGN: &str = "console host is missing or was blocked";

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
    let mut session = Session::open(program, OTHER, &desktop, folder)?;
    let main = session.window;
    stroke(&[VK_CONTROL, VK_OEM_COMMA])?;
    session.window = session
        .app
        .window_titled(label(Text::SettingsWindowTitle))?;
    session.window.place(SETTINGS_AREA)?;
    for shell in powershells() {
        session.press(&format::shell_blocks(Language::En, &shell.name))?;
    }
    session.picture("plain-settings")?;
    session.press(label(Text::Close))?;
    session.window = main;
    use_each(&session, "plain")
}

/// Uses each PowerShell in a copy of Rustle without its console host, which must show plain terminals.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn without_host(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let session = Session::open(program, OTHER, &desktop, folder)?;
    use_each(&session, "no-host")?;
    told(&session, FOREIGN)
}

/// Uses each PowerShell where a policy limits it, which must show plain terminals.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn limited(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let session = Session::open(program, OTHER, &desktop, folder)?;
    use_each(&session, "limited")?;
    told(&session, REFUSED)
}

/// Checks that each PowerShell noted why it is a plain terminal.
///
/// # Arguments
/// * `session` - The run.
/// * `reason` - What Rustle's log must say.
///
/// # Errors
/// Returns an error when the log says it less often.
fn told(session: &Session<'_>, reason: &str) -> XResult<()> {
    let logs = fs::read_dir(session.app.root().join("logs"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| fs::read_to_string(file.path()).ok());
    let told: usize = logs.map(|text| text.matches(reason).count()).sum();
    println!("plain: {told} times \"{reason}\"");
    if told < powershells().len() {
        return Err("a session did not say why it is plain".to_string());
    }
    Ok(())
}

/// Opens a session of each PowerShell and runs a typed command in it.
///
/// # Arguments
/// * `session` - The run.
/// * `name` - The start of the pictures' names.
///
/// # Errors
/// Returns an error when a command does not run or a session has the command editor.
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
    if session
        .app
        .trace(PROMPTS)
        .iter()
        .any(|(_, event)| event == "prompt")
    {
        return Err("a session has the command editor".to_string());
    }
    Ok(())
}
