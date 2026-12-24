mod expression;
mod statement;
mod token;

use std::ops::Range;

use crate::language::{Reading, TypedWord};
use crate::syntax::{Analysis, CommandWord, Span, SpanKind};

const MAX_DEPTH: usize = 100;

struct Lexer<'a> {
    text: &'a str,
    full: usize,
    pos: usize,
    spans: Vec<Span>,
    commands: Vec<CommandWord>,
    typed: Option<Option<Vec<TypedWord>>>,
    waits: Option<bool>,
    new_line: bool,
    depth: usize,
}

/// Reads PowerShell input the way its own parser does.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// Its spans, command words, completeness and the words of the command it ends in.
pub(crate) fn read(text: &str) -> Reading {
    let mut lexer = Lexer {
        text,
        full: text.len(),
        pos: 0,
        spans: Vec::new(),
        commands: Vec::new(),
        typed: None,
        waits: None,
        new_line: false,
        depth: 0,
    };
    lexer.script(None);
    let mut spans = lexer.spans;
    spans.sort_by_key(|span| span.range.start);
    let mut commands = lexer.commands;
    commands.sort_by_key(|command| command.range.start);
    Reading {
        analysis: Analysis {
            spans,
            commands,
            complete: lexer.waits != Some(true),
        },
        typed: lexer.typed.flatten(),
    }
}

impl<'a> Lexer<'a> {
    /// Records the first problem, which decides whether PowerShell asks for another line.
    ///
    /// # Arguments
    /// * `waits` - True when more text could solve it.
    fn report(&mut self, waits: bool) {
        self.waits.get_or_insert(waits);
    }

    /// Reports that something is missing here, which more text can only solve at the end of the last line.
    fn missing(&mut self) {
        let waits = self.at_end() && !self.new_line;
        self.report(waits);
    }

    /// Records what the end of the text completes, once.
    ///
    /// # Arguments
    /// * `typed` - The words of the command there, none in command position, or `None` elsewhere.
    fn decide(&mut self, typed: Option<Vec<TypedWord>>) {
        self.typed.get_or_insert(typed);
    }

    /// Reports a command missing at the end of the text, or a mistake before it.
    fn missing_command(&mut self) {
        self.missing();
        if self.at_end() {
            self.decide(Some(Vec::new()));
        }
    }

    /// Runs a reader one level deeper, giving up on text nested beyond reason.
    ///
    /// # Arguments
    /// * `read` - The reader.
    fn nest(&mut self, read: impl FnOnce(&mut Self)) {
        if self.depth == MAX_DEPTH {
            self.report(false);
            self.pos = self.text.len();
            return;
        }
        self.depth += 1;
        read(self);
        self.depth -= 1;
    }

    /// Skips spaces, comments and joined lines up to the end of the line.
    fn blanks(&mut self) {
        while let Some(character) = self.peek() {
            match character {
                '\n' => return,
                _ if character.is_whitespace() => self.pos += character.len_utf8(),
                '#' => self.line_comment(),
                '<' if self.rest().starts_with("<#") => self.block_comment(),
                '`' => match self.rest()[1..].chars().next() {
                    None => {
                        self.pos += 1;
                        self.report(true);
                    }
                    Some(next) if next.is_whitespace() => self.pos += 1 + next.len_utf8(),
                    Some(_) => return,
                },
                _ => return,
            }
        }
    }

    /// Skips spaces, comments and line breaks.
    ///
    /// # Returns
    /// True when a line break was among them.
    fn lines(&mut self) -> bool {
        let mut crossed = false;
        loop {
            self.blanks();
            if self.peek() != Some('\n') {
                return crossed;
            }
            self.pos += 1;
            self.new_line = true;
            crossed = true;
        }
    }

    /// Paints a comment up to the end of the line.
    fn line_comment(&mut self) {
        let start = self.pos;
        self.pos = self
            .rest()
            .find('\n')
            .map_or(self.text.len(), |at| start + at);
        self.comment(start);
    }

    /// Paints a `<# … #>` comment.
    fn block_comment(&mut self) {
        let start = self.pos;
        match self.rest()[2..].find("#>") {
            Some(at) => self.pos += 2 + at + 2,
            None => {
                self.pos = self.text.len();
                self.report(true);
            }
        }
        self.comment(start);
    }

    /// Records a comment that ends here.
    ///
    /// # Arguments
    /// * `start` - Where it starts.
    fn comment(&mut self, start: usize) {
        self.spans.push(Span {
            kind: SpanKind::Comment,
            range: start..self.pos,
        });
        if self.at_end() && !self.text.ends_with("#>") {
            self.decide(None);
        }
    }

    /// Paints and consumes text of a known length.
    ///
    /// # Arguments
    /// * `kind` - What the text is.
    /// * `length` - Its length in bytes.
    fn take(&mut self, kind: SpanKind, length: usize) {
        self.push(kind, self.pos..self.pos + length);
        self.pos += length;
    }

    /// Records a span of code.
    ///
    /// # Arguments
    /// * `kind` - What the text is.
    /// * `range` - Where it is.
    fn push(&mut self, kind: SpanKind, range: Range<usize>) {
        if !range.is_empty() {
            self.new_line = false;
            self.spans.push(Span { kind, range });
        }
    }

    /// Consumes a closing character, or reports it missing.
    ///
    /// # Arguments
    /// * `close` - The character.
    ///
    /// # Returns
    /// True when it was there.
    fn close(&mut self, close: char) -> bool {
        self.lines();
        if self.peek() == Some(close) {
            self.take(SpanKind::Operator, 1);
            return true;
        }
        self.missing();
        false
    }

    /// Tells whether the whole text was read.
    ///
    /// # Returns
    /// False at the end of a part of it, such as an expression inside a string.
    fn at_end(&self) -> bool {
        self.pos == self.full
    }

    /// Returns the character at the current position.
    ///
    /// # Returns
    /// The character, or `None` at the end.
    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    /// Returns the character after the current one.
    ///
    /// # Returns
    /// The character, or `None` at the end.
    fn peek_next(&self) -> Option<char> {
        self.rest().chars().nth(1)
    }

    /// Returns the text from the current position.
    ///
    /// # Returns
    /// The unread text.
    fn rest(&self) -> &'a str {
        &self.text[self.pos..]
    }
}
