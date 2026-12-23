use rustle_shell::{ShellKind, typed_words};

use super::words::{Line, Quote, Word};

const POWERSHELL_SPECIAL: &str =
    "'\"`$,;(){}|&<>\u{2018}\u{2019}\u{201a}\u{201b}\u{201c}\u{201d}\u{201e}";
const POWERSHELL_FIRST: &str = "@#";
const POWERSHELL_SINGLE: &str = "'\u{2018}\u{2019}\u{201a}\u{201b}";
const POWERSHELL_DOUBLE: &str = "\"`$\u{201c}\u{201d}\u{201e}";
const CMD_SPECIAL: &str = "&|<>()^,;=\"";
const HOME: [&str; 2] = ["~/", "~\\"];

/// Splits the PowerShell or cmd command being typed into words, up to the cursor.
///
/// # Arguments
/// * `kind` - The shell family.
/// * `text` - The editor text.
/// * `cursor` - The caret's byte offset.
///
/// # Returns
/// The finished words of the current command and the word under the cursor, or `None` where no command is typed.
pub fn split(kind: ShellKind, text: &str, cursor: usize) -> Option<Line> {
    let before = text.get(..cursor)?;
    let mut words: Vec<Word> = typed_words(before, kind)?
        .into_iter()
        .map(|word| {
            let (text, quote) = unquote(kind, &before[word.range.clone()]);
            Word {
                text,
                range: word.range,
                quote,
                redirect: word.file,
            }
        })
        .collect();
    let current = words
        .pop_if(|word| word.range.end == cursor)
        .unwrap_or_else(|| Word {
            text: String::new(),
            range: cursor..cursor,
            quote: None,
            redirect: false,
        });
    Some(Line { words, current })
}

/// Removes the quotes and escapes of a typed word.
///
/// # Arguments
/// * `kind` - The shell family.
/// * `raw` - The word as typed, perhaps with its last quote still open.
///
/// # Returns
/// Its text, and the quote that is open or that it started with.
fn unquote(kind: ShellKind, raw: &str) -> (String, Option<Quote>) {
    let (escape, inside) = match kind {
        ShellKind::PowerShell => ('`', true),
        _ => ('^', false),
    };
    let mut text = String::new();
    let mut leading = None;
    let mut open = None;
    let mut characters = raw.char_indices().peekable();
    while let Some((at, character)) = characters.next() {
        let quote = match character {
            '"' => Some(Quote::Double),
            '\'' if inside => Some(Quote::Single),
            _ => None,
        };
        let escapes =
            character == escape && (open.is_none() || (inside && open == Some(Quote::Double)));
        if escapes {
            characters.next_if(|(_, joined)| *joined == '\n');
            text.extend(characters.next().map(|(_, protected)| protected));
        } else if quote.is_none() || (open.is_some() && open != quote) {
            text.push(character);
        } else if open.is_none() {
            open = quote;
            if at == 0 {
                leading = quote;
            }
        } else if characters.next_if(|(_, next)| *next == character).is_some() {
            text.push(character);
        } else {
            open = None;
        }
    }
    (text, open.or(leading))
}

/// Writes a value so PowerShell or cmd reads it back unchanged, in the word's quoting style.
///
/// # Arguments
/// * `kind` - The shell family.
/// * `value` - The value.
/// * `style` - The quote the word opened with, if any.
/// * `close` - Whether to close the quote.
///
/// # Returns
/// The shell text; cmd still replaces a `%NAME%` in it, which nothing prevents on its command line.
pub fn quote(kind: ShellKind, value: &str, style: Option<Quote>, close: bool) -> String {
    match kind {
        ShellKind::PowerShell => powershell(value, style, close),
        _ => cmd(value, style, close),
    }
}

/// Quotes a value for PowerShell, leaving `~` outside so that it still means the home folder.
///
/// # Arguments
/// * `value` - The value.
/// * `style` - The quote the word opened with, if any.
/// * `close` - Whether to close the quote.
///
/// # Returns
/// The PowerShell text.
fn powershell(value: &str, style: Option<Quote>, close: bool) -> String {
    let home = HOME.iter().find(|home| value.starts_with(**home));
    let (home, rest) = value.split_at(home.map_or(0, |home| home.len()));
    let special = rest
        .chars()
        .any(|c| c.is_whitespace() || POWERSHELL_SPECIAL.contains(c))
        || (home.is_empty() && rest.starts_with(|c| POWERSHELL_FIRST.contains(c)));
    let (quote, protected, escape) = match style {
        None if !special => return value.to_string(),
        Some(Quote::Double) => ('"', POWERSHELL_DOUBLE, Some('`')),
        None | Some(Quote::Single) => ('\'', POWERSHELL_SINGLE, None),
    };
    let mut out = format!("{home}{quote}");
    for character in rest.chars() {
        if protected.contains(character) {
            out.push(escape.unwrap_or(character));
        }
        out.push(character);
    }
    out.extend(close.then_some(quote));
    out
}

/// Quotes a value for cmd.
///
/// # Arguments
/// * `value` - The value.
/// * `style` - The quote the word opened with, if any.
/// * `close` - Whether to close the quote.
///
/// # Returns
/// The cmd text; a last `\` is doubled so that programs do not take the closing quote for text.
fn cmd(value: &str, style: Option<Quote>, close: bool) -> String {
    let special = value
        .chars()
        .any(|c| c.is_whitespace() || CMD_SPECIAL.contains(c));
    if style.is_none() && !special {
        return value.to_string();
    }
    let mut out = format!("\"{}", value.replace('"', "\"\""));
    if close {
        out.push_str(if value.ends_with('\\') { "\\\"" } else { "\"" });
    }
    out
}

/// Adds the call operator PowerShell needs in front of a quoted command.
///
/// # Arguments
/// * `before` - The text before the command word.
/// * `insert` - What the suggestion inserts.
///
/// # Returns
/// The text with `& ` in front when it starts with a quote and no operator runs it yet.
pub fn invoked(before: &str, insert: String) -> String {
    let before = before.trim_end();
    let runs = before.ends_with('.') || (before.ends_with('&') && !before.ends_with("&&"));
    if runs || !insert.starts_with(['\'', '"']) {
        return insert;
    }
    format!("& {insert}")
}
