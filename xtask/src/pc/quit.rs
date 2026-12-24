use std::path::Path;

use rustle_core::dirs::CONFIG_DIR;
use rustle_core::i18n::{Language, Text};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_OEM_COMMA};

use super::desktop::Desktop;
use super::keyboard::stroke;
use super::live::{Session, label};
use super::runner::only_on_a_runner;
use crate::util::XResult;

const SHELL: &str = "cmd";
const RESTARTS: usize = 5;
const SETTINGS_AREA: [i32; 4] = [160, 220, 800, 440];

/// Ends Rustle in every way that could leave the user without a window: closed and started again at once, and with Settings open.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work, or refuses outside a CI runner because it deletes everything Rustle keeps.
pub fn check(program: &Path, folder: &Path) -> XResult<()> {
    only_on_a_runner()?;
    let desktop = Desktop::connect()?;
    let mut session = Session::open(program, SHELL, &desktop, folder)?;
    let settings = session.app.root().join(CONFIG_DIR).join("config.toml");
    let (code, said) = session.app.purge(program)?;
    println!("quit: a purge while Rustle is open ended with {code}: {said}");
    if code != 1 || !settings.exists() {
        return Err("the purge did not leave an open Rustle alone".to_string());
    }
    for _ in 0..RESTARTS {
        session.restart(program)?;
    }
    println!("quit: {RESTARTS} times, a start right after the window closed opened a new one");
    stroke(&[VK_CONTROL, VK_OEM_COMMA])?;
    let other = session
        .app
        .window_titled(label(Text::SettingsWindowTitle))?;
    other.place(SETTINGS_AREA)?;
    session.picture("quit-with-settings")?;
    let ended = session.finish(Language::En)?;
    println!("quit: closing the main window with Settings open ended {ended} programs");
    let (code, said) = session.app.purge(program)?;
    println!("quit: a purge with Rustle closed ended with {code}: {said}");
    if code != 0 || settings.exists() {
        return Err("the purge left something behind".to_string());
    }
    Ok(())
}
