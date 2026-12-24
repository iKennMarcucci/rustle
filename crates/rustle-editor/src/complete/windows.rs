use rustle_shell::{ShellKind, typed_words};

use super::words::{Line, Quote, Word};
use super::{Commands, Kind};

const POWERSHELL_SPECIAL: &str =
    "'\"`$,;(){}|&<>\u{2018}\u{2019}\u{201a}\u{201b}\u{201c}\u{201d}\u{201e}";
const POWERSHELL_FIRST: &str = "@#";
const POWERSHELL_SINGLE: &str = "'\u{2018}\u{2019}\u{201a}\u{201b}";
const POWERSHELL_DOUBLE: &str = "\"`$\u{201c}\u{201d}\u{201e}";
const CMD_SPECIAL: &str = "&|<>()^,;=\"";
const HOME: [&str; 2] = ["~/", "~\\"];
const LITERAL_PATHS: [&str; 2] = ["-LiteralPath", "-lp"];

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
/// Its text, and the quote that is still open.
fn unquote(kind: ShellKind, raw: &str) -> (String, Option<Quote>) {
    let (escape, inside) = match kind {
        ShellKind::PowerShell => ('`', true),
        _ => ('^', false),
    };
    let mut text = String::new();
    let mut open = None;
    let mut characters = raw.chars().peekable();
    while let Some(character) = characters.next() {
        let quote = match character {
            '"' => Some(Quote::Double),
            '\'' if inside => Some(Quote::Single),
            _ => None,
        };
        let escapes =
            character == escape && (open.is_none() || (inside && open == Some(Quote::Double)));
        if escapes {
            characters.next_if_eq(&'\n');
            text.extend(characters.next());
        } else if quote.is_none() || (open.is_some() && open != quote) {
            text.push(character);
        } else if open.is_none() {
            open = quote;
        } else if characters.next_if_eq(&character).is_some() {
            text.push(character);
        } else {
            open = None;
        }
    }
    (text, open)
}

/// Tells whether the command being typed reads brackets in a path as wildcards, as PowerShell's own cmdlets do.
///
/// # Arguments
/// * `words` - The finished words of the command.
/// * `commands` - The names the shell can run.
///
/// # Returns
/// True for a cmdlet and an alias of one, except after `-LiteralPath`.
pub fn reads_wildcards(words: &[Word], commands: &Commands) -> bool {
    let find = |name: &str| {
        commands
            .entries()
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case(name))
    };
    let command = words
        .iter()
        .find(|word| !word.redirect)
        .and_then(|word| find(&word.text));
    let target = match command.map(|entry| (entry.kind, entry.detail.as_deref())) {
        Some((Kind::Alias, Some(value))) => find(value),
        _ => command,
    };
    let literal = words.last().is_some_and(|word| {
        LITERAL_PATHS
            .iter()
            .any(|name| word.text.eq_ignore_ascii_case(name))
    });
    !literal && target.is_some_and(|entry| entry.kind == Kind::Builtin)
}

/// Protects the brackets of a path from a cmdlet that reads them as wildcards.
///
/// # Arguments
/// * `path` - The path.
///
/// # Returns
/// The path with a backtick before each bracket.
pub fn without_wildcards(path: &str) -> String {
    path.replace('[', "`[").replace(']', "`]")
}

/// Undoes what [`without_wildcards`] does.
///
/// # Arguments
/// * `path` - The path as typed for a cmdlet.
///
/// # Returns
/// The path as the disk knows it.
pub fn literal_path(path: &str) -> String {
    path.replace("`[", "[").replace("`]", "]")
}

/// Writes a value so PowerShell or cmd reads it back unchanged, in the word's quoting style.
///
/// # Arguments
/// * `kind` - The shell family.
/// * `value` - The value.
/// * `style` - The quote the user left open, if any.
/// * `close` - Whether the word ends here; if not, only the user's own quote stays open.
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
/// * `style` - The quote the user left open, if any.
/// * `close` - Whether the word ends here.
///
/// # Returns
/// The PowerShell text, with backticks instead of quotes when a word without quotes goes on.
fn powershell(value: &str, style: Option<Quote>, close: bool) -> String {
    let home = HOME.iter().find(|home| value.starts_with(**home));
    let (home, rest) = value.split_at(home.map_or(0, |home| home.len()));
    let special = |(at, character): (usize, char)| {
        character.is_whitespace()
            || POWERSHELL_SPECIAL.contains(character)
            || (at == 0 && home.is_empty() && POWERSHELL_FIRST.contains(character))
    };
    let (quote, protected, escape) = match style {
        None if !rest.char_indices().any(special) => return value.to_string(),
        None if !close => {
            let mut out = home.to_string();
            for (at, character) in rest.char_indices() {
                out.extend(special((at, character)).then_some('`'));
                out.push(character);
            }
            return out;
        }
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
/// * `style` - The quote the user left open, if any.
/// * `close` - Whether the word ends here.
///
/// # Returns
/// The cmd text, whose quotes a word that goes on may follow; a last `\` is doubled so that programs do not take the closing quote for text.
fn cmd(value: &str, style: Option<Quote>, close: bool) -> String {
    let special = value
        .chars()
        .any(|c| c.is_whitespace() || CMD_SPECIAL.contains(c));
    if style.is_none() && !special {
        return value.to_string();
    }
    let mut out = format!("\"{}", value.replace('"', "\"\""));
    if close || style.is_none() {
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
