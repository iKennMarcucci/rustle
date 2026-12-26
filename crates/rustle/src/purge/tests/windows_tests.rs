use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;

use rustle_core::opening::Opening;
use rustle_windows::{Launch, claim};

use super::*;
use crate::platform::sole_instance;

const SHARE_READ_WRITE: u32 = 0x3;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

fn hold(path: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .unwrap()
}

fn start_again(state: &Path) -> String {
    match claim(state, &Opening::Nothing, |_, _| {}) {
        Ok(Launch::First(_)) => "it took the place".to_string(),
        Ok(Launch::Activated) => "the open one came forward".to_string(),
        Ok(Launch::Unreachable) => "the open one did not answer".to_string(),
        Err(error) => error.to_string(),
    }
}

#[test]
fn a_purge_from_the_command_line_refuses_while_rustle_is_open() {
    let home = fresh_home("purge-open");
    let state = home.join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("index.sqlite"), "sessions").unwrap();
    let open = sole_instance(&state, &Opening::Nothing, |_, _| {}).unwrap();
    for (language, start) in [
        (Language::En, "Rustle is open"),
        (Language::Es, "Rustle está"),
    ] {
        let (lines, failed) =
            purge_closed(&state, language, || panic!("it must not touch anything"));
        assert!(failed);
        assert!(lines[0].starts_with(start), "{lines:?}");
    }
    assert!(state.join("index.sqlite").exists());
    drop(open);
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn starting_again_after_a_purge_that_left_something_brings_the_open_rustle_forward() {
    let home = fresh_home("purge-left");
    let dirs = AppDirs::macos(&home).moved_to(&home.join("isolated"));
    let (state, sessions) = (dirs.state.clone(), dirs.state.join("sessions"));
    let index = state.join("index.sqlite");
    let secrets = MemorySecrets::new();
    let open = sole_instance(&state, &Opening::Nothing, |_, answer| {
        answer.send(()).ok();
    })
    .unwrap();
    for busy in [
        sessions.join("busy"),
        state.join("busy"),
        dirs.cache.join("busy"),
        state.clone(),
    ] {
        for folder in [&sessions, &dirs.cache] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(&index, "sessions").unwrap();
        if busy != state {
            std::fs::write(&busy, "x").unwrap();
        }
        let held = hold(&busy);
        let outcome = purge_of(&dirs, &secrets, false);
        assert_eq!(outcome.files.failed.len(), 1, "{:?}", outcome.files);
        assert_eq!(outcome.files.failed[0].0, busy);
        assert!(!index.exists());
        assert_eq!(start_again(&state), "the open one came forward", "{busy:?}");
        let (_, refused) = purge_closed(&state, Language::En, || panic!("Rustle is open"));
        assert!(refused);
        drop(held);
    }
    let outcome = purge_of(&dirs, &secrets, false);
    assert!(!outcome.failed(), "{:?}", outcome.files);
    assert!(dirs.written().iter().all(|folder| !folder.exists()));
    drop(open);
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_run_with_secrets_of_its_own_takes_them_along_and_no_others() {
    let home = fresh_home("purge-own-secrets");
    let dirs = AppDirs::macos(&home).moved_to(&home.join("isolated"));
    std::fs::create_dir_all(&dirs.state).unwrap();
    let name = format!("RustleTest-purge-{}", std::process::id());
    let own = SecretVault::throwaway(&format!("{name}-own/"));
    let other = SecretVault::throwaway(&format!("{name}-other/"));
    let ids = [SecretId::host("aa"), SecretId::job_variable("bb", "TOKEN")];
    for (vault, id) in [&own, &other]
        .into_iter()
        .flat_map(|vault| ids.iter().map(move |id| (vault, id)))
    {
        let secret = Secret::new(b"value".to_vec()).unwrap();
        vault.set(id, &secret, "label").unwrap();
    }
    let outcome = purge_run(&dirs, || {}, &own);
    let kept = ids.iter().filter(|id| other.exists(id).unwrap()).count();
    for id in &ids {
        other.delete(id).unwrap();
    }
    assert_eq!(outcome.keychain, Ok(ids.len()));
    assert!(ids.iter().all(|id| !own.exists(id).unwrap()));
    assert_eq!(kept, ids.len());
    assert!(outcome.lines.is_empty() && !dirs.state.exists());
    std::fs::remove_dir_all(&home).unwrap();
}
