use std::ops::Range;

use crate::syntax::{Analysis, Dialect};
use crate::{ShellKind, ShellMetadata, cmd, powershell, syntax};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Posix(Dialect),
    PowerShell,
    Cmd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedWord {
    pub range: Range<usize>,
    pub file: bool,
}

pub(crate) struct Reading {
    pub analysis: Analysis,
    pub typed: Option<Vec<TypedWord>>,
}

impl Language {
    /// Picks the language of a shell under its current options.
    ///
    /// # Arguments
    /// * `kind` - The shell family.
    /// * `metadata` - The latest metadata, which carries zsh's `interactivecomments`.
    ///
    /// # Returns
    /// PowerShell, cmd, or the POSIX dialect every other shell is read with.
    pub fn new(kind: ShellKind, metadata: &ShellMetadata) -> Self {
        match kind {
            ShellKind::PowerShell => Self::PowerShell,
            ShellKind::Cmd => Self::Cmd,
            ShellKind::Zsh | ShellKind::Bash | ShellKind::Other => {
                Self::Posix(Dialect::new(kind, metadata))
            }
        }
    }
}

impl From<Dialect> for Language {
    fn from(dialect: Dialect) -> Self {
        Self::Posix(dialect)
    }
}

/// Splits shell input into highlight spans and command words, and tells whether it is complete.
///
/// # Arguments
/// * `text` - The editor text.
/// * `language` - The shell's language.
///
/// # Returns
/// Spans in text order, command words, and whether the shell would run it without asking for more.
pub fn analyze(text: &str, language: impl Into<Language>) -> Analysis {
    match language.into() {
        Language::Posix(dialect) => syntax::analyze(text, dialect),
        Language::PowerShell => powershell::read(text).analysis,
        Language::Cmd => cmd::read(text).analysis,
    }
}

/// Finds the words of the command a PowerShell or cmd text ends in.
///
/// # Arguments
/// * `text` - The text up to the caret.
/// * `kind` - The shell family.
///
/// # Returns
/// The words, none where a command may start; `None` in comments and expressions, and for POSIX shells.
pub fn typed_words(text: &str, kind: ShellKind) -> Option<Vec<TypedWord>> {
    match kind {
        ShellKind::PowerShell => powershell::read(text).typed,
        ShellKind::Cmd => cmd::read(text).typed,
        ShellKind::Zsh | ShellKind::Bash | ShellKind::Other => None,
    }
}
