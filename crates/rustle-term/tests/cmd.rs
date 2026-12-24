#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::{Duration, Instant};

use rustle_core::platform::Platform;
use rustle_core::shell::{CMD_EXIT_CODE_LINE, MarkerKind, encode_marker};
use rustle_term::{
    CmdEffects, Key, LiveExtent, Modifiers, MouseModes, NamedKey, Phase, ScreenOwner, Terminal,
    TerminalEvent,
};
use support::{grid, terminal};

const NONCE: &str = "0123456789abcdef0123456789abcdef";
const CLEAR: &str = "\x1b[H\x1b[J\x1b[3J";
const RESET: &str = "\x1b[?1049l\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1l\x1b[?66l\x1b[?25h\x1b[m\x1b[r";
const QUESTION: &str = "\x1b[6n";
const LONG_FOLDER: &str = "C:\\a folder with a name\\longer than the window";
const PLAIN: CmdEffects = CmdEffects {
    clears_blocks: false,
    keeps_code: false,
    types_ahead: false,
};

type Stored<'a> = (Option<&'a str>, Vec<&'a str>, Option<i32>);

fn mark(kind: MarkerKind, payload: &str) -> String {
    String::from_utf8(encode_marker(NONCE, kind, payload.as_bytes())).unwrap()
}

fn prompt_text(folder: &str) -> String {
    format!(
        "{}{folder}>{}",
        mark(MarkerKind::PromptStart, folder),
        mark(MarkerKind::PromptEnd, "")
    )
}

fn prompt(folder: &str) -> String {
    format!("{}{QUESTION}", prompt_text(folder))
}

fn loading(exit_codes: bool) -> Terminal {
    let mut term = terminal(40, 6).with_owner(ScreenOwner::Host);
    term.start_cmd_blocks(NONCE, exit_codes);
    term
}

fn started(exit_codes: bool) -> Terminal {
    let mut term = loading(exit_codes);
    let ready = mark(MarkerKind::Ready, "");
    term.feed(format!("{ready}{CLEAR}\r\n{}", prompt("C:\\a;b")).as_bytes());
    assert!(term.editing());
    let kinds: Vec<MarkerKind> = term.take_markers().iter().map(|mark| mark.kind).collect();
    assert_eq!(
        kinds,
        [
            MarkerKind::Ready,
            MarkerKind::PromptStart,
            MarkerKind::PromptEnd,
            MarkerKind::EditorReady
        ]
    );
    term
}

fn later(milliseconds: u64) -> Instant {
    Instant::now() + Duration::from_millis(milliseconds)
}

fn start_with(term: &mut Terminal, text: &str, effects: CmdEffects) {
    assert!(term.submit_to_cmd(text, effects));
    let start = mark(MarkerKind::CommandStart, "");
    term.feed(format!("%=RUSTLE_C%{text}\r\n{start}{RESET}{CLEAR}\r\n").as_bytes());
    assert_eq!(term.phase(), Some(Phase::Running));
}

fn start(term: &mut Terminal, text: &str) {
    start_with(term, text, PLAIN);
}

fn hidden_line(code: i32) -> String {
    let code = mark(MarkerKind::ExitCode, &code.to_string());
    format!("{CMD_EXIT_CODE_LINE}\r\n{code}{RESET}{CLEAR}\r\n\r\n")
}

fn answer(term: &mut Terminal, code: i32) {
    term.feed(hidden_line(code).as_bytes());
    assert!(!term.editing());
    term.feed(prompt("C:\\").as_bytes());
    assert!(term.editing());
}

fn stored(term: &Terminal) -> Vec<Stored<'_>> {
    term.blocks()
        .iter()
        .map(|block| {
            let command = block.info.command.as_str();
            (
                (!command.is_empty()).then_some(command),
                block.lines.iter().map(|line| line.text()).collect(),
                block.info.exit,
            )
        })
        .collect()
}

fn live(term: &Terminal) -> Vec<String> {
    let extent = term.live_extent();
    (0..extent.history + extent.used)
        .map(|index| term.live_text(index, 0..u16::MAX).0)
        .collect()
}

#[test]
fn a_block_ends_with_the_answer_of_the_hidden_line() {
    let mut term = started(true);
    assert_eq!(term.cwd(), "C:\\a;b");
    start(&mut term, "echo hi");
    term.feed(format!("hi\r\n\r\n{}", prompt("C:\\")).as_bytes());
    assert!(term.holds_keys());
    assert!(term.settles_at().unwrap() <= later(20));
    assert!(!term.settle(later(10)));
    assert!(term.settle(later(60)));
    assert!(term.holds_keys());
    assert!(!term.settle(later(60)));
    answer(&mut term, 5);
    assert!(!term.holds_keys());
    assert_eq!(term.settles_at(), None);
    assert_eq!(stored(&term), [(Some("echo hi"), vec!["hi"], Some(5))]);
    assert_eq!(term.blocks()[0].info.cwd, "C:\\a;b");
    assert_eq!(term.cwd(), "C:\\");
}

#[test]
fn a_prompt_longer_than_the_window_is_not_output() {
    let mut term = started(true);
    start(&mut term, "echo hi");
    term.feed(format!("hi\r\n\r\n{}", prompt(LONG_FOLDER)).as_bytes());
    assert!(term.settle(later(60)));
    answer(&mut term, 0);
    assert_eq!(stored(&term), [(Some("echo hi"), vec!["hi"], Some(0))]);
}

#[test]
fn the_hidden_line_after_a_prompt_as_wide_as_the_window_is_no_output() {
    for width in 38..=42 {
        let mut term = started(true);
        start(&mut term, "cmd /c exit 5");
        let folder = format!("C:\\{}", "f".repeat(width - 4));
        term.feed(format!("\r\n{}", prompt(&folder)).as_bytes());
        assert!(term.settle(later(60)));
        let (row, column) = if width > 40 {
            (4, width - 39)
        } else {
            (3, (width + 1).min(40))
        };
        term.feed(format!("\x1b[{row};{column}H").as_bytes());
        answer(&mut term, 5);
        assert_eq!(
            stored(&term),
            [(Some("cmd /c exit 5"), vec![], Some(5))],
            "{width}"
        );
    }
}

#[test]
fn a_new_size_has_to_wait_until_a_wrapped_prompt_is_settled() {
    for waits in [true, false] {
        let mut term = started(true);
        start(&mut term, "echo hi");
        term.feed(format!("hi\r\n\r\n{}", prompt(LONG_FOLDER)).as_bytes());
        let cursor = term.cursor_position();
        assert!(term.holds_keys());
        if !waits {
            term.resize(grid(80, 6));
        }
        term.feed(format!("\x1b[{};{}H", cursor.row + 1, cursor.column + 1).as_bytes());
        assert_eq!(term.settle(later(60)), waits);
    }
}

#[test]
fn an_echoed_line_of_a_batch_file_is_not_the_end() {
    let mut term = started(true);
    start(&mut term, "loud.bat");
    term.feed(prompt_text("C:\\").as_bytes());
    assert!(!term.settle(later(500)));
    term.feed(b"echo one\r\none\r\n");
    assert!(!term.holds_keys());
    assert!(!term.settle(later(5_000)));
    term.feed(format!("\r\n{}typed", prompt("C:\\")).as_bytes());
    assert!(!term.settle(later(5)));
    assert!(term.settle(later(60)));
    term.feed(b"\x1b[5D\x1b[K");
    answer(&mut term, 0);
    assert_eq!(
        stored(&term),
        [(Some("loud.bat"), vec!["C:\\>echo one", "one"], Some(0))]
    );
}

#[test]
fn a_prompt_without_the_cursor_question_needs_a_second_of_silence() {
    let mut term = started(true);
    start(&mut term, "odd");
    term.feed(format!("out\r\n\r\n{}", prompt_text("C:\\")).as_bytes());
    assert!(!term.settle(later(900)));
    assert!(term.settle(later(1_100)));
    answer(&mut term, 0);
    assert_eq!(stored(&term), [(Some("odd"), vec!["out"], Some(0))]);
}

#[test]
fn a_whole_line_typed_ahead_has_time_to_start() {
    let mut term = started(true);
    start(&mut term, "ping");
    term.keys_sent(b"python\r");
    term.feed(format!("\r\n{}", prompt("C:\\")).as_bytes());
    assert!(!term.settle(later(100)));
    term.feed(b"python\r\n>>> ");
    assert!(!term.settle(later(5_000)));
    term.feed(format!("\r\n{}", prompt("C:\\")).as_bytes());
    assert!(term.settle(later(1_000)));
}

#[test]
fn lines_sent_along_with_one_that_hides_the_markers_have_time_to_start() {
    let ahead = CmdEffects {
        types_ahead: true,
        ..PLAIN
    };
    let mut term = started(true);
    start_with(&mut term, "echo off\necho on\ndir", ahead);
    term.feed(format!("echo on\r\n\r\n{}", prompt("C:\\")).as_bytes());
    assert!(!term.settle(later(100)));
    term.feed(format!("dir\r\na.txt\r\n\r\n{}", prompt("C:\\")).as_bytes());
    assert!(term.settle(later(300)));
    answer(&mut term, 0);
    let lines = vec!["echo on", "", "C:\\>dir", "a.txt"];
    let text = Some("echo off\necho on\ndir");
    assert_eq!(stored(&term), [(text, lines, Some(0))]);
    start(&mut term, "echo b");
    term.feed(format!("b\r\n\r\n{}", prompt("C:\\")).as_bytes());
    assert!(term.settle(later(60)));
}

#[test]
fn text_at_the_prompt_is_stored_without_the_prompt() {
    let mut term = started(true);
    term.feed(b"late\r\nand more\r\n");
    assert!(term.submit_to_cmd("echo hi", PLAIN));
    assert_eq!(stored(&term), [(None, vec!["late", "and more"], None)]);
}

#[test]
fn a_line_cmd_refuses_becomes_a_failed_block() {
    for (code, shown) in [(0, 1), (255, 255)] {
        let mut term = started(true);
        term.feed(b"late\r\nand more\r\n");
        assert!(term.submit_to_cmd("if", PLAIN));
        let refusal = "The syntax of the command is incorrect.";
        term.feed(format!("%=RUSTLE_C%if\r\n{refusal}\r\n\r\n{}", prompt("C:\\")).as_bytes());
        assert_eq!(term.phase(), Some(Phase::Idle));
        assert_eq!(live(&term), [refusal, ""]);
        assert!(term.settle(later(60)));
        answer(&mut term, code);
        assert_eq!(
            stored(&term),
            [
                (None, vec!["late", "and more"], None),
                (Some("if"), vec![refusal], Some(shown))
            ]
        );
    }
}

#[test]
fn without_the_hidden_line_rows_are_copied_and_stored_once() {
    let mut term = started(false);
    for text in ["one", "two"] {
        start(&mut term, &format!("echo {text}"));
        term.feed(format!("{text}\r\n\r\n{}", prompt("C:\\")).as_bytes());
        assert_eq!(term.row_text(1), text);
        assert!(!term.settle(later(60)));
        assert!(term.editing());
        assert!(!term.holds_keys());
        assert_eq!(term.row_text(1), text);
        assert_eq!(live(&term), [""; 0]);
        let last = term.take_markers().pop().unwrap();
        assert_eq!(last.kind, MarkerKind::EditorReady);
    }
    assert_eq!(
        stored(&term),
        [
            (Some("echo one"), vec!["one"], None),
            (Some("echo two"), vec!["two"], None)
        ]
    );
}

#[test]
fn without_the_hidden_line_a_refused_line_is_marked_failed() {
    let mut term = started(false);
    assert!(term.submit_to_cmd("if", PLAIN));
    term.feed(format!("%=RUSTLE_C%if\r\nwrong\r\n\r\n{}", prompt("C:\\")).as_bytes());
    assert!(!term.settle(later(60)));
    start(&mut term, "echo a");
    term.feed(format!("a\r\n\r\n{}", prompt("C:\\")).as_bytes());
    assert!(!term.settle(later(60)));
    assert_eq!(
        stored(&term),
        [
            (Some("if"), vec!["wrong"], Some(1)),
            (Some("echo a"), vec!["a"], None)
        ]
    );
}

#[test]
fn the_hidden_line_can_be_turned_off_and_on_between_commands() {
    let mut term = started(true);
    for on in [false, true, false] {
        term.set_exit_codes(on);
        start(&mut term, "echo a");
        term.feed(format!("a\r\n\r\n{}", prompt("C:\\")).as_bytes());
        assert_eq!(term.settle(later(60)), on);
        if on {
            answer(&mut term, 0);
        }
    }
    let codes: Vec<_> = stored(&term).iter().map(|block| block.2).collect();
    assert_eq!(codes, [None, Some(0), None]);
    assert!(stored(&term).iter().all(|block| block.1 == ["a"]));
}

#[test]
fn an_answer_after_the_wait_still_ends_the_open_block() {
    let mut term = started(true);
    start(&mut term, "slow");
    term.feed(format!("out\r\n\r\n{}", prompt("C:\\")).as_bytes());
    assert!(term.settle(later(60)));
    assert!(!term.settle(later(700)));
    assert!(!term.holds_keys());
    assert_eq!(term.phase(), Some(Phase::Running));
    answer(&mut term, 2);
    assert_eq!(stored(&term), [(Some("slow"), vec!["out"], Some(2))]);
}

#[test]
fn a_late_answer_ends_the_block_at_the_last_prompt_before_it() {
    let mut term = started(true);
    start(&mut term, "slow.bat");
    term.feed(format!("one\r\n{}", prompt("C:\\")).as_bytes());
    assert!(term.settle(later(60)));
    assert!(!term.settle(later(700)));
    term.feed(format!("\r\ntwo\r\n{}", prompt("C:\\")).as_bytes());
    answer(&mut term, 2);
    assert_eq!(
        stored(&term),
        [(Some("slow.bat"), vec!["one", "C:\\>", "two"], Some(2))]
    );
}

#[test]
fn text_before_an_answer_that_comes_after_the_block_is_stored() {
    let mut term = started(true);
    start(&mut term, "slow");
    term.feed(format!("out\r\n\r\n{}", prompt("C:\\")).as_bytes());
    assert!(term.settle(later(60)));
    assert!(!term.settle(later(700)));
    term.feed(format!("\r\nrest\r\n{}", prompt("C:\\")).as_bytes());
    assert!(!term.settle(later(900)));
    assert!(!term.editing());
    assert!(!term.settle(later(2_000)));
    assert!(term.editing());
    term.feed(b"late\r\n");
    answer(&mut term, 2);
    let stored = stored(&term);
    assert_eq!(stored.len(), 2);
    assert_eq!(stored[0].1.last(), Some(&"rest"));
    assert_eq!(stored[1], (None, vec!["late"], None));
}

#[test]
fn a_new_prompt_instead_of_an_answer_ends_the_block_without_a_code() {
    let mut term = started(true);
    start(&mut term, "stopped");
    term.feed(format!("out\r\n\r\n{}", prompt("C:\\")).as_bytes());
    assert!(term.settle(later(60)));
    term.feed(format!("{CMD_EXIT_CODE_LINE}^C\r\n\r\n{}", prompt("C:\\")).as_bytes());
    assert!(!term.settle(later(100)));
    assert!(term.editing());
    assert_eq!(stored(&term), [(Some("stopped"), vec!["out"], None)]);
}

#[test]
fn a_program_killed_in_full_screen_leaves_no_mode_and_keeps_its_rows() {
    for exit_codes in [true, false] {
        let mut term = started(exit_codes);
        start(&mut term, "vim");
        term.feed(b"above\r\n\x1b[?1049h\x1b[?1000h\x1b[?25l\x1b[2;4rfull");
        term.feed(format!("\r\n{}", prompt("C:\\")).as_bytes());
        assert_eq!(term.settle(later(60)), exit_codes);
        if exit_codes {
            answer(&mut term, 1);
        }
        let code = exit_codes.then_some(1);
        assert_eq!(stored(&term), [(Some("vim"), vec!["above"], code)]);
        let modes = term.modes();
        assert!(!modes.alt_screen);
        assert_eq!(modes.mouse, MouseModes::default());
        start(&mut term, "echo a");
        term.feed(format!("a\r\n\r\n{}", prompt("C:\\")).as_bytes());
        term.settle(later(60));
        if exit_codes {
            answer(&mut term, 0);
        }
        assert_eq!(stored(&term)[1].1, ["a"]);
    }
}

#[test]
fn text_printed_beside_the_hidden_line_is_stored() {
    let mut term = started(true);
    start(&mut term, "start /b late");
    term.feed(format!("\r\n{}", prompt("C:\\")).as_bytes());
    assert!(term.settle(later(60)));
    term.feed(b"late\r\n");
    answer(&mut term, 0);
    assert_eq!(
        stored(&term),
        [
            (Some("start /b late"), vec![], Some(0)),
            (None, vec!["late"], None)
        ]
    );
}

#[test]
fn recorded_rows_stay_recorded_after_a_resize() {
    for size in [(40, 12), (12, 6), (60, 6)] {
        let mut term = started(false);
        start(&mut term, "many");
        let rows: String = (0..9)
            .map(|row| format!("a row with number {row}\r\n"))
            .collect();
        term.feed(format!("{rows}\r\n{}", prompt("C:\\folder")).as_bytes());
        assert!(!term.settle(later(60)));
        term.resize(grid(size.0, size.1));
        term.feed(b"late");
        assert!(term.submit_to_cmd("echo hi", PLAIN));
        let stored = stored(&term);
        assert_eq!(stored.len(), 2, "{size:?} {stored:?}");
        assert_eq!(stored[0].1.len(), 9);
        assert_eq!(stored[1].1, ["late"]);
    }
}

#[test]
fn a_resize_before_the_answer_keeps_the_end_of_the_output() {
    for size in [(40, 12), (12, 6), (60, 3)] {
        let mut term = started(true);
        start(&mut term, "many");
        let rows: String = (0..9)
            .map(|row| format!("a row number {row}\r\n"))
            .collect();
        term.feed(format!("{rows}\r\n{}", prompt("C:\\folder")).as_bytes());
        assert!(term.settle(later(60)));
        term.resize(grid(size.0, size.1));
        answer(&mut term, 0);
        let stored = stored(&term);
        assert_eq!(stored.len(), 1, "{size:?} {stored:?}");
        assert_eq!(stored[0].1.len(), 9, "{size:?} {stored:?}");
        assert_eq!(stored[0].1[8], "a row number 8");
    }
}

#[test]
fn the_echo_of_a_command_that_starts_late_is_no_output() {
    let mut term = started(true);
    let text = format!("echo {}", "long words ".repeat(9));
    assert!(term.submit_to_cmd(&text, PLAIN));
    term.feed(format!("%=RUSTLE_C%{text}").as_bytes());
    assert_eq!(live(&term), [""; 0]);
    for (columns, rows) in [(20, 6), (40, 6), (30, 3), (60, 8)] {
        term.resize(grid(columns, rows));
    }
    let start = mark(MarkerKind::CommandStart, "");
    term.feed(format!("\r\n{start}{RESET}{CLEAR}\r\none\r\n").as_bytes());
    assert_eq!(stored(&term), []);
    assert_eq!(live(&term), ["one", ""]);
}

#[test]
fn output_after_an_early_echo_belongs_to_the_refused_line() {
    let text = format!("(echo {})", "long words ".repeat(9));
    let mut term = started(true);
    assert!(term.submit_to_cmd(&text, PLAIN));
    term.feed(format!("%=RUSTLE_C%{text}").as_bytes());
    term.resize(grid(20, 6));
    term.resize(grid(40, 6));
    term.feed(format!("\r\none\r\ntwo\r\n\r\n{}", prompt("C:\\")).as_bytes());
    assert!(term.settle(later(60)));
    answer(&mut term, 1);
    assert_eq!(
        stored(&term),
        [(Some(text.as_str()), vec!["one", "two"], Some(1))]
    );
}

#[test]
fn a_question_for_more_input_stays_visible() {
    let mut term = started(true);
    assert!(term.submit_to_cmd("(echo a", PLAIN));
    term.feed(b"%=RUSTLE_C%(echo a\r\nMore? ");
    assert_eq!(live(&term), ["More?"]);
    assert!(!term.holds_keys());
    term.feed(format!("\r\n{}", prompt("C:\\")).as_bytes());
    assert!(term.settle(later(60)));
    answer(&mut term, 1);
    assert_eq!(stored(&term), [(Some("(echo a"), vec!["More?"], Some(1))]);
}

#[test]
fn cls_removes_the_finished_blocks_and_its_own() {
    let effects = CmdEffects {
        clears_blocks: true,
        keeps_code: true,
        ..PLAIN
    };
    for exit_codes in [true, false] {
        let mut term = started(exit_codes);
        for (text, effects) in [("echo a", PLAIN), ("cls", effects), ("echo b", PLAIN)] {
            start_with(&mut term, text, effects);
            let output = if text == "cls" { CLEAR } else { "out\r\n" };
            term.feed(format!("{output}\r\n{}", prompt("C:\\")).as_bytes());
            term.settle(later(60));
            if exit_codes {
                answer(&mut term, 3);
            }
        }
        let names: Vec<_> = stored(&term).iter().map(|block| block.0).collect();
        assert_eq!(names, [Some("echo b")]);
    }
}

#[test]
fn an_old_failure_is_not_shown_on_a_command_that_keeps_the_code() {
    let keeps = CmdEffects {
        keeps_code: true,
        ..PLAIN
    };
    let mut term = started(true);
    let steps = [
        ("echo first", keeps, 7, None),
        ("bad", PLAIN, 9, Some(9)),
        ("echo a", keeps, 9, None),
        ("echo b", keeps, 9, None),
        ("bad", PLAIN, 9, Some(9)),
        ("set /a 1/0", keeps, 4, Some(4)),
        ("ver", PLAIN, 0, Some(0)),
        ("echo c", keeps, 0, Some(0)),
    ];
    for (text, effects, code, _) in steps {
        start_with(&mut term, text, effects);
        term.feed(format!("\r\n{}", prompt("C:\\")).as_bytes());
        assert!(term.settle(later(60)));
        answer(&mut term, code);
    }
    let shown: Vec<_> = stored(&term).iter().map(|block| block.2).collect();
    let wanted: Vec<_> = steps.iter().map(|step| step.3).collect();
    assert_eq!(shown, wanted);
}

#[test]
fn the_view_shows_output_without_cmds_own_rows() {
    let mut term = started(true);
    assert_eq!(live(&term), [""; 0]);
    start(&mut term, "echo hi");
    assert_eq!(live(&term), [""]);
    term.feed(b"hi\r\n");
    assert_eq!(live(&term), ["hi", ""]);
    term.feed(format!("\r\n{}", prompt("C:\\")).as_bytes());
    assert_eq!(live(&term), ["hi", ""]);
    assert!(term.live_rows(0, 9, None).1.is_none());
    assert!(term.settle(later(60)));
    term.feed(CMD_EXIT_CODE_LINE.as_bytes());
    assert_eq!(live(&term), ["hi", ""]);
    term.feed(&hidden_line(0).as_bytes()[CMD_EXIT_CODE_LINE.len()..]);
    assert_eq!(
        term.live_extent(),
        LiveExtent {
            history: 0,
            used: 0
        }
    );
    term.feed(prompt("C:\\").as_bytes());
    assert_eq!(live(&term), [""; 0]);
}

#[test]
fn output_longer_than_the_history_bound_is_stored_once() {
    for exit_codes in [true, false] {
        let mut term = started(exit_codes);
        term.set_spill_limits(8, 2);
        for _ in 0..3 {
            start(&mut term, "many");
            let rows: String = (0..50).map(|row| format!("row {row}\r\n")).collect();
            term.feed(format!("{rows}\r\n{}", prompt(LONG_FOLDER)).as_bytes());
            assert_eq!(term.settle(later(60)), exit_codes);
            if exit_codes {
                answer(&mut term, 0);
            }
        }
        let wanted: Vec<String> = (0..50).map(|row| format!("row {row}")).collect();
        assert_eq!(stored(&term).len(), 3);
        assert!(stored(&term).iter().all(|block| block.1 == wanted));
    }
}

#[test]
fn a_program_that_clears_the_screen_keeps_its_first_row() {
    let mut term = started(true);
    start(&mut term, "tool");
    term.feed(format!("old\r\n{CLEAR}first\r\n\r\n{}", prompt("C:\\")).as_bytes());
    assert!(term.settle(later(60)));
    answer(&mut term, 0);
    assert_eq!(stored(&term), [(Some("tool"), vec!["first"], Some(0))]);
}

#[test]
fn a_prompt_without_markers_leaves_a_plain_terminal_until_they_return() {
    let mut term = started(true);
    start(&mut term, "prompt $G");
    term.feed(b"\r\n>");
    assert_eq!(term.settles_at(), None);
    assert!(!term.settle(later(60_000)));
    assert!(!term.holds_keys());
    term.feed(b"echo a\r\na\r\n\r\n>");
    assert_eq!(live(&term), ["", ">echo a", "a", "", ">"]);
    term.keys_sent(b"%=RUSTLE_R%\r");
    let ready = mark(MarkerKind::Ready, "");
    term.feed(format!("%=RUSTLE_R%\r\n{ready}{CLEAR}\r\n{}", prompt("C:\\")).as_bytes());
    assert!(term.settle(later(300)));
    answer(&mut term, 0);
    let typed = vec!["", ">echo a", "a", "", ">%=RUSTLE_R%"];
    assert_eq!(stored(&term), [(Some("prompt $G"), typed, Some(0))]);
}

#[test]
fn a_prompt_without_markers_is_shown_before_the_first_command_too() {
    let mut term = loading(true);
    let ready = mark(MarkerKind::Ready, "");
    term.feed(format!("{ready}{CLEAR}\r\n").as_bytes());
    assert_eq!(live(&term), [""; 0]);
    term.feed(b"mine> ");
    assert_eq!(live(&term), ["", "mine>"]);
    assert!(term.live_rows(0, 9, None).1.is_some());
    assert!(!term.editing());
}

#[test]
fn a_shell_that_ends_closes_its_block() {
    let mut term = started(true);
    start(&mut term, "exit");
    term.finish();
    assert_eq!(term.phase(), Some(Phase::Idle));
    assert_eq!(stored(&term), [(Some("exit"), vec![], None)]);
}

#[test]
fn a_title_with_the_line_rustle_sent_is_ignored() {
    let mut term = started(true);
    term.feed(format!("\x1b]0;cmd.exe - echo {NONCE}&dir\x07\x1b]0;mine\x07").as_bytes());
    assert_eq!(term.take_events(), [TerminalEvent::Title("mine".into())]);
}

#[test]
fn the_title_tells_whether_cmd_still_runs_the_line() {
    let mut term = started(true);
    assert!(!term.may_wait_unmarked());
    start(&mut term, "call echo a");
    let mut runs = |titles: &[&str]| {
        for title in titles {
            term.feed(format!("\x1b]0;{title}\x1b\\").as_bytes());
        }
        !term.may_wait_unmarked()
    };
    let sent = format!("a - b - echo  ←]7777;{NONCE};C;•");
    assert!(!runs(&["a - b"]));
    assert!(runs(&[&sent]));
    assert!(!runs(&["a - b"]));
    assert!(runs(&["a - b - set  /p A=Question?"]));
    assert!(!runs(&["a - b", "a - b - prompt  mine$G", "a - b"]));
    assert!(!runs(&["a - b - ssh  host", "me@host: ~ - top"]));
    let after_call = format!("a - b - call  echo a - echo  ←]7777;{NONCE};C;•");
    assert!(!runs(&[&after_call, "a - b - call  echo a"]));
    assert!(runs(&["a - b - call  echo a - pause"]));
    let mut other = terminal(40, 6);
    other.set_marker_nonce(NONCE);
    other.start_shell_blocks();
    other.feed(&encode_marker(NONCE, MarkerKind::Ready, b""));
    other.feed(&encode_marker(NONCE, MarkerKind::CommandStart, b""));
    other.feed(format!("\x1b]0;{sent}\x1b\\").as_bytes());
    assert_eq!(other.phase(), Some(Phase::Running));
    assert!(!other.may_wait_unmarked());
    assert_eq!(other.take_events(), [TerminalEvent::Title(sent)]);
}

#[test]
fn every_way_of_cutting_the_stream_gives_the_same_blocks() {
    let start = mark(MarkerKind::CommandStart, "");
    let stream = format!(
        "%=RUSTLE_C%loud\r\n{start}{RESET}{CLEAR}\r\n{}echo é\r\né\r\n\r\n{}",
        prompt_text("C:\\"),
        prompt("C:\\")
    );
    for size in 1..=stream.len() {
        let mut term = started(true);
        assert!(term.submit_to_cmd("loud", PLAIN));
        for chunk in stream.as_bytes().chunks(size) {
            term.feed(chunk);
        }
        assert!(term.settle(later(60)), "{size}");
        for chunk in hidden_line(3).as_bytes().chunks(size) {
            term.feed(chunk);
        }
        assert_eq!(
            stored(&term),
            [(Some("loud"), vec!["C:\\>echo é", "é"], Some(3))],
            "{size}"
        );
    }
}

#[test]
fn other_shells_take_neither_cmds_markers_nor_its_rules() {
    for owner in [ScreenOwner::Rustle, ScreenOwner::Host] {
        let mut term = terminal(40, 6).with_owner(owner);
        term.set_marker_nonce(NONCE);
        term.start_shell_blocks();
        let ready = mark(MarkerKind::Ready, "") + &mark(MarkerKind::EditorReady, "");
        term.feed(ready.as_bytes());
        let begin = mark(MarkerKind::CommandStart, "x");
        let code = mark(MarkerKind::ExitCode, "1");
        term.feed(format!("{begin}{CLEAR}out\r\n{}{code}", prompt("C:\\")).as_bytes());
        assert_eq!(term.foreign_markers(), 3);
        assert_eq!(term.phase(), Some(Phase::Running));
        assert_eq!(term.settles_at(), None);
        assert!(!term.holds_keys());
        assert!(!term.settle(later(5_000)));
        assert_eq!(live(&term), ["out", "C:\\>"]);
        term.feed(format!("\x1b]0;{NONCE}\x07").as_bytes());
        assert_eq!(term.take_events(), [TerminalEvent::Title(NONCE.into())]);
    }
}

#[test]
fn f3_with_modifiers_is_not_taken_for_an_answer_about_the_cursor() {
    let key = |terminal: &Terminal, modifiers: Modifiers| {
        let bytes = terminal.encode_key(
            Platform::Windows,
            Key::Named(NamedKey::Function(3)),
            modifiers,
        );
        String::from_utf8(bytes.unwrap()).unwrap()
    };
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let both = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::default()
    };
    let cmd = started(true);
    assert_eq!(key(&cmd, Modifiers::default()), "\u{1b}OR");
    assert_eq!(
        key(&cmd, shift),
        "\u{1b}[114;61;0;1;16;1_\u{1b}[114;61;0;0;16;1_"
    );
    assert_eq!(
        key(&cmd, both),
        "\u{1b}[114;61;0;1;10;1_\u{1b}[114;61;0;0;10;1_"
    );
    assert_eq!(key(&terminal(80, 24), shift), "\u{1b}[1;2R");
}
