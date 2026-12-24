#![allow(unsafe_code)]

use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HWND, POINT};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId,
    WindowFromPoint,
};
use windows::core::PWSTR;

use super::desktop::wait_for;
use crate::util::XResult;

const PROGRAM: &str = "rustle.exe";
const PATIENCE: Duration = Duration::from_secs(3);
const LONGEST_PATH: usize = 32_768;

/// Waits until Rustle has the keyboard, so that no key reaches another program.
///
/// # Errors
/// Returns an error naming the program in front when it is another one.
pub fn keyboard_is_ours() -> XResult<()> {
    ours("no key was sent", || unsafe { GetForegroundWindow() })
}

/// Waits until the pointer is over Rustle, so that no click reaches another program.
///
/// # Errors
/// Returns an error naming the program under the pointer when it is another one.
pub fn pointer_is_ours() -> XResult<()> {
    ours("the mouse was not used", || {
        let mut point = POINT::default();
        match unsafe { GetCursorPos(&mut point) } {
            Ok(()) => unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) },
            Err(_) => HWND::default(),
        }
    })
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
    let mut owner = String::new();
    wait_for("", PATIENCE, || {
        owner = program_of(window()).unwrap_or_else(|| "no program".to_string());
        owner.eq_ignore_ascii_case(PROGRAM).then_some(())
    })
    .map_err(|_| format!("{held}: {owner} is there instead of {PROGRAM}"))
}

/// Names the program a window belongs to.
///
/// # Arguments
/// * `window` - The window.
///
/// # Returns
/// The name of its file, or `None` when there is no window or Windows does not tell.
fn program_of(window: HWND) -> Option<String> {
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut id)) };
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
    use super::*;

    #[test]
    fn nothing_is_sent_while_rustle_is_not_there() {
        let nowhere = || HWND::default();
        assert_eq!(
            ours("no key was sent", nowhere).unwrap_err(),
            "no key was sent: no program is there instead of rustle.exe"
        );
        assert!(keyboard_is_ours().is_err());
        assert!(pointer_is_ours().is_err());
    }
}
