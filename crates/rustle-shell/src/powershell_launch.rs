use rustle_core::shell::MARKER_CODE;

use crate::{LaunchRequest, path_text};

pub(crate) const SCRIPT: &str = "powershell/rustle.ps1";
pub(crate) const RUN_VARIABLE: &str = "RUSTLE_RUN";
pub(crate) const SUBMIT: &[u8] = b"\x1b[24;8~";
const COMMAND: &str = "-Command";
const STAY: &str = "-NoExit";
const QUOTES: [char; 5] = ['\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'];
const NAMES: &str = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; $names = Get-Command -CommandType Cmdlet, Function; [Console]::Write(-join ($names | ForEach-Object { 'c' + [char]31 + $_.Name + [char]30 }))";

/// Builds the arguments that make PowerShell load the integration after the user's profile, without running any script file.
///
/// # Arguments
/// * `request` - The shell's own arguments, whose command runs first, and the integration folder.
///
/// # Returns
/// The arguments; a PowerShell that may not run the script says so with a marker.
pub(crate) fn arguments(request: &LaunchRequest<'_>) -> Vec<String> {
    let (own, before) = match request.args {
        [own @ .., flag, command] if flag == COMMAND => (own, format!("{command}; ")),
        own => (own, String::new()),
    };
    let script = powershell_string(&path_text(&request.integration_dir.join(SCRIPT)));
    let command = format!(
        "{before}try {{ \
         if ($ExecutionContext.SessionState.LanguageMode -ne 'FullLanguage') {{ throw 'limited' }}; \
         . ([scriptblock]::Create([IO.File]::ReadAllText({script}))) \
         }} catch {{ \
         Write-Host -NoNewline ('{{0}}]{MARKER_CODE};{{1}};N;{{2}}' -f [char]27, $env:RUSTLE_NONCE, [char]7) \
         }}"
    );
    own.iter()
        .filter(|arg| *arg != STAY)
        .cloned()
        .chain([STAY.to_string(), COMMAND.to_string(), command])
        .collect()
}

/// Builds the arguments that make a hidden PowerShell list the commands of its modules, as metadata records.
///
/// # Returns
/// The arguments; the user's profile is not loaded.
pub fn list_commands() -> [String; 5] {
    ["-NoLogo", "-NoProfile", "-NonInteractive", COMMAND, NAMES].map(str::to_string)
}

/// Quotes text as a PowerShell string in which nothing is replaced.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// The quoted text, with every kind of single quote doubled.
pub fn powershell_string(text: &str) -> String {
    let mut quoted = String::from("'");
    for letter in text.chars() {
        if QUOTES.contains(&letter) {
            quoted.push(letter);
        }
        quoted.push(letter);
    }
    quoted.push('\'');
    quoted
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn built(args: &[&str], folder: &str) -> Vec<String> {
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        arguments(&LaunchRequest {
            program: Path::new("pwsh.exe"),
            args: &args,
            integration_dir: Path::new(folder),
            nonce: "abc123",
            inherited_zdotdir: None,
            aliases: None,
            run_file: None,
        })
    }

    #[test]
    fn the_script_is_read_as_text_and_no_policy_is_touched() {
        let args = built(&["-NoLogo"], "/state/shell");
        assert_eq!(args[..3], ["-NoLogo", "-NoExit", "-Command"]);
        assert_eq!(args.len(), 4);
        assert!(args[3].contains("ReadAllText('/state/shell"));
        assert!(!args[3].contains('"'));
        let text = args.join(" ").to_lowercase();
        assert!(!text.contains("executionpolicy") && !text.contains("encodedcommand"));
    }

    #[test]
    fn a_command_of_the_shells_own_runs_before_the_script() {
        let args = built(
            &["-NoLogo", "-NoProfile", "-NoExit", "-Command", "$a = 1"],
            "/s",
        );
        assert_eq!(args[..4], ["-NoLogo", "-NoProfile", "-NoExit", "-Command"]);
        assert!(args[4].starts_with("$a = 1; try {"));
    }

    #[test]
    fn quotes_in_the_folder_stay_part_of_it() {
        let args = built(&[], "/it's Zoë’s");
        assert!(args[2].contains("'/it''s Zoë’’s"));
    }
}
