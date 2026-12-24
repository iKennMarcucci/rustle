use std::borrow::Cow;

use rustle_core::path_style;
use rustle_core::platform::Platform;

use crate::model::{Job, Policy, is_name};
use crate::shell::{StepShell, same_variable, secret_reference};

pub const MAX_VALUE_BYTES: usize = 4096;
pub const SECRET_PREFIX: &str = "RUSTLE_SECRET_";
pub const MASK: &str = "••••••";
pub const MIN_MASKED_CHARS: usize = 4;

const OPEN: &str = "{{";
const CLOSE: &str = "}}";
const ESCAPE: u8 = b'\\';
const LITERAL_OPEN: &str = "{{{{";
const LITERAL_CLOSE: &str = "}}}}";
const SINGLE_QUOTES: [char; 5] = ['\'', '‘', '’', '‚', '‛'];
const DOUBLE_QUOTES: [char; 4] = ['"', '“', '”', '„'];
const PLAIN_IN_POWERSHELL: &str = "-_./\\:=+@%~^!*?";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueProblem {
    Empty,
    TooLong,
    Multiline,
    UnsafeInCmd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub name: String,
    pub value: String,
    pub secret: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedStep {
    pub command: String,
    pub policy: Policy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub steps: Vec<ResolvedStep>,
    pub env: Vec<(String, String)>,
    pub cwd: String,
    pub secrets: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    Value { name: String, problem: ValueProblem },
    CwdRelative(String),
    CwdNetworkInCmd(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece<'a> {
    Text(&'a str),
    Placeholder(&'a str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quote {
    None,
    Single,
    Double,
    Dollar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PowerShellText {
    quote: Quote,
    escaped: bool,
}

impl PowerShellText {
    /// Starts at the beginning of a command, outside quotes.
    ///
    /// # Returns
    /// The state.
    fn new() -> Self {
        Self {
            quote: Quote::None,
            escaped: false,
        }
    }

    /// Moves over one character as PowerShell does.
    ///
    /// # Arguments
    /// * `c` - The character.
    fn read(&mut self, c: char) {
        if std::mem::take(&mut self.escaped) {
            return;
        }
        self.quote = match self.quote {
            Quote::Single if SINGLE_QUOTES.contains(&c) => Quote::None,
            Quote::Single => Quote::Single,
            quote if c == '`' => {
                self.escaped = true;
                quote
            }
            Quote::Double if DOUBLE_QUOTES.contains(&c) => Quote::None,
            Quote::None if SINGLE_QUOTES.contains(&c) => Quote::Single,
            Quote::None if DOUBLE_QUOTES.contains(&c) => Quote::Double,
            quote => quote,
        };
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PowerShellWriter {
    out: String,
    state: PowerShellText,
    joined: bool,
    closed: Quote,
    start: usize,
    literal: String,
}

impl PowerShellWriter {
    /// Starts an empty command.
    ///
    /// # Returns
    /// The writer.
    fn new() -> Self {
        Self {
            out: String::new(),
            state: PowerShellText::new(),
            joined: false,
            closed: Quote::None,
            start: 0,
            literal: String::new(),
        }
    }

    /// Writes a character so that a double-quoted string holds it as it is.
    ///
    /// # Arguments
    /// * `c` - The character.
    fn hold(&mut self, c: char) {
        if c == '`' || c == '$' || DOUBLE_QUOTES.contains(&c) {
            self.out.push('`');
        }
        self.out.push(c);
    }

    /// Writes the reference to a secret, going on with the string that ends right before it or in a new one.
    ///
    /// # Arguments
    /// * `reference` - The reference.
    fn secret(&mut self, reference: &str) {
        if self.state.quote == Quote::None && !self.joined {
            self.joined = true;
            match self.closed {
                Quote::Double => {
                    self.out.pop();
                }
                Quote::Single => {
                    self.out.truncate(self.start);
                    self.out.push('"');
                    let literal = std::mem::take(&mut self.literal);
                    literal.chars().for_each(|c| self.hold(c));
                }
                Quote::None | Quote::Dollar => self.out.push('"'),
            }
        }
        self.out.push_str(reference);
        self.closed = Quote::None;
        self.state.escaped = false;
    }

    /// Writes a character of the command, inside the string of a secret while it touches it.
    ///
    /// # Arguments
    /// * `c` - The character.
    fn text(&mut self, c: char) {
        let before = self.state.quote;
        self.state.read(c);
        let edge = self.state.quote != before;
        let outside = before == Quote::None;
        let doubled = edge && outside && self.closed == self.state.quote;
        let literal = doubled || (before == Quote::Single && !edge);
        if self.joined && literal {
            self.hold(c);
        } else if !(self.joined && edge) {
            if self.joined && outside && !c.is_alphanumeric() && !PLAIN_IN_POWERSHELL.contains(c) {
                self.out.push('"');
                self.joined = false;
            }
            if literal {
                self.literal.push(c);
            } else if edge && outside {
                self.literal.clear();
                self.start = self.out.len();
            }
            self.out.push(c);
        }
        self.closed = if edge { before } else { Quote::None };
    }

    /// Ends the command.
    ///
    /// # Returns
    /// Its text.
    fn finish(mut self) -> String {
        if self.joined {
            self.out.push('"');
        }
        self.out
    }
}

/// Splits a text into literal text and placeholders, turning `\{{name}}`, or `{{{{name}}}}` on Windows, into the literal `{{name}}`.
///
/// # Arguments
/// * `text` - The text.
/// * `shell` - The job's shell, `None` for the login shell of macOS.
///
/// # Returns
/// The pieces in order.
fn pieces(text: &str, shell: Option<StepShell>) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut search = 0;
    while let Some(offset) = text[search..].find(OPEN) {
        let open = search + offset;
        if let Some(literal) = shell.and_then(|_| literal_at(&text[open..])) {
            let inner = open + OPEN.len();
            let end = inner + literal.len();
            pieces.push(Piece::Text(&text[start..open]));
            pieces.push(Piece::Text(literal));
            start = end + CLOSE.len();
            search = start;
            continue;
        }
        let Some(name) = name_at(&text[open + OPEN.len()..]) else {
            search = open + 1;
            continue;
        };
        let end = open + OPEN.len() + name.len() + CLOSE.len();
        if shell.is_none() && open > start && text.as_bytes()[open - 1] == ESCAPE {
            pieces.push(Piece::Text(&text[start..open - 1]));
            pieces.push(Piece::Text(&text[open..end]));
        } else {
            pieces.push(Piece::Text(&text[start..open]));
            pieces.push(Piece::Placeholder(name));
        }
        start = end;
        search = end;
    }
    pieces.push(Piece::Text(&text[start..]));
    pieces.retain(|piece| *piece != Piece::Text(""));
    pieces
}

/// Reads `{{{{name}}}}`, which writes a placeholder instead of filling it in where a backslash belongs to paths.
///
/// # Arguments
/// * `text` - The text from its first brace on.
///
/// # Returns
/// The `{{name}}` it stands for, or `None` for anything else.
fn literal_at(text: &str) -> Option<&str> {
    let name = name_at(text.strip_prefix(LITERAL_OPEN)?)?;
    let end = OPEN.len() + OPEN.len() + name.len() + CLOSE.len();
    text[end - CLOSE.len()..]
        .starts_with(LITERAL_CLOSE)
        .then(|| &text[OPEN.len()..end])
}

/// Reads a placeholder name followed by `}}` at the start of a text.
///
/// # Arguments
/// * `rest` - The text after `{{`.
///
/// # Returns
/// The name, or `None` when no valid name is closed right after it.
fn name_at(rest: &str) -> Option<&str> {
    let length = rest
        .bytes()
        .position(|byte| !(byte.is_ascii_alphanumeric() || byte == b'_'))
        .unwrap_or(rest.len());
    let name = &rest[..length];
    (is_name(name) && rest[length..].starts_with(CLOSE)).then_some(name)
}

/// Finds the placeholders of a text.
///
/// # Arguments
/// * `text` - The text.
/// * `shell` - The job's shell, `None` for the login shell of macOS.
///
/// # Returns
/// Their names in order, repeats included.
pub fn placeholders(text: &str, shell: Option<StepShell>) -> Vec<&str> {
    pieces(text, shell)
        .into_iter()
        .filter_map(|piece| match piece {
            Piece::Placeholder(name) => Some(name),
            Piece::Text(_) => None,
        })
        .collect()
}

/// Tells whether a text starts with a placeholder.
///
/// # Arguments
/// * `text` - The text.
/// * `shell` - The job's shell, `None` for the login shell of macOS.
///
/// # Returns
/// True when its first piece is a placeholder.
pub fn starts_with_placeholder(text: &str, shell: Option<StepShell>) -> bool {
    matches!(pieces(text, shell).first(), Some(Piece::Placeholder(_)))
}

/// Finds the placeholders a shell would see inside single quotes, where a variable does not expand.
///
/// # Arguments
/// * `command` - The command.
/// * `shell` - The job's shell, `None` for the login shell of macOS.
///
/// # Returns
/// Their names in order; none for Command Prompt, where single quotes mean nothing.
pub fn single_quoted_placeholders(command: &str, shell: Option<StepShell>) -> Vec<&str> {
    match shell {
        Some(StepShell::CommandPrompt) => Vec::new(),
        Some(shell) if shell.is_powershell() => quoted_for_powershell(command, shell),
        _ => quoted_for_bash(command, shell),
    }
}

/// Finds the placeholders PowerShell would see inside single quotes.
///
/// # Arguments
/// * `command` - The command.
/// * `shell` - Which PowerShell.
///
/// # Returns
/// Their names in order.
fn quoted_for_powershell(command: &str, shell: StepShell) -> Vec<&str> {
    let mut state = PowerShellText::new();
    let mut found = Vec::new();
    for piece in pieces(command, Some(shell)) {
        match piece {
            Piece::Placeholder(name) => {
                if state.quote == Quote::Single {
                    found.push(name);
                }
                state.escaped = false;
            }
            Piece::Text(text) => text.chars().for_each(|c| state.read(c)),
        }
    }
    found
}

/// Finds the placeholders zsh or bash would see inside single quotes.
///
/// # Arguments
/// * `command` - The command.
/// * `shell` - Git Bash, or `None` for the login shell of macOS.
///
/// # Returns
/// Their names in order.
fn quoted_for_bash(command: &str, shell: Option<StepShell>) -> Vec<&str> {
    let mut quote = Quote::None;
    let mut escaped = false;
    let mut found = Vec::new();
    for piece in pieces(command, shell) {
        match piece {
            Piece::Placeholder(name) => {
                if matches!(quote, Quote::Single | Quote::Dollar) {
                    found.push(name);
                }
                escaped = false;
            }
            Piece::Text(text) => {
                let mut chars = text.chars().peekable();
                while let Some(c) = chars.next() {
                    if escaped {
                        escaped = false;
                        continue;
                    }
                    quote = match (quote, c) {
                        (Quote::None | Quote::Double | Quote::Dollar, '\\') => {
                            escaped = true;
                            quote
                        }
                        (Quote::None, '\'') => Quote::Single,
                        (Quote::None, '"') => Quote::Double,
                        (Quote::None, '$') if chars.peek() == Some(&'\'') => {
                            chars.next();
                            Quote::Dollar
                        }
                        (Quote::Single | Quote::Dollar, '\'') | (Quote::Double, '"') => Quote::None,
                        _ => quote,
                    };
                }
            }
        }
    }
    found
}

/// Checks a value typed for a variable.
///
/// # Arguments
/// * `value` - The value.
///
/// # Returns
/// The problem, or `None` when it can be used.
pub fn value_problem(value: &str) -> Option<ValueProblem> {
    if value.is_empty() {
        Some(ValueProblem::Empty)
    } else if value.contains(['\n', '\r', '\0']) {
        Some(ValueProblem::Multiline)
    } else if value.len() > MAX_VALUE_BYTES {
        Some(ValueProblem::TooLong)
    } else {
        None
    }
}

/// Fills in a command: values as text, secrets as a reference to the environment variable that holds them.
///
/// # Arguments
/// * `text` - The command.
/// * `bindings` - The values.
/// * `shell` - The job's shell, `None` for the login shell of macOS.
///
/// # Returns
/// The command the shell runs.
///
/// # Errors
/// `Missing` with the first placeholder that has no value or an empty one.
pub fn render_command(
    text: &str,
    bindings: &[Binding],
    shell: Option<StepShell>,
) -> Result<String, Missing> {
    match shell {
        Some(shell) if shell.is_powershell() => render_for_powershell(text, bindings, shell),
        _ => render(text, bindings, shell, true),
    }
}

/// Fills in a command for PowerShell, which reads a variable beside other text as text, as a member or as another argument unless both are inside one pair of quotes.
///
/// # Arguments
/// * `text` - The command.
/// * `bindings` - The values.
/// * `shell` - Which PowerShell.
///
/// # Returns
/// The command, with a secret outside quotes in one string with the strings that touch it and the text on its right.
///
/// # Errors
/// `Missing` with the first placeholder that has no value or an empty one.
fn render_for_powershell(
    text: &str,
    bindings: &[Binding],
    shell: StepShell,
) -> Result<String, Missing> {
    let mut writer = PowerShellWriter::new();
    for piece in pieces(text, Some(shell)) {
        match piece {
            Piece::Text(text) => text.chars().for_each(|c| writer.text(c)),
            Piece::Placeholder(name) => {
                let binding = bound(bindings, Some(shell), name)?;
                if binding.secret {
                    writer.secret(&secret_reference(Some(shell), &binding.name));
                } else {
                    binding.value.chars().for_each(|c| writer.text(c));
                }
            }
        }
    }
    Ok(writer.finish())
}

/// Fills in a text with every value as text, secrets included.
///
/// # Arguments
/// * `text` - An environment value or a folder.
/// * `bindings` - The values.
/// * `shell` - The job's shell, `None` for the login shell of macOS.
///
/// # Returns
/// The text.
///
/// # Errors
/// `Missing` with the first placeholder that has no value or an empty one.
pub fn render_value(
    text: &str,
    bindings: &[Binding],
    shell: Option<StepShell>,
) -> Result<String, Missing> {
    render(text, bindings, shell, false)
}

/// Fills in the placeholders of a text.
///
/// # Arguments
/// * `text` - The text.
/// * `bindings` - The values.
/// * `shell` - The job's shell, `None` for the login shell of macOS.
/// * `hide_secrets` - Writes secrets as `${RUSTLE_SECRET_name}`, or the shell's own form of it, instead of their value.
///
/// # Returns
/// The text.
///
/// # Errors
/// `Missing` with the first placeholder that has no value or an empty one.
fn render(
    text: &str,
    bindings: &[Binding],
    shell: Option<StepShell>,
    hide_secrets: bool,
) -> Result<String, Missing> {
    let mut out = String::with_capacity(text.len());
    for piece in pieces(text, shell) {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Placeholder(name) => {
                let binding = bound(bindings, shell, name)?;
                if binding.secret && hide_secrets {
                    out.push_str(&secret_reference(shell, &binding.name));
                } else {
                    out.push_str(&binding.value);
                }
            }
        }
    }
    Ok(out)
}

/// Finds the value of a placeholder.
///
/// # Arguments
/// * `bindings` - The values.
/// * `shell` - The job's shell, `None` for the login shell of macOS.
/// * `name` - The placeholder's name.
///
/// # Returns
/// The value.
///
/// # Errors
/// `Missing` when it has none or an empty one.
fn bound<'a>(
    bindings: &'a [Binding],
    shell: Option<StepShell>,
    name: &str,
) -> Result<&'a Binding, Missing> {
    bindings
        .iter()
        .find(|binding| same_variable(shell, &binding.name, name) && !binding.value.is_empty())
        .ok_or_else(|| Missing(name.to_string()))
}

/// Names the environment variable that carries a secret to a step.
///
/// # Arguments
/// * `name` - The variable name.
///
/// # Returns
/// `RUSTLE_SECRET_` followed by the name.
pub fn secret_env(name: &str) -> String {
    format!("{SECRET_PREFIX}{name}")
}

/// Fills in a job with the values typed at play.
///
/// # Arguments
/// * `job` - The job.
/// * `values` - One value per variable name.
/// * `home` - The home folder, for an empty folder and `~`.
///
/// # Returns
/// The commands, the job's environment followed by the secrets, the folder and the secret values.
///
/// # Errors
/// Every variable whose value is missing or unusable, and a folder that is not absolute or that the shell cannot start in.
pub fn resolve(
    job: &Job,
    values: &[(String, String)],
    home: &str,
) -> Result<Resolved, Vec<ResolveError>> {
    let shell = job.shell;
    let variables = job.variables();
    let mut errors = Vec::new();
    let mut bindings = Vec::new();
    for variable in &variables {
        let value = values
            .iter()
            .find(|(name, _)| *name == variable.name)
            .map_or("", |(_, value)| value.as_str());
        let unsafe_value = || {
            variable
                .secret
                .then(|| job.secret_problem(&variable.name, value))
                .flatten()
        };
        match value_problem(value).or_else(unsafe_value) {
            Some(problem) => errors.push(ResolveError::Value {
                name: variable.name.clone(),
                problem,
            }),
            None => bindings.push(Binding {
                name: variable.name.clone(),
                value: value.to_string(),
                secret: variable.secret,
            }),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let rendered = || -> Result<Resolved, Missing> {
        let steps = job
            .steps
            .iter()
            .map(|step| {
                Ok(ResolvedStep {
                    command: render_command(&step.command, &bindings, shell)?,
                    policy: step.policy,
                })
            })
            .collect::<Result<Vec<_>, Missing>>()?;
        let mut env = job
            .env
            .iter()
            .map(|env| {
                Ok((
                    env.name.clone(),
                    render_value(&env.value, &bindings, shell)?,
                ))
            })
            .collect::<Result<Vec<_>, Missing>>()?;
        let secrets: Vec<&Binding> = bindings.iter().filter(|binding| binding.secret).collect();
        env.extend(
            secrets
                .iter()
                .filter(|binding| job.runs_with(&binding.name))
                .map(|binding| (secret_env(&binding.name), binding.value.clone())),
        );
        Ok(Resolved {
            steps,
            env,
            cwd: render_value(&job.cwd, &bindings, shell)?,
            secrets: secrets
                .iter()
                .map(|binding| binding.value.clone())
                .collect(),
        })
    };
    let mut resolved = rendered().map_err(|Missing(name)| {
        vec![ResolveError::Value {
            name,
            problem: ValueProblem::Empty,
        }]
    })?;
    resolved.cwd = expand_home(shell, &resolved.cwd, home)
        .ok_or_else(|| vec![ResolveError::CwdRelative(resolved.cwd.clone())])?;
    if network_folder_in_cmd(shell, &resolved.cwd) {
        return Err(vec![ResolveError::CwdNetworkInCmd(resolved.cwd)]);
    }
    Ok(resolved)
}

/// Names the system whose paths a job uses.
///
/// # Arguments
/// * `shell` - The job's shell; only jobs of Windows have one.
///
/// # Returns
/// The system.
fn system_of(shell: Option<StepShell>) -> Platform {
    match shell {
        Some(_) => Platform::Windows,
        None => Platform::MacOs,
    }
}

/// Tells whether a folder can be absolute once its variables are filled in.
///
/// # Arguments
/// * `cwd` - The folder as typed.
/// * `shell` - The job's shell, `None` for the login shell of macOS.
///
/// # Returns
/// True for an empty folder, one under `~`, a full path or a folder that starts with a placeholder.
pub(crate) fn may_be_absolute(cwd: &str, shell: Option<StepShell>) -> bool {
    starts_with_placeholder(cwd, shell) || expand_home(shell, cwd, "").is_some()
}

/// Tells whether Command Prompt would leave a folder for the Windows one, as it does with network folders.
///
/// # Arguments
/// * `shell` - The job's shell.
/// * `cwd` - The folder.
///
/// # Returns
/// True for a network folder in a job of Command Prompt.
pub(crate) fn network_folder_in_cmd(shell: Option<StepShell>, cwd: &str) -> bool {
    let separates = |c| path_style::is_separator(Platform::Windows, c);
    shell == Some(StepShell::CommandPrompt)
        && cwd.chars().take(2).filter(|c| separates(*c)).count() == 2
}

/// Expands an empty folder, `~` and what follows it against the home folder.
///
/// # Arguments
/// * `shell` - The job's shell, `None` for the login shell of macOS.
/// * `cwd` - The filled-in folder.
/// * `home` - The home folder.
///
/// # Returns
/// The absolute folder, or `None` when it is relative.
fn expand_home(shell: Option<StepShell>, cwd: &str, home: &str) -> Option<String> {
    let system = system_of(shell);
    if cwd.is_empty() || cwd == "~" {
        return Some(home.to_string());
    }
    let inside = cwd
        .strip_prefix('~')
        .and_then(|rest| rest.strip_prefix(|c| path_style::is_separator(system, c)));
    match inside {
        Some(rest) => {
            let home = home.trim_end_matches(|c| path_style::is_separator(system, c));
            Some(format!("{home}{}{rest}", path_style::separator(system)))
        }
        None => path_style::is_absolute(system, cwd).then(|| cwd.to_string()),
    }
}

/// Replaces every secret value found in a text with `••••••`.
///
/// # Arguments
/// * `text` - A line of output.
/// * `secrets` - The run's secret values; those shorter than four characters are left alone.
///
/// # Returns
/// The text, borrowed when nothing was replaced.
pub fn mask_secrets<'a>(text: &'a str, secrets: &[String]) -> Cow<'a, str> {
    let mut longest_first: Vec<&String> = secrets
        .iter()
        .filter(|secret| secret.chars().count() >= MIN_MASKED_CHARS)
        .collect();
    longest_first.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    let mut out = Cow::Borrowed(text);
    for secret in longest_first {
        if out.contains(secret.as_str()) {
            out = Cow::Owned(out.replace(secret.as_str(), MASK));
        }
    }
    out
}
