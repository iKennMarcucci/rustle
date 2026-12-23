#![allow(unsafe_code)]

use std::fs::OpenOptions;
use std::io;
use std::os::windows::io::{AsRawHandle, IntoRawHandle};

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, ENABLE_PROCESSED_OUTPUT,
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE,
    STD_OUTPUT_HANDLE, SetConsoleMode, SetStdHandle,
};

const CONSOLE_OUTPUT: &str = "CONOUT$";

/// Lets a windowed program print to the console it was started from, unless its output is redirected.
///
/// # Returns
/// True when printed text now reaches a console or was already going somewhere.
pub fn attach_parent_console() -> bool {
    let attached = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0;
    let output = connect(STD_OUTPUT_HANDLE, attached);
    let errors = connect(STD_ERROR_HANDLE, attached);
    output && errors
}

/// Points a standard stream at the console unless it already goes somewhere.
///
/// # Arguments
/// * `stream` - The stream.
/// * `attached` - Whether this process has a console.
///
/// # Returns
/// True when the stream goes somewhere now.
fn connect(stream: STD_HANDLE, attached: bool) -> bool {
    let current = unsafe { GetStdHandle(stream) };
    if !current.is_null() && current != INVALID_HANDLE_VALUE {
        return true;
    }
    attached
        && OpenOptions::new()
            .read(true)
            .write(true)
            .open(CONSOLE_OUTPUT)
            .is_ok_and(|console| unsafe { SetStdHandle(stream, console.into_raw_handle()) != 0 })
}

/// Makes the console interpret escape sequences again after a program turned that off.
///
/// # Errors
/// Returns the Windows error when this process has no console.
pub fn enable_vt_output() -> io::Result<()> {
    let console = OpenOptions::new()
        .read(true)
        .write(true)
        .open(CONSOLE_OUTPUT)?;
    let handle = console.as_raw_handle();
    let mut mode = 0;
    let wanted = ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
    let set = unsafe {
        GetConsoleMode(handle, &mut mode) != 0 && SetConsoleMode(handle, mode | wanted) != 0
    };
    if set {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
