#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use rustle_core::shell::{MarkerKind, encode_marker};
use rustle_term::{
    Block, BlockKind, CmdEffects, ScreenOwner, Terminal, decode_block, encode_block,
};
use support::terminal;

const NONCE: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";
const READS: [usize; 5] = [1, 2, 7, 64, 200];
const HOME: &str = r"C:\rustle-fixture";
const SUB: &str = r"C:\rustle-fixture\sub";
const REFUSED: &str = "The syntax of the command is incorrect.";
const WIDE: &str = "a line that is longer than the eighty columns of this window, so that it has to wrap on two rows";
const COLORED: &str =
    "powershell -NoProfile -Command \"[Console]::Write([char]27 + '[31mred' + [char]27 + '[0m')\"";
const LEFT_IN_ALT: &str = "powershell -NoProfile -Command \"[Console]::Write('left' + [char]27 + '[?1049h' + [char]27 + '[?1000h' + [char]27 + '[2Jinside')\"";
const LOUD: [&str; 5] = [
    ">echo loud one",
    "loud one",
    ">set L=1",
    ">echo loud two",
    "loud two",
];
const ANSWERED: [&str; 12] = [
    ">echo step 1",
    "step 1",
    ">ping -n 2 127.0.0.1  1>nul",
    ">echo step 2",
    "step 2",
    ">pause",
    "Press any key to continue . . .",
    ">set /p NAME=Your name:",
    "Your name: kenn",
    ">ping -n 2 127.0.0.1  1>nul",
    ">echo hello kenn",
    "hello kenn",
];
const FILES: [&str; 10] = [
    "asks.bat",
    "errors.bat",
    "inner.cmd",
    "late.bat",
    "long.bat",
    "loud.bat",
    "quiet.bat",
    "sub",
    "three.txt",
    "waits.bat",
];
const PINGED: [&str; 11] = [
    "",
    "Pinging 127.0.0.1 with 32 bytes of data:",
    "Reply from 127.0.0.1: bytes=32 time<1ms TTL=128",
    "Reply from 127.0.0.1: bytes=32 time<1ms TTL=128",
    "",
    "Ping statistics for 127.0.0.1:",
    "    Packets: Sent = 2, Received = 2, Lost = 0 (0% loss),",
    "Approximate round trip times in milli-seconds:",
    "    Minimum = 0ms, Maximum = 0ms, Average = 0ms",
    ">echo typed early",
    "typed early",
];
const UNKNOWN: [&str; 2] = [
    "'nosuchcommand' is not recognized as an internal or external command,",
    "operable program or batch file.",
];
const LONGEST_QUIET: Duration = Duration::from_millis(300);
const SHORTEST_QUIET: Duration = Duration::from_millis(30);

#[derive(Debug)]
struct Step {
    offset: usize,
    what: String,
    text: String,
}

type Summary = (String, Option<i32>, String, Vec<String>);

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

fn plain(escaped: &str) -> String {
    let mut text = String::new();
    let mut letters = escaped.chars();
    while let Some(letter) = letters.next() {
        if letter != '\\' {
            text.push(letter);
            continue;
        }
        match letters.next().unwrap() {
            'r' => text.push('\r'),
            'u' => {
                let code: String = letters
                    .by_ref()
                    .skip(1)
                    .take_while(|letter| *letter != '}')
                    .collect();
                text.push(char::from_u32(u32::from_str_radix(&code, 16).unwrap()).unwrap());
            }
            other => text.push(other),
        }
    }
    text
}

fn steps(name: &str) -> Vec<Step> {
    String::from_utf8(fixture(name))
        .unwrap()
        .lines()
        .map(|line| {
            let mut words = line.splitn(3, ' ');
            Step {
                offset: words.next().unwrap().parse().unwrap(),
                what: words.next().unwrap().to_string(),
                text: plain(words.next().unwrap()),
            }
        })
        .collect()
}

fn take(term: &mut Terminal, step: &Step) {
    let later = Instant::now() + LONGEST_QUIET;
    match step.what.as_str() {
        "submit" => {
            let effects = CmdEffects {
                clears_blocks: step.text == "cls",
                keeps_code: step.text.starts_with("echo ") || step.text == "cls",
                types_ahead: false,
            };
            assert!(term.submit_to_cmd(&step.text, effects), "{step:?}");
        }
        "keys" => term.keys_sent(step.text.as_bytes()),
        "ask" => assert!(term.settle(later), "{step:?}"),
        "release" => {
            assert!(!term.settle(later), "{step:?}");
            assert!(term.editing(), "{step:?}");
        }
        other => panic!("what is {other}?"),
    }
}

fn observe(name: &str, read: usize) -> Vec<Block> {
    let bytes = fixture(&format!("{name}.bin"));
    let prompt = encode_marker(NONCE, MarkerKind::PromptEnd, b"");
    let mut term = terminal(80, 24).with_owner(ScreenOwner::Host);
    term.start_cmd_blocks(NONCE, name == "cmd");
    let mut seen: Vec<Block> = Vec::new();
    let mut from = 0;
    let end = Step {
        offset: bytes.len(),
        what: String::new(),
        text: String::new(),
    };
    for step in steps(&format!("{name}.steps")).iter().chain([&end]) {
        let mut rest = &bytes[from..step.offset];
        while !rest.is_empty() {
            let part = rest.split_off(..read.min(rest.len())).unwrap();
            term.feed(part);
            term.take_replies();
            collect(&mut seen, &term);
            let more = rest.windows(prompt.len()).any(|bytes| bytes == prompt);
            let soon = Instant::now() + SHORTEST_QUIET;
            assert!(
                !more || term.settles_at().is_none_or(|at| at > soon),
                "{name} read by {read} would end a command before {step:?}"
            );
        }
        from = step.offset;
        if !step.what.is_empty() {
            take(&mut term, step);
            collect(&mut seen, &term);
        }
    }
    assert!(term.editing());
    seen
}

fn collect(seen: &mut Vec<Block>, term: &Terminal) {
    for block in term.blocks() {
        if seen.iter().all(|known| known.info.id != block.info.id) {
            seen.push(block.clone());
        }
    }
}

fn summary(block: &Block) -> Summary {
    assert_eq!(block.info.kind, BlockKind::Command);
    let lines = block.lines.iter().map(|line| line.text().to_string());
    (
        block.info.command.clone(),
        block.info.exit,
        block.info.cwd.clone(),
        lines.collect(),
    )
}

fn echoed(lines: &[&str]) -> Vec<String> {
    lines
        .iter()
        .flat_map(|line| match line.strip_prefix('>') {
            Some(line) => vec![String::new(), format!("{HOME}>{line}")],
            None => vec![line.to_string()],
        })
        .collect()
}

fn expected() -> Vec<Summary> {
    let long: Vec<String> = (1..=190)
        .flat_map(|line| [format!(">echo {line}"), line.to_string()])
        .collect();
    let long: Vec<&str> = long.iter().map(String::as_str).collect();
    let command = |text: &str, exit: Option<i32>, cwd: &str, lines: &[&str]| {
        (text.to_string(), exit, cwd.to_string(), echoed(lines))
    };
    vec![
        command("echo hello", Some(0), HOME, &["hello"]),
        command("cmd /c exit 3", Some(3), HOME, &[]),
        command("echo %errorlevel%", None, HOME, &["3"]),
        command("loud.bat", Some(3), HOME, &LOUD),
        command("if", Some(1), HOME, &[REFUSED]),
        command(
            "inner.cmd",
            Some(0),
            HOME,
            &[
                &[">call loud.bat"][..],
                &LOUD,
                &[">call quiet.bat", "quiet one", "quiet two"],
            ]
            .concat(),
        ),
        command("waits.bat", Some(0), HOME, &ANSWERED),
        command("errors.bat", Some(7), HOME, &["failing"]),
        command("dir /b", Some(0), HOME, &FILES),
        command("long.bat", Some(0), HOME, &long),
        command(&format!("echo {WIDE}"), Some(0), HOME, &[WIDE]),
        command("echo ñ 漢字 🙂", Some(0), HOME, &["ñ 漢字 🙂"]),
        command("ping -n 2 127.0.0.1", Some(0), HOME, &PINGED),
        command(COLORED, Some(0), HOME, &["red"]),
        command(LEFT_IN_ALT, Some(0), HOME, &["left"]),
        command(
            "echo after the full screen",
            Some(0),
            HOME,
            &["after the full screen"],
        ),
        command("cd sub", Some(0), HOME, &[]),
        command("| dir", Some(1), SUB, &["| was unexpected at this time."]),
        command("echo after cls", Some(0), SUB, &["after cls"]),
        command("nosuchcommand", Some(9009), SUB, &UNKNOWN),
    ]
}

#[test]
fn a_recorded_session_gives_the_same_blocks_with_the_hidden_line_on_and_off() {
    for (name, exit_codes) in [("cmd", true), ("cmd-without-codes", false)] {
        let mut wanted = expected();
        for (command, exit, _, _) in &mut wanted {
            if !exit_codes && !["if", "| dir"].contains(&command.as_str()) {
                *exit = None;
            }
        }
        for read in READS {
            let blocks = observe(name, read);
            let seen: Vec<Summary> = blocks.iter().map(summary).collect();
            assert_eq!(seen, wanted, "{name} read by {read}");
            for block in &blocks {
                let back = decode_block(&encode_block(block)).unwrap();
                assert_eq!(summary(&back), summary(block));
            }
        }
    }
}
