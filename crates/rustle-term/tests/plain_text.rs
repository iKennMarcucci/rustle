#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use rustle_term::{ScrollTarget, Terminal};
use support::terminal;

const SEEDS: u64 = 60;
const PIECES: usize = 400;

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(limit).unwrap()).unwrap()
    }

    fn pick<'a>(&mut self, texts: &[&'a str]) -> &'a str {
        texts[self.below(texts.len())]
    }
}

fn piece(random: &mut Random) -> String {
    let (few, many) = (1 + random.below(9), random.below(90));
    match random.below(24) {
        0..=7 => "plain words ".repeat(few),
        8 => "x".repeat(many),
        9 => random.pick(&["\t", "\t\tindented ", "a\tb"]).to_string(),
        10 => "漢字 ñandú é 🙂 ".to_string(),
        11 => random
            .pick(&["\u{8}", "\u{7}", "\u{b}", "\u{7f}", "\u{85}"])
            .to_string(),
        12 => format!("\x1b[{}m", random.below(50)),
        13 => format!(
            "\x1b[{few}{}",
            random.pick(&["G", "A", "B", "C", "D", "b", "X", "P", "@"])
        ),
        14 => format!("\x1b[{few};{many}H"),
        15 => random
            .pick(&["\x1b[4h", "\x1b[4l", "\x1b[20h", "\x1b[20l"])
            .to_string(),
        16 => random
            .pick(&["\x1b[?7l", "\x1b[?7h", "\x1b[?7h", "\x1b[?6h", "\x1b[?6l"])
            .to_string(),
        17 => random
            .pick(&["\x1b(0", "\x1b(B", "\x1b)0", "\x0e", "\x0f", "\x1b)B"])
            .to_string(),
        18 => format!("\x1b[{few};{}r", few + 1 + random.below(9)),
        19 => random
            .pick(&["\x1b[r", "\x1b[K", "\x1b[J", "\x1b[2K", "\x1b[L", "\x1b[M"])
            .to_string(),
        20 => random
            .pick(&[
                "\x1b]8;;https://a.example\x07",
                "\x1b]8;;\x07",
                "\x1b]2;a title\x07",
                "\x1b]2;another\x1b\\",
                "\x1bPnothing\x1b\\",
                "\x1b[4:3m\x1b[58:5:9m",
                "\x1b[m",
            ])
            .to_string(),
        21 => random
            .pick(&[
                "\x1b[?2026h",
                "\x1b[?2026l",
                "\x1b7",
                "\x1b8",
                "\x1bM",
                "\x1bH",
                "\x1b[3g",
            ])
            .to_string(),
        _ => "\r\n".repeat(1 + random.below(3)),
    }
}

fn shown(term: &mut Terminal) -> String {
    let mut shown = format!("{:?}{:?}", term.cursor_position(), term.live_lines());
    for target in [
        ScrollTarget::Bottom,
        ScrollTarget::PageUp,
        ScrollTarget::Top,
    ] {
        term.scroll(target);
        shown += &format!("{:?}", term.snapshot(None).rows);
    }
    term.scroll(ScrollTarget::Bottom);
    shown
}

#[test]
fn text_read_at_once_looks_like_the_same_text_read_byte_by_byte() {
    for seed in 1..=SEEDS {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let (columns, rows) = (5 + random.below(60), 3 + random.below(12));
        let size = |count: usize| u16::try_from(count).unwrap();
        let mut whole = terminal(size(columns), size(rows));
        let mut bytes = terminal(size(columns), size(rows));
        if seed % 2 == 0 {
            whole.start_process_block("text", "/");
            bytes.start_process_block("text", "/");
        }
        let output: String = (0..PIECES).map(|_| piece(&mut random)).collect();
        let mut rest = output.as_bytes();
        while !rest.is_empty() {
            let count = (1 + random.below(600)).min(rest.len());
            let (read, next) = rest.split_at(count);
            whole.feed(read);
            read.iter().for_each(|byte| bytes.feed(&[*byte]));
            assert_eq!(shown(&mut whole), shown(&mut bytes), "seed {seed}");
            rest = next;
        }
        whole.finish();
        bytes.finish();
        assert_eq!(whole.blocks().len(), bytes.blocks().len());
        for (one, other) in whole.blocks().iter().zip(bytes.blocks()) {
            assert_eq!(one.lines, other.lines, "seed {seed}");
        }
    }
}
