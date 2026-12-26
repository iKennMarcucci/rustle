#![allow(unsafe_code)]

use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

use rustle_core::i18n::Text;
use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW, HIGHCONTRASTW_FLAGS};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_C, VK_CONTROL, VK_ESCAPE, VK_OEM_COMMA};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETHIGHCONTRAST, SPI_SETHIGHCONTRAST, SPIF_SENDCHANGE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW,
};
use windows::core::PWSTR;

use super::blocks::{prompt_after, prompt_count};
use super::desktop::{Desktop, capture, failed, wait_for};
use super::hands::write;
use super::keyboard::stroke;
use super::live::{App, Profile, Session, label, settings_with};
use super::meter::drawn_area;
use super::runner::only_on_a_runner;
use crate::util::{XResult, io_context, run};

pub const HERE: &str = "here";
pub const SEEN: &str = "seen";
const MODES: [&str; 2] = ["dark", "light"];
const LIMIT: Duration = Duration::from_secs(30);
const SETTLES: Duration = Duration::from_secs(2);
const MOMENT: Duration = Duration::from_millis(300);
const OPEN_AREA: [i32; 4] = [10, 10, 1000, 700];
const SETTINGS_AREA: [i32; 4] = [120, 40, 860, 680];
const COLOURS: &str = "echo plain& dir /b C:\\Windows\\System32\\drivers\\etc& git log";
const WRONG: &str = "nosuchprogram";
const PART_OF_A_NAME: &str = "type C:\\Windows\\sy";
const SECTIONS: [Text; 2] = [Text::Appearance, Text::SectionKeyboard];

struct Contrast {
    flags: HIGHCONTRASTW_FLAGS,
    scheme: Vec<u16>,
}

impl Contrast {
    /// Reads whether high contrast is on and which colours it would use.
    ///
    /// # Returns
    /// The setting.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn read() -> XResult<Self> {
        let mut state = empty();
        let place = (&raw mut state).cast();
        let nothing = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
        unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, state.cbSize, Some(place), nothing) }
            .map_err(failed("read the high contrast setting"))?;
        let scheme = if state.lpszDefaultScheme.is_null() {
            Vec::new()
        } else {
            unsafe { state.lpszDefaultScheme.as_wide() }.to_vec()
        };
        Ok(Self {
            flags: state.dwFlags,
            scheme,
        })
    }

    /// Changes the setting until the user signs out, without writing it down.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn write(&self) -> XResult<()> {
        let mut scheme = self.scheme.clone();
        scheme.push(0);
        let mut state = HIGHCONTRASTW {
            dwFlags: self.flags,
            lpszDefaultScheme: PWSTR(scheme.as_mut_ptr()),
            ..empty()
        };
        let place = (&raw mut state).cast();
        unsafe {
            SystemParametersInfoW(
                SPI_SETHIGHCONTRAST,
                state.cbSize,
                Some(place),
                SPIF_SENDCHANGE,
            )
        }
        .map_err(failed("change the high contrast setting"))?;
        thread::sleep(SETTLES);
        let [window, text] = colours();
        println!(
            "contrast: high contrast is {}, windows are {window:06x} with {text:06x}",
            if self.is_on() { "on" } else { "off" },
        );
        Ok(())
    }

    /// Turns high contrast on and makes sure that Windows uses its colours.
    ///
    /// # Errors
    /// Returns an error when Windows refuses or changes nothing.
    fn turn_on(&self) -> XResult<()> {
        let [window, _] = colours();
        self.turned_on().write()?;
        if Self::read()?.is_on() && colours()[0] != window {
            Ok(())
        } else {
            Err("Windows took the setting but is not in high contrast".to_string())
        }
    }

    /// Tells whether high contrast is on.
    ///
    /// # Returns
    /// True when it is.
    fn is_on(&self) -> bool {
        self.flags.contains(HCF_HIGHCONTRASTON)
    }

    /// Gives the same setting turned on.
    ///
    /// # Returns
    /// The setting.
    fn turned_on(&self) -> Self {
        Self {
            flags: self.flags | HCF_HIGHCONTRASTON,
            scheme: self.scheme.clone(),
        }
    }
}

/// Reads the colours Windows gives to windows and their text.
///
/// # Returns
/// Both, as Windows stores them.
fn colours() -> [u32; 2] {
    [COLOR_WINDOW, COLOR_WINDOWTEXT].map(|part| unsafe { GetSysColor(part) })
}

/// Makes the structure Windows fills in.
///
/// # Returns
/// The structure, with its size.
fn empty() -> HIGHCONTRASTW {
    HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    }
}

/// Uses Rustle while Windows is in high contrast, from another process, so that the setting always comes back.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
/// * `word` - `here` to do it on a PC that somebody uses.
///
/// # Errors
/// Returns an error on a PC without the word, when something does not open or when the setting stays changed.
pub fn check(program: &Path, folder: &Path, word: Option<&str>) -> XResult<()> {
    if word != Some(HERE) {
        only_on_a_runner()?;
    }
    let before = Contrast::read()?;
    if before.is_on() {
        return Err("high contrast is already on, so there is nothing to compare".to_string());
    }
    let own = std::env::current_exe().map_err(io_context("find this program"))?;
    let used = run(Command::new(own)
        .args(["pc", "contrast"])
        .args([program, folder])
        .arg(SEEN));
    before.write()?;
    let after = Contrast::read()?;
    if after.is_on() || after.flags != before.flags {
        return Err("high contrast is not as it was".to_string());
    }
    used
}

/// Takes the same pictures without and with high contrast in both themes and counts what looks different.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns an error when something does not open or does not look the same.
pub fn seen(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let before = Contrast::read()?;
    let mut wrong = Vec::new();
    for mode in MODES {
        let normal = walk(
            program,
            &desktop,
            &folder.join(format!("contrast-{mode}-off")),
            mode,
        )?;
        before.turn_on()?;
        let high = walk(
            program,
            &desktop,
            &folder.join(format!("contrast-{mode}-on")),
            mode,
        )?;
        before.write()?;
        for ((name, one), (_, other)) in normal.iter().zip(&high) {
            let name = format!("{mode} {name}");
            wrong.extend(differs(&name, one, other).then_some(name));
        }
    }
    wrong.extend(while_open(program, &desktop, folder, &before)?);
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(format!("high contrast changes {}", wrong.join(", ")))
    }
}

/// Turns high contrast on and off while Rustle is open and follows Windows in its choice of a theme, which is dark then.
///
/// # Arguments
/// * `program` - The program.
/// * `desktop` - The connection to UI Automation.
/// * `folder` - Where the pictures go.
/// * `before` - The setting as it was.
///
/// # Returns
/// What does not look as the dark theme does meanwhile, or as before once high contrast is off again.
///
/// # Errors
/// Returns an error when Rustle does not open or stops answering.
fn while_open(
    program: &Path,
    desktop: &Desktop,
    folder: &Path,
    before: &Contrast,
) -> XResult<Vec<String>> {
    let folder = folder.join("contrast-while-open");
    let placed = |session: &Session<'_>, name: &str| {
        session.window.place(OPEN_AREA)?;
        look(session, name)
    };
    let session = Session::open(program, "cmd", desktop, &folder)?;
    prompt_after(&session, 0, "the first prompt")?;
    let off = placed(&session, "off")?;
    before.turn_on()?;
    let on = placed(&session, "on")?;
    before.write()?;
    let again = placed(&session, "off-again")?;
    session.close()?;
    before.turn_on()?;
    let app = App::start_on(program, settings_with(&settings("dark"))?, Profile::None)?;
    let session = Session::of(app, desktop, &folder)?;
    prompt_after(&session, 0, "the first prompt")?;
    let dark = placed(&session, "dark")?;
    session.close()?;
    before.write()?;
    let pairs = [("while open", on, dark), ("off again", off, again)];
    let wrong = pairs
        .iter()
        .filter(|(name, one, other)| differs(name, one, other));
    Ok(wrong.map(|(name, ..)| (*name).to_string()).collect())
}

/// Writes the settings of a copy of Rustle that starts Command Prompt in one theme.
///
/// # Arguments
/// * `mode` - `dark` or `light`.
///
/// # Returns
/// The text for the settings file.
fn settings(mode: &str) -> String {
    format!("[appearance]\nmode = \"{mode}\"\n\n[shell]\ndefault = \"cmd\"\n")
}

/// Keeps a picture of the window and gives the part of it that Rustle draws.
///
/// # Arguments
/// * `session` - The run.
/// * `name` - The picture's name.
///
/// # Returns
/// The pixels.
///
/// # Errors
/// Returns an error when the picture cannot be taken.
fn look(session: &Session<'_>, name: &str) -> XResult<Vec<u8>> {
    session.picture(name)?;
    capture(drawn_area(session.window)?).map(|(_, pixels)| pixels)
}

/// Compares two pictures, which may differ in the times of the commands and in what the pointer is on.
///
/// # Arguments
/// * `name` - What they show.
/// * `one` - The first.
/// * `other` - The second.
///
/// # Returns
/// True when more than one pixel of a hundred differs.
fn differs(name: &str, one: &[u8], other: &[u8]) -> bool {
    let pixels = one.chunks(4).zip(other.chunks(4));
    let different = pixels.filter(|(one, other)| one[..3] != other[..3]).count();
    let share = different as f64 * 100.0 / (one.len() / 4) as f64;
    println!("contrast: {name}: {share:.2} % of the pixels differ");
    one.len() != other.len() || share > 1.0
}

/// Opens Rustle and uses its window, the suggestions, the menu, a dialog and Settings.
///
/// # Arguments
/// * `program` - The program.
/// * `desktop` - The connection to UI Automation.
/// * `folder` - Where the pictures go.
/// * `mode` - `dark` or `light`.
///
/// # Returns
/// Each picture with its name.
///
/// # Errors
/// Returns an error when something does not open.
fn walk(
    program: &Path,
    desktop: &Desktop,
    folder: &Path,
    mode: &str,
) -> XResult<Vec<(String, Vec<u8>)>> {
    let app = App::start_on(program, settings_with(&settings(mode))?, Profile::None)?;
    let mut session = Session::of(app, desktop, folder)?;
    let mut pictures = Vec::new();
    let mut keep = |session: &Session<'_>, name: &str| -> XResult<()> {
        pictures.push((name.to_string(), look(session, name)?));
        Ok(())
    };
    prompt_after(&session, 0, "the first prompt")?;
    for line in [COLOURS, WRONG] {
        let before = prompt_count(&session);
        session.enter(line)?;
        prompt_after(&session, before, "a prompt")?;
    }
    keep(&session, "blocks")?;
    write(PART_OF_A_NAME)?;
    thread::sleep(MOMENT);
    keep(&session, "suggestions")?;
    stroke(&[VK_ESCAPE])?;
    stroke(&[VK_CONTROL, VK_C])?;
    session.press(label(Text::AppMenu))?;
    session.named(label(Text::Quit))?;
    keep(&session, "menu")?;
    session.press(label(Text::ResetAllData))?;
    session.named(label(Text::Cancel))?;
    keep(&session, "dialog")?;
    session.press(label(Text::Cancel))?;
    let main = session.window;
    stroke(&[VK_CONTROL, VK_OEM_COMMA])?;
    session.window = session
        .app
        .window_titled(label(Text::SettingsWindowTitle))?;
    session.window.place(SETTINGS_AREA)?;
    for section in SECTIONS {
        session.press(label(section))?;
        keep(&session, &format!("settings-{section:?}"))?;
    }
    session.press(label(Text::Close))?;
    let settings = session.window;
    wait_for("closing Settings", LIMIT, || {
        (!settings.is_open()).then_some(())
    })?;
    session.window = main;
    session.close()?;
    Ok(pictures)
}
