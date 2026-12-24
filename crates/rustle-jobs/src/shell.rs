use rustle_core::i18n::{Language, Text, text};
use rustle_core::platform::Platform;

use crate::template::secret_env;

const CMD_OPERATORS: [char; 8] = ['&', '|', '<', '>', '^', '"', '%', '!'];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepShell {
    PowerShell,
    WindowsPowerShell,
    CommandPrompt,
    GitBash,
}

impl StepShell {
    pub const ALL: [StepShell; 4] = [
        StepShell::PowerShell,
        StepShell::WindowsPowerShell,
        StepShell::CommandPrompt,
        StepShell::GitBash,
    ];

    /// Names the shell the way it is stored and the way the list of installed shells does.
    ///
    /// # Returns
    /// The id.
    pub fn id(self) -> &'static str {
        match self {
            StepShell::PowerShell => "pwsh",
            StepShell::WindowsPowerShell => "powershell",
            StepShell::CommandPrompt => "cmd",
            StepShell::GitBash => "git-bash",
        }
    }

    /// Finds the shell with an id.
    ///
    /// # Arguments
    /// * `id` - The id.
    ///
    /// # Returns
    /// The shell, or `None` for one that runs no jobs.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|shell| shell.id() == id)
    }

    /// Names the shell the way people know it.
    ///
    /// # Arguments
    /// * `language` - The display language.
    ///
    /// # Returns
    /// The name; Windows translates only that of Command Prompt.
    pub fn name(self, language: Language) -> &'static str {
        match self {
            StepShell::PowerShell => "PowerShell 7",
            StepShell::WindowsPowerShell => "Windows PowerShell",
            StepShell::CommandPrompt => text(Platform::Windows, language, Text::CommandPrompt),
            StepShell::GitBash => "Git Bash",
        }
    }

    /// Tells whether the shell is one of the two PowerShells, which read commands the same way.
    ///
    /// # Returns
    /// True for PowerShell 7 and Windows PowerShell.
    pub fn is_powershell(self) -> bool {
        matches!(self, StepShell::PowerShell | StepShell::WindowsPowerShell)
    }
}

/// Writes the reference a shell replaces with a secret.
///
/// # Arguments
/// * `shell` - The job's shell, `None` for the login shell of macOS.
/// * `variable` - The secret variable.
///
/// # Returns
/// Text such as `${RUSTLE_SECRET_token}`.
pub(crate) fn secret_reference(shell: Option<StepShell>, variable: &str) -> String {
    let name = secret_env(variable);
    match shell {
        None | Some(StepShell::GitBash) => format!("${{{name}}}"),
        Some(StepShell::PowerShell | StepShell::WindowsPowerShell) => format!("${{env:{name}}}"),
        Some(StepShell::CommandPrompt) => format!("%{name}%"),
    }
}

/// Tells whether two variables are the same one; Windows does not look at the case of a name.
///
/// # Arguments
/// * `shell` - The job's shell, `None` for the login shell of macOS.
/// * `one` - A name.
/// * `other` - Another name.
///
/// # Returns
/// True for the same variable.
pub(crate) fn same_variable(shell: Option<StepShell>, one: &str, other: &str) -> bool {
    one == other || (shell.is_some() && one.eq_ignore_ascii_case(other))
}

/// Tells whether Command Prompt would run part of a value, since it fills variables in before it reads the line.
///
/// # Arguments
/// * `value` - The value.
///
/// # Returns
/// True when it holds a character that means something to it.
pub(crate) fn cmd_reads_into(value: &str) -> bool {
    value.contains(CMD_OPERATORS)
}
