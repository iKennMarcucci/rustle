#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/console_host.rs"]
mod console_host;
#[path = "support/random.rs"]
mod random;
#[path = "support/screen_probe.rs"]
#[allow(unsafe_code)]
mod screen_probe;
#[path = "support/screens.rs"]
mod screens;

use std::fmt::Write as _;
use std::fs::File;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use random::{Random, rounds};
use screens::{Event, Screens};

const RECORDED_PANES: u64 = 12;
const PANES: u64 = 4;
const WIDEST: u16 = 300;
const EXACT: [&str; 5] = ["lines", "read", "prints", "burst", "alternate"];
const KINDS: [&str; 10] = [
    "lines",
    "read",
    "prints",
    "busy",
    "alternate",
    "edits",
    "read",
    "burst",
    "saved",
    "region",
];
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

impl Random {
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
        if style.tabs && used % 8 < 7 && used + 8 < cells.min(20) && random.one_in(3) {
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
                3..=5 => random.between(1..=columns),
                _ => random.between(columns..=columns * 3),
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
        3 => random.between(columns..=columns * 2),
        _ => random.between(2..=columns),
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
        let change = random.between(1..=(count / 2).max(1));
        count.saturating_sub(change).max(least)
    };
    match random.below(6) {
        0 | 1 => (less(random, columns, 12), rows),
        2 => ((columns + random.between(1..=columns)).min(WIDEST), rows),
        3 => (columns, less(random, rows, 3)),
        4 => (columns, rows + random.between(1..=rows)),
        _ => (random.between(12..=120), random.between(3..=40)),
    }
}

fn apply(screens: &mut Screens, size: (u16, u16)) {
    screens.resize(size);
    screens.wait_size(size);
}

fn read(
    screens: &mut Screens,
    random: &mut Random,
    mut size: (u16, u16),
    sizes: u16,
) -> (u16, u16) {
    screens.read_line();
    for _ in 0..random.between(1..=4) {
        let typed = random.between(0..=size.0 * 2);
        if !random.one_in(3) {
            let keys: String = "typed text ".chars().cycle().take(typed.into()).collect();
            screens.press(&keys);
            if random.one_in(4) {
                screens.press(&"\x1b[D".repeat(random.between(1..=typed.max(1)).into()));
            }
            thread::sleep(Duration::from_millis(60));
            screens.compare();
        }
        for _ in 0..random.between(1..=sizes) {
            size = next_size(random, size);
            screens.resize(size);
            thread::sleep(Duration::from_millis(random.below(20)));
        }
        screens.wait_size(size);
        thread::sleep(Duration::from_millis(30));
        screens.compare();
        screens.press("x");
        thread::sleep(Duration::from_millis(60));
        screens.compare();
    }
    screens.press("\r");
    screens.wait_for("\x1b]7778;line\x07");
    screens.compare();
    size
}

fn busy(screens: &mut Screens, random: &mut Random, mut size: (u16, u16)) -> (u16, u16) {
    let (count, pause) = (random.between(20..=200), random.between(0..=4));
    screens.count(count, pause);
    for _ in 0..random.between(1..=6) {
        thread::sleep(Duration::from_millis(random.below(60)));
        size = next_size(random, size);
        screens.resize(size);
    }
    screens.wait_size(size);
    screens.wait_for("\x1b]7778;counted\x07");
    screens.compare();
    screens.print(format!("\r\n{}", prompt(random, size.0)).as_bytes());
    screens.compare();
    size
}

fn alternate(
    screens: &mut Screens,
    random: &mut Random,
    mut size: (u16, u16),
    style: Style,
) -> (u16, u16) {
    screens.print(b"\r\n\x1b[?1049h\x1b[2J\x1b[H");
    for _ in 0..random.between(1..=3) {
        let count = random.between(0..=size.1);
        let mut text = lines(random, count, size.0, style);
        let (x, y) = (random.between(1..=size.0), random.between(1..=size.1));
        let _ = write!(text, "\x1b[{y};{x}Hfull");
        screens.print(text.as_bytes());
        screens.compare();
        size = next_size(random, size);
        apply(screens, size);
        screens.compare();
    }
    screens.print(b"\x1b[?1049l");
    screens.compare();
    screens.print(prompt(random, size.0).as_bytes());
    screens.compare();
    size
}

fn after(random: &mut Random, kind: &str, size: (u16, u16), style: Style) -> Option<String> {
    let place = format!(
        "\x1b[{};{}H",
        random.between(1..=size.1),
        random.between(1..=size.0)
    );
    match kind {
        "prints" => {
            let count = random.between(0..=6);
            let start = random.pick(&["\r\n", "", " "]);
            let text = lines(random, count, size.0, style);
            Some(format!("{start}{text}{}", prompt(random, size.0)))
        }
        "edits" => {
            let erase = random.pick(&["\x1b[K", "\x1b[J", "\x1b[1K", "", "\n", "\x1b[L\r"]);
            let cells = random.between(0..=size.0).into();
            Some(format!("{place}{erase}{}", row(random, cells, style)))
        }
        "saved" => Some("\x1b8back".to_string()),
        "region" => Some(format!(
            "{place}{}",
            lines(random, size.1 / 2, size.0, style)
        )),
        _ => None,
    }
}

fn play(
    screens: &mut Screens,
    random: &mut Random,
    kind: &str,
    start: (u16, u16),
    style: Style,
) -> (u16, u16) {
    let mut size = start;
    let count = random.between(0..=size.1 * 2);
    let mut text = lines(random, count, size.0, style);
    if kind == "saved" {
        text.push_str("\x1b7");
        let count = random.between(0..=5);
        text.push_str(&lines(random, count, size.0, style));
    }
    text.push_str(&prompt(random, size.0));
    if kind == "region" {
        let bottom = random.between(2..=size.1);
        let top = random.between(1..=bottom - 1);
        let _ = write!(text, "\x1b7\x1b[{top};{bottom}r\x1b8");
    }
    screens.print(text.as_bytes());
    screens.compare();
    match kind {
        "read" => return read(screens, random, size, 1),
        "burst" => return read(screens, random, size, 6),
        "busy" => return busy(screens, random, size),
        "alternate" => return alternate(screens, random, size, style),
        _ => {}
    }
    for _ in 0..random.between(1..=5) {
        size = next_size(random, size);
        apply(screens, size);
        screens.compare();
        if let Some(text) = after(random, kind, size, style) {
            screens.print(text.as_bytes());
            screens.compare();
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
            Event::Views { host, asked, .. } => writeln!(
                text,
                "view {} {} {} {}",
                host.cursor.0,
                host.cursor.1,
                u8::from(*asked),
                host.rows.join("\n").trim_end().escape_default()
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

fn case(screens: &mut Screens, seed: u64, kind: &str, with_tabs: bool) -> ((u16, u16), Vec<Event>) {
    let mut random = Random::new(seed);
    let start = (random.between(20..=120), random.between(4..=40));
    let style = Style {
        wide: random.one_in(3),
        tabs: random.one_in(5) && with_tabs,
        colours: random.one_in(4),
    };
    apply(screens, start);
    screens.start_over(start);
    play(screens, &mut random, kind, start, style);
    (start, screens.take_events())
}

fn in_panes(count: u64, work: impl Fn(u64, &mut Screens) + Sync) {
    thread::scope(|scope| {
        for pane in 0..count {
            let work = &work;
            scope.spawn(move || work(pane, &mut Screens::open((80, 24))));
        }
    });
}

#[test]
fn both_screens_stay_equal_through_changes_of_size() {
    let changes = AtomicUsize::new(0);
    let differences = Mutex::new(Vec::new());
    in_panes(PANES, |pane, screens| {
        for round in 0..rounds() {
            for (index, kind) in EXACT.into_iter().enumerate() {
                let seed = 1 + (round * PANES + pane) * EXACT.len() as u64 + index as u64;
                let (start, events) = case(screens, seed, kind, false);
                let sizes = events
                    .iter()
                    .filter(|event| matches!(event, Event::Size(..)));
                changes.fetch_add(sizes.count(), Ordering::Relaxed);
                let different = events.iter().find_map(|event| match event {
                    Event::Views { host, own, .. } if own != host => Some((host, own)),
                    _ => None,
                });
                if let Some((host, own)) = different {
                    differences.lock().unwrap().push(format!(
                        "{seed} {kind} {start:?}\n{host:?}\n{own:?}\n{}",
                        written(&events)
                    ));
                }
            }
        }
    });
    let cases = rounds() * PANES * EXACT.len() as u64;
    let differences = differences.into_inner().unwrap();
    println!(
        "{cases} cases with {} changes of size, {} differ",
        changes.into_inner(),
        differences.len()
    );
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
#[ignore = "records what the console host does with its screen"]
fn record_changes_of_size() {
    let folder = PathBuf::from(std::env::var_os("RUSTLE_RECORDINGS").expect("where to record"));
    let first: u64 = std::env::var("RUSTLE_SEED").map_or(1, |text| text.parse().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    in_panes(RECORDED_PANES, |pane, screens| {
        let mut file = File::create(folder.join(format!("pane-{pane}.txt"))).unwrap();
        for index in 0..rounds() {
            let seed = first + pane * rounds() + index;
            let kind = KINDS[usize::try_from(index % KINDS.len() as u64).unwrap()];
            println!("pane {pane} case {seed} {kind}");
            let (start, events) = case(screens, seed, kind, true);
            writeln!(file, "case {seed} {kind} {} {}", start.0, start.1).unwrap();
            file.write_all(written(&events).as_bytes()).unwrap();
        }
    });
}
