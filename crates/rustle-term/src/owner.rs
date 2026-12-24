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

/// Counts the rows from the oldest history row to the cursor.
///
/// # Arguments
/// * `term` - The terminal.
///
/// # Returns
/// The rows above the cursor, which is also the index of its row.
pub(crate) fn cursor_row<T>(term: &Term<T>) -> usize {
    let row = term.grid().cursor.point.line.0;
    term.grid().history_size() + usize::try_from(row).unwrap_or(0)
}

/// Finds the row where the logical line under the cursor starts.
///
/// # Arguments
/// * `term` - The terminal.
///
/// # Returns
/// The row, counted from the oldest history row.
pub(crate) fn cursor_line_start<T>(term: &Term<T>) -> usize {
    let mut row = cursor_row(term);
    while row > 0 && frozen::wraps(term, grid_line(term, row - 1)) {
        row -= 1;
    }
    row
}

/// Freezes a range of rows.
///
/// # Arguments
/// * `term` - The terminal.
/// * `from` - The first row, counted from the oldest history row.
/// * `to` - The row after the last one.
///
/// # Returns
/// The logical lines, none for an empty range.
pub(crate) fn rows_between<T>(term: &Term<T>, from: usize, to: usize) -> Vec<FrozenLine> {
    let to = to.min(term.grid().history_size() + term.screen_lines());
    if from >= to {
        return Vec::new();
    }
    frozen::freeze(term, grid_line(term, from), grid_line(term, to - 1))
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
