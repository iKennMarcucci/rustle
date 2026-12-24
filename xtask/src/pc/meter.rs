#![allow(unsafe_code)]

use std::arch::x86_64::_rdtsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    MAPVK_VK_TO_VSC, MapVirtualKeyW, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowPos,
};

use super::desktop::{Shown, capture, failed, only_into, send};
use super::hands::is_in_front;
use super::live::App;
use super::processes::{Process, created, cycles};
use crate::util::XResult;

const REPEAT: Duration = Duration::from_millis(33);
const MINUTE: f64 = 60.0;

#[derive(Clone, Copy)]
pub struct Clock(SystemTime);

pub struct Effort {
    at: Instant,
    processor: u64,
    cycles: Vec<u64>,
}

impl Clock {
    /// Takes the clock a copy of Rustle writes its traces with, and keeps every key and click for that copy.
    ///
    /// # Arguments
    /// * `app` - The copy.
    ///
    /// # Returns
    /// The clock, which starts with the process.
    ///
    /// # Errors
    /// Returns an error when Rustle is gone.
    pub fn of(app: &App) -> XResult<Self> {
        let family = app.family()?;
        let own = family.first().ok_or("Rustle ended")?;
        only_into(own.id);
        created(own.id).map(Self)
    }

    /// Reads the clock.
    ///
    /// # Returns
    /// The milliseconds since the process was created.
    pub fn now(&self) -> f64 {
        let age = SystemTime::now().duration_since(self.0).unwrap_or_default();
        age.as_secs_f64() * 1000.0
    }

    /// Reads a moment another program noted on this clock.
    ///
    /// # Arguments
    /// * `since_1970` - The moment, in milliseconds since 1970.
    ///
    /// # Returns
    /// The milliseconds since the process was created.
    pub fn at(&self, since_1970: f64) -> f64 {
        let start = self.0.duration_since(SystemTime::UNIX_EPOCH);
        since_1970 - start.unwrap_or_default().as_secs_f64() * 1000.0
    }
}

impl Effort {
    /// Notes how much some processes have worked so far.
    ///
    /// # Arguments
    /// * `family` - The processes.
    ///
    /// # Returns
    /// The note.
    ///
    /// # Errors
    /// Returns an error when one is gone.
    pub fn note(family: &[Process]) -> XResult<Self> {
        let cycles: XResult<Vec<u64>> = family.iter().map(|process| cycles(process.id)).collect();
        Ok(Self {
            at: Instant::now(),
            processor: unsafe { _rdtsc() },
            cycles: cycles?,
        })
    }

    /// Measures how much each process has worked since the note.
    ///
    /// # Arguments
    /// * `family` - The same processes.
    ///
    /// # Returns
    /// The milliseconds of processor each would use in a minute.
    ///
    /// # Errors
    /// Returns an error when one is gone.
    pub fn per_minute(&self, family: &[Process]) -> XResult<Vec<f64>> {
        let now = Self::note(family)?;
        let elapsed = now.at.duration_since(self.at).as_secs_f64();
        let rate = (now.processor - self.processor) as f64 / elapsed;
        Ok(now
            .cycles
            .iter()
            .zip(&self.cycles)
            .map(|(now, then)| (now - then) as f64 / rate * 1000.0 * MINUTE / elapsed)
            .collect())
    }
}

/// Presses or releases a key where a keyboard would, only while a window has the keyboard.
///
/// # Arguments
/// * `window` - The window.
/// * `key` - The key.
/// * `flags` - Whether it is released.
///
/// # Errors
/// Returns an error when the window is not in front or Windows does not take the key.
fn press(window: Shown, key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> XResult<()> {
    let released = flags == KEYEVENTF_KEYUP;
    if !released && !is_in_front(window) {
        return Err("Rustle is no longer in front, so no key was sent".to_string());
    }
    send(&[INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: unsafe { MapVirtualKeyW(u32::from(key.0), MAPVK_VK_TO_VSC) } as u16,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }])
}

/// Presses a key and lets go of it.
///
/// # Arguments
/// * `window` - The window that has the keyboard.
/// * `key` - The key.
/// * `clock` - Rustle's clock.
///
/// # Returns
/// When it was pressed.
///
/// # Errors
/// Returns an error when the window is not in front or Windows does not take the key.
pub fn tap(window: Shown, key: VIRTUAL_KEY, clock: &Clock) -> XResult<f64> {
    let at = clock.now();
    press(window, key, KEYBD_EVENT_FLAGS(0))?;
    press(window, key, KEYEVENTF_KEYUP)?;
    Ok(at)
}

/// Holds a key down, which repeats as a keyboard repeats it.
///
/// # Arguments
/// * `window` - The window that has the keyboard.
/// * `key` - The key.
/// * `time` - How long.
/// * `clock` - Rustle's clock.
///
/// # Returns
/// When each repetition was sent.
///
/// # Errors
/// Returns an error when the window loses the keyboard, with the key released.
pub fn hold(window: Shown, key: VIRTUAL_KEY, time: Duration, clock: &Clock) -> XResult<Vec<f64>> {
    let start = Instant::now();
    let mut sent = Vec::new();
    let mut pressed = Ok(());
    while pressed.is_ok() && start.elapsed() < time {
        sent.push(clock.now());
        pressed = press(window, key, KEYBD_EVENT_FLAGS(0));
        let next = REPEAT * sent.len() as u32;
        thread::sleep(next.saturating_sub(start.elapsed()));
    }
    press(window, key, KEYEVENTF_KEYUP)?;
    pressed.map(|()| sent)
}

/// Finds the part of a window its program draws.
///
/// # Arguments
/// * `window` - The window.
///
/// # Returns
/// Its place on the screen.
///
/// # Errors
/// Returns an error when the window is gone.
pub fn drawn_area(window: Shown) -> XResult<RECT> {
    let mut area = RECT::default();
    let mut origin = POINT::default();
    unsafe {
        GetClientRect(window.handle(), &mut area).map_err(failed("measure the window"))?;
        ClientToScreen(window.handle(), &mut origin)
            .ok()
            .map_err(failed("find the window"))?;
    }
    Ok(RECT {
        left: origin.x,
        top: origin.y,
        right: origin.x + area.right,
        bottom: origin.y + area.bottom,
    })
}

/// Gives a window a size without moving it or bringing it forward.
///
/// # Arguments
/// * `window` - The window.
/// * `width` - The width in pixels.
/// * `height` - The height.
///
/// # Errors
/// Returns an error when the window cannot change.
pub fn set_size(window: Shown, width: i32, height: i32) -> XResult<()> {
    let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
    unsafe { SetWindowPos(window.handle(), None, 0, 0, width, height, flags) }
        .map_err(failed("change the window's size"))
}

/// Copies parts of the screen after Windows has put its windows together once more.
///
/// # Arguments
/// * `parts` - The parts.
///
/// # Returns
/// The colours found, four bytes each.
///
/// # Errors
/// Returns an error when Windows gives no pixels.
pub fn colours(parts: &[RECT]) -> XResult<Vec<[u8; 4]>> {
    unsafe { DwmFlush() }.map_err(failed("wait for the screen"))?;
    let mut found = Vec::new();
    for part in parts {
        let (_, pixels) = capture(*part)?;
        found.extend(pixels.as_chunks::<4>().0);
    }
    Ok(found)
}
