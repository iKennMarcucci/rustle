use std::ops::Range;

use rustle_core::settings::redact_entry_problem;
use rustle_term::Block;

const MASK: char = '*';
const AWS_PREFIXES: [&str; 2] = ["AKIA", "ASIA"];
const AWS_TAIL: usize = 16;
const GITHUB_PREFIXES: [&str; 5] = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"];
const GITHUB_TAIL: usize = 30;
const GITHUB_PAT: &str = "github_pat_";
const GITHUB_PAT_TAIL: usize = 22;
const SLACK_PREFIXES: [&str; 5] = ["xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-"];
const SLACK_TAIL: usize = 10;
const JWT_HEAD: &str = "eyJ";
const BEARER: &str = "bearer";
const BEARER_TAIL: usize = 8;
const SCHEME_END: &str = "://";
const KEY_BEGIN: &str = "-----BEGIN ";
const KEY_END: &str = "-----END ";
const PRIVATE_KEY: &str = "PRIVATE KEY-----";
const SECRET_SUFFIXES: [&str; 8] = [
    "password",
    "passwd",
    "secret",
    "token",
    "apikey",
    "accesskey",
    "privatekey",
    "secretkey",
];
const SECRET_PAIRS: [(&str, &str); 4] = [
    ("api", "key"),
    ("access", "key"),
    ("private", "key"),
    ("secret", "key"),
];
const VALUE_STOPS: &[u8] = b"\"',;&)}";
const SECRET_OPTIONS: [&str; 6] = [
    "password",
    "passwd",
    "passphrase",
    "token",
    "apikey",
    "clientsecret",
];
const NEGATION: &str = "no-";
const SECURE_STRING: &str = "convertto-securestring";
const SECURE_STRING_INPUT: &str = "string";
const SECURE_STRING_KEYS: [&str; 2] = ["key", "securekey"];
const COMMAND_ENDS: &[char] = &[';', '|', '&', ')', '}'];
const NOT_A_VALUE: &[char] = &['-', '$', '(', '<', '[', '{', '|', '>', '&', ';'];
const JOINED_LINES: [&str; 3] = ["\\", "^", "`"];
const WORD_STOPS: &[u8] = b";&";
const INNER_QUOTE: &str = "\\\"";
const TABLE_GAP: &str = "  ";
const PLACEHOLDERS: [&str; 8] = [
    "string",
    "strings",
    "stringarray",
    "text",
    "value",
    "name",
    "file",
    "path",
];
const PREFIX_MARK: char = '*';
const PREFIX_TAIL: &[u8] = b"_-./+=";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Redactor {
    literals: Vec<String>,
    prefixes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyLine {
    Normal,
    Body,
}

impl Redactor {
    /// Creates a redactor with the built-in matchers and exact texts to hide.
    ///
    /// # Arguments
    /// * `literals` - Exact texts to hide wherever they appear; empty ones are ignored.
    ///
    /// # Returns
    /// The redactor.
    pub fn new(literals: Vec<String>) -> Self {
        Self::default().with_literals(literals)
    }

    /// Creates a redactor from the user's entries, where a trailing `*` marks a prefix.
    ///
    /// # Arguments
    /// * `entries` - The entries from the settings; unusable ones are skipped.
    ///
    /// # Returns
    /// The redactor.
    pub fn from_entries(entries: &[String]) -> Self {
        let mut redactor = Self::default();
        for entry in entries.iter().filter(|entry| !redact_entry_problem(entry)) {
            match entry.strip_suffix(PREFIX_MARK) {
                Some(prefix) => redactor.prefixes.push(prefix.to_string()),
                None => redactor.literals.push(entry.clone()),
            }
        }
        redactor
    }

    /// Adds exact texts to hide, such as a job's secret values.
    ///
    /// # Arguments
    /// * `literals` - The texts; empty ones are ignored and a `*` in them is plain text.
    ///
    /// # Returns
    /// The redactor.
    pub fn with_literals(mut self, literals: Vec<String>) -> Self {
        self.literals
            .extend(literals.into_iter().filter(|literal| !literal.is_empty()));
        self
    }

    /// Finds the secrets on one line.
    ///
    /// # Arguments
    /// * `line` - The text, without newlines.
    ///
    /// # Returns
    /// Sorted, non-overlapping byte ranges on character boundaries.
    pub fn ranges(&self, line: &str) -> Vec<Range<usize>> {
        let mut found = Vec::new();
        prefixed_tokens(line, &mut found);
        jwts(line, &mut found);
        bearer_tokens(line, &mut found);
        url_passwords(line, &mut found);
        assignments(line, &mut found);
        option_values(line, &mut found);
        for literal in &self.literals {
            found.extend(
                line.match_indices(literal.as_str())
                    .map(|(start, text)| start..start + text.len()),
            );
        }
        let bytes = line.as_bytes();
        for prefix in &self.prefixes {
            for (start, text) in line.match_indices(prefix.as_str()) {
                let tail = start + text.len();
                let length = run(bytes, tail, |byte| {
                    byte.is_ascii_alphanumeric() || PREFIX_TAIL.contains(&byte)
                });
                found.push(start..tail + length);
            }
        }
        merge(found)
    }

    /// Hides the secrets in a text that may span several lines.
    ///
    /// # Arguments
    /// * `text` - The text.
    ///
    /// # Returns
    /// The text with every secret character replaced by `*`.
    pub fn text(&self, text: &str) -> String {
        let mut in_key = false;
        text.split('\n')
            .map(|line| match key_line(line, &mut in_key) {
                KeyLine::Body => mask_str(line, &whole(line)),
                KeyLine::Normal => mask_str(line, &self.ranges(line)),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Hides the secrets in a block's command, output lines and hyperlink targets.
    ///
    /// # Arguments
    /// * `block` - The block, changed in place.
    pub fn block(&self, block: &mut Block) {
        block.info.command = self.text(&block.info.command);
        let mut in_key = false;
        for line in &mut block.lines {
            let text = line.text().to_string();
            let ranges = match key_line(&text, &mut in_key) {
                KeyLine::Body => whole(&text),
                KeyLine::Normal => self.ranges(&text),
            };
            for range in ranges.into_iter().rev() {
                line.mask(range);
            }
            line.retain_hyperlinks(|target| self.ranges(target).is_empty());
        }
    }
}

/// Tracks private key blocks across lines.
///
/// # Arguments
/// * `line` - The line.
/// * `in_key` - True while inside a key block; updated.
///
/// # Returns
/// `Body` for a line inside the key, `Normal` otherwise (the BEGIN and END lines stay readable).
fn key_line(line: &str, in_key: &mut bool) -> KeyLine {
    if line.contains(KEY_BEGIN) && line.contains(PRIVATE_KEY) {
        *in_key = true;
        return KeyLine::Normal;
    }
    if *in_key {
        if line.contains(KEY_END) {
            *in_key = false;
            return KeyLine::Normal;
        }
        return KeyLine::Body;
    }
    KeyLine::Normal
}

/// Covers a whole line.
///
/// # Arguments
/// * `line` - The line.
///
/// # Returns
/// One range over all of its bytes.
fn whole(line: &str) -> Vec<Range<usize>> {
    std::iter::once(0..line.len()).collect()
}

/// Replaces the characters inside byte ranges with `*`.
///
/// # Arguments
/// * `text` - The text.
/// * `ranges` - Byte ranges to hide.
///
/// # Returns
/// The masked text, with the same number of characters.
fn mask_str(text: &str, ranges: &[Range<usize>]) -> String {
    if ranges.is_empty() {
        return text.to_string();
    }
    text.char_indices()
        .map(|(offset, ch)| {
            let end = offset + ch.len_utf8();
            let hidden = ranges
                .iter()
                .any(|range| end > range.start && offset < range.end);
            if hidden { MASK } else { ch }
        })
        .collect()
}

/// Sorts ranges and joins the ones that overlap or touch.
///
/// # Arguments
/// * `ranges` - Ranges in any order.
///
/// # Returns
/// Sorted disjoint ranges.
fn merge(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.retain(|range| range.start < range.end);
    ranges.sort_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

/// Counts the bytes from `start` that pass a test.
///
/// # Arguments
/// * `bytes` - The text.
/// * `start` - Where to begin.
/// * `allowed` - The test.
///
/// # Returns
/// The length of the run.
fn run(bytes: &[u8], start: usize, allowed: impl Fn(u8) -> bool) -> usize {
    bytes.get(start..).map_or(0, |rest| {
        rest.iter().take_while(|byte| allowed(**byte)).count()
    })
}

/// Tells whether a token may start at a position: the byte before is not part of a word.
///
/// # Arguments
/// * `bytes` - The text.
/// * `start` - The position.
///
/// # Returns
/// True at the start or after a non-word byte.
fn word_start(bytes: &[u8], start: usize) -> bool {
    start == 0 || !is_word(bytes[start - 1])
}

/// Tells whether a byte belongs to an identifier-like word.
///
/// # Arguments
/// * `byte` - The byte.
///
/// # Returns
/// True for ASCII letters, digits and `_`.
fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Tells whether a byte belongs to a base64url run.
///
/// # Arguments
/// * `byte` - The byte.
///
/// # Returns
/// True for letters, digits, `-` and `_`.
fn is_base64url(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

/// Finds AWS key ids and GitHub and Slack tokens, which start with a fixed prefix.
///
/// # Arguments
/// * `line` - The text.
/// * `found` - Receives the ranges.
fn prefixed_tokens(line: &str, found: &mut Vec<Range<usize>>) {
    let bytes = line.as_bytes();
    for prefix in AWS_PREFIXES {
        for (start, _) in line.match_indices(prefix) {
            let tail = start + prefix.len();
            let length = run(bytes, tail, |byte| byte.is_ascii_alphanumeric());
            let upper = run(bytes, tail, |byte| {
                byte.is_ascii_uppercase() || byte.is_ascii_digit()
            });
            if word_start(bytes, start) && length == AWS_TAIL && upper == AWS_TAIL {
                found.push(start..tail + AWS_TAIL);
            }
        }
    }
    let tokens = GITHUB_PREFIXES
        .iter()
        .map(|prefix| (*prefix, GITHUB_TAIL))
        .chain([(GITHUB_PAT, GITHUB_PAT_TAIL)])
        .chain(SLACK_PREFIXES.iter().map(|prefix| (*prefix, SLACK_TAIL)));
    for (prefix, minimum) in tokens {
        for (start, _) in line.match_indices(prefix) {
            let tail = start + prefix.len();
            let length = run(bytes, tail, |byte| is_word(byte) || byte == b'-');
            if word_start(bytes, start) && length >= minimum {
                found.push(start..tail + length);
            }
        }
    }
}

/// Finds JSON web tokens: three base64url parts, the first two starting with `eyJ`.
///
/// # Arguments
/// * `line` - The text.
/// * `found` - Receives the ranges.
fn jwts(line: &str, found: &mut Vec<Range<usize>>) {
    let bytes = line.as_bytes();
    for (start, _) in line.match_indices(JWT_HEAD) {
        if start > 0 && is_base64url(bytes[start - 1]) {
            continue;
        }
        let header = start + run(bytes, start, is_base64url);
        if bytes.get(header) != Some(&b'.') || !line[header + 1..].starts_with(JWT_HEAD) {
            continue;
        }
        let payload = header + 1 + run(bytes, header + 1, is_base64url);
        if bytes.get(payload) != Some(&b'.') {
            continue;
        }
        let signature = run(bytes, payload + 1, is_base64url);
        if signature > 0 {
            found.push(start..payload + 1 + signature);
        }
    }
}

/// Finds the token after the word `Bearer`, in any case.
///
/// # Arguments
/// * `line` - The text.
/// * `found` - Receives the ranges.
fn bearer_tokens(line: &str, found: &mut Vec<Range<usize>>) {
    let bytes = line.as_bytes();
    let lower = line.to_ascii_lowercase();
    let token = |byte: u8| byte.is_ascii_alphanumeric() || b"._~+/=-".contains(&byte);
    for (start, _) in lower.match_indices(BEARER) {
        let after = start + BEARER.len();
        let spaces = run(bytes, after, |byte| byte == b' ');
        let length = run(bytes, after + spaces, token);
        if word_start(bytes, start) && spaces > 0 && length >= BEARER_TAIL {
            found.push(after + spaces..after + spaces + length);
        }
    }
}

/// Finds passwords written in URLs as `scheme://user:password@host`.
///
/// # Arguments
/// * `line` - The text.
/// * `found` - Receives the ranges.
fn url_passwords(line: &str, found: &mut Vec<Range<usize>>) {
    let bytes = line.as_bytes();
    for (start, _) in line.match_indices(SCHEME_END) {
        let authority = start + SCHEME_END.len();
        let length = run(bytes, authority, |byte| {
            !byte.is_ascii_whitespace() && !b"/?#\"'".contains(&byte)
        });
        let host = &line[authority..authority + length];
        let Some(at) = host.rfind('@') else {
            continue;
        };
        if let Some(colon) = host[..at].find(':')
            && colon + 1 < at
        {
            found.push(authority + colon + 1..authority + at);
        }
    }
}

/// Tells whether an assignment key names a secret, such as `DB_PASSWORD` or `apiKey`.
///
/// # Arguments
/// * `key` - The key text.
///
/// # Returns
/// True when a word ends in a secret word or two words form one.
fn secret_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    let words: Vec<&str> = lower
        .split(['_', '.', '-'])
        .filter(|word| !word.is_empty())
        .collect();
    words
        .iter()
        .any(|word| SECRET_SUFFIXES.iter().any(|suffix| word.ends_with(suffix)))
        || words
            .windows(2)
            .any(|pair| SECRET_PAIRS.contains(&(pair[0], pair[1])))
}

/// Finds values assigned to secret-looking keys: `key=value`, `key: value`, `"key": "value"`.
///
/// # Arguments
/// * `line` - The text.
/// * `found` - Receives the ranges.
fn assignments(line: &str, found: &mut Vec<Range<usize>>) {
    let bytes = line.as_bytes();
    for (separator, byte) in bytes.iter().enumerate() {
        if *byte != b'=' && *byte != b':' {
            continue;
        }
        let next = bytes.get(separator + 1).copied();
        let previous = separator.checked_sub(1).map(|index| bytes[index]);
        if next == Some(b'=') || previous.is_some_and(|byte| b"=!<>:".contains(&byte)) {
            continue;
        }
        if *byte == b':' && (next == Some(b'/') || next == Some(b':')) {
            continue;
        }
        let mut end = separator;
        while end > 0 && bytes[end - 1] == b' ' {
            end -= 1;
        }
        if end > 0 && (bytes[end - 1] == b'"' || bytes[end - 1] == b'\'') {
            end -= 1;
        }
        let mut begin = end;
        while begin > 0 && (is_word(bytes[begin - 1]) || b".-".contains(&bytes[begin - 1])) {
            begin -= 1;
        }
        if begin == end || !secret_key(&line[begin..end]) {
            continue;
        }
        let start = separator + 1 + run(bytes, separator + 1, |byte| byte == b' ');
        let value = if bytes[begin] == b'-' {
            word_value(line, start)
        } else {
            assigned_value(line, start)
        };
        let literal = line[..value.start].ends_with('\'');
        if !value.is_empty() && (literal || bytes[value.start] != b'$') {
            found.push(value);
        }
    }
}

/// Finds the value given to a key, which text of any kind may surround.
///
/// # Arguments
/// * `line` - The text.
/// * `start` - Where the value or its quote starts.
///
/// # Returns
/// Its range without quotes.
fn assigned_value(line: &str, start: usize) -> Range<usize> {
    let bytes = line.as_bytes();
    let quote = bytes
        .get(start)
        .filter(|byte| matches!(**byte, b'"' | b'\''));
    if let Some(quote) = quote {
        let value = start + 1;
        return value..value + quoted_length(&line[value..], *quote);
    }
    let length = run(bytes, start, |byte| {
        !byte.is_ascii_whitespace() && !VALUE_STOPS.contains(&byte)
    });
    start..start + length
}

/// Tells whether an option takes a secret as its next word, such as `--password` or `-AccessToken`.
///
/// # Arguments
/// * `word` - The word.
///
/// # Returns
/// False for options that only talk about one, such as `--no-password` or `--password-stdin`.
fn secret_option(word: &str) -> bool {
    if !word.starts_with('-') {
        return false;
    }
    let name = word.trim_start_matches('-').to_ascii_lowercase();
    let plain = name.replace(['-', '_'], "");
    !name.starts_with(NEGATION) && SECRET_OPTIONS.iter().any(|secret| plain.ends_with(secret))
}

/// Finds secrets given as the word after an option, and the text `ConvertTo-SecureString` turns into one.
///
/// # Arguments
/// * `line` - The text.
/// * `found` - Receives the ranges.
fn option_values(line: &str, found: &mut Vec<Range<usize>>) {
    if !line.contains('-') {
        return;
    }
    let words = words(line);
    for (index, word) in words.iter().enumerate() {
        let text = &line[word.clone()];
        let rest = &words[index + 1..];
        let cmdlet = text
            .len()
            .checked_sub(SECURE_STRING.len())
            .and_then(|at| text.get(at..))
            .is_some_and(|end| end.eq_ignore_ascii_case(SECURE_STRING));
        let value = if cmdlet {
            secure_text(line, rest)
        } else if secret_option(text) && !in_help(line, word.start, rest.first()) {
            rest.first().map(|value| value.start)
        } else {
            None
        };
        found.extend(value.and_then(|start| given_value(line, start)));
    }
}

/// Finds the text given to `ConvertTo-SecureString`, wherever it stands among its parameters.
///
/// # Arguments
/// * `line` - The line.
/// * `words` - The words after the cmdlet.
///
/// # Returns
/// Where the text starts, or `None` when the command ends first.
fn secure_text(line: &str, words: &[Range<usize>]) -> Option<usize> {
    let mut key = false;
    let mut open = 0;
    for word in words {
        let text = &line[word.clone()];
        if key {
            open += text.matches('(').count();
            open = open.saturating_sub(text.matches(')').count());
            key = open > 0 || text.ends_with(',');
            continue;
        }
        let Some(name) = text.strip_prefix('-') else {
            return Some(word.start);
        };
        let (name, value) = name.split_once(':').unwrap_or((name, ""));
        let name = name.to_ascii_lowercase();
        if !name.is_empty() && SECURE_STRING_INPUT.starts_with(&name) {
            let next = words.iter().find(|next| next.start > word.start);
            return match value {
                "" => next.map(|next| next.start),
                _ => Some(word.end - value.len()),
            };
        }
        if text.contains(COMMAND_ENDS) {
            return None;
        }
        key = value.is_empty() && SECURE_STRING_KEYS.iter().any(|key| key.starts_with(&name));
    }
    None
}

/// Splits a line at its blanks.
///
/// # Arguments
/// * `line` - The text.
///
/// # Returns
/// The range of each word.
fn words(line: &str) -> Vec<Range<usize>> {
    let mut words = Vec::new();
    let mut start = None;
    for (at, character) in line.char_indices().chain([(line.len(), ' ')]) {
        match (start, character.is_whitespace()) {
            (None, false) => start = Some(at),
            (Some(from), true) => {
                words.push(from..at);
                start = None;
            }
            _ => {}
        }
    }
    words
}

/// Tells whether an option stands in the table of a program's help, where its value is only a name.
///
/// # Arguments
/// * `line` - The text.
/// * `option` - Where the option starts.
/// * `value` - The word after it.
///
/// # Returns
/// True when only options come before it, the value names a kind of text and a wide gap separates it from a description.
fn in_help(line: &str, option: usize, value: Option<&Range<usize>>) -> bool {
    value.is_some_and(|value| {
        let after = &line[value.end..];
        let text = &line[value.clone()];
        let named = PLACEHOLDERS.contains(&text.to_ascii_lowercase().as_str())
            || (secret_key(text) && !text.contains(|c: char| c.is_ascii_lowercase()));
        named
            && line[..option]
                .split_whitespace()
                .all(|word| word.starts_with('-'))
            && after.starts_with(TABLE_GAP)
            && after.trim_start().starts_with(char::is_alphabetic)
    })
}

/// Finds the secret in the word given to an option.
///
/// # Arguments
/// * `line` - The text.
/// * `start` - Where the word starts.
///
/// # Returns
/// Its range without the quotes around it, or `None` for a variable, an expression or another option.
fn given_value(line: &str, start: usize) -> Option<Range<usize>> {
    let value = word_value(line, start);
    let text = &line[value.clone()];
    let literal = line[..value.start].ends_with('\'');
    let variable =
        !literal && (text.starts_with('$') || (text.starts_with('%') && text.ends_with('%')));
    let other =
        value.start == start && (text.starts_with(NOT_A_VALUE) || JOINED_LINES.contains(&text));
    (!text.is_empty() && !variable && !other).then_some(value)
}

/// Finds what a word of a command holds inside the quotes around it.
///
/// # Arguments
/// * `line` - The text.
/// * `start` - Where the word starts.
///
/// # Returns
/// Its range; brackets and commas after a word without quotes are not part of it.
fn word_value(line: &str, start: usize) -> Range<usize> {
    let word = &line[start..start + word_length(line, start)];
    let quote = [INNER_QUOTE, "\"", "'"]
        .into_iter()
        .find(|quote| word.starts_with(quote));
    let (from, text) = match quote {
        Some(quote) => {
            let inside = &word[quote.len()..];
            let text = inside.strip_suffix(quote).unwrap_or(inside);
            (start + quote.len(), text)
        }
        None => (start, word.trim_end_matches([')', '}', ','])),
    };
    from..from + text.len()
}

/// Measures a word the way shells read it, with its quotes and escapes.
///
/// # Arguments
/// * `line` - The text.
/// * `start` - Where the word starts.
///
/// # Returns
/// Its length in bytes, up to a blank, a command separator or the end of the quotes around the whole command.
fn word_length(line: &str, start: usize) -> usize {
    let (before, word) = line.split_at(start);
    if let Some(inside) = word.strip_prefix(INNER_QUOTE) {
        let end = inside.find(INNER_QUOTE).map(|at| at + INNER_QUOTE.len());
        return INNER_QUOTE.len() + end.unwrap_or(inside.len());
    }
    let bytes = word.as_bytes();
    let surrounded = |quote: u8| before.bytes().filter(|byte| *byte == quote).count() % 2 == 1;
    let mut at = 0;
    while let Some(byte) = bytes.get(at) {
        match byte {
            b'\\' | b'`' => at += 1,
            b'"' | b'\'' if at > 0 && surrounded(*byte) => break,
            b'"' | b'\'' => at += 1 + quoted_length(&word[at + 1..], *byte),
            _ if byte.is_ascii_whitespace() || WORD_STOPS.contains(byte) => break,
            _ => {}
        }
        at += 1;
    }
    at.min(bytes.len())
}

/// Measures quoted text, over doubled quotes and, in double quotes, over escaped ones.
///
/// # Arguments
/// * `text` - The text after the opening quote.
/// * `quote` - The quote.
///
/// # Returns
/// The length in bytes up to the closing quote, or to the end of the text without one.
fn quoted_length(text: &str, quote: u8) -> usize {
    let bytes = text.as_bytes();
    let mut at = 0;
    while let Some(byte) = bytes.get(at) {
        let next = bytes.get(at + 1);
        let escape = quote == b'"' && matches!(byte, b'\\' | b'`');
        if *byte == quote && next != Some(&quote) {
            return at;
        }
        at += if *byte == quote || escape { 2 } else { 1 };
    }
    bytes.len()
}
