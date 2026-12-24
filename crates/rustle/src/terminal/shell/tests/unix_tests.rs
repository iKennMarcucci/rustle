use std::os::unix::fs::PermissionsExt;

use super::*;

const PRIVATE_DIR: u32 = 0o700;
const PRIVATE_FILE: u32 = 0o600;

#[test]
fn run_files_are_private_and_unique() {
    let root = std::env::temp_dir().join(format!("rustle-run-{}", std::process::id()));
    let first = write_run_file(&root, "echo 'a'\n").unwrap();
    let second = write_run_file(&root, "b").unwrap();
    assert_ne!(first, second);
    assert_eq!(fs::read_to_string(&first).unwrap(), "echo 'a'\n");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&first), PRIVATE_FILE);
    assert_eq!(mode(first.parent().unwrap()), PRIVATE_DIR);
    fs::remove_dir_all(&root).unwrap();
}
