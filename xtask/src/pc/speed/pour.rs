#![allow(unsafe_code)]

use std::fs::File;
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Console::{
    CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_PROCESSED_OUTPUT,
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT, ENABLE_WRAP_AT_EOL_OUTPUT,
    GetConsoleMode, GetConsoleOutputCP, GetConsoleScreenBufferInfo, SetConsoleOutputCP,
};

use super::super::desktop::failed;
use super::super::load::{console, listen, set_mode, stamped};
use crate::util::{XResult, io_context};

pub const START: &str = "start ";
pub const END: &str = "end";
pub const ENDLESS: &str = "endless";
pub const LAST: &str = "the last line of the flood";
pub const TEXTS: [&str; 5] = ["plain", "coloured", "long", "wide", "wrapped"];
const UTF_8: u32 = 65001;
const PAGE: usize = 2_000_000;
const PIECE: usize = 64 * 1024;
const MEGABYTE: usize = 1_000_000;
const FIRST_COLOUR: usize = 31;
const COLOURS: usize = 6;
const WORDS: usize = 8;
const LONG_WORDS: usize = 400;
const WIDE_WORDS: usize = 12;
const LONGEST: Duration = Duration::from_secs(600);

/// Prints a flood and notes when it began and when the console had taken all of it, keeping the keys typed meanwhile.
///
/// # Arguments
/// * `notes` - The file for the notes.
/// * `megabytes` - How much, or `endless` to print until somebody stops it.
/// * `text` - One of `TEXTS`.
///
/// # Errors
/// Returns an error without a console or when the notes cannot be written.
pub fn run(notes: &Path, megabytes: &str, text: &str) -> XResult<()> {
    let pieces = pieces(&page(text)?);
    let mut output = console("CONOUT$")?;
    let screen = HANDLE(output.as_raw_handle());
    let mut before = CONSOLE_MODE(0);
    unsafe { GetConsoleMode(screen, &mut before) }.map_err(failed("read the console's mode"))?;
    set_mode(
        screen,
        ENABLE_PROCESSED_OUTPUT | ENABLE_WRAP_AT_EOL_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    )?;
    let begun = format!("{START}{}", grid(screen)?);
    let file = Arc::new(File::create(notes).map_err(io_context("create the notes"))?);
    let noting = Arc::clone(&file);
    let note = move |event: &str| {
        noting.as_ref().write_all(stamped(event).as_bytes()).ok();
    };
    if megabytes == ENDLESS {
        note(&begun);
        return pour(&mut output, pieces.iter().cycle());
    }
    let megabytes: usize = (megabytes.parse())
        .map_err(|error| format!("{megabytes} is not a number of megabytes: {error}"))?;
    let page: usize = pieces.iter().map(Vec::len).sum();
    let count = (megabytes * MEGABYTE).div_ceil(page) * pieces.len();
    let input = console("CONIN$")?;
    let keyboard = HANDLE(input.as_raw_handle());
    let (mut mode, code_page) = (CONSOLE_MODE(0), unsafe { GetConsoleOutputCP() });
    unsafe { GetConsoleMode(keyboard, &mut mode) }.map_err(failed("read the console's mode"))?;
    set_mode(keyboard, ENABLE_WINDOW_INPUT)?;
    unsafe { SetConsoleOutputCP(UTF_8) }.map_err(failed("choose the code page"))?;
    let (keys, answers) = (note.clone(), console("CONOUT$")?);
    thread::spawn(move || {
        let keyboard = HANDLE(input.as_raw_handle());
        listen(keyboard, &keys, Some(answers), Instant::now() + LONGEST)
    });
    note(&begun);
    pour(&mut output, pieces.iter().cycle().take(count))?;
    pour(&mut output, [format!("{LAST}\r\n").into_bytes()].iter())?;
    note(END);
    pour(
        &mut output,
        [b"\x1b]2;the flood is over\x07".to_vec()].iter(),
    )?;
    unsafe { SetConsoleOutputCP(code_page) }.map_err(failed("give the code page back"))?;
    set_mode(HANDLE(console("CONIN$")?.as_raw_handle()), mode)?;
    set_mode(screen, before)
}

/// Writes pieces of text to the console, one after another.
///
/// # Arguments
/// * `output` - The console's output.
/// * `pieces` - The pieces.
///
/// # Errors
/// Returns an error when the console is gone.
fn pour<'a>(output: &mut File, mut pieces: impl Iterator<Item = &'a Vec<u8>>) -> XResult<()> {
    pieces
        .try_for_each(|piece| output.write_all(piece))
        .map_err(io_context("write to the console"))
}

/// Reads the size of the console.
///
/// # Arguments
/// * `screen` - The console's output.
///
/// # Returns
/// Columns and rows, such as `80x24`.
///
/// # Errors
/// Returns the Windows error.
fn grid(screen: HANDLE) -> XResult<String> {
    let mut facts = CONSOLE_SCREEN_BUFFER_INFO::default();
    unsafe { GetConsoleScreenBufferInfo(screen, &mut facts) }
        .map_err(failed("measure the console"))?;
    let window = facts.srWindow;
    let (columns, rows) = (
        window.Right - window.Left + 1,
        window.Bottom - window.Top + 1,
    );
    Ok(format!("{columns}x{rows}"))
}

/// Writes some megabytes of numbered lines.
///
/// # Arguments
/// * `text` - One of `TEXTS`.
///
/// # Returns
/// The lines.
///
/// # Errors
/// Returns an error for another text.
fn page(text: &str) -> XResult<Vec<String>> {
    let line = match text {
        "plain" => plain,
        "coloured" => coloured,
        "long" => long,
        "wide" => wide,
        "wrapped" => wrapped,
        _ => return Err(format!("{text} is not one of {}", TEXTS.join(", "))),
    };
    let mut written = 0;
    Ok((1..)
        .map(line)
        .take_while(|line| {
            let fits = written < PAGE;
            written += line.len();
            fits
        })
        .collect())
}

/// Writes a line as programs log them.
///
/// # Arguments
/// * `number` - The line's number.
///
/// # Returns
/// The line.
fn plain(number: usize) -> String {
    format!("{number:07} the quick brown fox jumps over the lazy dog and runs away\r\n")
}

/// Writes a line whose words all have a colour of their own.
///
/// # Arguments
/// * `number` - The line's number.
///
/// # Returns
/// The line.
fn coloured(number: usize) -> String {
    let words: String = (0..WORDS)
        .map(|word| {
            let (bold, colour) = (word % 2, FIRST_COLOUR + (number + word) % COLOURS);
            format!(
                "\x1b[{bold};{colour}m{:03}word\x1b[m ",
                number * word % 1000
            )
        })
        .collect();
    format!("{words}\r\n")
}

/// Writes a line that wraps many times.
///
/// # Arguments
/// * `number` - The line's number.
///
/// # Returns
/// The line.
fn long(number: usize) -> String {
    let words: String = (0..LONG_WORDS)
        .map(|word| format!("{:04} ", number * word % 10_000))
        .collect();
    format!("{number:07} {words}\r\n")
}

/// Writes a line with accents, wide characters and emoji.
///
/// # Arguments
/// * `number` - The line's number.
///
/// # Returns
/// The line.
fn wide(number: usize) -> String {
    format!("{number:07} 漢字 かな 한글 ñandú café € 🙂 🚀 漢字 かな 한글\r\n")
}

/// Writes a line with wide characters that takes some rows.
///
/// # Arguments
/// * `number` - The line's number.
///
/// # Returns
/// The line.
fn wrapped(number: usize) -> String {
    let words = "漢字 かな test 🙂 ".repeat(WIDE_WORDS);
    format!("{number:07} ✅ {words}\r\n")
}

/// Joins lines into the pieces that go to the console at once.
///
/// # Arguments
/// * `lines` - The lines.
///
/// # Returns
/// Pieces of whole lines, of 64 KB at most.
fn pieces(lines: &[String]) -> Vec<Vec<u8>> {
    let mut pieces: Vec<Vec<u8>> = Vec::new();
    for line in lines {
        match pieces.last_mut() {
            Some(piece) if piece.len() + line.len() <= PIECE => piece.extend(line.as_bytes()),
            _ => pieces.push(line.clone().into_bytes()),
        }
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_goes_to_the_console_in_pieces_of_whole_lines() {
        for text in TEXTS {
            let lines = page(text).unwrap();
            let pieces = pieces(&lines);
            assert!(
                pieces
                    .iter()
                    .all(|piece| piece.len() <= PIECE && piece.ends_with(b"\r\n"))
            );
            assert_eq!(pieces.concat(), lines.concat().into_bytes());
            let size = pieces.iter().map(Vec::len).sum::<usize>();
            assert!((PAGE..PAGE + PIECE).contains(&size), "{text}: {size}");
        }
        assert!(page("other").is_err());
    }
}
