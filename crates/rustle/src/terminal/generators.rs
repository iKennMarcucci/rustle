use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustle_core::platform::Platform;
use rustle_editor::complete::{MAKE_TARGETS, SSH_HOSTS, package_files};
use rustle_pty::{Capture, capture};

use crate::platform::PLATFORM;

const FRESH: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(1);
const MAX_OUTPUT: usize = 256 * 1024;
const MAX_ENTRIES: usize = 64;
const MAKEFILES: [&str; 3] = ["GNUmakefile", "makefile", "Makefile"];
const WINDOWS_PROGRAMS: [&str; 1] = ["git"];
const SAFE_ENV: [(&str, &str); 7] = [
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "core.fsmonitor"),
    ("GIT_CONFIG_VALUE_0", "false"),
    ("NO_COLOR", "1"),
    ("TERM", "dumb"),
];

type Key = (PathBuf, Vec<String>);

struct Entry {
    at: Instant,
    output: Arc<str>,
}

#[derive(Default)]
pub struct Outputs {
    entries: Mutex<HashMap<Key, Entry>>,
}

impl Outputs {
    /// Returns the last output of a generator in a folder, however old.
    ///
    /// # Arguments
    /// * `cwd` - The folder it ran in.
    /// * `script` - Its command line.
    ///
    /// # Returns
    /// The output, or `None` when it never ran there.
    pub fn get(&self, cwd: &Path, script: &[String]) -> Option<Arc<str>> {
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries
            .get(&(cwd.to_path_buf(), script.to_vec()))
            .map(|entry| Arc::clone(&entry.output))
    }

    /// Tells whether a generator should run again: it never ran in the folder or ran more than five seconds ago.
    ///
    /// # Arguments
    /// * `cwd` - The folder.
    /// * `script` - Its command line.
    ///
    /// # Returns
    /// True when the output is missing or old.
    pub fn stale(&self, cwd: &Path, script: &[String]) -> bool {
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries
            .get(&(cwd.to_path_buf(), script.to_vec()))
            .is_none_or(|entry| entry.at.elapsed() >= FRESH)
    }

    /// Keeps a generator's output.
    ///
    /// # Arguments
    /// * `cwd` - The folder it ran in.
    /// * `script` - Its command line.
    /// * `output` - What it printed; empty after a failure.
    ///
    /// # Returns
    /// True when the output differs from the one kept before.
    pub fn store(&self, cwd: &Path, script: &[String], output: Arc<str>) -> bool {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (cwd.to_path_buf(), script.to_vec());
        let changed = entries.get(&key).is_none_or(|entry| entry.output != output);
        if !entries.contains_key(&key) && entries.len() >= MAX_ENTRIES {
            entries.clear();
        }
        entries.insert(
            key,
            Entry {
                at: Instant::now(),
                output,
            },
        );
        changed
    }
}

/// Tells whether a generator may start a program without being asked.
///
/// # Arguments
/// * `platform` - The system.
/// * `script` - Its command line.
///
/// # Returns
/// True on macOS; on Windows only for `git`, because a name such as `bash` may start Linux there.
fn may_run(platform: Platform, script: &[String]) -> bool {
    platform == Platform::MacOs
        || script
            .first()
            .is_some_and(|name| WINDOWS_PROGRAMS.contains(&name.as_str()))
}

/// Runs a generator in a folder, reading files directly for the generators Rustle provides itself.
///
/// # Arguments
/// * `script` - Its command line.
/// * `cwd` - The pane's folder.
/// * `home` - The user's home folder.
/// * `path` - The shell's `PATH`, when it reported one.
///
/// # Returns
/// The output; empty on failure, timeout or an unreadable file.
pub fn run(script: &[String], cwd: &Path, home: &Path, path: Option<&str>) -> Arc<str> {
    let folder = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    if let Some(mut files) = package_files(script, &folder) {
        let file = files.find(|file| file.is_file());
        return Arc::from(file.and_then(|file| read_capped(&file)).unwrap_or_default());
    }
    let output = match script {
        [name] if name == SSH_HOSTS => read_capped(&home.join(".ssh/config")),
        [name] if name == MAKE_TARGETS => MAKEFILES
            .iter()
            .find_map(|file| read_capped(&cwd.join(file))),
        _ if !may_run(PLATFORM, script) => None,
        _ => {
            let mut env: Vec<(String, String)> = SAFE_ENV
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect();
            if let Some(path) = path.filter(|path| !path.is_empty()) {
                env.push(("PATH".to_string(), path.to_string()));
            }
            capture(&Capture {
                argv: script,
                cwd,
                env: &env,
                clear_env: false,
                timeout: TIMEOUT,
                limit: MAX_OUTPUT,
            })
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        }
    };
    Arc::from(output.unwrap_or_default())
}

/// Reads the start of a text file.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// Up to 256 KB of it, or `None` when it cannot be read.
fn read_capped(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(u64::try_from(MAX_OUTPUT).unwrap_or(u64::MAX))
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod unix_tests;

    use super::*;

    fn script(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    #[test]
    fn only_git_runs_by_itself_on_windows() {
        for (words, windows) in [
            (&["git", "branch"][..], true),
            (&["bash", "-c", "ls"], false),
            (&["sh"], false),
            (&["wsl"], false),
            (&["npm", "run"], false),
            (&[r"C:\tools\git.exe"], false),
            (&[], false),
        ] {
            assert_eq!(may_run(Platform::Windows, &script(words)), windows);
            assert!(may_run(Platform::MacOs, &script(words)));
        }
    }

    #[test]
    fn outputs_are_fresh_for_five_seconds_and_report_changes() {
        let outputs = Outputs::default();
        let folder = Path::new("/tmp");
        let branches = script(&["git", "branch"]);
        assert!(outputs.stale(folder, &branches));
        assert!(outputs.get(folder, &branches).is_none());
        assert!(outputs.store(folder, &branches, Arc::from("main\n")));
        assert!(!outputs.stale(folder, &branches));
        assert!(!outputs.store(folder, &branches, Arc::from("main\n")));
        assert!(outputs.store(folder, &branches, Arc::from("main\ndev\n")));
        assert_eq!(
            outputs.get(folder, &branches).as_deref(),
            Some("main\ndev\n")
        );
        assert!(outputs.stale(Path::new("/"), &branches));
    }
}
