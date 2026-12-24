use super::Lexer;
use super::token::{ends_token, is_dash, is_quote};
use crate::language::TypedWord;
use crate::syntax::{CommandWord, SpanKind};

const NAMED_BLOCKS: &[&str] = &["begin", "process", "end", "clean", "dynamicparam"];
const LOOPS: &[&str] = &["foreach", "for", "while", "do", "switch"];
const RESERVED: &[&str] = &["define", "from", "parallel", "sequence", "var"];
const IMPORTS: &[&str] = &["namespace", "module", "assembly", "type", "command"];
const MODIFIERS: &[&str] = &["static", "hidden", "base"];
const VERBATIM: &str = "--%";

impl Lexer<'_> {
    /// Reads a whole script or the inside of a script block.
    ///
    /// # Arguments
    /// * `close` - The brace that ends the block, or `None` for the whole text.
    pub(super) fn script(&mut self, close: Option<char>) {
        self.lines();
        if self.declaration_ahead(&["param"]) {
            self.attributes();
        }
        if self.declaration_ahead(&["param"]) && self.peek() != Some('[') {
            self.take(SpanKind::Keyword, "param".len());
            self.lines();
            self.parameters();
            self.lines();
        }
        let mut blocks = false;
        while NAMED_BLOCKS.contains(&self.bare_word().as_str()) {
            let length = self.bare_word().len();
            self.take(SpanKind::Keyword, length);
            self.body();
            self.lines();
            blocks = true;
        }
        if blocks && self.peek() != close {
            self.report(false);
        }
        match close {
            Some(close) => self.enclosed(SpanKind::Operator, close),
            None => {
                self.statements(None);
            }
        }
    }

    /// Reads statements up to a closing character or the end of the text.
    ///
    /// # Arguments
    /// * `close` - The closing character, which stays unread.
    ///
    /// # Returns
    /// True when the closing character was found.
    pub(super) fn statements(&mut self, close: Option<char>) -> bool {
        let mut fresh = true;
        loop {
            fresh |= self.lines();
            let rest = self.rest();
            let Some(next) = self.peek() else {
                if fresh && self.at_end() {
                    self.decide(Some(Vec::new()));
                }
                return false;
            };
            if Some(next) == close {
                return true;
            }
            if next == ';' {
                self.take(SpanKind::Operator, 1);
                fresh = true;
            } else if next == '|' && !rest.starts_with("||") {
                self.take(SpanKind::Operator, 1);
                self.blanks();
                self.missing();
                fresh = true;
            } else if ")}|".contains(next) || rest.starts_with("&&") {
                let double = rest.starts_with("||") || rest.starts_with("&&");
                self.take(SpanKind::Operator, 1 + usize::from(double));
                self.report(false);
                fresh = true;
            } else {
                let before = self.pos;
                fresh = self.statement();
                if self.pos == before {
                    self.skip();
                    self.report(false);
                }
                self.blanks();
                if !fresh && !self.statement_ends(close) {
                    self.report(false);
                }
            }
        }
    }

    /// Tells whether a statement may end here.
    ///
    /// # Arguments
    /// * `close` - The character that closes the enclosing block.
    ///
    /// # Returns
    /// True at the end of a line, before `;` and before the closing character.
    fn statement_ends(&self, close: Option<char>) -> bool {
        self.peek()
            .is_none_or(|next| next == '\n' || next == ';' || Some(next) == close)
    }

    /// Reads one statement.
    ///
    /// # Returns
    /// True when another may follow on the same line, as after a block.
    pub(super) fn statement(&mut self) -> bool {
        if self.declaration_ahead(&["class", "enum"]) {
            self.attributes();
        }
        self.loop_label();
        let word = self.bare_word();
        match word.as_str() {
            "if" => self.condition(),
            "while" => self.guarded(),
            "for" => self.counted_loop(),
            "foreach" => self.each_loop(),
            "do" => self.repeated(),
            "switch" => self.choice(),
            "try" => self.attempt(),
            "trap" => {
                self.take(SpanKind::Keyword, word.len());
                self.lines();
                self.attributes();
                self.body();
            }
            "function" | "filter" | "workflow" => self.function(word.len()),
            "class" | "enum" => self.type_definition(word.len()),
            "data" => {
                self.take(SpanKind::Keyword, word.len());
                self.lines();
                let name = self.bare_word().len();
                self.take(SpanKind::Argument, name);
                self.body();
            }
            "return" | "throw" | "exit" => {
                self.take(SpanKind::Keyword, word.len());
                self.blanks();
                if !self.peek().is_none_or(ends_statement) {
                    self.chain();
                }
                return false;
            }
            "break" | "continue" => {
                self.take(SpanKind::Keyword, word.len());
                self.blanks();
                let label = self.bare_word().len();
                self.take(SpanKind::Argument, label);
                if self.peek() == Some('$') {
                    self.value();
                }
                return false;
            }
            "using" => {
                self.import(word.len());
                return false;
            }
            reserved if RESERVED.contains(&reserved) => {
                self.take(SpanKind::Keyword, word.len());
                self.report(false);
            }
            _ => {
                self.chain();
                let background = self.peek() == Some('&') && !self.rest().starts_with("&&");
                if background {
                    self.take(SpanKind::Operator, 1);
                }
                return background;
            }
        }
        true
    }

    /// Tells whether attributes lead to one of the given keywords.
    ///
    /// # Arguments
    /// * `keywords` - The keywords.
    ///
    /// # Returns
    /// True for the keyword alone too; `param` also needs its parenthesis.
    fn declaration_ahead(&self, keywords: &[&str]) -> bool {
        let mut rest = self.rest();
        while rest.starts_with('[') {
            let mut open = 0usize;
            let Some(end) = rest.find(|c: char| {
                open += usize::from(c == '[');
                open -= usize::from(c == ']');
                open == 0
            }) else {
                return false;
            };
            rest = rest[end + 1..].trim_start();
        }
        keywords.iter().any(|keyword| {
            rest.get(..keyword.len())
                .is_some_and(|word| word.eq_ignore_ascii_case(keyword))
                && match rest[keyword.len()..].chars().next() {
                    Some(_) if *keyword == "param" => {
                        rest[keyword.len()..].trim_start().starts_with('(')
                    }
                    next => *keyword != "param" && next.is_none_or(ends_token),
                }
        })
    }

    /// Reads the attributes and types in front of a declaration.
    fn attributes(&mut self) {
        while matches!(self.peek(), Some('[' | ',')) {
            if self.peek() == Some(',') {
                self.take(SpanKind::Operator, 1);
            } else {
                self.type_literal();
            }
            self.lines();
        }
    }

    /// Reads the `:name` in front of a loop.
    fn loop_label(&mut self) {
        let Some(name) = self.rest().strip_prefix(':') else {
            return;
        };
        let length = name
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(name.len());
        let looped = LOOPS.iter().any(|keyword| {
            let after = name[length..].trim_start();
            after
                .get(..keyword.len())
                .is_some_and(|word| word.eq_ignore_ascii_case(keyword))
                && after[keyword.len()..].chars().next().is_none_or(ends_token)
        });
        if length > 0 && looped {
            self.take(SpanKind::Argument, 1 + length);
            self.lines();
        }
    }

    /// Reads the `{ … }` a keyword needs.
    fn body(&mut self) {
        self.lines();
        if self.peek() == Some('{') {
            self.block(false);
        } else {
            self.missing();
        }
    }

    /// Reads the `( … )` after a keyword.
    ///
    /// # Arguments
    /// * `patient` - Whether an unclosed one waits for more even after an empty line, as in `if`.
    ///
    /// # Returns
    /// True when it is closed, so that the rest of the statement may follow.
    fn header(&mut self, patient: bool) -> bool {
        self.lines();
        if self.peek() != Some('(') {
            self.missing();
            return false;
        }
        self.take(SpanKind::Operator, 1);
        self.lines();
        match self.peek() {
            None => self.missing_command(),
            Some(')') => self.report(false),
            Some(_) => {
                self.nest(Self::chain);
                self.lines();
                if patient && self.at_end() {
                    self.report(true);
                }
            }
        }
        self.close(')')
    }

    /// Reads `if`, with its `elseif` and `else` parts.
    fn condition(&mut self) {
        self.take(SpanKind::Keyword, "if".len());
        loop {
            if !self.header(true) {
                return;
            }
            self.lines();
            if self.peek() != Some('{') {
                return self.missing();
            }
            self.block(false);
            match self.clause(&["elseif", "else"]).as_str() {
                "elseif" => {}
                "else" => return self.body(),
                _ => return,
            }
        }
    }

    /// Reads a keyword that continues the statement before it, on this line or a later one.
    ///
    /// # Arguments
    /// * `keywords` - The keywords that may follow.
    ///
    /// # Returns
    /// The keyword in lower case, or nothing, with the position unchanged.
    fn clause(&mut self, keywords: &[&str]) -> String {
        let before = (self.pos, self.spans.len(), self.new_line, self.waits);
        let typed = self.typed.is_none();
        self.lines();
        let word = self.bare_word();
        if keywords.contains(&word.as_str()) {
            self.take(SpanKind::Keyword, word.len());
            return word;
        }
        self.pos = before.0;
        self.spans.truncate(before.1);
        self.new_line = before.2;
        self.waits = before.3;
        if typed {
            self.typed = None;
        }
        String::new()
    }

    /// Reads `while ( … ) { … }`.
    fn guarded(&mut self) {
        self.take(SpanKind::Keyword, "while".len());
        if self.header(false) {
            self.body();
        }
    }

    /// Reads `for ( …; …; … ) { … }`.
    fn counted_loop(&mut self) {
        self.take(SpanKind::Keyword, "for".len());
        self.lines();
        if self.peek() != Some('(') {
            return self.missing();
        }
        self.take(SpanKind::Operator, 1);
        loop {
            self.lines();
            match self.peek() {
                None | Some(')') => break,
                Some(';') => self.take(SpanKind::Operator, 1),
                Some(_) => {
                    let before = self.pos;
                    self.nest(|lexer| {
                        lexer.statement();
                    });
                    if self.pos == before {
                        break;
                    }
                }
            }
        }
        if self.close(')') {
            self.body();
        }
    }

    /// Reads `foreach ( $x in … ) { … }`.
    fn each_loop(&mut self) {
        self.take(SpanKind::Keyword, "foreach".len());
        self.lines();
        let option = self.parameter();
        if option > 0 {
            self.take(SpanKind::Option, option);
            self.report(false);
            self.lines();
        }
        if self.peek() != Some('(') {
            return self.missing();
        }
        self.take(SpanKind::Operator, 1);
        self.lines();
        if !self.variable_ahead() {
            return self.missing();
        }
        self.variable();
        self.lines();
        if self.bare_word() != "in" {
            return self.missing();
        }
        self.take(SpanKind::Keyword, "in".len());
        self.lines();
        if self.peek().is_none() {
            return self.missing_command();
        }
        self.nest(Self::chain);
        if self.close(')') {
            self.body();
        }
    }

    /// Reads `do { … } while ( … )`.
    fn repeated(&mut self) {
        self.take(SpanKind::Keyword, "do".len());
        self.lines();
        if self.peek() != Some('{') {
            return self.missing();
        }
        self.block(false);
        if self.clause(&["while", "until"]).is_empty() {
            self.lines();
            return self.missing();
        }
        self.header(false);
    }

    /// Reads `switch ( … ) { … }`.
    fn choice(&mut self) {
        self.take(SpanKind::Keyword, "switch".len());
        self.lines();
        let mut file = false;
        while self.parameter() > 0 {
            let option = self.parameter();
            file = self.rest()[..option].eq_ignore_ascii_case("-file");
            self.take(SpanKind::Option, option);
            self.lines();
            if file {
                if self.peek().is_none() {
                    return self.missing();
                }
                self.argument();
                self.lines();
            }
        }
        if !file && !self.header(false) {
            return;
        }
        self.lines();
        if self.peek() != Some('{') {
            return self.missing();
        }
        self.take(SpanKind::Operator, 1);
        self.nest(Self::clauses);
    }

    /// Reads the `value { … }` pairs of a `switch`.
    fn clauses(&mut self) {
        let mut empty = true;
        loop {
            self.lines();
            match self.peek() {
                None if empty => return self.missing(),
                None => return self.report(true),
                Some('}') => return self.take(SpanKind::Operator, 1),
                Some(';') => self.take(SpanKind::Operator, 1),
                Some(_) => {
                    let before = self.pos;
                    if self.bare_word() == "default" {
                        self.take(SpanKind::Keyword, "default".len());
                    } else {
                        self.argument();
                    }
                    self.body();
                    if self.pos == before {
                        return;
                    }
                    empty = false;
                }
            }
        }
    }

    /// Reads `try { … }` with its `catch` and `finally` parts.
    fn attempt(&mut self) {
        self.take(SpanKind::Keyword, "try".len());
        self.lines();
        if self.peek() != Some('{') {
            return self.missing();
        }
        self.block(false);
        let mut handled = false;
        loop {
            match self.clause(&["catch", "finally"]).as_str() {
                "catch" => {
                    self.lines();
                    self.attributes();
                    self.body();
                }
                "finally" => return self.body(),
                _ if handled => return,
                _ => {
                    self.lines();
                    return self.missing();
                }
            }
            handled = true;
        }
    }

    /// Reads `function name ( … ) { … }`.
    ///
    /// # Arguments
    /// * `keyword` - The length of the keyword.
    fn function(&mut self, keyword: usize) {
        self.take(SpanKind::Keyword, keyword);
        self.lines();
        if self
            .peek()
            .is_none_or(|next| ends_token(next) || is_quote(next))
        {
            return self.missing();
        }
        self.generic(SpanKind::Function);
        self.lines();
        if self.peek() == Some('(') {
            self.parameters();
            self.lines();
        }
        if self.peek() == Some('{') {
            self.block(true);
        } else {
            self.missing();
        }
    }

    /// Reads a parameter list, as in `([int]$x = 1, $y)`.
    fn parameters(&mut self) {
        self.take(SpanKind::Operator, 1);
        self.nest(|lexer| {
            loop {
                lexer.lines();
                match lexer.peek() {
                    Some(',') => lexer.take(SpanKind::Operator, 1),
                    Some('[') => {
                        lexer.type_literal();
                    }
                    Some('=') => {
                        lexer.take(SpanKind::Operator, 1);
                        lexer.lines();
                        lexer.expression(false);
                    }
                    Some('$') if lexer.variable_ahead() => lexer.variable(),
                    _ => break,
                }
            }
            lexer.close(')');
        });
    }

    /// Reads `class name { … }` or `enum name { … }`.
    ///
    /// # Arguments
    /// * `keyword` - The length of the keyword.
    fn type_definition(&mut self, keyword: usize) {
        self.take(SpanKind::Keyword, keyword);
        self.lines();
        let mut name = self.bare_word().len();
        if name == 0 {
            return self.missing();
        }
        self.take(SpanKind::Argument, name);
        self.lines();
        while matches!(self.peek(), Some(':' | ',')) {
            self.take(SpanKind::Operator, 1);
            self.lines();
            name = self.bare_word().len();
            self.take(SpanKind::Argument, name);
            self.lines();
        }
        if self.peek() != Some('{') {
            return self.missing();
        }
        self.take(SpanKind::Operator, 1);
        self.nest(Self::type_members);
    }

    /// Reads the fields and methods of a class or the names of an enum.
    fn type_members(&mut self) {
        loop {
            self.lines();
            let word = self.bare_word();
            match self.peek() {
                None => return self.report(true),
                Some('}') => return self.take(SpanKind::Operator, 1),
                Some('[') => {
                    self.type_literal();
                }
                Some('$') if self.variable_ahead() => self.variable(),
                Some('(') => self.parameters(),
                Some('{') => self.block(true),
                Some('=') => {
                    self.take(SpanKind::Operator, 1);
                    self.lines();
                    if self.peek().is_none() {
                        self.report(false);
                    }
                    self.expression(true);
                }
                Some(_) if MODIFIERS.contains(&word.as_str()) => {
                    self.take(SpanKind::Keyword, word.len());
                }
                Some(_) if !word.is_empty() => self.take(SpanKind::Argument, word.len()),
                Some(other) => {
                    if !";:".contains(other) {
                        self.report(false);
                    }
                    self.take(SpanKind::Operator, other.len_utf8());
                }
            }
        }
    }

    /// Reads `using namespace …` and its relatives.
    ///
    /// # Arguments
    /// * `keyword` - The length of the keyword.
    fn import(&mut self, keyword: usize) {
        self.take(SpanKind::Keyword, keyword);
        self.blanks();
        let kind = self.bare_word();
        if !IMPORTS.contains(&kind.as_str()) {
            return self.missing();
        }
        self.take(SpanKind::Keyword, kind.len());
        self.blanks();
        if self.peek().is_none_or(ends_statement) {
            return self.missing();
        }
        self.argument();
    }

    /// Reads pipelines joined by `&&` and `||`.
    pub(super) fn chain(&mut self) {
        loop {
            self.pipeline();
            self.blanks();
            if !(self.rest().starts_with("&&") || self.rest().starts_with("||")) {
                return;
            }
            self.take(SpanKind::Operator, 2);
            self.lines();
            if self.peek().is_none() {
                return self.missing_command();
            }
        }
    }

    /// Reads commands and values joined by `|`.
    fn pipeline(&mut self) {
        loop {
            self.element();
            self.blanks();
            if !self.piped() {
                return;
            }
            self.take(SpanKind::Operator, 1);
            self.lines();
            match self.peek() {
                None => return self.missing_command(),
                Some(next) if ";)}|".contains(next) || self.rest().starts_with("&&") => {
                    return self.report(false);
                }
                Some(_) => {}
            }
        }
    }

    /// Moves to the `|` that continues a pipeline, on this line or at the start of the next one.
    ///
    /// # Returns
    /// True when it is there.
    fn piped(&mut self) -> bool {
        if self.peek() == Some('|') {
            return !self.rest().starts_with("||");
        }
        let continues = self.rest().strip_prefix('\n').is_some_and(|rest| {
            rest.lines()
                .map(str::trim_start)
                .find(|line| !line.starts_with('#'))
                .is_some_and(|line| line.starts_with('|') && !line.starts_with("||"))
        });
        if continues {
            self.lines();
        }
        continues
    }

    /// Reads one element of a pipeline.
    fn element(&mut self) {
        self.blanks();
        if !self.expression_ahead() {
            return self.command();
        }
        self.expression(true);
        let mut words = Vec::new();
        self.blanks();
        while self.redirection_ahead().is_some() {
            self.redirection(&mut words);
            self.blanks();
        }
    }

    /// Reads a command with its arguments.
    fn command(&mut self) {
        let mut words = Vec::new();
        let invoked = self.invocation();
        if invoked && self.peek().is_none_or(ends_statement) {
            self.report(false);
            if self.at_end() {
                self.decide(Some(words));
            }
            return;
        }
        if invoked && self.expression_ahead() {
            words.push(self.dynamic_name());
        } else if self.redirection_ahead().is_none() {
            let start = self.pos;
            let name = self.generic(SpanKind::Command);
            if self.pos == start {
                return;
            }
            self.name(start, name);
            words.push(typed(start, self.pos));
        }
        self.arguments_of(words);
    }

    /// Reads the `&` or `.` that runs what follows it.
    ///
    /// # Returns
    /// True when one was there.
    fn invocation(&mut self) -> bool {
        let next = self.peek_next();
        let runs = match self.peek() {
            Some('&') => true,
            Some('.') => next
                .is_none_or(|next| next.is_whitespace() || is_quote(next) || "$({".contains(next)),
            _ => false,
        };
        if runs {
            self.take(SpanKind::Operator, 1);
            self.blanks();
        }
        runs
    }

    /// Reads a command named by a string, a variable or a block, as in `& 'my tool'`.
    ///
    /// # Returns
    /// Its place in the text.
    fn dynamic_name(&mut self) -> TypedWord {
        let start = self.pos;
        let name = if self.peek().is_some_and(is_quote) {
            self.string()
        } else {
            self.value();
            None
        };
        if self.peek().is_some_and(|next| matches!(next, '\\' | '/')) {
            self.generic(SpanKind::Command);
        }
        let member = self.members(true);
        self.name(start, name.filter(|_| !member));
        typed(start, self.pos)
    }

    /// Records a command word that ends here.
    ///
    /// # Arguments
    /// * `start` - Where it starts.
    /// * `name` - Its text without quotes, or `None` when only the shell knows it.
    fn name(&mut self, start: usize, name: Option<String>) {
        self.commands.push(CommandWord {
            range: start..self.pos,
            name,
        });
    }

    /// Reads the arguments and redirections of a command.
    ///
    /// # Arguments
    /// * `words` - The command word, if there is one.
    fn arguments_of(&mut self, mut words: Vec<TypedWord>) {
        let mut value = false;
        loop {
            self.blanks();
            let Some(next) = self.peek() else {
                break;
            };
            if ends_statement(next) {
                break;
            }
            if next == ',' {
                if !value {
                    self.report(false);
                }
                self.take(SpanKind::Operator, 1);
                self.lines();
                if self.peek().is_none() {
                    self.missing();
                }
                value = false;
                continue;
            }
            if self.redirection_ahead().is_some() {
                self.redirection(&mut words);
                value = false;
                continue;
            }
            let start = self.pos;
            if self.verbatim() {
                words.push(typed(start, self.pos));
                continue;
            }
            value = self.argument();
            if self.pos == start {
                break;
            }
            words.push(typed(start, self.pos));
        }
        if self.at_end() {
            self.decide(Some(words));
        }
    }

    /// Reads `--%` and the text it hands over untouched.
    ///
    /// # Returns
    /// False when it is not here.
    fn verbatim(&mut self) -> bool {
        let Some(after) = self.rest().strip_prefix(VERBATIM) else {
            return false;
        };
        if !after.chars().next().is_none_or(ends_token) {
            return false;
        }
        self.take(SpanKind::Option, VERBATIM.len());
        let gap = after.len() - after.trim_start_matches([' ', '\t']).len();
        let mut quoted = false;
        let end = after
            .char_indices()
            .find(|(at, character)| {
                quoted ^= *character == '"';
                *character == '\n'
                    || (!quoted && (*character == '|' || after[*at..].starts_with("&&")))
            })
            .map_or(after.len(), |(at, _)| at);
        let text = after[..end].trim_end();
        if text.len() > gap {
            self.pos += gap;
            self.take(SpanKind::Argument, text.len() - gap);
        }
        true
    }

    /// Reads one argument.
    ///
    /// # Returns
    /// True when it is a value, false for a parameter name.
    fn argument(&mut self) -> bool {
        let parameter = self.parameter();
        if parameter > 0 {
            self.take(SpanKind::Option, parameter);
            let named = self.text[..self.pos].ends_with(':');
            if named && self.peek().is_none_or(char::is_whitespace) {
                self.blanks();
                if self.peek().is_none_or(ends_statement) {
                    self.report(false);
                }
            }
            return false;
        }
        let dashes: String = self.rest().chars().take_while(|c| is_dash(*c)).collect();
        if dashes.chars().count() == 2 {
            let after = self.rest()[dashes.len()..].chars().next();
            if after.is_none_or(ends_token) {
                self.take(SpanKind::Operator, dashes.len());
                return false;
            }
        }
        match self.peek() {
            Some('$') if self.expands() => self.variable_argument(),
            Some('(' | '{') => {
                self.value();
                self.members(true);
            }
            Some('@') if self.expression_ahead() => {
                let splat = !self
                    .peek_next()
                    .is_some_and(|c| "({".contains(c) || is_quote(c));
                if splat {
                    let waits = self.waits;
                    self.value();
                    self.waits = waits;
                } else {
                    self.value();
                    self.members(true);
                }
            }
            Some(quote) if is_quote(quote) => {
                self.string();
                self.members(true);
            }
            Some(first) => {
                let kind = if is_dash(first) {
                    SpanKind::Option
                } else {
                    SpanKind::Argument
                };
                self.generic(kind);
            }
            None => {}
        }
        true
    }

    /// Reads an argument that starts with a variable, alone, with members or as part of a word.
    fn variable_argument(&mut self) {
        if self.peek_next() == Some('(') {
            self.value();
            self.members(true);
            return;
        }
        self.variable();
        if !self.members(true) && !self.peek().is_none_or(ends_token) {
            self.generic(SpanKind::Argument);
        }
    }

    /// Reads a redirection and the file it names.
    ///
    /// # Arguments
    /// * `words` - The words of the command, which the file joins.
    fn redirection(&mut self, words: &mut Vec<TypedWord>) {
        let Some((range, joins)) = self.redirection_ahead() else {
            return;
        };
        if self.text[range.clone()].starts_with('<') {
            self.report(false);
        }
        self.take(SpanKind::Redirection, range.len());
        if joins {
            return;
        }
        self.blanks();
        let start = self.pos;
        if self.peek().is_none_or(ends_statement) {
            self.report(false);
        } else {
            self.argument();
        }
        words.push(TypedWord {
            range: start..self.pos,
            file: true,
        });
    }
}

/// Builds a plain word of a command.
///
/// # Arguments
/// * `start` - Where it starts.
/// * `end` - Where it ends.
///
/// # Returns
/// The word.
fn typed(start: usize, end: usize) -> TypedWord {
    TypedWord {
        range: start..end,
        file: false,
    }
}

/// Tells whether a character ends a command.
///
/// # Arguments
/// * `character` - The character.
///
/// # Returns
/// True for line breaks, `;`, `|`, `&` and closing brackets.
fn ends_statement(character: char) -> bool {
    "\n;|&)}".contains(character)
}
