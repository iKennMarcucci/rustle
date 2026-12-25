use std::fs;
use std::path::Path;
use std::time::Duration;

use rustle_core::format;
use rustle_core::i18n::{Language, Text};
use rustle_shell::{ShellKind, ShellProfile};
use rustle_windows::shells;
use windows::Win32::UI::Accessibility::UIA_MenuItemControlTypeId;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_OEM_COMMA};

use super::desktop::{Desktop, click, point_at, wait_for};
use super::keyboard::stroke;
use super::live::{Session, label};
use super::shells::{BASH_STARTUP, HELD_KEYS};
use crate::util::{XResult, io_context};

const LIMIT: Duration = Duration::from_secs(45);
const SETTINGS_AREA: [i32; 4] = [120, 80, 800, 600];
const PROMPTS: &str = "starts.txt";
const OTHER: &str = "cmd";
const WITH_BLOCKS: [ShellKind; 3] = [ShellKind::PowerShell, ShellKind::Cmd, ShellKind::Bash];
const EARLY: &str = "typed early";
const BASH_PRINTS: &str = "echo 'Agent pid 1234'\nsleep 2\n";
const PLAIN: &str = "plain";
const LIMITED: &str = "limited";
const REFUSED: &str = "may not run its integration";
const FOREIGN: &str = "console host is missing or was blocked";

/// Finds the shells of some kinds on this PC.
///
/// # Arguments
/// * `kinds` - The kinds.
///
/// # Returns
/// The shells.
fn of_kinds(kinds: &[ShellKind]) -> Vec<ShellProfile> {
    let mut found = shells();
    found.retain(|shell| kinds.contains(&shell.kind));
    found
}

/// Waits until the command editor has had some prompts.
///
/// # Arguments
/// * `session` - The run.
/// * `count` - How many.
///
/// # Errors
/// Returns an error when they do not come.
fn prompts(session: &Session<'_>, count: usize) -> XResult<()> {
    wait_for(&format!("{count} prompts"), LIMIT, || {
        (prompt_count(session) >= count).then_some(())
    })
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

/// Turns the blocks of each shell off in Settings and uses it as a plain terminal, also one that had blocks and is started again.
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
    let startup = session.app.root().join("state").join(BASH_STARTUP);
    fs::write(startup, BASH_PRINTS).map_err(io_context("write a startup file"))?;
    let found = of_kinds(&WITH_BLOCKS);
    let first = found.first().ok_or("no shell with blocks")?;
    prompts(&session, 1)?;
    open(&session, first)?;
    prompts(&session, 2)?;
    session.enter("exit")?;
    session.named(label(Text::Restart))?;
    let main = session.window;
    stroke(&[VK_CONTROL, VK_OEM_COMMA])?;
    session.window = session
        .app
        .window_titled(label(Text::SettingsWindowTitle))?;
    session.window.place(SETTINGS_AREA)?;
    for shell in &found {
        session.press(&format::shell_blocks(Language::En, &shell.name))?;
    }
    session.picture("plain-settings")?;
    session.press(label(Text::Close))?;
    session.window = main;
    let before = prompt_count(&session);
    session.press(label(Text::Restart))?;
    use_one(&session, "restarted", first)?;
    use_each(&session, PLAIN, &found)?;
    no_editor(&session, before)
}

/// Uses each shell in a copy of Rustle without its console host, which must show plain terminals.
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
    let found = of_kinds(&WITH_BLOCKS);
    use_each(&session, "no-host", &found)?;
    no_editor(&session, 0)?;
    told(&session, FOREIGN, found.len() + 1)
}

/// Uses each PowerShell where a policy limits it, which must show plain terminals while Command Prompt keeps its blocks.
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
    prompts(&session, 1)?;
    let found = of_kinds(&[ShellKind::PowerShell]);
    use_each(&session, LIMITED, &found)?;
    no_editor(&session, 1)?;
    told(&session, REFUSED, found.len())
}

/// Checks that each session noted why it is a plain terminal.
///
/// # Arguments
/// * `session` - The run.
/// * `reason` - What Rustle's log must say.
/// * `wanted` - How often, at least.
///
/// # Errors
/// Returns an error when the log says it less often.
fn told(session: &Session<'_>, reason: &str, wanted: usize) -> XResult<()> {
    let logs = fs::read_dir(session.app.root().join("logs"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| fs::read_to_string(file.path()).ok());
    let told: usize = logs.map(|text| text.matches(reason).count()).sum();
    println!("plain: {told} times \"{reason}\"");
    if told < wanted {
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

/// Opens a session of a shell, which the menu does not name when it is the default one.
///
/// # Arguments
/// * `session` - The run.
/// * `shell` - The shell.
///
/// # Errors
/// Returns an error when the menu does not offer it.
fn open(session: &Session<'_>, shell: &ShellProfile) -> XResult<()> {
    if shell.id == OTHER {
        return session.press(label(Text::NewSession));
    }
    session.press(label(Text::NewSessionOptions))?;
    let area = wait_for(&format!("offering {}", shell.name), LIMIT, || {
        let found = session.named(&shell.name).ok()?;
        let entry = found
            .iter()
            .find(|control| control.kind == UIA_MenuItemControlTypeId);
        entry.map(|entry| entry.area)
    })?;
    point_at((area.left + area.right) / 2, (area.top + area.bottom) / 2)?;
    click()
}

/// Opens a session of each shell and types in it.
///
/// # Arguments
/// * `session` - The run.
/// * `name` - The start of the pictures' names.
/// * `shells` - The shells.
///
/// # Errors
/// Returns an error when a command does not run.
fn use_each(session: &Session<'_>, name: &str, shells: &[ShellProfile]) -> XResult<()> {
    for shell in shells {
        open(session, shell)?;
        use_one(session, name, shell)?;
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
    let file = proof.display();
    let mode = if name == LIMITED {
        "Constrained"
    } else {
        "Full"
    };
    let (first, line, wanted) = match shell.kind {
        ShellKind::Cmd => (
            format!("set EARLY={EARLY}"),
            format!("echo {}, %EARLY%> \"{file}\" & type \"{file}\"", shell.name),
            format!("{}, {EARLY}", shell.name),
        ),
        ShellKind::Bash => (
            format!("early='{EARLY}'"),
            format!("echo \"{}, $early\" | tee '{file}'", shell.name),
            format!("{}, {EARLY}", shell.name),
        ),
        _ => (
            format!("$early = '{EARLY}'"),
            format!(
                "\"$($ExecutionContext.SessionState.LanguageMode) {}, $early\" | Tee-Object '{file}'",
                shell.name
            ),
            format!("{mode}Language {}, {EARLY}", shell.name),
        ),
    };
    let limit = if name == PLAIN && shell.kind == ShellKind::Bash {
        HELD_KEYS
    } else {
        LIMIT
    };
    session.enter(&first)?;
    session.prove(&line, &proof, &wanted, limit)?;
    println!("plain: {name}: \"{wanted}\"");
    session.picture(&format!("{name}-{}", shell.id))?;
    Ok(())
}
