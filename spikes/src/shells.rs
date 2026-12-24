use std::path::{Path, PathBuf};

use crate::scanner::encode_hex;
use crate::screen::{CLEAR, Family, HIDDEN_LINE, RESET};

pub const POWERSHELL_KEY: &[u8] = b"\x1b[24;8~";
pub const ESCAPE_KEY: &[u8] = b"\x1b[27;1;27;1;0;1_\x1b[27;1;27;0;0;1_";
const BACKSPACE_KEY: &[u8] = b"\x1b[8;14;8;1;0;1_\x1b[8;14;8;0;0;1_";
const BASH_SYNC: &[u8] = b"\x18\x1d";
pub const BASH_KILL_LINE: &[u8] = b"\x1b[5998~";
const BASH_KEYS_LIMIT: usize = 4096;
const CMD_VARIABLES: &str = include_str!("../shells/cmd.env");
const POWERSHELL_SCRIPT: &str = include_str!("../shells/rustle.ps1");
const BASH_SCRIPT: &str = include_str!("../shells/rustle.bash");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Pwsh,
    WindowsPowerShell,
    Cmd,
    GitBash,
}

impl Program {
    /// Finds a program by the name used on the command line.
    ///
    /// # Arguments
    /// * `name` - `pwsh`, `powershell`, `cmd` or `bash`.
    ///
    /// # Returns
    /// The program, or `None`.
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "pwsh" => Some(Self::Pwsh),
            "powershell" => Some(Self::WindowsPowerShell),
            "cmd" => Some(Self::Cmd),
            "bash" => Some(Self::GitBash),
            _ => None,
        }
    }

    /// Tells which integration the program uses.
    ///
    /// # Returns
    /// The shell family.
    pub fn shell(self) -> Family {
        match self {
            Self::Pwsh | Self::WindowsPowerShell => Family::PowerShell,
            Self::Cmd => Family::Cmd,
            Self::GitBash => Family::Bash,
        }
    }

    /// Finds the program's file in its usual place, or its Store alias.
    ///
    /// # Returns
    /// The path, which may not exist.
    pub fn path(self) -> PathBuf {
        let folder = |name: &str| PathBuf::from(std::env::var_os(name).unwrap_or_default());
        match self {
            Self::Pwsh => first_present(
                folder("ProgramFiles").join("PowerShell\\7\\pwsh.exe"),
                store_alias(),
            ),
            Self::WindowsPowerShell => {
                folder("SystemRoot").join("System32\\WindowsPowerShell\\v1.0\\powershell.exe")
            }
            Self::Cmd => folder("SystemRoot").join("System32\\cmd.exe"),
            Self::GitBash => folder("ProgramFiles").join("Git\\bin\\bash.exe"),
        }
    }
}

/// Names the alias the Store creates for PowerShell 7.
///
/// # Returns
/// The path, which may not exist.
pub fn store_alias() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
        .join("Microsoft\\WindowsApps\\Microsoft.PowerShell_8wekyb3d8bbwe\\pwsh.exe")
}

/// Tells whether a path is there without following it, because a Store alias cannot be followed.
///
/// # Arguments
/// * `path` - The path.
///
/// # Returns
/// True for a file or an alias.
pub fn present(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// Chooses between two places of the same program.
///
/// # Arguments
/// * `usual` - The first choice.
/// * `other` - Used only when it is there and the first is not.
///
/// # Returns
/// The path.
fn first_present(usual: PathBuf, other: PathBuf) -> PathBuf {
    if !present(&usual) && present(&other) {
        other
    } else {
        usual
    }
}

pub struct Launch {
    pub command_line: String,
    pub env: Vec<(String, String)>,
}

pub struct Request<'a> {
    pub program: Program,
    pub path: &'a Path,
    pub nonce: &'a str,
    pub scripts: &'a Path,
    pub run_file: &'a Path,
    pub before: &'a str,
    pub profile: bool,
}

/// Builds the command line and environment that start a shell with the integration.
///
/// # Arguments
/// * `request` - The shell, the session's nonce and the folders.
///
/// # Returns
/// The launch.
///
/// # Errors
/// Returns the error of writing the scripts.
pub fn launch(request: &Request<'_>) -> std::io::Result<Launch> {
    let program = request.path.display();
    let pair = |name: &str, value: &str| (name.to_string(), value.to_string());
    let mut env = vec![
        pair("RUSTLE_NONCE", request.nonce),
        pair("RUSTLE_HOST_SYNC", "1"),
    ];
    let command_line = match request.program.shell() {
        Family::PowerShell => {
            let script = request.scripts.join("rustle.ps1");
            std::fs::write(&script, POWERSHELL_SCRIPT)?;
            env.push(pair("RUSTLE_RUN", &request.run_file.display().to_string()));
            env.push(pair("PSModulePath", ""));
            let history = request.scripts.join("history.txt");
            let history = format!(
                "if (Get-Module PSReadLine) {{ Set-PSReadLineOption -HistorySavePath '{}' }}; ",
                history.display()
            );
            let profile = if request.profile { "" } else { "-NoProfile " };
            let before = request.before;
            let script = script.display().to_string().replace('\'', "''");
            format!(
                "\"{program}\" -NoLogo {profile}-NoExit -Command \"{history}{before}if ($ExecutionContext.SessionState.LanguageMode -eq 'FullLanguage') {{ . ([scriptblock]::Create([IO.File]::ReadAllText('{script}'))) }}\""
            )
        }
        Family::Bash => {
            let script = request.scripts.join("rustle.bash");
            std::fs::write(&script, BASH_SCRIPT.replace("\r\n", "\n"))?;
            let history = request.scripts.join("bash_history");
            env.push(pair("HISTFILE", &history.display().to_string()));
            let script = script.display().to_string().replace('\\', "/");
            format!("\"{program}\" --rcfile \"{script}\" -i")
        }
        Family::Cmd => {
            env = cmd_variables(request.nonce);
            format!("\"{program}\" /k %RUSTLE_R%")
        }
    };
    Ok(Launch { command_line, env })
}

/// Fills in the variables cmd starts with.
///
/// # Arguments
/// * `nonce` - The session nonce.
///
/// # Returns
/// Names and values.
fn cmd_variables(nonce: &str) -> Vec<(String, String)> {
    CMD_VARIABLES
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| {
            let value = value
                .replace("{clear}", CLEAR)
                .replace("{reset}", RESET)
                .replace("{esc}", "\x1b")
                .replace("{bel}", "\x07")
                .replace("{nonce}", nonce);
            (name.to_string(), value)
        })
        .collect()
}

/// Encodes a submission as the keys that make the shell run it, writing the run file when it needs one.
///
/// # Arguments
/// * `shell` - The shell family.
/// * `text` - The command text.
/// * `run_file` - Where long or multi-line text goes.
///
/// # Returns
/// The keys.
///
/// # Errors
/// Returns the error of writing the file.
pub fn deliver(shell: Family, text: &str, run_file: &Path) -> std::io::Result<Vec<u8>> {
    match shell {
        Family::PowerShell => {
            std::fs::write(run_file, text)?;
            Ok(POWERSHELL_KEY.to_vec())
        }
        Family::Bash => {
            let direct = text.len() <= BASH_KEYS_LIMIT && !text.contains(['\t', '\n']);
            let body = if direct {
                text.to_string()
            } else {
                std::fs::write(run_file, text)?;
                let path = run_file.display().to_string().replace('\\', "/");
                format!("__rustle_run '{path}'")
            };
            Ok([BASH_SYNC, BASH_KILL_LINE, body.as_bytes(), b"\r"].concat())
        }
        Family::Cmd => Ok(cmd_line(&format!("%RUSTLE_C%{text}"))),
    }
}

/// Builds the hidden line that asks cmd for the last exit code.
///
/// # Returns
/// The keys.
pub fn ask_code() -> Vec<u8> {
    cmd_line(HIDDEN_LINE)
}

/// Builds the keys that empty cmd's line and enter another, also when a killed program left `^[` mode.
///
/// # Arguments
/// * `line` - The new line.
///
/// # Returns
/// The keys: Escape empties the line, Backspace removes an Escape that was taken as text.
pub fn cmd_line(line: &str) -> Vec<u8> {
    [ESCAPE_KEY, BACKSPACE_KEY, line.as_bytes(), b"\r"].concat()
}

/// Builds a nonce from the clock and the process, enough to tell panes apart in a check.
///
/// # Arguments
/// * `salt` - Any number that changes from pane to pane.
///
/// # Returns
/// 32 hexadecimal digits.
pub fn nonce(salt: u32) -> String {
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos());
    let mixed = time.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ u128::from(salt);
    encode_hex(&mixed.to_be_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmd_variables_hold_nothing_cmd_would_parse() {
        for (name, value) in cmd_variables("ab12") {
            let body = value.strip_suffix('&').unwrap_or(&value);
            assert!(
                !body.contains(['&', '|', '<', '>', '^', '"', '%', '(', ')']),
                "{name}"
            );
            assert!(!body.contains(['{', '}']), "{name}");
        }
    }

    #[test]
    fn the_store_alias_is_used_only_without_the_installed_program() {
        let folder = std::env::temp_dir().join(format!("rustle-alias-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (usual, alias) = (folder.join("pwsh.exe"), folder.join("alias.exe"));
        assert_eq!(first_present(usual.clone(), alias.clone()), usual);
        std::fs::write(&alias, "").unwrap();
        assert_eq!(first_present(usual.clone(), alias.clone()), alias);
        std::fs::write(&usual, "").unwrap();
        assert_eq!(first_present(usual.clone(), alias), usual);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn long_or_multi_line_bash_text_goes_through_the_run_file() {
        let folder = std::env::temp_dir().join(format!("rustle-check-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("run");
        let keys = deliver(Family::Bash, "echo a\necho b", &file).unwrap();
        assert!(String::from_utf8(keys).unwrap().contains("__rustle_run '"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "echo a\necho b");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
