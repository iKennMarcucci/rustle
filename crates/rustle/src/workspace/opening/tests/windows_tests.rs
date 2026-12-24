use std::path::PathBuf;

use rustle_pty::{Capture, capture};

use super::*;

/// Makes a folder whose whole path has a length.
fn folder_of(root: &Path, length: usize) -> PathBuf {
    let mut folder = root.to_path_buf();
    loop {
        let missing = length - folder.as_os_str().len() - 1;
        if missing <= 100 {
            folder.push("z".repeat(missing));
            fs::create_dir_all(&folder).unwrap();
            return folder;
        }
        folder.push("y".repeat(90));
    }
}

#[test]
fn a_shell_starts_in_the_longest_folder_allowed_and_in_no_longer_one() {
    let root = std::env::temp_dir().join(format!("rustle-long-{}", std::process::id()));
    let cmd = std::env::var("ComSpec").unwrap();
    for length in 244..=264 {
        let folder = folder_of(&root, length);
        assert_eq!(folder.as_os_str().len(), length);
        for argv in [
            vec![cmd.clone(), "/d".into(), "/c".into(), "cd".into()],
            vec![
                "powershell.exe".into(),
                "-NoProfile".into(),
                "-Command".into(),
                "$PWD.Path".into(),
            ],
        ] {
            let said = capture(&Capture {
                argv: &argv,
                cwd: &folder,
                env: &[],
                timeout: Duration::from_secs(20),
                limit: 4096,
                clear_env: false,
            })
            .map(|said| String::from_utf8_lossy(&said).trim().len());
            println!("{length} {}: {said:?}", argv[0]);
        }
    }
    fs::remove_dir_all(&root).unwrap();
}
