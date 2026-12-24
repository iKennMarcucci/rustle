#![allow(unsafe_code)]

use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustle_core::dirs::CONFIG_DIR;
use rustle_core::i18n::Text;
use rustle_core::ports::SystemPreferences;
use rustle_windows::Preferences;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_CONTROL, VK_ESCAPE, VK_OEM_COMMA, VK_RETURN, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, GetForegroundWindow, GetMessageW, IsIconic, MSG,
    PostThreadMessageW, SPI_SETCLIENTAREAANIMATION, SW_RESTORE,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, ShowWindow, SystemParametersInfoW, WM_QUIT,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE, WindowFromPoint,
};
use windows::core::w;

use super::desktop::{Desktop, click, failed, point_at, wait_for};
use super::front::somebody_took_over;
use super::hands::minimize;
use super::keyboard::stroke;
use super::live::{Session, label};
use super::meter::{Clock, drawn_area, tap};
use super::runner::only_on_a_runner;
use crate::util::{XResult, io_context};

const SHELL: &str = "cmd";
const LIMIT: Duration = Duration::from_secs(15);
const SOON: Duration = Duration::from_secs(2);
const LATEST: f64 = 250.0;
const OWN_LOOK: Duration = Duration::from_millis(500);
const KEYS_LATER: u32 = 4;
const INSTANT: Duration = Duration::from_millis(10);
const STILL: Duration = Duration::from_secs(1);
const MOMENT: Duration = Duration::from_millis(500);
const BLINKING: Duration = Duration::from_secs(10);
const FEWEST_BLINKS: usize = 15;
const MOST_BLINKS: usize = 25;
const FEWEST_PIXELS: usize = 60;
const DIALOG_TRACES: usize = 20;
const MAIN_AREA: [i32; 4] = [10, 10, 740, 560];
const COVERING_AREA: [i32; 4] = [0, 0, 780, 600];
const ASIDE_AREA: [i32; 4] = [770, 10, 220, 160];
const SETTINGS_AREA: [i32; 4] = [60, 60, 640, 460];

type Situation = fn(&mut Watch<'_>) -> XResult<()>;

const SITUATIONS: [Situation; 6] = [
    |watch| watch.minimised(),
    |watch| watch.covered(),
    |watch| watch.behind(),
    |watch| watch.settings_open(),
    |watch| watch.dialog_open(),
    |watch| watch.blinking(),
];

struct Watch<'a> {
    program: &'a Path,
    session: Session<'a>,
    clock: Clock,
    desktop: &'a Desktop,
}

struct Animations;

struct Other {
    window: HWND,
    thread: u32,
    pump: Option<JoinHandle<()>>,
}

/// Puts the window in every situation that could leave it asleep and checks that it draws again.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns every situation in which the window did not draw, or stops at the first one in which another program got in front.
pub fn check(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let _animations = Animations::allow()?;
    let mut failures = Vec::new();
    for situation in SITUATIONS {
        let mut watch = Watch::open(program, &desktop, folder)?;
        let lived = situation(&mut watch).and_then(|()| watch.session.close().map(|_| ()));
        if let Err(failure) = lived {
            eprintln!("awake: {failure}");
            if somebody_took_over(&failure) {
                return Err(format!("stopped, because {failure}"));
            }
            failures.push(failure);
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the window failed in {} of {} situations",
            failures.len(),
            SITUATIONS.len()
        ))
    }
}

impl<'a> Watch<'a> {
    /// Opens a copy whose frames are watched.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `desktop` - The connection to UI Automation.
    /// * `folder` - Where the pictures go.
    ///
    /// # Returns
    /// The watch.
    ///
    /// # Errors
    /// Returns an error when the window does not open.
    fn open(program: &'a Path, desktop: &'a Desktop, folder: &'a Path) -> XResult<Self> {
        let session = Session::open(program, SHELL, desktop, folder)?;
        let clock = Clock::of(&session.app)?;
        session.window.place(MAIN_AREA)?;
        Ok(Self {
            program,
            session,
            clock,
            desktop,
        })
    }

    /// Counts the frames a window presented.
    ///
    /// # Arguments
    /// * `name` - The window's name in the trace.
    /// * `from` - Since when, on Rustle's clock.
    ///
    /// # Returns
    /// When each came.
    fn frames(&self, name: &str, from: f64) -> Vec<f64> {
        let trace = self.session.app.trace("frames.txt");
        trace
            .iter()
            .filter(|(at, event)| *at >= from && event.starts_with(name))
            .map(|(at, _)| *at)
            .collect()
    }

    /// Waits until no window has drawn for a second, so that the next frame is an answer to what comes.
    ///
    /// # Errors
    /// Returns an error when the windows never rest.
    fn rests(&self) -> XResult<()> {
        wait_for("resting", LIMIT, || {
            let still = self.clock.now() - STILL.as_secs_f64() * 1000.0;
            self.frames("", still).is_empty().then_some(())
        })
    }

    /// Waits for a frame that answers something.
    ///
    /// # Arguments
    /// * `name` - The window's name in the trace.
    /// * `from` - When it happened, on Rustle's clock.
    /// * `case` - What happened, for the error.
    ///
    /// # Returns
    /// The milliseconds until the frame.
    ///
    /// # Errors
    /// Returns an error when the window stays asleep.
    fn draws(&self, name: &str, from: f64, case: &str) -> XResult<f64> {
        wait_for("a frame", SOON, || self.frames(name, from).first().copied())
            .map(|at| at - from)
            .map_err(|_| format!("{case}: the window stayed asleep"))
    }

    /// Waits for a frame that answers something and refuses one that only the window's own look every 500 ms brings.
    ///
    /// # Arguments
    /// * `name` - The window's name in the trace.
    /// * `from` - When it happened, on Rustle's clock.
    /// * `case` - What happened, for the error.
    ///
    /// # Returns
    /// The milliseconds until the frame.
    ///
    /// # Errors
    /// Returns an error when the frame comes late or never.
    fn wakes(&self, name: &str, from: f64, case: &str) -> XResult<f64> {
        let delay = self.draws(name, from, case)?;
        if delay > LATEST {
            return Err(format!("{case}: the frame came only after {delay:.0} ms"));
        }
        Ok(delay)
    }

    /// Types a command that prints something three seconds later.
    ///
    /// # Arguments
    /// * `case` - What it prints.
    ///
    /// # Returns
    /// A file that appears right after the text.
    ///
    /// # Errors
    /// Returns an error when Windows does not take the keys.
    fn print_later(&self, case: &str) -> XResult<PathBuf> {
        let proof = self.session.app.root().join(format!("{case}.txt"));
        self.session.enter(&format!(
            "ping -n 4 127.0.0.1 >nul & echo {case} & echo 1> \"{}\"",
            proof.display()
        ))?;
        Ok(proof)
    }

    /// Waits until the text of `print_later` was printed.
    ///
    /// # Arguments
    /// * `proof` - The file it leaves.
    ///
    /// # Returns
    /// A moment at which nothing had been printed yet, on Rustle's clock.
    ///
    /// # Errors
    /// Returns an error when it does not come.
    fn printed(&self, proof: &Path) -> XResult<f64> {
        let start = Instant::now();
        while start.elapsed() < LIMIT {
            let before = self.clock.now();
            thread::sleep(INSTANT);
            if proof.is_file() {
                return Ok(before - INSTANT.as_secs_f64() * 1000.0);
            }
        }
        Err("nothing was printed in the pane".to_string())
    }

    /// Checks that the window's picture changed and that it answers keys wherever they fall between its own looks.
    ///
    /// # Arguments
    /// * `case` - The situation.
    /// * `before` - The window's picture before it.
    ///
    /// # Errors
    /// Returns an error when the window looks the same or stays asleep.
    fn lives_on(&self, case: &str, before: &[u8]) -> XResult<()> {
        let after = self.session.picture(&format!("awake-{case}"))?;
        let changed = changed_pixels(before, &after);
        if changed < FEWEST_PIXELS {
            return Err(format!(
                "{case}: only {changed} pixels of the window changed"
            ));
        }
        self.rests()?;
        self.session.window.place(MAIN_AREA)?;
        let mut slowest: f64 = 0.0;
        for key in 0..KEYS_LATER {
            self.rests()?;
            thread::sleep(OWN_LOOK / KEYS_LATER * key);
            let pressed = tap(self.session.window, VK_SPACE, &self.clock)?;
            slowest = slowest.max(self.wakes("frame ", pressed, case)?);
        }
        stroke(&[VK_RETURN])?;
        self.rests()?;
        println!(
            "awake: {case}: {changed} pixels changed, {KEYS_LATER} keys later drew within {slowest:.0} ms"
        );
        Ok(())
    }

    /// Prints while the window is minimised and restores it.
    ///
    /// # Errors
    /// Returns an error when it does not draw the text.
    fn minimised(&mut self) -> XResult<()> {
        self.rests()?;
        let window = self.session.window;
        let proof = self.print_later("minimised")?;
        let before = self.session.picture("awake-minimised-before")?;
        minimize(window);
        let is_hidden = || unsafe { IsIconic(window.handle()) }.as_bool();
        let hidden = is_hidden();
        let printed = self.printed(&proof)?;
        thread::sleep(MOMENT);
        if !hidden || !is_hidden() {
            return Err("minimised: the window was not minimised".to_string());
        }
        let meanwhile = self.frames("frame ", printed).len();
        let from = self.clock.now();
        let _ = unsafe { ShowWindow(window.handle(), SW_RESTORE) };
        let drawn = self.draws("frame ", from, "minimised")?;
        println!(
            "awake: minimised: {meanwhile} frames meanwhile, one {drawn:.0} ms after coming back"
        );
        self.lives_on("minimised", &before)
    }

    /// Prints while another window covers the whole of Rustle's and takes that one away.
    ///
    /// # Errors
    /// Returns an error when Rustle does not draw the text.
    fn covered(&mut self) -> XResult<()> {
        self.rests()?;
        let proof = self.print_later("covered")?;
        let before = self.session.picture("awake-covered-before")?;
        let other = Other::open(COVERING_AREA)?;
        let area = drawn_area(self.session.window)?;
        let hides = |x: i32, y: i32| unsafe { WindowFromPoint(POINT { x, y }) } == other.window;
        if ![(area.left, area.top), (area.right - 1, area.bottom - 1)]
            .iter()
            .all(|(x, y)| hides(*x, *y))
        {
            return Err("covered: the other window does not cover Rustle".to_string());
        }
        let printed = self.printed(&proof)?;
        let drawn = self.wakes("frame ", printed, "covered")?;
        println!("awake: covered: a frame within {drawn:.0} ms of the text");
        drop(other);
        self.lives_on("covered", &before)
    }

    /// Prints while another window has the keyboard and Rustle's is in plain sight.
    ///
    /// # Errors
    /// Returns an error when Rustle does not draw the text.
    fn behind(&mut self) -> XResult<()> {
        self.rests()?;
        let proof = self.print_later("behind")?;
        let before = self.session.picture("awake-behind-before")?;
        let other = Other::open(ASIDE_AREA)?;
        other.take_keyboard()?;
        if stroke(&[VK_SPACE]).is_ok() {
            return Err("behind: a key meant for Rustle went to the other window".to_string());
        }
        let printed = self.printed(&proof)?;
        let drawn = self.wakes("frame ", printed, "behind")?;
        if !other.has_keyboard() {
            return Err("behind: the other window did not keep the keyboard".to_string());
        }
        println!("awake: behind: a frame within {drawn:.0} ms of the text");
        let shown = self.session.picture("awake-behind-while")?;
        if changed_pixels(&before, &shown) < FEWEST_PIXELS {
            return Err("behind: the text is not in the picture".to_string());
        }
        drop(other);
        self.lives_on("behind", &before)
    }

    /// Opens Settings, uses it while the pane prints behind it and closes it.
    ///
    /// # Errors
    /// Returns an error when one of the two windows does not draw.
    fn settings_open(&mut self) -> XResult<()> {
        self.rests()?;
        let proof = self.print_later("settings")?;
        let before = self.session.picture("awake-settings-before")?;
        let from = self.clock.now();
        stroke(&[VK_CONTROL, VK_OEM_COMMA])?;
        let title = label(Text::SettingsWindowTitle);
        let settings = self.session.app.window_titled(title)?;
        let opened = self.draws("settings ", from, "settings")?;
        let printed = self.printed(&proof)?;
        let drawn = self.wakes("frame ", printed, "settings")?;
        settings.place(SETTINGS_AREA)?;
        self.rests()?;
        let area = wait_for("settings: showing a section", LIMIT, || {
            let controls = self.desktop.controls(settings).ok()?;
            let section = label(Text::Appearance);
            let section = controls.iter().find(|control| control.name == section)?;
            Some(section.area)
        })?;
        point_at((area.left + area.right) / 2, (area.top + area.bottom) / 2)?;
        self.rests()?;
        let from = self.clock.now();
        click()?;
        let answered = self.wakes("settings ", from, "settings")?;
        self.session.picture("awake-settings-open")?;
        println!(
            "awake: settings: its first frame after {opened:.0} ms, the pane behind it within {drawn:.0} ms of the text, a click within {answered:.0} ms"
        );
        super::hands::ask_to_close(settings);
        wait_for("closing Settings", LIMIT, || {
            (!settings.is_open()).then_some(())
        })?;
        self.lives_on("settings", &before)
    }

    /// Opens a harmless dialog from the session's menu and closes it with Escape.
    ///
    /// # Errors
    /// Returns an error when the window does not draw it or its end.
    fn dialog_open(&mut self) -> XResult<()> {
        self.rests()?;
        let before = self.session.picture("awake-dialog-before")?;
        let from = self.clock.now();
        self.session.press(label(Text::SessionOptions))?;
        self.draws("frame ", from, "dialog")?;
        self.session.named(label(Text::IncognitoOn))?;
        self.rests()?;
        let from = self.clock.now();
        self.session.press(label(Text::IncognitoOn))?;
        let shown = self.frames("frame ", from).len();
        let dialog = self.session.picture("awake-dialog-open")?;
        let changed = changed_pixels(&before, &dialog);
        if shown == 0 || changed < FEWEST_PIXELS {
            return Err(format!("dialog: {shown} frames, {changed} pixels changed"));
        }
        self.rests()?;
        let from = self.clock.now();
        stroke(&[VK_ESCAPE])?;
        let closed = self.wakes("frame ", from, "dialog")?;
        self.rests()?;
        let after = self.session.picture("awake-dialog-closed")?;
        let left = changed_pixels(&before, &after);
        if left > changed / DIALOG_TRACES {
            return Err(format!(
                "dialog: {left} of {changed} pixels still show it after Escape"
            ));
        }
        println!(
            "awake: dialog: {shown} frames and {changed} pixels to open, closed after {closed:.0} ms with {left} pixels left"
        );
        Ok(())
    }

    /// Turns the blinking cursor on and counts its frames while nobody touches anything.
    ///
    /// # Errors
    /// Returns an error when the cursor stops blinking.
    fn blinking(&mut self) -> XResult<()> {
        if Preferences.reduce_motion() {
            println!("awake: blinking: not measured, Windows shows no animations on this PC");
            return Ok(());
        }
        let settings = self.session.app.root().join(CONFIG_DIR).join("config.toml");
        OpenOptions::new()
            .append(true)
            .open(&settings)
            .and_then(|mut file| file.write_all(b"\n[cursor]\nblink = true\n"))
            .map_err(io_context("turn the blinking cursor on"))?;
        fs::remove_file(self.session.app.root().join("frames.txt"))
            .map_err(io_context("remove the trace"))?;
        self.session.restart(self.program)?;
        self.clock = Clock::of(&self.session.app)?;
        thread::sleep(LIMIT / 3);
        let from = self.clock.now();
        thread::sleep(BLINKING);
        let blinks = self.frames("frame ", from).len();
        println!("awake: blinking: {blinks} frames in {BLINKING:?}");
        if blinks < FEWEST_BLINKS {
            Err("blinking: the window stayed asleep".to_string())
        } else if blinks > MOST_BLINKS {
            Err("blinking: the window draws more than the cursor needs".to_string())
        } else {
            Ok(())
        }
    }
}

impl Animations {
    /// Lets Windows show animations on a CI runner, which comes with them off, and leaves any other PC as it is.
    ///
    /// # Returns
    /// The change, taken back when dropped, or `None` when there is nothing to change.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn allow() -> XResult<Option<Self>> {
        if !Preferences.reduce_motion() || only_on_a_runner().is_err() {
            return Ok(None);
        }
        Self::show(true)?;
        Ok(Some(Self))
    }

    /// Chooses whether Windows shows animations until the user signs out.
    ///
    /// # Arguments
    /// * `shown` - Whether it does.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn show(shown: bool) -> XResult<()> {
        let shown = usize::from(shown) as *mut c_void;
        unsafe {
            SystemParametersInfoW(
                SPI_SETCLIENTAREAANIMATION,
                0,
                Some(shown),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        }
        .map_err(failed("change the animations"))
    }
}

impl Drop for Animations {
    fn drop(&mut self) {
        let _ = Self::show(false);
    }
}

impl Other {
    /// Opens a plain window above the others, on a thread of its own.
    ///
    /// # Arguments
    /// * `area` - Left, top, width and height in pixels.
    ///
    /// # Returns
    /// The window, closed when dropped.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn open(area: [i32; 4]) -> XResult<Self> {
        let (sender, opened) = mpsc::channel();
        let pump = thread::spawn(move || {
            let [left, top, width, height] = area;
            let window = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                    w!("EDIT"),
                    w!("Rustle suite"),
                    WS_POPUP | WS_VISIBLE,
                    left,
                    top,
                    width,
                    height,
                    None,
                    None,
                    None,
                    None,
                )
            };
            let thread = unsafe { GetCurrentThreadId() };
            let failed = window.is_err();
            let _ = sender.send(window.map(|window| (window.0 as usize, thread)));
            let mut message = MSG::default();
            while !failed && unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
                unsafe { DispatchMessageW(&message) };
            }
        });
        let (window, thread) = opened
            .recv()
            .map_err(|_| "the other window's thread ended")?
            .map_err(failed("open another window"))?;
        thread::sleep(MOMENT);
        Ok(Self {
            window: HWND(window as *mut _),
            thread,
            pump: Some(pump),
        })
    }

    /// Clicks on the window, which gives it the keyboard.
    ///
    /// # Errors
    /// Returns an error when it does not get it.
    fn take_keyboard(&self) -> XResult<()> {
        let [left, top, width, height] = ASIDE_AREA;
        point_at(left + width / 2, top + height / 2)?;
        click()?;
        if self.has_keyboard() {
            Ok(())
        } else {
            Err("the other window did not get the keyboard".to_string())
        }
    }

    /// Tells whether the window is the one that gets the keyboard.
    ///
    /// # Returns
    /// True while it is in front.
    fn has_keyboard(&self) -> bool {
        unsafe { GetForegroundWindow() == self.window }
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(pump) = self.pump.take() {
            let _ = pump.join();
        }
        thread::sleep(MOMENT);
    }
}

/// Counts the pixels that differ between two pictures.
///
/// # Arguments
/// * `before` - One picture, four bytes per pixel.
/// * `after` - The other.
///
/// # Returns
/// The count, every pixel when the sizes differ.
fn changed_pixels(before: &[u8], after: &[u8]) -> usize {
    if before.len() != after.len() {
        return after.len() / 4;
    }
    let pairs = before
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.as_chunks::<4>().0);
    pairs.filter(|(before, after)| before != after).count()
}
