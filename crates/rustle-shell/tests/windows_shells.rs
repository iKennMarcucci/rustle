#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[allow(dead_code)]
mod corpus;

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use corpus::{CMD, Entry, POWERSHELL, entries, show, squeeze};
use rustle_shell::{
    CMD_BUILTINS, CommandIndex, Language, PathExt, PathScanner, ShellKind, ShellMetadata, analyze,
};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
const NOT_FOUND: &str = "is not recognized as an internal or external command";
const GLUE: [char; 8] = ['.', '\\', ':', '+', '[', ']', '/', '('];
const BANNER_END: &str = "All rights reserved.";

fn powershell_answers(program: &str) -> Vec<[String; 3]> {
    let command = format!(
        "[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); \
         & ([scriptblock]::Create([IO.File]::ReadAllText('{FIXTURES}/powershell.ps1'))) \
         '{FIXTURES}/powershell.txt'"
    );
    let output = Command::new(program)
        .args(["-NoProfile", "-NonInteractive", "-Command", &command])
        .output()
        .unwrap();
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<String> = text.lines().map(squeeze).collect();
    lines
        .chunks(3)
        .map(|chunk| chunk.to_vec().try_into().unwrap())
        .collect()
}

fn check_powershell(program: &str, newest: bool) {
    let entries = entries(POWERSHELL);
    let answers = powershell_answers(program);
    assert_eq!(answers.len(), entries.len());
    let mut wrong = Vec::new();
    for (entry, [text, spans, names]) in entries.iter().zip(&answers) {
        assert_eq!(*text, squeeze(&format!("> {}", show(&entry.text))));
        let expected_spans = entry.shell_spans.as_ref().unwrap_or(&entry.spans);
        let expected_names = entry.shell_names.as_ref().unwrap_or(&entry.names);
        let agrees = *spans == squeeze(&format!("{} {expected_spans}", entry.mark))
            && *names == squeeze(&format!("= {expected_names}"));
        if !agrees && (newest || !entry.newest) {
            wrong.push(format!(
                "{text}\n  shell {spans}\n        {names}\n  corpus {entry:?}"
            ));
        }
        if agrees && entry.newest && !newest {
            wrong.push(format!("{text}\n  needs no mark for PowerShell 7"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn powershell_7_agrees_with_the_corpus() {
    check_powershell("pwsh", true);
}

#[test]
fn windows_powershell_agrees_with_the_corpus() {
    check_powershell("powershell", false);
}

struct Bench {
    root: PathBuf,
    count: usize,
}

struct Run {
    waits: bool,
    printed: String,
    missing: bool,
    ran: BTreeSet<String>,
}

impl Bench {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("rustle-{name}-{}", std::process::id()));
        let tools = root.join("tools");
        fs::create_dir_all(&tools).unwrap();
        for index in 0..10 {
            let mark = format!("@type nul>\"%RUSTLE_RAN%\\{index}\"\r\n");
            fs::write(tools.join(format!("p{index}.cmd")), &mark).unwrap();
            let failure = "@\"%ComSpec%\" /d /c exit 1\r\n";
            fs::write(tools.join(format!("f{index}.cmd")), mark + failure).unwrap();
        }
        Self { root, count: 0 }
    }

    fn run(&mut self, text: &str) -> Run {
        self.count += 1;
        let folder = self.root.join(self.count.to_string());
        let (work, ran) = (folder.join("work"), folder.join("ran"));
        fs::create_dir_all(work.join("my dir")).unwrap();
        fs::create_dir_all(work.join("sub")).unwrap();
        fs::create_dir_all(&ran).unwrap();
        fs::write(work.join("a.txt"), "one two\r\n").unwrap();
        let mut child = Command::new("cmd.exe")
            .args(["/d", "/q"])
            .current_dir(&work)
            .env("PATH", self.root.join("tools"))
            .env("RUSTLE_RAN", &ran)
            .env("PROMPT", "#")
            .env("X", "val")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = format!("{}\r\n", text.replace('\n', "\r\n"));
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let printed = String::from_utf8_lossy(&output.stdout).into_owned();
        let printed = printed.split_once(BANNER_END).unwrap().1.to_string();
        Run {
            waits: printed.trim_end().ends_with("More?"),
            printed,
            missing: String::from_utf8_lossy(&output.stderr).contains(NOT_FOUND),
            ran: fs::read_dir(&ran)
                .unwrap()
                .map(|file| file.unwrap().file_name().into_string().unwrap())
                .collect(),
        }
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn with_probes(entry: &Entry) -> (String, BTreeSet<String>) {
    let mut text = entry.text.clone();
    let mut reached = BTreeSet::new();
    let commands = analyze(&text, Language::Cmd).commands;
    let notes: Vec<&str> = entry.names.split(" | ").collect();
    for (index, command) in commands.iter().enumerate().rev() {
        let name = command.name.as_deref().unwrap_or_default();
        if name.eq_ignore_ascii_case("call") {
            continue;
        }
        if entry.mark == '+' && !notes[index].starts_with('?') {
            reached.insert(index.to_string());
        }
        let kind = if name.starts_with("bad") { 'f' } else { 'p' };
        let glued = text[command.range.end..]
            .chars()
            .next()
            .is_some_and(|next| !" \t\n,;=&|<>()".contains(next));
        let gap = if glued {
            " "
        } else if entry.mark == '-' && text[command.range.clone()].ends_with('^') {
            "^"
        } else {
            ""
        };
        text.replace_range(command.range.clone(), &format!("{kind}{index}{gap}"));
    }
    (text, reached)
}

#[test]
fn cmd_runs_what_the_corpus_says() {
    let mut bench = Bench::new("cmd-corpus");
    let mut wrong = Vec::new();
    for entry in entries(CMD) {
        let (text, reached) = with_probes(&entry);
        let run = bench.run(&text);
        let quiet = run
            .printed
            .replace("More?", "")
            .replace('#', "")
            .trim()
            .is_empty();
        if run.waits != (entry.mark == '-') || run.ran != reached || run.missing || !quiet {
            wrong.push(format!(
                "{}\n  as {} waits {} ran {:?} expected {reached:?} missing {} printed {:?}",
                show(&entry.text),
                show(&text),
                run.waits,
                run.ran,
                run.missing,
                run.printed,
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn cmd_finds_its_own_commands_with_text_glued_to_them() {
    let mut bench = Bench::new("cmd-glued");
    let mut glued = 0;
    for entry in entries(CMD) {
        let commands = analyze(&entry.text, Language::Cmd).commands;
        let attached = commands.iter().any(|command| {
            let name = command.name.as_deref().unwrap_or_default();
            let name = name.to_ascii_lowercase();
            CMD_BUILTINS.contains(&name.as_str())
                && name != "if"
                && name != "for"
                && entry.text[command.range.end..].starts_with(GLUE)
        });
        if attached && commands.len() == 1 {
            glued += 1;
            assert!(!bench.run(&entry.text).missing, "{}", entry.text);
        }
    }
    assert!(glued >= 10);
    for name in CMD_BUILTINS {
        assert!(!bench.run(&format!("{name} /?")).missing, "{name}");
    }
}

struct Folder;

impl PathScanner for Folder {
    fn executables(&self, directory: &Path) -> Vec<String> {
        fs::read_dir(directory)
            .unwrap()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    fn is_directory(&self, path: &Path) -> bool {
        path.is_dir()
    }
}

#[test]
fn both_shells_find_the_files_the_index_knows() {
    let folder = std::env::temp_dir().join(format!("rustle-pathext-{}", std::process::id()));
    let empty = folder.join("empty");
    fs::create_dir_all(&empty).unwrap();
    for file in [
        "alpha.cmd",
        "beta.bat",
        "gamma.txt",
        "delta.ps1",
        "epsilon",
        "my.tool.cmd",
        "zeta.vbs",
    ] {
        fs::write(folder.join(file), "").unwrap();
    }
    let endings = ".COM;.EXE;.BAT;.CMD";
    let index = |kind, path: &Path| {
        let metadata = ShellMetadata {
            path: path.to_str().unwrap().to_string(),
            ..ShellMetadata::default()
        };
        CommandIndex::windows(kind, &metadata, PathExt::parse(endings), &Folder)
    };
    let system = std::env::var("SystemRoot").unwrap();
    for name in [
        "alpha",
        "ALPHA",
        "alpha.cmd",
        "beta",
        "beta.BAT",
        "gamma",
        "gamma.txt",
        "delta",
        "delta.ps1",
        "epsilon",
        "my.tool",
        "my",
        "zeta",
        "zeta.vbs",
        "eta.vbs",
    ] {
        let run = |program: &str, arguments: &[&str], path: &Path, current: &Path| {
            Command::new(program)
                .args(arguments)
                .env("PATH", path)
                .env("PATHEXT", endings)
                .current_dir(current)
                .output()
                .unwrap()
        };
        let opens_a_window = name.ends_with(".ps1") || name.ends_with(".txt");
        for (path, current) in [(&folder, &empty), (&empty, &folder)] {
            let known = index(ShellKind::Cmd, path)
                .unknown(
                    &analyze(name, Language::Cmd).commands,
                    None,
                    Some(current),
                    &Folder,
                )
                .is_empty();
            if opens_a_window {
                assert!(known, "cmd {name}");
                continue;
            }
            let shell = format!("{system}\\System32\\cmd.exe");
            let output = run(&shell, &["/d", "/c", name], path, current);
            let missing = String::from_utf8_lossy(&output.stderr).contains(NOT_FOUND);
            assert_eq!(known, !missing, "cmd {name} in {}", current.display());
        }
        let question = format!("[bool](Get-Command '{name}' -ErrorAction Ignore)");
        let shell = format!("{system}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
        let arguments = ["-NoProfile", "-NonInteractive", "-Command", &question];
        let output = run(&shell, &arguments, &folder, &empty);
        let found = String::from_utf8_lossy(&output.stdout).trim() == "True";
        let known = index(ShellKind::PowerShell, &folder).knows(name);
        assert_eq!(known, found, "PowerShell {name}");
    }
    fs::remove_dir_all(&folder).unwrap();
}
