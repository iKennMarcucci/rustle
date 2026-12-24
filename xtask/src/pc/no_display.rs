#![allow(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::StationsAndDesktops::{
    CreateDesktopW, CreateWindowStationW, DESKTOP_CONTROL_FLAGS, EnumDesktopWindows,
    GetUserObjectInformationW, HDESK, SetProcessWindowStation, SetThreadDesktop, UOI_NAME,
};
use windows::Win32::System::Threading::{
    CreateProcessW, GetExitCodeProcess, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW,
    TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, GetWindowTextW, GetWindowThreadProcessId, PostMessageW,
    WM_CLOSE,
};
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR, w};

use super::desktop::wait_for;
use super::live::{folders, variables};
use crate::util::XResult;

const DIALOG_CLASS: &str = "#32770";
const DESKTOP: PCWSTR = w!("rustle-suite");
const EVERYTHING: u32 = 0x1000_0000;
const LIMIT: Duration = Duration::from_secs(20);
const GONE_MS: u32 = 12_000;

struct Search {
    process: u32,
    dialog: Option<HWND>,
    text: String,
}

struct Hidden {
    process: PROCESS_INFORMATION,
    root: PathBuf,
}

impl Hidden {
    /// Waits until Rustle ends by itself.
    ///
    /// # Errors
    /// Returns an error when it keeps running or fails.
    fn ended(&self) -> XResult<()> {
        let mut code = 0;
        unsafe {
            if WaitForSingleObject(self.process.hProcess, GONE_MS) != WAIT_OBJECT_0 {
                return Err("Rustle keeps running".to_string());
            }
            GetExitCodeProcess(self.process.hProcess, &mut code)
        }
        .map_err(|error| format!("could not read how Rustle ended: {error}"))?;
        if code == 0 {
            Ok(())
        } else {
            Err(format!("Rustle ended with {code}"))
        }
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        unsafe {
            let _ = TerminateProcess(self.process.hProcess, 1);
            WaitForSingleObject(self.process.hProcess, GONE_MS);
            let _ = CloseHandle(self.process.hThread);
            let _ = CloseHandle(self.process.hProcess);
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Starts Rustle where no window can be shown and checks that it says so before it ends.
///
/// # Arguments
/// * `program` - The program.
///
/// # Errors
/// Returns an error when no message appears or Rustle stays.
pub fn check(program: &Path) -> XResult<()> {
    let (desktop, name) =
        hidden_desktop().map_err(|error| format!("could not create a hidden desktop: {error}"))?;
    let root = folders("")?;
    let process =
        start_on(&name, program, &root).map_err(|error| format!("could not start: {error}"))?;
    let app = Hidden { process, root };
    let (dialog, text) = wait_for("telling that Rustle cannot start", LIMIT, || {
        let mut search = Search {
            process: app.process.dwProcessId,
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
    })
    .map_err(|error| {
        let log = fs::read_to_string(app.root.join("logs").join("rustle.log")).unwrap_or_default();
        format!("{error}; its log says:\n{log}")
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

/// Moves this process to a desktop that no screen shows.
///
/// # Returns
/// The desktop, and the name that starts a program there.
///
/// # Errors
/// Returns the Windows error.
fn hidden_desktop() -> windows::core::Result<(HDESK, String)> {
    let mut name = [0u16; 256];
    unsafe {
        let station = CreateWindowStationW(PCWSTR::null(), 0, EVERYTHING, None)?;
        GetUserObjectInformationW(
            HANDLE(station.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of_val(&name) as u32,
            None,
        )?;
        SetProcessWindowStation(station)?;
        let desktop = CreateDesktopW(
            DESKTOP,
            PCWSTR::null(),
            None,
            DESKTOP_CONTROL_FLAGS(0),
            EVERYTHING,
            None,
        )?;
        SetThreadDesktop(desktop)?;
        let station = String::from_utf16_lossy(&name);
        let station = station.trim_end_matches('\0');
        Ok((desktop, format!("{station}\\{}", DESKTOP.display())))
    }
}

/// Starts Rustle on a named desktop, because a program otherwise takes the one its parent was started with.
///
/// # Arguments
/// * `desktop` - The window station and the desktop.
/// * `program` - The program.
/// * `root` - Its folders.
///
/// # Returns
/// The process.
///
/// # Errors
/// Returns the Windows error.
fn start_on(
    desktop: &str,
    program: &Path,
    root: &Path,
) -> windows::core::Result<PROCESS_INFORMATION> {
    let mut desktop: Vec<u16> = desktop.encode_utf16().chain([0]).collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        lpDesktop: PWSTR(desktop.as_mut_ptr()),
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    unsafe {
        for (name, value) in variables(root) {
            std::env::set_var(name, value);
        }
        CreateProcessW(
            &HSTRING::from(program),
            None,
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(0),
            None,
            PCWSTR::null(),
            &startup,
            &mut process,
        )?;
    }
    Ok(process)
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
