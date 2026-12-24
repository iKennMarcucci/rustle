#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/console_host.rs"]
mod console_host;
#[path = "support/pane.rs"]
#[allow(dead_code)]
mod pane;

use std::path::{Path, PathBuf};
use std::time::Duration;

use pane::{Edition, Pane, Start, scrub};
use rustle_core::shell::encode_hex;
use rustle_term::Terminal;

const FOLDER: &str = r"C:\rustle-fixture";
const NAMES: &[u8] = b"f\x1fmkdir\x1ep\x1fC:\\Windows\x1ex\x1f.EXE;.CMD\x1ev\x1f7.6.1\x1e";
const SCRIPT: [&str; 16] = [
    "'hello'",
    "cmd /c exit 3",
    "Write-Host 'red' -ForegroundColor Red",
    "1..300",
    "'a' * 500",
    "1..3 | ForEach-Object { [Console]::Write(\"`r$_%\"); Start-Sleep -Milliseconds 50 }; ''",
    "[Console]::Write(\"$([char]27)[?1049h$([char]27)[2Jalt$([char]27)[?1049l\"); 'back'",
    "[Console]::Write(\"left in alt$([char]27)[?1049h$([char]27)[?1000h$([char]27)[2Jinside\")",
    "cmd /c echo native",
    "'ñ 漢字 🙂'",
    "Get-Item nofile",
    "if (",
    "cd C:\\Windows",
    "'doomed'",
    "cls",
    "'after cls'",
];

fn output() -> PathBuf {
    let folder = PathBuf::from(std::env::var_os("RUSTLE_RECORDINGS").expect("where to record"));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

fn save(name: &str, bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes).to_lowercase();
    for name in ["USERNAME", "COMPUTERNAME"] {
        let word = std::env::var(name).unwrap().to_lowercase();
        assert!(!text.contains(&word) && !text.contains(&encode_hex(word.as_bytes())));
    }
    std::fs::write(output().join(name), bytes).unwrap();
}

fn wait_ready(pane: &Pane) {
    assert!(
        pane.holds(Duration::from_secs(180), Terminal::editing),
        "{}",
        pane.shown()
    );
}

#[test]
#[ignore = "records fixtures from the real shells"]
fn record_a_session_of_each_powershell() {
    std::fs::create_dir_all(FOLDER).unwrap();
    for (edition, name) in [
        (Edition::Seven, "pwsh-7.bin"),
        (Edition::Windows, "powershell-5.1.bin"),
    ] {
        let mut start = Start::new(edition);
        start.folder = PathBuf::from(FOLDER);
        let pane = start.open();
        for text in SCRIPT {
            pane.submit(text);
            wait_ready(&pane);
        }
        pane.submit("exit");
        pane.wait("the end", |terminal| {
            terminal
                .blocks()
                .last()
                .is_some_and(|block| block.info.command == "exit")
        });
        let bytes = pane.reads.lock().unwrap().concat();
        save(name, &scrub(&bytes, "M", NAMES));
    }
}

#[test]
#[ignore = "records fixtures from the real shells"]
fn record_npm_install() {
    let folder = Path::new(FOLDER).join("npm");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("package.json"),
        "{\"name\":\"fixture\",\"version\":\"1.0.0\"}",
    )
    .unwrap();
    let mut start = Start::new(Edition::Seven);
    start.folder = folder;
    start.env = &[("npm_config_progress", "true")];
    let pane = start.open();
    pane.reads.lock().unwrap().clear();
    pane.submit("npm install express eslint typescript");
    wait_ready(&pane);
    let reads = pane.reads.lock().unwrap().clone();
    let lengths: Vec<String> = reads.iter().map(|read| read.len().to_string()).collect();
    save("npm-install.bin", &reads.concat());
    std::fs::write(output().join("npm-install.reads"), lengths.join("\n")).unwrap();
}
