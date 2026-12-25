#![allow(unsafe_code)]

use std::collections::VecDeque;
use std::io::{Error, Result};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::time::Duration;

use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_WINDOW_INPUT,
    GetConsoleScreenBufferInfo, INPUT_RECORD, KEY_EVENT, PeekConsoleInputW, ReadConsoleInputW,
    SetConsoleMode, WINDOW_BUFFER_SIZE_EVENT,
};
use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};

use crate::console;
use crate::scanner::encode_hex;
use crate::screen::{CLEAR, RESET};

const RECORDS: usize = 2048;
const LONGEST_SLEEP: u64 = 80;
const SLEEP_STEPS_PER_MILLISECOND: u64 = 8;
const CODE_PAGE: u32 = 65001;
const SUBSHELL_TIME: Duration = Duration::from_secs(1);

struct Input {
    input: OwnedHandle,
    output: OwnedHandle,
    ahead: VecDeque<u8>,
    ready: bool,
    size: (i16, i16),
}

impl Input {
    /// Opens the console's input as the runtime does for a program that reads single keys.
    ///
    /// # Returns
    /// The reader.
    ///
    /// # Errors
    /// Returns the system error.
    fn open() -> Result<Self> {
        let input = console::open("CONIN$")?;
        let mode = ENABLE_WINDOW_INPUT | ENABLE_VIRTUAL_TERMINAL_INPUT;
        if unsafe { SetConsoleMode(input.as_raw_handle(), mode) } == 0 {
            return Err(Error::last_os_error());
        }
        let mut reader = Self {
            input,
            output: console::open("CONOUT$")?,
            ahead: VecDeque::new(),
            ready: false,
            size: (0, 0),
        };
        reader.learn_size();
        Ok(reader)
    }

    /// Reads the size of the window, as `fillin` does before each `select` and each wait of `read`.
    ///
    /// # Returns
    /// True when it is another one.
    fn learn_size(&mut self) -> bool {
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        unsafe { GetConsoleScreenBufferInfo(self.output.as_raw_handle(), &mut info) };
        let window = info.srWindow;
        let size = (
            window.Right - window.Left + 1,
            window.Bottom - window.Top + 1,
        );
        std::mem::replace(&mut self.size, size) != size
    }

    /// Goes through the waiting events like `process_input_message` of runtime 3.6.10.
    ///
    /// # Arguments
    /// * `wanted` - How many bytes `read` wants, 0 for `select`, which leaves keys where they are.
    ///
    /// # Returns
    /// True when a new size ended it; for `select` every key before that size is thrown away with it.
    fn process(&mut self, wanted: usize) -> bool {
        let mut records: Vec<INPUT_RECORD> = vec![unsafe { std::mem::zeroed() }; RECORDS];
        let mut count = 0;
        let most = u32::try_from(RECORDS).unwrap_or(0);
        let handle = self.input.as_raw_handle();
        unsafe { PeekConsoleInputW(handle, records.as_mut_ptr(), most, &mut count) };
        let (mut done, mut bytes, mut resized, mut keys) = (0, 0, false, false);
        for record in &records[..usize::try_from(count).unwrap_or(0)] {
            done += 1;
            match u32::from(record.EventType) {
                KEY_EVENT => {
                    let key = unsafe { record.Event.KeyEvent };
                    let unit = unsafe { key.uChar.UnicodeChar };
                    let Some(character) = char::from_u32(u32::from(unit)) else {
                        continue;
                    };
                    if key.bKeyDown == 0 || unit == 0 {
                        continue;
                    }
                    let mut buffer = [0; 4];
                    let text = character.encode_utf8(&mut buffer);
                    bytes += text.len();
                    self.ahead.extend(text.bytes());
                    self.ready = true;
                    keys = true;
                }
                WINDOW_BUFFER_SIZE_EVENT if self.learn_size() => {
                    resized = true;
                    break;
                }
                _ => {}
            }
            if wanted > 0 && bytes >= wanted {
                break;
            }
        }
        if wanted == 0 {
            self.ahead.clear();
        }
        if done > 0 && (wanted > 0 || resized || !keys) {
            unsafe { ReadConsoleInputW(handle, records.as_mut_ptr(), done, &mut count) };
        }
        resized
    }

    /// Waits for a key like `select`, looking less and less often.
    fn select(&mut self) {
        self.learn_size();
        let mut sleep = 0;
        while !self.ready && self.ahead.is_empty() {
            if unsafe { WaitForSingleObject(self.input.as_raw_handle(), 0) } == 0 {
                self.process(0);
                continue;
            }
            std::thread::sleep(Duration::from_millis(sleep / SLEEP_STEPS_PER_MILLISECOND));
            sleep = LONGEST_SLEEP.min(sleep + 1);
        }
    }

    /// Reads one byte like `read` after a `select`.
    ///
    /// # Returns
    /// The byte.
    fn read(&mut self) -> u8 {
        loop {
            while !self.ready && self.ahead.is_empty() {
                self.learn_size();
                unsafe { WaitForSingleObject(self.input.as_raw_handle(), INFINITE) };
                self.process(1);
            }
            let byte = self.ahead.pop_front();
            self.ready = !self.ahead.is_empty();
            if let Some(byte) = byte {
                return byte;
            }
        }
    }
}

/// Stands in for a Git Bash with runtime 3.6.10: reads lines the way it does and runs `echo`.
///
/// # Arguments
/// * `blocks` - True to print Rustle's markers, false to show the keys like a plain shell.
///
/// # Errors
/// Returns the system error.
pub fn shell(blocks: bool) -> Result<()> {
    let nonce = std::env::var("RUSTLE_NONCE").unwrap_or_default();
    let mark = |kind: char, text: &str| {
        let payload = encode_hex(text.as_bytes());
        format!("\x1b]7777;{nonce};{kind};{payload}\x07")
    };
    let mut keys = Input::open()?;
    console::prepare(&keys.output, CODE_PAGE, false);
    let prompt = if blocks {
        format!("{}{}{CLEAR}", mark('P', "/"), mark('B', ""))
    } else {
        "$ ".to_string()
    };
    if blocks {
        console::write(&keys.output, (mark('R', "bash") + CLEAR).as_bytes())?;
    }
    console::write(&keys.output, prompt.as_bytes())?;
    let mut line = Vec::new();
    loop {
        keys.select();
        match keys.read() {
            b'~' => line.clear(),
            b'\r' => {
                let text = String::from_utf8_lossy(&line).into_owned();
                let inside = in_subshell(&text);
                if blocks {
                    console::write(&keys.output, mark('A', "").as_bytes())?;
                }
                if inside.is_some() {
                    std::thread::sleep(SUBSHELL_TIME);
                }
                let said = echo(inside.unwrap_or(&text)).unwrap_or_default();
                let ended = mark('D', "0") + RESET + CLEAR + &prompt;
                let answer = match (blocks, inside) {
                    (true, None) => format!("{}{CLEAR}{said}\r\n{ended}", mark('C', &text)),
                    (true, Some(_)) => format!("{said}\r\n{}{CLEAR}{ended}", mark('E', &text)),
                    (false, _) => format!("\r\n{said}\r\n{prompt}"),
                };
                console::write(&keys.output, answer.as_bytes())?;
                line.clear();
            }
            byte => {
                line.push(byte);
                if !blocks {
                    console::write(&keys.output, &[byte])?;
                }
            }
        }
    }
}

/// Finds what a line of the check runs in a subshell, whose start bash tells to nobody.
///
/// # Arguments
/// * `line` - The line, such as `(sleep 1; echo r1)`.
///
/// # Returns
/// The command after the sleep, or `None` for a line without a subshell.
fn in_subshell(line: &str) -> Option<&str> {
    line.strip_prefix("(sleep 1; ")?.strip_suffix(')')
}

/// Runs the only command the stand-in knows.
///
/// # Arguments
/// * `line` - The line, such as `echo r$((1+2))`.
///
/// # Returns
/// What bash would print, or `None` for another command.
fn echo(line: &str) -> Option<String> {
    let text = line.strip_prefix("echo ")?;
    let sum = text.split_once("$((").and_then(|(before, rest)| {
        let (sum, after) = rest.split_once("))")?;
        let total: usize = sum.split('+').flat_map(str::parse::<usize>).sum();
        Some(format!("{before}{total}{after}"))
    });
    Some(sum.unwrap_or_else(|| text.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stand_in_adds_like_bash() {
        assert_eq!(echo("echo r7").as_deref(), Some("r7"));
        assert_eq!(echo("echo r$((7+10000))_").as_deref(), Some("r10007_"));
        assert_eq!(echo("cho r7"), None);
        assert_eq!(in_subshell("(sleep 1; echo r7)"), Some("echo r7"));
        assert_eq!(in_subshell("echo r7"), None);
    }
}
