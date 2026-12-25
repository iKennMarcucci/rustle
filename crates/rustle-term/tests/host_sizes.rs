#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use rustle_term::{Row, ScreenOwner, ScrollTarget, SelectionKind, Side, Terminal, ViewportPoint};
use support::{grid, palette, terminal};

const RECORDED: &str = include_str!("fixtures/host-sizes.txt");
const VIEWS: usize = 350;

type View = ((u16, u16), Vec<String>);

fn hosted(columns: u16, rows: u16, text: &str) -> Terminal {
    let mut term = terminal(columns, rows).with_owner(ScreenOwner::Host);
    term.feed(text.as_bytes());
    term
}

fn row_text(row: &Row) -> String {
    let mut text = String::new();
    let mut next = 0;
    for run in &row.text {
        text.extend(std::iter::repeat_n(
            ' ',
            usize::from(run.column.saturating_sub(next)),
        ));
        text.push_str(&run.text);
        next = run.column + run.cells;
    }
    text.trim_end().to_string()
}

fn shown(term: &mut Terminal) -> View {
    let cursor = term.cursor_position();
    let rows = term.snapshot(None).rows;
    let mut rows: Vec<String> = rows.iter().map(row_text).collect();
    while rows.last().is_some_and(String::is_empty) {
        rows.pop();
    }
    ((cursor.column, cursor.row), rows)
}

fn view(cursor: (u16, u16), rows: &[&str]) -> View {
    (cursor, rows.iter().map(|row| (*row).to_string()).collect())
}

fn everything(term: &mut Terminal) -> String {
    term.select_all();
    let text = term.selected_text().unwrap_or_default();
    term.clear_selection();
    text
}

fn unescaped(text: &str) -> String {
    let mut plain = String::new();
    let mut letters = text.chars();
    while let Some(letter) = letters.next() {
        if letter != '\\' {
            plain.push(letter);
            continue;
        }
        match letters.next().unwrap() {
            'r' => plain.push('\r'),
            'n' => plain.push('\n'),
            't' => plain.push('\t'),
            'u' => {
                let code: String = letters
                    .by_ref()
                    .skip(1)
                    .take_while(|letter| *letter != '}')
                    .collect();
                plain.push(char::from_u32(u32::from_str_radix(&code, 16).unwrap()).unwrap());
            }
            other => plain.push(other),
        }
    }
    plain
}

fn as_the_host_tells(text: &str) -> String {
    text.chars()
        .map(|letter| match u32::from(letter) {
            0x10000.. => char::REPLACEMENT_CHARACTER,
            9 => ' ',
            _ => letter,
        })
        .collect()
}

#[test]
fn every_recorded_change_of_size_leaves_what_the_host_showed() {
    let mut views = 0;
    for case in RECORDED.split("case ").skip(1) {
        let mut events = case.lines();
        let name = events.next().unwrap();
        let numbers = |words: &str| -> Vec<u16> {
            words
                .split(' ')
                .map_while(|word| word.parse().ok())
                .collect()
        };
        let start = numbers(name.splitn(3, ' ').last().unwrap());
        let mut term = hosted(start[0], start[1], "");
        for event in events {
            let (what, rest) = event.split_once(' ').unwrap();
            match what {
                "out" => {
                    term.feed(unescaped(rest).as_bytes());
                    term.take_replies();
                }
                "size" => {
                    let size = numbers(rest);
                    term.resize(grid(size[0], size[1]));
                }
                _ => {
                    let mut words = rest.splitn(4, ' ');
                    let mut number = || words.next().unwrap().parse::<u16>().unwrap();
                    let cursor = (number(), number());
                    let rows = unescaped(words.last().unwrap_or_default());
                    let (place, own) = shown(&mut term);
                    assert_eq!(place, cursor, "{name}, view {views}");
                    assert_eq!(
                        as_the_host_tells(&own.join("\n")),
                        rows,
                        "{name}, view {views}"
                    );
                    views += 1;
                }
            }
        }
    }
    assert!(views >= VIEWS, "{views}");
}

#[test]
fn a_prompt_stays_in_its_place_when_the_window_gets_narrower() {
    let mut term = hosted(30, 8, "first\r\n\r\nC:\\a folder\\with a long name>");
    term.resize(grid(12, 8));
    let rows = ["first", "", "C:\\a folder\\", "with a long", "name>"];
    assert_eq!(shown(&mut term), view((5, 4), &rows));
    assert_eq!(term.live_extent().history, 0);
    term.feed(b"\x1b[5;6Hd");
    term.feed(b"ir");
    assert_eq!(
        shown(&mut term),
        view(
            (8, 4),
            &["first", "", "C:\\a folder\\", "with a long", "name>dir"]
        )
    );
}

#[test]
fn rows_leave_at_the_top_only_when_the_window_is_full() {
    let mut term = hosted(10, 4, "0123456789\r\nabcdefghij\r\n>");
    term.resize(grid(5, 4));
    assert_eq!(
        shown(&mut term),
        view((1, 3), &["56789", "abcde", "fghij", ">"])
    );
    assert_eq!(term.live_extent().history, 1);
    assert_eq!(everything(&mut term), "0123456789\nabcdefghij\n>");
}

#[test]
fn a_higher_window_shows_no_row_of_the_history_again() {
    let text: String = (0..9).map(|row| format!("row {row}\r\n")).collect();
    let mut term = hosted(10, 4, &text);
    let before = shown(&mut term);
    term.resize(grid(10, 9));
    assert_eq!(shown(&mut term), before);
    assert_eq!(term.live_extent().history, 6);
    term.resize(grid(10, 2));
    assert_eq!(shown(&mut term), view((0, 1), &["row 8"]));
    let rows: Vec<String> = (0..9).map(|row| format!("row {row}")).collect();
    assert_eq!(everything(&mut term), rows.join("\n"));
}

#[test]
fn a_wider_window_joins_lines_from_the_top() {
    let mut term = hosted(5, 6, "0123456789abc\r\n\r\nline\r\n>");
    term.resize(grid(10, 6));
    assert_eq!(
        shown(&mut term),
        view((1, 4), &["0123456789", "abc", "", "line", ">"])
    );
}

#[test]
fn a_cursor_behind_a_full_row_goes_to_the_next_one() {
    let mut term = hosted(10, 4, "abcde");
    term.resize(grid(5, 4));
    assert_eq!(shown(&mut term), view((0, 1), &["abcde"]));
    let mut term = hosted(5, 4, "abcde");
    term.resize(grid(5, 6));
    term.feed(b"f");
    assert_eq!(shown(&mut term), view((4, 0), &["abcdf"]));
}

#[test]
fn a_wide_character_stays_whole_at_the_edge() {
    let mut term = hosted(10, 4, "abc漢字かな");
    term.resize(grid(4, 6));
    assert_eq!(shown(&mut term), view((0, 3), &["abc", "漢字", "かな"]));
    term.resize(grid(9, 6));
    assert_eq!(shown(&mut term), view((2, 1), &["abc漢字か", "な"]));
}

#[test]
fn the_cursor_s_row_goes_to_the_bottom_when_the_text_below_it_is_cut() {
    let mut term = hosted(8, 3, "one\r\ntwo\r\n12345678\x1b[H");
    term.resize(grid(4, 3));
    assert_eq!(shown(&mut term), view((0, 2), &["two", "1234", "one"]));
}

#[test]
fn a_line_the_host_writes_again_moves_the_rows_to_its_place() {
    let mut term = hosted(20, 4, "one\r\ntwo\r\nask>typed text");
    term.resize(grid(10, 4));
    assert_eq!(
        shown(&mut term).1,
        ["one", "two", "ask>typed", "text"].map(str::to_string)
    );
    term.feed(b"\x1b[1;5H\x1b[J\x1b[1;5Htyped text\x1b[K\x1b[2;5H");
    assert_eq!(shown(&mut term), view((4, 1), &["ask>typed", "text"]));
    assert_eq!(everything(&mut term), "one\ntwo\nask>typed text");
}

#[test]
fn a_line_written_again_for_an_earlier_size_is_left_out() {
    let mut term = hosted(20, 4, "ask>typed");
    term.resize(grid(6, 4));
    term.resize(grid(20, 4));
    term.feed(b"\x1b[1;5H\x1b[J\x1b[1;5Htyped\x1b[2;4H");
    assert_eq!(shown(&mut term), view((9, 0), &["ask>typed"]));
    term.feed(b"\x1b[1;5H\x1b[J\x1b[1;5Htyped\x1b[1;10H");
    assert_eq!(shown(&mut term), view((9, 0), &["ask>typed"]));
}

#[test]
fn a_full_screen_program_leaves_the_prompt_as_one_change_of_size_would() {
    let mut term = hosted(12, 6, "0123456789\r\nabcdefghij\r\n>\x1b[?1049h\x1b[Htop");
    for columns in [4, 9, 5] {
        term.resize(grid(columns, 6));
    }
    assert_eq!(shown(&mut term), view((3, 0), &["top"]));
    term.feed(b"\x1b[?1049l");
    assert_eq!(
        shown(&mut term),
        view((1, 2), &["01234", "56789", "abcde", "fghij", ">"])
    );
    assert_eq!(everything(&mut term), "0123456789\nabcdefghij\n>");
}

#[test]
fn a_scrolled_view_and_a_selection_stay_on_their_text() {
    let text: String = (0..20).map(|row| format!("row {row}\r\n")).collect();
    let mut term = hosted(10, 6, &text);
    term.scroll(ScrollTarget::Lines(8));
    let top = shown(&mut term).1[0].clone();
    let point = |column| ViewportPoint { row: 0, column };
    term.start_selection(SelectionKind::Simple, point(0), Side::Left);
    term.extend_selection(point(5), Side::Right);
    let selected = term.selected_text().unwrap();
    for rows in [4, 9, 3, 6] {
        term.resize(grid(10, rows));
        assert_eq!(term.selected_text().unwrap(), selected, "{rows}");
        assert_eq!(shown(&mut term).1[0], top, "{rows}");
    }
    assert_eq!(selected, top);
    term.resize(grid(7, 6));
    assert!(!term.has_selection());
}

fn scrolled(owner: ScreenOwner) -> Terminal {
    let mut term = terminal(40, 10).with_owner(owner);
    for line in 100..400 {
        let text = format!("{line} ").repeat(1 + line % 17);
        term.feed(format!("{text}\r\n").as_bytes());
    }
    term.scroll(ScrollTarget::Lines(150));
    term
}

#[test]
fn a_scrolled_view_keeps_its_lines_when_they_wrap_again() {
    let mut term = scrolled(ScreenOwner::Host);
    let last_line = |term: &mut Terminal| shown(term).1.pop().unwrap()[..3].to_string();
    let line = last_line(&mut term);
    for columns in [20, 84, 12, 16, 100, 40] {
        term.resize(grid(columns, 10));
        assert_eq!(last_line(&mut term), line, "{columns}");
    }
}

#[test]
fn a_scrolled_view_shows_what_it_would_without_a_host() {
    for full in ["", "\x1b[?1049h"] {
        let mut terms = [ScreenOwner::Host, ScreenOwner::Rustle].map(scrolled);
        let mut random = 1u32;
        let mut below = |limit: u32| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            u16::try_from((random >> 16) % limit).unwrap()
        };
        for step in 0..100 {
            let sizes: Vec<_> = (0..=below(3))
                .map(|_| grid(12 + below(80), 1 + below(20)))
                .collect();
            let [host, rustle] = terms.each_mut().map(|term| {
                term.feed(full.as_bytes());
                for size in &sizes {
                    term.resize(*size);
                }
                term.feed(b"\x1b[?1049l");
                shown(term).1
            });
            assert_eq!(host, rustle, "{step} {full:?}");
        }
    }
}

#[test]
fn a_cleared_screen_starts_at_the_top_after_any_size() {
    let text: String = (0..20).map(|row| format!("row {row}\r\n")).collect();
    for (columns, rows) in [(10, 3), (30, 12), (6, 6)] {
        let mut term = hosted(20, 6, &text);
        term.resize(grid(columns, rows));
        term.feed(b"\x1b[H\x1b[2J\x1b[3J\r\nC:\\>");
        assert_eq!(shown(&mut term), view((4, 1), &["", "C:\\>"]));
        term.resize(grid(20, 6));
        assert_eq!(shown(&mut term), view((4, 1), &["", "C:\\>"]));
        assert_eq!(term.live_extent().history, 0);
    }
}

#[test]
fn many_sizes_lose_and_repeat_nothing_in_the_history() {
    for history in [0, 5, 1000] {
        let mut term =
            Terminal::new(grid(40, 10), palette(), history).with_owner(ScreenOwner::Host);
        let mut printed = String::new();
        let mut random = 1u32;
        let mut below = |limit: u32| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            u16::try_from((random >> 16) % limit).unwrap()
        };
        for step in 0..600 {
            let line = format!("<{step}>").repeat(1 + usize::from(below(12)));
            term.feed(format!("{line}\r\n").as_bytes());
            printed.push_str(&line);
            let full = below(4) == 0;
            if full {
                term.feed("\x1b[?1049h\x1b[Hfull 漢字".as_bytes());
            }
            for _ in 0..below(4) {
                term.resize(grid(2 + below(60), 1 + below(20)));
            }
            if full {
                term.feed(b"\x1b[?1049l\x1b[99H\r\n");
            }
            let kept = everything(&mut term).replace('\n', "");
            if history == 1000 {
                assert_eq!(kept, printed, "{step}");
                if step % 5 == 0 {
                    term.clear_buffer();
                    printed.clear();
                }
            } else {
                assert!(printed.ends_with(&kept), "{step}");
            }
        }
    }
}
