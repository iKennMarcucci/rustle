use super::Lexer;
use super::token::{identifier_length, is_dash, is_quote, number_length};
use crate::syntax::SpanKind;

const UNARY: &[&str] = &["not", "bnot", "split", "isplit", "csplit", "join"];
const BINARY: &[&str] = &[
    "and", "or", "xor", "band", "bor", "bxor", "shl", "shr", "is", "isnot", "as", "f", "join",
];
const COMPARISONS: &[&str] = &[
    "eq",
    "ne",
    "gt",
    "ge",
    "lt",
    "le",
    "like",
    "notlike",
    "match",
    "notmatch",
    "replace",
    "contains",
    "notcontains",
    "in",
    "notin",
    "split",
];
const OPERATORS: &[&str] = &[
    "??=", "..", "??", "+=", "-=", "*=", "/=", "%=", "=", "+", "-", "*", "/", "%",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Operand,
    Statement,
    End,
}

impl Lexer<'_> {
    /// Tells whether a value starts here rather than a command name.
    ///
    /// # Returns
    /// True for variables, strings, numbers, brackets of every kind and unary operators.
    pub(super) fn expression_ahead(&self) -> bool {
        let rest = self.rest();
        let next = self.peek_next();
        let named = |next: Option<char>| next.is_some_and(|c| c.is_alphanumeric() || c == '_');
        match self.peek() {
            Some('$') => self.expands(),
            Some('(' | '{' | ',') => true,
            Some('@') => named(next) || next.is_some_and(|c| "({".contains(c) || is_quote(c)),
            Some('[') => {
                let name = rest[1..].trim_start();
                name.is_empty() || identifier_length(name) > 0
            }
            Some('!') => !named(next) || next.is_some_and(|c| c.is_ascii_digit()),
            Some('+') => !next.is_some_and(|c| c.is_ascii_digit()) || number_length(rest) > 0,
            Some(dash) if is_dash(dash) => {
                self.unary_word() > 0
                    || number_length(rest) > 0
                    || next.is_none_or(|c| {
                        is_dash(c) || c.is_whitespace() || "$(@[{".contains(c) || is_quote(c)
                    })
            }
            Some(first) => is_quote(first) || number_length(rest) > 0,
            None => false,
        }
    }

    /// Measures a unary operator word such as `-not`.
    ///
    /// # Returns
    /// Its length in bytes, or zero.
    fn unary_word(&self) -> usize {
        let length = self.dash_word();
        if length > 0 && known(&self.rest()[..length], UNARY) {
            length
        } else {
            0
        }
    }

    /// Reads operands joined by operators, or an assignment.
    ///
    /// # Arguments
    /// * `lists` - Whether commas belong to it.
    pub(super) fn expression(&mut self, lists: bool) {
        let mut choices = 0usize;
        loop {
            self.operand(lists);
            self.blanks();
            match self.operator(lists, &mut choices) {
                Next::Operand => {
                    self.lines();
                }
                Next::Statement => {
                    self.lines();
                    if self.peek().is_none() {
                        self.missing_command();
                    } else {
                        self.nest(|lexer| {
                            lexer.statement();
                        });
                    }
                    return;
                }
                Next::End => break,
            }
        }
        if choices > 0 {
            self.missing();
        }
    }

    /// Reads the operator between two operands.
    ///
    /// # Arguments
    /// * `lists` - Whether commas belong to the expression.
    /// * `choices` - How many `?` still wait for their `:`; updated.
    ///
    /// # Returns
    /// What must follow, or that the expression ends here.
    fn operator(&mut self, lists: bool, choices: &mut usize) -> Next {
        let rest = self.rest();
        let word = self.dash_word();
        if word > 0 {
            if binary(&rest[..word]) {
                self.take(SpanKind::Operator, word);
            } else {
                self.take(SpanKind::Option, word);
                self.report(false);
            }
            return Next::Operand;
        }
        if rest.starts_with(',') {
            if !lists {
                return Next::End;
            }
            self.take(SpanKind::Operator, 1);
            return Next::Operand;
        }
        if rest.starts_with(':') && *choices > 0 {
            *choices -= 1;
            self.take(SpanKind::Operator, 1);
            return Next::Operand;
        }
        if self.peek().is_some_and(is_dash) && !rest.starts_with("-=") {
            self.take(SpanKind::Operator, self.peek().map_or(0, char::len_utf8));
            return Next::Operand;
        }
        if let Some(operator) = OPERATORS.iter().find(|known| rest.starts_with(**known)) {
            self.take(SpanKind::Operator, operator.len());
            return if operator.ends_with('=') {
                Next::Statement
            } else {
                Next::Operand
            };
        }
        if rest.starts_with('?') {
            *choices += 1;
            self.take(SpanKind::Operator, 1);
            return Next::Operand;
        }
        Next::End
    }

    /// Reads one operand with its unary operators, casts and members.
    ///
    /// # Arguments
    /// * `lists` - Whether a leading comma may build a list.
    fn operand(&mut self, lists: bool) {
        loop {
            let rest = self.rest();
            let word = self.unary_word();
            if word > 0 {
                self.take(SpanKind::Operator, word);
            } else if rest.starts_with('[') {
                if !self.type_operand() {
                    return;
                }
                continue;
            } else if rest.starts_with("++") || rest.starts_with("--") {
                self.take(SpanKind::Operator, 2);
            } else if rest.starts_with('!') || (lists && rest.starts_with(',')) {
                self.take(SpanKind::Operator, 1);
            } else if number_length(rest) == 0
                && self.peek().is_some_and(|c| c == '+' || is_dash(c))
            {
                self.take(SpanKind::Operator, self.peek().map_or(0, char::len_utf8));
            } else {
                break;
            }
            self.lines();
        }
        if self.value() {
            self.members(false);
        } else {
            self.missing();
        }
    }

    /// Reads a type name, which is a value of its own or converts what follows it.
    ///
    /// # Returns
    /// True when a value follows that the type applies to.
    fn type_operand(&mut self) -> bool {
        let attribute = self.type_literal();
        if !self.rest().starts_with('[') && self.members(false) {
            return false;
        }
        self.blanks();
        if self.expression_ahead() && !self.rest().starts_with(',') {
            return true;
        }
        if attribute {
            self.missing();
        }
        false
    }

    /// Reads a value that is not a bare word.
    ///
    /// # Returns
    /// False when none starts here.
    pub(super) fn value(&mut self) -> bool {
        let rest = self.rest();
        match self.peek() {
            Some('$') if self.peek_next() == Some('(') => self.sub_expression(),
            Some('$') if self.expands() => self.variable(),
            Some('(') => self.parentheses(),
            Some('{') => self.block(true),
            Some('@') if rest.starts_with("@(") => self.array(),
            Some('@') if rest.starts_with("@{") => self.table(),
            Some('@') if self.peek_next().is_some_and(is_quote) => self.here_string(),
            Some('@') => {
                self.take(SpanKind::Expansion, 1 + word_length(&rest[1..]));
                self.report(false);
            }
            Some(quote) if is_quote(quote) => {
                self.string();
            }
            Some(_) if number_length(rest) > 0 => {
                self.take(SpanKind::Argument, number_length(rest));
            }
            _ => return false,
        }
        true
    }

    /// Reads the members, indexes and calls attached to a value.
    ///
    /// # Arguments
    /// * `argument` - Whether the value is an argument, where `++` and a lone `.` are text.
    ///
    /// # Returns
    /// True when there was at least one.
    pub(super) fn members(&mut self, argument: bool) -> bool {
        let start = self.pos;
        loop {
            let rest = self.rest();
            let optional = rest.starts_with("?.") && !rest.starts_with("?..") && !argument;
            if optional || rest.starts_with("::") {
                self.take(SpanKind::Operator, 2);
                self.member();
            } else if rest.starts_with('.') && self.member_ahead(argument) {
                self.take(SpanKind::Operator, 1);
                self.member();
            } else if rest.starts_with('[') || (rest.starts_with("?[") && !argument) {
                self.take(SpanKind::Operator, rest.find('[').map_or(1, |at| at + 1));
                self.nest(|lexer| lexer.index());
            } else {
                break;
            }
        }
        if !argument {
            let gap = self.rest().len() - self.rest().trim_start_matches([' ', '\t']).len();
            let after = &self.rest()[gap..];
            if after.starts_with("++") || after.starts_with("--") {
                self.pos += gap;
                self.take(SpanKind::Operator, 2);
            }
        }
        self.pos > start
    }

    /// Tells whether the `.` here leads to a member.
    ///
    /// # Arguments
    /// * `argument` - Whether the value before it is an argument.
    ///
    /// # Returns
    /// False for a range, and in arguments for a dot that is only text.
    fn member_ahead(&self, argument: bool) -> bool {
        let next = self.peek_next();
        if !argument {
            return next != Some('.');
        }
        next.is_some_and(|c| c.is_alphanumeric() || c == '_' || "$({".contains(c) || is_quote(c))
    }

    /// Reads a member name, with its arguments when it is called.
    fn member(&mut self) {
        self.lines();
        let length = word_length(self.rest());
        if length > 0 {
            self.take(SpanKind::Argument, length);
        } else if self.peek() == Some('[') {
            self.type_literal();
        } else if self.peek() == Some('@') || !self.value() {
            self.missing();
            return;
        }
        match self.peek() {
            Some('(') => {
                self.take(SpanKind::Operator, 1);
                self.nest(|lexer| lexer.arguments());
            }
            Some('{') => self.block(true),
            _ => {}
        }
    }

    /// Reads the values between the parentheses of a call.
    fn arguments(&mut self) {
        self.lines();
        if self.peek().is_some_and(|next| next != ')') {
            self.expression(true);
        }
        self.close(')');
    }

    /// Reads the value between the brackets of an index.
    fn index(&mut self) {
        self.lines();
        if self.peek().is_some() {
            self.expression(true);
        }
        self.close(']');
    }

    /// Reads `$( … )`.
    pub(super) fn sub_expression(&mut self) {
        self.take(SpanKind::Expansion, 2);
        self.nest(|lexer| lexer.enclosed(SpanKind::Expansion, ')'));
    }

    /// Reads `@( … )`.
    fn array(&mut self) {
        self.take(SpanKind::Operator, 2);
        self.nest(|lexer| lexer.enclosed(SpanKind::Operator, ')'));
    }

    /// Reads statements up to a closing character that must come.
    ///
    /// # Arguments
    /// * `kind` - The kind of the closing character.
    /// * `close` - The closing character.
    pub(super) fn enclosed(&mut self, kind: SpanKind, close: char) {
        if self.statements(Some(close)) {
            self.take(kind, 1);
        } else {
            self.report(true);
        }
    }

    /// Reads `( … )`, which holds one pipeline.
    fn parentheses(&mut self) {
        self.take(SpanKind::Operator, 1);
        self.nest(|lexer| {
            lexer.lines();
            match lexer.peek() {
                None => lexer.missing_command(),
                Some(')') => lexer.report(false),
                Some(_) => lexer.chain(),
            }
            lexer.close(')');
        });
    }

    /// Reads `{ … }`.
    ///
    /// # Arguments
    /// * `script` - Whether it may start with `param`, `begin`, `process` or `end`.
    pub(super) fn block(&mut self, script: bool) {
        self.take(SpanKind::Operator, 1);
        self.nest(|lexer| {
            if script {
                lexer.script(Some('}'));
            } else {
                lexer.enclosed(SpanKind::Operator, '}');
            }
        });
    }

    /// Reads `@{ key = value; … }`.
    fn table(&mut self) {
        self.take(SpanKind::Operator, 2);
        self.nest(|lexer| {
            loop {
                lexer.lines();
                match lexer.peek() {
                    None => return lexer.report(true),
                    Some('}') => return lexer.take(SpanKind::Operator, 1),
                    Some(';') => lexer.take(SpanKind::Operator, 1),
                    Some(_) => lexer.entry(),
                }
            }
        });
    }

    /// Reads one `key = value` of a table.
    fn entry(&mut self) {
        let name = word_length(self.rest());
        if name > 0 {
            self.take(SpanKind::Argument, name);
        } else if self.peek() == Some('[') {
            self.type_literal();
        } else if !self.value() {
            self.report(false);
            let length = self.peek().map_or(0, char::len_utf8);
            return self.take(SpanKind::Operator, length);
        }
        self.members(true);
        self.blanks();
        if self.peek() != Some('=') {
            return self.report(false);
        }
        self.take(SpanKind::Operator, 1);
        self.lines();
        match self.peek() {
            None => self.missing_command(),
            Some(';' | '}') => self.report(false),
            Some(_) => {
                self.statement();
            }
        }
        self.blanks();
        if !matches!(self.peek(), None | Some('\n' | ';' | '}')) {
            self.report(false);
        }
    }

    /// Reads `[Type]`, `[Type[…]]` or `[Attribute(…)]`.
    ///
    /// # Returns
    /// True for an attribute with arguments.
    pub(super) fn type_literal(&mut self) -> bool {
        let mut attribute = false;
        self.take(SpanKind::Operator, 1);
        self.nest(|lexer| {
            lexer.lines();
            if lexer.peek().is_none() {
                return lexer.missing();
            }
            loop {
                let length = lexer
                    .rest()
                    .find(|c: char| !(c.is_alphanumeric() || "_.+`".contains(c)))
                    .unwrap_or(lexer.rest().len());
                lexer.take(SpanKind::Argument, length);
                lexer.blanks();
                match lexer.peek() {
                    Some('[') => {
                        lexer.type_literal();
                    }
                    Some(',') => lexer.take(SpanKind::Operator, 1),
                    Some('(') => {
                        attribute = true;
                        lexer.take(SpanKind::Operator, 1);
                        lexer.attribute_arguments();
                    }
                    Some(']') => return lexer.take(SpanKind::Operator, 1),
                    _ => return lexer.report(false),
                }
                lexer.blanks();
            }
        });
        attribute
    }

    /// Reads the arguments of an attribute, as in `Mandatory, Position = 0`.
    fn attribute_arguments(&mut self) {
        loop {
            self.lines();
            let name = word_length(self.rest());
            match self.peek() {
                None | Some(')') => break,
                Some(',' | '=') => self.take(SpanKind::Operator, 1),
                Some(_) if name > 0 && number_length(self.rest()) == 0 => {
                    self.take(SpanKind::Argument, name);
                }
                Some(_) if self.expression_ahead() => self.expression(false),
                Some(_) => break,
            }
        }
        self.close(')');
    }
}

/// Tells whether a word is a binary operator.
///
/// # Arguments
/// * `word` - The word with its dash.
///
/// # Returns
/// True in any case, also with the `i` and `c` prefixes comparisons take.
fn binary(word: &str) -> bool {
    let name: String = word
        .chars()
        .skip(1)
        .collect::<String>()
        .to_ascii_lowercase();
    BINARY.contains(&name.as_str())
        || COMPARISONS.contains(&name.as_str())
        || name
            .strip_prefix(['i', 'c'])
            .is_some_and(|plain| COMPARISONS.contains(&plain))
}

/// Tells whether a word is one of the given operators.
///
/// # Arguments
/// * `word` - The word with its dash.
/// * `names` - The operators in lower case without the dash.
///
/// # Returns
/// True in any case.
fn known(word: &str, names: &[&str]) -> bool {
    names.iter().any(|name| {
        word.char_indices()
            .nth(1)
            .is_some_and(|(at, _)| word[at..].eq_ignore_ascii_case(name))
    })
}

/// Measures a run of letters, digits and underscores.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// Its length in bytes.
fn word_length(text: &str) -> usize {
    text.find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(text.len())
}
