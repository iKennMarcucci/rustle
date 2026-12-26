#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::{Duration, Instant};

use rustle_core::shell::{MarkerKind, encode_marker};
use rustle_term::{
    Block, BlockKind, LiveExtent, OutputFeed, Phase, ScreenOwner, SharedTerminal, Terminal,
};
use support::{grid, terminal};

const NONCE: &str = "0123456789abcdef0123456789abcdef";
const CLEAR: &str = "\x1b[H\x1b[J\x1b[3J";
const RESET: &str = "\x1b[?1049l\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1l\x1b[?66l\x1b[?25h\x1b[m\x1b[r";
const QUESTION: &str = "\x1b[6n";

fn mark(kind: MarkerKind, payload: &str) -> String {
    String::from_utf8(encode_marker(NONCE, kind, payload.as_bytes())).unwrap()
}

fn ready() -> String {
    format!("{}{CLEAR}", mark(MarkerKind::Ready, "pwsh 7"))
}

fn prompt() -> String {
    format!(
        "{}{}{CLEAR}\r",
        mark(MarkerKind::State, "C:\\work"),
        mark(MarkerKind::EditorReady, "")
    )
}

fn begin(text: &str) -> String {
    format!("{}{CLEAR}", mark(MarkerKind::CommandStart, text))
}

fn taken() -> String {
    format!("{}{CLEAR}", mark(MarkerKind::LineTaken, ""))
}

fn late(text: &str) -> String {
    format!("{}{CLEAR}", mark(MarkerKind::LateStart, text))
}

fn end(code: &str) -> String {
    format!("{}{RESET}{CLEAR}", mark(MarkerKind::CommandEnd, code))
}

fn numbers(range: std::ops::Range<usize>) -> Vec<String> {
    range.map(|row| format!("row {row}")).collect()
}

fn print(range: std::ops::Range<usize>) -> String {
    numbers(range)
        .iter()
        .map(|row| format!("{row}\r\n"))
        .collect()
}

fn hosted(columns: u16, rows: u16) -> Terminal {
    opened(ScreenOwner::Host, columns, rows)
}

fn opened(owner: ScreenOwner, columns: u16, rows: u16) -> Terminal {
    let mut term = terminal(columns, rows).with_owner(owner);
    term.set_marker_nonce(NONCE);
    term.start_shell_blocks();
    term
}

fn started(columns: u16, rows: u16) -> Terminal {
    prompted(hosted(columns, rows))
}

fn prompted(mut term: Terminal) -> Terminal {
    term.feed(format!("{}{}", ready(), prompt()).as_bytes());
    assert!(term.editing());
    term
}

fn texts(block: &Block) -> Vec<&str> {
    block.lines.iter().map(|line| line.text()).collect()
}

fn screen(term: &Terminal) -> Vec<String> {
    (0..term.size().rows)
        .map(|row| term.row_text(row))
        .collect()
}

fn live(term: &mut Terminal) -> Vec<String> {
    let extent = term.live_extent();
    (0..extent.history + extent.used)
        .map(|index| term.live_text(index, 0..u16::MAX).0)
        .collect()
}

#[test]
fn a_command_becomes_one_block_and_leaves_an_empty_grid() {
    let mut term = started(40, 6);
    assert!(term.submit("many"));
    term.feed(format!("\r\n{}{}", begin("many"), print(0..20)).as_bytes());
    assert_eq!(term.phase(), Some(Phase::Running));
    term.feed(format!("{}{}", end("3"), prompt()).as_bytes());
    assert_eq!(term.blocks().len(), 1);
    let block = &term.blocks()[0];
    assert_eq!(block.info.command, "many");
    assert_eq!(block.info.exit, Some(3));
    assert_eq!(block.info.cwd, "C:\\work");
    assert_eq!(texts(block), numbers(0..20));
    assert!(term.editing());
    assert!(screen(&term).iter().all(String::is_empty));
    assert_eq!(term.cursor_position().row, 0);
}

#[test]
fn text_before_the_script_loads_and_at_the_prompt_is_stored_once() {
    let mut term = hosted(40, 6);
    term.feed(b"Loading a profile took 900 ms.\r\n");
    term.feed(format!("{}{}", ready(), prompt()).as_bytes());
    term.feed(b"late\r\nand more\r\n");
    let grid = screen(&term);
    assert!(term.submit("dir"));
    assert_eq!(screen(&term), grid);
    assert_eq!(
        term.live_extent(),
        LiveExtent {
            history: 0,
            used: 1
        }
    );
    assert_eq!(live(&mut term), [""]);
    term.feed(format!("{}out\r\n{}{}", begin("dir"), end("0"), prompt()).as_bytes());
    let stored: Vec<_> = term.blocks().iter().map(texts).collect();
    assert_eq!(
        stored,
        [
            vec!["Loading a profile took 900 ms."],
            vec!["late", "and more"],
            vec!["out"]
        ]
    );
}

#[test]
fn recorded_rows_are_skipped_by_the_view_the_spill_and_a_growing_window() {
    let mut term = started(20, 4);
    term.set_spill_limits(6, 2);
    term.feed(print(0..5).as_bytes());
    assert!(term.submit("next"));
    assert_eq!(live(&mut term), [""]);
    assert_eq!(term.live_index(3), 0);
    assert_eq!(term.screen_row(0), Some(3));
    term.feed(print(5..8).as_bytes());
    assert_eq!(live(&mut term), ["row 5", "row 6", "row 7", ""]);
    term.resize(grid(24, 7));
    assert_eq!(live(&mut term), ["row 5", "row 6", "row 7", ""]);
    term.feed(print(8..20).as_bytes());
    term.feed(format!("{}ok\r\n{}{}", begin("next"), end("0"), prompt()).as_bytes());
    let stored: Vec<_> = term.blocks().iter().map(texts).collect();
    assert_eq!(stored[0], numbers(0..5));
    let shown: Vec<_> = stored.concat();
    for row in numbers(0..7) {
        assert_eq!(
            shown.iter().filter(|line| **line == row).count(),
            1,
            "{row}"
        );
    }
    assert_eq!(stored.last().unwrap(), &["ok"]);
}

#[test]
fn text_at_the_prompt_without_a_line_break_is_stored_once() {
    for (late, kept) in [
        ("50 %", vec!["50 %"]),
        ("50 %\r", vec!["50 %"]),
        (
            "late\r\n50 % of a long line",
            vec!["late", "50 % of a long line"],
        ),
        ("a line of just 20 ce", vec!["a line of just 20 ce"]),
    ] {
        let mut term = started(20, 6);
        term.feed(late.as_bytes());
        assert!(term.submit("dir"));
        if !late.ends_with('\r') {
            assert_eq!(live(&mut term).concat(), "", "{late:?}");
        }
        term.feed(format!("\r\n{}{}{}", begin("dir"), end("0"), prompt()).as_bytes());
        let stored: Vec<_> = term.blocks().iter().map(texts).collect();
        assert_eq!(stored, [kept, vec![]], "{late:?}");
    }
}

#[test]
fn text_at_the_prompt_stays_when_the_shell_draws_it_again() {
    let mut term = started(20, 6);
    term.feed(b"50 %");
    term.feed(prompt().as_bytes());
    assert_eq!(texts(&term.blocks()[0]), ["50 %"]);
    assert!(term.editing());
}

#[test]
fn text_at_the_prompt_is_not_output_of_a_command_reported_late() {
    for (late, kept) in [
        ("late\r\n", "late"),
        ("50 %", "50 %"),
        ("50 %\r", "50 %"),
        ("50 % of a long line\r", "50 % of a long line"),
    ] {
        let mut term = started(40, 6);
        term.feed(late.as_bytes());
        term.submit("(echo a)");
        let start = format!("{}{CLEAR}", mark(MarkerKind::LateStart, "(echo a)"));
        term.feed(format!("(echo a)\r\na\r\n{start}{}", end("0")).as_bytes());
        let stored: Vec<_> = term.blocks().iter().map(texts).collect();
        assert_eq!(stored, [[kept], ["a"]], "{late:?}");
    }
}

#[test]
fn keys_that_no_program_read_are_not_output() {
    let mut term = started(40, 6);
    term.submit("Start-Sleep 3");
    term.keys_sent(b"\x1b[24;8~");
    term.feed(begin("Start-Sleep 3").as_bytes());
    term.keys_sent("a".repeat(5_000).as_bytes());
    term.keys_sent(b"\rdir ");
    term.keys_sent(b"C:");
    term.feed(format!("{}{}late\r\ndir C:", end("0"), prompt()).as_bytes());
    assert!(term.submit("next"));
    let stored: Vec<_> = term.blocks().iter().map(texts).collect();
    assert_eq!(stored, [vec![], vec!["late"]]);
    term.feed(format!("{}{}{}dir C:", begin("next"), end("0"), prompt()).as_bytes());
    assert!(term.submit("last"));
    assert_eq!(texts(term.blocks().last().unwrap()), ["dir C:"]);
}

#[test]
fn a_recorded_place_is_found_again_after_a_resize() {
    for (columns, rows) in [(40, 12), (9, 6), (60, 6), (20, 3)] {
        let mut term = started(20, 6);
        let rows_before = "a row longer than the window\r\n".repeat(3);
        term.feed(format!("{rows_before}and 50 % of another one").as_bytes());
        term.submit("next");
        term.resize(grid(columns, rows));
        term.feed(b", late");
        term.feed(format!("{}{}{}", begin("next"), end("0"), prompt()).as_bytes());
        term.submit("again");
        let stored: Vec<_> = term.blocks().iter().map(texts).collect();
        let first = "a row longer than the window";
        let wanted = [
            vec![first, first, first, "and 50 % of another one"],
            vec![", late"],
            vec![],
        ];
        assert_eq!(stored, wanted, "{columns}x{rows}");
    }
}

#[test]
fn a_growing_window_pulls_nothing_back_while_a_program_prints() {
    let mut term = started(40, 6);
    term.submit("many");
    term.feed(begin("many").as_bytes());
    for row in 0..60 {
        term.feed(print(row..row + 1).as_bytes());
        if row % 10 == 7 {
            let before = screen(&term);
            let cursor = term.cursor_position();
            term.resize(grid(40, 12));
            assert_eq!(term.cursor_position(), cursor);
            assert_eq!(screen(&term)[..6], before);
            term.resize(grid(40, 6));
        }
    }
    term.feed(format!("{}{}", end("0"), prompt()).as_bytes());
    assert_eq!(texts(&term.blocks()[0]), numbers(0..60));
}

#[test]
fn an_answer_stays_behind_its_question_when_the_window_gets_narrower() {
    let mut term = started(40, 10);
    term.submit("ask");
    let question = "Should this answer go behind the text?";
    term.feed(format!("{}first\r\n{question}", begin("ask")).as_bytes());
    term.resize(grid(20, 10));
    assert_eq!(live(&mut term), ["first", &question[..20], &question[20..]]);
    term.feed(b"\x1b[3;19Hyes\r\n");
    term.feed(format!("{}{}", end("0"), prompt()).as_bytes());
    assert_eq!(
        texts(&term.blocks()[0]),
        ["first", &format!("{question}yes")]
    );
}

#[test]
fn a_window_that_got_narrower_than_the_text_at_the_prompt_ends_nothing() {
    for columns in [80, 60, 20] {
        let mut term = started(120, 30);
        term.feed(b"[build] watching 1284 files in src, tests and assets (press q to stop)");
        assert!(term.submit("(vim index.html)"));
        term.feed(b"\r\n\x1b[?1049h\x1b[Hvim");
        term.resize(grid(columns, 30));
        term.feed(b"\x1b[?1049lsaved\r\n");
        let late = mark(MarkerKind::LateStart, "(vim index.html)");
        term.feed(format!("{late}{CLEAR}{}{}", end("0"), prompt()).as_bytes());
        let block = term.blocks().last().unwrap();
        assert_eq!(block.info.command, "(vim index.html)");
        assert_eq!(texts(block).last(), Some(&"saved"), "{columns} columns");
        assert!(term.editing());
    }
}

#[test]
fn a_place_that_the_host_repeats_for_an_older_size_moves_nothing_in_a_block() {
    let long = "a line that needs more rows in a narrow window";
    for sizes in [
        [(20, 10), (60, 10)],
        [(60, 10), (12, 10)],
        [(50, 4), (15, 9)],
    ] {
        for last in ["", "50 %", &long[..15]] {
            let mut term = started(40, 10);
            term.submit("print");
            term.feed(format!("{}{long}\r\n{long}\r\n{last}", begin("print")).as_bytes());
            term.resize(grid(sizes[0].0, sizes[0].1));
            term.feed(QUESTION.as_bytes());
            let answer = String::from_utf8(term.take_replies()).unwrap();
            term.resize(grid(sizes[1].0, sizes[1].1));
            term.feed(format!("{} more\r\nlast\r\n", answer.replace('R', "H")).as_bytes());
            term.feed(format!("{}{}", end("0"), prompt()).as_bytes());
            assert_eq!(
                texts(&term.blocks()[0]),
                [long, long, &format!("{last} more"), "last"],
                "{sizes:?}"
            );
        }
    }
}

#[test]
fn rows_below_the_cursor_that_find_no_room_stay_in_the_block() {
    let lines: Vec<String> = (0..10)
        .map(|line| format!("choice {line}") + &"-abcdefghi"[..line].repeat(3))
        .collect();
    for up in [1, 5, 9] {
        for sizes in [
            vec![(20, 10)],
            vec![(20, 10), (40, 10)],
            vec![(40, 3), (40, 10)],
            vec![(17, 6), (9, 4), (60, 12)],
        ] {
            let mut term = started(40, 10);
            term.submit("menu");
            let menu = lines.join("\r\n");
            term.feed(format!("{}{menu}\x1b[{up}A", begin("menu")).as_bytes());
            for (columns, rows) in &sizes {
                term.resize(grid(*columns, *rows));
            }
            term.feed(b"\x1b[99B\r\ndone\r\n");
            term.feed(format!("{}{}", end("0"), prompt()).as_bytes());
            let mut kept = texts(&term.blocks()[0]);
            assert_eq!(kept.pop(), Some("done"), "{up} {sizes:?}");
            kept.retain(|line| !line.is_empty());
            let kept: Vec<_> = kept.into_iter().map(str::trim_end).collect();
            assert_eq!(kept, lines, "{up} {sizes:?}");
        }
    }
}

#[test]
fn a_line_cut_by_a_growing_window_is_whole_again_in_its_block() {
    let mut term = started(10, 3);
    term.submit("wide");
    let long = "0123456789".repeat(8);
    term.feed(format!("{}{long}", begin("wide")).as_bytes());
    assert!(term.live_extent().history > 0);
    term.resize(grid(10, 6));
    assert_eq!(term.live_extent().history, 0);
    term.feed(format!("tail\r\nlast\r\n{}{}", end("0"), prompt()).as_bytes());
    assert_eq!(
        texts(&term.blocks()[0]),
        [format!("{long}tail"), "last".to_string()]
    );
}

#[test]
fn a_program_killed_in_full_screen_leaves_no_mode_and_keeps_its_rows() {
    let mut term = started(20, 4);
    term.submit("vim");
    term.feed(format!("{}{}", begin("vim"), print(0..9)).as_bytes());
    term.feed(b"\x1b[?1049h\x1b[?1000h\x1b[?1h\x1b[?25l\x1b[2J\x1b[Hfull screen");
    assert_eq!(term.live_extent().history, 0);
    term.resize(grid(30, 9));
    assert_eq!(live(&mut term), ["full screen"]);
    term.feed(format!("{}{}", end("1"), prompt()).as_bytes());
    assert_eq!(texts(&term.blocks()[0]), numbers(0..9));
    let modes = term.modes();
    assert!(!modes.mouse.click && !modes.alt_screen && !modes.app_cursor);
    let extent = term.live_extent();
    assert!(
        term.live_rows(0, extent.history + extent.used, None)
            .1
            .is_some()
    );
}

#[test]
fn text_after_a_full_screen_program_goes_behind_a_full_row_at_any_size() {
    for text in ["漢漢", "abcd"] {
        for sizes in [[(3, 4), (24, 6)], [(24, 6), (3, 4)], [(2, 2), (4, 7)]] {
            let mut term = started(4, 7);
            term.submit("menu");
            term.feed(format!("{}{text}\x1b[?1049h", begin("menu")).as_bytes());
            for (columns, rows) in sizes {
                term.resize(grid(columns, rows));
            }
            term.feed(b"\x1b[?1049l-tail\r\n");
            term.feed(format!("{}{}", end("0"), prompt()).as_bytes());
            let whole = format!("{text}-tail");
            assert_eq!(texts(&term.blocks()[0]), [whole], "{sizes:?}");
        }
    }
}

#[test]
fn only_the_host_keeps_the_focus_reports_it_asked_for() {
    for (owner, kept) in [(ScreenOwner::Host, true), (ScreenOwner::Rustle, false)] {
        let mut term = terminal(20, 4).with_owner(owner);
        term.set_marker_nonce(NONCE);
        term.start_shell_blocks();
        term.feed(b"\x1b[?1004h");
        term.feed(format!("{}{}{}", ready(), begin("a"), end("0")).as_bytes());
        assert_eq!(term.modes().focus_reporting, kept);
    }
}

#[test]
fn a_cursor_answer_that_would_come_late_is_left_out_for_a_host_only() {
    let late = Instant::now() - Duration::from_millis(450);
    for (owner, answers) in [(ScreenOwner::Host, false), (ScreenOwner::Rustle, true)] {
        let mut term = terminal(20, 4).with_owner(owner);
        term.feed_since(QUESTION.as_bytes(), late);
        assert_eq!(!term.take_replies().is_empty(), answers);
        term.feed_since(b"\x1b[c", late);
        assert!(!term.take_replies().is_empty());
        term.feed_since(QUESTION.as_bytes(), Instant::now());
        assert_eq!(term.take_replies(), b"\x1b[1;1R");
    }
}

#[test]
fn a_question_that_waited_behind_a_locked_terminal_gets_no_answer() {
    let shared = SharedTerminal::new(terminal(20, 4).with_owner(ScreenOwner::Host));
    let mut feed = OutputFeed::new(shared.clone());
    assert_eq!(feed.feed(QUESTION.as_bytes()), b"\x1b[1;1R");
    let guard = shared.lock();
    let reader = std::thread::spawn(move || {
        let first = feed.feed(b"text");
        let waited = feed.feed(QUESTION.as_bytes());
        std::thread::sleep(Duration::from_millis(20));
        (first, waited, feed.feed(QUESTION.as_bytes()))
    });
    std::thread::sleep(Duration::from_millis(500));
    drop(guard);
    let (first, waited, fresh) = reader.join().unwrap();
    assert!(first.is_empty());
    assert!(waited.is_empty());
    assert_eq!(fresh, b"\x1b[1;5R");
}

#[test]
fn a_note_stays_out_of_the_grid_a_host_owns() {
    for owner in [ScreenOwner::Host, ScreenOwner::Rustle] {
        let mut term = terminal(30, 4).with_owner(owner);
        assert!(term.begin_process_block("job", "C:\\"));
        term.note("runs without your profile");
        let row = u16::from(owner == ScreenOwner::Rustle);
        assert_eq!(term.cursor_position().row, row);
        term.feed(b"\x1b[H\x1b[Kfrom the job\r\n");
        term.finish();
        let block = &term.blocks()[0];
        assert_eq!(block.info.kind, BlockKind::Process);
        let kept = owner == ScreenOwner::Host;
        assert_eq!(texts(block).contains(&"runs without your profile"), kept);
        assert_eq!(texts(block).last(), Some(&"from the job"));
    }
}

#[test]
fn a_process_block_loses_nothing_when_its_program_goes_full_screen() {
    let mut term = terminal(20, 4).with_owner(ScreenOwner::Host);
    term.start_process_block("job", "C:\\");
    term.feed(print(0..9).as_bytes());
    term.feed(b"\x1b[?1049;25hinside");
    term.resize(grid(20, 12));
    term.feed(b"\x1b[?1049l");
    term.feed(print(9..12).as_bytes());
    term.finish();
    assert_eq!(texts(&term.blocks()[0]), numbers(0..12));
}

#[test]
fn a_prompt_that_comes_back_without_a_command_drops_the_echo() {
    let mut term = started(40, 6);
    term.submit("nothing");
    term.feed(format!("nothing\r\n{}", prompt()).as_bytes());
    assert!(term.editing());
    assert!(term.blocks().is_empty());
    assert!(term.submit("again"));
    term.feed(format!("{}x\r\n{}{}", begin("again"), end("0"), prompt()).as_bytes());
    assert_eq!(texts(&term.blocks()[0]), ["x"]);
}

#[test]
fn a_command_reported_late_loses_its_echo() {
    let mut term = started(40, 6);
    term.submit("(echo a)");
    let told = late("(echo a)");
    term.feed(format!("(echo a)\r\na\r\n{told}{}{}", end("0"), prompt()).as_bytes());
    assert_eq!(texts(&term.blocks()[0]), ["a"]);
    assert_eq!(term.blocks()[0].info.command, "(echo a)");
}

#[test]
fn an_echo_that_left_the_screen_before_its_command_started_is_in_no_block() {
    let text = "echo a command whose echo takes more rows than a narrow window has";
    let begun = format!("{}out\r\n{}", begin(text), end("0"));
    let late = format!("out\r\n{}{}", mark(MarkerKind::LateStart, text), end("0"));
    let read = format!("{}{begun}", taken());
    for (owner, ran, blocks) in [
        (ScreenOwner::Host, &begun, 1),
        (ScreenOwner::Host, &late, 1),
        (ScreenOwner::Host, &read, 1),
        (ScreenOwner::Host, &String::new(), 0),
        (ScreenOwner::Rustle, &begun, 1),
        (ScreenOwner::Rustle, &read, 1),
        (ScreenOwner::Rustle, &String::new(), 0),
    ] {
        for sizes in [[(12, 4), (80, 4)], [(12, 4), (12, 9)], [(40, 2), (80, 4)]] {
            let mut term = prompted(opened(owner, 80, 4));
            assert!(term.submit(text));
            term.feed(text.as_bytes());
            for (columns, rows) in sizes {
                term.resize(grid(columns, rows));
            }
            term.feed(format!("\r\n{ran}{}", prompt()).as_bytes());
            assert_eq!(
                term.blocks().iter().map(texts).collect::<Vec<_>>(),
                vec![vec!["out"]; blocks],
                "{owner:?} {sizes:?}"
            );
        }
    }
}

#[test]
fn a_command_that_ends_without_a_status_still_ends() {
    let mut term = started(40, 6);
    term.submit("Activate");
    term.feed(format!("{}out\r\n(venv) {}", begin("Activate"), prompt()).as_bytes());
    assert!(term.editing());
    assert_eq!(term.blocks()[0].info.exit, None);
    assert_eq!(texts(&term.blocks()[0]), ["out", "(venv)"]);
}

#[test]
fn cls_removes_the_blocks_and_its_own() {
    let mut term = started(40, 6);
    term.submit("a");
    term.feed(format!("{}x\r\n{}{}", begin("a"), end("0"), prompt()).as_bytes());
    term.submit("cls");
    let clear = mark(MarkerKind::Clear, "");
    term.feed(format!("{}{clear}{CLEAR}{}{}", begin("cls"), end("0"), prompt()).as_bytes());
    assert!(term.blocks().is_empty());
    assert!(term.editing());
}

#[test]
fn a_clear_inside_a_command_drops_only_what_came_before_it() {
    let clear = format!("{}{CLEAR}", mark(MarkerKind::Clear, ""));
    for (before, after, code, kept) in [
        ("a\r\n", "b\r\n", "0", Some(vec!["b"])),
        (
            "",
            "building\r\nFAILED\r\n",
            "3",
            Some(vec!["building", "FAILED"]),
        ),
        ("a\r\n", "", "3", Some(vec![])),
        ("a\r\n", "\r\n", "0", None),
        ("a\r\n", "", "", None),
    ] {
        let mut term = started(40, 6);
        term.submit("earlier");
        term.feed(format!("{}x\r\n{}{}", begin("earlier"), end("0"), prompt()).as_bytes());
        term.submit("script");
        term.feed(format!("{}{before}{clear}{after}", begin("script")).as_bytes());
        assert!(term.blocks().is_empty());
        assert_eq!(live(&mut term).join("\r\n"), after, "{before:?}");
        term.feed(format!("{}{}", end(code), prompt()).as_bytes());
        let stored: Vec<_> = term.blocks().iter().map(texts).collect();
        assert_eq!(stored, Vec::from_iter(kept), "{before:?} {after:?}");
        let exits: Vec<_> = term.blocks().iter().map(|block| block.info.exit).collect();
        assert!(exits.iter().all(|exit| *exit == code.parse().ok()));
    }
}

#[test]
fn a_clear_drops_lines_that_already_left_the_grid() {
    let mut term = started(20, 4);
    term.set_spill_limits(6, 2);
    term.submit("script");
    term.feed(format!("{}{}", begin("script"), print(0..40)).as_bytes());
    assert!(!term.running_block().unwrap().1.is_empty());
    term.feed(mark(MarkerKind::Clear, "").as_bytes());
    assert!(term.running_block().unwrap().1.is_empty());
    assert_eq!(live(&mut term), [""]);
    term.feed(format!("{CLEAR}{}{}{}", print(40..60), end("0"), prompt()).as_bytes());
    assert_eq!(texts(&term.blocks()[0]), numbers(40..60));
}

#[test]
fn a_clear_in_the_alternate_screen_leaves_the_blocks() {
    let mut term = started(20, 4);
    term.submit("menu");
    let clear = format!("{}{CLEAR}", mark(MarkerKind::Clear, ""));
    term.feed(format!("{}first\r\n\x1b[?1049h{clear}menu", begin("menu")).as_bytes());
    assert_eq!(live(&mut term)[0], "menu");
    term.feed(format!("\x1b[?1049llast\r\n{}{}", end("0"), prompt()).as_bytes());
    assert_eq!(texts(&term.blocks()[0]), ["first", "last"]);
}

#[test]
fn text_printed_between_a_submission_and_its_start_is_stored() {
    for (before, between, kept) in [
        ("", "JOB FAILED\r\n", vec![vec!["JOB FAILED"]]),
        ("tick\r\n", "tick\r\n", vec![vec!["tick"], vec!["tick"]]),
        ("50 %\r", "100 %\r\n", vec![vec!["50 %"], vec!["100 %"]]),
        ("50 %\r", "\nlast\r\n", vec![vec!["50 %"], vec!["last"]]),
        ("", "JOB FAILED\r\nnext\r\n", vec![vec!["JOB FAILED"]]),
    ] {
        for starts in [
            String::new(),
            format!("{}out\r\n{}", begin("next"), end("0")),
            format!("{}{}out\r\n{}", taken(), begin("next"), end("0")),
            format!("{}out\r\n{}{}", taken(), late("next"), end("0")),
            format!("{}out\r\n{}", taken(), end("0")),
        ] {
            let mut term = started(40, 6);
            term.feed(before.as_bytes());
            term.submit("next");
            term.feed(between.as_bytes());
            let mut wanted = kept.clone();
            if !starts.is_empty() {
                term.feed(starts.as_bytes());
                wanted.push(vec!["out"]);
            }
            term.feed(prompt().as_bytes());
            let stored: Vec<_> = term.blocks().iter().map(texts).collect();
            assert_eq!(stored, wanted, "{before:?} {between:?} {starts:?}");
            assert!(term.blocks().is_sorted_by_key(|block| block.info.id));
            assert!(term.editing());
        }
    }
}

#[test]
fn rows_erased_after_they_were_recorded_leave_a_place_inside_the_grid() {
    for rows in [3, 60, 2_500] {
        for erase in ["\x1b[3J", CLEAR, "\x1bc"] {
            let mut term = started(40, 6);
            term.feed(print(0..rows).as_bytes());
            assert!(term.submit("next"));
            term.feed(erase.as_bytes());
            let extent = term.live_extent();
            term.live_rows(0, extent.history + extent.used, None);
            term.resize(grid(30, 6));
            term.resize(grid(50, 12));
            term.feed(format!("{}out\r\n{}{}", begin("next"), end("0"), prompt()).as_bytes());
            let stored: Vec<_> = term.blocks().iter().map(texts).collect();
            let rows = numbers(0..rows);
            assert_eq!(
                stored,
                [rows.iter().map(String::as_str).collect(), vec!["out"]]
            );
        }
    }
}

#[test]
fn text_of_the_start_stays_whole_when_the_shell_refuses_the_integration() {
    let refused = format!("{}PS> ", mark(MarkerKind::Refused, ""));
    let mut wanted = numbers(0..12);
    wanted.push("PS>".to_string());
    for meanwhile in ["", "\x1b[?1049hmenu\x1b[?1049l"] {
        let mut term = hosted(40, 4);
        term.set_spill_limits(6, 2);
        term.feed(print(0..6).as_bytes());
        term.feed(meanwhile.as_bytes());
        term.resize(grid(40, 8));
        term.feed(print(6..12).as_bytes());
        term.feed(refused.as_bytes());
        assert_eq!(term.phase(), None);
        assert_eq!(term.live_lines(), wanted, "{meanwhile:?}");
    }
}

#[test]
fn text_of_the_start_is_stored_once_after_the_window_grew() {
    let mut term = hosted(40, 4);
    term.feed(print(0..12).as_bytes());
    term.resize(grid(40, 8));
    term.feed(print(12..15).as_bytes());
    term.feed(format!("{}{}", ready(), prompt()).as_bytes());
    assert_eq!(texts(&term.blocks()[0]), numbers(0..15));
    term.submit("many");
    term.feed(format!("{}{}", begin("many"), print(0..2_000)).as_bytes());
    term.feed(format!("{}{}", end("0"), prompt()).as_bytes());
    assert_eq!(texts(&term.blocks()[1]), numbers(0..2_000));
}

#[test]
fn a_shell_that_refuses_the_integration_goes_on_as_a_classic_terminal() {
    let refused = mark(MarkerKind::Refused, "");
    let mut term = hosted(40, 4);
    term.feed(format!("{}{refused}PS C:\\> ", print(0..9)).as_bytes());
    assert_eq!(term.phase(), None);
    assert_eq!(term.row_text(3), "PS C:\\>");
    assert_eq!(term.take_markers().len(), 1);
    let mut term = started(40, 4);
    term.feed(refused.as_bytes());
    assert_eq!(term.phase(), Some(Phase::Idle));
}

#[test]
fn every_read_size_gives_the_same_blocks() {
    let mut bytes = format!("{}{}", ready(), prompt());
    for (index, code) in [0, 1, -1_073_741_510].into_iter().enumerate() {
        bytes.push_str(&begin(&format!("command {index}")));
        bytes.push_str(&print(0..7));
        bytes.push_str("\x1b[?1049h\x1b[2Jfull ñ🙂\x1b[?1049l");
        bytes.push_str(&print(7..12));
        bytes.push_str(&end(&code.to_string()));
        bytes.push_str(&prompt());
    }
    let bytes = bytes.as_bytes();
    let summary = |size: usize| {
        let mut term = hosted(20, 4);
        for part in bytes.chunks(size) {
            term.feed(part);
        }
        term.blocks()
            .iter()
            .map(|block| {
                (
                    block.info.command.clone(),
                    block.info.exit,
                    block.lines.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    let whole = summary(bytes.len());
    assert_eq!(whole.len(), 3);
    assert_eq!(whole[2].1, Some(-1_073_741_510));
    for size in 1..40 {
        assert_eq!(summary(size), whole, "{size}");
    }
}

#[test]
fn a_size_that_comes_while_the_screen_is_emptied_leaves_no_empty_line() {
    let started_line = format!("dir\r\n{}", begin("dir"));
    for cut in 0..started_line.len() {
        let (before, after) = started_line.as_bytes().split_at(cut);
        for (columns, rows) in [(60, 12), (20, 4), (100, 6)] {
            let mut term = started(40, 6);
            assert!(term.submit("dir"));
            term.feed(before);
            term.resize(grid(columns, rows));
            term.feed(after);
            term.feed(format!("out\r\n{}{}", end("0"), prompt()).as_bytes());
            assert_eq!(
                term.blocks().iter().map(texts).collect::<Vec<_>>(),
                [["out"]],
                "{cut} {columns}x{rows}"
            );
        }
    }
}

#[test]
fn random_sizes_lose_repeat_and_mix_no_text_of_a_block() {
    let mut random = 7u32;
    let mut below = |limit: u16| {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        u16::try_from((random >> 16) % u32::from(limit)).unwrap()
    };
    let mut term = started(40, 6);
    for command in 0..200 {
        let name = format!("command {command}");
        assert!(term.submit(&name));
        term.feed(begin(&name).as_bytes());
        let lines: Vec<String> = (0..1 + below(30))
            .map(|line| format!("{line}") + &"-漢".repeat(below(40).into()))
            .collect();
        let text = lines.join("\n");
        let mut rest = text.as_str();
        while !rest.is_empty() {
            let cut = rest.char_indices().nth(1 + usize::from(below(300)));
            let (now, later) = rest.split_at(cut.map_or(rest.len(), |(at, _)| at));
            term.feed(now.replace('\n', "\r\n").as_bytes());
            rest = later;
            let full = below(5) == 0;
            if full {
                term.feed(b"\x1b[?1049h\x1b[Hfull");
            }
            for _ in 0..below(4) {
                term.resize(grid(2 + below(90), 1 + below(30)));
            }
            if below(2) == 0 {
                term.feed(QUESTION.as_bytes());
                let answer = String::from_utf8(term.take_replies()).unwrap();
                if below(2) == 0 {
                    term.resize(grid(2 + below(90), 1 + below(30)));
                }
                term.feed(answer.replace('R', "H").as_bytes());
            }
            if full {
                term.feed(b"\x1b[?1049l");
            }
        }
        if below(2) == 0 {
            term.feed(format!("\r\x1b[{}A", 1 + below(30)).as_bytes());
            for _ in 0..1 + below(4) {
                term.resize(grid(2 + below(90), 1 + below(30)));
            }
        }
        term.feed(format!("\r\n{}{}", end("0"), prompt()).as_bytes());
        let blocks = term.blocks();
        assert_eq!(blocks.len(), command + 1);
        assert_eq!(texts(&blocks[command]), lines, "{command}");
    }
}

#[test]
fn a_line_that_was_read_has_its_block_before_the_shell_tells_its_start() {
    let taken = taken();
    let cases = [
        (
            "(sub)",
            "",
            "Go on? yes\r\n",
            late("(sub)"),
            "",
            "Go on? yes",
        ),
        ("echo a", "", "", begin("echo a"), "a\r\n", "a"),
        (
            "(sub); echo b",
            "",
            "a\r\n",
            begin("echo b"),
            "b\r\n",
            "a b",
        ),
        ("!!", "echo a\r\n", "", begin("echo a"), "a\r\n", "a"),
        ("!!", "(sub)\r\n", "a\r\n", late("(sub)"), "", "a"),
    ];
    for (text, made, before, told, after, output) in cases {
        let mut term = started(40, 6);
        assert!(term.submit(text));
        term.feed(format!("{text}\r\n{made}{taken}{before}").as_bytes());
        let (info, _) = term.running_block().unwrap();
        assert_eq!(
            (info.command.as_str(), info.cwd.as_str()),
            (text, "C:\\work")
        );
        std::thread::sleep(Duration::from_millis(20));
        term.feed(format!("{told}{after}{}{}", end("0"), prompt()).as_bytes());
        let [block] = term.blocks() else {
            panic!("{text}: {:#?}", term.blocks());
        };
        assert_eq!(
            (block.info.command.as_str(), texts(block).join(" ").as_str()),
            (text, output)
        );
        assert!(block.info.duration.unwrap() >= Duration::from_millis(20));
        assert!(term.editing());
    }
}

#[test]
fn a_block_that_began_early_keeps_its_first_lines_when_they_leave_the_screen() {
    let count = |rows: usize| -> Vec<String> { (1..=rows).map(|row| row.to_string()).collect() };
    for (text, told, rows, screen) in [
        ("(seq 1 60; sleep 1)", late("(seq 1 60; sleep 1)"), 60, ""),
        ("(seq 1 60); echo done", begin("echo done"), 60, ""),
        ("(seq 1 5000)", late("(seq 1 5000)"), 5_000, ""),
        (
            "(seq 1 60; vim x)",
            late("(seq 1 60; vim x)"),
            60,
            "\x1b[?1049h~\x1b[?1049l",
        ),
    ] {
        for size in [None, Some(grid(30, 6))] {
            let mut term = started(40, 6);
            assert!(term.submit(text));
            term.feed(format!("{text}\r\n{}", taken()).as_bytes());
            let lines = count(rows);
            term.feed(format!("{}\r\n{screen}", lines.join("\r\n")).as_bytes());
            if let Some(size) = size {
                term.resize(size);
            }
            term.feed(format!("{told}{}{}", end("0"), prompt()).as_bytes());
            let [block] = term.blocks() else {
                panic!("{text}: {:#?}", term.blocks());
            };
            assert_eq!(texts(block), lines, "{text} {size:?}");
        }
    }
}
