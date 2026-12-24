#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use rustle_editor::complete::{
    CommandEntry, Commands, FileEntry, Item, Kind, Quote, Request, Sources, complete_in, quote,
};
use rustle_editor::specs::Spec;
use rustle_shell::ShellKind;

const NAMES: [&str; 20] = [
    "plain.txt",
    "my file.txt",
    "it's.txt",
    "a&b.txt",
    "100%.txt",
    "a^b.txt",
    "(x).txt",
    "x).txt",
    "a,b;c=d.txt",
    "$cash.txt",
    "`tick.txt",
    "@at.txt",
    "#hash.txt",
    "[1].txt",
    "{b}.txt",
    "~tilde.txt",
    "a!b.txt",
    "a'b c'd.txt",
    "é ñ.txt",
    "‘smart’.txt",
];

fn folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("rustle-{name}-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn printed_by(program: &str, folder: &Path, script: &str) -> Vec<String> {
    let encoding = "[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false";
    let file = std::env::temp_dir().join(format!(
        "rustle-{program}-{}-{}.txt",
        std::process::id(),
        script.len()
    ));
    fs::write(&file, format!("{encoding}\n{script}")).unwrap();
    let load = format!(
        "& ([scriptblock]::Create([IO.File]::ReadAllText('{}')))",
        file.display()
    );
    let output = Command::new(program)
        .args(["-NoProfile", "-NonInteractive", "-Command", &load])
        .current_dir(folder)
        .output()
        .unwrap();
    fs::remove_file(&file).unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(errors.is_empty(), "{errors}");
    let printed = String::from_utf8(output.stdout).unwrap();
    printed.lines().map(str::to_string).collect()
}

fn check_powershell(program: &str) {
    let mut script = String::new();
    let mut expected = Vec::new();
    for name in NAMES {
        for style in [None, Some(Quote::Single), Some(Quote::Double)] {
            let word = quote(ShellKind::PowerShell, name, style, true);
            script.push_str(&format!("Write-Output {word} -NoEnumerate\n"));
            expected.push(name.to_string());
        }
        let word = quote(ShellKind::PowerShell, name, None, false);
        script.push_str(&format!("Write-Output {word}/x -NoEnumerate\n"));
        expected.push(format!("{name}/x"));
    }
    assert_eq!(
        printed_by(program, &std::env::temp_dir(), &script),
        expected
    );
}

struct Disk {
    commands: Commands,
}

impl Sources for Disk {
    fn commands(&self) -> &Commands {
        &self.commands
    }

    fn spec(&self, _key: &str) -> Option<Arc<Spec>> {
        None
    }

    fn files(&self, folder: &Path) -> Vec<FileEntry> {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap())
            .map(|entry| FileEntry {
                name: entry.file_name().into_string().unwrap(),
                folder: entry.path().is_dir(),
            })
            .collect()
    }
}

fn offered(folder: &Path, text: &str) -> Vec<(String, Item)> {
    let entry = |name: &str, kind, detail: Option<&str>| CommandEntry {
        name: name.to_string(),
        kind,
        detail: detail.map(str::to_string),
    };
    let commands = Commands::from_entries(vec![
        entry("Get-Content", Kind::Builtin, None),
        entry("Set-Location", Kind::Builtin, None),
        entry("cd", Kind::Alias, Some("Set-Location")),
    ]);
    let request = Request {
        text,
        cursor: text.len(),
        cwd: folder,
        home: folder,
        comments: true,
    };
    let found = complete_in(ShellKind::PowerShell, &request, &Disk { commands }).unwrap();
    let before = &text[..found.range.start];
    found
        .items
        .into_iter()
        .map(|item| (format!("{before}{}", item.insert), item))
        .collect()
}

fn check_cmdlets(program: &str) {
    let folder = folder(&format!("cmdlets-{program}"));
    let names: Vec<&str> = NAMES
        .into_iter()
        .filter(|name| !name.contains('`'))
        .collect();
    for (index, name) in names.iter().enumerate() {
        fs::write(folder.join(name), format!("file {index}")).unwrap();
        let inside = folder.join(format!("{name}.d"));
        fs::create_dir_all(&inside).unwrap();
        fs::write(inside.join("in.txt"), format!("inside {index}")).unwrap();
    }
    let index = |item: &Item| {
        let name = item.label.trim_end_matches(".d/");
        names.iter().position(|known| *known == name).unwrap()
    };
    let mut script = String::new();
    let mut expected = Vec::new();
    for quote in ["", "'", "\""] {
        for (line, item) in offered(&folder, &format!("Get-Content {quote}")) {
            if item.kind == Kind::Folder {
                script.push_str(&format!("{line}in.txt{quote}\n"));
                expected.push(format!("inside {}", index(&item)));
            } else {
                script.push_str(&format!("{line}\n"));
                expected.push(format!("file {}", index(&item)));
            }
        }
    }
    assert_eq!(expected.len(), names.len() * 6);
    for (line, item) in offered(&folder, "cd ") {
        if item.kind == Kind::Folder {
            script.push_str(&format!(
                "Push-Location; {line}; Get-Content in.txt; Pop-Location\n"
            ));
            expected.push(format!("inside {}", index(&item)));
        }
    }
    let bracketed = names.iter().position(|name| *name == "[1].txt").unwrap();
    for (line, item) in offered(&folder, "Get-Content -LiteralPath [1") {
        if item.kind == Kind::File {
            script.push_str(&format!("{line}\n"));
            expected.push(format!("file {bracketed}"));
        }
    }
    for (line, item) in offered(&folder, "Write-Output written > [1") {
        let name = item.label;
        let file = if item.kind == Kind::Folder {
            "new.txt"
        } else {
            ""
        };
        script.push_str(&format!(
            "{line}{file}\nGet-Content -LiteralPath '{name}{file}'\n"
        ));
        expected.push("written".to_string());
    }
    assert_eq!(printed_by(program, &folder, &script), expected);
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn cmdlets_of_powershell_7_open_what_is_offered() {
    check_cmdlets("pwsh");
}

#[test]
fn cmdlets_of_windows_powershell_open_what_is_offered() {
    check_cmdlets("powershell");
}

#[test]
fn powershell_7_reads_quoted_names_back() {
    check_powershell("pwsh");
}

#[test]
fn windows_powershell_reads_quoted_names_back() {
    check_powershell("powershell");
}

#[test]
fn cmd_and_the_programs_it_starts_open_files_by_their_quoted_names() {
    let folder = folder("quoting-cmd");
    let names: Vec<&str> = NAMES.into_iter().filter(|name| name.is_ascii()).collect();
    let mut child = Command::new("cmd.exe")
        .args(["/d", "/q"])
        .current_dir(&folder)
        .env("PROMPT", "$S")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = String::new();
    let mut expected = Vec::new();
    for name in names {
        fs::write(folder.join(name), format!("<{name}>\r\n")).unwrap();
        for style in [None, Some(Quote::Double)] {
            let word = quote(ShellKind::Cmd, name, style, true);
            input.push_str(&format!("type {word}\r\nfindstr /n x*. {word}\r\n"));
            expected.push(format!("<{name}>"));
            expected.push(format!("1:<{name}>"));
        }
        let inside = folder.join(format!("{name}.d"));
        fs::create_dir_all(&inside).unwrap();
        fs::write(inside.join("in.txt"), format!("<in {name}>\r\n")).unwrap();
        let entered = quote(ShellKind::Cmd, &format!("{name}.d/"), None, false);
        let given = quote(ShellKind::Cmd, &format!("{name}.d\\"), None, false);
        input.push_str(&format!("findstr /n x*. {given}in.txt\r\n"));
        input.push_str(&format!("cd {entered}\r\ntype in.txt\r\ncd ..\r\n"));
        expected.push(format!("1:<in {name}>"));
        expected.push(format!("<in {name}>"));
    }
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let printed = String::from_utf8_lossy(&output.stdout).into_owned();
    let lines: Vec<&str> = printed
        .lines()
        .map(str::trim)
        .filter(|line| line.contains('<'))
        .collect();
    assert_eq!(lines, expected);
    fs::remove_dir_all(&folder).unwrap();
}
