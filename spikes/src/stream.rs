use crate::scanner::encode_hex;

pub const NONCE: &str = "0123456789abcdef0123456789abcdef";
const GIT_EVERY: usize = 500;
const WORDS: [&str; 12] = [
    "alpha", "bravo", "ñandú", "漢字", "delta", "épée", "🙂", "golf", "hotel", "índice", "juliet",
    "kilo",
];
const SEQUENCES: [&str; 22] = [
    "\x1b]0;a title\x07",
    "\x1b]133;A\x07",
    "\x1b]633;A\x07",
    "\x1b]8;;https://example.com/\x1b\\link\x1b]8;;\x1b\\",
    "\x1b]52;c;aGk=\x07",
    "\x1b[5 q",
    "\x1b[?2004h\x1b[?2004l",
    "\x1b[?1000h\x1b[?1006h\x1b[?1000l\x1b[?1006l",
    "\x1b[?1049hfull screen\x1b[?1049l",
    "\x1b[?2026hframe\x1b[?2026l",
    "\x1bP+q544e\x1b\\",
    "\x1b_Gi=1;x\x1b\\",
    "\x1b[>1u\x1b[<u",
    "\x1b[?1004h",
    "\x1b[?1004l",
    "\x1b[?9001l",
    "\x1bc",
    "\x1b[3;4Hmoved",
    "\x1b[2K",
    "\x1b[2;9r\x1b[r",
    "\x1b[38;2;10;20;30mtrue colour\x1b[0m",
    "\x1b[?1h\x1b=\x1b[?1l\x1b>",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Bytes(Vec<u8>),
    Text(String),
    Coloured(u16, String),
    Legacy(String),
    AskCursor,
    Move(i16, i16),
    Title(String),
    Git,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub steps: Vec<Step>,
    pub exact: bool,
}

pub struct Random(pub u64);

impl Random {
    /// Draws a number.
    ///
    /// # Arguments
    /// * `below` - The limit, at least one.
    ///
    /// # Returns
    /// A number from 0 up to the limit, not included.
    pub fn below(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(below).unwrap_or(1)).unwrap_or(0)
    }
}

/// Builds the marker that opens a group.
///
/// # Arguments
/// * `number` - The group's number.
///
/// # Returns
/// The marker's bytes.
pub fn marker(number: usize) -> Vec<u8> {
    let payload = encode_hex(number.to_string().as_bytes());
    format!("\x1b]7777;{NONCE};P;{payload}\x07").into_bytes()
}

/// Plans what a program prints between markers, the same for the writer and for the reader.
///
/// # Arguments
/// * `seed` - Any number but zero.
/// * `count` - How many groups.
///
/// # Returns
/// The groups in order.
pub fn plan(seed: u64, count: usize) -> Vec<Group> {
    let mut random = Random(seed);
    (0..count)
        .map(|number| {
            if number % GIT_EVERY == GIT_EVERY - 1 {
                return Group {
                    steps: vec![Step::Git],
                    exact: false,
                };
            }
            let console = random.below(10) == 0;
            let steps = (0..=random.below(3))
                .map(|_| {
                    if console {
                        console_step(&mut random, number)
                    } else {
                        Step::Bytes(text_step(&mut random, number).into_bytes())
                    }
                })
                .collect();
            Group {
                steps,
                exact: !console,
            }
        })
        .collect()
}

/// Picks something a program writes as plain output.
///
/// # Arguments
/// * `random` - The generator.
/// * `number` - The group's number.
///
/// # Returns
/// The text.
fn text_step(random: &mut Random, number: usize) -> String {
    match random.below(6) {
        0 => {
            let colour = 31 + random.below(6);
            format!(
                "\x1b[1;{colour}m{number}\x1b[m {}\n",
                WORDS[random.below(12)]
            )
        }
        1 => format!("{} ", WORDS[random.below(12)]).repeat(1 + random.below(40)),
        2 => SEQUENCES[random.below(SEQUENCES.len())].to_string(),
        3 => "\n".repeat(1 + random.below(3)),
        4 => format!("progress {number}\r"),
        _ => format!("{number} {}\n", WORDS[random.below(12)]),
    }
}

/// Picks something a program does through the console API.
///
/// # Arguments
/// * `random` - The generator.
/// * `number` - The group's number.
///
/// # Returns
/// The step.
fn console_step(random: &mut Random, number: usize) -> Step {
    match random.below(6) {
        0 => Step::Text(format!("text {number} {}\n", WORDS[random.below(12)])),
        1 => Step::Coloured(12, format!("coloured {number}")),
        2 => Step::AskCursor,
        3 => Step::Move(0, 5),
        4 => Step::Title(format!("title {number}")),
        _ => Step::Legacy(format!("legacy {number}\n")),
    }
}

/// Tells what the terminal must receive for a group.
///
/// # Arguments
/// * `group` - The group.
/// * `git` - What the git command of the plan prints.
///
/// # Returns
/// The bytes in the form `reduce` gives.
pub fn expected(group: &Group, git: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    for step in &group.steps {
        match step {
            Step::Bytes(text) => bytes.extend_from_slice(text),
            Step::Text(text) | Step::Coloured(_, text) | Step::Legacy(text) => {
                bytes.extend_from_slice(text.as_bytes());
            }
            Step::Git => bytes.extend_from_slice(git.as_bytes()),
            Step::AskCursor | Step::Move(..) | Step::Title(_) => {}
        }
    }
    let bytes = replace(&bytes, b"\x1bc", b"\x1bc\x1b[?1004h\x1b[?9001h");
    let bytes = replace(&bytes, b"\x1b[?1004l", b"\x1b[?1004l\x1b[?1004h");
    let bytes = replace(&bytes, b"\x1b[?9001l", b"\x1b[?9001l\x1b[?9001h");
    reduce(&bytes, group.exact)
}

/// Removes the changes the console host is allowed to make.
///
/// # Arguments
/// * `bytes` - The bytes of one group.
/// * `exact` - False to compare only the text, for groups made with the console API.
///
/// # Returns
/// The bytes without cursor questions and with plain line ends.
pub fn reduce(bytes: &[u8], exact: bool) -> Vec<u8> {
    let mut bytes = replace(bytes, b"\x1b[6n", b"");
    while bytes.windows(2).any(|pair| pair == b"\r\n") {
        bytes = replace(&bytes, b"\r\n", b"\n");
    }
    if exact {
        return bytes;
    }
    let mut text = Vec::new();
    let mut rest = bytes.as_slice();
    while let [first, tail @ ..] = rest {
        rest = match (first, tail) {
            (0x1b, [b'[', tail @ ..]) => after(tail, |byte| (0x40..=0x7e).contains(&byte)),
            (0x1b, [b']', tail @ ..]) => after(tail, |byte| byte == 0x07 || byte == b'\\'),
            (b'\n' | b'\r', _) => tail,
            _ => {
                text.push(*first);
                tail
            }
        };
    }
    text
}

/// Skips to the byte after the first that matches.
///
/// # Arguments
/// * `bytes` - The bytes.
/// * `ends` - The test.
///
/// # Returns
/// What follows, empty when nothing matches.
fn after(bytes: &[u8], ends: impl Fn(u8) -> bool) -> &[u8] {
    bytes
        .iter()
        .position(|byte| ends(*byte))
        .map_or(&[], |at| &bytes[at + 1..])
}

/// Replaces every occurrence of a byte string.
///
/// # Arguments
/// * `bytes` - The bytes.
/// * `from` - What to look for, not empty.
/// * `to` - What to put there.
///
/// # Returns
/// The new bytes.
fn replace(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(at) = rest.windows(from.len()).position(|part| part == from) {
        result.extend_from_slice(&rest[..at]);
        result.extend_from_slice(to);
        rest = &rest[at + from.len()..];
    }
    result.extend_from_slice(rest);
    result
}

/// Splits received output at the markers.
///
/// # Arguments
/// * `bytes` - Everything received.
///
/// # Returns
/// The number of each marker and the bytes up to the next one.
pub fn groups(bytes: &[u8]) -> Vec<(usize, Vec<u8>)> {
    let head = format!("\x1b]7777;{NONCE};P;").into_bytes();
    let mut found = Vec::new();
    let mut rest = bytes;
    let mut open: Option<usize> = None;
    while let Some(at) = rest.windows(head.len()).position(|part| part == head) {
        if let Some(number) = open.take() {
            found.push((number, rest[..at].to_vec()));
        }
        rest = &rest[at + head.len()..];
        let end = rest.iter().position(|byte| *byte == 0x07).unwrap_or(0);
        open = number(&rest[..end]);
        rest = &rest[end + 1..];
    }
    found
}

/// Reads the number in a marker.
///
/// # Arguments
/// * `hex` - The payload.
///
/// # Returns
/// The number, or `None` when it is damaged.
fn number(hex: &[u8]) -> Option<usize> {
    let digits: String = hex
        .chunks(2)
        .filter_map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .map(char::from)
        .collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_perfect_host_matches_the_plan() {
        let plan = plan(7, 1_200);
        let mut stream = Vec::new();
        for (number, group) in plan.iter().enumerate() {
            stream.extend(marker(number));
            stream.extend(expected(group, "abc one\n"));
        }
        stream.extend(marker(plan.len()));
        let found = groups(&stream);
        assert_eq!(found.len(), plan.len());
        for (at, (number, bytes)) in found.iter().enumerate() {
            assert_eq!(at, *number);
            assert_eq!(
                reduce(bytes, plan[at].exact),
                expected(&plan[at], "abc one\n")
            );
        }
    }

    #[test]
    fn allowed_changes_are_removed_and_others_are_not() {
        assert_eq!(reduce(b"a\r\r\nb\x1b[6n", true), b"a\nb");
        assert_eq!(reduce(b"\x1b[1;31ma\x1b[2;1Hb\x1b]0;t\x1b\\", false), b"ab");
        assert_ne!(reduce(b"ab", true), reduce(b"ba", true));
    }

    #[test]
    fn injected_modes_are_expected_after_a_reset() {
        let group = Group {
            steps: vec![Step::Bytes(b"\x1bc\x1b[?1004l\x1b[?1004h".to_vec())],
            exact: true,
        };
        assert_eq!(
            expected(&group, ""),
            b"\x1bc\x1b[?1004h\x1b[?9001h\x1b[?1004l\x1b[?1004h\x1b[?1004h"
        );
    }
}
