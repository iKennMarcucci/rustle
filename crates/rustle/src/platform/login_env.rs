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
            timeout: self.timeout,
            limit: CAPTURE_LIMIT,
        })?;
        parse_env(&output)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    use super::*;
    use crate::jobs::environment::{CACHE_AGE, EnvCache};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    struct Home(PathBuf);

    impl Home {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "rustle-env-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn script(&self, name: &str, body: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        fn source(&self, shell: &str) -> EnvSource {
            let printer = self.script(
                "print env",
                "printf '\\036RUSTLE-ENV-BEGIN\\036\\n'; /usr/bin/env -0; printf '\\036RUSTLE-ENV-END\\036\\n'",
            );
            EnvSource {
                shell: PathBuf::from(shell),
                exe: printer,
                home: self.0.clone(),
                zdotdir: None,
                extra: vec![
                    ("HOME".to_string(), self.0.to_string_lossy().into_owned()),
                    ("ZDOTDIR".to_string(), self.0.to_string_lossy().into_owned()),
                    ("BASH_ENV".to_string(), String::new()),
                ],
                timeout: Duration::from_secs(10),
            }
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn value<'a>(vars: &'a [(String, String)], name: &str) -> Option<&'a str> {
        vars.iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    #[test]
    fn parsing_ignores_chatter_and_keeps_equals_and_newlines_in_values() {
        let mut output = b"Welcome back!\n\x1b[1mbanner\x1b[0m\n".to_vec();
        output.extend_from_slice(BEGIN);
        output.extend_from_slice(b"A=1\0B=x=y\0MULTI=one\ntwo\0=nameless\0BAD\xff=1\0");
        output.extend_from_slice(END);
        output.extend_from_slice(b"logout chatter\n");
        assert_eq!(
            parse_env(&output),
            Some(vec![
                ("A".to_string(), "1".to_string()),
                ("B".to_string(), "x=y".to_string()),
                ("MULTI".to_string(), "one\ntwo".to_string()),
            ])
        );
        assert_eq!(parse_env(b"no markers"), None);
        let mut cut = BEGIN.to_vec();
        cut.extend_from_slice(b"A=1\0");
        assert_eq!(parse_env(&cut), None);
    }

    #[test]
    fn the_capture_reads_interactive_startup_files_of_zsh_and_bash() {
        let home = Home::new();
        fs::write(
            home.0.join(".zshrc"),
            "echo zsh says hi\nexport FROM_RC=zsh\nexport PATH=\"/opt/rc-bin:$PATH\"\n",
        )
        .unwrap();
        fs::write(
            home.0.join(".bash_profile"),
            "[ -f ~/.bashrc ] && . ~/.bashrc\n",
        )
        .unwrap();
        fs::write(
            home.0.join(".bashrc"),
            "echo bash says hi\nexport FROM_RC=bash\n",
        )
        .unwrap();
        let zsh = home.source("/bin/zsh").read().unwrap();
        assert_eq!(value(&zsh, "FROM_RC"), Some("zsh"));
        assert!(value(&zsh, "PATH").unwrap().starts_with("/opt/rc-bin:"));
        let bash = home.source("/bin/bash").read().unwrap();
        assert_eq!(value(&bash, "FROM_RC"), Some("bash"));
    }

    #[test]
    fn a_failing_or_slow_shell_gives_no_capture() {
        let home = Home::new();
        let mut source = home.source("/bin/zsh");
        source.shell = home.script("broken", "exit 3");
        assert_eq!(source.read(), None);
        source.shell = home.script("silent", "echo no markers");
        assert_eq!(source.read(), None);
        source.shell = home.script("slow", "sleep 30");
        source.timeout = Duration::from_millis(300);
        let started = Instant::now();
        assert_eq!(source.read(), None);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn the_cache_captures_again_when_old_or_a_startup_file_changes() {
        let home = Home::new();
        let counter = home.0.join("count");
        let mut source = home.source("/bin/zsh");
        source.shell = home.script(
            "counting",
            &format!(
                "echo x >> '{}'; exec /bin/zsh \"$@\"",
                counter.to_string_lossy()
            ),
        );
        let captures = || {
            fs::read_to_string(&counter)
                .unwrap_or_default()
                .lines()
                .count()
        };
        let mut cache = EnvCache::default();
        let start = Instant::now();
        assert!(cache.get(&source, start).captured);
        assert!(cache.get(&source, start + Duration::from_secs(60)).captured);
        assert_eq!(captures(), 1);
        fs::write(home.0.join(".zshrc"), "export CHANGED=1\n").unwrap();
        let env = cache.get(&source, start + Duration::from_secs(61));
        assert_eq!(value(&env.vars, "CHANGED"), Some("1"));
        assert_eq!(captures(), 2);
        cache.get(&source, start + Duration::from_secs(61) + CACHE_AGE);
        assert_eq!(captures(), 3);
        source.shell = home.script("broken", "exit 1");
        let fallback = cache.get(&source, start + Duration::from_secs(9999));
        assert!(!fallback.captured);
        assert_eq!(fallback.vars, std::env::vars().collect::<Vec<_>>());
    }

    #[test]
    fn the_capture_also_reads_fish() {
        assert_eq!(
            shell_among(PathBuf::from("/opt/homebrew/bin/fish"), &CAPTURE_SHELLS),
            PathBuf::from("/opt/homebrew/bin/fish")
        );
    }
}
