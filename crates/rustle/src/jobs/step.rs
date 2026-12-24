use std::path::Path;

use rustle_jobs::StepShell;

use super::runner::step_script;

const COMMAND_VARIABLE: &str = "RUSTLE_JOB_COMMAND";
const ALIASES_VARIABLE: &str = "RUSTLE_JOB_ALIASES";
const POWERSHELL_SCRIPT: &str = "$RustleStep = $env:RUSTLE_JOB_COMMAND; $env:RUSTLE_JOB_COMMAND = $null; $RustleAliases = $env:RUSTLE_JOB_ALIASES; $env:RUSTLE_JOB_ALIASES = $null; if ([IO.File]::Exists($RustleAliases)) { try { . ([scriptblock]::Create([IO.File]::ReadAllText($RustleAliases))) } catch { } }; $RustleOk = $null; $LASTEXITCODE = 0; $Error.Clear(); Invoke-Expression ($RustleStep + [char]10 + [char]10 + '$RustleOk = $?'); if ($? -and $null -eq $RustleOk) { exit $LASTEXITCODE }; if ($RustleOk -and -not ($__RustleFailed -and (__Rustle-AliasFailed $RustleStep))) { exit 0 }; if ($Error.Count -eq 0 -and $LASTEXITCODE) { exit $LASTEXITCODE }; exit 1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepCommand {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Builds the arguments that make a shell run a step, ending with the exit code of its command.
///
/// # Arguments
/// * `shell` - The shell of a Windows job, `None` for the login shell of macOS.
/// * `program` - The shell's program.
/// * `command` - The step's command, with references in place of its secrets.
/// * `aliases` - The file with Rustle's aliases for the shell; those of Command Prompt are already in the command.
///
/// # Returns
/// The arguments and the variables that carry the command to every shell but Command Prompt, which cannot run one from a variable.
pub fn step_command(
    shell: Option<StepShell>,
    program: &Path,
    command: &str,
    aliases: &Path,
) -> StepCommand {
    let carried = vec![
        (COMMAND_VARIABLE.to_string(), command.to_string()),
        (
            ALIASES_VARIABLE.to_string(),
            aliases.to_string_lossy().into_owned(),
        ),
    ];
    match shell {
        Some(StepShell::PowerShell | StepShell::WindowsPowerShell) => StepCommand {
            args: ["-NoLogo", "-NoProfile", "-Command", POWERSHELL_SCRIPT]
                .map(str::to_string)
                .into(),
            env: carried,
        },
        Some(StepShell::CommandPrompt) => StepCommand {
            args: ["/d", "/s", "/c", &format!("\"{command}\"")]
                .map(str::to_string)
                .into(),
            env: Vec::new(),
        },
        None | Some(StepShell::GitBash) => StepCommand {
            args: vec!["-c".to_string(), step_script(program)],
            env: carried,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn built(shell: Option<StepShell>, program: &str) -> StepCommand {
        step_command(
            shell,
            Path::new(program),
            "tool \"a b\" %X%",
            Path::new("/aliases.sh"),
        )
    }

    #[test]
    fn only_command_prompt_shows_the_command_in_its_arguments() {
        for (shell, program) in [
            (None, "/bin/zsh"),
            (Some(StepShell::PowerShell), "pwsh.exe"),
            (Some(StepShell::WindowsPowerShell), "powershell.exe"),
            (Some(StepShell::GitBash), "bash.exe"),
        ] {
            let step = built(shell, program);
            assert!(!step.args.iter().any(|arg| arg.contains("tool")));
            assert_eq!(step.env[0].1, "tool \"a b\" %X%");
        }
        let step = built(Some(StepShell::CommandPrompt), "cmd.exe");
        assert_eq!(step.args, ["/d", "/s", "/c", "\"tool \"a b\" %X%\""]);
        assert!(step.env.is_empty());
    }

    #[test]
    fn powershell_keeps_the_rules_of_the_user_and_needs_no_quotes_of_its_own() {
        let step = built(Some(StepShell::PowerShell), "pwsh.exe");
        for forbidden in ["-ExecutionPolicy", "-EncodedCommand", "-NonInteractive"] {
            assert!(!step.args.iter().any(|arg| arg.contains(forbidden)));
        }
        assert!(!POWERSHELL_SCRIPT.contains('"'));
    }
}
