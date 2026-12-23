#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use rustle_shell::{
    CommandIndex, Language, PathExt, PathScanner, ShellKind, ShellMetadata, analyze,
};

struct Disk;

impl PathScanner for Disk {
    fn executables(&self, directory: &Path) -> Vec<String> {
        let files: &[&str] = match directory.to_str().unwrap() {
            r"C:\Tools" => &["git.exe", "NPM.cmd", "npm.ps1", "readme.txt", "gradle"],
            r"D:\more" => &["Setup.PS1", "my.tool.exe"],
            r"C:\here" => &["local.bat", "notes.md"],
            other => panic!("{other} must not be listed"),
        };
        files.iter().map(|file| file.to_string()).collect()
    }

    fn is_directory(&self, _path: &Path) -> bool {
        false
    }
}

fn index(kind: ShellKind) -> CommandIndex {
    let metadata = ShellMetadata {
        aliases: vec![
            ("gs".into(), "git status".into()),
            ("%".into(), String::new()),
        ],
        functions: vec!["Get-Thing".into(), "prompt".into()],
        path: r#"C:\Tools;"D:\more";c:\tools;relative;;C:"#.into(),
        ..ShellMetadata::default()
    };
    CommandIndex::windows(kind, &metadata, PathExt::parse(".EXE;.BAT;.CMD"), &Disk)
}

fn unknown(kind: ShellKind, text: &str) -> Vec<String> {
    let language = Language::new(kind, &ShellMetadata::default());
    index(kind)
        .unknown(
            &analyze(text, language).commands,
            None,
            Some(Path::new(r"C:\here")),
            &Disk,
        )
        .into_iter()
        .map(|range| text[range].to_string())
        .collect()
}

#[test]
fn files_are_known_with_and_without_their_ending_in_any_case() {
    let powershell = index(ShellKind::PowerShell);
    let cmd = index(ShellKind::Cmd);
    for name in [
        "git", "GIT.EXE", "npm", "npm.cmd", "my.tool", "gs", "Prompt",
    ] {
        assert!(powershell.knows(name) && cmd.knows(name), "{name}");
    }
    for name in ["readme", "gti", "my"] {
        assert!(!powershell.knows(name) && !cmd.knows(name), "{name}");
    }
    for name in ["readme.txt", "Gradle"] {
        assert!(powershell.knows(name) && !cmd.knows(name), "{name}");
    }
    assert!(powershell.knows("setup") && powershell.knows("npm.ps1"));
    assert!(!cmd.knows("setup") && !cmd.knows("npm.ps1"));
    assert!(powershell.knows("thing"), "PowerShell adds Get-");
    assert!(!cmd.knows("thing"));
    assert!(cmd.knows("DIR") && !powershell.knows("mklink"));
}

#[test]
fn lint_flags_only_names_that_would_not_run() {
    assert_eq!(
        unknown(
            ShellKind::PowerShell,
            r"gti x; .\build.ps1; C:\x\y; & $tool; $x = 1; 2 + 2; [int]5; git a | % { nope }; local"
        ),
        ["gti", "nope", "local"]
    );
    assert_eq!(
        unknown(
            ShellKind::Cmd,
            r"gti x & sub\y & D: & echo.hi & cd.. & local & notes & if exist a (nope) else git"
        ),
        ["gti", "notes", "nope"]
    );
}
