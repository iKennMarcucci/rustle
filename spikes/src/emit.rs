use std::io::{Result, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::console;
use crate::stream::{self, Step};

pub const FULL_SCREEN: &str =
    "\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[?1h\x1b=\x1b[?25l\x1b[31mfull screen";
pub const LONG_LINE: usize = 74;
const TABBED: &str = "a       b";
pub const UNFINISHED: &str = "50 %";
pub const SAMPLES: [(&str, &str); 16] = [
    ("accent as a separate character", "e\u{301}x"),
    ("heart, text form", "\u{2764}x"),
    ("heart, emoji form", "\u{2764}\u{fe0f}x"),
    (
        "family of three",
        "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}x",
    ),
    ("flag", "\u{1f1e8}\u{1f1f4}x"),
    ("skin tone", "\u{1f44d}\u{1f3fd}x"),
    ("keycap", "1\u{fe0f}\u{20e3}x"),
    ("box drawing and signs", "\u{2500}\u{b1}\u{a7}\u{b0}\u{d7}x"),
    ("soft hyphen", "a\u{ad}bx"),
    ("zero width space", "a\u{200b}bx"),
    ("Thai", "\u{e01}\u{e33}x"),
    ("Devanagari", "\u{915}\u{94d}\u{937}\u{93f}x"),
    ("Arabic", "\u{633}\u{644}\u{627}\u{645}x"),
    ("emoji of 2024", "\u{1fae9}x"),
    ("Nerd Font symbols", "\u{e0b0}\u{f0001}x"),
    ("narrow katakana", "\u{ff71}\u{ff72}\u{ff73}x"),
];

/// Runs one of the small programs the checks start inside a pane.
///
/// # Arguments
/// * `args` - The program's name and its arguments.
///
/// # Returns
/// The exit code.
///
/// # Errors
/// Returns the console's error.
pub fn run(args: &[String]) -> Result<i32> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["order", seed, count, code_page, newlines] => order(
            number(seed),
            number(count),
            number(code_page),
            newlines == "raw",
        )?,
        ["lines", from, to, pause] => lines(number(from), number(to), number(pause)),
        ["api", id] => api(id)?,
        ["full", path] => {
            std::fs::write(path, std::process::id().to_string())?;
            print_vt(FULL_SCREEN)?;
            std::thread::sleep(Duration::from_secs(60));
        }
        ["mixed", id] => mixed(id)?,
        ["sample", number] => sample(self::number(number))?,
        ["late", pause, text] => {
            std::thread::sleep(Duration::from_millis(number(pause)));
            print_vt(if text == "line" { "late\n" } else { UNFINISHED })?;
        }
        ["sleep", pause] => std::thread::sleep(Duration::from_millis(number(pause))),
        ["pager", rows] => pager(number(rows))?,
        ["key", limit, enough] => keys(number(limit), number(enough))?,
        ["listen", mode] => console::listen(mode == "vt")?,
        ["vt", "off"] => console::turn_vt_off()?,
        _ => return Ok(2),
    }
    Ok(0)
}

/// Parses a number an argument gives.
///
/// # Arguments
/// * `text` - The digits.
///
/// # Returns
/// The number, or its default when it is not one.
fn number<T: std::str::FromStr + Default>(text: &str) -> T {
    text.parse().unwrap_or_default()
}

/// Writes text to the console with VT output on, in one call.
///
/// # Arguments
/// * `text` - The text.
///
/// # Errors
/// Returns the console's error.
fn print_vt(text: &str) -> Result<()> {
    console::with_vt(|output| console::write(output, text.as_bytes()))
}

/// Writes the planned stream: numbered markers with text, sequences, console calls and git between them.
///
/// # Arguments
/// * `seed` - The plan's seed.
/// * `count` - How many groups.
/// * `code_page` - The console output code page.
/// * `raw` - True to keep LF as it is.
///
/// # Errors
/// Returns the console's error.
fn order(seed: u64, count: usize, code_page: u32, raw: bool) -> Result<()> {
    let output = console::open("CONOUT$")?;
    console::prepare(&output, code_page, raw);
    for (number, group) in stream::plan(seed, count).iter().enumerate() {
        console::write(&output, &stream::marker(number))?;
        for step in &group.steps {
            match step {
                Step::Bytes(bytes) => {
                    let (head, tail) = bytes.split_at(number % (bytes.len() + 1));
                    for part in [head, tail].into_iter().filter(|part| !part.is_empty()) {
                        console::write(&output, part)?;
                    }
                }
                Step::Text(text) => console::write_text(&output, text),
                Step::Coloured(attribute, text) => {
                    console::write_coloured(&output, *attribute, text);
                }
                Step::Legacy(text) => {
                    console::turn_vt_off()?;
                    console::write_text(&output, text);
                    console::prepare(&output, code_page, raw);
                }
                Step::AskCursor => {
                    console::cursor(&output);
                }
                Step::Move(column, row) => console::move_cursor(&output, (*column, *row)),
                Step::Title(title) => console::title(title),
                Step::Git => {
                    git_command().stdin(Stdio::null()).status()?;
                    console::prepare(&output, code_page, raw);
                }
            }
        }
    }
    console::write(&output, &stream::marker(count))
}

/// Builds the git command of the plan.
///
/// # Returns
/// The command, run in the current folder.
pub fn git_command() -> Command {
    let mut command = Command::new("git");
    command.args([
        "--no-pager",
        "-c",
        "color.ui=always",
        "log",
        "--oneline",
        "--no-decorate",
        "-n",
        "3",
    ]);
    command
}

/// Prints numbered lines, some longer than a narrow window.
///
/// # Arguments
/// * `from` - The first number.
/// * `to` - The last number.
/// * `pause` - Milliseconds between lines.
fn lines(from: usize, to: usize, pause: u64) {
    let mut output = std::io::stdout();
    for number in from..=to {
        let _ = writeln!(output, "{}", numbered(number));
        let _ = output.flush();
        std::thread::sleep(Duration::from_millis(pause));
    }
}

/// Builds the text of a numbered line.
///
/// # Arguments
/// * `number` - The number.
///
/// # Returns
/// A short line, or a long one for every third number.
pub fn numbered(number: usize) -> String {
    let mut text = format!("line {number:05}");
    if number.is_multiple_of(3) {
        text.push(' ');
        while text.len() < LONG_LINE {
            text.push(char::from(
                b'a' + u8::try_from(text.len() % 26).unwrap_or(0),
            ));
        }
    }
    text
}

/// Draws a small figure through the console API: colours, absolute moves and fills.
///
/// # Arguments
/// * `id` - A text to show.
///
/// # Errors
/// Returns the console's error.
fn api(id: &str) -> Result<()> {
    let output = console::open("CONOUT$")?;
    console::write_text(&output, &format!("api {id}\n\n\n"));
    let (_, bottom) = console::cursor(&output);
    console::move_cursor(&output, (0, bottom - 2));
    console::write_coloured(&output, 12, "coloured");
    console::fill(&output, (0, bottom - 1), '=', 12);
    console::move_cursor(&output, (0, bottom));
    console::write_text(&output, "done\n");
    Ok(())
}

/// Lists what `api` leaves on screen.
///
/// # Arguments
/// * `id` - The text given to it.
///
/// # Returns
/// The lines.
pub fn api_lines(id: &str) -> Vec<String> {
    vec![
        format!("api {id}"),
        "coloured".to_string(),
        "=".repeat(12),
        "done".to_string(),
    ]
}

/// Prints a text whose width terminals count in different ways.
///
/// # Arguments
/// * `number` - Its place in `SAMPLES`.
///
/// # Errors
/// Returns the console's error.
fn sample(number: usize) -> Result<()> {
    let output = console::open("CONOUT$")?;
    console::write_text(&output, SAMPLES.get(number).map_or("", |sample| sample.1));
    Ok(())
}

/// Prints what a screen can get wrong: scrolled rows, wrapped lines, wide characters and colours.
///
/// # Arguments
/// * `id` - A text to show.
///
/// # Errors
/// Returns the console's error.
fn mixed(id: &str) -> Result<()> {
    console::with_vt(|output| {
        for (number, line) in mixed_lines(id).iter().enumerate() {
            let line = if line == TABBED { "a\tb" } else { line };
            let end = if line.starts_with("end") { "" } else { "\n" };
            let colour = 31 + number % 6;
            console::write_text(output, &format!("\x1b[{colour}m{line}\x1b[m{end}"));
        }
        Ok(())
    })
}

/// Lists what `mixed` leaves in a block.
///
/// # Arguments
/// * `id` - The text given to it.
///
/// # Returns
/// The lines; the last one has no line break.
pub fn mixed_lines(id: &str) -> Vec<String> {
    let mut lines: Vec<String> = (1..=20).map(|row| format!("row {row} of {id}")).collect();
    lines.extend([
        "漢字 かな 한글 ñandú café € 🙂 🚀".to_string(),
        format!("{}wrapped", "wrapped ".repeat(24)),
        format!("x{}", "漢".repeat(75)),
        TABBED.to_string(),
        format!("end {id} 漢"),
    ]);
    lines
}

/// Prints rows, shows a full screen until a key is pressed, and leaves it.
///
/// # Arguments
/// * `rows` - How many rows to print first.
///
/// # Errors
/// Returns the console's error.
fn pager(rows: usize) -> Result<()> {
    lines(1, rows, 0);
    print_vt("\x1b[?1049h\x1b[Hfull screen")?;
    console::keys(Duration::from_secs(30), 1)?;
    print_vt("\x1b[?1049l")
}

/// Prints the keys that arrive during a time.
///
/// # Arguments
/// * `limit` - Milliseconds.
/// * `enough` - Stop after this many.
///
/// # Errors
/// Returns the console's error.
fn keys(limit: u64, enough: usize) -> Result<()> {
    let found = console::keys(Duration::from_millis(limit), enough)?;
    if found.is_empty() {
        println!("no key");
    }
    for (key, unit, modifiers) in found {
        println!("key {key} unit {unit} modifiers {}", modifiers & 0x1f);
    }
    Ok(())
}
