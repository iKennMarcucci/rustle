#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, unsafe_code)]

use std::fs::OpenOptions;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::process::Command;

use windows_sys::Win32::System::Console::{
    AllocConsole, CONSOLE_SCREEN_BUFFER_INFO, COORD, GetConsoleScreenBufferInfo,
    ReadConsoleOutputCharacterW,
};

const LINE: &str = "windowed says true";

fn windowed() -> PathBuf {
    let tests = std::env::current_exe().unwrap();
    let program = tests
        .parent()
        .and_then(|deps| deps.parent())
        .unwrap()
        .join("examples")
        .join("windowed.exe");
    assert!(program.is_file(), "{}", program.display());
    program
}

fn screen() -> String {
    let console = OpenOptions::new()
        .read(true)
        .write(true)
        .open("CONOUT$")
        .unwrap();
    let handle = console.as_raw_handle();
    let mut info = unsafe { std::mem::zeroed::<CONSOLE_SCREEN_BUFFER_INFO>() };
    assert_ne!(unsafe { GetConsoleScreenBufferInfo(handle, &mut info) }, 0);
    let rows = u32::try_from(info.dwCursorPosition.Y + 1).unwrap();
    let mut text = vec![0u16; (rows * u32::try_from(info.dwSize.X).unwrap()) as usize];
    let mut read = 0;
    let length = u32::try_from(text.len()).unwrap();
    let start = COORD { X: 0, Y: 0 };
    let done =
        unsafe { ReadConsoleOutputCharacterW(handle, text.as_mut_ptr(), length, start, &mut read) };
    assert_ne!(done, 0);
    String::from_utf16_lossy(&text)
}

#[test]
fn redirected_output_stays_redirected() {
    let output = Command::new(windowed()).output().unwrap();
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), LINE);
}

#[test]
fn a_windowed_program_prints_to_the_console_that_started_it() {
    unsafe { AllocConsole() };
    let status = Command::new("cmd.exe")
        .args(["/d", "/c", "start", "", "/wait", "/b"])
        .arg(windowed())
        .status()
        .unwrap();
    assert!(status.success());
    let shown = screen();
    assert!(shown.contains(LINE), "{:?}", shown.trim());
}
