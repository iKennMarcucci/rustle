#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/console_host.rs"]
mod console_host;
#[path = "support/pane.rs"]
#[allow(dead_code)]
mod pane;
#[path = "support/random.rs"]
mod random;

use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use pane::{Edition, LIMIT, Pane, Start, describe, quoted, texts};
use random::{Random, rounds};
use rustle_core::shell::MarkerKind;
use rustle_shell::{ShellMetadata, list_commands};
use rustle_term::{Block, BlockKind, Phase, Terminal};

const VI: &str = "Set-PSReadLineOption -EditMode Vi";
const NO_READLINE: &str = "Remove-Module PSReadLine";
const ESCAPE: &[u8] = b"\x1b[27;1;27;1;0;1_\x1b[27;1;27;0;0;1_";
const INTERRUPTED: i32 = -1_073_741_510;
const SUBMISSIONS: usize = 60;
const SIZES: u64 = 24;

fn both(check: impl Fn(Edition) + Sync) {
    thread::scope(|scope| {
        for edition in Edition::BOTH {
            let check = &check;
            scope.spawn(move || check(edition));
        }
    });
}

fn commands(pane: &Pane) -> Vec<Block> {
    let terminal = pane.terminal.lock();
    let blocks = terminal.blocks().iter();
    blocks
        .filter(|block| block.info.kind == BlockKind::Command)
        .cloned()
        .collect()
}

fn exit_of(pane: &Pane, text: &str) -> Option<i32> {
    let before = commands(pane).len();
    pane.run(text);
    let all = commands(pane);
    assert_eq!(all.len(), before + 1, "{text:?} gave {}", pane.shown());
    all[before].info.exit
}

fn names(pane: &Pane) -> ShellMetadata {
    let begun = Instant::now();
    loop {
        let markers = pane.terminal.lock().take_markers();
        if let Some(first) = markers.iter().find(|marker| marker.kind.code() == b'M') {
            return ShellMetadata::parse(&first.payload);
        }
        assert!(begun.elapsed() < LIMIT, "no names came: {}", pane.shown());
        thread::sleep(Duration::from_millis(5));
    }
}

fn history(pane: &Pane) -> usize {
    pane.answer("(Get-History).Count").parse().unwrap()
}

#[test]
fn every_kind_of_failure_gives_its_own_code() {
    both(|edition| {
        let pane = Start::new(edition).open();
        assert_eq!(exit_of(&pane, "cmd /c exit 3"), Some(3));
        pane.gives("$Error.Count", &["0"], 0);
        let cases = [
            ("cmd /c exit 0", 0),
            ("Get-Item nofile -ErrorAction Ignore", 1),
            ("cmd /c exit 3", 3),
            ("Get-Item nofile -ErrorAction Ignore", 1),
            ("cmd /c exit 3", 3),
            ("'after a failure'", 0),
            ("Get-Item nofile", 1),
            ("cmd /c exit 7; 'last one worked'", 0),
            ("cmd /c exit 7; Get-Item nofile", 1),
            ("Get-Item nofile; cmd /c exit 7", 1),
            ("throw 'x'", 1),
            ("1 +* 2", 1),
            ("if (", 1),
            ("'@", 1),
            ("nosuchcommand", 1),
            ("'a' | cmd /c exit 4", 4),
            ("cmd /c exit -1073741510", INTERRUPTED),
            ("Write-Error 'x'", 1),
            ("$x = 1", 0),
            ("1/0", 1),
            ("cmd /c exit 5", 5),
            ("Get-Item nofile -ErrorAction SilentlyContinue", 1),
            ("cmd /c exit 6 2>$null", 6),
            ("cmd /c 'echo x>&2 & exit 6' 2>$null", 6),
            ("cmd /c 'echo x>&2 & exit 6' 2>&1", 6),
            ("cmd /c 'echo x>&2 & exit 0' 2>&1", 0),
            ("cmd /c 'echo x>&2 & exit 0' 2>$null", 0),
            ("git -C $env:SystemRoot status 2>$null", 128),
            ("cmd /c 'echo x>&2 & exit 6' 2>$null; Get-Item nofile", 1),
            ("$LASTEXITCODE", 0),
            ("# nothing but a comment", 0),
        ];
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|(text, code)| {
                let found = exit_of(&pane, text);
                (found != Some(*code)).then(|| format!("{text}: {found:?} instead of {code}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{edition:?} {wrong:#?}");
    });
}

#[test]
fn a_submission_runs_once_and_starts_its_block_at_once() {
    both(|edition| {
        for (label, before) in [("standard", ""), ("vi", VI), ("no PSReadLine", NO_READLINE)] {
            let pane = Start::before(edition, before).open();
            let first = history(&pane);
            let mut starts = Vec::new();
            for number in 0..SUBMISSIONS {
                let text = format!("'n{number}'");
                let begun = Instant::now();
                let before = pane.count();
                pane.submit(&text);
                pane.wait("the start", |terminal| {
                    terminal.phase() == Some(Phase::Running) || terminal.blocks().len() > before
                });
                starts.push(begun.elapsed());
                let blocks = pane.finish(before);
                assert_eq!(blocks.len(), 1, "{label} {}", pane.shown());
                assert_eq!(texts(&blocks[0]), [format!("n{number}")]);
                assert_eq!(blocks[0].info.exit, Some(0));
            }
            assert_eq!(history(&pane) - first - 1, SUBMISSIONS, "{label}");
            starts.sort_unstable();
            println!(
                "{edition:?} {label}: submission to block start, median {:?}, 95 % {:?}, worst {:?}",
                starts[SUBMISSIONS / 2],
                starts[SUBMISSIONS * 95 / 100],
                starts[SUBMISSIONS - 1]
            );
        }
    });
}

#[test]
fn a_submission_from_vi_command_mode_replaces_what_was_typed() {
    both(|edition| {
        let pane = Start::before(edition, VI).open();
        for _ in 0..10 {
            pane.press(b"zz");
            pane.press(ESCAPE);
            thread::sleep(Duration::from_millis(60));
            pane.gives("'vi'", &["vi"], 0);
        }
    });
}

#[test]
fn texts_that_typing_would_break_arrive_whole() {
    both(|edition| {
        let pane = Start::new(edition).open();
        let first = history(&pane);
        pane.gives(
            "@'\n first $x\n\n  \"second\"\n'@",
            &[" first $x", "", "  \"second\""],
            0,
        );
        pane.gives("function add($a, $b) {\n  $a + $b\n}\nadd 2 3", &["5"], 0);
        pane.gives("'ñ é 漢字 🙂'.Length; 'ñandú'", &["9", "ñandú"], 0);
        pane.gives(&format!("'{}'.Length", "x".repeat(200_000)), &["200000"], 0);
        pane.gives("  'a\tb'", &["a\t      b"], 0);
        assert_eq!(history(&pane) - first - 1, 5);
        let saved = std::fs::read_to_string(pane.scratch.join("history.txt")).unwrap();
        assert_eq!(saved.matches("ñandú").count(), 1);
    });
}

#[test]
fn unfinished_text_fails_at_once_and_the_next_command_is_whole() {
    both(|edition| {
        let pane = Start::new(edition).open();
        let problem = "Missing condition in if statement after 'if ('.";
        pane.gives("if (", &[problem], 1);
        pane.gives("'alive'", &["alive"], 0);
    });
}

#[test]
fn ctrl_c_ends_a_cmdlet_and_a_program() {
    both(|edition| {
        let pane = Start::new(edition).open();
        for text in ["Start-Sleep 30", "ping -n 30 127.0.0.1"] {
            let before = pane.count();
            pane.submit(text);
            pane.running();
            thread::sleep(Duration::from_millis(500));
            pane.press(b"\x03");
            let blocks = pane.finish(before);
            assert_eq!(
                blocks.last().unwrap().info.exit,
                Some(INTERRUPTED),
                "{text}"
            );
        }
        pane.gives("'alive'", &["alive"], 0);
        for text in ["if (", "1 +* 2", "Get-Item nofile"] {
            let before = pane.count();
            pane.submit("Start-Sleep 30");
            pane.running();
            thread::sleep(Duration::from_millis(300));
            pane.press(b"\x03");
            pane.finish(before);
            assert_eq!(exit_of(&pane, text), Some(1), "{text}");
        }
    });
}

#[test]
fn text_typed_while_a_command_runs_is_not_output() {
    both(|edition| {
        let pane = Start::new(edition).open();
        let empty = pane.screen();
        pane.submit("Start-Sleep 2");
        pane.running();
        pane.terminal.lock().take_markers();
        pane.press("typed ñ ahead".as_bytes());
        pane.wait("the prompt", Terminal::editing);
        let markers = pane.terminal.lock().take_markers();
        let ready = markers
            .iter()
            .find(|marker| marker.kind == MarkerKind::EditorReady);
        assert_eq!(ready.unwrap().text(), "typed ñ ahead");
        assert_eq!(pane.screen(), empty);
        pane.gives("'next'", &["next"], 0);
    });
}

#[test]
fn a_slow_profile_shows_its_text_and_keeps_it() {
    both(|edition| {
        let start = Start::before(edition, "Write-Host 'loading'; Start-Sleep 3");
        let pane = start.launch();
        pane.wait("the profile's text", |terminal| {
            terminal.phase() == Some(Phase::Starting) && terminal.live_lines() == ["loading"]
        });
        pane.wait("the first prompt", |terminal| terminal.editing());
        assert_eq!(pane.count(), 1);
        assert_eq!(texts(&pane.terminal.lock().blocks()[0]), ["loading"]);
        pane.gives("'first'", &["first"], 0);
    });
}

#[test]
fn the_submission_key_never_reaches_a_program() {
    both(|edition| {
        let pane = Start::new(edition).open();
        for _ in 0..10 {
            pane.gives(
                "Start-Sleep -Milliseconds 150; [Console]::KeyAvailable",
                &["False"],
                0,
            );
        }
        let before = pane.count();
        pane.submit("[Console]::ReadKey($true).KeyChar");
        pane.running();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(pane.terminal.lock().phase(), Some(Phase::Running));
        pane.press(b"k");
        assert_eq!(texts(&pane.finish(before)[0]), ["k"]);
    });
}

#[test]
fn the_script_loads_under_every_execution_policy() {
    both(|edition| {
        for policy in ["Restricted", "AllSigned", "RemoteSigned"] {
            let mut start = Start::new(edition);
            let env = [("PSExecutionPolicyPreference", policy)];
            start.env = &env;
            let pane = start.launch();
            let deadline = Instant::now() + LIMIT;
            while !pane.terminal.lock().editing() {
                assert!(Instant::now() < deadline, "{policy}: {}", pane.shown());
                let screen = pane.screen();
                let last = screen.iter().rfind(|row| !row.trim().is_empty());
                let asks = last.is_some_and(|row| row.trim_end().ends_with("):"));
                if asks {
                    assert_eq!(pane.terminal.lock().phase(), Some(Phase::Starting));
                    pane.press(b"r\r");
                }
                thread::sleep(Duration::from_millis(500));
            }
            assert_eq!(exit_of(&pane, "cmd /c exit 6"), Some(6), "{policy}");
        }
    });
}

#[test]
fn a_limited_powershell_or_a_missing_script_goes_on_as_a_classic_terminal() {
    both(|edition| {
        let limited = "$ExecutionContext.SessionState.LanguageMode = 'ConstrainedLanguage'";
        let mut missing = Start::new(edition);
        missing.scripts = Some(PathBuf::from(r"C:\no such folder"));
        for start in [Start::before(edition, limited), missing] {
            let pane = start.launch();
            pane.wait("a classic terminal", |terminal| terminal.phase().is_none());
            pane.wait("the usual prompt", |terminal| {
                (0..terminal.size().rows).any(|row| terminal.row_text(row).starts_with("PS "))
            });
            pane.press(b"'cla' + 'ssic'\r");
            pane.wait("the answer", |terminal| {
                (0..terminal.size().rows).any(|row| terminal.row_text(row).trim() == "classic")
            });
        }
    });
}

#[test]
fn a_prompt_replaced_later_leaves_at_most_one_command_without_its_code() {
    both(|edition| {
        let pane = Start::new(edition).open();
        let codes = [
            "function prompt { 'mine> ' }",
            "cmd /c exit 3",
            "'hi'",
            "cmd /c exit 4",
        ]
        .map(|text| exit_of(&pane, text));
        assert_eq!(codes[1..], [Some(3), Some(0), Some(4)]);
    });
}

#[test]
fn prompts_that_print_and_run_programs_stay_out_of_the_blocks() {
    let two_lines = "function prompt { Write-Host 'C:\\work' -ForegroundColor Cyan; Write-Host 'main' -ForegroundColor Green -NoNewline; ' > ' }";
    let right = "function prompt { $p = $Host.UI.RawUI.CursorPosition; $Host.UI.RawUI.CursorPosition = New-Object System.Management.Automation.Host.Coordinates 80, $p.Y; [Console]::Write('12:00'); $Host.UI.RawUI.CursorPosition = $p; [Console]::Write('noise'); '> ' }";
    let slow = "function prompt { [Console]::Write(\"$([char]27)]133;A$([char]7)\"); git --version; cmd /c 'echo from the prompt & exit 9'; Start-Sleep -Milliseconds 200; [Console]::Write(\"$([char]27)]133;B$([char]7)\"); '$ ' }";
    both(|edition| {
        for before in [two_lines, right, slow] {
            let pane = Start::before(edition, before).open();
            pane.gives("'one'", &["one"], 0);
            pane.gives("cmd /c exit 2", &[], 2);
            pane.gives("$LASTEXITCODE", &["2"], 0);
            pane.gives("Get-Item nofile -ErrorAction Ignore", &[], 1);
            assert_eq!(pane.count(), 4, "{edition:?} {}", pane.shown());
        }
    });
}

#[test]
fn strict_mode_and_stop_in_the_profile_change_nothing() {
    both(|edition| {
        let before = "Set-StrictMode -Version Latest; $ErrorActionPreference = 'Stop'";
        let pane = Start::before(edition, before).open();
        pane.gives("cmd /c exit 2", &[], 2);
        assert_eq!(exit_of(&pane, "Get-Item nofile"), Some(1));
        pane.gives("'fine'", &["fine"], 0);
    });
}

#[test]
fn a_folder_named_like_a_pattern_is_where_the_shell_starts() {
    both(|edition| {
        let folder =
            std::env::temp_dir().join(format!("[x] `d` {edition:?} {}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let full = folder.canonicalize().unwrap();
        let mut start = Start::new(edition);
        start.folder.clone_from(&folder);
        let pane = start.open();
        let reported = PathBuf::from(pane.terminal.lock().cwd());
        assert_eq!(reported.canonicalize().unwrap(), full, "{edition:?}");
        let own = PathBuf::from(pane.answer("$PWD.ProviderPath"));
        assert_eq!(own.canonicalize().unwrap(), full, "{edition:?}");
        drop(pane);
        let _ = std::fs::remove_dir_all(&folder);
    });
}

#[test]
fn a_python_environment_goes_on_and_off() {
    let python = Command::new("python").arg("--version").output();
    if !python.is_ok_and(|output| output.status.success()) {
        println!("not run, Python is missing");
        return;
    }
    both(|edition| {
        let folder =
            std::env::temp_dir().join(format!("rustle-venv-{edition:?}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let made = Command::new("python")
            .args(["-m", "venv", "--without-pip", "env"])
            .current_dir(&folder)
            .status()
            .unwrap();
        assert!(made.success());
        let mut start = Start::new(edition);
        start.folder.clone_from(&folder);
        let pane = start.open();
        let mut without = 0;
        for (text, code) in [
            (r". .\env\Scripts\Activate.ps1", 0),
            ("cmd /c exit 3", 3),
            ("Get-Item nofile", 1),
            ("deactivate", 0),
            ("cmd /c exit 4", 4),
            (r". .\env\Scripts\Activate.ps1", 0),
            ("cmd /c exit 5", 5),
            ("deactivate", 0),
            ("'done'", 0),
        ] {
            match exit_of(&pane, text) {
                None => without += 1,
                found => assert_eq!(found, Some(code), "{text}"),
            }
        }
        assert!(without <= 2, "{without} without a status");
        drop(pane);
        let _ = std::fs::remove_dir_all(&folder);
    });
}

#[test]
fn cls_clears_the_blocks_and_both_screens() {
    both(|edition| {
        let pane = Start::new(edition).open();
        for text in ["cls", "clear", "Clear-Host"] {
            pane.run("'before'");
            pane.submit(text);
            pane.wait("an empty pane", |terminal| {
                terminal.editing() && terminal.blocks().is_empty()
            });
            assert!(pane.screen().iter().all(String::is_empty));
            pane.gives("[Console]::CursorTop", &["0"], 0);
        }
    });
}

#[test]
fn a_command_that_clears_and_goes_on_keeps_what_it_printed_since() {
    both(|edition| {
        let mut start = Start::new(edition);
        let env = [("PSExecutionPolicyPreference", "RemoteSigned")];
        start.env = &env;
        let pane = start.open();
        let script = pane.scratch.join("build.ps1");
        let lines = "Clear-Host\r\n'building'\r\n'FAILED: 3 errors'\r\nexit 3\r\n";
        std::fs::write(&script, lines).unwrap();
        let run_script = format!("& {}", quoted(&script));
        for (text, lines, code) in [
            ("'a'; cls; 'b'; [Console]::CursorTop", &["b", "1"][..], 0),
            (&run_script, &["building", "FAILED: 3 errors"], 3),
            ("1..200; cls; cmd /c exit 4", &[], 4),
            ("cls; Get-Item nofile -ErrorAction Ignore", &[], 1),
        ] {
            pane.run("'before'");
            pane.submit(text);
            pane.wait("the only block", |terminal| {
                let last = terminal.blocks().last();
                terminal.editing() && last.is_some_and(|block| block.info.command == text)
            });
            assert_eq!(pane.count(), 1, "{text} {}", pane.shown());
            let block = pane.terminal.lock().blocks()[0].clone();
            assert_eq!(texts(&block), lines, "{edition:?} {text}");
            assert_eq!(block.info.exit, Some(code), "{edition:?} {text}");
        }
    });
}

#[test]
fn text_of_another_program_before_a_command_starts_is_kept() {
    both(|edition| {
        let pane = Start::new(edition).open();
        pane.run("$job = Start-Process cmd -ArgumentList '/c ping -n 3 127.0.0.1 >nul & echo JOB FAILED' -NoNewWindow -PassThru");
        let before = pane.count();
        pane.prepare("'next'");
        pane.wait("the other program's text", |terminal| {
            terminal
                .live_lines()
                .iter()
                .any(|line| line == "JOB FAILED")
        });
        pane.take();
        pane.wait("both blocks", |terminal| {
            terminal.editing() && terminal.blocks().len() == before + 2
        });
        let blocks = pane.terminal.lock().blocks()[before..].to_vec();
        assert_eq!(blocks[0].info.kind, BlockKind::Background);
        assert_eq!(texts(&blocks[0]), ["JOB FAILED"], "{edition:?}");
        assert_eq!(texts(&blocks[1]), ["next"], "{edition:?}");
    });
}

#[test]
fn a_start_that_refuses_the_script_keeps_all_it_printed() {
    let before = "1..60 | ForEach-Object { \"loading $_\" }; Start-Sleep 2; $ExecutionContext.SessionState.LanguageMode = 'ConstrainedLanguage'";
    both(|edition| {
        let pane = Start::before(edition, before).launch();
        pane.wait("the text of the start", |terminal| {
            terminal
                .live_lines()
                .iter()
                .any(|line| line == "loading 60")
        });
        pane.resize((100, 45));
        pane.wait("the usual prompt", |terminal| {
            let last = terminal.live_lines();
            terminal.phase().is_none() && last.last().is_some_and(|line| line.starts_with("PS "))
        });
        let shown = pane.terminal.lock().live_lines();
        let wanted: Vec<String> = (1..=60).map(|number| format!("loading {number}")).collect();
        assert_eq!(shown[..60], wanted, "{edition:?}");
    });
}

#[test]
fn the_host_shows_the_same_rows_as_rustle_while_a_command_runs() {
    both(|edition| {
        let pane = Start::new(edition).open();
        for round in 0..5 {
            let file = pane.scratch.join(format!("host-{round}"));
            let text = format!(
                "1..{}; cmd /c echo native; git --version; $ui = $Host.UI.RawUI; $size = $ui.WindowSize; $top = $ui.WindowPosition; $area = New-Object System.Management.Automation.Host.Rectangle $top.X, $top.Y, ($top.X + $size.Width - 1), ($top.Y + $size.Height - 1); $cells = $ui.GetBufferContents($area); $rows = for ($y = 0; $y -lt $size.Height; $y++) {{ $row = ''; for ($x = 0; $x -lt $size.Width; $x++) {{ $row += $cells[$y, $x].Character }}; $row.TrimEnd() }}; [IO.File]::WriteAllLines({}, [string[]]($rows + \"cursor $($ui.CursorPosition.Y - $top.Y)\")); [void][Console]::ReadKey($true)",
                5 + round * 20,
                quoted(&file)
            );
            let before = pane.count();
            pane.submit(&text);
            let deadline = Instant::now() + LIMIT;
            let mut host = Vec::new();
            while host.len() != 31 {
                assert!(Instant::now() < deadline, "{}", pane.shown());
                thread::sleep(Duration::from_millis(50));
                host = std::fs::read_to_string(&file)
                    .map(|text| text.lines().map(str::to_string).collect())
                    .unwrap_or_default();
            }
            let cursor = host.pop().unwrap();
            assert_eq!(pane.screen(), host, "{edition:?}");
            let own = pane.terminal.lock().cursor_position().row;
            assert_eq!(cursor, format!("cursor {own}"));
            pane.press(b"x");
            pane.finish(before);
        }
    });
}

#[test]
fn resizes_while_a_command_prints_lose_and_repeat_no_line() {
    both(|edition| {
        let pane = Start::new(edition).open();
        let before = pane.count();
        pane.submit("1..400 | ForEach-Object { \"line $_\"; Start-Sleep -Milliseconds 5 }");
        pane.running();
        for size in [
            (100, 45),
            (100, 12),
            (140, 24),
            (60, 24),
            (100, 30),
            (90, 50),
            (100, 30),
        ] {
            thread::sleep(Duration::from_millis(200));
            pane.resize(size);
        }
        let blocks = pane.finish(before);
        let wanted: Vec<String> = (1..=400).map(|number| format!("line {number}")).collect();
        assert_eq!(texts(&blocks[0]), wanted, "{edition:?}");
        pane.gives("'after'", &["after"], 0);
    });
}

#[test]
fn random_sizes_lose_repeat_and_mix_no_line_of_any_length() {
    both(|edition| {
        let pane = Start::new(edition).open();
        let mut random = Random::new(edition as u64 + 1);
        let long = |line: usize| format!("line {line} {}", "- ".repeat(line * 7 % 60));
        for round in 0..rounds() {
            let before = pane.count();
            pane.submit("1..300 | ForEach-Object { \"line $_ $('- ' * ($_ * 7 % 60))\"; Start-Sleep -Milliseconds 2 }");
            pane.running();
            for _ in 0..SIZES {
                thread::sleep(Duration::from_millis(random.below(50)));
                pane.resize((random.between(20..=160), random.between(4..=50)));
            }
            let blocks = pane.finish(before);
            let wanted: Vec<String> = (1..=300)
                .map(|line| long(line).trim_end().to_string())
                .collect();
            let shown: Vec<&str> = texts(&blocks[0]).into_iter().map(str::trim_end).collect();
            assert_eq!(shown, wanted, "{edition:?} {round}");
            assert_eq!(blocks.len(), 1, "{edition:?} {round}");
            pane.resize((random.between(20..=160), random.between(4..=50)));
            pane.gives("'after'", &["after"], 0);
        }
    });
}

#[test]
fn a_list_below_the_cursor_stays_whole_at_random_sizes() {
    both(|edition| {
        let pane = Start::new(edition).open();
        let mut random = Random::new(edition as u64 + 1);
        let mut wanted: Vec<String> = (1..=30)
            .map(|line| format!("line {line} {}end", "- ".repeat(line * 7 % 60)))
            .collect();
        wanted.push("done".to_string());
        for round in 0..rounds() {
            let before = pane.count();
            pane.submit(&format!(
                "1..30 | ForEach-Object {{ \"line $_ $('- ' * ($_ * 7 % 60))end\" }}; $e = [char]27; [Console]::Write(\"$e[{}A$e[?1000h\"); [void][Console]::ReadKey($true); [Console]::WriteLine(\"$e[99B\"); 'done'",
                random.between(1..=40)
            ));
            pane.wait("the cursor above the list", |terminal| {
                terminal.modes().mouse.click
            });
            for _ in 0..random.between(1..=8) {
                pane.resize((random.between(20..=160), random.between(4..=50)));
                thread::sleep(Duration::from_millis(random.below(50)));
            }
            pane.press(b"x");
            let blocks = pane.finish(before);
            let shown: Vec<&str> = texts(&blocks[0])
                .into_iter()
                .map(str::trim_end)
                .filter(|line| !line.is_empty())
                .collect();
            assert_eq!(shown, wanted, "{edition:?} {round}");
        }
    });
}

#[test]
fn a_full_screen_program_leaves_only_what_it_printed_before() {
    both(|edition| {
        let pane = Start::new(edition).open();
        let before = pane.count();
        pane.submit("1..60; $e = [char]27; [Console]::Write(\"$e[?1049h$e[?1000h$e[?25l$e[2Jinside\"); [void][Console]::ReadKey($true)");
        pane.wait("the full screen", |terminal| terminal.modes().alt_screen);
        pane.resize((120, 50));
        thread::sleep(Duration::from_millis(300));
        pane.press(b"x");
        let blocks = pane.finish(before);
        let wanted: Vec<String> = (1..=60).map(|number| number.to_string()).collect();
        assert_eq!(texts(&blocks[0]), wanted);
        let modes = pane.terminal.lock().modes();
        assert!(!modes.alt_screen && !modes.mouse.any());
        pane.gives("'after'", &["after"], 0);
    });
}

#[test]
fn inside_another_powershell_process_keys_go_to_it_until_it_ends() {
    both(|edition| {
        let pane = Start::new(edition).open();
        let program = quoted(&edition.program());
        pane.run(&format!(
            "$other = Start-Process {program} -ArgumentList '-NoLogo', '-NoProfile', '-Command', 'Start-Sleep 90' -WindowStyle Hidden -PassThru; Start-Sleep 5"
        ));
        let before = pane.count();
        pane.submit("Enter-PSHostProcess -Id $other.Id");
        pane.running();
        pane.wait("the other process' prompt", |terminal| {
            terminal
                .live_lines()
                .iter()
                .any(|line| line.contains("PS "))
        });
        for (text, answer) in [("'in' + 'side'\r", "inside"), ("'tw' + 'ice'\r", "twice")] {
            pane.press(text.as_bytes());
            pane.wait("the answer", |terminal| {
                terminal.live_lines().iter().any(|line| line == answer)
            });
        }
        assert_eq!(pane.terminal.lock().phase(), Some(Phase::Running));
        pane.press(b"exit\r");
        let blocks = pane.finish(before);
        assert_eq!(
            blocks.len(),
            1,
            "{:?}",
            blocks.iter().map(describe).collect::<Vec<_>>()
        );
        pane.gives("'back'", &["back"], 0);
        pane.run("Stop-Process $other -Force");
    });
}

#[test]
fn the_names_a_prompt_reports_are_those_the_shell_knows() {
    both(|edition| {
        let pane = Start::before(edition, "function hello { 'hi' }; Set-Alias hey hello").open();
        let first = names(&pane);
        assert!(first.functions.contains(&"hello".to_string()));
        assert!(
            first
                .aliases
                .contains(&("hey".to_string(), "hello".to_string()))
        );
        assert!(first.endings.to_uppercase().contains(".EXE"));
        assert!(first.version.starts_with(if edition == Edition::Seven {
            "7."
        } else {
            "5.1"
        }));
        assert!(first.history_file.ends_with("history.txt"));
        assert!(
            !first
                .functions
                .iter()
                .any(|name| name.starts_with("__Rustle"))
        );
        pane.run("'same names'");
        pane.run("$env:Path += ';C:\\new folder'");
        assert!(names(&pane).path.ends_with(r";C:\new folder"));
    });
}

#[test]
fn a_hidden_powershell_lists_the_commands_of_its_modules() {
    both(|edition| {
        let begun = Instant::now();
        let output = Command::new(edition.program())
            .args(list_commands())
            .env_remove("PSModulePath")
            .output()
            .unwrap();
        let metadata = ShellMetadata::parse(&output.stdout);
        println!(
            "{edition:?}: {} names in {:?}",
            metadata.builtins.len(),
            begun.elapsed()
        );
        for name in ["Get-ChildItem", "Get-NetAdapter", "Expand-Archive"] {
            assert!(
                metadata.builtins.contains(&name.to_string()),
                "{edition:?} {name}"
            );
        }
    });
}

#[test]
fn many_programs_run_without_an_error_of_the_console() {
    both(|edition| {
        let pane = Start::new(edition).open();
        for number in 0..60 {
            let text = ["git --version", "cmd /c ver", "cmd /c echo native"][number % 3];
            let blocks = pane.run(text);
            assert_eq!(blocks.len(), 1);
            assert_eq!(blocks[0].info.exit, Some(0), "{}", describe(&blocks[0]));
            let shown = texts(&blocks[0]).join(" ");
            assert!(!shown.contains(">>") && !shown.is_empty(), "{shown}");
        }
        pane.gives("$Error.Count", &["0"], 0);
    });
}

#[test]
fn a_real_profile_file_keeps_its_prompt_and_keys() {
    if std::env::var_os("GITHUB_ACTIONS").is_none() {
        println!("not run, only on a machine that is thrown away");
        return;
    }
    both(|edition| {
        let path = PathBuf::from(
            Start::new(edition)
                .open()
                .answer("$PROFILE")
                .replace('\n', ""),
        );
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "function prompt { 'mine> ' }\nSet-PSReadLineOption -EditMode Emacs\n'from the profile'\n",
        )
        .unwrap();
        let mut start = Start::new(edition);
        start.profile = true;
        let env = [("PSExecutionPolicyPreference", "RemoteSigned")];
        start.env = &env;
        let pane = start.open();
        assert_eq!(
            texts(&pane.terminal.lock().blocks()[0]),
            ["from the profile"]
        );
        pane.gives("cmd /c exit 3", &[], 3);
        assert_eq!(pane.count(), 2);
        let again = pane.run(". $PROFILE");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(again.len(), 1, "{edition:?} {}", pane.shown());
        assert_eq!(texts(&again[0])[0], "from the profile", "{edition:?}");
        pane.gives("cmd /c exit 4", &[], 4);
        pane.gives("'fine'", &["fine"], 0);
        assert_eq!(pane.count(), 5);
    });
}
