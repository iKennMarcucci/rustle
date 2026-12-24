use rustle_shell::{CMD_BUILTINS, ShellKind, typed_words};

use super::words::{Line, Quote, Word};
use super::{Commands, Kind};

const POWERSHELL_SPECIAL: &str =
    "'\"`$,;(){}|&<>\u{2018}\u{2019}\u{201a}\u{201b}\u{201c}\u{201d}\u{201e}";
const POWERSHELL_FIRST: &str = "@#";
const POWERSHELL_FIRST_OF_PATH: &str = "@#-\u{2013}\u{2014}\u{2015}";
const POWERSHELL_SINGLE: &str = "'\u{2018}\u{2019}\u{201a}\u{201b}";
const POWERSHELL_DOUBLE: &str = "\"`$\u{201c}\u{201d}\u{201e}";
const CMD_SPECIAL: &str = "&|<>()^,;=+\"";
const HOME: [&str; 2] = ["~/", "~\\"];
const LITERAL_PATHS: [&str; 3] = ["-Destination", "-LiteralPath", "-lp"];
const LITERAL_COMMANDS: [&str; 2] = ["New-Item", "Start-Process"];
const WITH_DESTINATION: [&str; 2] = ["Copy-Item", "Move-Item"];
const HOME_VARIABLE: &str = "HOME";
const ENVIRONMENT: &str = "env:";
const ENDINGS: [&str; 5] = [".exe", ".com", ".cmd", ".bat", ".ps1"];
const START: &str = "start";
const START_VALUES: [&str; 3] = ["/affinity", "/d", "/node"];
const NO_TITLE: &str = "\"\" ";
const FOLDER_COMMANDS: [&str; 9] = [
    "cd",
    "chdir",
    "md",
    "mkdir",
    "push-location",
    "pushd",
    "rd",
    "rmdir",
    "set-location",
];
const DIFFERENT_ON_WINDOWS: [&str; 13] = [
    "find", "format", "help", "hostname", "klist", "more", "mount", "ping", "sort", "sudo", "time",
    "tree", "where",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expanded {
    Plain,
    Known(String),
    Unknown,
}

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

/// Replaces the variables cmd knows in a path; it leaves any other `%NAME%` as it is.
///
/// # Arguments
/// * `path` - The path.
/// * `value` - Reads a variable.
///
/// # Returns
/// The path cmd will see.
pub fn with_variables(path: &str, value: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some((before, after)) = rest.split_once('%') {
        out.push_str(before);
        let known = after
            .split_once('%')
            .and_then(|(name, after)| Some((value(name).filter(|_| !name.is_empty())?, after)));
        match known {
            Some((value, after)) => {
                out.push_str(&value);
                rest = after;
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out + rest
}

/// Replaces the variables of a word typed in PowerShell and reads it without its quotes.
///
/// # Arguments
/// * `raw` - The word as typed.
/// * `home` - What `$HOME` holds.
/// * `value` - Reads a variable of the environment.
///
/// # Returns
/// The text PowerShell will see, `Unknown` when it holds a variable or an expression that only the shell can work out.
pub fn with_powershell_variables(
    raw: &str,
    home: &str,
    value: &dyn Fn(&str) -> Option<String>,
) -> Expanded {
    let mut out = String::new();
    let mut open = None;
    let mut found = false;
    let mut rest = raw;
    while let Some(character) = rest.chars().next() {
        rest = &rest[character.len_utf8()..];
        let read = open != Some('\'');
        if character == '$' && read {
            if rest.starts_with('(') {
                return Expanded::Unknown;
            }
            if let Some((name, length)) = variable(rest) {
                let Some(known) = known(name, home, value) else {
                    return Expanded::Unknown;
                };
                out.extend(known.chars().flat_map(|letter| ['`', letter]));
                rest = &rest[length..];
                found = true;
                continue;
            }
        }
        out.push(character);
        if character == '`' && read {
            let escaped = rest.chars().next();
            out.extend(escaped);
            rest = &rest[escaped.map_or(0, char::len_utf8)..];
        } else if matches!(character, '\'' | '"') {
            if open.is_none() {
                open = Some(character);
            } else if open == Some(character) {
                open = None;
            }
        }
    }
    if found {
        Expanded::Known(unquote(ShellKind::PowerShell, &out).0)
    } else {
        Expanded::Plain
    }
}

/// Reads a variable of PowerShell that Rustle knows too.
///
/// # Arguments
/// * `name` - The name, with its drive if it has one.
/// * `home` - What `$HOME` holds.
/// * `value` - Reads a variable of the environment.
///
/// # Returns
/// The value, or `None` for a variable of the session.
fn known(name: &str, home: &str, value: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    if name.eq_ignore_ascii_case(HOME_VARIABLE) {
        return Some(home.to_string());
    }
    let (drive, name) = name.split_at_checked(ENVIRONMENT.len())?;
    drive
        .eq_ignore_ascii_case(ENVIRONMENT)
        .then(|| value(name))
        .flatten()
}

/// Reads the name of a variable after its `$`.
///
/// # Arguments
/// * `rest` - The text after the `$`.
///
/// # Returns
/// The name with its drive, and how many bytes it takes with its braces; `None` for a `$` that stands for itself.
fn variable(rest: &str) -> Option<(&str, usize)> {
    if let Some(braced) = rest.strip_prefix('{') {
        let name = braced.split_once('}')?.0;
        return Some((name, name.len() + 2));
    }
    let end = rest
        .find(|letter: char| !(letter.is_alphanumeric() || letter == '_' || letter == ':'))
        .unwrap_or(rest.len());
    (end > 0).then(|| (&rest[..end], end))
}

/// Finds what the first word of a command runs, following an alias of PowerShell.
///
/// # Arguments
/// * `words` - The finished words of the command.
/// * `commands` - The names the shell can run.
///
/// # Returns
/// The name and its kind, or `None` for an unknown name that does not look like one of a cmdlet.
fn command<'a>(words: &'a [Word], commands: &'a Commands) -> Option<(&'a str, Kind)> {
    let word = words.iter().find(|word| !word.redirect)?;
    let mut name = word.text.as_str();
    let mut entry = commands.named(name);
    if let Some(value) = entry
        .filter(|entry| entry.kind == Kind::Alias)
        .and_then(|entry| entry.detail.as_deref())
    {
        name = value;
        entry = commands.named(value);
    }
    match entry {
        Some(entry) => Some((&entry.name, entry.kind)),
        None => is_cmdlet(name).then_some((name, Kind::Builtin)),
    }
}

/// Tells whether a name looks like one of a cmdlet, which PowerShell reports a while after its first prompt.
///
/// # Arguments
/// * `name` - The name.
///
/// # Returns
/// True for a verb and a noun, as in `Get-Content`.
fn is_cmdlet(name: &str) -> bool {
    name.split_once('-').is_some_and(|(verb, noun)| {
        let letters = |part: &str| part.chars().all(|letter| letter.is_ascii_alphanumeric());
        !verb.is_empty() && !noun.is_empty() && letters(verb) && letters(noun)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Shell,
    Untitled,
    Program,
}

/// Tells who reads the word being typed, which decides how its last `\` and its quotes are written.
///
/// # Arguments
/// * `kind` - PowerShell or cmd.
/// * `text` - The editor text.
/// * `words` - The finished words of the command.
/// * `commands` - The names the shell can run.
///
/// # Returns
/// The shell itself, a program, or `start` of cmd while a word in quotes would be the title of its window.
pub fn target(kind: ShellKind, text: &str, words: &[Word], commands: &Commands) -> Target {
    if kind != ShellKind::Cmd {
        return match command(words, commands) {
            Some((_, kind)) if kind != Kind::Command => Target::Shell,
            _ => Target::Program,
        };
    }
    let mut words = words.iter().filter(|word| !word.redirect);
    let Some(command) = words.next() else {
        return Target::Shell;
    };
    let is = |known: &&str| known.eq_ignore_ascii_case(&command.text);
    if is(&START) {
        target_of_start(text, words)
    } else if CMD_BUILTINS.iter().any(is) {
        Target::Shell
    } else {
        Target::Program
    }
}

/// Tells who reads the word that follows some others after `start` of cmd.
///
/// # Arguments
/// * `text` - The editor text.
/// * `words` - The finished words after `start`.
///
/// # Returns
/// `Shell` for the value of an option and, behind a title, for what is started; `Program` for the arguments of that.
fn target_of_start<'a>(text: &str, mut words: impl Iterator<Item = &'a Word>) -> Target {
    let mut target = Target::Untitled;
    while let Some(word) = words.next() {
        let takes_value = START_VALUES
            .iter()
            .any(|option| option.eq_ignore_ascii_case(&word.text));
        if target == Target::Untitled && text[word.range.clone()].starts_with('"') {
            target = Target::Shell;
        } else if takes_value {
            if words.next().is_none() {
                return Target::Shell;
            }
        } else if !word.text.starts_with('/') {
            return Target::Program;
        }
    }
    target
}

/// Gives `start` of cmd an empty title before a name in quotes, which it would take for the title.
///
/// # Arguments
/// * `word` - The name as it goes into the line.
///
/// # Returns
/// The word, behind `""` when it starts with a quote.
pub fn untitled(word: String) -> String {
    if word.starts_with('"') {
        return format!("{NO_TITLE}{word}");
    }
    word
}

/// Tells whether the command being typed only takes folders.
///
/// # Arguments
/// * `words` - The finished words of the command.
/// * `commands` - The names the shell can run.
///
/// # Returns
/// True for the commands that change the folder, make one or remove one.
pub fn takes_folders(words: &[Word], commands: &Commands) -> bool {
    let typed = words.iter().find(|word| !word.redirect);
    let name = match command(words, commands) {
        Some((name, Kind::Builtin)) => Some(name),
        _ => typed.map(|word| word.text.as_str()),
    };
    name.is_some_and(|name| {
        FOLDER_COMMANDS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(name))
    })
}

/// Picks the spec name of a command word, unless Windows means something else by it.
///
/// # Arguments
/// * `word` - The command word, possibly a path.
/// * `commands` - The names the shell can run.
///
/// # Returns
/// The program's name without folder and ending, or `None` for what the shell runs itself and for the programs of Windows that only share their name.
pub fn spec_name(word: &str, commands: &Commands) -> Option<String> {
    let target = match commands.named(word) {
        Some(entry) if entry.kind == Kind::Alias => entry.detail.as_deref().filter(|value| {
            commands
                .named(value)
                .is_some_and(|entry| entry.kind == Kind::Command)
        })?,
        Some(entry) if entry.kind != Kind::Command => return None,
        _ => word,
    };
    let file = target.rsplit(['/', '\\']).next().unwrap_or(target);
    let stem = file
        .len()
        .checked_sub(ENDINGS[0].len())
        .and_then(|at| file.split_at_checked(at))
        .filter(|(_, ending)| {
            ENDINGS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(ending))
        })
        .map_or(file, |(stem, _)| stem);
    (!stem.is_empty() && !means_something_else(stem)).then(|| stem.to_string())
}

/// Tells whether a program of Windows shares its name with another one of Unix.
///
/// # Arguments
/// * `name` - The name without its ending.
///
/// # Returns
/// True for the ones whose options differ.
pub fn means_something_else(name: &str) -> bool {
    DIFFERENT_ON_WINDOWS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(name))
}

/// Tells whether the command being typed reads brackets in a path as wildcards, as most of PowerShell's own cmdlets do.
///
/// # Arguments
/// * `words` - The finished words of the command.
/// * `commands` - The names the shell can run.
///
/// # Returns
/// True for a cmdlet and an alias of one, except where it takes the path as it is: after `-LiteralPath`, where something goes to, and for what `New-Item` and `Start-Process` get.
pub fn reads_wildcards(words: &[Word], commands: &Commands) -> bool {
    let Some((name, Kind::Builtin)) = command(words, commands) else {
        return false;
    };
    let among = |known: &[&str], name: &str| known.iter().any(|it| it.eq_ignore_ascii_case(name));
    let mut given = words.iter().filter(|word| !word.redirect).skip(1);
    let is_destination =
        among(&WITH_DESTINATION, name) && given.any(|word| !word.text.starts_with('-'));
    let after_literal = words
        .last()
        .is_some_and(|word| among(&LITERAL_PATHS, &word.text));
    !(is_destination || after_literal || among(&LITERAL_COMMANDS, name))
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
/// The shell text.
pub fn quote(kind: ShellKind, value: &str, style: Option<Quote>, close: bool) -> String {
    match kind {
        ShellKind::PowerShell => powershell(value, POWERSHELL_FIRST, style, close),
        _ => cmd(value, style, close),
    }
}

/// Writes a path the way [`quote`] does, and so that PowerShell does not take a first `-` for a parameter.
///
/// # Arguments
/// * `kind` - The shell family.
/// * `path` - The path.
/// * `style` - The quote the user left open, if any.
/// * `close` - Whether the word ends here.
///
/// # Returns
/// The shell text.
pub fn quote_path(kind: ShellKind, path: &str, style: Option<Quote>, close: bool) -> String {
    match kind {
        ShellKind::PowerShell => powershell(path, POWERSHELL_FIRST_OF_PATH, style, close),
        _ => cmd(path, style, close),
    }
}

/// Quotes a value for PowerShell, leaving `~` outside so that it still means the home folder.
///
/// # Arguments
/// * `value` - The value.
/// * `first` - What needs a quote only at the start of a word.
/// * `style` - The quote the user left open, if any.
/// * `close` - Whether the word ends here.
///
/// # Returns
/// The PowerShell text, with backticks instead of quotes when a word without quotes goes on.
fn powershell(value: &str, first: &str, style: Option<Quote>, close: bool) -> String {
    let home = HOME.iter().find(|home| value.starts_with(**home));
    let (home, rest) = value.split_at(home.map_or(0, |home| home.len()));
    let special = |(at, character): (usize, char)| {
        character.is_whitespace()
            || POWERSHELL_SPECIAL.contains(character)
            || (at == 0 && home.is_empty() && first.contains(character))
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
    if value.matches('%').count() > 1 {
        return value
            .split('%')
            .map(|part| cmd(part, None, true))
            .collect::<Vec<_>>()
            .join("^%");
    }
    if style.is_none() && !needs_quotes(value) {
        return value.to_string();
    }
    let out = format!("\"{}", value.replace('"', "\"\""));
    if close || style.is_none() {
        closed(out)
    } else {
        out
    }
}

/// Tells whether cmd or the program it starts would split a value or read something else in it.
///
/// # Arguments
/// * `value` - The value.
///
/// # Returns
/// True when it needs quotes.
pub fn needs_quotes(value: &str) -> bool {
    value
        .chars()
        .any(|c| c.is_whitespace() || CMD_SPECIAL.contains(c))
}

/// Closes the quote of a cmd word.
///
/// # Arguments
/// * `word` - The word with its opening quote.
///
/// # Returns
/// The word, with a last `\` doubled.
fn closed(word: String) -> String {
    if word.ends_with('\\') {
        word + "\\\""
    } else {
        word + "\""
    }
}

/// Goes on after a folder the user wrote with a variable, which stays as it is.
///
/// # Arguments
/// * `kind` - PowerShell or cmd.
/// * `folder` - The folder as it goes into the line, perhaps with an open quote.
/// * `name` - The rest of the path.
/// * `style` - The quote the user left open, if any.
/// * `close` - Whether the word ends here.
///
/// # Returns
/// The word.
pub fn after_variable(
    kind: ShellKind,
    folder: &str,
    name: &str,
    style: Option<Quote>,
    close: bool,
) -> String {
    if kind == ShellKind::PowerShell {
        let rest = powershell(name, "", style, close && style.is_some());
        return match style {
            Some(_) => format!("{folder}{}", &rest[1..]),
            None => format!("{folder}{rest}"),
        };
    }
    let word = match folder.starts_with('"') || !needs_quotes(name) {
        true => format!("{folder}{name}"),
        false => format!("\"{folder}{name}"),
    };
    if word.starts_with('"') && (close || style.is_none()) {
        closed(word)
    } else {
        word
    }
}

/// Ends a folder the way the commands of cmd itself read it, which take each `\` as it is.
///
/// # Arguments
/// * `folder` - The quoted folder, whose last `\` is doubled for programs.
///
/// # Returns
/// The folder with one `\` before the closing quote.
pub fn for_own_commands(folder: String) -> String {
    match folder.strip_suffix("\\\\\"") {
        Some(before) => format!("{before}\\\""),
        None => folder,
    }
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
