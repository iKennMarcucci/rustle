use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use rustle_editor::complete::{Quote, quote};
use rustle_jobs::{BaseEnvironment, StepShell};
use rustle_pty::{Capture, capture};
use rustle_shell::ShellKind;

use super::{decode_environment, shell_stamps};

const PRINT_ENV_FLAG: &str = "--print-env";
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(10);
const CAPTURE_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellEnvironment {
    pub shell: StepShell,
    pub program: PathBuf,
    pub helper: PathBuf,
    pub home: PathBuf,
    pub variables: Vec<(String, String)>,
}

impl ShellEnvironment {
    /// Writes the command line that starts the shell with the user's own files and lets the helper print.
    ///
    /// # Returns
    /// The program and its arguments, or `None` for a shell without such files.
    fn command_line(&self) -> Option<Vec<String>> {
        let helper = self.helper.to_string_lossy();
        let ask = |kind| {
            let helper = quote(kind, &helper, Some(Quote::Single), true);
            format!("{helper} {PRINT_ENV_FLAG}")
        };
        let args: Vec<String> = match self.shell {
            StepShell::PowerShell | StepShell::WindowsPowerShell => {
                let command = format!("& {}", ask(ShellKind::PowerShell));
                ["-NoLogo", "-NonInteractive", "-Command", &command]
                    .map(str::to_string)
                    .into()
            }
            StepShell::GitBash => {
                let command = format!("exec {}", ask(ShellKind::Bash));
                ["--login", "-i", "-c", &command].map(str::to_string).into()
            }
            StepShell::CommandPrompt => return None,
        };
        let program = self.program.to_string_lossy().into_owned();
        Some(std::iter::once(program).chain(args).collect())
    }
}

impl BaseEnvironment for ShellEnvironment {
    fn shell(&self) -> Option<StepShell> {
        Some(self.shell)
    }

    fn stamps(&self) -> Vec<Option<SystemTime>> {
        shell_stamps(self.shell, &self.program)
    }

    /// Starts the shell with its variables alone, not with Rustle's own, and asks for the ones it leaves.
    ///
    /// # Returns
    /// The variables, or `None` when the shell failed, took too long or did not reach the helper.
    fn read(&self) -> Option<Vec<(String, String)>> {
        let output = capture(&Capture {
            argv: &self.command_line()?,
            cwd: &self.home,
            env: &self.variables,
            clear_env: true,
            timeout: CAPTURE_TIMEOUT,
            limit: CAPTURE_LIMIT,
        })?;
        decode_environment(&output)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    #[cfg(windows)]
    mod windows_tests;
}
