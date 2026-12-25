use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;

use crate::frozen::{self, FrozenLine};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ScreenOwner {
    #[default]
    Rustle,
    Host,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Place {
    pub row: usize,
    pub column: usize,
}

impl Place {
    /// Follows the place when the oldest rows leave the grid.
    ///
    /// # Arguments
    /// * `count` - How many rows leave.
    ///
    /// # Returns
    /// The place, or the grid's start when it was in one of them.
    pub fn after_losing(self, count: usize) -> Self {
        match self.row.checked_sub(count) {
            Some(row) => Self { row, ..self },
            None => Self::default(),
        }
    }
}

/// Finds where the next character goes.
///
/// # Arguments
/// * `term` - The terminal.
///
/// # Returns
/// The cursor's place, past the row's end when the next character wraps.
pub(crate) fn cursor_place<T>(term: &Term<T>) -> Place {
    let cursor = &term.grid().cursor;
    Place {
        row: cursor_row(term),
        column: cursor.point.column.0 + usize::from(cursor.input_needs_wrap),
    }
}

/// Finds where the end of the cursor's line starts to read like a text.
///
/// # Arguments
/// * `term` - The terminal.
/// * `text` - The text, without blanks at its end.
///
/// # Returns
/// The cell of its first character; `None` when the line does not end with it.
pub(crate) fn tail_start<T>(term: &Term<T>, text: &str) -> Option<Point> {
    let spacers = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
    let row = cursor_row(term);
    let lines = (line_start(term, row)..line_end(term, row)).map(|row| grid_line(term, row));
    let mut letters: Vec<(char, Point)> = lines
        .flat_map(|line| (0..term.columns()).map(move |column| Point::new(line, Column(column))))
        .map(|point| (&term.grid()[point], point))
        .filter(|(cell, _)| !cell.flags.intersects(spacers))
        .flat_map(|(cell, point)| {
            let marks = cell.zerowidth().unwrap_or_default();
            std::iter::once(&cell.c)
                .chain(marks)
                .map(move |letter| (*letter, point))
        })
        .collect();
    letters.truncate(letters.iter().rposition(|(letter, _)| *letter != ' ')? + 1);
    let tail = letters.split_off(letters.len().checked_sub(text.chars().count())?);
    let start = tail.first()?.1;
    tail.iter()
        .map(|(letter, _)| *letter)
        .eq(text.chars())
        .then_some(start)
}

/// Counts the rows from the oldest history row to the cursor.
///
/// # Arguments
/// * `term` - The terminal.
///
/// # Returns
/// The rows above the cursor, which is also the index of its row.
fn cursor_row<T>(term: &Term<T>) -> usize {
    let row = term.grid().cursor.point.line.0;
    term.grid().history_size() + usize::try_from(row).unwrap_or(0)
}

/// Finds the row where a logical line starts.
///
/// # Arguments
/// * `term` - The terminal.
/// * `row` - Any of its rows, counted from the oldest history row.
///
/// # Returns
/// The first row.
fn line_start<T>(term: &Term<T>, mut row: usize) -> usize {
    while row > 0 && frozen::wraps(term, grid_line(term, row - 1)) {
        row -= 1;
    }
    row
}

/// Finds the row after a logical line.
///
/// # Arguments
/// * `term` - The terminal.
/// * `row` - Any of its rows, counted from the oldest history row.
///
/// # Returns
/// The first row that is not part of it.
pub(crate) fn line_end<T>(term: &Term<T>, mut row: usize) -> usize {
    let last = term.grid().history_size() + term.screen_lines() - 1;
    while row < last && frozen::wraps(term, grid_line(term, row)) {
        row += 1;
    }
    row + 1
}

/// Tells whether the oldest row of the grid holds nothing.
///
/// # Arguments
/// * `term` - The terminal.
///
/// # Returns
/// True for a row nothing was written to.
pub(crate) fn first_row_is_clear<T>(term: &Term<T>) -> bool {
    term.grid()[grid_line(term, 0)].is_clear()
}

/// Counts the rows down to the last one that was written to.
///
/// # Arguments
/// * `term` - The terminal.
///
/// # Returns
/// The history rows and the screen rows in use, blank ones between them included.
pub(crate) fn written_rows<T>(term: &Term<T>) -> usize {
    let history = term.grid().history_size();
    (history..history + term.screen_lines())
        .rev()
        .find(|row| !term.grid()[grid_line(term, *row)].is_clear())
        .map_or(history, |row| row + 1)
}

/// Freezes a range of rows.
///
/// # Arguments
/// * `term` - The terminal.
/// * `from` - The first cell, its row counted from the oldest history row.
/// * `to` - The row after the last one.
///
/// # Returns
/// The logical lines, none for an empty range.
pub(crate) fn rows_between<T>(term: &Term<T>, from: Place, to: usize) -> Vec<FrozenLine> {
    let to = to.min(term.grid().history_size() + term.screen_lines());
    if from.row >= to {
        return Vec::new();
    }
    let bottom = grid_line(term, to - 1);
    frozen::freeze(term, grid_line(term, from.row), from.column, bottom)
}

/// Converts a row counted from the oldest history row to a grid line.
///
/// # Arguments
/// * `term` - The terminal.
/// * `row` - The row.
///
/// # Returns
/// The grid line, negative in history.
fn grid_line<T>(term: &Term<T>, row: usize) -> Line {
    let signed = |count: usize| i32::try_from(count).unwrap_or(i32::MAX);
    Line(signed(row) - signed(term.grid().history_size()))
}
