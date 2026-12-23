#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use rustle_editor::complete::{Quote, quote};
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

fn check_powershell(program: &str) {
    let folder = folder(&format!("quoting-{program}"));
    let styles = [None, Some(Quote::Single), Some(Quote::Double)];
    let mut script =
        String::from("[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false\n");
    let mut expected = Vec::new();
    for name in NAMES {
        for style in styles {
            let word = quote(ShellKind::PowerShell, name, style, true);
            script.push_str(&format!("Write-Output {word} -NoEnumerate\n"));
            expected.push(name);
        }
    }
    let file = folder.join("script.txt");
    fs::write(&file, script).unwrap();
    let load = format!(
        "& ([scriptblock]::Create([IO.File]::ReadAllText('{}')))",
        file.display()
    );
    let output = Command::new(program)
        .args(["-NoProfile", "-NonInteractive", "-Command", &load])
        .output()
        .unwrap();
    let printed = String::from_utf8(output.stdout).unwrap();
    assert_eq!(printed.lines().collect::<Vec<_>>(), expected);
    fs::remove_dir_all(&folder).unwrap();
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
