#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::Path;

use rustle_core::shell::{MarkerKind, encode_marker};
use rustle_term::{Block, BlockKind, Phase, ScreenOwner, Terminal, decode_block, encode_block};
use support::terminal;

const NONCE: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";
const HOME: &str = r"C:\rustle-fixture";
const WINDOWS: &str = r"C:\Windows";
const READS: [usize; 5] = [1, 2, 7, 64, 200];
const ERASED: usize = "\x1b[1G\x1b[0K".len();
const COLORED: &str = "Write-Host 'red' -ForegroundColor Red";
const PROGRESS: &str =
    "1..3 | ForEach-Object { [Console]::Write(\"`r$_%\"); Start-Sleep -Milliseconds 50 }; ''";
const ALT: &str =
    "[Console]::Write(\"$([char]27)[?1049h$([char]27)[2Jalt$([char]27)[?1049l\"); 'back'";
const LEFT_IN_ALT: &str =
    "[Console]::Write(\"left in alt$([char]27)[?1049h$([char]27)[?1000h$([char]27)[2Jinside\")";
const UNFINISHED: &str = ">> Missing condition in if statement after 'if ('.";
const SHORT_ERROR: &[&str] =
    &[r"Get-Item: Cannot find path 'C:\rustle-fixture\nofile' because it does not exist."];
const LONG_ERROR: &[&str] = &[
    r"Get-Item : Cannot find path 'C:\rustle-fixture\nofile' because it does not exist.",
    "At line:1 char:1",
    "+ Get-Item nofile",
    "+ ~~~~~~~~~~~~~~~",
    r"    + CategoryInfo          : ObjectNotFound: (C:\rustle-fixture\nofile:String) [Get-Item], ItemNo",
    "   tFoundException",
    "    + FullyQualifiedErrorId : PathNotFound,Microsoft.PowerShell.Commands.GetItemCommand",
];

type Summary = (String, Option<i32>, String, Vec<String>);

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

fn player() -> Terminal {
    let mut term = terminal(100, 30).with_owner(ScreenOwner::Host);
    term.set_marker_nonce(NONCE);
    term.start_shell_blocks();
    term
}

fn observe(bytes: &[u8], read: usize) -> (Vec<Block>, Terminal) {
    let mut term = player();
    let mut seen: Vec<Block> = Vec::new();
    for part in bytes.chunks(read) {
        term.feed(part);
        collect(&mut seen, &term);
    }
    term.finish();
    collect(&mut seen, &term);
    (seen, term)
}

fn collect(seen: &mut Vec<Block>, term: &Terminal) {
    for block in term.blocks() {
        if seen.iter().all(|known| known.info.id != block.info.id) {
            seen.push(block.clone());
        }
    }
}

fn texts(block: &Block) -> Vec<&str> {
    block.lines.iter().map(|line| line.text()).collect()
}

fn command(text: &str, exit: Option<i32>, cwd: &str, lines: &[&str]) -> Summary {
    (
        text.to_string(),
        exit,
        cwd.to_string(),
        lines.iter().map(ToString::to_string).collect(),
    )
}

fn expected(missing_file: &[&str]) -> Vec<Summary> {
    let numbers: Vec<String> = (1..=300).map(|n| n.to_string()).collect();
    let numbers: Vec<&str> = numbers.iter().map(String::as_str).collect();
    let long = "a".repeat(500);
    vec![
        command("'hello'", Some(0), HOME, &["hello"]),
        command("cmd /c exit 3", Some(3), HOME, &[]),
        command(COLORED, Some(0), HOME, &["red"]),
        command("1..300", Some(0), HOME, &numbers),
        command("'a' * 500", Some(0), HOME, &[&long]),
        command(PROGRESS, Some(0), HOME, &["3%"]),
        command(ALT, Some(0), HOME, &["back"]),
        command(LEFT_IN_ALT, Some(0), HOME, &["left in alt"]),
        command("cmd /c echo native", Some(0), HOME, &["native"]),
        command("'ñ 漢字 🙂'", Some(0), HOME, &["ñ 漢字 🙂"]),
        command("Get-Item nofile", Some(1), HOME, missing_file),
        command("if (", Some(1), HOME, &[UNFINISHED]),
        command("cd C:\\Windows", Some(0), HOME, &[]),
        command("'doomed'", Some(0), WINDOWS, &["doomed"]),
        command("'after cls'", Some(0), WINDOWS, &["after cls"]),
        command("exit", None, WINDOWS, &[]),
    ]
}

#[test]
fn a_recorded_session_gives_the_same_blocks_however_it_is_read() {
    for (shell, missing_file) in [
        ("pwsh-7.bin", SHORT_ERROR),
        ("powershell-5.1.bin", LONG_ERROR),
    ] {
        let bytes = fixture(shell);
        for read in READS {
            let (blocks, term) = observe(&bytes, read);
            let seen: Vec<Summary> = blocks
                .iter()
                .map(|block| {
                    assert_eq!(block.info.kind, BlockKind::Command);
                    let info = &block.info;
                    command(&info.command, info.exit, &info.cwd, &texts(block))
                })
                .collect();
            assert_eq!(seen, expected(missing_file), "{shell} read by {read}");
            let kept: Vec<&str> = term
                .blocks()
                .iter()
                .map(|block| block.info.command.as_str())
                .collect();
            assert_eq!(kept, ["'after cls'", "exit"], "{shell} read by {read}");
            for block in &blocks {
                let back = decode_block(&encode_block(block)).unwrap();
                assert_eq!(texts(&back), texts(block));
            }
        }
    }
}

#[test]
fn a_recorded_npm_install_never_shows_an_empty_frame_between_two_updates() {
    let lengths = String::from_utf8(fixture("npm-install.reads")).unwrap();
    let bytes = fixture("npm-install.bin");
    let mut rest = bytes.as_slice();
    let mut term = player();
    for (kind, payload) in [
        (MarkerKind::Ready, "powershell 7"),
        (MarkerKind::EditorReady, ""),
    ] {
        term.feed(&encode_marker(NONCE, kind, payload.as_bytes()));
    }
    let mut tallest = 0;
    let mut blank = 0;
    let mut updates = 0;
    for length in lengths.lines() {
        let (read, later) = rest.split_at(length.parse().unwrap());
        rest = later;
        term.feed(read);
        if term.phase() != Some(Phase::Running) {
            continue;
        }
        let extent = term.live_extent();
        let rows = extent.history + extent.used;
        assert!(rows >= tallest, "the block shrank from {tallest} to {rows}");
        tallest = rows;
        let text = (0..rows).any(|row| !term.live_text(row, 0..u16::MAX).0.trim().is_empty());
        if text {
            updates += 1;
            blank = 0;
        } else if updates > 0 {
            blank += read.len();
            assert!(blank <= ERASED, "nothing is shown for {blank} bytes");
        }
    }
    assert!(rest.is_empty());
    assert!(updates > 400, "{updates}");
    let last = term.blocks().last().unwrap();
    assert_eq!(last.info.command, "npm install express eslint typescript");
    assert_eq!(last.info.exit, Some(0));
    assert_eq!(
        texts(last),
        [
            "",
            "added 142 packages, and audited 143 packages in 34s",
            "",
            "47 packages are looking for funding",
            "  run `npm fund` for details",
            "",
            "found 0 vulnerabilities",
        ]
    );
}
