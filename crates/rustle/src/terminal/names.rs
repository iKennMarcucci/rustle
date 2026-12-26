use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui::{App, BorrowAppContext, Global, Task};
use rustle_pty::{Capture, capture};
use rustle_shell::{ShellMetadata, ShellProfile, list_commands};

use crate::platform::{app_dirs, home_dir, session_environment};

const FOLDER: &str = "commands";
const FRESH: Duration = Duration::from_secs(24 * 60 * 60);
const TIMEOUT: Duration = Duration::from_secs(300);
const MAX_NAMES: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub struct CommandNames {
    known: HashMap<String, Arc<Vec<String>>>,
    asked: HashMap<String, Task<()>>,
}

impl Global for CommandNames {}

#[derive(Clone)]
struct Source {
    file: PathBuf,
    argv: Vec<String>,
}

impl CommandNames {
    /// Returns the commands that the modules of a PowerShell give.
    ///
    /// # Arguments
    /// * `shell` - The shell.
    /// * `version` - The version it reported.
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The names, or `None` until they are known.
    pub fn get(shell: &ShellProfile, version: &str, cx: &App) -> Option<Arc<Vec<String>>> {
        cx.try_global::<Self>()?
            .known
            .get(&key(shell, version))
            .cloned()
    }

    /// Reads the commands of a PowerShell from the last time, and asks a hidden one again once a day.
    ///
    /// # Arguments
    /// * `shell` - The shell.
    /// * `version` - The version it reported.
    /// * `cx` - Application context.
    pub fn learn(shell: &ShellProfile, version: &str, cx: &mut App) {
        let key = key(shell, version);
        if cx
            .try_global::<Self>()
            .is_some_and(|names| names.asked.contains_key(&key))
        {
            return;
        }
        let source = Source {
            file: app_dirs().state.join(FOLDER).join(&key),
            argv: std::iter::once(shell.program.to_string_lossy().into_owned())
                .chain(list_commands())
                .collect(),
        };
        let name = key.clone();
        let task = cx.spawn(async move |cx| {
            let saved = cx
                .background_executor()
                .spawn({
                    let source = source.clone();
                    async move { source.saved() }
                })
                .await;
            let fresh = saved.as_ref().is_some_and(|(_, fresh)| *fresh);
            if let Some((names, _)) = saved {
                cx.update(|cx| Self::set(name.clone(), names, cx));
            }
            if fresh {
                return;
            }
            let asked = cx
                .background_executor()
                .spawn(async move { source.ask() })
                .await;
            if let Some(names) = asked {
                cx.update(|cx| Self::set(name, names, cx));
            }
        });
        cx.default_global::<Self>().asked.insert(key, task);
    }

    /// Hands the commands of a PowerShell to every pane that runs it.
    ///
    /// # Arguments
    /// * `key` - The shell and its version.
    /// * `names` - The names.
    /// * `cx` - Application context.
    fn set(key: String, names: Vec<String>, cx: &mut App) {
        cx.update_global::<Self, _>(|this, _| this.known.insert(key, Arc::new(names)));
    }
}

/// Names a shell and its version in a way that can be a file name.
///
/// # Arguments
/// * `shell` - The shell.
/// * `version` - Its version.
///
/// # Returns
/// Text such as `pwsh-7.6.1`.
fn key(shell: &ShellProfile, version: &str) -> String {
    format!("{}-{version}", shell.id)
        .chars()
        .map(|letter| match letter {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' => letter,
            _ => '_',
        })
        .collect()
}

impl Source {
    /// Reads the names found the last time.
    ///
    /// # Returns
    /// The names and whether they are of the last day; `None` when there are none.
    fn saved(&self) -> Option<(Vec<String>, bool)> {
        let names = ShellMetadata::parse(&fs::read(&self.file).ok()?).builtins;
        let fresh = fs::metadata(&self.file)
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| {
                SystemTime::now()
                    .duration_since(modified)
                    .is_ok_and(|age| age < FRESH)
            });
        (!names.is_empty()).then_some((names, fresh))
    }

    /// Asks a hidden PowerShell without profile, which may take long where many modules are installed, and keeps the answer.
    ///
    /// # Returns
    /// The names, or `None` when it did not answer.
    fn ask(&self) -> Option<Vec<String>> {
        fs::create_dir_all(self.file.parent()?).ok()?;
        let text = capture(&Capture {
            argv: &self.argv,
            cwd: &home_dir(),
            env: &session_environment().unwrap_or_default(),
            timeout: TIMEOUT,
            limit: MAX_NAMES,
            clear_env: false,
        })?;
        self.keep(&text).ok();
        let names = ShellMetadata::parse(&text).builtins;
        (!names.is_empty()).then_some(names)
    }

    /// Writes the answer whole, so that a copy of Rustle that ends meanwhile leaves no half of it.
    ///
    /// # Arguments
    /// * `text` - The answer.
    ///
    /// # Errors
    /// Returns the I/O error.
    fn keep(&self, text: &[u8]) -> io::Result<()> {
        let mut temporary = self.file.clone().into_os_string();
        temporary.push(".tmp");
        fs::write(&temporary, text)?;
        fs::rename(&temporary, &self.file)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    mod windows_tests;

    use std::path::Path;

    use rustle_shell::ShellKind;

    use super::*;

    fn source(file: &Path) -> Source {
        Source {
            file: file.to_path_buf(),
            argv: vec!["rustle-no-such-program".to_string()],
        }
    }

    #[test]
    fn saved_names_are_read_back_and_grow_old_after_a_day() {
        let folder = std::env::temp_dir().join(format!("rustle-names-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let source = source(&folder.join("pwsh-7.6.1"));
        assert!(source.saved().is_none());
        source
            .keep("c\u{1f}Get-Item\u{1e}c\u{1f}Set-Item\u{1e}".as_bytes())
            .unwrap();
        let names = vec!["Get-Item".to_string(), "Set-Item".to_string()];
        assert_eq!(source.saved(), Some((names.clone(), true)));
        let old = SystemTime::now() - FRESH - Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(&source.file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(source.saved(), Some((names, false)));
        assert!(source.ask().is_none());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn each_version_of_each_shell_has_a_file_of_its_own() {
        let shell = ShellProfile {
            id: "pwsh".to_string(),
            kind: ShellKind::PowerShell,
            program: PathBuf::new(),
            args: Vec::new(),
            name: String::new(),
        };
        assert_eq!(key(&shell, "7.6.1"), "pwsh-7.6.1");
        assert_eq!(key(&shell, r"..\7:6"), "pwsh-.._7_6");
    }
}
