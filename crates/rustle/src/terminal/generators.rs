use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustle_core::platform::Platform;
use rustle_editor::complete::{MAKE_TARGETS, SSH_HOSTS, means_something_else, package_files};
use rustle_pty::{Capture, capture};
use rustle_shell::search_folders;

use crate::platform::{PLATFORM, git_bash};

const FRESH: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(1);
const MAX_OUTPUT: usize = 256 * 1024;
const MAX_ENTRIES: usize = 64;
const MAKEFILES: [&str; 3] = ["GNUmakefile", "makefile", "Makefile"];
const BASH: &str = "bash";
const LINUX_LAUNCHERS: [&str; 2] = ["sh", "wsl"];
const SAFE_ENV: [(&str, &str); 8] = [
    ("NoDefaultCurrentDirectoryInExePath", "1"),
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

/// Picks what a generator starts without being asked.
///
/// # Arguments
/// * `platform` - The system.
/// * `script` - Its command line.
/// * `bash` - The bash that comes with Git, looked for only when it is needed.
///
/// # Returns
/// The line as it is on macOS. On Windows a program of the search path, or that bash for a line of bash; `None` for a name that may start Linux or that Windows gives to another program.
fn command(
    platform: Platform,
    script: &[String],
    bash: impl Fn() -> Option<PathBuf>,
) -> Option<Vec<String>> {
    let (name, args) = script.split_first()?;
    if platform == Platform::MacOs {
        return Some(script.to_vec());
    }
    if name == BASH {
        let bash = bash()?.into_os_string().into_string().ok()?;
        return Some(std::iter::once(bash).chain(args.iter().cloned()).collect());
    }
    let stem = Path::new(name).file_stem()?.to_str()?;
    let bare = !name.contains(['/', '\\', ':']);
    let linux = std::iter::once(&BASH)
        .chain(&LINUX_LAUNCHERS)
        .any(|launcher| launcher.eq_ignore_ascii_case(stem));
    (bare && !linux && !means_something_else(stem)).then(|| script.to_vec())
}

/// Leaves the folders out of a `PATH` that depend on the current one, so that no program of a project is started.
///
/// # Arguments
/// * `platform` - The system.
/// * `path` - The value the shell reported.
///
/// # Returns
/// The value as it is on macOS, and on Windows with the folders that say where they are.
fn settled(platform: Platform, path: &str) -> String {
    match platform {
        Platform::MacOs => path.to_string(),
        Platform::Windows => search_folders(path).collect::<Vec<_>>().join(";"),
    }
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
        _ => command(PLATFORM, script, git_bash).and_then(|argv| {
            let mut env: Vec<(String, String)> = SAFE_ENV
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect();
            if let Some(path) = path.filter(|path| !path.is_empty()) {
                env.push(("PATH".to_string(), settled(PLATFORM, path)));
            }
            capture(&Capture {
                argv: &argv,
                cwd,
                env: &env,
                clear_env: false,
                timeout: TIMEOUT,
                limit: MAX_OUTPUT,
            })
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        }),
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
    #[cfg(windows)]
    mod windows_tests;

    use super::*;

    fn script(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    #[test]
    fn programs_run_by_themselves_on_windows_but_never_linux() {
        let bash = r"C:\Program Files\Git\bin\bash.exe";
        for (words, windows) in [
            (&["git", "branch"][..], Some("git")),
            (&["npm", "run"], Some("npm")),
            (&["bash", "-c", "ls"], Some(bash)),
            (&["bash.exe", "-c", "ls"], None),
            (&["sh"], None),
            (&["SH.exe"], None),
            (&["wsl"], None),
            (&["wsl.exe", "--list"], None),
            (&["find", "."], None),
            (&["sort"], None),
            (&[r"C:\tools\git.exe"], None),
            (&[r".\git"], None),
            (&["C:git"], None),
            (&[], None),
        ] {
            let script = script(words);
            let picked = command(Platform::Windows, &script, || Some(PathBuf::from(bash)));
            let expected = windows.map(|program| {
                let args = script[1..].iter().cloned();
                std::iter::once(program.to_string()).chain(args).collect()
            });
            assert_eq!(picked, expected, "{words:?}");
            if !words.is_empty() {
                let same = command(Platform::MacOs, &script, || None);
                assert_eq!(same, Some(script));
            }
        }
        let line = script(&["bash", "-c", "ls"]);
        assert_eq!(command(Platform::Windows, &line, || None), None);
    }

    #[test]
    fn a_search_path_never_leads_to_the_current_folder() {
        let path = r#"C:\tools;.;bin;"D:\My Tools";\\server\share"#;
        let expected = r"C:\tools;D:\My Tools;\\server\share";
        assert_eq!(settled(Platform::Windows, path), expected);
        assert_eq!(settled(Platform::MacOs, "bin:/bin"), "bin:/bin");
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
