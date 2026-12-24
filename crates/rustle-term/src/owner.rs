use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Line;
use alacritty_terminal::term::Term;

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

/// Describes a place so that it can be found after the rows were wrapped to another width.
///
/// # Arguments
/// * `term` - The terminal.
/// * `place` - A place at or before the cursor's line.
///
/// # Returns
/// How many logical lines it is above the cursor's, and the cells from its line's start.
pub(crate) fn anchor<T>(term: &Term<T>, place: Place) -> (usize, usize) {
    let start = line_start(term, place.row);
    let lines = (start..line_start(term, cursor_row(term)))
        .filter(|row| !frozen::wraps(term, grid_line(term, *row)))
        .count();
    (lines, (place.row - start) * term.columns() + place.column)
}

/// Finds a described place again.
///
/// # Arguments
/// * `term` - The terminal.
/// * `anchor` - What [`anchor`] returned.
///
/// # Returns
/// The place.
pub(crate) fn anchored<T>(term: &Term<T>, (lines, cells): (usize, usize)) -> Place {
    let mut row = line_start(term, cursor_row(term));
    for _ in 0..lines {
        row = line_start(term, row.saturating_sub(1));
    }
    Place {
        row: row + cells / term.columns(),
        column: cells % term.columns(),
    }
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
