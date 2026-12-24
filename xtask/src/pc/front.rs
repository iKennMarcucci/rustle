#![allow(unsafe_code)]

use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HWND, POINT};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_KEYBOARD, KEYEVENTF_KEYUP, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_WHEEL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, WindowFromPoint,
};
use windows::core::PWSTR;

use super::desktop::{owner, wait_for};
use crate::util::XResult;

const PROGRAM: &str = "rustle.exe";
const PATIENCE: Duration = Duration::from_secs(3);
const LONGEST_PATH: usize = 32_768;

/// Waits until an event would reach Rustle; letting go of a key or a button is always right.
///
/// # Arguments
/// * `event` - The event.
///
/// # Errors
/// Returns an error naming the program that would get it when it is another one.
pub fn may_send(event: &INPUT) -> XResult<()> {
    if event.r#type == INPUT_KEYBOARD {
        let flags = unsafe { event.Anonymous.ki }.dwFlags;
        return if flags.contains(KEYEVENTF_KEYUP) {
            Ok(())
        } else {
            keyboard_is_ours()
        };
    }
    let flags = unsafe { event.Anonymous.mi }.dwFlags;
    let used = [
        MOUSEEVENTF_LEFTDOWN,
        MOUSEEVENTF_RIGHTDOWN,
        MOUSEEVENTF_WHEEL,
    ];
    if used.iter().any(|flag| flags.contains(*flag)) {
        pointer_is_ours()
    } else {
        Ok(())
    }
}

/// Waits until Rustle has the keyboard, so that no key reaches another program.
///
/// # Errors
/// Returns an error naming the program in front when it is another one, at once for this program itself.
pub fn keyboard_is_ours() -> XResult<()> {
    let front = || unsafe { GetForegroundWindow() };
    if owner(front()) == std::process::id() {
        return Err(format!(
            "no key was sent: the suite is there instead of {PROGRAM}"
        ));
    }
    ours("no key was sent", front)
}

/// Waits until the pointer is over Rustle or a window of this program, so that no click reaches another one.
///
/// # Errors
/// Returns an error naming the program under the pointer when it is another one.
pub fn pointer_is_ours() -> XResult<()> {
    let under = || {
        let mut point = POINT::default();
        match unsafe { GetCursorPos(&mut point) } {
            Ok(()) => unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) },
            Err(_) => HWND::default(),
        }
    };
    if owner(under()) == std::process::id() {
        return Ok(());
    }
    ours("the mouse was not used", under)
}

/// Waits a moment for a window to be one of Rustle's.
///
/// # Arguments
/// * `held` - What was not done otherwise.
/// * `window` - Finds the window.
///
/// # Errors
/// Returns an error when it stays another program's.
fn ours(held: &str, window: impl Fn() -> HWND) -> XResult<()> {
    let mut program = String::new();
    wait_for("", PATIENCE, || {
        program = program_of(owner(window())).unwrap_or_else(|| "no program".to_string());
        program.eq_ignore_ascii_case(PROGRAM).then_some(())
    })
    .map_err(|_| format!("{held}: {program} is there instead of {PROGRAM}"))
}

/// Names the program of a process.
///
/// # Arguments
/// * `id` - The process.
///
/// # Returns
/// The name of its file, or `None` when there is no such process or Windows does not tell.
fn program_of(id: u32) -> Option<String> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) }.ok()?;
    let mut path = vec![0u16; LONGEST_PATH];
    let mut length = path.len() as u32;
    let read = unsafe {
        let room = PWSTR(path.as_mut_ptr());
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, room, &mut length);
        let _ = CloseHandle(process);
        read
    };
    read.ok()?;
    let path = String::from_utf16_lossy(&path[..length as usize]);
    Some(Path::new(&path).file_name()?.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_F24;

    use super::super::desktop::{click, strike};
    use super::*;

    #[test]
    fn nothing_is_sent_while_rustle_is_not_there() {
        let nowhere = || HWND::default();
        assert_eq!(
            ours("no key was sent", nowhere).unwrap_err(),
            "no key was sent: no program is there instead of rustle.exe"
        );
        let typed = strike(&[VK_F24]).unwrap_err();
        assert!(typed.starts_with("no key was sent: "), "{typed}");
        let clicked = click().unwrap_err();
        assert!(clicked.starts_with("the mouse was not used: "), "{clicked}");
    }
}
