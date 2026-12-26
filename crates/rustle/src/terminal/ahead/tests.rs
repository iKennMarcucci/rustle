#[path = "../../../../rustle-pty/tests/support/console_host.rs"]
mod console_host;
mod early_tests;
mod order_tests;
mod rig;
#[cfg(unix)]
mod unix_tests;
#[cfg(windows)]
mod windows_tests;

use std::fs;
use std::path::Path;
use std::thread;
use std::time::Duration;

use rustle_core::platform::Platform;
use rustle_shell::ShellKind;
use rustle_term::{Phase, Terminal};

use super::*;
use crate::platform::PLATFORM;
use rig::{Ran, Rig, Start, say, shells, wait_for, wait_for_gate};

const SLOW: Duration = Duration::from_secs(40);
const BEAT: Duration = Duration::from_millis(30);
const SOON: Duration = Duration::from_secs(4);
const SESSIONS: usize = 40;
const LINES: usize = 4;
const SECRET: &str = "hunter2";
const AT_ONCE: usize = 2;
const INTERRUPTS: usize = 8;

fn everywhere(check: impl Fn(Start) + Sync) {
    for pair in shells().chunks(AT_ONCE) {
        thread::scope(|scope| {
            for &start in pair {
                let check = &check;
                scope.spawn(move || check(start));
            }
        });
    }
}

fn waiting(start: Start, prints: bool) -> Rig {
    let kind = start.kind();
    let mut rig = Rig::launch(start, |folder| {
        let gate = wait_for_gate(kind, folder);
        if prints {
            format!("{}; {gate}", say(kind, "loading"))
        } else {
            gate
        }
    });
    if prints {
        rig.until("the profile's text", |rig| {
            rig.terminal().live_lines() == ["loading"]
        });
    }
    rig
}

fn open(start: Start, profile: &str) -> Rig {
    let mut rig = Rig::launch(start, |_| profile.to_string());
    rig.until("the first prompt", |rig| rig.terminal().editing());
    rig
}

fn busy(rig: &mut Rig) -> String {
    rig.close_gate();
    let text = wait_for_gate(rig.kind(), rig.folder());
    rig.enter_line(&text);
    rig.until("a busy shell", |rig| rig.runs(&text));
    text
}

fn type_across(rig: &mut Rig, line: &str, at: usize, pace: usize) {
    let keys: Vec<String> = line.chars().chain(['\r']).map(String::from).collect();
    for index in 0..=keys.len() {
        if index == at {
            thread::sleep(BEAT);
            rig.open_gate();
            match pace % 4 {
                0 => {}
                1 => rig.until("the prompt", |rig| {
                    rig.terminal().editing() || at == keys.len()
                }),
                2 => rig.see("the prompt", Terminal::editing),
                more => thread::sleep(Duration::from_millis(more as u64)),
            }
        }
        if let Some(key) = keys.get(index) {
            rig.press(key);
        }
    }
}

fn question(start: Start, hidden: bool) -> String {
    let text = match (start.kind(), hidden) {
        (ShellKind::PowerShell, false) => "$x = Read-Host; \"<$x>\"",
        (ShellKind::PowerShell, true) => "$x = Read-Host -AsSecureString; \"<$($x.Length)>\"",
        (_, false) => "read x; echo \"<$x>\"",
        (_, true) => "read -s x; echo \"<${#x}>\"",
    };
    text.to_string()
}

fn asked(rig: &mut Rig, question: &str) {
    rig.until("the question", |rig| rig.runs(question));
    thread::sleep(BEAT * 10);
    rig.until("the hidden question", |rig| {
        rig.hides_input() == (PLATFORM == Platform::MacOs)
    });
}

fn given_up_question(start: Start) -> String {
    match start.kind() {
        ShellKind::PowerShell => format!(
            "$p = Start-Process '{}' -NoNewWindow -PassThru -ArgumentList '-NoProfile','-Command','Read-Host -AsSecureString'; Start-Sleep 6; Stop-Process $p; $p.WaitForExit(); Write-Host 'gave up'",
            start.program().display()
        ),
        _ => "read -s -t 1 x; echo 'gave up'".to_string(),
    }
}

fn profiles(start: Start) -> [&'static str; 2] {
    match start {
        Start::Zsh => [
            "bindkey -v; PS1='%~ > '; RPS1=right; KEYTIMEOUT=1",
            "bindkey '^[[23;8~' kill-word; bindkey -s '^[[5999~x' y; precmd() { echo; }; PS1=$'a\\nb '",
        ],
        Start::Bash | Start::PlainBash => [
            "set -o vi; PS1='\\w > '",
            "bind '\"\\e[23;8~\": \"garbage\"'; PROMPT_COMMAND='true; false'; PS1='a\\nb '",
        ],
        Start::PowerShell | Start::WindowsPowerShell => [
            "Set-PSReadLineOption -EditMode Vi; function prompt { \"here`n> \" }",
            "Set-PSReadLineKeyHandler -Chord 'Ctrl+Alt+Shift+F11' -Function KillWord; function prompt { Start-Sleep -Milliseconds 20; '> ' }",
        ],
    }
}

fn ran(command: &str, output: &[&str]) -> Ran {
    (
        command.to_string(),
        output.iter().map(|line| line.to_string()).collect(),
    )
}

fn mentions(folder: &Path, text: &str) -> bool {
    fs::read_dir(folder).unwrap().flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            return mentions(&path, text);
        }
        fs::read(&path).is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(text))
    })
}

fn assert_unseen(rig: &mut Rig, secret: &str) {
    let blocks = rig.blocks();
    let shown = |(command, lines): &Ran| {
        command.contains(secret) || lines.iter().any(|line| line.contains(secret))
    };
    assert!(!blocks.iter().any(shown), "{blocks:?}");
    assert!(!rig.command.buffer().text().contains(secret));
    assert!(!rig.terminal().live_lines().concat().contains(secret));
    let history = rig.history();
    assert!(!history.concat().contains(secret), "{history:?}");
    assert!(!mentions(rig.folder(), secret));
}

fn color_question(start: Start) -> &'static str {
    match start.kind() {
        ShellKind::PowerShell => "[Console]::Write(\"$([char]27)]11;?$([char]7)\")",
        _ => "printf '\\033]11;?\\007'",
    }
}

fn screen_taker(start: Start, on: &Path, off: &Path) -> String {
    let kind = start.kind();
    let (on, off) = (wait_for(kind, on), wait_for(kind, off));
    match kind {
        ShellKind::PowerShell => {
            let say = |code| format!("[Console]::Write([char]27 + \"[?1049{code}\")");
            let shown = off.replace("{ ", &format!("{{ {}; ", say('h')));
            let script = format!("{on}; {shown}; {}", say('l')).replace('\'', "''");
            format!("$null = [powershell]::Create().AddScript('{script}').BeginInvoke()")
        }
        _ => format!("({{ {on}; printf '\\033[?1049h'; {off}; printf '\\033[?1049l'; }} &)"),
    }
}

fn slow_prompt(start: Start, busy: &Path) -> String {
    let busy = busy.display();
    let wait = format!("while [ -e '{busy}' ]; do sleep 0.01; done");
    match start.kind() {
        ShellKind::PowerShell => format!(
            "function prompt {{ while (Test-Path '{busy}') {{ Start-Sleep -Milliseconds 5 }}; '> ' }}"
        ),
        ShellKind::Zsh => format!("slow() {{ {wait}; }}; precmd_functions+=(slow)"),
        _ => format!("PROMPT_COMMAND=\"{wait}\""),
    }
}

fn titled(rig: &Rig) -> Vec<Ran> {
    let mut blocks = rig.blocks();
    blocks.retain(|(command, _)| !command.is_empty());
    blocks
}

fn commands(blocks: &[Ran]) -> usize {
    blocks
        .iter()
        .filter(|(command, _)| !command.is_empty())
        .count()
}

fn holds_an_echo(shown: &str, output: &str, typed: &str) -> bool {
    let [shown, output, typed] =
        [shown, output, typed].map(|text| text.split_whitespace().collect::<String>());
    shown.match_indices(&output).any(|(at, _)| {
        let echo = [&shown[..at], &shown[at + output.len()..]].concat();
        typed.contains(&echo)
    })
}

fn without_warning(lines: &[String]) -> String {
    lines
        .iter()
        .filter_map(|line| line.split("bash: child setpgid (").next())
        .collect()
}

fn assert_blocks(rig: &mut Rig, expected: &[Ran], what: &str) {
    finished(rig, commands(expected));
    let blocks = rig.blocks();
    let typed: String = expected
        .iter()
        .map(|(command, _)| command.as_str())
        .collect();
    let fits = |(right, block): (&Ran, &Ran)| {
        let echoed = PLATFORM == Platform::MacOs
            && holds_an_echo(&without_warning(&block.1), &right.1.concat(), &typed);
        right.0 == block.0 && (right.1 == block.1 || echoed)
    };
    assert!(
        blocks.len() == expected.len() && expected.iter().zip(&blocks).all(fits),
        "{what}: {blocks:#?} instead of {expected:#?}, left {:?}, {:?}",
        rig.command.buffer().text(),
        rig.terminal().live_lines()
    );
}

fn finished(rig: &mut Rig, count: usize) {
    rig.settle(SLOW, |rig| {
        rig.terminal().editing() && commands(&rig.blocks()) >= count
    });
}

#[test]
fn only_what_was_typed_counts_as_its_echo() {
    let typed = "echo oneecho twoecho four";
    assert!(holds_an_echo("oneecho two", "one", typed));
    assert!(holds_an_echo("echo twoecho foneour", "one", typed));
    assert!(holds_an_echo("echo two", "", typed));
    assert!(!holds_an_echo("echo two", "one", typed));
    assert!(!holds_an_echo("oneecho six", "one", typed));
    assert!(!holds_an_echo("one%echo two", "one", typed));
}

#[test]
fn lines_typed_across_the_prompt_run_once_whole_and_in_order() {
    everywhere(|start| {
        let mut turn = 0;
        for session in 0..SESSIONS {
            let prints = session % 2 == 1;
            let mut rig = waiting(start, prints);
            let mut expected = Vec::new();
            if prints {
                expected.push(ran("", &["loading"]));
            }
            for number in 0..=LINES {
                if number > 0 {
                    expected.push(ran(&busy(&mut rig), &[]));
                }
                let output = format!("ñ {session}.{number} 😀");
                let line = format!("echo '{output}'");
                expected.push(ran(&line, &[&output]));
                let (at, pace) = (turn % (line.chars().count() + 2), turn / 3);
                type_across(&mut rig, &line, at, pace);
                assert_blocks(
                    &mut rig,
                    &expected,
                    &format!("{start:?} at {at}, pace {pace}"),
                );
                assert_eq!(rig.command.buffer().text(), "");
                turn += 1;
            }
        }
        println!("{start:?}: {turn} lines typed across a prompt");
    });
}

#[test]
fn whole_lines_finished_before_the_prompt_run_in_order() {
    everywhere(|start| {
        for prints in [false, true] {
            let mut rig = waiting(start, prints);
            let mut expected = Vec::new();
            if prints {
                expected.push(ran("", &["loading"]));
            }
            for round in 0..3 {
                if round > 0 {
                    expected.push(ran(&busy(&mut rig), &[]));
                }
                for name in ["one", "two", "three"] {
                    rig.enter_line(&format!("echo {name}"));
                    expected.push(ran(&format!("echo {name}"), &[name]));
                }
                type_across(&mut rig, "echo four", 5, round);
                expected.push(ran("echo four", &["four"]));
                assert_blocks(&mut rig, &expected, &format!("{start:?} round {round}"));
            }
        }
    });
}

#[test]
fn lines_typed_while_the_profile_prints_half_a_line_run_in_order() {
    everywhere(|start| {
        let kind = start.kind();
        let mut rig = Rig::launch(start, |folder| {
            let half = match kind {
                ShellKind::PowerShell => "Write-Host 'loading ' -NoNewline",
                _ => "printf 'loading '",
            };
            let last = wait_for(kind, &folder.join("last"));
            format!("{}; {half}; {last}", wait_for_gate(kind, folder))
        });
        rig.enter_line("echo one");
        rig.enter_line("echo two");
        rig.open_gate();
        rig.until("half a line", |rig| {
            rig.terminal().live_lines() == ["loading"]
        });
        rig.enter_line("echo three");
        rig.enter_line("echo four");
        fs::write(rig.folder().join("last"), "").unwrap();
        finished(&mut rig, 4);
        let expected =
            ["one", "two", "three", "four"].map(|name| ran(&format!("echo {name}"), &[name]));
        assert_eq!(titled(&rig), expected, "{start:?}");
    });
}

#[test]
fn lines_typed_while_a_profile_takes_too_long_run_in_order() {
    everywhere(|start| {
        let mut rig = waiting(start, false);
        rig.enter_line("echo one");
        rig.enter_line("echo two");
        let wait = rig.command.startup_grace() + BEAT;
        rig.settle(wait, |_| false);
        rig.enter_line("echo three");
        rig.open_gate();
        finished(&mut rig, 3);
        let expected = ["one", "two", "three"].map(|name| ran(&format!("echo {name}"), &[name]));
        assert_eq!(titled(&rig), expected, "{start:?}");
    });
}

#[test]
fn a_line_typed_while_the_prompt_is_late_stays_whole() {
    everywhere(|start| {
        let mut rig = Rig::launch(start, |folder| slow_prompt(start, &folder.join("slow")));
        rig.until("the first prompt", |rig| rig.terminal().editing());
        busy(&mut rig);
        rig.press("ec");
        let slow = rig.folder().join("slow");
        fs::write(&slow, "").unwrap();
        rig.open_gate();
        rig.until("the end of the command", |rig| {
            rig.terminal().phase() == Some(Phase::Idle)
        });
        rig.press("ho ");
        let wait = rig.command.grace() + BEAT;
        rig.settle(wait, |_| false);
        rig.press("h");
        fs::remove_file(slow).unwrap();
        rig.press("i\r");
        finished(&mut rig, 2);
        assert_eq!(titled(&rig)[1], ran("echo hi", &["hi"]), "{start:?}");
    });
}

#[test]
fn what_rustle_wrote_to_a_program_is_not_typed() {
    everywhere(|start| {
        let mut rig = open(start, "");
        let question = color_question(start);
        rig.enter_line(question);
        finished(&mut rig, 1);
        assert_eq!(rig.command.buffer().text(), "", "{start:?}");
        rig.enter_line("echo hi");
        finished(&mut rig, 2);
        assert_eq!(titled(&rig)[1], ran("echo hi", &["hi"]));
        rig.close_gate();
        let asking = format!("{question}; {}", wait_for_gate(rig.kind(), rig.folder()));
        rig.enter_line(&asking);
        rig.until("a busy shell", |rig| rig.runs(&asking));
        thread::sleep(BEAT);
        rig.press("echo ");
        rig.turn_wheel(2);
        rig.press("on");
        rig.turn_wheel(-1);
        rig.open_gate();
        rig.until("the text", |rig| rig.terminal().editing());
        assert_eq!(rig.command.buffer().text(), "echo on", "{start:?}");
        rig.press("\r");
        finished(&mut rig, 4);
        assert_eq!(titled(&rig)[3], ran("echo on", &["on"]));
    });
}

#[test]
fn keys_pressed_while_a_background_job_shows_its_screen_leave_the_prompt_usable() {
    everywhere(|start| {
        let mut rig = open(start, "");
        let (on, off) = (rig.folder().join("on"), rig.folder().join("off"));
        rig.enter_line(&screen_taker(start, &on, &off));
        finished(&mut rig, 1);
        fs::write(on, "").unwrap();
        rig.until("the job's screen", |rig| rig.terminal().modes().alt_screen);
        rig.press("x");
        thread::sleep(BEAT);
        fs::write(off, "").unwrap();
        rig.until("the prompt", |rig| !rig.terminal().modes().alt_screen);
        rig.enter_line("echo hi");
        finished(&mut rig, 2);
        assert_eq!(titled(&rig)[1], ran("echo hi", &["hi"]), "{start:?}");
    });
}

#[test]
fn a_program_gets_what_was_typed_for_it_and_the_rest_comes_back() {
    everywhere(|start| {
        let mut rig = open(start, "");
        let question = question(start, false);
        busy(&mut rig);
        rig.enter_line(&question);
        rig.enter_line("for the program");
        rig.enter_line("echo after");
        rig.press("echo");
        rig.press(" left");
        rig.open_gate();
        rig.until("the text that is left", |rig| {
            rig.command.buffer().text() == "echo left"
        });
        let blocks = rig.blocks();
        assert_eq!(blocks.len(), 3, "{start:?} {blocks:#?}");
        assert_eq!(blocks[1].0, question);
        assert!(blocks[1].1.concat().contains("<for the program>"));
        assert_eq!(blocks[2], ran("echo after", &["after"]));
        rig.press("\r");
        finished(&mut rig, 4);
        assert_eq!(rig.blocks()[3], ran("echo left", &["left"]));
        assert!(!rig.history().concat().contains("for the program"));
    });
}

#[test]
fn a_program_whose_start_the_shell_does_not_tell_gets_its_keys_and_a_new_size() {
    everywhere(|start| {
        if start.kind() == ShellKind::PowerShell {
            return;
        }
        let mut rig = open(start, "");
        let asks = "printf 'Go on?\\n'; read x; echo \"<$x>\"";
        let subshell = format!("({asks})");
        for (number, line) in [&subshell, &subshell, "trap - DEBUG", asks, "true"]
            .into_iter()
            .enumerate()
        {
            rig.enter_line(line);
            if line.contains("read") {
                if number > 0 {
                    let shows = |rig: &Rig| {
                        let lines = rig.terminal().live_lines();
                        lines.iter().any(|line| line == "Go on?")
                    };
                    assert!(rig.settle(SOON, shows), "{start:?} {line}");
                    let begun = PLATFORM == Platform::Windows || start == Start::Zsh;
                    assert_eq!(rig.runs(line), begun, "{start:?} {line}");
                    rig.lay_out((90, 30 - number as u16));
                    let resized = rig.settle(SOON, Rig::has_its_size);
                    assert!(resized, "{start:?} {line}: a new size waits");
                }
                rig.enter_line("yes");
            }
            let done = rig.settle(SOON, |rig| {
                rig.terminal().editing() && commands(&rig.blocks()) > number
            });
            assert!(done, "{start:?} {line}: {:?}", rig.blocks());
            let (_, output) = &titled(&rig)[number];
            let answered = output.iter().any(|text| text == "<yes>");
            assert_eq!(answered, line.contains("read"), "{start:?} {output:?}");
        }
        assert_eq!(rig.command.buffer().text(), "", "{start:?}");
    });
}

#[test]
fn a_password_is_never_shown_or_kept() {
    everywhere(|start| {
        let mut rig = open(start, "");
        let question = question(start, true);
        rig.enter_line(&question);
        asked(&mut rig, &question);
        rig.enter_line(SECRET);
        rig.until("the end of the question", |rig| !rig.hides_input());
        rig.press("echo ");
        rig.press("next");
        rig.until("the text after the password", |rig| {
            rig.command.buffer().text() == "echo next"
        });
        assert!(rig.blocks()[0].1.concat().contains("<7>"));
        assert_unseen(&mut rig, SECRET);
        rig.command.buffer_mut().take();
        let gate = wait_for_gate(start.kind(), rig.folder());
        let given_up = format!("{}; {gate}", given_up_question(start));
        rig.enter_line(&given_up);
        asked(&mut rig, &given_up);
        rig.press(SECRET);
        rig.until("the end of the question", |rig| {
            let lines = rig.terminal().live_lines();
            lines.iter().any(|line| line.ends_with("gave up"))
        });
        rig.press("echo");
        rig.press(" next");
        rig.open_gate();
        rig.until("the text after the password", |rig| {
            rig.command.buffer().text() == "echo next"
        });
        assert_unseen(&mut rig, SECRET);
        rig.command.buffer_mut().take();
        let given_up = given_up_question(start);
        rig.enter_line(&given_up);
        asked(&mut rig, &given_up);
        rig.press(SECRET);
        finished(&mut rig, 3);
        assert_eq!(rig.command.buffer().text(), "");
        assert_unseen(&mut rig, SECRET);
    });
}

#[test]
fn without_blocks_a_line_typed_right_after_ctrl_c_arrives_whole() {
    let mut rig = Rig::launch(Start::PlainBash, |_| "PS1='> '".to_string());
    let at_a_prompt = |rig: &Rig, wanted: &str| {
        let lines = rig.terminal().live_lines();
        let last = lines.last().is_some_and(|line| line.trim_end() == ">");
        last && lines.iter().any(|line| line.trim_end() == wanted)
    };
    rig.until("the first prompt", |rig| at_a_prompt(rig, ">"));
    for round in 0..INTERRUPTS {
        rig.enter_line("sleep 600");
        rig.settle(BEAT * 10, |_| false);
        rig.press("\x03");
        rig.enter_line(&format!("echo after {round}"));
        rig.until("the line", |rig| {
            at_a_prompt(rig, &format!("after {round}"))
        });
        rig.press("half a line");
        rig.until("half a line", |rig| {
            let lines = rig.terminal().live_lines();
            lines.last().is_some_and(|line| line == "> half a line")
        });
        rig.press("\x03");
        rig.enter_line(&format!("echo then {round}"));
        rig.until("the line at the prompt", |rig| {
            at_a_prompt(rig, &format!("then {round}"))
        });
    }
}

#[test]
fn every_kind_of_text_and_the_keys_that_edit_it_survive() {
    let cases: [(&[&str], &str); 9] = [
        (&["echo á ñ ü", " 日本語"], "echo á ñ ü 日本語"),
        (&["echo 😀", "👩‍👧 e\u{301}"], "echo 😀👩‍👧 e\u{301}"),
        (&["echo ab~c", "\x7f", "~d"], "echo ab~~d"),
        (&["echo ñ", "\x7f", "n"], "echo n"),
        (&["cho ac", "\x1b[D", "b", "\x1b[H", "e"], "echo abc"),
        (
            &["echo c", "\x1bOD", "a b ", "\x1bOF", " d"],
            "echo a b c d",
        ),
        (&["cat ./only-h", "\t", "x"], "cat ./only-here x"),
        (&["echo x yz", "\x1b[1;5D", "\x1b[3~", "w"], "echo x wz"),
        (&["echo a", "\x1b\r", "echo b"], "echo a\necho b"),
    ];
    everywhere(|start| {
        let mut rig = open(start, "");
        fs::write(rig.folder().join("only-here"), "").unwrap();
        for (keys, text) in cases {
            busy(&mut rig);
            for key in keys {
                rig.press(key);
            }
            thread::sleep(BEAT);
            rig.open_gate();
            rig.until("the text", |rig| {
                rig.terminal().editing() && !rig.command.buffer().is_empty()
            });
            assert_eq!(rig.command.buffer().text(), text, "{start:?}");
            rig.command.buffer_mut().take();
        }
        rig.enter_line("echo again");
        rig.until("the output", |rig| {
            rig.blocks().last() == Some(&ran("echo again", &["again"]))
        });
        let count = rig.blocks().len();
        busy(&mut rig);
        rig.press("\x1b[A");
        rig.press("\x1b[A");
        rig.press("\r");
        rig.open_gate();
        finished(&mut rig, count + 2);
        assert_eq!(rig.blocks()[count + 1], ran("echo again", &["again"]));
    });
}

#[test]
fn vi_mode_a_changed_prompt_and_own_keys_work_as_before() {
    everywhere(|start| {
        for profile in profiles(start) {
            let mut rig = open(start, profile);
            for (round, at) in [0, 1, 5, 7, 8].into_iter().enumerate() {
                busy(&mut rig);
                type_across(&mut rig, "echo hi", at, round);
                finished(&mut rig, 2 * round + 2);
                let blocks = rig.blocks();
                assert_eq!(
                    blocks.len(),
                    2 * round + 2,
                    "{start:?} {profile}: {blocks:#?}"
                );
                assert_eq!(blocks[2 * round + 1], ran("echo hi", &["hi"]), "{profile}");
            }
        }
    });
}

#[test]
fn a_shell_that_gets_no_answer_goes_on_without_one() {
    everywhere(|start| {
        let mut rig = Rig::open(start, |_| String::new(), None);
        rig.until("the first prompt", |rig| rig.terminal().editing());
        for number in 1..=2 {
            rig.enter_line("echo hi");
            finished(&mut rig, number);
            assert_eq!(rig.blocks()[number - 1], ran("echo hi", &["hi"]));
        }
    });
}

fn assert_nothing_is_lost(start: Start, late: Duration) {
    let mut rig = Rig::open(start, |_| String::new(), Some(late));
    rig.until("the first prompt", |rig| rig.terminal().editing());
    busy(&mut rig);
    rig.enter_line("echo one");
    rig.press("echo two");
    rig.open_gate();
    rig.until("the text that is left", |rig| {
        rig.command.buffer().text() == "echo two"
    });
    rig.press("\r");
    finished(&mut rig, 3);
    let blocks = titled(&rig);
    assert_eq!(blocks[1], ran("echo one", &["one"]), "{start:?}");
    assert_eq!(blocks[2], ran("echo two", &["two"]), "{start:?}");
}

#[test]
fn nothing_typed_is_lost_when_rustle_answers_late() {
    everywhere(|start| assert_nothing_is_lost(start, Duration::from_millis(1_500)));
}

#[test]
fn keys_are_read_as_the_terminal_writes_them() {
    let mut keys: &[u8] =
        b"ls\t-l\r\x01\x15\x12\x1b[5~\x1b[<0;1;2M\x1bb\x1b\x7f\x1b[200~a\rb\x1b[201~\x1b[";
    let mut found = Vec::new();
    while let Some((typed, length)) = first_typed(keys) {
        found.push(typed);
        keys = &keys[length..];
    }
    let text = |text: &str| Typed::Text(text.to_string());
    assert_eq!(
        found,
        [
            text("ls"),
            Typed::Key(EditKey::Complete),
            text("-l"),
            Typed::Key(EditKey::Enter),
            Typed::Key(EditKey::Move(Motion::LineStart, false)),
            Typed::Key(EditKey::Clear),
            Typed::Key(EditKey::Ignore),
            Typed::Key(EditKey::Ignore),
            Typed::Key(EditKey::Ignore),
            Typed::Key(EditKey::Move(Motion::WordLeft, false)),
            Typed::Key(EditKey::Delete(Motion::WordLeft)),
            text("a\rb"),
            Typed::Key(EditKey::Ignore),
        ]
    );
}

#[test]
fn answers_to_programs_and_mouse_reports_are_no_keys() {
    let reports: [&[u8]; 9] = [
        b"\x1b]11;rgb:0a0a/0c0c/0f0f\x07",
        b"\x1b]4;1;rgb:ffff/0000/0000\x1b\\",
        b"\x1b[M !!",
        b"\x1b[M\x23\xc3\xb1~",
        b"\x1b[<64;3;4M",
        b"\x1b[5;1R",
        b"\x1b[?2026;2$y",
        b"\x1b[I",
        b"\x1b[M ",
    ];
    for report in reports {
        assert_eq!(
            first_typed(report),
            Some((Typed::Key(EditKey::Ignore), report.len())),
            "{}",
            report.escape_ascii()
        );
    }
    let cut = b"\x1b]echo\r\x07";
    assert_eq!(
        first_typed(cut),
        Some((Typed::Key(EditKey::Ignore), 1)),
        "an Escape before a line must not take the line with it"
    );
}
