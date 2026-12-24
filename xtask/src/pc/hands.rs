#![allow(unsafe_code)]

use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_WHEEL, MOUSEINPUT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, PostMessageW, SW_MINIMIZE, ShowWindow, WHEEL_DELTA, WM_CLOSE,
};

use super::desktop::{Shown, point_at, send};
use crate::util::XResult;

const TYPING: Duration = Duration::from_millis(8);
const SETTLE: Duration = Duration::from_millis(500);
const FULL_SCALE_DPI: u32 = 96;

/// Tells whether a window is the one that gets the keyboard.
///
/// # Arguments
/// * `window` - The window.
///
/// # Returns
/// True while it is in front.
pub fn is_in_front(window: Shown) -> bool {
    unsafe { GetForegroundWindow() == window.handle() }
}

/// Reads the scale Windows draws a window at.
///
/// # Arguments
/// * `window` - The window.
///
/// # Returns
/// The percentage, 100 without scaling.
pub fn scale(window: Shown) -> u32 {
    let dpi = unsafe { GetDpiForWindow(window.handle()) };
    dpi * 100 / FULL_SCALE_DPI
}

/// Minimises a window.
///
/// # Arguments
/// * `window` - The window.
pub fn minimize(window: Shown) {
    let _ = unsafe { ShowWindow(window.handle(), SW_MINIMIZE) };
    thread::sleep(SETTLE);
}

/// Asks a window to close, as Alt+F4 does.
///
/// # Arguments
/// * `window` - The window.
pub fn ask_to_close(window: Shown) {
    let _ = unsafe { PostMessageW(Some(window.handle()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

/// Describes one event of the mouse.
///
/// # Arguments
/// * `flags` - What happened.
/// * `amount` - How far the wheel turned.
///
/// # Returns
/// The event.
fn mouse(flags: MOUSE_EVENT_FLAGS, amount: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                mouseData: amount.cast_unsigned(),
                ..Default::default()
            },
        },
    }
}

/// Drags with the left button held, as when selecting text.
///
/// # Arguments
/// * `from` - Where the button goes down, in pixels of the screen.
/// * `to` - Where it goes up.
///
/// # Errors
/// Returns an error when another program would get the events or Windows does not take them.
pub fn drag(from: (i32, i32), to: (i32, i32)) -> XResult<()> {
    point_at(from.0, from.1)?;
    send(&[mouse(MOUSEEVENTF_LEFTDOWN, 0)])?;
    point_at((from.0 + to.0) / 2, (from.1 + to.1) / 2)?;
    point_at(to.0, to.1)?;
    send(&[mouse(MOUSEEVENTF_LEFTUP, 0)])?;
    thread::sleep(SETTLE);
    Ok(())
}

/// Turns the wheel where the pointer is.
///
/// # Arguments
/// * `notches` - How far, up when positive.
///
/// # Errors
/// Returns an error when another program would get the events or Windows does not take them.
pub fn wheel(notches: i32) -> XResult<()> {
    let step = WHEEL_DELTA.cast_signed() * notches.signum();
    for _ in 0..notches.abs() {
        send(&[mouse(MOUSEEVENTF_WHEEL, step)])?;
        thread::sleep(TYPING);
    }
    thread::sleep(SETTLE);
    Ok(())
}

/// Types text, whatever the keyboard layout.
///
/// # Arguments
/// * `text` - The text, without line breaks.
///
/// # Errors
/// Returns an error when another program would get the events or Windows does not take them.
pub fn write(text: &str) -> XResult<()> {
    for unit in text.encode_utf16() {
        send(&letter(unit))?;
        thread::sleep(TYPING);
    }
    Ok(())
}

/// Clicks where the pointer is and types text in the same instant, as programs that fill in text do.
///
/// # Arguments
/// * `text` - The text, without line breaks.
///
/// # Errors
/// Returns an error when another program would get the events or Windows does not take them.
pub fn click_and_write(text: &str) -> XResult<()> {
    let mut events = vec![mouse(MOUSEEVENTF_LEFTDOWN, 0), mouse(MOUSEEVENTF_LEFTUP, 0)];
    events.extend(text.encode_utf16().flat_map(letter));
    send(&events)
}

/// Describes a character that comes without a key.
///
/// # Arguments
/// * `unit` - The character, or a half of one.
///
/// # Returns
/// The events of its press and its release.
fn letter(unit: u16) -> [INPUT; 2] {
    [KEYBD_EVENT_FLAGS(0), KEYEVENTF_KEYUP].map(|flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wScan: unit,
                dwFlags: KEYEVENTF_UNICODE | flags,
                ..Default::default()
            },
        },
    })
}
