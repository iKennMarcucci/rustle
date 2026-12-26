use std::path::Path;

use rustle_alias::{RcRemoval, remove_rc_lines, remove_startup_lines, startup_targets};
use rustle_core::dirs::{AppDirs, LOCK_FILE};
use rustle_core::format;
use rustle_core::i18n::{Language, LanguagePreference, Text, text};
use rustle_core::platform::Platform;
use rustle_core::ports::{SecretStore, SystemPreferences};
use rustle_core::secret::{SecretError, Service};
use rustle_store::{FileAliasFs, PurgeReport, purge, purge_except};
use rustle_update::staging_path;

use crate::aliases::{refusal_text, user_zdotdir};
use crate::platform::{
    AskpassEndpoint, PLATFORM, Preferences, SecretVault, app_dirs, end_unfinished_update,
    installed, keep_closed, startup_folders,
};
use crate::update::own_version;

pub const FLAG: &str = "--purge-all-data";

#[derive(Debug, Clone)]
pub struct PurgeOutcome {
    pub lines: Vec<RcRemoval>,
    pub files: PurgeReport,
    pub keychain: Result<usize, SecretError>,
}

impl PurgeOutcome {
    /// Tells whether anything could not be removed or edited.
    ///
    /// # Returns
    /// True when a folder, a startup file or the Keychain items were left as they were by an error.
    pub fn failed(&self) -> bool {
        self.keychain.is_err()
            || !self.files.failed.is_empty()
            || self
                .lines
                .iter()
                .any(|line| matches!(line, RcRemoval::Refused(..) | RcRemoval::Failed(_)))
    }
}

/// Removes an update that waits, once the files that one cut short had replaced are back.
///
/// # Arguments
/// * `installed` - What the update would replace.
///
/// # Returns
/// The folder it waited in with its size, or why it is still there.
fn remove_update(installed: &Path) -> PurgeReport {
    let staging = staging_path(installed);
    match end_unfinished_update(&own_version(), &staging, installed) {
        Ok(()) => purge(&[staging]),
        Err(error) => PurgeReport {
            removed: Vec::new(),
            failed: vec![(staging, error.to_string())],
        },
    }
}

/// Removes all Rustle keeps, with the lock of an open Rustle last and only when nothing else is left.
///
/// # Arguments
/// * `dirs` - Rustle's folders; an isolated run's leave everything outside them alone.
/// * `remove_lines` - Takes Rustle's line out of the startup files; an isolated run does not call it.
/// * `settle` - Waits for what still writes, after which everything is removed again.
/// * `remove_update` - Removes the update that waits, before and after that; an isolated run does not call it.
/// * `secrets` - The Keychain.
/// * `separate` - Whether the Keychain is this run's own, which lets an isolated run empty it.
///
/// # Returns
/// What was edited, kept, removed and what could not be.
pub fn purge_home_in(
    dirs: &AppDirs,
    remove_lines: impl FnOnce() -> Vec<RcRemoval>,
    settle: impl FnOnce(),
    remove_update: impl Fn() -> PurgeReport,
    secrets: &dyn SecretStore,
    separate: bool,
) -> PurgeOutcome {
    let places = dirs.written().map(Path::to_path_buf);
    let lock = dirs.state.join(LOCK_FILE);
    let mut lines = Vec::new();
    if dirs.is_default() {
        lines = remove_lines();
    }
    let remove = || {
        let mut report = purge_except(&places, &lock);
        if dirs.is_default() {
            let update = remove_update();
            report.removed.extend(update.removed);
            report.failed.extend(update.failed);
        }
        report
    };
    let mut files = remove();
    let keychain = if dirs.is_default() || separate {
        remove_secrets(secrets)
    } else {
        Ok(0)
    };
    settle();
    files.follow(remove());
    let mut outcome = PurgeOutcome {
        lines,
        files,
        keychain,
    };
    if !outcome.failed() {
        let state = std::slice::from_ref(&dirs.state);
        outcome.files.follow(purge(state));
    }
    outcome
}

/// Removes every Keychain item of Rustle's services.
///
/// # Arguments
/// * `secrets` - The Keychain.
///
/// # Returns
/// How many items went; no Keychain counts as none.
///
/// # Errors
/// Returns the first failure other than an unavailable Keychain.
fn remove_secrets(secrets: &dyn SecretStore) -> Result<usize, SecretError> {
    Service::ALL
        .iter()
        .try_fold(0, |count, service| match secrets.delete_all(*service) {
            Ok(removed) => Ok(count + removed),
            Err(SecretError::Unavailable) => Ok(count),
            Err(error) => Err(error),
        })
}

/// Takes Rustle's line out of the user's startup files.
///
/// # Arguments
/// * `home` - The user's home folder.
///
/// # Returns
/// What happened to each file that had the line.
fn remove_own_lines(home: &Path) -> Vec<RcRemoval> {
    match PLATFORM {
        Platform::MacOs => remove_rc_lines(&FileAliasFs, home, user_zdotdir().as_deref()),
        Platform::Windows => startup_folders().map_or_else(Vec::new, |(documents, home)| {
            let targets = startup_targets(&FileAliasFs, &documents, &home);
            remove_startup_lines(&FileAliasFs, &targets)
        }),
    }
}

/// Purges what this run may remove, and the socket folders left by exited runs.
///
/// # Arguments
/// * `settle` - Waits for what the running app still writes.
///
/// # Returns
/// What was edited, kept, removed and what could not be.
pub fn purge_home(settle: impl FnOnce()) -> PurgeOutcome {
    AskpassEndpoint::sweep();
    purge_run(&app_dirs(), settle, &SecretVault::from_env())
}

/// Purges the folders of a run and the secrets that are its own.
///
/// # Arguments
/// * `dirs` - The run's folders.
/// * `settle` - Waits for what the running app still writes.
/// * `vault` - Where it keeps its secrets.
///
/// # Returns
/// What was edited, kept, removed and what could not be.
fn purge_run(dirs: &AppDirs, settle: impl FnOnce(), vault: &SecretVault) -> PurgeOutcome {
    purge_home_in(
        dirs,
        || remove_own_lines(&dirs.home),
        settle,
        || installed().map_or_else(PurgeReport::default, |installed| remove_update(&installed)),
        vault,
        vault.is_separate(),
    )
}

/// Describes a purge line by line.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `outcome` - The purge's outcome.
///
/// # Returns
/// One line per startup file and per path, then the space freed.
pub fn describe(platform: Platform, language: Language, outcome: &PurgeOutcome) -> Vec<String> {
    let mut lines: Vec<String> = outcome
        .lines
        .iter()
        .map(|line| match line {
            RcRemoval::Removed(path) => format::rc_line_removed(language, &path.to_string_lossy()),
            RcRemoval::KeptManual(path) => format::rc_line_kept(language, &path.to_string_lossy()),
            RcRemoval::Refused(path, refusal) => {
                let reason = text(platform, language, refusal_text(*refusal));
                format::rc_line_not_removed(language, &path.to_string_lossy(), reason)
            }
            RcRemoval::Failed(error) => {
                format::rc_line_not_removed(language, &error.path.to_string_lossy(), &error.message)
            }
        })
        .collect();
    let report = &outcome.files;
    lines.extend(
        report
            .removed
            .iter()
            .map(|(path, bytes)| format::removed(language, &path.to_string_lossy(), *bytes))
            .chain(report.failed.iter().map(|(path, reason)| {
                format::not_removed(language, &path.to_string_lossy(), reason)
            })),
    );
    if !report.removed.is_empty() || !report.failed.is_empty() {
        lines.push(format::freed(language, report.bytes_freed()));
    }
    match outcome.keychain {
        Ok(0) => {}
        Ok(count) => lines.push(format::keychain_removed(platform, language, count)),
        Err(error) => lines.push(format::keychain_not_removed(
            platform,
            language,
            &error.message(platform, language),
        )),
    }
    if lines.is_empty() {
        lines.push(text(platform, language, Text::NothingToRemove).to_string());
    }
    lines
}

/// Purges with Rustle kept closed meanwhile, or leaves everything as it is while it is open.
///
/// # Arguments
/// * `state` - The state folder.
/// * `language` - The display language.
/// * `purge` - Removes everything.
///
/// # Returns
/// What happened, line by line, and whether something is left.
fn purge_closed(
    state: &Path,
    language: Language,
    purge: impl FnOnce() -> PurgeOutcome,
) -> (Vec<String>, bool) {
    match keep_closed(state) {
        Ok(Some(_closed)) => {
            let outcome = purge();
            (describe(PLATFORM, language, &outcome), outcome.failed())
        }
        Ok(None) => {
            let refusal = text(PLATFORM, language, Text::PurgeWhileOpen);
            (vec![refusal.to_string()], true)
        }
        Err(error) => {
            let left = format::not_removed(language, &state.to_string_lossy(), &error.to_string());
            (vec![left], true)
        }
    }
}

/// Runs `rustle --purge-all-data`: removes Rustle's files and lines and prints what happened.
///
/// # Returns
/// The exit status: 0 when everything went, 1 when something could not be removed or Rustle is open.
pub fn run_cli() -> i32 {
    let language = LanguagePreference::System.resolve(&Preferences.preferred_languages());
    let (lines, failed) = purge_closed(&app_dirs().state, language, || purge_home(|| {}));
    for line in lines {
        println!("{line}");
    }
    i32::from(failed)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    #[cfg(windows)]
    mod windows_tests;

    use std::fs;
    use std::path::PathBuf;

    use rustle_alias::{RC_LINE, Refusal};
    use rustle_core::dirs::CONFIG_DIR;
    use rustle_core::secret::{MemorySecrets, Secret, SecretId};

    use super::*;

    fn fresh_home(name: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("rustle-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        home
    }

    fn purge_of(dirs: &AppDirs, secrets: &MemorySecrets, separate: bool) -> PurgeOutcome {
        purge_home_in(
            dirs,
            || remove_rc_lines(&FileAliasFs, &dirs.home, None),
            || {},
            PurgeReport::default,
            secrets,
            separate,
        )
    }

    #[test]
    fn purging_a_home_removes_every_rustle_folder_and_reports_it() {
        let home = fresh_home("purge");
        let dirs = AppDirs::macos(&home);
        let places = dirs.written();
        assert!(places[0].ends_with("Library/Application Support/io.github.ikennmarcucci.Rustle"));
        std::fs::create_dir_all(places[0].join("sessions")).unwrap();
        std::fs::write(places[0].join("index.sqlite"), vec![7u8; 3072]).unwrap();
        std::fs::create_dir_all(places[1]).unwrap();
        std::fs::write(home.join("keep.txt"), "mine").unwrap();
        let outcome = purge_of(&AppDirs::macos(&home), &MemorySecrets::new(), false);
        assert_eq!(outcome.files.removed.len(), 2);
        assert!(!outcome.failed());
        assert!(places.iter().all(|place| !place.exists()));
        assert!(home.join("keep.txt").exists());
        let lines = describe(Platform::MacOs, Language::En, &outcome);
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("Removed "));
        assert_eq!(lines[2], "Freed 3 KB");
        let again = describe(
            Platform::MacOs,
            Language::Es,
            &purge_of(&AppDirs::macos(&home), &MemorySecrets::new(), false),
        );
        assert_eq!(again, vec!["No hay nada que borrar".to_string()]);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn purging_takes_rustles_line_out_and_leaves_the_users_own() {
        let home = fresh_home("purge-rc");
        let zshrc = "export A=1\n";
        std::fs::write(home.join(".zshrc"), format!("{zshrc}{RC_LINE}\n")).unwrap();
        let bashrc = ". \"$HOME/.config/rustle/aliases.sh\"\n";
        std::fs::write(home.join(".bashrc"), bashrc).unwrap();
        std::fs::create_dir_all(home.join(CONFIG_DIR)).unwrap();
        std::fs::write(home.join(CONFIG_DIR).join("aliases.sh"), "alias a='b'\n").unwrap();
        let outcome = purge_of(&AppDirs::macos(&home), &MemorySecrets::new(), false);
        assert!(!outcome.failed());
        assert_eq!(std::fs::read_to_string(home.join(".zshrc")).unwrap(), zshrc);
        assert_eq!(
            std::fs::read_to_string(home.join(".bashrc")).unwrap(),
            bashrc
        );
        assert!(!home.join(CONFIG_DIR).exists());
        let lines = describe(Platform::MacOs, Language::En, &outcome);
        assert!(lines[0].starts_with("Removed Rustle's line from "));
        assert!(lines[0].ends_with(".zshrc"));
        assert!(lines[1].starts_with("Left your own line in "));
        assert!(lines.last().unwrap().starts_with("Freed "));
        let again = describe(
            Platform::MacOs,
            Language::En,
            &purge_of(&AppDirs::macos(&home), &MemorySecrets::new(), false),
        );
        assert_eq!(again.len(), 1);
        assert!(again[0].starts_with("Left your own line in "));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn purging_an_isolated_run_leaves_the_home_alone() {
        let home = fresh_home("purge-isolated");
        let zshrc = format!("{RC_LINE}\n");
        std::fs::write(home.join(".zshrc"), &zshrc).unwrap();
        let own = home.join(CONFIG_DIR).join("config.toml");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, "").unwrap();
        let root = home.join("isolated");
        let dirs = AppDirs::macos(&home).moved_to(&root);
        for folder in dirs.written() {
            std::fs::create_dir_all(folder).unwrap();
        }
        let secrets = MemorySecrets::new();
        let saved = SecretId::host("aa");
        let secret = Secret::new(b"value".to_vec()).unwrap();
        secrets.set(&saved, &secret, "label").unwrap();
        let outcome = purge_of(&dirs, &secrets, false);
        assert!(outcome.lines.is_empty());
        assert_eq!(outcome.keychain, Ok(0));
        assert!(secrets.get(&saved).unwrap().is_some());
        assert_eq!(outcome.files.removed.len(), 4);
        assert!(dirs.written().iter().all(|folder| !folder.exists()));
        assert_eq!(std::fs::read_to_string(home.join(".zshrc")).unwrap(), zshrc);
        assert!(own.exists());
        assert_eq!(purge_of(&dirs, &secrets, true).keychain, Ok(1));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn purging_removes_every_keychain_item_and_reports_it() {
        let home = fresh_home("purge-keychain");
        let secrets = MemorySecrets::new();
        for (index, id) in [
            SecretId::host("aa"),
            SecretId::host("bb"),
            SecretId::job_variable("cc", "TOKEN"),
        ]
        .into_iter()
        .enumerate()
        {
            let secret = Secret::new(format!("value-{index}").into_bytes()).unwrap();
            secrets.set(&id, &secret, "label").unwrap();
        }
        let outcome = purge_of(&AppDirs::macos(&home), &secrets, false);
        assert_eq!(outcome.keychain, Ok(3));
        assert!(!outcome.failed());
        assert_eq!(
            describe(Platform::MacOs, Language::En, &outcome),
            vec!["Removed 3 Keychain items".to_string()]
        );
        assert_eq!(
            describe(Platform::Windows, Language::En, &outcome),
            vec!["Removed saved secrets from Windows Credential Manager: 3".to_string()]
        );
        assert_eq!(
            describe(
                Platform::MacOs,
                Language::Es,
                &purge_of(&AppDirs::macos(&home), &secrets, false)
            ),
            vec!["No hay nada que borrar".to_string()]
        );
        secrets.fail_with(Some(SecretError::Unavailable));
        assert_eq!(
            purge_of(&AppDirs::macos(&home), &secrets, false).keychain,
            Ok(0)
        );
        secrets.fail_with(Some(SecretError::Denied));
        let denied = purge_of(&AppDirs::macos(&home), &secrets, false);
        assert!(denied.failed());
        assert_eq!(
            describe(Platform::MacOs, Language::En, &denied),
            vec![
                "Keychain items could not be removed: Access to the Keychain was denied — remove them in Keychain Access, search for Rustle"
                    .to_string()
            ]
        );
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_waiting_update_goes_with_everything_else_and_is_reported() {
        let home = fresh_home("purge-update");
        let bundle = home.join("Rustle.app");
        let staging = home.join(".Rustle.app.update");
        fs::create_dir_all(&bundle).unwrap();
        fs::create_dir_all(staging.join("Contents")).unwrap();
        fs::write(staging.join("Contents/program"), vec![7u8; 2048]).unwrap();
        let dirs = AppDirs::macos(&home);
        fs::create_dir_all(&dirs.state).unwrap();
        let purge = || {
            let secrets = MemorySecrets::new();
            let update = || remove_update(&bundle);
            purge_home_in(&dirs, Vec::new, || {}, update, &secrets, false)
        };
        let outcome = purge();
        assert!(!outcome.failed());
        assert_eq!(
            outcome.files.removed,
            [(dirs.state.clone(), 0), (staging.clone(), 2048)]
        );
        assert!(!staging.exists() && bundle.exists());
        assert_eq!(purge().files, PurgeReport::default());
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn what_is_written_or_held_until_the_app_has_settled_goes_too() {
        let home = fresh_home("purge-settle");
        let dirs = AppDirs::macos(&home);
        let (held, late) = (dirs.cache.join("held"), dirs.state.join("update.toml"));
        let purge = |settle: &dyn Fn()| {
            let secrets = MemorySecrets::new();
            purge_home_in(
                &dirs,
                Vec::new,
                settle,
                PurgeReport::default,
                &secrets,
                false,
            )
        };
        fs::create_dir_all(&dirs.state).unwrap();
        fs::create_dir_all(&held).unwrap();
        fs::write(held.join("part"), "x").unwrap();
        let free = fs::metadata(&held).unwrap().permissions();
        let mut locked = free.clone();
        locked.set_readonly(true);
        fs::set_permissions(&held, locked).unwrap();
        let outcome = purge(&|| {
            assert!(!dirs.state.exists(), "the user's own data does not wait");
            fs::create_dir_all(&dirs.state).unwrap();
            fs::write(&late, "").unwrap();
            let _ = fs::set_permissions(&held, free.clone());
        });
        assert!(!outcome.failed(), "{:?}", outcome.files);
        assert!(dirs.written().iter().all(|place| !place.exists()));
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_lock_of_an_open_rustle_goes_last_and_only_when_nothing_else_is_left() {
        let home = fresh_home("purge-lock");
        let dirs = AppDirs::macos(&home);
        let (lock, index) = (
            dirs.state.join(LOCK_FILE),
            dirs.state.join("sessions").join("index.sqlite"),
        );
        let purge = |lines: &[RcRemoval], update: &PurgeReport, refusal| {
            fs::create_dir_all(dirs.state.join("sessions")).unwrap();
            fs::write(&lock, "").unwrap();
            fs::write(&index, vec![7u8; 2048]).unwrap();
            let secrets = MemorySecrets::new();
            secrets.fail_with(refusal);
            purge_home_in(
                &dirs,
                || lines.to_vec(),
                || assert!(lock.exists() && !index.exists()),
                || update.clone(),
                &secrets,
                false,
            )
        };
        let nothing = PurgeReport::default();
        let held = PurgeReport {
            removed: Vec::new(),
            failed: vec![(home.join("held"), "in use".to_string())],
        };
        let refused = RcRemoval::Refused(home.join(".zshrc"), Refusal::Unanswered);
        for outcome in [
            purge(&[], &held, None),
            purge(&[], &nothing, Some(SecretError::Denied)),
            purge(&[refused], &nothing, None),
        ] {
            assert!(outcome.failed());
            assert_eq!(outcome.files.removed, [(dirs.state.clone(), 2048)]);
            assert_eq!(fs::read_dir(&dirs.state).unwrap().count(), 1);
        }
        let outcome = purge(&[], &nothing, None);
        assert!(!outcome.failed(), "{:?}", outcome.files);
        assert_eq!(outcome.files.removed, [(dirs.state.clone(), 2048)]);
        assert!(!dirs.state.exists());
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_waiting_update_goes_before_the_app_has_settled_and_again_if_it_comes_back() {
        let home = fresh_home("purge-update-first");
        let bundle = home.join("Rustle.app");
        let staging = home.join(".Rustle.app.update");
        fs::create_dir_all(&staging).unwrap();
        let dirs = AppDirs::macos(&home);
        let settle = || {
            assert!(!staging.exists(), "the app may be closed before it settles");
            fs::create_dir_all(staging.join("Contents")).unwrap();
        };
        let update = || remove_update(&bundle);
        let secrets = MemorySecrets::new();
        let outcome = purge_home_in(&dirs, Vec::new, settle, update, &secrets, false);
        assert!(!outcome.failed(), "{:?}", outcome.files);
        assert!(!staging.exists());
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_purge_from_the_command_line_removes_the_folder_it_holds() {
        let home = fresh_home("purge-closed");
        let dirs = AppDirs::macos(&home);
        std::fs::create_dir_all(dirs.state.join("sessions")).unwrap();
        std::fs::write(dirs.state.join("index.sqlite"), "sessions").unwrap();
        let purge = || purge_of(&dirs, &MemorySecrets::new(), false);
        let (lines, failed) = purge_closed(&dirs.state, Language::En, purge);
        assert!(!failed, "{lines:?}");
        assert!(lines[0].starts_with("Removed "), "{lines:?}");
        assert!(!dirs.state.exists());
        let again = purge_closed(&dirs.state, Language::En, purge);
        assert_eq!(again, (vec!["Nothing to remove".to_string()], false));
        assert!(!dirs.state.exists());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_startup_file_that_cannot_be_edited_fails_the_purge() {
        let outcome = PurgeOutcome {
            lines: vec![RcRemoval::Failed(rustle_alias::FsError {
                path: PathBuf::from("/x/.zshrc"),
                kind: rustle_alias::FsErrorKind::Denied,
                message: "denied".into(),
            })],
            files: PurgeReport::default(),
            keychain: Ok(0),
        };
        assert!(outcome.failed());
        assert_eq!(
            describe(Platform::MacOs, Language::Es, &outcome),
            vec!["No se pudo quitar la línea de Rustle de /x/.zshrc: denied".to_string()]
        );
    }

    #[test]
    fn a_startup_file_left_alone_in_the_middle_of_a_purge_fails_it_with_the_reason() {
        let path = PathBuf::from("/net/profile.ps1");
        let outcome = PurgeOutcome {
            lines: vec![RcRemoval::Refused(path, Refusal::Unanswered)],
            files: PurgeReport::default(),
            keychain: Ok(0),
        };
        assert!(outcome.failed());
        assert_eq!(
            describe(Platform::Windows, Language::En, &outcome),
            [
                "Couldn't remove Rustle's line from /net/profile.ps1: The folder of this file does not answer"
            ]
        );
    }
}
