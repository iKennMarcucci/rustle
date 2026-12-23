use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use rustle_core::dirs::{AppDirs, DATA_ROOT_VARIABLE};
use rustle_core::format;
use rustle_core::i18n::{Language, LanguagePreference, Text, text};
use rustle_core::ports::{SecretStore, SystemPreferences};
use rustle_core::secret::{SecretError, Service};
use rustle_windows::{Launch, Preferences, SecretVault, app_dirs, claim};

const ATTEMPTS: u32 = 10;
const FIRST_PAUSE: Duration = Duration::from_millis(25);

/// Removes everything Rustle keeps for this user and prints what happened.
///
/// # Returns
/// The exit status: 0 when everything went, 1 when Rustle runs or something is left.
pub fn run() -> i32 {
    let language = LanguagePreference::System.resolve(&Preferences.preferred_languages());
    let dirs = own_dirs();
    if is_running(&dirs.state) {
        println!("{}", running_message(language));
        return 1;
    }
    let mut lines = Vec::new();
    let mut failed = false;
    let mut freed = 0;
    for folder in dirs.written() {
        if fs::symlink_metadata(folder).is_err() {
            continue;
        }
        let bytes = size_of_tree(folder);
        let shown = folder.to_string_lossy();
        match remove(folder) {
            Ok(()) => {
                freed += bytes;
                lines.push(format::removed(language, &shown, bytes));
            }
            Err(error) => {
                failed = true;
                lines.push(format::not_removed(language, &shown, &error.to_string()));
            }
        }
    }
    if !lines.is_empty() {
        lines.push(format::freed(language, freed));
    }
    match remove_secrets(&SecretVault::from_env()) {
        Ok(0) => {}
        Ok(count) => lines.push(secrets_message(language, count)),
        Err(_) => {
            failed = true;
            lines.push(secrets_left_message(language));
        }
    }
    if lines.is_empty() {
        lines.push(text(language, Text::NothingToRemove).to_string());
    }
    for line in lines {
        println!("{line}");
    }
    i32::from(failed)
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

/// Tells whether a Rustle uses a state folder, bringing its window forward when it does.
///
/// # Arguments
/// * `state` - The state folder.
///
/// # Returns
/// True when its files must not be touched.
fn is_running(state: &Path) -> bool {
    state.exists() && !matches!(claim(state, || {}), Ok(Launch::First(_)))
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
    for attempt in 1..ATTEMPTS {
        if fs::remove_dir_all(folder).is_ok() {
            return Ok(());
        }
        thread::sleep(FIRST_PAUSE * attempt);
    }
    fs::remove_dir_all(folder)
}

/// Removes every secret Rustle saved.
///
/// # Arguments
/// * `secrets` - Credential Manager.
///
/// # Returns
/// How many went; no Credential Manager counts as none.
///
/// # Errors
/// Returns the first failure other than an unavailable Credential Manager.
fn remove_secrets(secrets: &dyn SecretStore) -> Result<usize, SecretError> {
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
