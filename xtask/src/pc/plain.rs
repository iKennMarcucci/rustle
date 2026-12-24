use std::fs;
use std::path::Path;
use std::time::Duration;

use rustle_core::format;
use rustle_core::i18n::{Language, Text};
use rustle_shell::{ShellKind, ShellProfile};
use rustle_windows::shells;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_OEM_COMMA};

use super::desktop::{Desktop, wait_for};
use super::keyboard::stroke;
use super::live::{Session, label};
use crate::util::XResult;

const LIMIT: Duration = Duration::from_secs(45);
const SETTINGS_AREA: [i32; 4] = [120, 80, 800, 600];
const PROMPTS: &str = "starts.txt";
const OTHER: &str = "cmd";
const EARLY: &str = "typed early";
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

/// Counts the prompts of the command editor.
///
/// # Arguments
/// * `session` - The run.
///
/// # Returns
/// The count.
fn prompt_count(session: &Session<'_>) -> usize {
    let events = session.app.trace(PROMPTS);
    events.iter().filter(|(_, event)| event == "prompt").count()
}

/// Turns the blocks of each PowerShell off in Settings and uses it as a plain terminal, also one that had blocks and is started again.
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
    let first = powershells().into_iter().next().ok_or("no PowerShell")?;
    open(&session, &first)?;
    wait_for("the first prompt", LIMIT, || {
        (prompt_count(&session) > 0).then_some(())
    })?;
    session.enter("exit")?;
    session.named(label(Text::Restart))?;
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
    let before = prompt_count(&session);
    session.press(label(Text::Restart))?;
    use_one(&session, "restarted", &first)?;
    use_each(&session, "plain")?;
    no_editor(&session, before)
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
    no_editor(&session, 0)?;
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
    no_editor(&session, 0)?;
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

/// Checks that no session has had the command editor since.
///
/// # Arguments
/// * `session` - The run.
/// * `before` - The prompts seen before.
///
/// # Errors
/// Returns an error when one had it.
fn no_editor(session: &Session<'_>, before: usize) -> XResult<()> {
    if prompt_count(session) > before {
        return Err("a session has the command editor".to_string());
    }
    Ok(())
}

/// Opens a session of a shell.
///
/// # Arguments
/// * `session` - The run.
/// * `shell` - The shell.
///
/// # Errors
/// Returns an error when the menu does not offer it.
fn open(session: &Session<'_>, shell: &ShellProfile) -> XResult<()> {
    session.press(label(Text::NewSessionOptions))?;
    session.press(&shell.name)
}

/// Opens a session of each PowerShell and types in it.
///
/// # Arguments
/// * `session` - The run.
/// * `name` - The start of the pictures' names.
///
/// # Errors
/// Returns an error when a command does not run.
fn use_each(session: &Session<'_>, name: &str) -> XResult<()> {
    for shell in powershells() {
        open(session, &shell)?;
        use_one(session, name, &shell)?;
    }
    Ok(())
}

/// Types two commands in a session that is just starting.
///
/// # Arguments
/// * `session` - The run.
/// * `name` - The start of the picture's name.
/// * `shell` - The shell of the session.
///
/// # Errors
/// Returns an error when they do not run in order.
fn use_one(session: &Session<'_>, name: &str, shell: &ShellProfile) -> XResult<()> {
    let proof = session.app.root().join(format!("{name}-{}.txt", shell.id));
    session.enter(&format!("$early = '{EARLY}'"))?;
    let line = format!(
        "\"$($ExecutionContext.SessionState.LanguageMode) {}, $early\" | Tee-Object '{}'",
        shell.name,
        proof.display()
    );
    let said = session.prove(&line, &proof, LIMIT)?;
    println!("plain: {name}: \"{said}\"");
    session.picture(&format!("{name}-{}", shell.id))?;
    if !said.ends_with(EARLY) {
        return Err("the lines typed early ran out of order".to_string());
    }
    Ok(())
}
