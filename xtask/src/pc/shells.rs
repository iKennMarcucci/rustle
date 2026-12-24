use std::path::Path;
use std::time::{Duration, Instant};

use rustle_core::i18n::Text;
use rustle_windows::shells;

use super::app::{Session, all_gone, label};
use super::desktop::Desktop;
use crate::util::XResult;

const FIRST_COMMAND: Duration = Duration::from_secs(45);
const HOST: &str = "OpenConsole.exe";

/// Runs a typed command in every installed shell, each in a tab of its own, then closes the tabs and the window.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn check(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let session = Session::open(program, "", &desktop, folder)?;
    let found = shells();
    for (index, shell) in found.iter().enumerate() {
        if index > 0 {
            session.press(label(Text::NewSessionOptions))?;
            if index == 1 {
                session.picture("menu")?;
            }
            session.press(&shell.name)?;
        }
        let proof = session.app.root().join(format!("{}.txt", shell.id));
        let command = greeting(&shell.id, &proof);
        let started = Instant::now();
        let said = session.prove(&command, &proof, FIRST_COMMAND)?;
        println!(
            "shells: {}: \"{said}\" after {} ms",
            shell.name,
            started.elapsed().as_millis()
        );
        session.picture(&format!("shell-{}", shell.id))?;
    }
    let family = session.app.family()?;
    let hosts = family.iter().filter(|one| one.name == HOST).count();
    println!(
        "shells: {} shells, {hosts} console hosts of Rustle's own",
        found.len()
    );
    if hosts != found.len() {
        return Err(format!("expected {} console hosts", found.len()));
    }
    for _ in &found {
        session.press(label(Text::CloseSession))?;
    }
    all_gone(&family[1..])?;
    session.picture("closed")?;
    println!(
        "shells: closing the tabs ended {} programs",
        family.len() - 1
    );
    session.press(label(Text::NewSession))?;
    let proof = session.app.root().join("last.txt");
    let command = greeting(&found[0].id, &proof);
    session.prove(&command, &proof, FIRST_COMMAND)?;
    let ended = session.close()?;
    println!("shells: closing the window ended {ended} programs");
    Ok(())
}

/// Writes a command that greets on the screen and in a file.
///
/// # Arguments
/// * `shell` - The shell's id.
/// * `proof` - The file.
///
/// # Returns
/// The command line.
fn greeting(shell: &str, proof: &Path) -> String {
    let file = proof.display();
    match shell {
        "cmd" => format!("echo Hello from Command Prompt %COMSPEC% > \"{file}\" & type \"{file}\""),
        "git-bash" => format!(
            "echo \"Hello from $(uname -o) bash $BASH_VERSION in $PWD\" | tee '{}'",
            proof.to_string_lossy().replace('\\', "/")
        ),
        _ => format!(
            "\"Hello from PowerShell $($PSVersionTable.PSVersion), ñ €\" | Tee-Object '{file}'"
        ),
    }
}
