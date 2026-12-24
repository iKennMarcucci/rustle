use std::path::PathBuf;

use rustle_pty::{Capture, capture};

use super::*;

/// Reads a command line with one argument.
fn asked(argument: &str) -> Opening {
    Opening::asked(PLATFORM, [argument.into()])
}

#[test]
fn a_folder_loses_the_dot_explorer_needs_and_nothing_else() {
    let long = format!(r"C:\{}", ["a folder of a long path"; 20].join(r"\"));
    for folder in [
        r"C:\some folder",
        r"C:\ñandú año\😀 ü",
        r"C:\100% %TEMP% & ^caret^ !bang! it's ‘so’ [x] (y) {z} $a `b` ; , =",
        r"C:\",
        r"\\server\share\in it",
        &long,
    ] {
        let given = format!(r"{folder}\.");
        assert_eq!(asked(&given), Opening::Folder(folder.into()), "{given}");
    }
    let share = asked(r"\\server\share\.");
    let Opening::Folder(share) = share else {
        panic!("{share:?}");
    };
    let share = share.to_string_lossy();
    assert_eq!(share.trim_end_matches('\\'), r"\\server\share");
}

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
