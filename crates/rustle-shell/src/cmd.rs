use std::ops::Range;

use crate::language::{Reading, TypedWord};
use crate::syntax::{Analysis, CommandWord, Span, SpanKind};

pub const CMD_BUILTINS: &[&str] = &[
    "assoc", "break", "call", "cd", "chdir", "cls", "color", "copy", "date", "del", "dir", "echo",
    "endlocal", "erase", "exit", "for", "ftype", "goto", "if", "md", "mkdir", "mklink", "move",
    "path", "pause", "popd", "prompt", "pushd", "rd", "rem", "ren", "rename", "rmdir", "set",
    "setlocal", "shift", "start", "time", "title", "type", "ver", "verify", "vol",
];
const COMPARISONS: &[&str] = &["equ", "neq", "lss", "leq", "gtr", "geq"];
const TESTS: &[&str] = &["exist", "defined", "errorlevel", "cmdextversion"];
const FILE_TEST: &str = "exist";
const VARIABLE_PARTS: &str = "fdpnxsatz";
const MAX_DEPTH: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Start,
    Opened,
    Separated,
    Required,
    Argument,
    Closed(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Command,
    Argument,
    Operand,
}

struct Word {
    range: Range<usize>,
    painted: Vec<Span>,
    literal: Option<String>,
    quoted: bool,
}

impl Word {
    /// Adds a quoted part or a variable.
    ///
    /// # Arguments
    /// * `kind` - What the part is.
    /// * `range` - Where it is.
    fn add(&mut self, kind: SpanKind, range: Range<usize>) {
        self.painted.push(Span { kind, range });
    }

    /// Tells whether the word is a name cmd reads as part of its own language.
    ///
    /// # Arguments
    /// * `name` - The name in lower case.
    ///
    /// # Returns
    /// True for the same name in any case, unless it is quoted.
    fn is(&self, name: &str) -> bool {
        !self.quoted
            && self
                .literal
                .as_deref()
                .is_some_and(|literal| literal.eq_ignore_ascii_case(name))
    }

    /// Tells whether the word is one of cmd's own names.
    ///
    /// # Arguments
    /// * `names` - The names in lower case.
    ///
    /// # Returns
    /// True for any of them.
    fn any(&self, names: &[&str]) -> bool {
        names.iter().any(|name| self.is(name))
    }
}

struct Lexer<'a> {
    text: &'a str,
    pos: usize,
    spans: Vec<Span>,
    commands: Vec<CommandWord>,
    blocks: Vec<bool>,
    state: State,
    empty: bool,
    branch: bool,
    rejected: bool,
    continued: bool,
    open_set: bool,
    unescaped: bool,
    variables: Vec<(char, bool)>,
    typed: Option<Vec<TypedWord>>,
    depth: usize,
}

/// Reads cmd input the way the interactive prompt does.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// Its spans, command words, completeness and the words of the command it ends in.
pub(crate) fn read(text: &str) -> Reading {
    let mut lexer = Lexer::new(text, 0);
    lexer.run();
    let waiting = lexer.continued || lexer.open_set || !lexer.blocks.is_empty();
    let complete = lexer.rejected || !waiting || (!lexer.continued && lexer.unfinished());
    let mut spans = lexer.spans;
    spans.retain(|span| !span.range.is_empty());
    spans.sort_by_key(|span| span.range.start);
    Reading {
        analysis: Analysis {
            spans,
            commands: lexer.commands,
            complete,
        },
        typed: lexer.typed,
    }
}

impl<'a> Lexer<'a> {
    /// Starts reading at a position.
    ///
    /// # Arguments
    /// * `text` - The text, up to where reading must stop.
    /// * `pos` - The first byte to read.
    ///
    /// # Returns
    /// The lexer in command position.
    fn new(text: &'a str, pos: usize) -> Self {
        Self {
            text,
            pos,
            spans: Vec::new(),
            commands: Vec::new(),
            blocks: Vec::new(),
            state: State::Start,
            empty: true,
            branch: false,
            rejected: false,
            continued: false,
            open_set: false,
            unescaped: false,
            variables: Vec::new(),
            typed: Some(Vec::new()),
            depth: 0,
        }
    }

    /// Reads the text to its end.
    fn run(&mut self) {
        while let Some(character) = self.peek() {
            let starting = !matches!(self.state, State::Argument | State::Closed(_));
            match character {
                '\n' => self.newline(),
                _ if is_blank(character) => self.pos += character.len_utf8(),
                ',' | ';' | '=' if self.state != State::Argument => self.pos += 1,
                '^' if self.unescaped => self.pos += 1,
                '^' if matches!(self.state, State::Closed(_)) => self.join_lines(),
                '&' | '|' => self.operator(),
                '<' | '>' => self.redirection(),
                _ if self.handle_ahead() => self.redirection(),
                '(' if starting => self.open_block(),
                ')' if !self.blocks.is_empty() => self.close_block(),
                ')' if starting => self.ignored_rest(),
                '@' if starting => {
                    self.push(SpanKind::Operator, self.pos..self.pos + 1);
                    self.pos += 1;
                }
                ':' if starting => self.label(),
                _ if starting => self.command(),
                _ if self.state == State::Argument => self.argument(),
                _ => self.after_block(),
            }
        }
    }

    /// Tells whether the text stops where cmd wants a command.
    ///
    /// # Returns
    /// True after an operator that needs a command on the same line, which cmd rejects at once.
    fn unfinished(&self) -> bool {
        self.state == State::Required || (self.state == State::Separated && !self.blocks.is_empty())
    }

    /// Ends a line: cmd drops everything it was reading when the line is wrong.
    fn newline(&mut self) {
        self.pos += 1;
        if self.rejected || self.unfinished() {
            self.blocks.clear();
            self.rejected = false;
        }
        self.start(State::Start);
    }

    /// Moves to a command position.
    ///
    /// # Arguments
    /// * `state` - The kind of position.
    fn start(&mut self, state: State) {
        self.state = state;
        self.empty = true;
        self.branch = false;
        self.typed = Some(Vec::new());
    }

    /// Reads `&`, `&&`, `|` or `||`.
    fn operator(&mut self) {
        let start = self.pos;
        let double = ["&&", "||"]
            .iter()
            .any(|pair| self.rest().starts_with(pair));
        self.pos += if double { 2 } else { 1 };
        self.push(SpanKind::Operator, start..self.pos);
        self.rejected |= self.empty;
        self.start(if &self.text[start..self.pos] == "&" {
            State::Separated
        } else {
            State::Required
        });
    }

    /// Opens a `( … )` block.
    fn open_block(&mut self) {
        self.push(SpanKind::Operator, self.pos..self.pos + 1);
        self.pos += 1;
        self.blocks.push(self.branch);
        self.start(State::Opened);
    }

    /// Closes the innermost block, which must hold a command or a line break.
    fn close_block(&mut self) {
        self.push(SpanKind::Operator, self.pos..self.pos + 1);
        self.pos += 1;
        self.rejected |= self.empty && self.state != State::Start;
        let branch = self.blocks.pop().unwrap_or(false);
        self.state = State::Closed(branch);
        self.empty = false;
        self.typed = None;
    }

    /// Reads what follows a block: `else` after the block of an `if`, or a mistake.
    fn after_block(&mut self) {
        let word = self.word(Role::Operand);
        if self.state == State::Closed(true) && word.is("else") {
            self.push(SpanKind::Keyword, word.range);
            self.start(State::Required);
            return;
        }
        self.rejected = true;
        self.state = State::Argument;
        self.paint(&word, SpanKind::Argument);
        self.advance(&word);
    }

    /// Paints a line cmd skips because it starts with `)` outside any block.
    fn ignored_rest(&mut self) {
        self.push(SpanKind::Operator, self.pos..self.pos + 1);
        let start = self.pos + 1;
        self.pos = self.line_end(start);
        self.push(SpanKind::Comment, start..self.pos);
        self.empty = false;
        self.typed = None;
    }

    /// Paints a `:label` or `::` comment line, which only a caret continues.
    fn label(&mut self) {
        let start = self.pos;
        self.skip_escaped(|_| false);
        self.pos = self.line_end(self.pos);
        self.push(SpanKind::Comment, start..self.pos);
        self.state = State::Argument;
        self.empty = false;
        self.typed = None;
    }

    /// Paints a `rem` comment, whose first word a caret may continue on the next line.
    ///
    /// # Arguments
    /// * `start` - Where `rem` starts.
    fn remark(&mut self, start: usize) {
        self.skip_gap();
        self.skip_escaped(is_blank);
        self.pos = self.line_end(self.pos);
        self.push(SpanKind::Comment, start..self.pos);
        self.state = State::Argument;
        self.empty = false;
        self.typed = None;
    }

    /// Skips characters, honoring carets, up to one that stops or the end of the line.
    ///
    /// # Arguments
    /// * `stop` - Tells whether a character ends the run.
    fn skip_escaped(&mut self, mut stop: impl FnMut(char) -> bool) {
        while let Some(character) = self.peek() {
            match character {
                '\n' => return,
                '^' if !self.unescaped => {
                    self.escaped();
                }
                _ if stop(character) => return,
                _ => self.pos += character.len_utf8(),
            }
        }
    }

    /// Reads a command name and the special forms `if`, `for`, `rem` and `call`.
    fn command(&mut self) {
        let word = self.word(Role::Command);
        self.empty = false;
        self.branch = false;
        if self.continued && word.literal.as_deref() == Some("") {
            return;
        }
        let glued = self.peek().is_some_and(|next| "/.\\:+[]".contains(next));
        if !glued && word.is("rem") {
            self.remark(word.range.start);
        } else if !glued && word.is("if") {
            self.push(SpanKind::Keyword, word.range);
            self.condition();
        } else if !glued && word.is("for") {
            self.push(SpanKind::Keyword, word.range);
            self.loop_header();
        } else {
            let call = word.is("call");
            self.name(word);
            if call {
                self.called();
            }
        }
    }

    /// Records a command word and moves on to its arguments.
    ///
    /// # Arguments
    /// * `word` - The word.
    fn name(&mut self, word: Word) {
        self.paint(&word, SpanKind::Command);
        self.advance(&word);
        self.typed = Some(vec![TypedWord {
            range: word.range.clone(),
            file: false,
        }]);
        self.commands.push(CommandWord {
            range: word.range,
            name: word.literal,
        });
        self.state = State::Argument;
    }

    /// Reads the command that `call` runs, which may be another `call`.
    fn called(&mut self) {
        let mut call = true;
        while call {
            let before = self.pos;
            self.skip_gap();
            if self.pos > before {
                self.typed = Some(Vec::new());
            }
            let ends = self
                .peek()
                .is_none_or(|next| "\n:&|<>()".contains(next) || self.handle_ahead());
            if ends {
                return;
            }
            let word = self.word(Role::Command);
            call = word.is("call");
            self.name(word);
        }
    }

    /// Reads one argument.
    fn argument(&mut self) {
        let word = self.word(Role::Argument);
        let raw = &self.text[word.range.clone()];
        let option = raw.len() > 1
            && (raw.starts_with('-')
                || (raw.starts_with('/')
                    && raw[1..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '?')));
        let kind = if option {
            SpanKind::Option
        } else {
            SpanKind::Argument
        };
        self.paint(&word, kind);
        self.note(&word, false);
        self.advance(&word);
    }

    /// Adds a word to the command being read.
    ///
    /// # Arguments
    /// * `word` - The word.
    /// * `file` - Whether it names a file.
    fn note(&mut self, word: &Word, file: bool) {
        if let Some(words) = self.typed.as_mut() {
            words.push(TypedWord {
                range: word.range.clone(),
                file,
            });
        }
    }

    /// Steps over a character no word could start with.
    ///
    /// # Arguments
    /// * `word` - The word just read.
    fn advance(&mut self, word: &Word) {
        if word.range.is_empty()
            && let Some(character) = self.peek()
        {
            self.pos += character.len_utf8();
        }
    }

    /// Reads the test of an `if`, up to its command.
    fn condition(&mut self) {
        self.typed = None;
        let mut word = self.operand();
        while word.any(&["/i", "not"]) {
            let kind = if word.is("not") {
                SpanKind::Keyword
            } else {
                SpanKind::Option
            };
            self.push(kind, word.range);
            word = self.operand();
        }
        if word.any(TESTS) {
            let file = word.is(FILE_TEST);
            self.push(SpanKind::Keyword, word.range);
            self.typed = file.then(Vec::new);
            word = self.operand();
            self.note(&word, true);
        } else {
            self.paint(&word, SpanKind::Argument);
            self.require(&word);
            self.comparison();
            word = self.operand();
        }
        self.paint(&word, SpanKind::Argument);
        self.require(&word);
        let typed = self.typed.take().filter(|_| self.pos == self.text.len());
        self.start(State::Required);
        self.branch = true;
        if typed.is_some() {
            self.typed = typed;
        }
    }

    /// Reads `==` or a comparison word between the two sides of a test.
    fn comparison(&mut self) {
        while self.peek().is_some_and(is_blank) {
            self.pos += 1;
        }
        if self.rest().starts_with("==") {
            self.push(SpanKind::Operator, self.pos..self.pos + 2);
            self.pos += 2;
            return;
        }
        let word = self.operand();
        if word.any(COMPARISONS) {
            self.push(SpanKind::Operator, word.range);
        } else {
            self.paint(&word, SpanKind::Argument);
            self.rejected |= !self.continued;
        }
    }

    /// Reads the next word of an `if` or `for` header.
    ///
    /// # Returns
    /// The word, empty at the end of the line or before an operator.
    fn operand(&mut self) -> Word {
        self.skip_gap();
        self.word(Role::Operand)
    }

    /// Rejects the line when a word that must be there is missing.
    ///
    /// # Arguments
    /// * `word` - The word.
    fn require(&mut self, word: &Word) {
        self.rejected |= word.range.is_empty() && !self.continued;
    }

    /// Reads `for … in ( … ) do`, up to its command.
    fn loop_header(&mut self) {
        self.typed = None;
        let mut files = false;
        let mut backquotes = false;
        self.skip_gap();
        while self.rest().starts_with('/') {
            let option = self.operand();
            files |= option.is("/f");
            self.paint(&option, SpanKind::Option);
            self.skip_gap();
            if self.loop_variable().is_none() && !self.rest().starts_with('/') {
                let value = self.word(Role::Argument);
                backquotes |= self.text[value.range.clone()].contains("usebackq");
                self.paint(&value, SpanKind::Argument);
                self.skip_gap();
            }
        }
        let Some(variable) = self.loop_variable() else {
            return self.broken_header();
        };
        self.push(
            SpanKind::Expansion,
            self.pos..self.pos + 1 + variable.len_utf8(),
        );
        self.pos += 1 + variable.len_utf8();
        self.variables.push((variable, files));
        if !self.keyword("in") || self.peek() != Some('(') {
            return self.broken_header();
        }
        self.push(SpanKind::Operator, self.pos..self.pos + 1);
        self.pos += 1;
        let quote = if backquotes { '`' } else { '\'' };
        if !self.loop_set(files.then_some(quote)) {
            self.open_set = !self.rejected;
            return;
        }
        if !self.keyword("do") {
            return self.broken_header();
        }
        self.start(State::Required);
    }

    /// Reads a word of the `for` header.
    ///
    /// # Arguments
    /// * `name` - The expected word.
    ///
    /// # Returns
    /// True when it was there; blanks after it are skipped.
    fn keyword(&mut self, name: &str) -> bool {
        let before = self.pos;
        let word = self.operand();
        if !word.is(name) {
            self.pos = before;
            return false;
        }
        self.push(SpanKind::Keyword, word.range);
        self.skip_gap();
        true
    }

    /// Leaves a `for` header that cmd rejects, unless the next line may still finish it.
    fn broken_header(&mut self) {
        self.skip_gap();
        if self.rest() == "^" {
            self.escaped();
        }
        self.rejected |= !self.continued;
        self.state = State::Argument;
    }

    /// Finds the `%x` variable of a `for` header at the current position.
    ///
    /// # Returns
    /// Its letter, or `None` when something else is there.
    fn loop_variable(&self) -> Option<char> {
        let mut characters = self.rest().strip_prefix('%')?.chars();
        let name = characters.next().filter(|name| !"%~\n ".contains(*name))?;
        characters
            .next()
            .is_none_or(|next| is_blank(next) || next == '\n' || is_separator(next))
            .then_some(name)
    }

    /// Reads the values of a `for`, up to the closing parenthesis.
    ///
    /// # Arguments
    /// * `quote` - The quote that wraps a command to run, for `/f`.
    ///
    /// # Returns
    /// False when the text ends first.
    fn loop_set(&mut self, quote: Option<char>) -> bool {
        self.skip_gap();
        if let Some(quote) = quote.filter(|quote| self.peek() == Some(*quote)) {
            self.quoted_command(quote);
        }
        while let Some(character) = self.peek() {
            match character {
                ')' => {
                    self.push(SpanKind::Operator, self.pos..self.pos + 1);
                    self.pos += 1;
                    return true;
                }
                '\n' => self.pos += 1,
                _ if is_blank(character) || is_separator(character) => {
                    self.pos += character.len_utf8();
                }
                '&' | '|' | '<' | '>' | '(' => {
                    self.push(SpanKind::Operator, self.pos..self.pos + 1);
                    self.pos += 1;
                    self.rejected = true;
                }
                _ => {
                    self.blocks.push(false);
                    let word = self.word(Role::Operand);
                    self.blocks.pop();
                    self.paint(&word, SpanKind::Argument);
                    self.advance(&word);
                }
            }
        }
        false
    }

    /// Reads the command line that `for /f` runs, where a caret only protects it from this cmd; one nested beyond reason stays text.
    ///
    /// # Arguments
    /// * `quote` - The quote around it.
    fn quoted_command(&mut self, quote: char) {
        let start = self.pos + 1;
        let mut quoted = false;
        self.skip_escaped(|character| {
            quoted ^= character == '"';
            character == ')' && !quoted
        });
        let inside = self.text[start..self.pos]
            .trim_end_matches(|character| is_blank(character) || self.dropped(character));
        let command = inside
            .strip_suffix(quote)
            .filter(|_| self.depth < MAX_DEPTH);
        let Some(command) = command else {
            self.pos = start - 1;
            return;
        };
        let end = start + command.len();
        let mut inner = Lexer::new(&self.text[..end], start);
        inner.unescaped = true;
        inner.variables = self.variables.clone();
        inner.depth = self.depth + 1;
        inner.run();
        self.push(SpanKind::Operator, start - 1..start);
        self.spans.append(&mut inner.spans);
        self.commands.append(&mut inner.commands);
        self.push(SpanKind::Operator, end..end + 1);
    }

    /// Tells whether a file handle comes right before a redirection here, as in `2>`.
    ///
    /// # Returns
    /// True for one digit followed by `<` or `>`.
    fn handle_ahead(&self) -> bool {
        let mut bytes = self.rest().bytes();
        bytes.next().is_some_and(|byte| byte.is_ascii_digit())
            && matches!(bytes.next(), Some(b'<' | b'>'))
    }

    /// Reads a redirection with its handle and its target.
    fn redirection(&mut self) {
        let start = self.pos;
        self.pos += self.rest().bytes().take_while(u8::is_ascii_digit).count();
        self.pos += if self.rest().starts_with(">>") { 2 } else { 1 };
        if self.peek() == Some('&') {
            self.pos += 1;
            while self.peek().is_some_and(is_blank) {
                self.pos += 1;
            }
            let handle = self.peek().is_some_and(|next| next.is_ascii_digit());
            self.pos += usize::from(handle);
            self.rejected |= !handle;
            self.push(SpanKind::Redirection, start..self.pos);
        } else {
            self.push(SpanKind::Redirection, start..self.pos);
            let word = self.operand();
            self.paint(&word, SpanKind::Argument);
            self.require(&word);
            self.note(&word, true);
        }
        self.empty = false;
    }

    /// Reads one word with its quotes, carets and variables.
    ///
    /// # Arguments
    /// * `role` - What the word is, which decides where it ends.
    ///
    /// # Returns
    /// The word, empty when none starts here.
    fn word(&mut self, role: Role) -> Word {
        let start = self.pos;
        let mut word = Word {
            range: start..start,
            painted: Vec::new(),
            literal: Some(String::new()),
            quoted: false,
        };
        let mut quote = None;
        while let Some(character) = self.peek() {
            if character == '\n' || (quote.is_none() && self.ends_word(character, role, &word)) {
                break;
            }
            match character {
                '"' => {
                    self.pos += 1;
                    quote = match quote {
                        Some(from) => {
                            word.add(SpanKind::String, from..self.pos);
                            None
                        }
                        None => Some(self.pos - 1),
                    };
                    word.quoted = true;
                }
                '^' if quote.is_none() && self.unescaped => self.pos += 1,
                '^' if quote.is_none() => {
                    let literal = self.escaped();
                    append(&mut word.literal, literal);
                }
                '%' => {
                    let length = self.variable();
                    if length == 0 {
                        self.pos += 1;
                        append(&mut word.literal, Some('%'));
                        continue;
                    }
                    if let Some(from) = quote {
                        word.add(SpanKind::String, from..self.pos);
                        quote = Some(self.pos + length);
                    }
                    word.add(SpanKind::Expansion, self.pos..self.pos + length);
                    self.pos += length;
                    word.literal = None;
                }
                _ => {
                    self.pos += character.len_utf8();
                    append(&mut word.literal, Some(character));
                }
            }
        }
        if let Some(from) = quote {
            word.add(SpanKind::String, from..self.pos);
        }
        word.range.end = self.pos;
        word
    }

    /// Tells whether an unquoted character ends a word.
    ///
    /// # Arguments
    /// * `character` - The character.
    /// * `role` - What the word is.
    /// * `word` - What was read of it.
    ///
    /// # Returns
    /// True for blanks, operators, a closing block and the characters that end a command name.
    fn ends_word(&self, character: char, role: Role, word: &Word) -> bool {
        let first = word.range.start == self.pos;
        let after_quote = self.text[..self.pos].ends_with('"') && !first;
        match character {
            _ if is_blank(character) => true,
            '&' | '|' | '<' | '>' => true,
            ')' => !self.blocks.is_empty(),
            '0'..='9' if after_quote => self.handle_ahead(),
            ',' | ';' | '=' => role != Role::Argument,
            '(' => role == Role::Command,
            '/' => role == Role::Command && !first,
            '.' | '\\' | ':' | '+' | '[' | ']' => role == Role::Command && word.any(CMD_BUILTINS),
            _ => false,
        }
    }

    /// Reads a caret and the character it protects; a caret at the end of a line joins the next one.
    ///
    /// # Returns
    /// The protected character, or `None` when the text ends first.
    fn escaped(&mut self) -> Option<char> {
        self.pos += 1;
        if self.peek() == Some('\n') {
            self.pos += 1;
        }
        let Some(character) = self.peek() else {
            self.continued = true;
            return None;
        };
        self.pos += character.len_utf8();
        Some(character)
    }

    /// Skips a caret that joins two lines between a block and what follows it.
    fn join_lines(&mut self) {
        self.pos += 1;
        match self.peek() {
            Some('\n') => self.pos += 1,
            Some(_) => {}
            None => self.continued = true,
        }
        self.continued |= self.pos == self.text.len();
    }

    /// Measures the `%NAME%`, `%NAME:…%` or loop variable at the current position.
    ///
    /// # Returns
    /// Its length in bytes, zero when the `%` stands for itself.
    fn variable(&self) -> usize {
        let line = &self.text[self.pos..self.line_end(self.pos)];
        let length = self.loop_reference(line);
        if length > 0 {
            return length;
        }
        let name = line[1..]
            .find(|c: char| is_blank(c) || "%:\"&|<>^".contains(c))
            .unwrap_or(line.len() - 1);
        let end = 1 + name;
        match line[end..].chars().next() {
            Some('%') if name > 0 => end + 1,
            Some(':') if name > 0 => line[end..].find('%').map_or(0, |at| end + at + 1),
            _ => 0,
        }
    }

    /// Measures a reference to a `for` variable, as in `%i`, `%~nxi` or `%~$PATH:i`.
    ///
    /// # Arguments
    /// * `line` - The rest of the line, starting at the `%`.
    ///
    /// # Returns
    /// Its length in bytes, zero when no loop defines it.
    fn loop_reference(&self, line: &str) -> usize {
        let known = |name: char| {
            self.variables
                .iter()
                .any(|(first, more)| name == *first || (*more && name > *first))
        };
        let Some(modified) = line.strip_prefix("%~") else {
            let name = line[1..].chars().next().filter(|name| known(*name));
            return name.map_or(0, |name| 1 + name.len_utf8());
        };
        let searched = modified
            .strip_prefix('$')
            .and_then(|path| path.find(':'))
            .map_or(0, |at| at + 2);
        let mut length = 0;
        for (at, character) in modified[searched..].char_indices() {
            if known(character) {
                length = 2 + searched + at + character.len_utf8();
            }
            if !VARIABLE_PARTS.contains(character) {
                break;
            }
        }
        length
    }

    /// Skips blanks and the separators `,`, `;` and `=` between words.
    fn skip_gap(&mut self) {
        while let Some(character) = self.peek() {
            if !is_blank(character) && !is_separator(character) && !self.dropped(character) {
                return;
            }
            self.pos += character.len_utf8();
        }
    }

    /// Tells whether the cmd around this command line already took a character out of it.
    ///
    /// # Arguments
    /// * `character` - The character.
    ///
    /// # Returns
    /// True for a caret in the command line of `for /f`.
    fn dropped(&self, character: char) -> bool {
        self.unescaped && character == '^'
    }

    /// Finds the end of a line.
    ///
    /// # Arguments
    /// * `from` - A position on the line.
    ///
    /// # Returns
    /// The offset of its line break, or the end of the text.
    fn line_end(&self, from: usize) -> usize {
        self.text[from..]
            .find('\n')
            .map_or(self.text.len(), |at| from + at)
    }

    /// Paints a word with its quoted parts and variables.
    ///
    /// # Arguments
    /// * `word` - The word.
    /// * `kind` - The kind for its plain parts.
    fn paint(&mut self, word: &Word, kind: SpanKind) {
        let mut at = word.range.start;
        for part in &word.painted {
            self.push(kind, at..part.range.start);
            self.push(part.kind, part.range.clone());
            at = part.range.end;
        }
        self.push(kind, at..word.range.end);
    }

    /// Records a span.
    ///
    /// # Arguments
    /// * `kind` - What the text is.
    /// * `range` - Where it is.
    fn push(&mut self, kind: SpanKind, range: Range<usize>) {
        self.spans.push(Span { kind, range });
    }

    /// Returns the character at the current position.
    ///
    /// # Returns
    /// The character, or `None` at the end.
    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    /// Returns the text from the current position.
    ///
    /// # Returns
    /// The unread text.
    fn rest(&self) -> &'a str {
        &self.text[self.pos..]
    }
}

/// Tells whether a character separates words on a line.
///
/// # Arguments
/// * `character` - The character.
///
/// # Returns
/// True for spaces, tabs and the control characters cmd treats like them.
fn is_blank(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\r' | '\u{b}' | '\u{c}')
}

/// Tells whether a character counts as a blank between the words of cmd's own commands.
///
/// # Arguments
/// * `character` - The character.
///
/// # Returns
/// True for `,`, `;` and `=`.
fn is_separator(character: char) -> bool {
    matches!(character, ',' | ';' | '=')
}

/// Appends a character to a word's text unless a variable already cleared it.
///
/// # Arguments
/// * `literal` - The text.
/// * `character` - The character, if there is one.
fn append(literal: &mut Option<String>, character: Option<char>) {
    if let (Some(text), Some(character)) = (literal.as_mut(), character) {
        text.push(character);
    }
}
