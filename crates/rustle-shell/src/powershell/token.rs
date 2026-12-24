use std::ops::Range;

use super::Lexer;
use crate::syntax::SpanKind;

const DASHES: &str = "-\u{2013}\u{2014}\u{2015}";
const SINGLE_QUOTES: &str = "'\u{2018}\u{2019}\u{201a}\u{201b}";
const DOUBLE_QUOTES: &str = "\"\u{201c}\u{201d}\u{201e}";
const PARAMETER_ENDS: &str = "{}();,|&.[";
const NUMBER_ENDS: &str = "!%*+-./<=>[]";
const MULTIPLIERS: &[&str] = &["kb", "mb", "gb", "tb", "pb"];
const NUMBER_TYPES: &str = "uUyYsSlLnNdD";

impl Lexer<'_> {
    /// Reads a word as one token, with the quotes, escapes and variables inside it.
    ///
    /// # Arguments
    /// * `kind` - The kind for its plain parts.
    ///
    /// # Returns
    /// Its text without quotes and escapes, or `None` when a variable is part of it.
    pub(super) fn generic(&mut self, kind: SpanKind) -> Option<String> {
        let mut literal = Some(String::new());
        let mut segment = self.pos;
        while let Some(character) = self.peek() {
            if ends_token(character) {
                break;
            }
            match character {
                '`' => self.escape(&mut literal),
                '$' if self.expands() => {
                    segment = self.expansion(kind, segment);
                    literal = None;
                }
                _ if is_double(character) => {
                    segment = self.double_quoted(kind, segment, &mut literal);
                }
                _ if is_single(character) => self.single_quoted(&mut literal),
                _ => {
                    append(&mut literal, character);
                    self.pos += character.len_utf8();
                }
            }
        }
        self.push(kind, segment..self.pos);
        literal
    }

    /// Reads a quoted string.
    ///
    /// # Returns
    /// Its text, or `None` when a variable is part of it.
    pub(super) fn string(&mut self) -> Option<String> {
        let mut literal = Some(String::new());
        let start = self.pos;
        let segment = if self.peek().is_some_and(is_double) {
            self.double_quoted(SpanKind::String, start, &mut literal)
        } else {
            self.single_quoted(&mut literal);
            start
        };
        self.push(SpanKind::String, segment..self.pos);
        literal
    }

    /// Reads `'…'`, where two quotes stand for one.
    ///
    /// # Arguments
    /// * `literal` - The text of the word it belongs to.
    fn single_quoted(&mut self, literal: &mut Option<String>) {
        self.skip();
        while let Some(character) = self.peek() {
            self.skip();
            if is_single(character) {
                if !self.peek().is_some_and(is_single) {
                    return;
                }
                self.skip();
            }
            append(literal, character);
        }
        self.report(true);
    }

    /// Reads `"…"`, painting the variables inside it.
    ///
    /// # Arguments
    /// * `kind` - The kind for the plain parts.
    /// * `segment` - Where the unpainted text starts.
    /// * `literal` - The text of the word it belongs to.
    ///
    /// # Returns
    /// Where the unpainted text starts now.
    fn double_quoted(
        &mut self,
        kind: SpanKind,
        mut segment: usize,
        literal: &mut Option<String>,
    ) -> usize {
        self.skip();
        while let Some(character) = self.peek() {
            match character {
                '`' => self.escape(literal),
                '$' if self.expands() => {
                    segment = self.expansion(kind, segment);
                    *literal = None;
                }
                _ => {
                    self.skip();
                    if is_double(character) {
                        if !self.peek().is_some_and(is_double) {
                            return segment;
                        }
                        self.skip();
                    }
                    append(literal, character);
                }
            }
        }
        self.report(true);
        segment
    }

    /// Reads a here-string, which ends with its quote at the start of a line.
    pub(super) fn here_string(&mut self) {
        let mut segment = self.pos;
        let quote = self.peek_next().unwrap_or('\'');
        let expands = is_double(quote);
        self.pos += 1 + quote.len_utf8();
        let line = self.rest().find('\n').unwrap_or(self.rest().len());
        if !self.rest()[..line].trim().is_empty() {
            self.report(false);
            self.pos += line;
            self.push(SpanKind::String, segment..self.pos);
            return;
        }
        self.pos += line;
        while let Some(character) = self.peek() {
            match character {
                '\n' if self.ends_here_string(quote) => {
                    self.pos += 1;
                    self.skip();
                    self.pos += 1;
                    self.push(SpanKind::String, segment..self.pos);
                    return;
                }
                '`' if expands => self.escape(&mut None),
                '$' if expands && self.expands() => {
                    segment = self.expansion(SpanKind::String, segment);
                }
                _ => self.skip(),
            }
        }
        self.push(SpanKind::String, segment..self.pos);
        self.report(true);
        self.decide(None);
    }

    /// Tells whether the line break here is followed by the end of a here-string.
    ///
    /// # Arguments
    /// * `quote` - The quote that opened it.
    ///
    /// # Returns
    /// True for the same kind of quote and `@`.
    fn ends_here_string(&self, quote: char) -> bool {
        let mut characters = self.rest()[1..].chars();
        characters
            .next()
            .is_some_and(|next| is_double(next) == is_double(quote) && is_quote(next))
            && characters.next() == Some('@')
    }

    /// Reads a backtick and the character it protects.
    ///
    /// # Arguments
    /// * `literal` - The text of the word it belongs to.
    fn escape(&mut self, literal: &mut Option<String>) {
        self.pos += 1;
        let protected = self.peek();
        self.skip();
        append(literal, protected.map_or('`', unescaped));
    }

    /// Tells whether the `$` here starts a variable or a `$( … )`.
    ///
    /// # Returns
    /// False for a `$` that stands for itself.
    pub(super) fn expands(&self) -> bool {
        self.peek_next() == Some('(') || self.variable_ahead()
    }

    /// Tells whether a variable starts here.
    ///
    /// # Returns
    /// False for `$( … )` and for a `$` that stands for itself.
    pub(super) fn variable_ahead(&self) -> bool {
        variable_length(self.rest()) > 0
    }

    /// Paints the text before a variable or `$( … )` and reads that.
    ///
    /// # Arguments
    /// * `kind` - The kind of the text before.
    /// * `segment` - Where the unpainted text starts.
    ///
    /// # Returns
    /// Where the unpainted text starts now.
    fn expansion(&mut self, kind: SpanKind, segment: usize) -> usize {
        self.push(kind, segment..self.pos);
        if self.peek_next() == Some('(') {
            let whole = self.text;
            self.text = &whole[..self.pos + enclosed_length(self.rest())];
            self.sub_expression();
            self.text = whole;
        } else {
            self.variable();
        }
        self.pos
    }

    /// Reads a variable.
    pub(super) fn variable(&mut self) {
        let length = variable_length(self.rest());
        let name = &self.rest()[..length];
        if name.starts_with("${") {
            if !name.ends_with('}') {
                self.report(true);
            } else if name.len() == 3 {
                self.report(false);
            }
        } else if name.len() > 2 && name.ends_with(':') {
            self.report(false);
        }
        self.take(SpanKind::Expansion, length);
    }

    /// Measures the operator word at the current position, as in `-eq`.
    ///
    /// # Returns
    /// Its length in bytes with the dash, or zero when a dash and a letter are not there.
    pub(super) fn dash_word(&self) -> usize {
        let mut characters = self.rest().chars();
        let Some(dash) = characters.next().filter(|dash| is_dash(*dash)) else {
            return 0;
        };
        let letters: usize = characters
            .take_while(|character| character.is_alphabetic())
            .map(char::len_utf8)
            .sum();
        if letters == 0 {
            0
        } else {
            dash.len_utf8() + letters
        }
    }

    /// Measures the parameter at the current position, as in `-Name` or `-Name:`.
    ///
    /// # Returns
    /// Its length in bytes, or zero when a longer kind of word starts here.
    pub(super) fn parameter(&self) -> usize {
        let mut characters = self.rest().char_indices();
        let named = characters.next().is_some_and(|(_, dash)| is_dash(dash))
            && characters
                .next()
                .is_some_and(|(_, first)| first.is_alphabetic() || first == '_' || first == '?');
        if !named {
            return 0;
        }
        for (at, character) in characters {
            if character == ':' {
                return at + 1;
            }
            if character.is_whitespace() || PARAMETER_ENDS.contains(character) {
                return at;
            }
            if is_quote(character) {
                return 0;
            }
        }
        self.rest().len()
    }

    /// Returns the bare word at the current position when nothing is attached to it.
    ///
    /// # Returns
    /// The word in lower case, empty when there is none.
    pub(super) fn bare_word(&self) -> String {
        let length = identifier_length(self.rest());
        let attached = self.rest()[length..]
            .chars()
            .next()
            .is_some_and(|next| !ends_token(next));
        if attached {
            return String::new();
        }
        self.rest()[..length].to_ascii_lowercase()
    }

    /// Consumes one character.
    pub(super) fn skip(&mut self) {
        self.pos += self.peek().map_or(0, char::len_utf8);
    }

    /// Finds the kind of redirection at the current position.
    ///
    /// # Returns
    /// The range of the operator, and whether it joins two streams instead of naming a file.
    pub(super) fn redirection_ahead(&self) -> Option<(Range<usize>, bool)> {
        let rest = self.rest();
        let stream = usize::from(rest.starts_with(|c: char| ('1'..='6').contains(&c) || c == '*'));
        let operator = &rest[stream..];
        let length = if operator.starts_with(">>") {
            2
        } else if operator.starts_with('>') || (stream == 0 && operator.starts_with('<')) {
            1
        } else {
            return None;
        };
        let joins = stream == 1 && (operator.starts_with(">&1") || operator.starts_with(">&2"));
        let length = stream + if joins { 3 } else { length };
        Some((self.pos..self.pos + length, joins))
    }
}

/// Measures the number a text starts with.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// Its length in bytes with sign, type and unit, or zero when the word is not a number.
pub(super) fn number_length(text: &str) -> usize {
    let sign = text
        .chars()
        .next()
        .filter(|sign| *sign == '+' || is_dash(*sign))
        .map_or(0, char::len_utf8);
    let body = &text[sign..];
    if !body.starts_with(|first: char| first.is_ascii_digit() || first == '.') {
        return 0;
    }
    let token = body
        .find(|c: char| !(c.is_ascii_alphanumeric() || ".+-".contains(c)))
        .unwrap_or(body.len());
    let lower = body[..token].to_ascii_lowercase();
    let digits = |from: usize, test: fn(&char) -> bool| {
        lower[from.min(lower.len())..]
            .chars()
            .take_while(test)
            .count()
    };
    let mut length = if lower.starts_with("0x") {
        2 + digits(2, char::is_ascii_hexdigit)
    } else if lower.starts_with("0b") {
        2 + digits(2, char::is_ascii_digit)
    } else {
        let whole = digits(0, char::is_ascii_digit);
        let mut end = whole;
        if lower[end..].starts_with('.') && !lower[end..].starts_with("..") {
            let fraction = digits(end + 1, char::is_ascii_digit);
            if whole + fraction == 0 {
                return 0;
            }
            end += 1 + fraction;
        }
        if end == 0 {
            return 0;
        }
        if lower[end..].starts_with('e') {
            let signed = usize::from(lower[end + 1..].starts_with(['+', '-']));
            let exponent = digits(end + 1 + signed, char::is_ascii_digit);
            end += if exponent > 0 {
                1 + signed + exponent
            } else {
                0
            };
        }
        end
    };
    let suffix = |character: char| NUMBER_TYPES.contains(character);
    length += lower[length..]
        .chars()
        .take_while(|c| suffix(*c))
        .take(2)
        .count();
    if MULTIPLIERS
        .iter()
        .any(|unit| lower[length..].starts_with(unit))
    {
        length += 2;
    }
    let ends = body[length..].chars().next().is_none_or(|next| {
        ends_token(next) || is_dash(next) || NUMBER_ENDS.contains(next) || "?:".contains(next)
    });
    if ends { sign + length } else { 0 }
}

/// Measures the variable a text starts with, as in `$x`, `$env:PATH`, `${a b}` or `$_`.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// Its length in bytes, or zero when the `$` stands for itself.
fn variable_length(text: &str) -> usize {
    let Some(name) = text.strip_prefix('$') else {
        return 0;
    };
    if name.starts_with('{') {
        let mut escaped = false;
        for (at, character) in name.char_indices() {
            if character == '}' && !escaped {
                return 1 + at + 1;
            }
            escaped = character == '`' && !escaped;
        }
        return text.len();
    }
    if name.starts_with(['$', '?', '^']) {
        return 2;
    }
    let mut end = 0;
    for (at, character) in name.char_indices() {
        let scope = character == ':' && (at == 0 || !name[at + 1..].starts_with(':'));
        let named = character.is_alphanumeric() || character == '_';
        if !(named || scope || (character == '?' && at > 0)) {
            break;
        }
        end = at + character.len_utf8();
    }
    match &name[..end] {
        "" | ":" => 0,
        _ => 1 + end,
    }
}

/// Measures a `$( … )` inside a string, where PowerShell only counts parentheses.
///
/// # Arguments
/// * `text` - The text, starting at the `$`.
///
/// # Returns
/// Its length in bytes, up to the end of the text when it is not closed.
fn enclosed_length(text: &str) -> usize {
    let mut open = 0usize;
    for (at, character) in text.char_indices() {
        match character {
            '(' => open += 1,
            ')' => {
                open -= 1;
                if open == 0 {
                    return at + 1;
                }
            }
            _ => {}
        }
    }
    text.len()
}

/// Measures the plain name a text starts with.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// The length in bytes of its letters, digits and underscores, zero when it starts with a digit.
pub(super) fn identifier_length(text: &str) -> usize {
    if text.starts_with(|first: char| first.is_ascii_digit()) {
        return 0;
    }
    text.find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(text.len())
}

/// Tells whether a character ends a bare word.
///
/// # Arguments
/// * `character` - The character.
///
/// # Returns
/// True for blanks, line breaks, braces, parentheses and separators.
pub(super) fn ends_token(character: char) -> bool {
    character.is_whitespace() || "{}();,|&".contains(character)
}

/// Tells whether a character is a dash to PowerShell.
///
/// # Arguments
/// * `character` - The character.
///
/// # Returns
/// True for the hyphen and the dashes word processors write.
pub(super) fn is_dash(character: char) -> bool {
    DASHES.contains(character)
}

/// Tells whether a character quotes text literally.
///
/// # Arguments
/// * `character` - The character.
///
/// # Returns
/// True for the straight and the curly single quotes.
fn is_single(character: char) -> bool {
    SINGLE_QUOTES.contains(character)
}

/// Tells whether a character quotes text that may hold variables.
///
/// # Arguments
/// * `character` - The character.
///
/// # Returns
/// True for the straight and the curly double quotes.
fn is_double(character: char) -> bool {
    DOUBLE_QUOTES.contains(character)
}

/// Tells whether a character is a quote of any kind.
///
/// # Arguments
/// * `character` - The character.
///
/// # Returns
/// True for single and double quotes.
pub(super) fn is_quote(character: char) -> bool {
    is_single(character) || is_double(character)
}

/// Gives the character a backtick escape stands for.
///
/// # Arguments
/// * `character` - The character after the backtick.
///
/// # Returns
/// The control character, or the same character when it has no special meaning.
fn unescaped(character: char) -> char {
    match character {
        '0' => '\0',
        'a' => '\u{7}',
        'b' => '\u{8}',
        'e' => '\u{1b}',
        'f' => '\u{c}',
        'n' => '\n',
        'r' => '\r',
        't' => '\t',
        'v' => '\u{b}',
        _ => character,
    }
}

/// Appends a character to a word's text unless a variable already cleared it.
///
/// # Arguments
/// * `literal` - The text.
/// * `character` - The character.
fn append(literal: &mut Option<String>, character: char) {
    if let Some(text) = literal.as_mut() {
        text.push(character);
    }
}
