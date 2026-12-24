#![allow(unsafe_code)]

use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::System::StationsAndDesktops::{
    CreateDesktopW, CreateWindowStationW, DESKTOP_CONTROL_FLAGS, EnumDesktopWindows, HDESK,
    SetProcessWindowStation, SetThreadDesktop,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, GetWindowTextW, GetWindowThreadProcessId, PostMessageW,
    WM_CLOSE,
};
use windows::core::{BOOL, PCWSTR, w};

use super::desktop::wait_for;
use super::live::App;
use crate::util::XResult;

const DIALOG_CLASS: &str = "#32770";
const EVERYTHING: u32 = 0x1000_0000;
const LIMIT: Duration = Duration::from_secs(20);

struct Search {
    process: u32,
    dialog: Option<HWND>,
    text: String,
}

/// Starts Rustle where no window can be shown and checks that it says so before it ends.
///
/// # Arguments
/// * `program` - The program.
///
/// # Errors
/// Returns an error when no message appears or Rustle stays.
pub fn check(program: &Path) -> XResult<()> {
    let desktop =
        hidden_desktop().map_err(|error| format!("could not create a hidden desktop: {error}"))?;
    let mut app = App::start(program, "")?;
    let (dialog, text) = wait_for("telling that Rustle cannot start", LIMIT, || {
        let mut search = Search {
            process: app.id(),
            dialog: None,
            text: String::new(),
        };
        let address = LPARAM(&raw mut search as isize);
        unsafe {
            let _ = EnumDesktopWindows(Some(desktop), Some(find_dialog), address);
            let dialog = search.dialog?;
            let _ = EnumChildWindows(Some(dialog), Some(read_text), address);
            Some((dialog, search.text))
        }
    })?;
    println!("no-display: Rustle says \"{}\"", text.replace('\n', " "));
    unsafe { PostMessageW(Some(dialog), WM_CLOSE, WPARAM(0), LPARAM(0)) }
        .map_err(|error| format!("could not close the message: {error}"))?;
    app.ended()?;
    println!("no-display: and ends after the message is closed");
    if text.contains("could not start") || text.contains("no pudo iniciarse") {
        Ok(())
    } else {
        Err("the message says something else".to_string())
    }
}

/// Moves this process, and what it starts, to a desktop that no screen shows.
///
/// # Returns
/// The desktop.
///
/// # Errors
/// Returns the Windows error.
fn hidden_desktop() -> windows::core::Result<HDESK> {
    let inherited = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        bInheritHandle: true.into(),
        ..Default::default()
    };
    unsafe {
        let station = CreateWindowStationW(PCWSTR::null(), 0, EVERYTHING, Some(&inherited))?;
        SetProcessWindowStation(station)?;
        let desktop = CreateDesktopW(
            w!("rustle-suite"),
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS(0),
            EVERYTHING,
            Some(&inherited),
        )?;
        SetThreadDesktop(desktop)?;
        Ok(desktop)
    }
}

/// Looks for a message box of the process.
///
/// # Arguments
/// * `window` - A window of the desktop.
/// * `search` - The address of a `Search`.
///
/// # Returns
/// Always true, to see every window.
unsafe extern "system" fn find_dialog(window: HWND, search: LPARAM) -> BOOL {
    let search = unsafe { &mut *(search.0 as *mut Search) };
    let mut process = 0;
    let mut class = [0u16; 64];
    let length = unsafe {
        GetWindowThreadProcessId(window, Some(&mut process));
        GetClassNameW(window, &mut class)
    };
    if process == search.process && read(&class, length) == DIALOG_CLASS {
        search.dialog = Some(window);
    }
    true.into()
}

/// Keeps the longest text of a message box, which is the message.
///
/// # Arguments
/// * `child` - A control of the box.
/// * `search` - The address of a `Search`.
///
/// # Returns
/// Always true, to see every control.
unsafe extern "system" fn read_text(child: HWND, search: LPARAM) -> BOOL {
    let search = unsafe { &mut *(search.0 as *mut Search) };
    let mut text = [0u16; 1024];
    let length = unsafe { GetWindowTextW(child, &mut text) };
    let text = read(&text, length);
    if text.len() > search.text.len() {
        search.text = text;
    }
    true.into()
}

/// Reads the text a call put in a buffer.
///
/// # Arguments
/// * `buffer` - The buffer.
/// * `length` - What the call returned.
///
/// # Returns
/// The text.
fn read(buffer: &[u16], length: i32) -> String {
    let length = usize::try_from(length).unwrap_or(0);
    String::from_utf16_lossy(buffer.get(..length).unwrap_or_default())
}
