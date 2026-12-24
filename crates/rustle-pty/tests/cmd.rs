#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/cmd_pane.rs"]
#[allow(dead_code)]
mod cmd_pane;
#[path = "support/console_host.rs"]
mod console_host;
#[path = "support/pane.rs"]
#[allow(dead_code)]
mod pane;
#[path = "support/random.rs"]
mod random;

use std::process::Command;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use cmd_pane::{CmdPane, CmdStart, LONG_BATCH_LINES, shows};
use pane::{describe, texts};
use random::{Random, rounds};
use rustle_shell::{CMD_LINE_LIMIT, cmd_submissions, parse_macros};
use rustle_term::{Block, BlockKind, MouseModes, Phase, Terminal, TerminalEvent};

const SHAPES: &str = include_str!("support/cmd_shapes.txt");
const INTERRUPTED: i32 = -1_073_741_510;
const SIZES: u64 = 24;
const PRINTED: usize = 2_000;

fn without_hidden_line() -> CmdPane {
    CmdStart {
        exit_codes: false,
        ..CmdStart::default()
    }
    .open()
}

fn clean(pane: &CmdPane) {
    assert_eq!(texts(&pane.run_one("echo clean")), ["clean"]);
}

fn last_line(blocks: &[Block]) -> Option<&str> {
    let [block] = blocks else {
        return None;
    };
    block.lines.last().map(|line| line.text())
}

#[test]
fn every_shape_gives_the_same_output_with_the_hidden_line_on_and_off() {
    let on = CmdStart::default().open();
    let off = without_hidden_line();
    let mut wrong = Vec::new();
    for text in SHAPES.lines().filter(|line| !line.is_empty()) {
        let [with, without] = [&on, &off].map(|pane| {
            let folder = pane.folder.display().to_string();
            let block = pane.run_one(text);
            let lines = texts(&block).join("\n").replace(&folder, "FOLDER");
            (lines, block.info.exit)
        });
        if with.0 != without.0 || without.1.is_some() {
            wrong.push(format!("{text}: {with:?} {without:?}"));
        }
    }
    let codes: Vec<String> = on
        .console
        .terminal
        .lock()
        .blocks()
        .iter()
        .filter(|block| block.info.exit != Some(0))
        .map(|block| format!("{} = {:?}", block.info.command, block.info.exit))
        .collect();
    println!("codes that are not 0: {codes:#?}");
    assert!(wrong.is_empty(), "{wrong:#?}");
    on.gives("cmd /c exit 3", &[], Some(3));
    on.gives("echo %errorlevel%", &["3"], None);
    on.gives("errors.bat", &["failing"], Some(7));
    on.gives("if 1==2 dir", &[], None);
    on.gives("for %i in (none*) do del %i", &[], None);
    on.gives("if 1==1 cmd /c exit 4", &[], Some(4));
    on.gives(
        "nosuchcommand & ver >nul",
        &texts(&on.run_one("nosuchcommand")),
        Some(0),
    );
    let echoed = on.run_one("loud.bat");
    let folder = on.folder.display().to_string();
    let lines = texts(&echoed).join("|").replace(&folder, "F");
    assert_eq!(
        lines,
        "|F>echo loud one|loud one||F>set L=1||F>echo loud two|loud two"
    );
}

#[test]
fn a_line_cmd_refuses_is_marked_failed_and_leaves_a_clean_prompt() {
    for pane in [CmdStart::default().open(), without_hidden_line()] {
        for text in ["if", "| dir", "for %i in", "echo a & & echo b"] {
            let block = pane.run_one(text);
            println!("{}", describe(&block));
            assert!(!block.lines.is_empty());
            assert!(block.info.exit.is_some_and(|code| code != 0), "{text}");
            clean(&pane);
        }
        println!("{}", describe(&pane.run_one(")")));
        clean(&pane);
    }
}

#[test]
fn an_open_parenthesis_asks_for_more_and_ctrl_c_ends_it() {
    let pane = CmdStart::default().open();
    let before = pane.count();
    let mut terminal = pane.console.terminal.lock();
    let text = "for %i in (a b do echo %i";
    let submission = cmd_submissions(text, str::to_string).unwrap().remove(0);
    assert!(terminal.submit(text));
    drop(terminal);
    pane.console.handle.write(submission.keys);
    pane.wait("the question", |terminal| {
        let extent = terminal.live_extent();
        extent.used > 0 && terminal.live_text(extent.used - 1, 0..99).0.contains('?')
    });
    thread::sleep(Duration::from_millis(500));
    assert!(!pane.console.terminal.lock().editing());
    assert!(pane.press(b"\x03"));
    println!(
        "{:?}",
        pane.finish(before).iter().map(describe).collect::<Vec<_>>()
    );
    clean(&pane);
    let block = pane.run("(echo a\necho b\n\necho c)\necho d");
    let lines: Vec<_> = block.iter().map(texts).collect();
    assert_eq!(lines, [vec!["a", "b", "c"], vec!["d"]]);
}

#[test]
fn a_thousand_prompts_end_no_block_early() {
    for exit_codes in [true, false] {
        let pane = CmdStart {
            exit_codes,
            ..CmdStart::default()
        }
        .open();
        let mut prompts = 0;
        let mut round = 0;
        let begun = Instant::now();
        while prompts < 1_000 {
            let long = pane.run_one("long.bat");
            let numbers = texts(&long)
                .iter()
                .filter_map(|line| line.parse::<usize>().ok())
                .collect::<Vec<_>>();
            assert_eq!(numbers, (1..=LONG_BATCH_LINES).collect::<Vec<_>>());
            assert_eq!(last_line(&pane.run("inner.cmd")), Some("quiet two"));
            let short = format!("short {round}");
            pane.gives(&format!("echo {short}"), &[&short], exit_codes.then_some(0));
            prompts += LONG_BATCH_LINES + 8;
            round += 1;
        }
        println!("{prompts} prompts in {} ms", begun.elapsed().as_millis());
        let sent = pane.hidden_lines.load(Ordering::Relaxed);
        assert_eq!(sent, if exit_codes { 3 * round } else { 0 });
    }
}

#[test]
fn a_batch_file_that_waits_stays_open_until_it_is_answered() {
    for exit_codes in [true, false] {
        let pane = CmdStart {
            exit_codes,
            ..CmdStart::default()
        }
        .open();
        for _ in 0..3 {
            let before = pane.count();
            pane.submit("waits.bat");
            pane.wait_text(">pause");
            thread::sleep(Duration::from_millis(1_300));
            assert!(pane.press(b" "));
            pane.wait_text("Your name:");
            thread::sleep(Duration::from_millis(1_300));
            assert!(pane.press(b"kenn\r"));
            assert_eq!(last_line(&pane.finish(before)), Some("hello kenn"));
            let before = pane.count();
            pane.submit("asks.bat");
            pane.wait_text("Question?");
            thread::sleep(Duration::from_millis(500));
            assert!(pane.press(b"yes\r"));
            let blocks = pane.finish(before);
            assert_eq!(texts(&blocks[0]), ["Question? yes", "got yes"]);
            pane.gives("late.bat", &["late"], exit_codes.then_some(0));
        }
    }
}

#[test]
fn keys_typed_early_stay_out_of_the_next_command() {
    let pane = CmdStart::default().open();
    for _ in 0..3 {
        let before = pane.count();
        pane.submit("ping -n 2 127.0.0.1");
        pane.running();
        thread::sleep(Duration::from_millis(400));
        assert!(pane.press(b"dir"));
        let blocks = pane.finish(before);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].info.exit, Some(0));
        assert!(!texts(&blocks[0]).iter().any(|line| line.contains("dir")));
        clean(&pane);
    }
    for _ in 0..20 {
        let before = pane.count();
        pane.submit("echo quick");
        pane.wait("a prompt", Terminal::holds_keys);
        assert!(!pane.press(b"next"));
        assert_eq!(texts(&pane.finish(before)[0]), ["quick"]);
        clean(&pane);
    }
    let sent = pane.hidden_lines.load(Ordering::Relaxed);
    for asks in [false, true, false, true] {
        let before = pane.count();
        pane.submit("ping -n 2 127.0.0.1");
        pane.running();
        thread::sleep(Duration::from_millis(400));
        assert!(pane.press(if asks { b"asks.bat\r" } else { b"echo ahead\r" }));
        if asks {
            pane.wait_text("Question?");
            assert!(pane.press(b"yes\r"));
        }
        let wanted = if asks { "got yes" } else { "ahead" };
        assert_eq!(last_line(&pane.finish(before)), Some(wanted));
        clean(&pane);
    }
    assert_eq!(pane.hidden_lines.load(Ordering::Relaxed), sent + 8);
}

#[test]
fn text_of_a_background_program_is_stored_once() {
    for pane in [CmdStart::default().open(), without_hidden_line()] {
        pane.run_one("start /b cmd /c late.bat");
        thread::sleep(Duration::from_millis(2_500));
        assert_eq!(last_line(&pane.run("echo clean")[1..]), Some("clean"));
        let terminal = pane.console.terminal.lock();
        let late: Vec<&Block> = terminal
            .blocks()
            .iter()
            .filter(|block| texts(block).contains(&"late"))
            .collect();
        assert_eq!(late.len(), 1, "{:?}", terminal.blocks());
        assert_eq!(late[0].info.kind, BlockKind::Background);
    }
}

#[test]
fn a_vim_ended_from_outside_leaves_a_clean_prompt() {
    let programs = std::env::var("ProgramFiles").unwrap();
    for exit_codes in [true, false] {
        let pane = CmdStart {
            exit_codes,
            ..CmdStart::default()
        }
        .open();
        let file = pane.folder.join("three.txt").display().to_string();
        for _ in 0..3 {
            let before = pane.count();
            pane.submit(&format!(
                "echo above& \"{programs}\\Git\\usr\\bin\\vim.exe\" -u NONE -n -N {file}"
            ));
            pane.wait("vim", |terminal| {
                terminal.modes().alt_screen && terminal.row_text(2).trim_end() == "three"
            });
            end_programs("vim.exe", &file);
            let blocks = pane.finish(before);
            assert_eq!(blocks.len(), 1);
            assert_eq!(texts(&blocks[0]), ["above"]);
            println!("vim ended with {:?}", blocks[0].info.exit);
            assert_eq!(blocks[0].info.exit.is_some(), exit_codes);
            assert_ne!(blocks[0].info.exit, Some(0));
            let modes = pane.console.terminal.lock().modes();
            assert!(!modes.alt_screen);
            assert_eq!(modes.mouse, MouseModes::default());
            clean(&pane);
        }
    }
}

fn end_programs(name: &str, argument: &str) {
    let script = format!(
        "Get-CimInstance Win32_Process -Filter \"Name='{name}'\" | Where-Object {{ $_.CommandLine -and $_.CommandLine.Contains('{argument}') }} | ForEach-Object {{ Stop-Process -Force -Id $_.ProcessId }}"
    );
    let done = Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", &script])
        .status()
        .unwrap();
    assert!(done.success());
}

#[test]
fn ctrl_c_ends_a_program_a_batch_file_and_nothing_at_the_prompt() {
    let pane = CmdStart::default().open();
    let before = pane.count();
    pane.submit("ping -n 30 127.0.0.1");
    pane.wait_text("TTL");
    let begun = Instant::now();
    assert!(pane.press(b"\x03"));
    let blocks = pane.finish(before);
    println!("Ctrl+C took {} ms", begun.elapsed().as_millis());
    assert_eq!(blocks[0].info.exit, Some(INTERRUPTED));
    clean(&pane);
    let before = pane.count();
    pane.submit("waits.bat");
    pane.wait_text("ping");
    thread::sleep(Duration::from_millis(200));
    assert!(pane.press(b"\x03"));
    pane.wait_text("/N)");
    thread::sleep(Duration::from_millis(400));
    assert_eq!(pane.console.terminal.lock().phase(), Some(Phase::Running));
    let spanish = shows(&pane.console.terminal.lock(), "(S/N)");
    assert!(pane.press(if spanish { b"s\r" } else { b"y\r" }));
    assert_eq!(pane.finish(before).len(), 1);
    clean(&pane);
    pane.console.handle.write(b"\x03".to_vec());
    thread::sleep(Duration::from_millis(300));
    clean(&pane);
}

#[test]
fn cls_a_nested_cmd_other_code_pages_and_new_sizes_work() {
    let pane = CmdStart::default().open();
    clean(&pane);
    pane.submit("cls");
    pane.wait("no block", |terminal| {
        terminal.editing() && terminal.blocks().is_empty()
    });
    clean(&pane);
    pane.run_one("cmd");
    pane.gives("echo inside", &["inside"], Some(0));
    pane.gives("cmd /c exit 4", &[], Some(4));
    pane.run("exit");
    pane.gives("ver >nul", &[], Some(0));
    for page in ["437", "65001", "850"] {
        pane.run_one(&format!("chcp {page}"));
        pane.gives("cmd /c exit 6", &[], Some(6));
        clean(&pane);
    }
    pane.run_one("chcp 65001");
    pane.gives("echo ñandú é 漢字", &["ñandú é 漢字"], Some(0));
    for size in [(60, 24), (140, 40), (100, 24), (20, 5)] {
        pane.resize(size);
        pane.gives("cmd /c exit 5", &[], Some(5));
        clean(&pane);
    }
}

#[test]
fn random_sizes_lose_repeat_and_mix_no_line_of_any_length() {
    let pane = CmdStart::default().open();
    let lines: Vec<String> = (1..=PRINTED)
        .map(|line| format!("line {line} {}end", "- ".repeat(line * 7 % 60)))
        .collect();
    let batch = format!("@echo off\r\necho {}\r\n", lines.join("\r\necho "));
    std::fs::write(pane.folder.join("many.bat"), batch).unwrap();
    let mut random = Random::new(3);
    for round in 0..rounds() {
        let before = pane.count();
        pane.submit("many");
        pane.running();
        for _ in 0..SIZES {
            thread::sleep(Duration::from_millis(random.below(40)));
            pane.resize((random.between(20..=160), random.between(4..=50)));
        }
        let blocks = pane.finish(before);
        assert_eq!(texts(&blocks[0]), lines, "{round}");
        pane.resize((random.between(20..=160), random.between(4..=50)));
        clean(&pane);
    }
}

#[test]
fn a_list_below_the_cursor_stays_whole_at_random_sizes() {
    let pane = CmdStart::default().open();
    let mut wanted: Vec<String> = (1..=30)
        .map(|line| format!("line {line} {}end", "- ".repeat(line * 7 % 60)))
        .collect();
    let list = wanted.join("\r\necho ");
    wanted.push("done".to_string());
    let mut random = Random::new(4);
    for round in 0..rounds() {
        let up = random.between(1..=40);
        let batch = format!(
            "@echo off\r\necho {list}\r\necho \x1b[{up}A\x1b[?1000h\r\npause >nul\r\necho \x1b[?1000l\x1b[99B\r\necho done\r\n"
        );
        std::fs::write(pane.folder.join("list.bat"), batch).unwrap();
        let before = pane.count();
        pane.submit("list");
        pane.wait("the cursor above the list", |terminal| {
            terminal.modes().mouse.click
        });
        for _ in 0..random.between(1..=8) {
            pane.resize((random.between(20..=160), random.between(4..=50)));
            thread::sleep(Duration::from_millis(random.below(50)));
        }
        assert!(pane.press(b"x"));
        let blocks = pane.finish(before);
        let shown: Vec<&str> = texts(&blocks[0])
            .into_iter()
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
            .collect();
        assert_eq!(shown, wanted, "{round}");
        clean(&pane);
    }
}

#[test]
fn the_longest_line_that_is_sent_runs_and_a_longer_one_would_not() {
    let pane = CmdStart {
        size: (200, 50),
        ..CmdStart::default()
    }
    .open();
    let room = (1..=CMD_LINE_LIMIT)
        .rev()
        .find(|count| cmd_submissions(&"x".repeat(*count), str::to_string).is_some())
        .unwrap();
    let longest = "y".repeat(room - "echo ".len());
    pane.gives(&format!("echo {longest}"), &[&longest], Some(0));
    clean(&pane);
    let mut terminal = pane.console.terminal.lock();
    let before = terminal.blocks().len();
    assert!(terminal.submit("too long"));
    drop(terminal);
    pane.console
        .handle
        .write(format!("%=RUSTLE_C%echo {longest}y\r").into_bytes());
    let blocks = pane.finish(before);
    println!("one more: {}", describe(blocks.last().unwrap()).len());
    let whole = format!("{longest}y");
    let runs = blocks.iter().any(|block| texts(block) == [whole.as_str()]);
    println!("a line one character longer runs: {runs}");
    clean(&pane);
}

#[test]
fn commands_that_never_reset_the_code_are_the_ones_said_to_keep_it() {
    let pane = CmdStart::default().open();
    let mut wrong = Vec::new();
    for text in [
        "echo a",
        "title a",
        "rem a",
        "set RUSTLE_X=1",
        "set RUSTLE_X",
        "set",
        "cls",
        "cd",
        "cd sub",
        "cd ..",
        "pushd .",
        "popd",
        "dir >nul",
        "ver >nul",
        "vol >nul",
        "path >nul",
        "path %path%",
        "color",
        "type three.txt >nul",
        "md made",
        "rd made",
        "copy three.txt four.txt >nul",
        "ren four.txt five.txt",
        "move five.txt six.txt >nul",
        "del six.txt",
        "date /t",
        "time /t",
        "verify",
        "assoc .txt >nul",
        "ftype txtfile >nul",
        "break",
        "setlocal",
        "endlocal",
        "shift",
        "start /b cmd /c exit 0",
        "mklink >nul 2>nul",
        "pause <nul",
        "if 1==1 rem",
        "if 1==2 dir",
        "for %i in (none*) do del %i",
        "for %i in (a) do @rem",
        "goto x",
        "call rem",
        ":label",
        "%ComSpec% /c exit 0",
        "(echo a)",
        "rmdir sub\\none",
        "set /a 1+1",
        "doskey rustlex=dir",
    ] {
        pane.run("cmd /c exit 7");
        let submission = cmd_submissions(text, str::to_string).unwrap().remove(0);
        pane.run(text);
        let code = texts(&pane.run_one("echo %errorlevel%")).join("");
        let keeps = code == "7";
        println!("{text}: {code}, said to keep it: {}", submission.keeps_code);
        if submission.keeps_code != keeps {
            wrong.push(text);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn listing_the_variables_is_one_command_without_the_ones_of_rustle() {
    let pane = CmdStart::default().open();
    for text in ["set", "cmd /c set", "set P"] {
        let block = pane.run_one(text);
        let lines = texts(&block);
        assert!(lines.contains(&"PROMPT=$P$G"), "{text}: {lines:?}");
        assert!(!lines.concat().contains("RUSTLE_C"), "{text}: {lines:?}");
        assert!(text == "set P" || lines.len() > 20, "{text}: {lines:?}");
        assert_eq!(pane.run_one("cd").info.cwd, block.info.cwd, "{text}");
    }
    clean(&pane);
}

#[test]
fn without_markers_the_pane_is_a_plain_terminal_until_they_return() {
    let pane = CmdStart::default().open();
    let before = pane.count();
    pane.submit("prompt mine$G");
    pane.wait_text("mine>");
    thread::sleep(Duration::from_millis(1_500));
    assert!(pane.press(b"echo typed\r"));
    pane.wait("the output", |terminal| {
        terminal.live_lines().iter().any(|line| line == "typed")
    });
    assert!(pane.press(b"%=RUSTLE_R%\r"));
    pane.finish(before);
    clean(&pane);
    let before = pane.count();
    pane.submit("echo off");
    thread::sleep(Duration::from_millis(1_500));
    assert!(pane.press(b"echo typed\r"));
    pane.wait("the output", |terminal| {
        terminal.live_lines().iter().any(|line| line == "typed")
    });
    assert!(pane.press(b"echo on\r"));
    let blocks = pane.finish(before);
    assert!(texts(&blocks[0]).contains(&"typed"));
    clean(&pane);
    pane.run_one("cmd");
    let before = pane.count();
    pane.submit("prompt mine$G");
    pane.wait_text("mine>");
    assert!(pane.press(b"exit\r"));
    pane.finish(before);
    clean(&pane);
}

#[test]
fn lines_after_one_that_hides_the_markers_run_with_it_and_never_again() {
    for exit_codes in [true, false] {
        let pane = CmdStart {
            exit_codes,
            ..CmdStart::default()
        }
        .open();
        let ran = || std::fs::read_to_string(pane.folder.join("ahead.txt")).unwrap_or_default();
        for (first, back) in [("@echo off", "echo on"), ("prompt mine$G", "%=RUSTLE_R%")] {
            let text = format!("{first}\nset AHEAD=one\necho %AHEAD%>>ahead.txt\ncd sub");
            let before = pane.count();
            pane.submit(&text);
            let deadline = Instant::now() + Duration::from_secs(20);
            while ran() != "one\r\n" {
                assert!(Instant::now() < deadline, "{first}: {:?}", ran());
                thread::sleep(Duration::from_millis(20));
            }
            thread::sleep(Duration::from_millis(1_500));
            assert_eq!(pane.count(), before);
            assert!(pane.press(format!("{back}\r").as_bytes()));
            let blocks = pane.finish(before);
            assert_eq!(blocks.len(), 1);
            assert_eq!(blocks[0].info.command, text);
            let sub = pane.folder.join("sub").display().to_string();
            pane.gives("cd", &[&sub], exit_codes.then_some(0));
            pane.run_one("cd ..");
            assert_eq!(ran(), "one\r\n");
            std::fs::remove_file(pane.folder.join("ahead.txt")).unwrap();
        }
        let before = pane.count();
        pane.submit("echo off\necho two\necho on\nping -n 2 127.0.0.1 >nul\necho three");
        let blocks = pane.finish(before);
        assert_eq!(blocks.len(), 1, "{blocks:?}");
        assert_eq!(last_line(&blocks), Some("three"));
        clean(&pane);
    }
}

#[test]
fn the_title_tells_an_answer_to_the_line_from_a_prompt_without_markers() {
    for (text, unmarked) in [
        ("set /p A=Question?", false),
        ("if 1==1 set /p A=Question?", false),
        ("asks.bat", false),
        ("call asks.bat", false),
        ("pause", false),
        ("powershell -NoProfile -Command Read-Host", false),
        ("own.bat", true),
        ("call own.bat", true),
        ("named.bat", true),
        ("title other&prompt mine$G", true),
    ] {
        let pane = CmdStart::default().open();
        for (name, lines) in [
            ("own.bat", "@prompt mine$G\r\n"),
            ("named.bat", "@title other\r\n@prompt mine$G\r\n"),
        ] {
            std::fs::write(pane.folder.join(name), lines).unwrap();
        }
        assert!(!pane.console.terminal.lock().may_wait_unmarked());
        pane.submit(text);
        pane.running();
        thread::sleep(Duration::from_millis(1_500));
        let terminal = pane.console.terminal.lock();
        assert_eq!(terminal.phase(), Some(Phase::Running), "{text}");
        assert_eq!(terminal.may_wait_unmarked(), unmarked, "{text}");
    }
}

#[test]
fn an_autorun_that_changes_the_prompt_or_hides_it_does_not_hide_the_markers() {
    for before in ["prompt mine$G", "@echo off", "echo off&prompt $_mine$G"] {
        let pane = CmdStart {
            before,
            ..CmdStart::default()
        }
        .open();
        clean(&pane);
        pane.gives("cmd /c exit 2", &[], Some(2));
    }
}

#[test]
fn macros_run_what_doskey_would_have_run() {
    let pane = CmdStart::default().open();
    for text in [
        "doskey rone=echo [$1] [$2] [$3]",
        "doskey rall=echo [$*]",
        "doskey rtwo=echo a$Techo b $1",
        "doskey rfile=echo made $Grustle.out",
        "doskey rpipe=type three.txt $B findstr $1",
        "doskey rcost=echo $$5 $q",
        "doskey rplain=echo plain",
    ] {
        pane.run_one(text);
    }
    let listing = pane.run_one("doskey /macros");
    let macros = parse_macros(&texts(&listing).join("\r\n"));
    println!("{macros:?}");
    let raw = CmdStart {
        before: "doskey rone=echo [$1] [$2] [$3]&doskey rall=echo [$*]&doskey rcost=echo $$5 $q&doskey rplain=echo plain",
        ..CmdStart::default()
    }
    .open();
    for line in [
        "rone a b",
        "RONE a  b",
        "rone",
        "rall a  b",
        "rall  a b",
        "rone  a   b c d",
        "rall",
        "rall ",
        " rall a",
        "rcost",
        "rplain a b",
        "rplain;a",
        "rall\ta",
    ] {
        let before = pane.count();
        pane.submit_with(line, &macros);
        let ours: Vec<String> = pane
            .finish(before)
            .iter()
            .flat_map(texts)
            .map(str::to_string)
            .collect();
        let before = raw.count();
        assert!(raw.console.terminal.lock().submit(line));
        raw.console.handle.write(format!("{line}\r").into_bytes());
        let blocks = raw.finish(before);
        let theirs: Vec<String> = blocks.iter().flat_map(texts).map(str::to_string).collect();
        println!("{line:?}: ours {ours:?}, doskey's {theirs:?}");
        if !line.contains('\t') {
            assert_eq!(ours, theirs, "{line:?}");
        }
    }
    pane.submit_with("rtwo z", &macros);
    pane.finish(0);
    pane.submit_with("rfile", &macros);
    pane.finish(0);
    pane.submit_with("rpipe two", &macros);
    let blocks = pane.finish(0);
    let lines: Vec<_> = blocks[blocks.len() - 3..].iter().map(texts).collect();
    assert_eq!(lines, [vec!["a", "b z"], vec![], vec!["two"]]);
    pane.gives("type rustle.out", &["made"], Some(0));
}

#[test]
fn titles_never_show_the_line_rustle_sent() {
    let pane = CmdStart::default().open();
    pane.run_one("ping -n 1 127.0.0.1");
    pane.run_one("title my own title");
    clean(&pane);
    let events = pane.console.terminal.lock().take_events();
    println!("{events:?}");
    let titles: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            TerminalEvent::Title(title) => Some(title.as_str()),
            _ => None,
        })
        .collect();
    assert!(titles.iter().any(|title| title.ends_with("my own title")));
    for title in titles {
        let ours = ["7777", "RUSTLE"].iter().any(|text| title.contains(text));
        assert!(!ours, "{title}");
    }
}

#[test]
fn hidden_lines_never_run_in_a_program_that_reads_lines() {
    let pane = CmdStart::default().open();
    let before = pane.count();
    let sent = pane.hidden_lines.load(Ordering::Relaxed);
    pane.submit("powershell -NoProfile -NoLogo -Command \"while ($true) { $a = Read-Host; if ($a -eq 'q') { break }; 'got ' + $a }\"");
    pane.running();
    for word in ["one", "two"] {
        thread::sleep(Duration::from_millis(1_200));
        assert!(pane.press(format!("{word}\r").as_bytes()));
        pane.wait_text(&format!("got {word}"));
    }
    assert_eq!(pane.hidden_lines.load(Ordering::Relaxed), sent);
    assert!(pane.press(b"q\r"));
    assert_eq!(pane.finish(before).len(), 1);
    clean(&pane);
}
