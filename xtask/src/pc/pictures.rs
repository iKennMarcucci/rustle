use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;

use rustle_core::dirs::{CONFIG_DIR, DATA_ROOT_VARIABLE};
use rustle_core::i18n::{Language, Text, text};
use rustle_core::platform::Platform;
use rustle_core::secret::KEYCHAIN_VARIABLE;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Accessibility::{
    UIA_ButtonControlTypeId, UIA_CONTROLTYPE_ID, UIA_CheckBoxControlTypeId,
    UIA_ComboBoxControlTypeId, UIA_EditControlTypeId, UIA_MenuControlTypeId,
    UIA_MenuItemControlTypeId, UIA_RadioButtonControlTypeId, UIA_SliderControlTypeId,
    UIA_TabItemControlTypeId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F11, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB,
};

use super::desktop::{Control, Desktop, Shown, capture, click, point_at, strike, wait_for};
use super::keyboard::stroke;
use super::png;
use crate::util::{XResult, io_context};

const MAIN_AREA: [i32; 4] = [10, 10, 980, 700];
const SMALLEST_AREA: [i32; 4] = [10, 10, 100, 100];
const SETTINGS_AREA: [i32; 4] = [120, 80, 800, 600];
const START: Duration = Duration::from_secs(30);
const REPLY: Duration = Duration::from_secs(10);
const SECRETS: &str = "rustle-pictures";
const SUBMENUS: [Text; 6] = [
    Text::MenuFile,
    Text::MenuEdit,
    Text::MenuView,
    Text::Appearance,
    Text::LanguageMenu,
    Text::MenuWindow,
];
const SECTIONS: [Text; 9] = [
    Text::SectionGeneral,
    Text::Appearance,
    Text::SectionThemes,
    Text::SectionFont,
    Text::SectionKeyboard,
    Text::SectionLimits,
    Text::SectionPrivacy,
    Text::UpdatesSection,
    Text::SectionData,
];

const NOT_TAB_STOPS: [Text; 6] = [
    Text::Minimize,
    Text::MaximizeWindow,
    Text::RestoreWindow,
    Text::Close,
    Text::ResetAllShortcuts,
    Text::DeleteAll,
];
const MOST_STOPS: usize = 400;
const NAMED: [UIA_CONTROLTYPE_ID; 9] = [
    UIA_ButtonControlTypeId,
    UIA_CheckBoxControlTypeId,
    UIA_ComboBoxControlTypeId,
    UIA_EditControlTypeId,
    UIA_MenuControlTypeId,
    UIA_MenuItemControlTypeId,
    UIA_RadioButtonControlTypeId,
    UIA_SliderControlTypeId,
    UIA_TabItemControlTypeId,
];

const MACOS_WORDS: [&str; 8] = [
    "⌘", "⌥", "⇧", "Keychain", "Llavero", "Finder", "macOS", " Mac",
];

pub struct App {
    pub child: Child,
    pub root: PathBuf,
}

struct Tour<'a> {
    desktop: &'a Desktop,
    folder: &'a Path,
    language: Language,
    names: RefCell<String>,
    unreached: RefCell<Vec<String>>,
}

impl App {
    /// Starts Rustle on empty folders of its own.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `language` - The language of its texts.
    ///
    /// # Returns
    /// The running program, stopped and cleaned up when dropped.
    ///
    /// # Errors
    /// Returns an error when the folders or the program fail.
    pub fn start(program: &Path, language: Language) -> XResult<Self> {
        let root = std::env::temp_dir().join(format!(
            "rustle-pictures-{}-{}",
            std::process::id(),
            code(language)
        ));
        let settings = root.join(CONFIG_DIR);
        fs::create_dir_all(&settings).map_err(io_context("create the settings folder"))?;
        fs::write(
            settings.join("config.toml"),
            format!("[general]\nlanguage = \"{}\"\n", code(language)),
        )
        .map_err(io_context("write the settings"))?;
        let child = launch(program, &root)?;
        Ok(Self { child, root })
    }

    /// Starts Rustle again on the folders of this run, once it ended by itself.
    ///
    /// # Arguments
    /// * `program` - The program.
    ///
    /// # Errors
    /// Returns an error when it keeps running or does not start.
    fn restart(&mut self, program: &Path) -> XResult<()> {
        wait_for("leaving", REPLY, || self.child.try_wait().ok().flatten())?;
        self.child = launch(program, &self.root)?;
        Ok(())
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Starts Rustle on given folders.
///
/// # Arguments
/// * `program` - The program.
/// * `root` - Its folders.
///
/// # Returns
/// The process.
///
/// # Errors
/// Returns an error when it does not start.
fn launch(program: &Path, root: &Path) -> XResult<Child> {
    Command::new(program)
        .env(DATA_ROOT_VARIABLE, root)
        .env(KEYCHAIN_VARIABLE, SECRETS)
        .spawn()
        .map_err(io_context("start Rustle"))
}

/// Names a language as the settings file does.
///
/// # Arguments
/// * `language` - The language.
///
/// # Returns
/// Its two letters.
fn code(language: Language) -> &'static str {
    match language {
        Language::En => "en",
        Language::Es => "es",
    }
}

/// Opens Rustle in each language, uses its window with the mouse and keeps pictures of it.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures and the names of the controls go.
///
/// # Errors
/// Returns the first thing that did not work, after a picture of the screen.
pub fn take(program: &Path, folder: &Path) -> XResult<()> {
    fs::create_dir_all(folder).map_err(io_context("create the picture folder"))?;
    let desktop = Desktop::connect()?;
    for language in Language::ALL {
        let tour = Tour {
            desktop: &desktop,
            folder,
            language,
            names: RefCell::default(),
            unreached: RefCell::default(),
        };
        let done = tour.run(program);
        if done.is_err() {
            let screen = RECT {
                left: 0,
                top: 0,
                right: 1024,
                bottom: 768,
            };
            tour.keep("failed", screen)?;
        }
        fs::write(
            folder.join(format!("{}-names.txt", code(language))),
            tour.names.take(),
        )
        .map_err(io_context("write the names"))?;
        done.map_err(|error| format!("{}: {error}", code(language)))?;
    }
    Ok(())
}

impl Tour<'_> {
    /// Walks through the windows, clicking what a user would click.
    ///
    /// # Arguments
    /// * `program` - The program.
    ///
    /// # Errors
    /// Returns the first thing that did not work.
    fn run(&self, program: &Path) -> XResult<()> {
        let mut app = App::start(program, self.language)?;
        let process = app.child.id();
        let main = wait_for("the main window", START, || Shown::find(process, "Rustle"))?;
        main.place(MAIN_AREA)?;
        self.control(main, Text::AppMenu)?;
        self.picture("main", main)?;
        self.menus(main)?;
        self.keys(main)?;
        self.choose(main, Text::Settings)?;
        let settings = wait_for("the Settings window", REPLY, || {
            Shown::find(
                process,
                text(Platform::Windows, self.language, Text::SettingsWindowTitle),
            )
        })?;
        settings.place(SETTINGS_AREA)?;
        for section in SECTIONS {
            self.press(settings, section)?;
            self.picture(&format!("settings-{section:?}"), settings)?;
            self.walk(settings)?;
        }
        self.press(settings, Text::Close)?;
        wait_for("closing Settings", REPLY, || {
            (!settings.is_open()).then_some(())
        })?;
        main.place(MAIN_AREA)?;
        self.dialog(main)?;
        app.restart(program)?;
        let process = app.child.id();
        let again = wait_for("the main window again", START, || {
            Shown::find(process, "Rustle")
        })?;
        wait_for("reopening maximised", REPLY, || {
            again.is_maximized().then_some(())
        })?;
        match self.unreached.take().join(", ") {
            missed if missed.is_empty() => Ok(()),
            missed => Err(format!("Tab never stops at {missed}")),
        }
    }

    /// Goes round a window with Tab and notes its stops and the controls it misses.
    ///
    /// # Arguments
    /// * `window` - The window.
    ///
    /// # Errors
    /// Returns an error when Tab does not come back to where it started.
    fn walk(&self, window: Shown) -> XResult<()> {
        let mut stops: Vec<Control> = Vec::new();
        for _ in 0..MOST_STOPS {
            let before = self.desktop.focused();
            stroke(&[VK_TAB])?;
            let stop = wait_for("moving with Tab", REPLY, || {
                self.desktop
                    .focused()
                    .filter(|stop| before.as_ref() != Some(stop))
            })?;
            if stops.first() == Some(&stop) {
                let idle = Language::ALL.map(|language| {
                    NOT_TAB_STOPS.map(|name| text(Platform::Windows, language, name))
                });
                let missed = self
                    .desktop
                    .controls(window)?
                    .into_iter()
                    .filter(|control| control.kind != UIA_MenuItemControlTypeId)
                    .filter(|control| NAMED.contains(&control.kind))
                    .filter(|control| !idle.as_flattened().contains(&control.name.as_str()))
                    .filter(|control| !stops.iter().any(|stop| stop.name == control.name))
                    .map(|control| control.name);
                self.unreached.borrow_mut().extend(missed);
                return Ok(());
            }
            let line = format!("Tab {}\n", stop.name);
            self.names.borrow_mut().push_str(&line);
            stops.push(stop);
        }
        Err(format!("Tab made {MOST_STOPS} stops without coming back"))
    }

    /// Opens the application menu and each of its submenus.
    ///
    /// # Arguments
    /// * `main` - The main window.
    ///
    /// # Errors
    /// Returns an error when one does not open.
    fn menus(&self, main: Shown) -> XResult<()> {
        self.press(main, Text::AppMenu)?;
        self.control(main, Text::Quit)?;
        self.picture("menu", main)?;
        for submenu in SUBMENUS {
            let row = self.control(main, submenu)?;
            aim(&row)?;
            self.picture(&format!("menu-{submenu:?}"), main)?;
        }
        strike(&[VK_ESCAPE])
    }

    /// Uses the window with the keyboard alone, then at its smallest size.
    ///
    /// # Arguments
    /// * `main` - The main window.
    ///
    /// # Errors
    /// Returns an error when a shortcut does nothing.
    fn keys(&self, main: Shown) -> XResult<()> {
        strike(&[VK_CONTROL, VK_SHIFT, VK_SPACE])?;
        self.control(main, Text::Quit)?;
        strike(&[VK_DOWN])?;
        strike(&[VK_RIGHT])?;
        self.control(main, Text::Paste)?;
        self.picture("menu-by-keyboard", main)?;
        strike(&[VK_ESCAPE])?;
        strike(&[VK_ESCAPE])?;
        let windowed = main.area()?;
        strike(&[VK_F11])?;
        wait_for("full screen", REPLY, || {
            let area = main.area().ok()?;
            (area.right - area.left > windowed.right - windowed.left).then_some(())
        })?;
        self.picture("full-screen", main)?;
        strike(&[VK_F11])?;
        wait_for("leaving full screen", REPLY, || {
            (main.area().ok()? == windowed).then_some(())
        })?;
        strike(&[VK_CONTROL, VK_SHIFT, VIRTUAL_KEY(u16::from(b'D'))])?;
        self.picture("split", main)?;
        strike(&[VK_CONTROL, VIRTUAL_KEY(u16::from(b'1'))])?;
        strike(&[VK_TAB])?;
        strike(&[VK_TAB])?;
        self.picture("sidebar-by-keyboard", main)?;
        self.walk(main)?;
        strike(&[VK_CONTROL, VIRTUAL_KEY(u16::from(b'1'))])?;
        strike(&[VK_ESCAPE])?;
        strike(&[VK_CONTROL, VK_SHIFT, VIRTUAL_KEY(u16::from(b'W'))])?;
        main.place(SMALLEST_AREA)?;
        self.picture("smallest", main)?;
        self.press(main, Text::AppMenu)?;
        aim(&self.control(main, Text::MenuView)?)?;
        self.picture("smallest-menu", main)?;
        strike(&[VK_ESCAPE])?;
        main.place(MAIN_AREA)
    }

    /// Chooses an entry of the application menu itself.
    ///
    /// # Arguments
    /// * `main` - The main window.
    /// * `entry` - The entry.
    ///
    /// # Errors
    /// Returns an error when it cannot be found.
    fn choose(&self, main: Shown, entry: Text) -> XResult<()> {
        self.press(main, Text::AppMenu)?;
        self.press(main, entry)
    }

    /// Uses the window buttons while a dialog covers the window; the last one closes it.
    ///
    /// # Arguments
    /// * `main` - The main window.
    ///
    /// # Errors
    /// Returns an error when a button does nothing.
    fn dialog(&self, main: Shown) -> XResult<()> {
        self.choose(main, Text::ResetAllData)?;
        self.control(main, Text::Cancel)?;
        strike(&[VK_TAB])?;
        self.picture("dialog", main)?;
        aim(&self.control(main, Text::Close)?)?;
        self.picture("dialog-close-hovered", main)?;
        self.press(main, Text::MaximizeWindow)?;
        wait_for("maximising under a dialog", REPLY, || {
            main.is_maximized().then_some(())
        })?;
        self.picture("dialog-maximised", main)?;
        self.press(main, Text::RestoreWindow)?;
        wait_for("restoring under a dialog", REPLY, || {
            (!main.is_maximized()).then_some(())
        })?;
        self.press(main, Text::MaximizeWindow)?;
        self.press(main, Text::Close)?;
        wait_for("closing under a dialog", REPLY, || {
            (!main.is_open()).then_some(())
        })
    }

    /// Finds a control by the name screen readers get, the highest on the right when several share it.
    ///
    /// # Arguments
    /// * `window` - The window it is in.
    /// * `name` - Its text.
    ///
    /// # Returns
    /// The control.
    ///
    /// # Errors
    /// Returns an error when it does not appear.
    fn control(&self, window: Shown, name: Text) -> XResult<Control> {
        let name = text(Platform::Windows, self.language, name);
        wait_for(&format!("showing \"{name}\""), REPLY, || {
            self.desktop
                .controls(window)
                .ok()?
                .into_iter()
                .filter(|control| control.name == name && control.area.right > control.area.left)
                .min_by_key(|control| (control.area.top, -control.area.left))
        })
    }

    /// Clicks a control.
    ///
    /// # Arguments
    /// * `window` - The window it is in.
    /// * `name` - Its text.
    ///
    /// # Errors
    /// Returns an error when it does not appear.
    fn press(&self, window: Shown, name: Text) -> XResult<()> {
        aim(&self.control(window, name)?)?;
        click()
    }

    /// Keeps a picture of a window and the names of what it shows, which screen readers say.
    ///
    /// # Arguments
    /// * `name` - The picture's name.
    /// * `window` - The window.
    ///
    /// # Errors
    /// Returns an error when a name is missing or meant for macOS, or the picture fails.
    fn picture(&self, name: &str, window: Shown) -> XResult<()> {
        let mut names = self.names.borrow_mut();
        names.push_str(&format!("== {name}\n"));
        for control in self.desktop.controls(window)? {
            if MACOS_WORDS.iter().any(|word| control.name.contains(word)) {
                return Err(format!("{name} says \"{}\"", control.name));
            }
            if control.name.is_empty() && NAMED.contains(&control.kind) {
                return Err(format!("{name} has a nameless {}", control.kind.0));
            }
            names.push_str(&format!("{} {}\n", control.kind.0, control.name));
        }
        self.keep(name, window.area()?)
    }

    /// Writes a picture of part of the screen.
    ///
    /// # Arguments
    /// * `name` - The picture's name.
    /// * `area` - The part.
    ///
    /// # Errors
    /// Returns an error when it cannot be taken or written.
    fn keep(&self, name: &str, area: RECT) -> XResult<()> {
        let (width, pixels) = capture(area)?;
        let file = format!("{}-{name}.png", code(self.language));
        fs::write(self.folder.join(file), png::encode(width, &pixels))
            .map_err(io_context("write a picture"))
    }
}

/// Moves the pointer to the middle of a control.
///
/// # Arguments
/// * `control` - The control.
///
/// # Errors
/// Returns an error when the pointer cannot be moved.
fn aim(control: &Control) -> XResult<()> {
    let area = control.area;
    point_at((area.left + area.right) / 2, (area.top + area.bottom) / 2)
}
