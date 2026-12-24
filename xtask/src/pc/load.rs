#![allow(unsafe_code)]

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Console::{
    CONSOLE_MODE, ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT,
    ENABLE_WRAP_AT_EOL_OUTPUT, GetConsoleMode, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW,
    SetConsoleMode, WINDOW_BUFFER_SIZE_EVENT,
};
use windows::Win32::System::Threading::WaitForSingleObject;

use super::desktop::failed;
use crate::util::{XResult, io_context};

pub const READY: &str = "ready";
pub const KEY: &str = "key";
pub const SIZE: &str = "size ";
pub const DONE: &str = "printed ";
pub const LOUD: &str = "loud";
pub const STEADY: &str = "steady";
pub const QUIET: &str = "quiet";
const LINES: usize = 64;
const COLOURS: usize = 6;
const FIRST_COLOUR: usize = 31;
const STEADY_REST: Duration = Duration::from_millis(2);

/// Runs inside a pane of Rustle and notes its keys and sizes; unless quiet it prints and answers every key.
///
/// # Arguments
/// * `notes` - The file for the notes, each with its milliseconds since 1970.
/// * `seconds` - How long.
/// * `manner` - `loud` to print without rest, `steady` to print a page every 2 ms, `quiet` not to print.
///
/// # Errors
/// Returns an error without a console or when the file cannot be written.
pub fn run(notes: &Path, seconds: &str, manner: &str) -> XResult<()> {
    let seconds = seconds
        .parse()
        .map_err(|error| format!("{seconds} are not seconds: {error}"))?;
    let end = Instant::now() + Duration::from_secs(seconds);
    let input = console("CONIN$")?;
    let output = console("CONOUT$")?;
    let keyboard = HANDLE(input.as_raw_handle());
    let mut before = CONSOLE_MODE(0);
    unsafe { GetConsoleMode(keyboard, &mut before) }.map_err(failed("read the console's mode"))?;
    set_mode(keyboard, ENABLE_WINDOW_INPUT)?;
    set_mode(
        HANDLE(output.as_raw_handle()),
        ENABLE_PROCESSED_OUTPUT | ENABLE_WRAP_AT_EOL_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    )?;
    let mut notes = File::create(notes).map_err(io_context("create the notes"))?;
    note(&mut notes, READY)?;
    let answers = output.try_clone().map_err(io_context("open the console"))?;
    let rest = match manner {
        LOUD => Some(Duration::ZERO),
        STEADY => Some(STEADY_REST),
        _ => None,
    };
    let printing = rest.map(|rest| thread::spawn(move || pour(output, rest, end)));
    let listened = listen(keyboard, &mut notes, rest.map(|_| answers), end);
    let printed = printing.map_or(0, |printing| printing.join().unwrap_or_default());
    set_mode(keyboard, before)?;
    listened?;
    note(&mut notes, &format!("{DONE}{printed}"))
}

/// Opens one side of the console this program runs in.
///
/// # Arguments
/// * `name` - The side's name.
///
/// # Returns
/// The side.
///
/// # Errors
/// Returns an error outside a console.
fn console(name: &str) -> XResult<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(name)
        .map_err(io_context("open the console"))
}

/// Chooses how the console treats keys or text.
///
/// # Arguments
/// * `side` - The side of the console.
/// * `mode` - The mode.
///
/// # Errors
/// Returns the Windows error.
fn set_mode(side: HANDLE, mode: CONSOLE_MODE) -> XResult<()> {
    unsafe { SetConsoleMode(side, mode) }.map_err(failed("change the console's mode"))
}

/// Writes down what just happened.
///
/// # Arguments
/// * `notes` - The file.
/// * `event` - What happened.
///
/// # Errors
/// Returns an error when the file cannot be written.
fn note(notes: &mut File, event: &str) -> XResult<()> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let line = format!("{:.3} {event}\n", now.as_secs_f64() * 1000.0);
    notes
        .write_all(line.as_bytes())
        .map_err(io_context("write the notes"))
}

/// Notes every key and every size until the time is over.
///
/// # Arguments
/// * `keyboard` - The console's input.
/// * `notes` - The file.
/// * `answers` - The console's output, when the title has to count the keys.
/// * `end` - When to stop.
///
/// # Errors
/// Returns an error when the console or the file fails.
fn listen(
    keyboard: HANDLE,
    notes: &mut File,
    mut answers: Option<File>,
    end: Instant,
) -> XResult<()> {
    let mut keys = 0;
    let mut records = [INPUT_RECORD::default(); 32];
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        if unsafe { WaitForSingleObject(keyboard, left.as_millis() as u32) } != WAIT_OBJECT_0 {
            break;
        }
        let mut count = 0;
        unsafe { ReadConsoleInputW(keyboard, &mut records, &mut count) }
            .map_err(failed("read the console"))?;
        for record in records.iter().take(count as usize) {
            match u32::from(record.EventType) {
                KEY_EVENT => {
                    let key = unsafe { record.Event.KeyEvent };
                    if key.bKeyDown.as_bool() {
                        for _ in 0..key.wRepeatCount {
                            note(notes, KEY)?;
                            keys += 1;
                            if let Some(screen) = &mut answers {
                                let title = format!("\x1b]2;key {keys}\x07");
                                screen
                                    .write_all(title.as_bytes())
                                    .map_err(io_context("answer a key"))?;
                            }
                        }
                    }
                }
                WINDOW_BUFFER_SIZE_EVENT => {
                    let size = unsafe { record.Event.WindowBufferSizeEvent }.dwSize;
                    note(notes, &format!("{SIZE}{}x{}", size.X, size.Y))?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Prints numbered pages of coloured lines, no two alike.
///
/// # Arguments
/// * `screen` - The console's output.
/// * `rest` - How long to wait after each page.
/// * `end` - When to stop.
///
/// # Returns
/// How many bytes it took.
fn pour(mut screen: File, rest: Duration, end: Instant) -> usize {
    let mut printed = 0;
    for page in 0.. {
        let text: String = (0..LINES)
            .map(|line| {
                let colour = FIRST_COLOUR + line % COLOURS;
                format!(
                    "\x1b[{colour}m{page:07} {line:02} the quick brown fox jumps over the lazy dog\x1b[m\r\n"
                )
            })
            .collect();
        if Instant::now() >= end || screen.write_all(text.as_bytes()).is_err() {
            break;
        }
        printed += text.len();
        thread::sleep(rest);
    }
    printed
}
