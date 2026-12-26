use std::path::Path;
use std::thread;
use std::time::Instant;

use rustle_store::purge;

use super::*;

const STARTS_WITHIN: Duration = Duration::from_secs(60);

/// Makes a hidden PowerShell say that it runs, and then go on for a while.
fn slow_answer(file: &Path, mark: &Path) -> Source {
    let script = format!(
        "Set-Content -LiteralPath '{}' x; Start-Sleep 6",
        mark.display()
    );
    let words = ["powershell.exe", "-NoProfile", "-Command", &script];
    Source {
        file: file.to_path_buf(),
        argv: words.map(String::from).to_vec(),
    }
}

#[test]
fn everything_can_be_deleted_while_the_commands_are_being_listed() {
    let root = std::env::temp_dir().join(format!("rustle-names-purge-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (state, mark) = (root.join("state"), root.join("runs"));
    let source = slow_answer(&state.join(FOLDER).join("powershell-5.1"), &mark);
    thread::scope(|scope| {
        let asked = scope.spawn(|| source.ask());
        let begun = Instant::now();
        while !mark.exists() {
            assert!(begun.elapsed() < STARTS_WITHIN && !asked.is_finished());
            thread::sleep(Duration::from_millis(20));
        }
        let report = purge(std::slice::from_ref(&state));
        assert!(!asked.is_finished());
        assert_eq!(report.failed, []);
        assert_eq!(asked.join().unwrap(), None);
    });
    assert!(!state.exists());
    fs::remove_dir_all(&root).unwrap();
}
