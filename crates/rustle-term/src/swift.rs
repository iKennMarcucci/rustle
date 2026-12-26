use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Column;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{
    CharsetIndex, Handler, Processor, StandardCharset, StdSyncHandler,
};

const ESCAPE: u8 = 0x1b;
const BELL: u8 = 0x07;
const SHORTEST: usize = 4;
const WORTH_IT: usize = 32;
const MANY: usize = 2_000;
const PART: usize = 64;
const WIDE: Flags = Flags::WIDE_CHAR.union(Flags::WIDE_CHAR_SPACER);
const CHARSETS: [CharsetIndex; 4] = [
    CharsetIndex::G0,
    CharsetIndex::G1,
    CharsetIndex::G2,
    CharsetIndex::G3,
];

pub(crate) struct Swift {
    at_rest: bool,
}

impl Default for Swift {
    fn default() -> Self {
        Self { at_rest: true }
    }
}

impl Swift {
    /// Feeds output to the parser, except plain text, which goes straight into the grid where there is enough of it.
    ///
    /// # Arguments
    /// * `parser` - The parser, which sees every byte of a sequence and the last character of a text.
    /// * `term` - The terminal.
    /// * `bytes` - The output.
    pub fn advance<T: EventListener>(
        &mut self,
        parser: &mut Processor<StdSyncHandler>,
        term: &mut Term<T>,
        bytes: &[u8],
    ) {
        let mut rest = bytes;
        while !rest.is_empty() {
            let buffers = parser.sync_timeout().sync_timeout().is_some();
            let mut least = MANY;
            if self.at_rest && !buffers && takes_text(term) {
                let text = plain_text(rest);
                write(term, text);
                rest = &rest[text.len()..];
                if text.len() >= WORTH_IT {
                    least = 0;
                }
            }
            let ends = rest.iter().skip(least).position(|byte| *byte == b'\n');
            let (lines, next) = rest.split_at(ends.map_or(rest.len(), |end| least + end + 1));
            parser.advance(term, lines);
            self.at_rest = rests_after(self.at_rest, lines);
            rest = next;
        }
    }
}

/// Tells whether the parser is between sequences for certain, once it has seen some output.
///
/// # Arguments
/// * `before` - Whether it was before that output.
/// * `bytes` - The output.
///
/// # Returns
/// False also after a sequence whose end this does not know.
fn rests_after(before: bool, bytes: &[u8]) -> bool {
    if !bytes.contains(&ESCAPE) {
        return before;
    }
    let last = bytes.iter().rposition(|byte| *byte == ESCAPE);
    match &bytes[last.map_or(0, |last| last + 1)..] {
        [b'[', sequence @ ..] => sequence.iter().any(|byte| (b'@'..=b'~').contains(byte)),
        [b']', sequence @ ..] => sequence.contains(&BELL),
        _ => false,
    }
}

/// Finds the plain text that starts some output, without its last character, which a program may ask to repeat.
///
/// # Arguments
/// * `bytes` - The output.
///
/// # Returns
/// ASCII characters, tabs and line ends.
fn plain_text(bytes: &[u8]) -> &[u8] {
    let special = |byte: &u8| !matches!(byte, b' '..=b'~' | b'\t' | b'\n' | b'\r');
    let plain = |part: &&[u8]| !part.iter().fold(false, |found, byte| found | special(byte));
    let start: usize = bytes.chunks(PART).take_while(plain).map(<[u8]>::len).sum();
    let end = bytes.iter().skip(start).position(special);
    let end = end.map_or(bytes.len(), |end| start + end);
    let last = bytes[..end].iter().rposition(|byte| *byte >= b' ');
    &bytes[..last.unwrap_or(0)]
}

/// Tells whether the terminal only has to put characters where the cursor is.
///
/// # Arguments
/// * `term` - The terminal.
///
/// # Returns
/// False while it inserts, draws lines for letters or links what it writes.
fn takes_text<T>(term: &Term<T>) -> bool {
    let cursor = &term.grid().cursor;
    !term.mode().contains(TermMode::INSERT)
        && cursor.template.extra.is_none()
        && CHARSETS
            .iter()
            .all(|set| cursor.charsets[*set] == StandardCharset::Ascii)
}

/// Writes plain text as the parser would, many characters at once where nothing wraps.
///
/// # Arguments
/// * `term` - The terminal.
/// * `text` - The text.
fn write<T: EventListener>(term: &mut Term<T>, text: &[u8]) {
    let mut rest = text;
    while let Some(first) = rest.first() {
        let mut written = 1;
        match first {
            b'\n' => term.linefeed(),
            b'\r' => term.carriage_return(),
            b'\t' => term.put_tab(1),
            _ => match write_run(term, rest) {
                0 => term.input(char::from(*first)),
                count => written = count,
            },
        }
        rest = &rest[written..];
    }
}

/// Writes the characters that fit before the last column.
///
/// # Arguments
/// * `term` - The terminal.
/// * `text` - The text.
///
/// # Returns
/// How many were written, none when they are few, when the row is full or when one would overwrite a wide character.
fn write_run<T>(term: &mut Term<T>, text: &[u8]) -> usize {
    let last = term.columns() - 1;
    let grid = term.grid_mut();
    if grid.cursor.input_needs_wrap {
        return 0;
    }
    let (line, column) = (grid.cursor.point.line, grid.cursor.point.column.0);
    let room = &text[..text.len().min(last - column)];
    let count = room.iter().take_while(|byte| **byte >= b' ').count();
    if count < SHORTEST {
        return 0;
    }
    let template = grid.cursor.template.clone();
    let cells = &mut grid[line][Column(column)..Column(column + count)];
    if cells.iter().any(|cell| cell.flags.intersects(WIDE)) {
        return 0;
    }
    for (cell, byte) in cells.iter_mut().zip(room) {
        cell.c = char::from(*byte);
        cell.fg = template.fg;
        cell.bg = template.bg;
        cell.flags = template.flags;
        cell.extra = None;
    }
    grid.cursor.point.column.0 += count;
    count
}
