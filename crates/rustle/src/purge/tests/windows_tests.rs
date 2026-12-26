use rustle_core::opening::Opening;

use super::*;
use crate::platform::sole_instance;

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
