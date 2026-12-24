use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use rustle_core::dirs::{AppDirs, DATA_ROOT_VARIABLE};
use rustle_core::format;
use rustle_core::i18n::{Language, LanguagePreference, Text, text};
use rustle_core::ports::{SecretStore, SystemPreferences};
use rustle_core::secret::{KEYCHAIN_VARIABLE, SecretError, Service};
use rustle_windows::{LOCK_FILE, Preferences, SecretVault, app_dirs, keep_out};

const ATTEMPTS: u32 = 10;
const FIRST_PAUSE: Duration = Duration::from_millis(25);

#[derive(Default)]
struct Report {
    lines: Vec<String>,
    freed: u64,
    failed: bool,
}

impl Report {
    /// Removes a folder and notes how it went; a missing one is not worth a line.
    ///
    /// # Arguments
    /// * `language` - The display language.
    /// * `folder` - The folder.
    /// * `removal` - What removes it.
    fn remove(
        &mut self,
        language: Language,
        folder: &Path,
        removal: impl FnOnce(&Path) -> io::Result<()>,
    ) {
        if fs::symlink_metadata(folder).is_err() {
            return;
        }
        let bytes = size_of_tree(folder);
        let shown = folder.to_string_lossy();
        match removal(folder) {
            Ok(()) => {
                self.freed += bytes;
                self.lines.push(format::removed(language, &shown, bytes));
            }
            Err(error) => self.fail(format::not_removed(language, &shown, &error.to_string())),
        }
    }

    /// Notes that something is left.
    ///
    /// # Arguments
    /// * `line` - What is left and why.
    fn fail(&mut self, line: String) {
        self.failed = true;
        self.lines.push(line);
    }
}

/// Removes everything Rustle keeps for this user, keeping Rustle closed meanwhile, and prints what happened.
///
/// # Returns
/// The exit status: 0 when everything went, 1 when Rustle runs or something is left.
pub fn run() -> i32 {
    let language = LanguagePreference::System.resolve(&Preferences.preferred_languages());
    let dirs = own_dirs();
    let had_state = dirs.state.exists();
    let mut report = Report::default();
    match keep_out(&dirs.state) {
        Ok(Some(lock)) => purge(&mut report, language, &dirs, had_state, lock),
        Ok(None) => report.fail(running_message(language).to_string()),
        Err(error) => report.fail(format::not_removed(
            language,
            &dirs.state.to_string_lossy(),
            &error.to_string(),
        )),
    }
    if report.lines.is_empty() {
        report
            .lines
            .push(text(language, Text::NothingToRemove).to_string());
    }
    for line in report.lines {
        println!("{line}");
    }
    i32::from(report.failed)
}

/// Removes the folders and the secrets, the folder with the lock last.
///
/// # Arguments
/// * `report` - Where the outcome goes.
/// * `language` - The display language.
/// * `dirs` - Rustle's folders.
/// * `had_state` - Whether the state folder was there before the lock.
/// * `lock` - What keeps Rustle from starting.
fn purge(report: &mut Report, language: Language, dirs: &AppDirs, had_state: bool, lock: File) {
    for folder in dirs.written() {
        if !folder.starts_with(&dirs.state) {
            report.remove(language, folder, remove);
        }
    }
    let separate = std::env::var_os(KEYCHAIN_VARIABLE).is_some_and(|prefix| !prefix.is_empty());
    let secrets = remove_secrets(dirs, separate, &SecretVault::from_env());
    if had_state {
        report.remove(language, &dirs.state, |state| remove_state(state, lock));
    } else {
        let _ = remove_state(&dirs.state, lock);
    }
    if !report.lines.is_empty() {
        report.lines.push(format::freed(language, report.freed));
    }
    match secrets {
        Ok(0) => {}
        Ok(count) => report.lines.push(secrets_message(language, count)),
        Err(_) => report.fail(secrets_left_message(language)),
    }
}

/// Finds Rustle's folders, all under `RUSTLE_DATA_ROOT` when an isolated run sets it.
///
/// # Returns
/// The folders.
fn own_dirs() -> AppDirs {
    match std::env::var_os(DATA_ROOT_VARIABLE).filter(|root| !root.is_empty()) {
        Some(root) => {
            let root = PathBuf::from(root);
            app_dirs().moved_to(&std::path::absolute(&root).unwrap_or(root))
        }
        None => app_dirs(),
    }
}

/// Measures a file or folder without following links.
///
/// # Arguments
/// * `path` - The file or folder.
///
/// # Returns
/// The total size in bytes; what cannot be read counts as 0.
fn size_of_tree(path: &Path) -> u64 {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !metadata.is_dir() {
        return metadata.len();
    }
    fs::read_dir(path).map_or(0, |entries| {
        entries
            .flatten()
            .map(|entry| size_of_tree(&entry.path()))
            .sum()
    })
}

/// Removes a folder, again with growing pauses while another program holds a file in it.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Errors
/// Returns the last I/O error.
fn remove(folder: &Path) -> io::Result<()> {
    insist(|| fs::remove_dir_all(folder))
}

/// Removes the state folder with the lock in it, which goes last so that no Rustle starts before.
///
/// # Arguments
/// * `state` - The state folder.
/// * `lock` - Its lock, held.
///
/// # Errors
/// Returns the last I/O error; the lock file stays when anything else does.
fn remove_state(state: &Path, lock: File) -> io::Result<()> {
    let kept = state.join(LOCK_FILE);
    for entry in fs::read_dir(state)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            remove(&path)?;
        } else if path != kept {
            insist(|| fs::remove_file(&path))?;
        }
    }
    insist(|| fs::remove_file(&kept))?;
    drop(lock);
    insist(|| fs::remove_dir(state))
}

/// Tries a removal again, with growing pauses, until it works or a second has passed.
///
/// # Arguments
/// * `removal` - The removal.
///
/// # Errors
/// Returns the last I/O error.
fn insist(removal: impl Fn() -> io::Result<()>) -> io::Result<()> {
    for attempt in 1..ATTEMPTS {
        if removal().is_ok() {
            return Ok(());
        }
        thread::sleep(FIRST_PAUSE * attempt);
    }
    removal()
}

/// Removes every secret Rustle saved, unless an isolated run would reach the user's own.
///
/// # Arguments
/// * `dirs` - Rustle's folders.
/// * `separate` - Whether the secrets are this run's own.
/// * `secrets` - Credential Manager.
///
/// # Returns
/// How many went; no Credential Manager counts as none.
///
/// # Errors
/// Returns the first failure other than an unavailable Credential Manager.
fn remove_secrets(
    dirs: &AppDirs,
    separate: bool,
    secrets: &dyn SecretStore,
) -> Result<usize, SecretError> {
    if !dirs.is_default() && !separate {
        return Ok(0);
    }
    Service::ALL
        .iter()
        .try_fold(0, |count, service| match secrets.delete_all(*service) {
            Ok(removed) => Ok(count + removed),
            Err(SecretError::Unavailable) => Ok(count),
            Err(error) => Err(error),
        })
}

/// Says that Rustle must be closed first.
///
/// # Arguments
/// * `language` - The display language.
///
/// # Returns
/// The sentence.
fn running_message(language: Language) -> &'static str {
    match language {
        Language::En => "Rustle is open. Close it and run this again; nothing was removed.",
        Language::Es => "Rustle está abierto. Ciérralo y repite; no se ha borrado nada.",
    }
}

/// Reports how many saved secrets went.
///
/// # Arguments
/// * `language` - The display language.
/// * `count` - How many.
///
/// # Returns
/// The sentence.
fn secrets_message(language: Language, count: usize) -> String {
    match language {
        Language::En => {
            format!("Removed saved secrets from Windows Credential Manager: {count}")
        }
        Language::Es => {
            format!("Secretos quitados del Administrador de credenciales de Windows: {count}")
        }
    }
}

/// Reports that saved secrets are left, and where to remove them by hand.
///
/// # Arguments
/// * `language` - The display language.
///
/// # Returns
/// The sentence.
fn secrets_left_message(language: Language) -> String {
    match language {
        Language::En => "Saved secrets could not be removed. Remove them in Control Panel, Credential Manager, looking for Rustle.",
        Language::Es => "No se pudieron quitar los secretos guardados. Quítalos en Panel de control, Administrador de credenciales, buscando Rustle.",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;

    use rustle_core::secret::{MemorySecrets, Secret, SecretId};
    use rustle_windows::is_running;

    use super::*;

    const SHARE_READ_WRITE: u32 = 0x3;

    #[test]
    fn an_isolated_purge_leaves_the_users_secrets() {
        let user = app_dirs();
        let isolated = app_dirs().moved_to(Path::new(r"C:\isolated"));
        let secrets = MemorySecrets::new();
        let id = SecretId::host("h");
        let save = || secrets.set(&id, &Secret::from_text("pw").unwrap(), "Host");
        save().unwrap();
        assert_eq!(remove_secrets(&isolated, false, &secrets), Ok(0));
        assert_eq!(secrets.exists(&id), Ok(true));
        assert_eq!(remove_secrets(&isolated, true, &secrets), Ok(1));
        assert_eq!(secrets.exists(&id), Ok(false));
        save().unwrap();
        assert_eq!(remove_secrets(&user, false, &secrets), Ok(1));
        secrets.fail_with(Some(SecretError::Unavailable));
        assert_eq!(remove_secrets(&user, false, &secrets), Ok(0));
        secrets.fail_with(Some(SecretError::Denied));
        assert!(remove_secrets(&user, false, &secrets).is_err());
    }

    #[test]
    fn rustle_cannot_start_until_the_last_file_is_gone() {
        let state = std::env::temp_dir().join(format!("rustle-purge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&state);
        fs::create_dir_all(state.join("sessions")).unwrap();
        let busy = state.join("sessions").join("busy.bin");
        fs::write(&busy, "x").unwrap();
        let lock = keep_out(&state).unwrap().unwrap();
        let held = OpenOptions::new()
            .read(true)
            .share_mode(SHARE_READ_WRITE)
            .open(&busy)
            .unwrap();
        let removed = state.clone();
        let purge = thread::spawn(move || remove_state(&removed, lock));
        thread::sleep(FIRST_PAUSE * 8);
        assert!(busy.exists() && !purge.is_finished());
        assert!(is_running(&state));
        drop(held);
        purge.join().unwrap().unwrap();
        assert!(!state.exists());
    }
}
