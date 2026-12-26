use unicode_width::UnicodeWidthChar;

use crate::frozen::{FrozenLine, PLAIN, Style};

#[derive(Debug, Clone, Copy)]
pub(crate) struct Cluster<'a> {
    pub text: &'a str,
    pub index: u32,
    pub width: u16,
    pub style: Style,
}

pub(crate) struct Clusters<'a> {
    line: &'a FrozenLine,
    byte: usize,
    index: u32,
    run: usize,
    run_start: u32,
}

impl<'a> Clusters<'a> {
    /// Starts at the first character of a line.
    ///
    /// # Arguments
    /// * `line` - The frozen line.
    ///
    /// # Returns
    /// The iterator.
    pub fn new(line: &'a FrozenLine) -> Self {
        Self {
            line,
            byte: 0,
            index: 0,
            run: 0,
            run_start: 0,
        }
    }

    /// Finds the style of a character, moving forward through the runs.
    ///
    /// # Arguments
    /// * `index` - The character index, never smaller than in the previous call.
    ///
    /// # Returns
    /// The style of the run holding the character.
    fn style_at(&mut self, index: u32) -> Style {
        while let Some(run) = self.line.runs.get(self.run) {
            if index < self.run_start + run.chars {
                return run.style;
            }
            self.run_start += run.chars;
            self.run += 1;
        }
        PLAIN
    }
}

impl<'a> Iterator for Clusters<'a> {
    type Item = Cluster<'a>;

    /// Yields a base character with the zero-width marks that follow it.
    ///
    /// # Returns
    /// The next cluster, or `None` at the end of the line.
    fn next(&mut self) -> Option<Self::Item> {
        let rest = &self.line.text[self.byte..];
        let mut characters = rest.char_indices();
        let (_, base) = characters.next()?;
        let mut end = base.len_utf8();
        let mut count = 1;
        for (offset, mark) in characters {
            if mark.width() != Some(0) {
                break;
            }
            end = offset + mark.len_utf8();
            count += 1;
        }
        let index = self.index;
        let style = self.style_at(index);
        let width = u16::try_from(base.width().unwrap_or(1).clamp(1, 2)).unwrap_or(1);
        self.byte += end;
        self.index += count;
        Some(Cluster {
            text: &rest[..end],
            index,
            width,
            style,
        })
    }
}

/// Places every cluster of a line on rows of a given width.
///
/// # Arguments
/// * `line` - The frozen line.
/// * `columns` - Row width in cells.
///
/// # Returns
/// Each cluster with its row and column; a wide character that does not fit moves to the next row.
pub(crate) fn place(
    line: &FrozenLine,
    columns: u16,
) -> impl Iterator<Item = (usize, u16, Cluster<'_>)> {
    let mut row = 0;
    let mut column = 0u16;
    Clusters::new(line).map(move |cluster| {
        if column > 0 && column + cluster.width > columns {
            row += 1;
            column = 0;
        }
        let placed = (row, column, cluster);
        column += cluster.width;
        placed
    })
}

/// Counts the rows that `place` puts a text on.
///
/// # Arguments
/// * `text` - The text of a line.
/// * `columns` - Row width in cells.
///
/// # Returns
/// At least one row.
pub(crate) fn rows(text: &str, columns: u16) -> usize {
    let (mut rows, mut column) = (1, 0);
    for (byte, character) in text.char_indices() {
        let width = match character {
            ' '..='~' => 1,
            _ => match character.width() {
                Some(0) if byte > 0 => continue,
                width => u16::try_from(width.unwrap_or(1).clamp(1, 2)).unwrap_or(1),
            },
        };
        if column > 0 && column + width > columns {
            rows += 1;
            column = 0;
        }
        column += width;
    }
    rows
}

/// Measures a line in cells.
///
/// # Arguments
/// * `line` - The frozen line.
///
/// # Returns
/// Its width in cells and whether it holds a double-width character.
pub(crate) fn measure(line: &FrozenLine) -> (u32, bool) {
    if line.text.is_ascii() {
        return (u32::try_from(line.text.len()).unwrap_or(u32::MAX), false);
    }
    Clusters::new(line).fold((0, false), |(cells, wide), cluster| {
        (cells + u32::from(cluster.width), wide || cluster.width == 2)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_as_wide_as_the_same_text_beside_other_characters() {
        for character in (0..128).map(char::from) {
            let plain = FrozenLine::styled(&format!("a{character}b"), PLAIN);
            let beside = FrozenLine::styled(&format!("a{character}bñ"), PLAIN);
            assert_eq!(measure(&plain), (3, false), "{character:?}");
            assert_eq!(measure(&beside), (4, false), "{character:?}");
        }
    }

    #[test]
    fn a_line_takes_as_many_rows_as_its_characters_are_placed_on() {
        let pieces = [
            "a", "漢", "e\u{301}", "🙂", "\u{301}", "bc ", "\t", "\u{7}", "漢字",
        ];
        for seed in 0..2_000usize {
            let mut text = String::new();
            for step in 0..seed % 61 {
                text += pieces[(seed * 7 + step * (seed / 9 + step)) % pieces.len()];
            }
            let line = FrozenLine::styled(&text, PLAIN);
            for columns in [2, 3, 5, 8, 20, 41] {
                let placed = place(&line, columns)
                    .last()
                    .map_or(1, |(row, _, _)| row + 1);
                assert_eq!(rows(&text, columns), placed, "{text:?} {columns}");
                assert_eq!(line.visual_rows(columns), placed, "{text:?} {columns}");
            }
        }
    }
}
