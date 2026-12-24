use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::process::exit;
use std::ptr;
use std::thread;
use std::time::Duration;

use rustle_core::shell::{decode_hex, encode_hex};
use windows_sys::Win32::Storage::FileSystem::WriteFile;
use windows_sys::Win32::System::Console::{
    CHAR_INFO, CONSOLE_SCREEN_BUFFER_INFO, COORD, DISABLE_NEWLINE_AUTO_RETURN, ENABLE_ECHO_INPUT,
    ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT, ENABLE_PROCESSED_OUTPUT,
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WRAP_AT_EOL_OUTPUT, GetConsoleScreenBufferInfo,
    ReadConsoleOutputCharacterW, ReadConsoleOutputW, ReadConsoleW, SMALL_RECT, SetConsoleMode,
    SetConsoleOutputCP,
};

const PORT_VARIABLE: &str = "RUSTLE_SCREEN_PROBE";
const ENTRY: [&str; 4] = ["probe_entry", "--exact", "--nocapture", "--test-threads=1"];
const UTF8: u32 = 65_001;
const LONGEST: i16 = 500;
const SIZE_TICKS: usize = 5_000;

/// Names this very program, which acts as the one inside the console when it is given a port.
///
/// # Arguments
/// * `port` - Where the test listens.
///
/// # Returns
/// The program, its arguments and the variable that carries the port.
pub fn command(port: u16) -> (PathBuf, Vec<String>, (String, String)) {
    (
        std::env::current_exe().unwrap(),
        ENTRY.map(str::to_string).into(),
        (PORT_VARIABLE.to_string(), port.to_string()),
    )
}

/// Does what the test asks inside the console, when this process is the probe.
pub fn run() {
    let Ok(port) = std::env::var(PORT_VARIABLE) else {
        return;
    };
    let mut wire = TcpStream::connect(("127.0.0.1", port.parse::<u16>().unwrap())).unwrap();
    let screen = console("CONOUT$");
    unsafe {
        SetConsoleOutputCP(UTF8);
        SetConsoleMode(
            screen.as_raw_handle(),
            ENABLE_PROCESSED_OUTPUT
                | ENABLE_WRAP_AT_EOL_OUTPUT
                | ENABLE_VIRTUAL_TERMINAL_PROCESSING
                | DISABLE_NEWLINE_AUTO_RETURN,
        );
        SetConsoleMode(
            console("CONIN$").as_raw_handle(),
            ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT,
        );
    }
    let requests = BufReader::new(wire.try_clone().unwrap());
    for request in requests.lines().map_while(Result::ok) {
        let words: Vec<&str> = request.split(' ').collect();
        let number = |index: usize| words[index].parse::<i16>().unwrap();
        let answer = match words[0] {
            "print" => {
                print(&decode_hex(words[1].as_bytes()).unwrap());
                "done".to_string()
            }
            "count" => {
                count(number(1), number(2));
                "done".to_string()
            }
            "read" => {
                thread::spawn(read_line);
                "done".to_string()
            }
            "sized" => {
                let (columns, rows) = sized((number(1), number(2)));
                format!("{columns} {rows}")
            }
            "rows" => encode_hex(rows().join("\n").as_bytes()),
            "cursor" => cursor(),
            _ => exit(0),
        };
        writeln!(wire, "{answer}").unwrap();
    }
    exit(0);
}

/// Opens the console's input or the screen it shows now.
///
/// # Arguments
/// * `name` - `CONIN$` or `CONOUT$`.
///
/// # Returns
/// The file.
fn console(name: &str) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .unwrap()
}

/// Writes bytes to the screen in one call.
///
/// # Arguments
/// * `bytes` - The bytes.
fn print(bytes: &[u8]) {
    let mut written = 0;
    unsafe {
        WriteFile(
            console("CONOUT$").as_raw_handle(),
            bytes.as_ptr(),
            u32::try_from(bytes.len()).unwrap(),
            &mut written,
            ptr::null_mut(),
        )
    };
    assert_eq!(usize::try_from(written).unwrap(), bytes.len());
}

/// Prints numbered lines from another thread, one after a pause.
///
/// # Arguments
/// * `lines` - How many.
/// * `pause` - Milliseconds before each.
fn count(lines: i16, pause: i16) {
    thread::spawn(move || {
        for line in 1..=lines {
            thread::sleep(Duration::from_millis(u64::try_from(pause).unwrap()));
            let filling = "- ".repeat(usize::try_from(line * 7 % 60).unwrap());
            print(format!("line {line} {filling}end\r\n").as_bytes());
        }
        print(b"\x1b]7778;counted\x07");
    });
}

/// Reads one line as cmd does, which lets the console host edit and show it.
fn read_line() {
    let mut text = [0u16; 4096];
    let mut read = 0;
    unsafe {
        ReadConsoleW(
            console("CONIN$").as_raw_handle(),
            text.as_mut_ptr().cast(),
            4096,
            &mut read,
            ptr::null(),
        )
    };
    print(b"\x1b]7778;line\x07");
}

/// Reads a rectangle from the screen's corner, which the host cuts to the size it has.
///
/// # Arguments
/// * `wanted` - Columns and rows.
///
/// # Returns
/// The columns and rows it gave.
fn part(wanted: (i16, i16)) -> (i16, i16) {
    let cells = usize::try_from(wanted.0).unwrap() * usize::try_from(wanted.1).unwrap();
    let mut buffer = vec![unsafe { std::mem::zeroed::<CHAR_INFO>() }; cells];
    let mut area = SMALL_RECT {
        Left: 0,
        Top: 0,
        Right: wanted.0 - 1,
        Bottom: wanted.1 - 1,
    };
    unsafe {
        ReadConsoleOutputW(
            console("CONOUT$").as_raw_handle(),
            buffer.as_mut_ptr(),
            COORD {
                X: wanted.0,
                Y: wanted.1,
            },
            COORD { X: 0, Y: 0 },
            &mut area,
        )
    };
    (area.Right + 1, area.Bottom + 1)
}

/// Finds the size of the screen without asking for the cursor.
///
/// # Returns
/// Columns and rows.
fn size() -> (i16, i16) {
    (part((LONGEST, 1)).0, part((1, LONGEST)).1)
}

/// Waits until the host has a size.
///
/// # Arguments
/// * `wanted` - Columns and rows.
///
/// # Returns
/// The size it has then, another one only when the wait was too long.
fn sized(wanted: (i16, i16)) -> (i16, i16) {
    for _ in 0..SIZE_TICKS {
        if size() == wanted {
            break;
        }
        thread::sleep(Duration::from_millis(1));
    }
    size()
}

/// Reads the text of the screen.
///
/// # Returns
/// Its rows without trailing blanks.
fn rows() -> Vec<String> {
    let (columns, height) = size();
    let output = console("CONOUT$");
    (0..height)
        .map(|row| {
            let mut text = vec![0u16; usize::try_from(columns).unwrap()];
            let mut read = 0;
            unsafe {
                ReadConsoleOutputCharacterW(
                    output.as_raw_handle(),
                    text.as_mut_ptr(),
                    u32::try_from(columns).unwrap(),
                    COORD { X: 0, Y: row },
                    &mut read,
                )
            };
            text.truncate(usize::try_from(read).unwrap());
            String::from_utf16_lossy(&text).trim_end().to_string()
        })
        .collect()
}

/// Asks where the cursor is, as programs written for the console do.
///
/// # Returns
/// Column and row.
fn cursor() -> String {
    let mut info = unsafe { std::mem::zeroed::<CONSOLE_SCREEN_BUFFER_INFO>() };
    unsafe { GetConsoleScreenBufferInfo(console("CONOUT$").as_raw_handle(), &mut info) };
    let place = info.dwCursorPosition;
    format!("{} {}", place.X, place.Y - info.srWindow.Top)
}
