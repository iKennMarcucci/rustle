#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;

use rustle_editor::complete::{
    CommandEntry, Commands, FileEntry, Kind, Listing, Request, Sources, complete_in,
};
use rustle_editor::specs::{Arg, Spec, Templates};
use rustle_shell::ShellKind::{self, Bash, Cmd, PowerShell};
use rustle_shell::{CMD_BUILTINS, PathExt, PathScanner, ShellMetadata};

const CWD: &str = r"C:\work";
const HOME: &str = r"C:\Users\Ana B";
const DISK: [(&str, &[&str]); 17] = [
    (
        CWD,
        &[
            "src\\",
            "My Docs\\",
            "notes.txt",
            "build.bat",
            "100%x%.txt",
            ".git\\",
            ".env",
        ],
    ),
    (r"C:\work\src", &["main.rs", "a b.rs", "lib\\"]),
    (r"C:\work\src\lib", &["deep.rs"]),
    (r"C:\work\My Docs", &["letter 1.txt"]),
    (r"C:\work\..", &["other.txt"]),
    (r"C:\", &["Windows\\", "work\\"]),
    (r"D:\", &["Games\\", "disk.txt"]),
    (r"D:\Games", &["chess.exe"]),
    (HOME, &["Documents\\", "it's.txt", "[1] a\\"]),
    (r"C:\Users\Ana B\[1] a", &["in side.txt"]),
    (r"C:\Users\Ana B\Documents", &["cv.pdf"]),
    (r"\\server\share", &["report.doc"]),
    (r"C:\tools", &["run it.cmd", "go.exe"]),
    (r"C:\Git\", &["usr\\", "etc\\"]),
    (r"C:\Git", &["usr\\", "etc\\"]),
    (r"C:\Git\usr\bin", &["ls.exe", "bash.exe"]),
    (r"C:\Temp\x", &["left.txt"]),
];

struct Fake {
    commands: Commands,
    git_bash: bool,
    asked: RefCell<Vec<String>>,
}

impl Sources for Fake {
    fn commands(&self) -> &Commands {
        &self.commands
    }

    fn spec(&self, key: &str) -> Option<Arc<Spec>> {
        let templates = Templates {
            files: true,
            folders: true,
            ..Templates::default()
        };
        let arg = Arg {
            variadic: true,
            templates,
            ..Arg::default()
        };
        ["git", "ls", "find", "cd"].contains(&key).then(|| {
            Arc::new(Spec {
                names: vec![key.to_string()],
                description: Some(format!("the {key} of Unix")),
                subcommands: vec![Spec {
                    names: vec![format!("{key}-only")],
                    ..Spec::default()
                }],
                args: vec![arg.clone()],
                ..Spec::default()
            })
        })
    }

    fn files(&self, folder: &Path) -> Vec<FileEntry> {
        let folder = folder.to_str().unwrap();
        self.asked.borrow_mut().push(folder.to_string());
        DISK.iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(folder))
            .into_iter()
            .flat_map(|(_, names)| *names)
            .map(|name| FileEntry {
                name: name.trim_end_matches('\\').to_string(),
                folder: name.ends_with('\\'),
            })
            .collect()
    }

    fn variable(&self, name: &str) -> Option<String> {
        match name.to_ascii_uppercase().as_str() {
            "USERPROFILE" => Some(HOME.to_string()),
            "TOOLS" => Some(r"C:\tools".to_string()),
            "TEMP" => Some(r"C:\Temp".to_string()),
            _ => None,
        }
    }

    fn git_bash_root(&self) -> Option<&str> {
        self.git_bash.then_some(r"C:\Git")
    }
}

struct Tools;

impl PathScanner for Tools {
    fn executables(&self, directory: &Path) -> Vec<String> {
        let files: &[&str] = match directory.to_str().unwrap() {
            r"C:\Windows\System32" => &["find.exe", "Tree.com", "readme.txt", "drivers"],
            r"C:\tools" => &["git.exe", "GIT.cmd", "tidy.ps1", "go.exe"],
            other => panic!("{other} depends on the current folder"),
        };
        files.iter().map(|name| name.to_string()).collect()
    }

    fn is_directory(&self, _path: &Path) -> bool {
        false
    }
}

fn fake(kind: ShellKind) -> Fake {
    let entry = |name: &str, kind, detail: Option<&str>| CommandEntry {
        name: name.to_string(),
        kind,
        detail: detail.map(str::to_string),
    };
    let entries = match kind {
        PowerShell => vec![
            entry("git", Kind::Command, None),
            entry("find", Kind::Command, None),
            entry("tool", Kind::Command, None),
            entry("Get-ChildItem", Kind::Builtin, None),
            entry("Get-Content", Kind::Builtin, None),
            entry("Set-Location", Kind::Builtin, None),
            entry("ls", Kind::Alias, Some("Get-ChildItem")),
            entry("g", Kind::Alias, Some("git")),
            entry("cd", Kind::Alias, Some("Set-Location")),
        ],
        _ => vec![entry("ls", Kind::Command, None)],
    };
    let metadata = ShellMetadata {
        builtins: CMD_BUILTINS.iter().map(|name| name.to_string()).collect(),
        path: r"C:\Windows\System32;.;C:\tools".to_string(),
        ..ShellMetadata::default()
    };
    Fake {
        commands: match kind {
            Cmd => Commands::windows(Cmd, &metadata, PathExt::parse(""), &Tools),
            _ => Commands::from_entries(entries),
        },
        git_bash: kind == Bash,
        asked: RefCell::default(),
    }
}

fn applied_in(kind: ShellKind, cwd: &str, text: &str) -> (Vec<String>, Vec<String>) {
    let fake = fake(kind);
    let request = Request {
        text,
        cursor: text.len(),
        cwd: Path::new(cwd),
        home: Path::new(HOME),
        comments: true,
    };
    let lines = complete_in(kind, &request, &fake)
        .map(|found| {
            let before = &text[..found.range.start];
            found
                .items
                .iter()
                .map(|item| format!("{before}{}", item.insert))
                .collect()
        })
        .unwrap_or_default();
    (lines, fake.asked.into_inner())
}

fn applied(kind: ShellKind, text: &str) -> Vec<String> {
    applied_in(kind, CWD, text).0
}

fn check(kind: ShellKind, cases: &[(&str, &[&str])]) {
    for (typed, expected) in cases {
        assert_eq!(applied(kind, typed), *expected, "{kind:?}: {typed}");
    }
}

#[test]
fn powershell_goes_on_with_the_separator_that_was_typed() {
    check(
        PowerShell,
        &[
            ("git sr", &[r"git src\"]),
            ("git src/m", &["git src/main.rs "]),
            (r"git src\m", &[r"git src\main.rs "]),
            ("git src/l", &["git src/lib/"]),
            (r"git .\sr", &[r"git .\src\"]),
            (r"git .\src\lib\d", &[r"git .\src\lib\deep.rs "]),
            (r"git ..\o", &[r"git ..\other.txt "]),
            (r"git D:\d", &[r"git D:\disk.txt "]),
            ("git d:/d", &["git d:/disk.txt "]),
            ("git D:", &[r"git D:\Games\", r"git D:\disk.txt "]),
            (r"git \Wi", &[r"git \Windows\"]),
            (r"git My` Docs\l", &[r"git 'My Docs\letter 1.txt' "]),
            (
                r"git \\server\share\r",
                &[r"git \\server\share\report.doc "],
            ),
            (r"D:\Games\ch", &[r"D:\Games\chess.exe "]),
        ],
    );
}

#[test]
fn cmd_gets_backslashes_because_its_commands_take_the_other_one_for_an_option() {
    check(
        Cmd,
        &[
            ("type src/m", &[r"type src\main.rs "]),
            (r"type src\m", &[r"type src\main.rs "]),
            (r"type src\a", &["type \"src\\a b.rs\" "]),
            (r"cd My", &["cd \"My Docs\\\""]),
            (r"git My", &["git \"My Docs\\\\\""]),
            ("git \"My Docs\\\\\"l", &["git \"My Docs\\letter 1.txt\" "]),
            (r"cd /d D:\G", &[r"cd /d D:\Games\"]),
            ("cd /d D:", &[r"cd /d D:\Games\"]),
            ("git /s", &[]),
            (r"type ~\Doc", &[]),
            (r"type \Wi", &[r"type \Windows\"]),
            ("type 10", &["type 100^%x^%.txt "]),
            ("bui", &["build.bat "]),
            ("not", &[]),
        ],
    );
}

#[test]
fn start_of_cmd_gets_an_empty_title_before_a_name_in_quotes() {
    check(
        Cmd,
        &[
            ("start My", &["start \"\" \"My Docs\\\""]),
            ("start \"My", &["start \"\" \"My Docs\\"]),
            ("call START My", &["call START \"\" \"My Docs\\\""]),
            ("start /b /WAIT My", &["start /b /WAIT \"\" \"My Docs\\\""]),
            (r"start %TOOLS%\r", &["start \"\" \"%TOOLS%\\run it.cmd\" "]),
            ("start sr", &[r"start src\"]),
            ("start 10", &["start 100^%x^%.txt "]),
            ("start \"\" My", &["start \"\" \"My Docs\\\""]),
            ("start \"a b\" /b My", &["start \"a b\" /b \"My Docs\\\""]),
            (
                "start \"\" \"My Docs\\\"l",
                &["start \"\" \"My Docs\\letter 1.txt\" "],
            ),
            ("start /d My", &["start /d \"My Docs\\\""]),
            (
                "start /D \"My Docs\" My",
                &["start /D \"My Docs\" \"\" \"My Docs\\\""],
            ),
            ("start notepad My", &["start notepad \"My Docs\\\\\""]),
            (
                "start \"\" \"my tool\" My",
                &["start \"\" \"my tool\" \"My Docs\\\\\""],
            ),
            ("start > My", &["start > \"My Docs\\\""]),
        ],
    );
}

#[test]
fn cmdlets_are_known_by_their_names_before_powershell_reports_them() {
    let applied = |text: &str| {
        let mut fake = fake(PowerShell);
        let alias = |name: &str, value: &str| CommandEntry {
            name: name.to_string(),
            kind: Kind::Alias,
            detail: Some(value.to_string()),
        };
        fake.commands = Commands::from_entries(vec![
            alias("type", "Get-Content"),
            alias("sl", "Set-Location"),
            alias("st", "git status"),
        ]);
        let request = Request {
            text,
            cursor: text.len(),
            cwd: Path::new(CWD),
            home: Path::new(HOME),
            comments: true,
        };
        let found = complete_in(PowerShell, &request, &fake).unwrap();
        let lines = found.items.iter();
        lines
            .map(|item| format!("{}{}", &text[..found.range.start], item.insert))
            .collect::<Vec<_>>()
    };
    for (text, expected) in [
        (r"type ~\[1", r"type ~\``[1``]` a\"),
        (r"get-content ~\[1", r"get-content ~\``[1``]` a\"),
        (r"st ~\[1", r"st C:\Users\Ana` B\[1]` a\"),
        (r"my-tool.exe ~\[1", r"my-tool.exe C:\Users\Ana` B\[1]` a\"),
    ] {
        assert_eq!(applied(text), [expected], "{text}");
    }
    assert_eq!(applied("sl ").len(), 3, "only folders");
    assert!(applied("type ").len() > 3);
}

#[test]
fn the_home_folder_is_written_out_for_programs_that_powershell_does_not_help() {
    check(
        PowerShell,
        &[
            (r"Get-Content ~\Doc", &[r"Get-Content ~\Documents\"]),
            ("ls ~/it", &["ls ~/'it''s.txt' "]),
            (r"git ~\Doc", &[r"git C:\Users\Ana` B\Documents\"]),
            ("tool ~/it", &["tool 'C:\\Users\\Ana B\\it''s.txt' "]),
        ],
    );
}

#[test]
fn windows_powershell_gets_the_last_backslash_twice_for_programs() {
    let applied = |version: &str, text: &str| {
        let metadata = ShellMetadata {
            version: version.to_string(),
            ..ShellMetadata::default()
        };
        let rules = Commands::windows(PowerShell, &metadata, PathExt::parse(""), &Tools);
        let mut fake = fake(PowerShell);
        fake.commands = fake.commands.with_rules(rules.rules().clone());
        let request = Request {
            text,
            cursor: text.len(),
            cwd: Path::new(CWD),
            home: Path::new(HOME),
            comments: true,
        };
        let found = complete_in(PowerShell, &request, &fake).unwrap();
        format!("{}{}", &text[..found.range.start], found.items[0].insert)
    };
    for (text, old, new) in [
        ("git My", r"git My` Docs\\", r"git My` Docs\"),
        ("git 'My", r"git 'My Docs\\", r"git 'My Docs\"),
        ("git sr", r"git src\", r"git src\"),
        ("cd My", r"cd My` Docs\", r"cd My` Docs\"),
        (
            r"git $HOME\Doc",
            r"git $HOME\Documents\\",
            r"git $HOME\Documents\",
        ),
        (
            r"git ~\Doc",
            r"git C:\Users\Ana` B\Documents\\",
            r"git C:\Users\Ana` B\Documents\",
        ),
        (
            r"git My` Docs\\l",
            r"git 'My Docs\letter 1.txt' ",
            r"git 'My Docs\letter 1.txt' ",
        ),
        (
            r"git $HOME\\it",
            r"git $HOME\it`'s.txt ",
            r"git $HOME\it`'s.txt ",
        ),
    ] {
        assert_eq!(applied("5.1.26100.1", text), old, "{text}");
        assert_eq!(applied("7.5.0", text), new, "{text}");
    }
}

#[test]
fn variables_stay_as_they_were_typed() {
    check(
        PowerShell,
        &[
            (
                r"git $env:USERPROFILE\Doc",
                &[r"git $env:USERPROFILE\Documents\"],
            ),
            (r"git $HOME\it", &[r"git $HOME\it`'s.txt "]),
            (
                "git \"${env:USERPROFILE}/it",
                &["git \"${env:USERPROFILE}/it's.txt\" "],
            ),
            (r"git $env:TOOLS\r", &[r"git $env:TOOLS\run` it.cmd "]),
            (r"& $env:TOOLS\r", &[r"& $env:TOOLS\run` it.cmd "]),
            (r"$env:TOOLS\r", &[]),
            (r"git $unknown\r", &[]),
            (r"git $env:NOTHING\r", &[]),
            (r"git $(pwd)\r", &[]),
            (r"git '$HOME\it", &[]),
            (r"ls $HOME\[1", &[r"ls $HOME\``[1``]` a\"]),
            (
                r"ls $HOME\``[1``]` a\i",
                &[r"ls $HOME\``[1``]` a\in` side.txt "],
            ),
            (
                "ls \"$HOME\\``[1``] a\\i",
                &["ls \"$HOME\\``[1``] a\\in side.txt\" "],
            ),
            (r"git $HOME\[1]` a\i", &[r"git $HOME\[1]` a\in` side.txt "]),
        ],
    );
    check(
        Cmd,
        &[
            (r"type %TOOLS%\g", &[r"type %TOOLS%\go.exe "]),
            (r"type %TOOLS%\r", &["type \"%TOOLS%\\run it.cmd\" "]),
            (
                r"cd %userprofile%\Doc",
                &["cd \"%userprofile%\\Documents\\\""],
            ),
            (
                "git \"%USERPROFILE%/Doc",
                &["git \"%USERPROFILE%\\Documents\\"],
            ),
            (r"type %NOTHING%\g", &[]),
        ],
    );
    check(
        Bash,
        &[
            ("ls $HOME/it", &["ls $HOME/it\\'s.txt "]),
            ("ls \"${HOME}/it", &["ls \"${HOME}/it's.txt\" "]),
            ("ls '$HOME/it", &[]),
        ],
    );
}

#[test]
fn git_bash_reads_its_own_paths_and_those_of_windows() {
    check(
        Bash,
        &[
            ("ls /c/wor", &["ls /c/work/"]),
            ("ls /c/work/src/a", &["ls /c/work/src/a\\ b.rs "]),
            ("ls D:/Ga", &["ls D:/Games/"]),
            ("ls /us", &["ls /usr/"]),
            ("ls /bin/ba", &["ls /bin/bash.exe "]),
            ("ls /tmp/x/l", &["ls /tmp/x/left.txt "]),
            ("ls src/m", &["ls src/main.rs "]),
            ("ls ~/Doc", &["ls ~/Documents/"]),
            ("ls .e", &["ls .env "]),
        ],
    );
}

#[test]
fn dots_hide_a_name_only_where_the_shell_says_so() {
    let offers = |kind, name: &str| {
        applied(kind, "git ")
            .iter()
            .any(|line| line.trim_end() == format!("git {name}"))
    };
    assert!(offers(PowerShell, ".env"));
    assert!(offers(Cmd, ".env"));
    assert!(!offers(Bash, ".env"));
}

#[test]
fn outside_the_disk_only_whole_paths_are_looked_up() {
    for text in ["git no", r"git .\no", r"git ..\o", r"git \Wi"] {
        let (lines, asked) = applied_in(PowerShell, "", text);
        assert!(lines.is_empty(), "{text}");
        assert!(asked.is_empty(), "{text}: {asked:?}");
    }
    assert_eq!(
        applied_in(PowerShell, "", r"git D:\d").0,
        [r"git D:\disk.txt "]
    );
    for text in [
        r"git HKLM:\SOFT",
        r"git Env:\PA",
        r"git \\server\sh",
        r"git \\",
    ] {
        assert!(applied_in(PowerShell, CWD, text).1.is_empty(), "{text}");
    }
}

#[test]
fn changing_folder_offers_folders_and_no_help_of_unix() {
    for (kind, text) in [
        (PowerShell, "cd "),
        (PowerShell, "Push-Location "),
        (PowerShell, "Set-Location -Path "),
        (Cmd, "cd "),
        (Cmd, "CHDIR /D "),
        (Cmd, "rd /s /q "),
    ] {
        let lines = applied(kind, text);
        assert_eq!(lines.len(), 3, "{text}: {lines:?}");
        let ends = |line: &String| line.ends_with('\\') || line.ends_with("\\\"");
        assert!(lines.iter().all(ends), "{text}: {lines:?}");
    }
}

#[test]
fn a_spec_of_unix_only_helps_the_same_program() {
    let offers = |kind, text: &str| {
        applied(kind, text)
            .iter()
            .any(|line| line.trim_end().ends_with("-only"))
    };
    for (kind, text, expected) in [
        (PowerShell, "git ", true),
        (PowerShell, "g ", true),
        (PowerShell, "GIT.exe ", true),
        (PowerShell, r"C:\tools\git.exe ", true),
        (PowerShell, "ls ", false),
        (PowerShell, "ls.exe ", true),
        (PowerShell, "find ", false),
        (PowerShell, "find.exe ", false),
        (Cmd, "git.exe ", true),
        (Cmd, "find ", false),
        (Cmd, "cd ", false),
        (Cmd, "ls ", true),
        (Bash, "find ", true),
    ] {
        assert_eq!(offers(kind, text), expected, "{kind:?}: {text}");
    }
    let details = |kind, text: &str| {
        let fake = fake(kind);
        let request = Request {
            text,
            cursor: text.len(),
            cwd: Path::new(CWD),
            home: Path::new(HOME),
            comments: true,
        };
        let found = complete_in(kind, &request, &fake).unwrap();
        found.items[0].detail.clone()
    };
    assert_eq!(details(Cmd, "gi").as_deref(), Some("the git of Unix"));
    assert_eq!(details(Cmd, "fin"), None);
}

#[test]
fn hidden_names_wait_until_they_are_asked_for() {
    struct Hidden(Commands);
    impl Sources for Hidden {
        fn commands(&self) -> &Commands {
            &self.0
        }
        fn spec(&self, _key: &str) -> Option<Arc<Spec>> {
            None
        }
        fn files(&self, _folder: &Path) -> Vec<FileEntry> {
            Vec::new()
        }
        fn listing(&self, _folder: &Path) -> Arc<Listing> {
            let entry = |name: &str| FileEntry {
                name: name.to_string(),
                folder: true,
            };
            let entries = vec![entry("Music"), entry("AppData"), entry("Apps")];
            Arc::new(Listing::new(entries, vec!["AppData".to_string()]))
        }
    }
    let applied = |text: &str| {
        let request = Request {
            text,
            cursor: text.len(),
            cwd: Path::new(CWD),
            home: Path::new(HOME),
            comments: true,
        };
        let found = complete_in(PowerShell, &request, &Hidden(Commands::default())).unwrap();
        found
            .items
            .into_iter()
            .map(|item| item.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(applied("x "), [r"Apps\", r"Music\"]);
    assert_eq!(applied("x ap"), [r"Apps\", r"AppData\"]);
}

#[test]
fn the_best_names_of_a_long_folder_are_found() {
    struct Long(Commands, Arc<Listing>);
    impl Sources for Long {
        fn commands(&self) -> &Commands {
            &self.0
        }
        fn spec(&self, _key: &str) -> Option<Arc<Spec>> {
            None
        }
        fn files(&self, _folder: &Path) -> Vec<FileEntry> {
            Vec::new()
        }
        fn listing(&self, _folder: &Path) -> Arc<Listing> {
            Arc::clone(&self.1)
        }
    }
    let mut entries: Vec<FileEntry> = (0..5_000)
        .map(|index| FileEntry {
            name: format!("file-{index:05}.txt"),
            folder: index % 1_000 == 999,
        })
        .collect();
    for name in ["file", "file-that-builds-everything.exe"] {
        entries.push(FileEntry {
            name: name.to_string(),
            folder: false,
        });
    }
    let nothing_else = ShellMetadata::default();
    let long = Long(
        Commands::windows(Cmd, &nothing_else, PathExt::parse(""), &Tools),
        Arc::new(Listing::new(entries, Vec::new())),
    );
    let labels = |text: &str| {
        let request = Request {
            text,
            cursor: text.len(),
            cwd: Path::new(CWD),
            home: Path::new(HOME),
            comments: true,
        };
        let found = complete_in(Cmd, &request, &long).unwrap();
        found
            .items
            .into_iter()
            .map(|item| item.label)
            .collect::<Vec<_>>()
    };
    let found = labels("x file");
    assert_eq!(found.len(), 50);
    assert_eq!(found[0], "file");
    assert_eq!(found[1], r"file-00999.txt\");
    assert_eq!(found[6], "file-00000.txt");
    assert_eq!(labels("x FILE-0400")[0], "file-04000.txt");
    assert_eq!(labels("fi"), ["file-that-builds-everything.exe"]);
}

#[test]
fn programs_are_known_without_their_endings() {
    let metadata = ShellMetadata {
        aliases: vec![("gi".to_string(), "Get-Item".to_string())],
        builtins: vec!["Get-Item".to_string()],
        functions: vec!["TREE".to_string()],
        path: r"C:\Windows\System32;c:\windows\system32;C:\tools".to_string(),
        ..ShellMetadata::default()
    };
    let names = |kind| {
        let commands = Commands::windows(kind, &metadata, PathExt::parse(".EXE;.COM"), &Tools);
        commands
            .entries()
            .iter()
            .map(|entry| (entry.name.clone(), entry.kind))
            .collect::<Vec<_>>()
    };
    let expected = |extra: &[&str]| {
        let mut names = vec![
            ("Get-Item".to_string(), Kind::Builtin),
            ("TREE".to_string(), Kind::Function),
            ("find".to_string(), Kind::Command),
            ("gi".to_string(), Kind::Alias),
            ("git".to_string(), Kind::Command),
            ("go".to_string(), Kind::Command),
        ];
        names.extend(extra.iter().map(|name| (name.to_string(), Kind::Command)));
        names
    };
    assert_eq!(names(Cmd), expected(&[]));
    assert_eq!(names(PowerShell), expected(&["tidy"]));
}
