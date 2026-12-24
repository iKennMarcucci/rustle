use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use rustle_core::i18n::Language;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_B, VK_BACK, VK_C, VK_CONTROL, VK_LCONTROL, VK_LEFT, VK_MENU, VK_OEM_1,
    VK_OEM_3, VK_OEM_7, VK_RETURN, VK_RMENU, VK_SHIFT, VK_SPACE, VK_UP,
};

use super::desktop::{Desktop, Shown, click, point_at, wait_for};
use super::keyboard::{Layout, clipboard, letter, stroke};
use super::pictures::App;
use crate::util::{XResult, io_context};

const AREA: [i32; 4] = [10, 10, 980, 700];
const START: Duration = Duration::from_secs(60);
const REPLY: Duration = Duration::from_secs(20);
const PAUSE: Duration = Duration::from_secs(1);
const PLAIN: &str = "00000409";

struct Layouts {
    id: &'static str,
    printed: &'static str,
    pressed: &'static [(&'static [VIRTUAL_KEY], char)],
    composed: &'static [(&'static [VIRTUAL_KEY], VIRTUAL_KEY, char)],
}

const KEY_A: VIRTUAL_KEY = letter(b'A');
const KEY_N: VIRTUAL_KEY = letter(b'N');
const KEY_4: VIRTUAL_KEY = letter(b'4');
const KEY_6: VIRTUAL_KEY = letter(b'6');

const LAYOUTS: [Layouts; 3] = [
    Layouts {
        id: "00020409",
        printed: "@#[]{}\\|",
        pressed: &[
            (&[VK_LCONTROL, VK_RMENU, KEY_A], 'á'),
            (&[VK_LCONTROL, VK_RMENU, KEY_N], 'ñ'),
            (&[VK_LCONTROL, VK_RMENU, letter(b'5')], '€'),
        ],
        composed: &[
            (&[VK_OEM_7], KEY_A, 'á'),
            (&[VK_SHIFT, VK_OEM_3], KEY_N, 'ñ'),
            (&[VK_OEM_7], VK_SPACE, '\''),
            (&[VK_SHIFT, VK_OEM_7], VK_SPACE, '"'),
            (&[VK_OEM_3], VK_SPACE, '`'),
            (&[VK_SHIFT, VK_OEM_3], VK_SPACE, '~'),
            (&[VK_SHIFT, KEY_6], VK_SPACE, '^'),
        ],
    },
    Layouts {
        id: "0000040a",
        printed: "@#[]{}\\|€¬ñ¿",
        pressed: &[],
        composed: &[
            (&[VK_OEM_7], KEY_A, 'á'),
            (&[VK_LCONTROL, VK_RMENU, KEY_4], VK_SPACE, '~'),
        ],
    },
    Layouts {
        id: "0000080a",
        printed: "@#[]{}\\|~ñ¿",
        pressed: &[],
        composed: &[(&[VK_OEM_1], KEY_A, 'á')],
    },
];

struct Typist {
    app: App,
    window: Shown,
}

/// Types in a terminal of the real app with several keyboard layouts and checks what its program receives.
///
/// # Arguments
/// * `program` - Rustle.
///
/// # Errors
/// Returns the first key that gave something else.
pub fn check(program: &Path) -> XResult<()> {
    let _desktop = Desktop::connect()?;
    let app = App::start(program, Language::En)?;
    let process = app.child.id();
    let window = wait_for("the main window", START, || Shown::find(process, "Rustle"))?;
    window.place(AREA)?;
    let typist = Typist { app, window };
    let area = typist.window.area()?;
    point_at(
        (area.left + area.right) * 2 / 3,
        (area.top + area.bottom) / 2,
    )?;
    click()?;
    for layout in &LAYOUTS {
        typist.characters(layout)?;
    }
    typist.codes()?;
    typist.hide_the_sidebar()?;
    typist.copy_or_interrupt()
}

impl Typist {
    /// Places a file the shell writes its answers to.
    ///
    /// # Arguments
    /// * `name` - The file's name.
    ///
    /// # Returns
    /// Its path.
    fn file(&self, name: &str) -> PathBuf {
        self.app.root.join(name)
    }

    /// Types a command line on the plain layout and runs it.
    ///
    /// # Arguments
    /// * `line` - The command.
    ///
    /// # Errors
    /// Returns an error when a key cannot be sent.
    fn run(&self, line: &str) -> XResult<()> {
        let layout = Layout::load(PLAIN)?;
        layout.use_in(self.window)?;
        for character in line.chars() {
            stroke(&layout.keys(character)?)?;
        }
        stroke(&[VK_RETURN])
    }

    /// Runs a command that says when it started, and waits for that.
    ///
    /// # Arguments
    /// * `line` - The command.
    ///
    /// # Errors
    /// Returns an error when it does not start.
    fn run_and_wait(&self, line: &str) -> XResult<()> {
        let started = self.file("started");
        let _ = fs::remove_file(&started);
        self.run(&format!("Set-Content '{}' 1; {line}", started.display()))?;
        wait_for("starting a command", START, || {
            started.is_file().then_some(())
        })?;
        thread::sleep(PAUSE);
        Ok(())
    }

    /// Waits for a line the shell writes to a file.
    ///
    /// # Arguments
    /// * `name` - The file's name.
    ///
    /// # Returns
    /// The line.
    ///
    /// # Errors
    /// Returns an error when it does not come.
    fn answer(&self, name: &str) -> XResult<String> {
        let file = self.file(name);
        let text = wait_for(name, REPLY, || {
            fs::read_to_string(&file)
                .ok()
                .filter(|text| text.ends_with('\n'))
        })?;
        fs::remove_file(&file).map_err(io_context("remove an answer"))?;
        Ok(text.trim_start_matches('\u{feff}').trim_end().to_string())
    }

    /// Types what a layout prints, with AltGr and with dead keys, into a program that reads a line.
    ///
    /// # Arguments
    /// * `layouts` - The layout and its keys.
    ///
    /// # Errors
    /// Returns an error when the program reads something else.
    fn characters(&self, layouts: &Layouts) -> XResult<()> {
        let answer = self.file("line");
        self.run_and_wait(&format!(
            "$l = Read-Host; Set-Content -Encoding utf8 '{}' $l",
            answer.display()
        ))?;
        let layout = Layout::load(layouts.id)?;
        layout.use_in(self.window)?;
        let mut expected = String::new();
        for character in layouts.printed.chars() {
            stroke(&layout.keys(character)?)?;
            expected.push(character);
        }
        for (keys, character) in layouts.pressed {
            stroke(keys)?;
            expected.push(*character);
        }
        for (dead, base, character) in layouts.composed {
            stroke(dead)?;
            stroke(&[*base])?;
            expected.push(*character);
        }
        stroke(&[VK_RETURN])?;
        let typed = self.answer("line")?;
        println!("{}: {typed}", layouts.id);
        if typed == expected {
            Ok(())
        } else {
            Err(format!(
                "{} typed {typed} instead of {expected}",
                layouts.id
            ))
        }
    }

    /// Presses keys with Ctrl and Alt and asks a console program which ones it saw.
    ///
    /// # Errors
    /// Returns an error when it saw something else.
    fn codes(&self) -> XResult<()> {
        let cases: [(&[VIRTUAL_KEY], &str); 6] = [
            (&[VK_CONTROL, VK_LEFT], "Control LeftArrow"),
            (&[VK_CONTROL, VK_BACK], "Control Backspace"),
            (&[VK_MENU, VK_B], "Alt B"),
            (&[VK_MENU, VK_LEFT], "Alt LeftArrow"),
            (&[VK_MENU, VK_UP], "Alt UpArrow"),
            (&[VK_CONTROL, letter(b'E')], "Control E"),
        ];
        for (keys, expected) in cases {
            let answer = self.file("key");
            self.run_and_wait(&format!(
                "$k = [Console]::ReadKey($true); Set-Content '{}' \"$($k.Modifiers) $($k.Key)\"",
                answer.display()
            ))?;
            stroke(keys)?;
            let seen = self.answer("key")?;
            println!("{seen}");
            if seen != expected {
                return Err(format!("a program saw {seen} instead of {expected}"));
            }
        }
        Ok(())
    }

    /// Hides the sidebar while it has the keyboard and runs a command.
    ///
    /// # Errors
    /// Returns an error when the terminal does not get the keyboard back.
    fn hide_the_sidebar(&self) -> XResult<()> {
        stroke(&[VK_CONTROL, letter(b'1')])?;
        thread::sleep(PAUSE);
        stroke(&[VK_CONTROL, VK_SHIFT, VK_B])?;
        thread::sleep(PAUSE);
        self.run(&format!("Set-Content '{}' 1", self.file("typed").display()))?;
        self.answer("typed").map(|_| ())
    }

    /// Presses Ctrl+C with a selection, which copies, and then without one, which interrupts.
    ///
    /// # Errors
    /// Returns an error when the first interrupts or the second does not.
    fn copy_or_interrupt(&self) -> XResult<()> {
        self.run_and_wait("'text to copy'; Start-Sleep 300; Set-Content never 1")?;
        stroke(&[VK_CONTROL, VK_SHIFT, letter(b'A')])?;
        stroke(&[VK_CONTROL, VK_C])?;
        let copied = clipboard()?;
        if !copied.contains("text to copy") {
            return Err(format!("Ctrl+C with a selection copied {copied:?}"));
        }
        let early = self.file("early");
        self.run(&format!("Set-Content '{}' 1", early.display()))?;
        thread::sleep(3 * PAUSE);
        if early.is_file() {
            return Err("Ctrl+C with a selection interrupted the program".to_string());
        }
        stroke(&[VK_CONTROL, VK_C])?;
        thread::sleep(PAUSE);
        self.run(&format!("Set-Content '{}' 1", self.file("late").display()))?;
        self.answer("late").map(|_| ())
    }
}
