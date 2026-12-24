use std::os::unix::fs::PermissionsExt;
use std::time::SystemTime;

use super::*;

const PRIVATE_DIR: u32 = 0o700;
const PRIVATE_FILE: u32 = 0o600;

#[test]
fn run_files_are_private_and_unique() {
    let root = std::env::temp_dir().join(format!("rustle-run-{}", std::process::id()));
    let first = run_path(&root).unwrap();
    write_run_file(&first, "never read").unwrap();
    write_run_file(&first, "echo 'a'\n").unwrap();
    assert_ne!(first, run_path(&root).unwrap());
    assert_eq!(fs::read_to_string(&first).unwrap(), "echo 'a'\n");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&first), PRIVATE_FILE);
    assert_eq!(mode(first.parent().unwrap()), PRIVATE_DIR);
    clear_run_files(&root);
    assert!(first.exists());
    fs::File::open(&first)
        .unwrap()
        .set_modified(SystemTime::now() - LEFTOVER_AGE - Duration::from_secs(60))
        .unwrap();
    clear_run_files(&root);
    assert!(!first.exists());
    fs::remove_dir_all(&root).unwrap();
}
