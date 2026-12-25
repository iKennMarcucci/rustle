use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use rustle_core::i18n::{Language, Text};
use rustle_windows::shells;

use super::desktop::{Desktop, wait_for};
use super::jobs::holding;
use super::live::{Profile, Session, all_gone, label, says};
use super::processes::{Process, of_sessions};
use crate::util::{XResult, io_context};

const FIRST_COMMAND: Duration = Duration::from_secs(45);
pub const HELD_KEYS: Duration = Duration::from_secs(15);
const GIT_BASH: &str = "git-bash";
pub const BASH_STARTUP: &str = ".bash_profile";
const BASH_ASKS: &str = r#"echo 'Agent pid 1234'
sleep 1
: > "$HOME/asks"
read -r -s -p 'Password: ' word
echo
printf '%s' "${#word}" > "$HOME/length"
sleep 2
IFS= read -r -n 200 -t 1 taken
printf '%s' "<$taken>" > "$HOME/taken"
"#;
const PASSWORD: &str = "Zq7-early-password";
const HOST: &str = "OpenConsole.exe";
const ENDLESS: &str = "ping -t 127.0.0.1";
const ENDLESS_PROGRAM: &str = "PING.EXE";

/// Runs a typed command in every installed shell while it loads, in Git Bash behind a password, each in a tab of its own, then closes the tabs with a program still running.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
/// * `profile` - Whether the shells read and write the user's own files.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn check(program: &Path, folder: &Path, profile: Profile) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let mut session = Session::open_with(program, "", profile, &desktop, folder)?;
    let home = session.app.root().join("state");
    fs::write(home.join(BASH_STARTUP), BASH_ASKS).map_err(io_context("write a startup file"))?;
    let found = shells();
    for (index, shell) in found.iter().enumerate() {
        if index > 0 {
            session.press(label(Text::NewSessionOptions))?;
            if index == 1 {
                session.picture("menu")?;
            }
            session.press(&shell.name)?;
        }
        let started = Instant::now();
        let limit = match shell.id.as_str() {
            GIT_BASH => HELD_KEYS,
            _ => FIRST_COMMAND,
        };
        let asks = profile == Profile::None && shell.id == GIT_BASH;
        if asks {
            wait_for("asking for a password", FIRST_COMMAND, || {
                home.join("asks").exists().then_some(())
            })?;
            session.enter(PASSWORD)?;
        }
        let said = greet(&session, &shell.id, &shell.id, limit)?;
        if asks {
            let length = PASSWORD.len().to_string();
            says(&home.join("length"), &length, Duration::ZERO)?;
            says(&home.join("taken"), "<>", Duration::ZERO)?;
        }
        println!(
            "shells: {}: \"{said}\" after {} ms",
            shell.name,
            started.elapsed().as_millis()
        );
        session.picture(&format!("shell-{}", shell.id))?;
        session.enter(ENDLESS)?;
    }
    let count = |family: &[Process], name: &str| {
        family
            .iter()
            .filter(|one| one.name.eq_ignore_ascii_case(name))
            .count()
    };
    let family = wait_for("starting a program in every shell", FIRST_COMMAND, || {
        let family = session.app.family().ok()?;
        (count(&family, ENDLESS_PROGRAM) == found.len()).then_some(family)
    })?;
    let hosts = count(&family, HOST);
    println!(
        "shells: {} shells with a program each, {hosts} console hosts of Rustle's own",
        found.len()
    );
    if hosts != found.len() {
        return Err(format!("expected {} console hosts", found.len()));
    }
    for _ in &found {
        session.press(label(Text::CloseSession))?;
    }
    let family = of_sessions(&family);
    all_gone(&family[1..])?;
    session.picture("closed")?;
    println!(
        "shells: closing the tabs ended {} programs",
        family.len() - 1
    );
    session.press(label(Text::NewSession))?;
    greet(&session, &found[0].id, "last", FIRST_COMMAND)?;
    session.enter(ENDLESS)?;
    let ended = session.finish(Language::En)?;
    println!("shells: closing the window ended {ended} programs");
    let files = holding(session.app.root(), &[PASSWORD.as_bytes()])?;
    if !files.is_empty() {
        return Err(format!("the password is in {files:?}"));
    }
    Ok(())
}

/// Types a command that makes a shell greet on the screen and in a file, and compares the greeting letter by letter.
///
/// # Arguments
/// * `session` - The run, with the shell's pane in front.
/// * `shell` - The shell's id.
/// * `name` - The file, without its extension.
/// * `limit` - How long the shell may take.
///
/// # Returns
/// The greeting.
///
/// # Errors
/// Returns an error when it does not come or a letter is wrong.
pub fn greet(
    session: &Session<'_>,
    shell: &str,
    name: &str,
    limit: Duration,
) -> XResult<&'static str> {
    let proof = session.app.root().join(format!("{name}.txt"));
    let (line, answer) = greeting(shell, &proof);
    session.prove(&line, &proof, answer, limit)?;
    Ok(answer)
}

/// Writes a command that greets on the screen and in a file.
///
/// # Arguments
/// * `shell` - The shell's id.
/// * `proof` - The file.
///
/// # Returns
/// The command line, and all that it has to print.
pub fn greeting(shell: &str, proof: &Path) -> (String, &'static str) {
    let file = proof.display();
    let edition = "\"Hello from PowerShell $($PSVersionTable.PSEdition), ñ €\"";
    match shell {
        "cmd" => (
            format!(
                "echo Hello from Command Prompt %CMDEXTVERSION% > \"{file}\" & type \"{file}\""
            ),
            "Hello from Command Prompt 2",
        ),
        GIT_BASH => (
            format!(
                "echo \"Hello from $(uname -o) ${{BASH_VERSION:+bash}}\" | tee '{}'",
                proof.to_string_lossy().replace('\\', "/")
            ),
            "Hello from Msys bash",
        ),
        "powershell" => (
            format!("{edition} | Tee-Object '{file}'"),
            "Hello from PowerShell Desktop, ñ €",
        ),
        _ => (
            format!("{edition} | Tee-Object '{file}'"),
            "Hello from PowerShell Core, ñ €",
        ),
    }
}
