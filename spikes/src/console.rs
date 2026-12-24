#![allow(unsafe_code)]

use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufRead, BufReader, Error, Result, Write};
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, WriteFile,
};
use windows_sys::Win32::System::Console::{
    AttachConsole, CONSOLE_SCREEN_BUFFER_INFO, COORD, DISABLE_NEWLINE_AUTO_RETURN,
    ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT,
    FillConsoleOutputCharacterW, FreeConsole, GetConsoleMode, GetConsoleProcessList,
    GetConsoleScreenBufferInfo, GetStdHandle, INPUT_RECORD, KEY_EVENT, PeekConsoleInputW,
    ReadConsoleInputW, ReadConsoleOutputCharacterW, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    SetConsoleCtrlHandler, SetConsoleCursorPosition, SetConsoleMode, SetConsoleOutputCP,
    SetConsoleTextAttribute, SetConsoleTitleW, WINDOW_BUFFER_SIZE_EVENT, WriteConsoleW,
};
use windows_sys::Win32::System::Threading::WaitForSingleObject;

use crate::host::wide;
use crate::screen::Picture;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostView {
    pub picture: Picture,
    pub size: (usize, usize),
    pub vt_output: bool,
    pub input_mode: u32,
}

impl HostView {
    /// Writes the view as text.
    ///
    /// # Returns
    /// A header, one line for each row, and `end`.
    fn encode(&self) -> String {
        let (x, y) = self.picture.cursor;
        let (columns, rows) = self.size;
        let vt = u8::from(self.vt_output);
        let mode = self.input_mode;
        let mut text = format!("{x} {y} {columns} {rows} {vt} {mode}\n");
        for row in &self.picture.rows {
            text.push_str(row);
            text.push('\n');
        }
        text.push_str("end\n");
        text
    }

    /// Reads a view written by `encode`.
    ///
    /// # Arguments
    /// * `text` - The text.
    ///
    /// # Returns
    /// The view, or `None` when the text is not one.
    pub fn decode(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let numbers: Vec<usize> = lines
            .next()?
            .split(' ')
            .filter_map(|number| number.parse().ok())
            .collect();
        let [x, y, columns, height, vt, mode] = numbers[..] else {
            return None;
        };
        let rows: Vec<String> = lines
            .take_while(|line| *line != "end")
            .map(str::to_string)
            .collect();
        Some(Self {
            picture: Picture {
                cursor: (x, y),
                rows,
            },
            size: (columns, height),
            vt_output: vt == 1,
            input_mode: u32::try_from(mode).ok()?,
        })
    }
}

/// Reads the cursor, the text and the modes of the console this process is attached to.
///
/// # Returns
/// What the host believes is on screen.
///
/// # Errors
/// Returns the system error.
pub fn view() -> Result<HostView> {
    let output = open("CONOUT$")?;
    let input = open("CONIN$")?;
    let handle = output.as_raw_handle();
    let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
    if unsafe { GetConsoleScreenBufferInfo(handle, &mut info) } == 0 {
        return Err(Error::last_os_error());
    }
    let (mut output_mode, mut input_mode) = (0, 0);
    unsafe {
        GetConsoleMode(handle, &mut output_mode);
        GetConsoleMode(input.as_raw_handle(), &mut input_mode);
    }
    let columns = usize::try_from(info.dwSize.X).unwrap_or(0);
    let top = info.srWindow.Top;
    let mut rows = Vec::new();
    for row in top..=info.srWindow.Bottom {
        let mut text = vec![0u16; columns];
        let mut read = 0;
        unsafe {
            ReadConsoleOutputCharacterW(
                handle,
                text.as_mut_ptr(),
                u32::try_from(columns).unwrap_or(0),
                COORD { X: 0, Y: row },
                &mut read,
            )
        };
        text.truncate(usize::try_from(read).unwrap_or(0));
        rows.push(String::from_utf16_lossy(&text).trim_end().to_string());
    }
    Ok(HostView {
        picture: Picture {
            cursor: (
                usize::try_from(info.dwCursorPosition.X).unwrap_or(0),
                usize::try_from(info.dwCursorPosition.Y - top).unwrap_or(0),
            ),
            rows,
        },
        size: (
            columns,
            usize::try_from(info.srWindow.Bottom - top + 1).unwrap_or(0),
        ),
        vt_output: output_mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING != 0,
        input_mode,
    })
}

/// Saves the host's view to a file, then asks the terminal for its own at the same place of the stream.
///
/// # Arguments
/// * `path` - The file.
/// * `id` - The number the terminal files its picture under.
///
/// # Errors
/// Returns the system error.
pub fn probe(path: &str, id: &str) -> Result<()> {
    std::fs::write(path, view()?.encode())?;
    with_vt(|output| write(output, format!("\x1b]7778;{id}\x07").as_bytes()))
}

/// Lists the programs of the console this process is attached to.
///
/// # Returns
/// Their process ids, one on each line, and `end`.
fn programs() -> String {
    let mut ids = [0; 64];
    let count = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), 64) };
    let count = usize::try_from(count).unwrap_or(0).min(ids.len());
    let mut text: String = ids[..count].iter().map(|id| format!("{id}\n")).collect();
    text.push_str("end\n");
    text
}

/// Lists what waits in the console's input, without taking it.
///
/// # Returns
/// The count, the characters and other events in order, and `end`.
///
/// # Errors
/// Returns the system error.
fn waiting_input() -> Result<String> {
    let input = open("CONIN$")?;
    let mut records: Vec<INPUT_RECORD> = vec![unsafe { std::mem::zeroed() }; 512];
    let mut count = 0;
    let read =
        unsafe { PeekConsoleInputW(input.as_raw_handle(), records.as_mut_ptr(), 512, &mut count) };
    if read == 0 {
        return Err(Error::last_os_error());
    }
    records.truncate(usize::try_from(count).unwrap_or(0));
    let events: String = records.iter().map(describe).collect();
    Ok(format!("{count} events: {events}\nend\n"))
}

/// Writes one input event as text.
///
/// # Arguments
/// * `record` - The event.
///
/// # Returns
/// The character of a key press, nothing for a release, a word for the rest.
fn describe(record: &INPUT_RECORD) -> String {
    match u32::from(record.EventType) {
        KEY_EVENT => {
            let key = unsafe { record.Event.KeyEvent };
            let unit = unsafe { key.uChar.UnicodeChar };
            match (key.bKeyDown != 0, unit) {
                (false, _) => String::new(),
                (true, 0) => format!("<key {}>", key.wVirtualKeyCode),
                (true, unit) => String::from_utf16_lossy(&[unit]).escape_debug().to_string(),
            }
        }
        WINDOW_BUFFER_SIZE_EVENT => {
            let size = unsafe { record.Event.WindowBufferSizeEvent.dwSize };
            format!("<size {}x{}>", size.X, size.Y)
        }
        other => format!("<event {other}>"),
    }
}

/// Prints every character typed until the program is ended, asking for the cursor at each new size.
///
/// # Arguments
/// * `vt` - True to receive keys as text sequences.
///
/// # Errors
/// Returns the system error.
pub fn listen(vt: bool) -> Result<()> {
    let input = open("CONIN$")?;
    let output = open("CONOUT$")?;
    let vt = if vt { ENABLE_VIRTUAL_TERMINAL_INPUT } else { 0 };
    unsafe { SetConsoleMode(input.as_raw_handle(), ENABLE_WINDOW_INPUT | vt) };
    loop {
        let mut records: [INPUT_RECORD; 64] = unsafe { std::mem::zeroed() };
        let mut count = 0;
        let read = unsafe {
            ReadConsoleInputW(input.as_raw_handle(), records.as_mut_ptr(), 64, &mut count)
        };
        if read == 0 {
            return Err(Error::last_os_error());
        }
        for record in &records[..usize::try_from(count).unwrap_or(0)] {
            match u32::from(record.EventType) {
                KEY_EVENT => {
                    let key = unsafe { record.Event.KeyEvent };
                    let unit = unsafe { key.uChar.UnicodeChar };
                    if key.bKeyDown != 0 && unit != 0 {
                        write_text(&output, &String::from_utf16_lossy(&[unit]));
                    }
                }
                WINDOW_BUFFER_SIZE_EVENT => {
                    cursor(&output);
                }
                _ => {}
            }
        }
    }
}

/// Attaches to another program's console and answers each input line: `programs`, `input`, or the host's view.
///
/// # Arguments
/// * `pid` - A process of that console.
///
/// # Errors
/// Returns the system error.
pub fn serve(pid: u32) -> Result<()> {
    let own = |id| -> Result<File> {
        let handle = unsafe { BorrowedHandle::borrow_raw(GetStdHandle(id)) };
        Ok(File::from(handle.try_clone_to_owned()?))
    };
    let requests = BufReader::new(own(STD_INPUT_HANDLE)?);
    let mut answers = own(STD_OUTPUT_HANDLE)?;
    unsafe {
        FreeConsole();
        if AttachConsole(pid) == 0 {
            return Err(Error::last_os_error());
        }
        SetConsoleCtrlHandler(None, 1);
    }
    answers.write_all(b"ready\n")?;
    for request in requests.lines() {
        let text = match request?.as_str() {
            "programs" => programs(),
            "input" => waiting_input().unwrap_or_else(|error| format!("{error}\nend\n")),
            _ => view().map_or_else(|error| format!("{error}\nend\n"), |view| view.encode()),
        };
        answers.write_all(text.as_bytes())?;
    }
    Ok(())
}

/// Turns VT output off for this console and leaves it so, as some programs do.
///
/// # Errors
/// Returns the system error.
pub fn turn_vt_off() -> Result<()> {
    let output = open("CONOUT$")?;
    let mut mode = 0;
    unsafe {
        GetConsoleMode(output.as_raw_handle(), &mut mode);
        SetConsoleMode(
            output.as_raw_handle(),
            mode & !ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        );
    }
    Ok(())
}

/// Runs a closure with VT output on, then restores the mode.
///
/// # Arguments
/// * `body` - The work, given the console output.
///
/// # Errors
/// Returns the closure's error.
pub fn with_vt(body: impl FnOnce(&OwnedHandle) -> Result<()>) -> Result<()> {
    let output = open("CONOUT$")?;
    let mut mode = 0;
    unsafe {
        GetConsoleMode(output.as_raw_handle(), &mut mode);
        SetConsoleMode(
            output.as_raw_handle(),
            mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        );
    }
    let result = body(&output);
    unsafe { SetConsoleMode(output.as_raw_handle(), mode) };
    result
}

/// Chooses how the console treats what this program writes.
///
/// # Arguments
/// * `output` - The console output.
/// * `code_page` - The output code page.
/// * `raw_newlines` - True to keep LF as it is.
pub fn prepare(output: &OwnedHandle, code_page: u32, raw_newlines: bool) {
    unsafe {
        SetConsoleOutputCP(code_page);
        let mut mode = 0;
        GetConsoleMode(output.as_raw_handle(), &mut mode);
        let mode = if raw_newlines {
            mode | DISABLE_NEWLINE_AUTO_RETURN
        } else {
            mode & !DISABLE_NEWLINE_AUTO_RETURN
        };
        SetConsoleMode(
            output.as_raw_handle(),
            mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        );
    }
}

/// Writes bytes to the console in one call, as `printf` does.
///
/// # Arguments
/// * `output` - The console output.
/// * `bytes` - The bytes.
///
/// # Errors
/// Returns the system error.
pub fn write(output: &OwnedHandle, bytes: &[u8]) -> Result<()> {
    let mut written = 0;
    let length = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    let done = unsafe {
        WriteFile(
            output.as_raw_handle(),
            bytes.as_ptr(),
            length,
            &mut written,
            std::ptr::null_mut(),
        )
    };
    if done == 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

/// Writes text through the console API, not as a file.
///
/// # Arguments
/// * `output` - The console output.
/// * `text` - The text.
pub fn write_text(output: &OwnedHandle, text: &str) {
    let units: Vec<u16> = text.encode_utf16().collect();
    let length = u32::try_from(units.len()).unwrap_or(0);
    let mut written = 0;
    unsafe {
        WriteConsoleW(
            output.as_raw_handle(),
            units.as_ptr(),
            length,
            &mut written,
            std::ptr::null(),
        )
    };
}

/// Writes coloured text by changing the console's attributes.
///
/// # Arguments
/// * `output` - The console output.
/// * `attribute` - The colour bits.
/// * `text` - The text.
pub fn write_coloured(output: &OwnedHandle, attribute: u16, text: &str) {
    unsafe { SetConsoleTextAttribute(output.as_raw_handle(), attribute) };
    write_text(output, text);
    unsafe { SetConsoleTextAttribute(output.as_raw_handle(), 7) };
}

/// Asks where the cursor is, as programs written for the console do.
///
/// # Arguments
/// * `output` - The console output.
///
/// # Returns
/// Column and row.
pub fn cursor(output: &OwnedHandle) -> (i16, i16) {
    let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
    unsafe { GetConsoleScreenBufferInfo(output.as_raw_handle(), &mut info) };
    (info.dwCursorPosition.X, info.dwCursorPosition.Y)
}

/// Moves the cursor through the console API.
///
/// # Arguments
/// * `output` - The console output.
/// * `to` - Column and row.
pub fn move_cursor(output: &OwnedHandle, to: (i16, i16)) {
    unsafe { SetConsoleCursorPosition(output.as_raw_handle(), COORD { X: to.0, Y: to.1 }) };
}

/// Fills cells through the console API without moving the cursor.
///
/// # Arguments
/// * `output` - The console output.
/// * `at` - Column and row.
/// * `glyph` - The character.
/// * `count` - How many cells.
pub fn fill(output: &OwnedHandle, at: (i16, i16), glyph: char, count: u32) {
    let unit = u16::try_from(u32::from(glyph)).unwrap_or(u16::from(b'?'));
    let mut written = 0;
    let at = COORD { X: at.0, Y: at.1 };
    unsafe { FillConsoleOutputCharacterW(output.as_raw_handle(), unit, count, at, &mut written) };
}

/// Sets the window title through the console API.
///
/// # Arguments
/// * `title` - The title.
pub fn title(title: &str) {
    unsafe { SetConsoleTitleW(wide(OsStr::new(title)).as_ptr()) };
}

/// Reads the keys that arrive during a time, as raw console events.
///
/// # Arguments
/// * `limit` - How long to listen.
/// * `enough` - Stop after this many keys.
///
/// # Returns
/// Virtual key, character and modifier bits of each key press.
///
/// # Errors
/// Returns the system error.
pub fn keys(limit: Duration, enough: usize) -> Result<Vec<(u16, u16, u32)>> {
    let input = open("CONIN$")?;
    let deadline = Instant::now() + limit;
    let mut found = Vec::new();
    while found.len() < enough {
        let left = deadline.saturating_duration_since(Instant::now());
        let milliseconds = u32::try_from(left.as_millis()).unwrap_or(0);
        if unsafe { WaitForSingleObject(input.as_raw_handle(), milliseconds) } != WAIT_OBJECT_0 {
            break;
        }
        let mut record: INPUT_RECORD = unsafe { std::mem::zeroed() };
        let mut read = 0;
        unsafe { ReadConsoleInputW(input.as_raw_handle(), &mut record, 1, &mut read) };
        if read == 1 && u32::from(record.EventType) == KEY_EVENT {
            let key = unsafe { record.Event.KeyEvent };
            if key.bKeyDown != 0 {
                let unit = unsafe { key.uChar.UnicodeChar };
                found.push((key.wVirtualKeyCode, unit, key.dwControlKeyState));
            }
        }
    }
    Ok(found)
}

/// Opens the console's current input or active screen.
///
/// # Arguments
/// * `name` - `CONIN$` or `CONOUT$`.
///
/// # Returns
/// The handle.
///
/// # Errors
/// Returns the system error.
pub fn open(name: &str) -> Result<OwnedHandle> {
    let handle = unsafe {
        CreateFileW(
            wide(OsStr::new(name)).as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}
