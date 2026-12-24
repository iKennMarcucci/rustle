use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rustle_alias::single_quoted;
use rustle_jobs::BaseEnvironment;
use rustle_pty::{Capture, capture, home_dir};

use super::login_shell;
use crate::jobs::environment::shell_among;

pub const PRINT_ENV_FLAG: &str = "--print-env";
const BEGIN: &[u8] = b"\x1eRUSTLE-ENV-BEGIN\x1e\n";
const END: &[u8] = b"\x1eRUSTLE-ENV-END\x1e\n";
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);
const CAPTURE_LIMIT: usize = 4 * 1024 * 1024;
const CAPTURE_SHELLS: [&str; 3] = ["zsh", "bash", "fish"];
const RC_FILES: [&str; 8] = [
    ".zshenv",
    ".zprofile",
    ".zshrc",
    ".zlogin",
    ".bash_profile",
    ".bash_login",
    ".profile",
    ".bashrc",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvSource {
    pub shell: PathBuf,
    pub exe: PathBuf,
    pub home: PathBuf,
    pub zdotdir: Option<PathBuf>,
    pub extra: Vec<(String, String)>,
    pub timeout: Duration,
}

/// Prints this process's environment between markers, each `NAME=value` ending in NUL.
///
/// # Returns
/// The exit status: 0 when everything was written.
pub fn print_env() -> i32 {
    let mut out = BEGIN.to_vec();
    for (name, value) in std::env::vars_os() {
        out.extend_from_slice(name.as_encoded_bytes());
        out.push(b'=');
        out.extend_from_slice(value.as_encoded_bytes());
        out.push(0);
    }
    out.extend_from_slice(END);
    let mut stdout = io::stdout().lock();
    match stdout.write_all(&out).and_then(|()| stdout.flush()) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

/// Finds the first occurrence of a byte string.
///
/// # Arguments
/// * `haystack` - The bytes to search.
/// * `needle` - The bytes to find.
///
/// # Returns
/// The offset of the match.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Reads the environment `--print-env` wrote, ignoring anything the startup files printed around it.
///
/// # Arguments
/// * `output` - Everything the shell wrote to stdout.
///
/// # Returns
/// The variables in order, or `None` when the markers are missing.
pub fn parse_env(output: &[u8]) -> Option<Vec<(String, String)>> {
    let start = find(output, BEGIN)? + BEGIN.len();
    let body = &output[start..];
    let end = find(body, END)?;
    Some(
        body[..end]
            .split(|byte| *byte == 0)
            .filter_map(|entry| {
                let (name, value) = std::str::from_utf8(entry).ok()?.split_once('=')?;
                (!name.is_empty()).then(|| (name.to_string(), value.to_string()))
            })
            .collect(),
    )
}

impl EnvSource {
    /// Describes the capture for the user running Rustle.
    ///
    /// # Returns
    /// The user's shell, this binary, the home folder and `ZDOTDIR`.
    pub fn current() -> Self {
        Self {
            shell: shell_among(login_shell().program, &CAPTURE_SHELLS),
            exe: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("rustle")),
            home: home_dir(),
            zdotdir: std::env::var_os("ZDOTDIR")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from),
            extra: vec![("TERM".to_string(), "xterm-256color".to_string())],
            timeout: CAPTURE_TIMEOUT,
        }
    }
}

impl BaseEnvironment for EnvSource {
    /// Reads the modification time of every startup file that shapes the login environment.
    ///
    /// # Returns
    /// One entry per candidate file, `None` when it does not exist.
    fn stamps(&self) -> Vec<Option<SystemTime>> {
        let folders: Vec<&Path> = std::iter::once(self.home.as_path())
            .chain(self.zdotdir.as_deref())
            .collect();
        folders
            .iter()
            .flat_map(|folder| RC_FILES.iter().map(move |name| folder.join(name)))
            .map(|path| fs::metadata(path).and_then(|meta| meta.modified()).ok())
            .collect()
    }

    /// Runs an interactive login shell that prints its environment.
    ///
    /// # Returns
    /// The variables, or `None` when the shell failed, timed out or printed no markers.
    fn read(&self) -> Option<Vec<(String, String)>> {
        let command = format!(
            "{} {PRINT_ENV_FLAG}",
            single_quoted(&self.exe.to_string_lossy())
        );
        let argv = [
            self.shell.to_string_lossy().into_owned(),
            "-l".to_string(),
            "-i".to_string(),
            "-c".to_string(),
            command,
        ];
        let output = capture(&Capture {
            argv: &argv,
            cwd: &self.home,
            env: &self.extra,
            clear_env: false,
            timeout: self.timeout,
            limit: CAPTURE_LIMIT,
        })?;
        parse_env(&output)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    #[cfg(unix)]
    mod unix_tests;
}
