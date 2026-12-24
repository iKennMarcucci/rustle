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
