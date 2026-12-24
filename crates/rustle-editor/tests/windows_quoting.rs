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

const LIKE_OPTIONS: [&str; 2] = ["-dash.txt", "–long dash.txt"];
const NAMES: [&str; 24] = [
    "plain.txt",
    "my file.txt",
    "it's.txt",
    "a&b.txt",
    "100%.txt",
    "a^b.txt",
    "a+b.txt",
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
    "%OS%.txt",
    "50% of 100%.txt",
    "😀 smile.txt",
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
    git_bash: Option<String>,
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

    fn variable(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn git_bash_root(&self) -> Option<&str> {
        self.git_bash.as_deref()
    }
}

fn offered(kind: ShellKind, folder: &Path, text: &str) -> Vec<(String, Item)> {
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
    let disk = Disk {
        commands,
        git_bash: (kind == ShellKind::Bash).then(git_root),
    };
    let found = complete_in(kind, &request, &disk).unwrap();
    let before = &text[..found.range.start];
    found
        .items
        .into_iter()
        .map(|item| (format!("{before}{}", item.insert), item))
        .collect()
}

fn git_root() -> String {
    let output = Command::new("git").arg("--exec-path").output().unwrap();
    let place = PathBuf::from(String::from_utf8(output.stdout).unwrap().trim());
    let root = place.ancestors().nth(3).unwrap();
    root.to_str().unwrap().replace('/', "\\")
}

fn fill(folder: &Path, names: &[&str]) {
    for (index, name) in names.iter().enumerate() {
        fs::write(folder.join(name), format!("file {index}\r\n")).unwrap();
        let inside = folder.join(format!("{name}.d"));
        fs::create_dir_all(&inside).unwrap();
        fs::write(inside.join("in.txt"), format!("inside {index}\r\n")).unwrap();
    }
}

fn index(names: &[&str], item: &Item) -> usize {
    let name = item.label.trim_end_matches(['/', '\\']);
    let name = name.strip_suffix(".d").unwrap_or(name);
    names.iter().position(|known| *known == name).unwrap()
}

fn check_cmdlets(program: &str) {
    let names: Vec<&str> = NAMES.into_iter().chain(LIKE_OPTIONS).collect();
    for (part, names) in names.chunks(names.len().div_ceil(2)).enumerate() {
        check_cmdlets_with(program, part, names);
    }
}

fn check_cmdlets_with(program: &str, part: usize, names: &[&str]) {
    let folder = folder(&format!("cmdlets-{program}-{part}"));
    fill(&folder, names);
    let offered = |text: &str| offered(ShellKind::PowerShell, &folder, text);
    let index = |item: &Item| index(names, item);
    let mut script = String::new();
    let mut expected = Vec::new();
    for quote in ["", "'", "\""] {
        for (line, item) in offered(&format!("Get-Content {quote}")) {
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
    for (line, item) in offered("cd ") {
        if item.kind == Kind::Folder {
            script.push_str(&format!(
                "Push-Location; {line}; Get-Content in.txt; Pop-Location\n"
            ));
            expected.push(format!("inside {}", index(&item)));
        }
    }
    for (line, item) in offered("Get-Content -LiteralPath [1") {
        if item.kind == Kind::File {
            script.push_str(&format!("{line}\n"));
            expected.push(format!("file {}", index(&item)));
        }
    }
    for (line, item) in offered("Write-Output written > [1") {
        let name = item.label;
        let file = if item.kind == Kind::Folder {
            "in.txt"
        } else {
            ""
        };
        script.push_str(&format!(
            "{line}{file}\nGet-Content -LiteralPath '{name}{file}'\n"
        ));
        expected.push("written".to_string());
    }
    let source = folder.with_extension("source");
    let place = source.display();
    fs::write(&source, "copied").unwrap();
    for (line, item) in offered(&format!("Copy-Item '{place}' ")) {
        if item.kind == Kind::Folder {
            script.push_str(&format!("{line}\n"));
        }
    }
    for (line, item) in offered("New-Item -ItemType File -Path ") {
        if item.kind == Kind::Folder {
            script.push_str(&format!("$null = {line}made.txt\n"));
        }
    }
    assert_eq!(printed_by(program, &folder, &script), expected);
    for name in names {
        let inside = folder.join(format!("{name}.d"));
        assert!(inside.join(source.file_name().unwrap()).exists(), "{name}");
        assert!(inside.join("made.txt").exists(), "{name}");
    }
    fs::remove_file(&source).unwrap();
    fs::remove_dir_all(&folder).unwrap();
}

fn check_started(program: &str) {
    let folder = folder(&format!("started-{program}"));
    let names: Vec<&str> = NAMES.into_iter().chain(LIKE_OPTIONS).collect();
    let findstr = Path::new(&std::env::var("SystemRoot").unwrap()).join(r"System32\findstr.exe");
    for name in &names {
        fs::copy(&findstr, folder.join(name.replace(".txt", ".exe"))).unwrap();
    }
    fs::write(folder.join("found.txt"), "found\r\n").unwrap();
    let mut script = String::new();
    let mut expected = Vec::new();
    for (line, item) in offered(ShellKind::PowerShell, &folder, "Start-Process ") {
        if item.label.ends_with(".exe") {
            script.push_str(&format!("{line}/n,x*.,found.txt -NoNewWindow -Wait\n"));
            expected.push("1:found".to_string());
        }
    }
    assert_eq!(expected.len(), names.len());
    assert_eq!(printed_by(program, &folder, &script), expected);
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn start_process_of_powershell_7_runs_what_is_offered() {
    check_started("pwsh");
}

#[test]
fn start_process_of_windows_powershell_runs_what_is_offered() {
    check_started("powershell");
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

fn said_by_cmd(folder: &Path, input: &str) -> Vec<String> {
    let mut child = Command::new("cmd.exe")
        .args(["/d", "/q"])
        .current_dir(folder)
        .env("PROMPT", "$S")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let printed = String::from_utf8_lossy(&output.stdout).into_owned();
    let lines = printed.lines().map(|line| line.trim().to_string());
    lines.collect()
}

#[test]
fn commands_of_cmd_open_what_is_offered() {
    let folder = folder("offered-cmd");
    let names: Vec<&str> = NAMES.into_iter().filter(|name| name.is_ascii()).collect();
    fill(&folder, &names);
    let mut input = String::new();
    let mut expected = Vec::new();
    for quote in ["", "\""] {
        for (line, item) in offered(ShellKind::Cmd, &folder, &format!("type {quote}")) {
            if item.kind == Kind::Folder {
                input.push_str(&format!("{line}in.txt{quote}\r\n"));
                expected.push(format!("inside {}", index(&names, &item)));
            } else {
                input.push_str(&format!("{line}\r\n"));
                expected.push(format!("file {}", index(&names, &item)));
            }
        }
        for (line, item) in offered(ShellKind::Cmd, &folder, &format!("findstr x*. {quote}")) {
            if item.kind == Kind::File {
                input.push_str(&format!("{line}\r\n"));
                expected.push(format!("file {}", index(&names, &item)));
            }
        }
    }
    for command in ["cd", "cd /d", "pushd"] {
        for (line, item) in offered(ShellKind::Cmd, &folder, &format!("{command} ")) {
            input.push_str(&format!("{line}\r\ntype in.txt\r\ncd ..\r\n"));
            expected.push(format!("inside {}", index(&names, &item)));
        }
    }
    for (line, _) in offered(ShellKind::Cmd, &folder, "dir /b ") {
        if line.contains(".d") {
            input.push_str(&format!("{line}\r\n"));
            expected.push("in.txt".to_string());
        }
    }
    for (line, _) in offered(ShellKind::Cmd, &folder, "rd /s /q ") {
        input.push_str(&format!("{line}\r\n"));
    }
    assert_eq!(expected.len(), names.len() * 10);
    let said: Vec<String> = said_by_cmd(&folder, &input)
        .into_iter()
        .filter(|line| line == "in.txt" || line.starts_with("file ") || line.starts_with("inside "))
        .collect();
    assert_eq!(said, expected);
    let left = fs::read_dir(&folder)
        .unwrap()
        .filter(|entry| entry.as_ref().unwrap().path().is_dir());
    assert_eq!(left.count(), 0, "every folder was removed by its name");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn copy_of_cmd_takes_what_is_offered_for_one_file() {
    let folder = folder("copied-cmd");
    let names: Vec<&str> = NAMES.into_iter().filter(|name| name.is_ascii()).collect();
    fill(&folder, &names);
    let mut input = String::new();
    let mut expected = Vec::new();
    for (line, item) in offered(ShellKind::Cmd, &folder, "copy /y ") {
        if item.kind == Kind::File {
            input.push_str(&format!("{line}copied.out >nul\r\ntype copied.out\r\n"));
            input.push_str("del copied.out\r\n");
            expected.push(format!("file {}", index(&names, &item)));
        }
    }
    assert_eq!(expected.len(), names.len());
    let said = said_by_cmd(&folder, &input);
    let said: Vec<&String> = said.iter().filter(|line| line.contains("file ")).collect();
    assert_eq!(said, expected.iter().collect::<Vec<_>>());
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn start_of_cmd_runs_what_is_offered_and_takes_no_name_for_a_title() {
    let folder = folder("started-cmd");
    let names: Vec<&str> = NAMES.into_iter().filter(|name| name.is_ascii()).collect();
    fill(&folder, &names);
    let programs = folder.join("Programs & (more)");
    fs::create_dir_all(&programs).unwrap();
    let findstr = Path::new(&std::env::var("SystemRoot").unwrap()).join(r"System32\findstr.exe");
    for name in &names {
        fs::copy(&findstr, programs.join(name.replace(".txt", ".exe"))).unwrap();
    }
    fs::write(programs.join("found.txt"), "found\r\n").unwrap();
    let mut input = String::new();
    let mut expected = Vec::new();
    for (line, item) in offered(ShellKind::Cmd, &folder, "start /b /wait /d ") {
        if item.kind == Kind::Folder && item.label.contains(".d") {
            input.push_str(&format!("{line} cmd.exe /d /c type in.txt\r\n"));
            expected.push(format!("inside {}", index(&names, &item)));
        }
    }
    let typed = "start /b /wait Prog";
    let inside = offered(ShellKind::Cmd, &folder, typed).remove(0).0;
    for (line, item) in offered(ShellKind::Cmd, &folder, &inside) {
        if item.label.ends_with(".exe") {
            input.push_str(&format!(
                "{line}/n x*. \"{}\\found.txt\"\r\n",
                programs.display()
            ));
            expected.push("1:found".to_string());
        }
    }
    input.push_str("cd Prog*\r\n");
    for (line, item) in offered(ShellKind::Cmd, &programs, "start /b /wait ") {
        if item.label.ends_with(".exe") {
            input.push_str(&format!("{line}/n x*. found.txt\r\n"));
            expected.push("1:found".to_string());
        }
    }
    assert_eq!(expected.len(), names.len() * 3);
    let said: Vec<String> = said_by_cmd(&folder, &input)
        .into_iter()
        .filter(|line| line.contains("found") || line.contains("inside "))
        .collect();
    assert_eq!(said, expected);
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn git_bash_and_its_programs_get_what_is_offered() {
    let folder = folder("offered-bash");
    fill(&folder, &NAMES);
    let root = git_root();
    let mut script = String::new();
    let mut expected = Vec::new();
    for quote in ["", "'", "\""] {
        for (line, item) in offered(ShellKind::Bash, &folder, &format!("printf '%s\\n' {quote}")) {
            script.push_str(&line);
            if item.kind == Kind::Folder {
                let opened = item.insert.chars().next().filter(|_| !quote.is_empty());
                script.push_str("in.txt");
                script.extend(opened);
                expected.push(format!("{}in.txt", item.label));
            } else {
                expected.push(item.label);
            }
            script.push('\n');
        }
        for (line, item) in offered(ShellKind::Bash, &folder, &format!("cat {quote}")) {
            if item.kind == Kind::File {
                script.push_str(&format!("{line}\n"));
                expected.push(format!("file {}", index(&NAMES, &item)));
            }
        }
    }
    let (drive, rest) = folder.to_str().unwrap().split_once(':').unwrap();
    let unix = format!("/{}{}", drive.to_lowercase(), rest.replace('\\', "/"));
    let there = folder.to_str().unwrap().replace('\\', "/");
    for place in [&unix, &there, "."] {
        for (line, item) in offered(ShellKind::Bash, &folder, &format!("cat {place}/pl")) {
            if item.kind == Kind::File {
                script.push_str(&format!("{line}\n"));
                expected.push(format!("file {}", index(&NAMES, &item)));
            }
        }
    }
    for typed in ["ls /usr/bin/bash.e", "ls /etc/bash.bashr", "ls /bin/bash.e"] {
        let line = offered(ShellKind::Bash, &folder, typed).remove(0).0;
        script.push_str(&format!("{line}\n"));
        expected.push(line["ls ".len()..].trim_end().to_string());
    }
    assert_eq!(expected.len(), NAMES.len() * 9 + 6);
    let file = std::env::temp_dir().join(format!("rustle-offered-{}.sh", std::process::id()));
    fs::write(&file, script).unwrap();
    let output = Command::new(Path::new(&root).join(r"bin\bash.exe"))
        .args(["--noprofile", "--norc"])
        .arg(&file)
        .current_dir(&folder)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(errors.is_empty(), "{errors}");
    let printed = String::from_utf8(output.stdout).unwrap();
    assert_eq!(printed.lines().collect::<Vec<_>>(), expected);
    fs::remove_file(&file).unwrap();
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn cmd_and_the_programs_it_starts_open_files_by_their_quoted_names() {
    let folder = folder("quoting-cmd");
    let names: Vec<&str> = NAMES.into_iter().filter(|name| name.is_ascii()).collect();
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
    let lines: Vec<String> = said_by_cmd(&folder, &input)
        .into_iter()
        .filter(|line| line.contains('<'))
        .collect();
    assert_eq!(lines, expected);
    fs::remove_dir_all(&folder).unwrap();
}
