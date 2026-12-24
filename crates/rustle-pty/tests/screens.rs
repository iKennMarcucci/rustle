#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/console_host.rs"]
mod console_host;
#[path = "support/screen_probe.rs"]
#[allow(unsafe_code)]
mod screen_probe;
#[path = "support/screens.rs"]
mod screens;

use std::fmt::Write;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use screens::{Event, Screens};

const PANES: u64 = 12;
const KINDS: [&str; 6] = ["lines", "read", "prints", "busy", "alternate", "edits"];
const WORDS: [&str; 12] = [
    "a",
    "of",
    "row",
    "line",
    "text",
    "words",
    "folder",
    "resize",
    "console",
    "terminal",
    "history",
    "characters",
];
const WIDE: [&str; 6] = ["漢字", "かな", "한글", "ñandú", "🙂", "€"];

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }

    fn between(&mut self, low: u16, high: u16) -> u16 {
        low + u16::try_from(self.below(u64::from(high - low) + 1)).unwrap()
    }

    fn one_in(&mut self, times: u64) -> bool {
        self.below(times) == 0
    }

    fn pick<'a>(&mut self, words: &[&'a str]) -> &'a str {
        words[usize::try_from(self.below(words.len() as u64)).unwrap()]
    }
}

#[derive(Clone, Copy)]
struct Style {
    wide: bool,
    tabs: bool,
    colours: bool,
}

fn row(random: &mut Random, cells: usize, style: Style) -> String {
    let mut text = String::new();
    let mut used = 0;
    while used < cells {
        let word = if style.wide && random.one_in(4) {
            random.pick(&WIDE)
        } else {
            random.pick(&WORDS)
        };
        if style.tabs && random.one_in(6) {
            text.push('\t');
            used += 8;
            continue;
        }
        if style.colours && random.one_in(5) {
            let _ = write!(text, "\x1b[{}m", random.pick(&["31", "44", "7", "0", "0"]));
        }
        for letter in word.chars().chain([' ']) {
            let width = match u32::from(letter) {
                0x1100.. if letter != '€' => 2,
                _ => 1,
            };
            if used + width > cells {
                used = cells;
                break;
            }
            text.push(letter);
            used += width;
        }
    }
    if style.colours {
        text.push_str("\x1b[m");
    }
    text
}

fn lines(random: &mut Random, count: u16, columns: u16, style: Style) -> String {
    (0..count)
        .map(|_| {
            let cells = match random.below(8) {
                0 => 0,
                1 => columns,
                2 => columns * 2,
                3..=5 => random.between(1, columns),
                _ => random.between(columns, columns * 3),
            };
            row(random, cells.into(), style) + "\r\n"
        })
        .collect()
}

fn prompt(random: &mut Random, columns: u16) -> String {
    let cells = match random.below(6) {
        0 => 1,
        1 => columns - 1,
        2 => columns,
        3 => random.between(columns, columns * 2),
        _ => random.between(2, columns),
    };
    let folder: String = "C:\\"
        .chars()
        .chain("Users\\somebody\\a long folder\\".chars().cycle())
        .take(usize::from(cells) - 1)
        .collect();
    folder + ">"
}

fn next_size(random: &mut Random, (columns, rows): (u16, u16)) -> (u16, u16) {
    let less = |random: &mut Random, count: u16, least: u16| {
        let change = random.between(1, (count / 2).max(1));
        count.saturating_sub(change).max(least)
    };
    match random.below(6) {
        0 | 1 => (less(random, columns, 12), rows),
        2 => (columns + random.between(1, columns), rows),
        3 => (columns, less(random, rows, 3)),
        4 => (columns, rows + random.between(1, rows)),
        _ => (random.between(12, 120), random.between(3, 40)),
    }
}

fn apply(screens: &mut Screens, size: (u16, u16)) {
    screens.resize(size);
    screens.wait_size(size);
}

fn play(screens: &mut Screens, random: &mut Random, kind: &str, start: (u16, u16)) -> (u16, u16) {
    let mut size = start;
    let style = Style {
        wide: random.one_in(3),
        tabs: random.one_in(5),
        colours: random.one_in(4),
    };
    let count = random.between(0, size.1 * 2);
    let mut text = lines(random, count, size.0, style);
    text.push_str(&prompt(random, size.0));
    screens.print(text.as_bytes());
    screens.host();
    match kind {
        "read" => {
            screens.read_line();
            for _ in 0..random.between(1, 4) {
                let typed = random.between(0, size.0);
                if !random.one_in(3) {
                    let keys: String = "typed text ".chars().cycle().take(typed.into()).collect();
                    screens.press(&keys);
                    thread::sleep(Duration::from_millis(60));
                    screens.host();
                }
                size = next_size(random, size);
                apply(screens, size);
                screens.press("x");
                thread::sleep(Duration::from_millis(60));
                screens.host();
            }
            screens.press("\r");
            screens.wait_for("\x1b]7778;line\x07");
            screens.host();
        }
        "busy" => {
            let (count, pause) = (random.between(20, 200), random.between(0, 4));
            screens.count(count, pause);
            for _ in 0..random.between(1, 6) {
                thread::sleep(Duration::from_millis(random.below(60)));
                size = next_size(random, size);
                screens.resize(size);
            }
            screens.wait_size(size);
            screens.wait_for("\x1b]7778;counted\x07");
            screens.host();
        }
        "alternate" => {
            screens.print(b"\r\n\x1b[?1049h\x1b[2J\x1b[Hfull screen");
            for _ in 0..random.between(1, 3) {
                size = next_size(random, size);
                apply(screens, size);
                screens.host();
            }
            screens.print(b"\x1b[?1049l");
            screens.host();
            screens.print(prompt(random, size.0).as_bytes());
            screens.host();
        }
        _ => {
            for _ in 0..random.between(1, 5) {
                size = next_size(random, size);
                apply(screens, size);
                screens.host();
                if kind == "prints" {
                    let count = random.between(0, 6);
                    let text = lines(random, count, size.0, style);
                    screens.print(format!("\r\n{text}{}", prompt(random, size.0)).as_bytes());
                    screens.host();
                }
                if kind == "edits" {
                    let (x, y) = (random.between(1, size.0), random.between(1, size.1));
                    let erase = random.pick(&["\x1b[K", "\x1b[J", "\x1b[1K", "", "\n", "\x1b[L"]);
                    let cells = random.between(0, size.0).into();
                    let text = row(random, cells, style);
                    screens.print(format!("\x1b[{y};{x}H{erase}{text}").as_bytes());
                    screens.host();
                }
            }
        }
    }
    size
}

fn written(events: &[Event]) -> String {
    let mut text = String::new();
    let mut output = Vec::new();
    for event in events {
        if let Event::Out(bytes) = event {
            output.extend_from_slice(bytes);
            continue;
        }
        flush(&mut output, &mut text);
        let _ = match event {
            Event::Out(_) => Ok(()),
            Event::Size(columns, rows) => writeln!(text, "size {columns} {rows}"),
            Event::View(view, asked) => writeln!(
                text,
                "view {} {} {} {}",
                view.cursor.0,
                view.cursor.1,
                u8::from(*asked),
                view.rows.join("\n").trim_end().escape_default()
            ),
        };
    }
    flush(&mut output, &mut text);
    text
}

fn flush(output: &mut Vec<u8>, text: &mut String) {
    let bytes = std::mem::take(output);
    if !bytes.is_empty() {
        let _ = writeln!(
            text,
            "out {}",
            String::from_utf8_lossy(&bytes).escape_default()
        );
    }
}

#[test]
fn probe_entry() {
    screen_probe::run();
}

#[test]
#[ignore = "records what the console host does with its screen"]
fn record_changes_of_size() {
    let folder = PathBuf::from(std::env::var_os("RUSTLE_RECORDINGS").expect("where to record"));
    let cases: u64 = std::env::var("RUSTLE_CASES").map_or(20, |text| text.parse().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let panes: Vec<_> = (0..PANES)
        .map(|pane| {
            let folder = folder.clone();
            thread::spawn(move || {
                let mut size = (80, 24);
                let mut screens = Screens::open(size);
                let mut text = String::new();
                for case in 0..cases {
                    let seed = pane * cases + case + 1;
                    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
                    random.below(2);
                    let start = (random.between(20, 120), random.between(4, 40));
                    let kind = KINDS[usize::try_from(case % KINDS.len() as u64).unwrap()];
                    apply(&mut screens, start);
                    screens.start_over(start);
                    size = play(&mut screens, &mut random, kind, start);
                    let _ = writeln!(text, "case {seed} {kind} {} {}", start.0, start.1);
                    text.push_str(&written(&screens.take_events()));
                }
                std::fs::write(folder.join(format!("pane-{pane}.txt")), text).unwrap();
                size
            })
        })
        .collect();
    for pane in panes {
        pane.join().unwrap();
    }
}
