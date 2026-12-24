use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use rustle_core::platform::Platform;
use rustle_jobs::{BaseEnvironment, SECRET_PREFIX, StepShell};

use crate::platform::{login_shell, own_environment};
use crate::terminal::{LOCALE_VARIABLES, REMOVED_ENV, default_locale};

pub const CACHE_AGE: Duration = Duration::from_secs(600);
const FALLBACK_SHELL: &str = "/bin/zsh";
const STEP_SHELLS: [&str; 2] = ["zsh", "bash"];
const DROPPED: [&str; 4] = ["SHLVL", "PWD", "OLDPWD", "_"];
const RESERVED_PREFIX: &str = "RUSTLE_";
const MSYS_KEEPS: &str = "MSYS2_ENV_CONV_EXCL";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginEnv {
    pub vars: Vec<(String, String)>,
    pub captured: bool,
}

#[derive(Debug, Clone)]
struct CacheEntry {
    at: Instant,
    stamps: Vec<Option<SystemTime>>,
    env: LoginEnv,
}

#[derive(Debug, Clone, Default)]
pub struct EnvCache {
    entries: HashMap<Option<StepShell>, CacheEntry>,
}

/// Picks a shell by its file name, falling back to zsh.
///
/// # Arguments
/// * `shell` - The candidate.
/// * `allowed` - Accepted file names.
///
/// # Returns
/// The candidate when allowed, else `/bin/zsh`.
pub fn shell_among(shell: PathBuf, allowed: &[&str]) -> PathBuf {
    let accepted = shell
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| allowed.contains(&name));
    if accepted {
        shell
    } else {
        PathBuf::from(FALLBACK_SHELL)
    }
}

/// Returns the shell that runs job steps: the user's when it is zsh or bash.
///
/// # Returns
/// The shell path.
pub fn step_shell() -> PathBuf {
    shell_among(login_shell().program, &STEP_SHELLS)
}

impl EnvCache {
    /// Returns the base environment, reading it again when it is old or what it comes from changed.
    ///
    /// # Arguments
    /// * `source` - Where it comes from.
    /// * `now` - The current instant.
    ///
    /// # Returns
    /// The environment read, or this process's own when it could not be read.
    pub fn get(&mut self, source: &dyn BaseEnvironment, now: Instant) -> LoginEnv {
        let stamps = source.stamps();
        if let Some(entry) = self.entries.get(&source.shell())
            && now.saturating_duration_since(entry.at) < CACHE_AGE
            && entry.stamps == stamps
        {
            return entry.env.clone();
        }
        let env = match source.read() {
            Some(vars) => LoginEnv {
                vars,
                captured: true,
            },
            None => LoginEnv {
                vars: own_environment(),
                captured: false,
            },
        };
        let entry = CacheEntry {
            at: now,
            stamps,
            env: env.clone(),
        };
        self.entries.insert(source.shell(), entry);
        env
    }
}

/// Sets a variable, replacing an earlier value in place.
///
/// # Arguments
/// * `env` - The environment.
/// * `name` - The variable.
/// * `value` - Its value.
pub fn set_var(env: &mut Vec<(String, String)>, name: &str, value: &str) {
    match env.iter_mut().find(|(key, _)| key == name) {
        Some(entry) => entry.1 = value.to_string(),
        None => env.push((name.to_string(), value.to_string())),
    }
}

/// Names the terminal to programs, over an environment without what another terminal left in it.
///
/// # Arguments
/// * `login` - The captured login environment.
///
/// # Returns
/// The login environment without Rustle's and the parent terminal's variables, plus `TERM`, `COLORTERM` and `TERM_PROGRAM…`.
fn identified(login: &LoginEnv) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = login
        .vars
        .iter()
        .filter(|(name, _)| {
            !name.starts_with(RESERVED_PREFIX)
                && !DROPPED.contains(&name.as_str())
                && !REMOVED_ENV.contains(&name.as_str())
        })
        .cloned()
        .collect();
    set_var(&mut env, "TERM", "xterm-256color");
    set_var(&mut env, "COLORTERM", "truecolor");
    set_var(&mut env, "TERM_PROGRAM", "Rustle");
    set_var(&mut env, "TERM_PROGRAM_VERSION", crate::version::VERSION);
    env
}

/// Builds what a program in a Rustle terminal starts from: the login environment and the terminal identity.
///
/// # Arguments
/// * `login` - The captured login environment.
///
/// # Returns
/// The login environment without Rustle's and the parent terminal's variables, plus `TERM`, `COLORTERM`, `TERM_PROGRAM…` and a locale.
pub fn terminal_env(login: &LoginEnv) -> Vec<(String, String)> {
    let mut env = identified(login);
    let has_locale = LOCALE_VARIABLES.iter().any(|locale| {
        env.iter()
            .any(|(name, value)| name == locale && !value.is_empty())
    });
    if !has_locale {
        set_var(&mut env, "LANG", &default_locale());
    }
    env
}

/// Builds the environment every step of a run starts from.
///
/// # Arguments
/// * `platform` - The system; the shells of Windows read no `PWD` and no locale, but Git Bash would rewrite secrets that look like paths.
/// * `login` - The captured login environment.
/// * `job` - The job's name, exported as `RUSTLE_JOB`.
/// * `cwd` - The step folder, exported as `PWD`.
/// * `extra` - The job's own variables, then the secrets.
///
/// # Returns
/// The terminal environment plus `PWD`, `RUSTLE_JOB` and `extra`.
pub fn job_env(
    platform: Platform,
    login: &LoginEnv,
    job: &str,
    cwd: &Path,
    extra: &[(String, String)],
) -> Vec<(String, String)> {
    let mut env = match platform {
        Platform::MacOs => {
            let mut env = terminal_env(login);
            set_var(&mut env, "PWD", &cwd.to_string_lossy());
            env
        }
        Platform::Windows => {
            let mut env = identified(login);
            let kept = env.iter().find(|(name, _)| name == MSYS_KEEPS);
            let kept = kept.map_or(SECRET_PREFIX.to_string(), |(_, own)| {
                format!("{own};{SECRET_PREFIX}")
            });
            set_var(&mut env, MSYS_KEEPS, &kept);
            env
        }
    };
    set_var(&mut env, "RUSTLE_JOB", job);
    for (name, value) in extra {
        set_var(&mut env, name, value);
    }
    env
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn value<'a>(vars: &'a [(String, String)], name: &str) -> Option<&'a str> {
        vars.iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    #[test]
    fn step_environments_drop_rustle_and_terminal_leftovers() {
        let login = LoginEnv {
            vars: [
                ("PATH", "/usr/bin"),
                ("HOME", "/Users/test"),
                ("RUSTLE_NO_ACTIVATE", "1"),
                ("RUSTLE_JOB_COMMAND", "rm"),
                ("SHLVL", "3"),
                ("PWD", "/old"),
                ("OLDPWD", "/older"),
                ("_", "/usr/bin/env"),
                ("TERM", "dumb"),
                ("TMUX", "/tmp/tmux"),
                ("COLUMNS", "80"),
                ("LANG", "es_ES.UTF-8"),
            ]
            .into_iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
            captured: true,
        };
        let extra = vec![
            ("RUST_LOG".to_string(), "debug".to_string()),
            ("PATH".to_string(), "/job/bin".to_string()),
            ("RUSTLE_SECRET_token".to_string(), "s3cret".to_string()),
        ];
        let env = job_env(
            Platform::MacOs,
            &login,
            "Deploy",
            Path::new("/srv/app"),
            &extra,
        );
        let names: Vec<&str> = env.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "PATH",
                "HOME",
                "TERM",
                "LANG",
                "COLORTERM",
                "TERM_PROGRAM",
                "TERM_PROGRAM_VERSION",
                "PWD",
                "RUSTLE_JOB",
                "RUST_LOG",
                "RUSTLE_SECRET_token",
            ]
        );
        assert_eq!(value(&env, "PATH"), Some("/job/bin"));
        assert_eq!(value(&env, "TERM"), Some("xterm-256color"));
        assert_eq!(value(&env, "LANG"), Some("es_ES.UTF-8"));
        assert_eq!(value(&env, "PWD"), Some("/srv/app"));
        assert_eq!(value(&env, "RUSTLE_JOB"), Some("Deploy"));
        let bare = job_env(
            Platform::MacOs,
            &LoginEnv {
                vars: Vec::new(),
                captured: false,
            },
            "x",
            Path::new("/"),
            &[],
        );
        assert!(value(&bare, "LANG").is_some_and(|lang| lang.ends_with("UTF-8")));
    }

    #[test]
    fn steps_on_windows_get_no_unix_variables_and_keep_secrets_as_they_are() {
        let login = LoginEnv {
            vars: vec![
                ("Path".to_string(), r"C:\Windows".to_string()),
                ("PWD".to_string(), "/c/old".to_string()),
                ("RUSTLE_TEST_SHELL".to_string(), "1".to_string()),
            ],
            captured: true,
        };
        let secret = ("RUSTLE_SECRET_token".to_string(), "/s3cret".to_string());
        let env = job_env(
            Platform::Windows,
            &login,
            "Deploy",
            Path::new(r"C:\srv"),
            std::slice::from_ref(&secret),
        );
        let names: Vec<&str> = env.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Path",
                "TERM",
                "COLORTERM",
                "TERM_PROGRAM",
                "TERM_PROGRAM_VERSION",
                "MSYS2_ENV_CONV_EXCL",
                "RUSTLE_JOB",
                "RUSTLE_SECRET_token",
            ]
        );
        assert_eq!(value(&env, "MSYS2_ENV_CONV_EXCL"), Some("RUSTLE_SECRET_"));
        assert_eq!(env.last(), Some(&secret));
    }

    #[test]
    fn step_shells_are_zsh_or_bash() {
        assert_eq!(
            shell_among(PathBuf::from("/opt/homebrew/bin/bash"), &STEP_SHELLS),
            PathBuf::from("/opt/homebrew/bin/bash")
        );
        assert_eq!(
            shell_among(PathBuf::from("/opt/homebrew/bin/fish"), &STEP_SHELLS),
            PathBuf::from(FALLBACK_SHELL)
        );
    }
}
