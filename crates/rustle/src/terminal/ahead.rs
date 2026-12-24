use rustle_editor::Motion;

use super::keys::{EditKey, control_key};

const BELL: u8 = 0x07;
const ESCAPE: u8 = 0x1b;
const BACKSPACE: u8 = 0x7f;
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
const SHIFT: u8 = 1;
const BY_WORD: u8 = 2 | 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Typed {
    Text(String),
    Key(EditKey),
}

/// Reads the first key, or the text up to the next key, from bytes meant for a terminal.
///
/// # Arguments
/// * `keys` - The bytes, as `encode_key` and `encode_paste` make them.
///
/// # Returns
/// What was typed and how many bytes it took, or `None` when nothing is left.
pub fn first_typed(keys: &[u8]) -> Option<(Typed, usize)> {
    let first = *keys.first()?;
    let (key, length) = match first {
        b'\r' | b'\n' => (EditKey::Enter, 1),
        b'\t' => (EditKey::Complete, 1),
        BACKSPACE => (EditKey::Delete(Motion::Left), 1),
        ESCAPE => return Some(escaped(keys)),
        b' '.. => {
            let end = keys
                .iter()
                .position(|byte| *byte < b' ' || *byte == BACKSPACE);
            let length = end.unwrap_or(keys.len());
            return Some((Typed::Text(readable(&keys[..length])), length));
        }
        control => (controlled(control), 1),
    };
    Some((Typed::Key(key), length))
}

/// Reads a paste or a key that starts with an Escape.
///
/// # Arguments
/// * `keys` - The bytes from the Escape on.
///
/// # Returns
/// What was typed and how many bytes it took; keys the editor has no use for are ignored.
fn escaped(keys: &[u8]) -> (Typed, usize) {
    if let Some(pasted) = keys.strip_prefix(PASTE_START) {
        let end = pasted
            .windows(PASTE_END.len())
            .position(|part| part == PASTE_END);
        let text = readable(&pasted[..end.unwrap_or(pasted.len())]);
        let length = end.map_or(keys.len(), |end| PASTE_START.len() + end + PASTE_END.len());
        return (Typed::Text(text), length);
    }
    let (key, length) = match keys.get(1) {
        Some(b'[') if keys.get(2) == Some(&b'M') => (EditKey::Ignore, 3 + clicked(&keys[3..])),
        Some(b']') => (EditKey::Ignore, answered(keys).unwrap_or(1)),
        Some(b'[') => {
            let last = keys
                .iter()
                .skip(2)
                .position(|byte| (b'@'..=b'~').contains(byte));
            last.map_or((EditKey::Ignore, keys.len()), |last| {
                (moved(&keys[2..last + 2], keys[last + 2]), last + 3)
            })
        }
        Some(b'O') => (moved(b"", keys.get(2).copied().unwrap_or_default()), 3),
        Some(b'b') => (EditKey::Move(Motion::WordLeft, false), 2),
        Some(b'f') => (EditKey::Move(Motion::WordRight, false), 2),
        Some(&BACKSPACE) => (EditKey::Delete(Motion::WordLeft), 2),
        Some(b'\r') => (EditKey::Newline, 2),
        _ => (EditKey::Ignore, 1),
    };
    (Typed::Key(key), length.min(keys.len()))
}

/// Measures the answer to a program's question about colors, which Rustle wrote and nobody typed.
///
/// # Arguments
/// * `keys` - The bytes from the Escape on.
///
/// # Returns
/// The length in bytes, or `None` when the answer has no end.
fn answered(keys: &[u8]) -> Option<usize> {
    let end = keys.iter().skip(1).position(|byte| *byte < b' ')? + 1;
    match keys[end..] {
        [BELL, ..] => Some(end + 1),
        [ESCAPE, b'\\', ..] => Some(end + 2),
        _ => None,
    }
}

/// Measures the button, column and row of a mouse report in the oldest format, one or two bytes each.
///
/// # Arguments
/// * `keys` - The bytes after the introducer.
///
/// # Returns
/// The length in bytes.
fn clicked(keys: &[u8]) -> usize {
    (0..3).fold(0, |length, _| match keys[length..] {
        [0xc2..=0xdf, 0x80..=0xbf, ..] => length + 2,
        [_, ..] => length + 1,
        [] => length,
    })
}

/// Leaves out the plain arrows up and down, which nobody can tell from those of the wheel.
///
/// # Arguments
/// * `keys` - The bytes for a terminal.
///
/// # Returns
/// The other bytes, in order.
pub fn without_wheel(keys: &[u8]) -> Vec<u8> {
    let mut rest = keys;
    let mut kept = Vec::new();
    while let Some((typed, length)) = first_typed(rest) {
        let (key, after) = rest.split_at(length);
        let arrow = matches!(typed, Typed::Key(EditKey::Up(false) | EditKey::Down(false)));
        if !arrow || key[0] != ESCAPE {
            kept.extend_from_slice(key);
        }
        rest = after;
    }
    kept
}

/// Names the editing key of a control sequence.
///
/// # Arguments
/// * `parameters` - What stands between the introducer and the last byte.
/// * `last` - The last byte.
///
/// # Returns
/// The key, or `Ignore` for reports and keys that edit nothing.
fn moved(parameters: &[u8], last: u8) -> EditKey {
    let mut numbers = parameters
        .split(|byte| *byte == b';')
        .map(|number| std::str::from_utf8(number).ok()?.parse::<u8>().ok());
    let number = numbers.next().flatten();
    let held = numbers.next().flatten().unwrap_or(1).saturating_sub(1);
    let shift = held & SHIFT != 0;
    let step = |letter, word| if held & BY_WORD == 0 { letter } else { word };
    match (last, number) {
        (b'A', _) => EditKey::Up(shift),
        (b'B', _) => EditKey::Down(shift),
        (b'C', _) => EditKey::Move(step(Motion::Right, Motion::WordRight), shift),
        (b'D', _) => EditKey::Move(step(Motion::Left, Motion::WordLeft), shift),
        (b'H', _) | (b'~', Some(1 | 7)) => EditKey::Move(Motion::LineStart, shift),
        (b'F', _) | (b'~', Some(4 | 8)) => EditKey::Move(Motion::LineEnd, shift),
        (b'~', Some(3)) => EditKey::Delete(step(Motion::Right, Motion::WordRight)),
        _ => EditKey::Ignore,
    }
}

/// Names the editing key of a control character.
///
/// # Arguments
/// * `control` - The character.
///
/// # Returns
/// The key; a search nobody sees is ignored.
fn controlled(control: u8) -> EditKey {
    let letter = char::from(control | 0x60).to_string();
    match control_key(&letter) {
        Some(EditKey::Search(_)) | None => EditKey::Ignore,
        Some(key) => key,
    }
}

/// Keeps the whole characters of typed bytes, without what erasing half a character left behind.
///
/// # Arguments
/// * `bytes` - The bytes.
///
/// # Returns
/// The text.
fn readable(bytes: &[u8]) -> String {
    bytes.utf8_chunks().map(|chunk| chunk.valid()).collect()
}

#[cfg(test)]
mod tests;
