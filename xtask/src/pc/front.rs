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

use super::desktop::{Shown, owner, wait_for};
use crate::util::XResult;

const PROGRAM: &str = "rustle.exe";
const UNINSTALLER: &str = "_unins.tmp";
const INSTALLER: [&str; 2] = ["rustle-", "-setup.tmp"];
const SUITE: &str = "the suite";
const INSTEAD: &str = "is there instead of";
pub const NOT_IN_FRONT: &str = "Rustle is no longer in front, so no key was sent";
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
        return Err(format!("no key was sent: {SUITE} {INSTEAD} {PROGRAM}"));
    }
    ours("no key was sent", front)
}

/// Tells whether a suite failed because another program is where Rustle was, as when somebody uses the PC.
///
/// # Arguments
/// * `failure` - The error.
///
/// # Returns
/// True when going on would only get in that person's way.
pub fn somebody_took_over(failure: &str) -> bool {
    let instead = failure.contains(INSTEAD) && !failure.contains(&format!("{SUITE} {INSTEAD}"));
    instead || failure.contains(NOT_IN_FRONT)
}

/// Waits until the pointer is over Rustle or a window of this program, so that no click reaches another one.
///
/// # Errors
/// Returns an error naming the program under the pointer when it is another one.
pub fn pointer_is_ours() -> XResult<()> {
    if owner(under_pointer()) == std::process::id() {
        return Ok(());
    }
    ours("the mouse was not used", under_pointer)
}

/// Waits until the pointer is over a program the suite opened itself, such as the installer.
///
/// # Arguments
/// * `window` - A window of that program.
///
/// # Errors
/// Returns an error naming the program under the pointer when it is another one.
pub fn pointer_is_in(window: Shown) -> XResult<()> {
    let mut other = 0;
    wait_for("", PATIENCE, || {
        other = owner(under_pointer());
        (other != 0 && other == owner(window.handle())).then_some(())
    })
    .map_err(|_| {
        let other = program_of(other).unwrap_or_else(|| "no program".to_string());
        format!("the mouse was not used: {other} {INSTEAD} the program of the suite")
    })
}

/// Finds the window under the pointer.
///
/// # Returns
/// The outermost window, or none.
fn under_pointer() -> HWND {
    let mut point = POINT::default();
    match unsafe { GetCursorPos(&mut point) } {
        Ok(()) => unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) },
        Err(_) => HWND::default(),
    }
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
        is_rustles(&program).then_some(())
    })
    .map_err(|_| format!("{held}: {program} {INSTEAD} {PROGRAM}"))
}

/// Tells whether a program is Rustle, or its installer or uninstaller while they run.
///
/// # Arguments
/// * `program` - The name of its file.
///
/// # Returns
/// True when a suite may use its windows.
fn is_rustles(program: &str) -> bool {
    let program = program.to_ascii_lowercase();
    let [start, end] = INSTALLER;
    [PROGRAM, UNINSTALLER].contains(&program.as_str())
        || (program.starts_with(start) && program.ends_with(end))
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
        assert!(somebody_took_over(&typed) && somebody_took_over(&clicked));
    }

    #[test]
    fn a_suite_uses_only_the_windows_of_rustle_and_its_installer() {
        for program in [
            "Rustle.exe",
            "_unins.tmp",
            "Rustle-0.6.0-windows-x64-setup.tmp",
            "Rustle-Test-0.6.0-windows-x64-setup.tmp",
        ] {
            assert!(is_rustles(program), "{program}");
        }
        for program in [
            "explorer.exe",
            "other-setup.tmp",
            "rustle.exe.bak",
            "no program",
        ] {
            assert!(!is_rustles(program), "{program}");
        }
    }

    #[test]
    fn only_another_program_in_front_ends_a_suite() {
        assert!(somebody_took_over(NOT_IN_FRONT));
        for failure in [
            "no key was sent: the suite is there instead of rustle.exe",
            "covered: the window stayed asleep",
        ] {
            assert!(!somebody_took_over(failure), "{failure}");
        }
    }
}
