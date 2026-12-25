use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Cursor, Dimensions, Grid, Row, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermMode};

use unicode_width::UnicodeWidthStr;

use crate::owner::{self, Place};
use crate::terminal::GridSize;

const ESCAPE: u8 = 0x1b;
const ERASE_BELOW: &[u8] = b"\x1b[J";
const ERASE_RIGHT: &[u8] = b"\x1b[K";

#[derive(Default)]
pub(crate) struct Reflow {
    hidden: Option<Hidden>,
    pushed: usize,
    awaited: usize,
}

pub(crate) struct Redraw {
    place: Point,
    text: String,
    length: usize,
}

struct Hidden {
    before: Screen,
    after: Screen,
    pushed: usize,
}

#[derive(Clone, PartialEq)]
struct Screen {
    rows: Vec<Row<Cell>>,
    cursor: Cursor<Cell>,
}

struct Wrapped {
    rows: Vec<Vec<Cell>>,
    cursor: Point<usize>,
}

impl Screen {
    /// Copies what a grid shows below its history.
    ///
    /// # Arguments
    /// * `grid` - The grid.
    ///
    /// # Returns
    /// Its rows and its cursor.
    fn of(grid: &Grid<Cell>) -> Self {
        Self {
            rows: (0..signed(grid.screen_lines()))
                .map(|line| grid[Line(line)].clone())
                .collect(),
            cursor: grid.cursor.clone(),
        }
    }

    /// Wraps the rows to another size, down to the last one with text or the cursor.
    ///
    /// # Arguments
    /// * `columns` - The new width.
    /// * `lines` - The new height, which rows below the cursor's may not exceed in a plain pane.
    /// * `blocks` - Whether every row stays, and in its order.
    /// * `places` - Places on the screen, moved with their cells.
    ///
    /// # Returns
    /// The rows from the old top on, and the cursor in them.
    fn wrap(
        &self,
        columns: usize,
        lines: usize,
        blocks: bool,
        places: &mut [&mut Place],
    ) -> Wrapped {
        let cursor = self.cursor.point;
        let cursor = Point::new(row_index(cursor.line), cursor.column);
        let last = self
            .rows
            .iter()
            .rposition(|row| text_cells(row) > 0)
            .unwrap_or(0)
            .max(cursor.line);
        let mut wrapped = Wrapped {
            rows: vec![Vec::new()],
            cursor: Point::new(0, Column(0)),
        };
        let mut moved = vec![None; places.len()];
        let mut limit = usize::MAX;
        let mut turned = false;
        'rows: for (line, row) in self.rows[..=last].iter().enumerate() {
            let goes_on = row[Column(row.len() - 1)].flags.contains(Flags::WRAPLINE);
            let mut end = text_cells(row);
            if line == cursor.line {
                end = end.max(cursor.column.0 + 1);
            }
            let mut from = 0;
            while from < end {
                let wide = row[Column(from)].flags.contains(Flags::WIDE_CHAR);
                let cells = from..(from + 1 + usize::from(wide)).min(end);
                let mut at = wrapped.rows.len() - 1;
                if wrapped.rows[at].len() + cells.len() > columns {
                    break_row(&mut wrapped.rows[at], columns);
                    wrapped.rows.push(Vec::new());
                    at += 1;
                }
                if at == limit {
                    turned = !goes_on;
                    break 'rows;
                }
                let used = wrapped.rows[at].len();
                if line == cursor.line && cells.contains(&cursor.column.0) {
                    wrapped.cursor = Point::new(at, Column(used));
                    if !blocks {
                        limit = at + lines;
                    }
                }
                for (place, moved) in places.iter().zip(&mut moved) {
                    if place.row == line && cells.contains(&place.column) {
                        *moved = Some(Place {
                            row: at,
                            column: used + place.column - from,
                        });
                    }
                }
                from = cells.end;
                wrapped.rows[at].extend(row[Column(cells.start)..Column(from)].iter().cloned());
                if let Some(cell) = wrapped.rows[at].last_mut() {
                    cell.flags.remove(Flags::WRAPLINE);
                }
            }
            let at = wrapped.rows.len() - 1;
            for (place, moved) in places.iter().zip(&mut moved) {
                if place.row == line {
                    moved.get_or_insert(Place {
                        row: at,
                        column: wrapped.rows[at].len(),
                    });
                }
            }
            if !goes_on {
                wrapped.rows.push(Vec::new());
                if wrapped.rows.len() > limit {
                    break;
                }
            } else if wrapped.rows[at].len() == columns {
                break_row(&mut wrapped.rows[at], columns);
                wrapped.rows.push(Vec::new());
            }
        }
        wrapped.rows.pop_if(|row| row.is_empty());
        let last = Place {
            row: wrapped.cursor.line,
            column: wrapped.cursor.column.0,
        };
        for (place, moved) in places.iter_mut().zip(moved) {
            **place = moved.unwrap_or(last);
        }
        wrapped.rows.truncate(limit);
        if turned {
            let row = wrapped.rows.remove(wrapped.cursor.line);
            wrapped.rows.push(row);
            wrapped.cursor.line = limit - 1;
        }
        wrapped
    }
}

impl Reflow {
    /// Changes the size as a Windows console host does: the screen's rows wrap again from its top, and history gives nothing back.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    /// * `size` - The new size.
    /// * `blocks` - Whether text goes to blocks: it stays whole where a host's next character would hide some.
    /// * `places` - Places in the main grid, their rows counted from the oldest history row.
    pub fn resize<T: EventListener>(
        &mut self,
        term: &mut Term<T>,
        size: GridSize,
        blocks: bool,
        places: &mut [&mut Place],
    ) {
        let (columns, lines) = (size.columns(), size.screen_lines());
        if (columns, lines) == (term.columns(), term.screen_lines()) {
            return;
        }
        let kept = columns == term.columns();
        let selection = term.selection.take().filter(|_| kept);
        let rows = signed(lines.max(term.screen_lines()));
        let full = term.mode().contains(TermMode::ALT_SCREEN).then(|| {
            let full = take(term.grid_mut());
            term.swap_alt();
            full
        });
        let mut main = take(term.grid_mut());
        let current = Screen::of(&main);
        let (before, pushed) = match self.hidden.take() {
            Some(hidden) if full.is_some() && hidden.after == current => {
                (hidden.before, hidden.pushed)
            }
            _ => (current, 0),
        };
        let mut scrolled = lay_out(&mut main, &before, pushed, size, blocks, places);
        self.pushed = scrolled + if self.awaited > 0 { self.pushed } else { 0 };
        self.awaited += 1;
        term.resize(size);
        if let Some(mut full) = full {
            if !blocks {
                main.cursor.point = clamped(before.cursor.point, &main);
            }
            self.hidden = Some(Hidden {
                before,
                after: Screen::of(&main),
                pushed: scrolled,
            });
            *term.grid_mut() = main;
            term.swap_alt();
            let place = full.cursor.point;
            full.resize(false, lines, columns);
            full.cursor.input_needs_wrap &= full.cursor.point == place;
            for line in (0..signed(lines)).map(Line) {
                let last = &mut full[line][Column(columns - 1)];
                if last.flags.contains(Flags::WIDE_CHAR) {
                    last.clear_wide();
                }
            }
            scrolled = row_index(place.line - full.cursor.point.line);
            main = full;
        }
        *term.grid_mut() = main;
        term.selection = selection
            .and_then(|selection| selection.rotate(term, &(Line(0)..Line(rows)), signed(scrolled)));
    }

    /// Forgets the screen behind a full-screen program once the program has left.
    ///
    /// # Arguments
    /// * `term` - The terminal, after it parsed output.
    pub fn parsed<T>(&mut self, term: &Term<T>) {
        if !term.mode().contains(TermMode::ALT_SCREEN) {
            self.hidden = None;
        }
    }

    /// Finds the line a host writes again after every change of size, before anything else is printed.
    ///
    /// # Arguments
    /// * `bytes` - Output that was not parsed yet.
    ///
    /// # Returns
    /// Where it starts and what it is.
    pub fn redraw_in(&mut self, bytes: &[u8]) -> Option<(usize, Redraw)> {
        if self.awaited == 0 {
            return None;
        }
        let found = (0..bytes.len())
            .filter(|at| bytes[*at] == ESCAPE)
            .find_map(|at| Some((at, Redraw::read(&bytes[at..])?)));
        if found.as_ref().map_or(bytes.len(), |(at, _)| *at) > 0 {
            self.awaited = 0;
        }
        found
    }

    /// Moves the screen's rows to where the host has them, which its new drawing of a line tells.
    ///
    /// # Arguments
    /// * `term` - The terminal.
    /// * `redraw` - The line it writes again.
    ///
    /// # Returns
    /// False when it was drawn for an earlier size and must be left out.
    pub fn follow<T: EventListener>(&mut self, term: &mut Term<T>, redraw: &Redraw) -> bool {
        let last = self.awaited <= 1;
        self.awaited = self.awaited.saturating_sub(1);
        let (columns, lines) = (term.columns(), term.screen_lines());
        let Some(start) = owner::tail_start(term, redraw.text.trim_end()) else {
            return true;
        };
        if !last {
            return false;
        }
        let fills = redraw.text.width() > columns * (lines - 1);
        if fills || start.column != redraw.place.column {
            return true;
        }
        let region = Line(0)..Line(signed(lines));
        let up = start.line - redraw.place.line;
        let grid = term.grid_mut();
        if up >= Line(0) {
            grid.scroll_up(&region, row_index(up));
        } else {
            let down = row_index(redraw.place.line - start.line);
            if down > grid.history_size().min(self.pushed) {
                return true;
            }
            grid.resize(false, lines + down, columns);
            grid.cursor.point.line = Line(0);
            grid.resize(false, lines, columns);
        }
        term.selection = term
            .selection
            .take()
            .and_then(|selection| selection.rotate(term, &region, up.0));
        true
    }
}

impl Redraw {
    /// Reads a line that a host writes again: it erases from the line's place on, writes the text and moves the cursor.
    ///
    /// # Arguments
    /// * `bytes` - Output that starts with an escape character.
    ///
    /// # Returns
    /// The line, or `None` for other output.
    fn read(bytes: &[u8]) -> Option<Self> {
        let (place, length) = cursor_place(bytes)?;
        let rest = bytes[length..]
            .strip_prefix(ERASE_BELOW)?
            .strip_prefix(&bytes[..length])?;
        let (text, rest) = rest.split_at(rest.iter().position(|byte| *byte == ESCAPE)?);
        let rest = rest.strip_prefix(ERASE_RIGHT).unwrap_or(rest);
        let (_, last) = cursor_place(rest)?;
        Some(Self {
            place,
            text: std::str::from_utf8(text).ok()?.replace('\r', ""),
            length: bytes.len() - rest.len() + last,
        })
    }

    /// Returns how many bytes tell the line.
    ///
    /// # Returns
    /// The length.
    pub fn length(&self) -> usize {
        self.length
    }
}

/// Reads the sequence that moves the cursor to a row and a column.
///
/// # Arguments
/// * `bytes` - Output that may start with it.
///
/// # Returns
/// The place and the sequence's length, or `None` for other output.
fn cursor_place(bytes: &[u8]) -> Option<(Point, usize)> {
    let (row, rest) = place_number(bytes.strip_prefix(b"\x1b[")?)?;
    let (column, rest) = place_number(rest.strip_prefix(b";")?)?;
    let rest = rest.strip_prefix(b"H")?;
    let place = Point::new(Line(signed(row)), Column(column));
    Some((place, bytes.len() - rest.len()))
}

/// Reads a row or a column of a sequence, which count from 1.
///
/// # Arguments
/// * `bytes` - Output that may start with it.
///
/// # Returns
/// The number counted from 0 and the output behind it, or `None` for other output.
fn place_number(bytes: &[u8]) -> Option<(usize, &[u8])> {
    let digits = bytes.iter().take_while(|byte| byte.is_ascii_digit());
    let (digits, rest) = bytes.split_at(digits.count());
    let number: usize = std::str::from_utf8(digits).ok()?.parse().ok()?;
    Some((number.checked_sub(1)?, rest))
}

/// Puts a screen into a grid of another size, below the grid's history.
///
/// # Arguments
/// * `grid` - The grid.
/// * `screen` - The screen.
/// * `pushed` - How many of its rows are in history already.
/// * `size` - The new size.
/// * `blocks` - Whether the next character goes after a full row and not on its end.
/// * `places` - Places in the grid, their rows counted from the oldest history row.
///
/// # Returns
/// How many rows went from the screen's top into history.
fn lay_out(
    grid: &mut Grid<Cell>,
    screen: &Screen,
    pushed: usize,
    size: GridSize,
    blocks: bool,
    places: &mut [&mut Place],
) -> usize {
    let (columns, lines) = (size.columns(), size.screen_lines());
    let offset = grid.display_offset();
    let mut saved = grid.saved_cursor.clone();
    let pushed = pushed.min(grid.history_size());
    let old = grid.history_size() - pushed;
    let mut places: Vec<&mut Place> = places
        .iter_mut()
        .map(|place| &mut **place)
        .filter(|place| place.row >= old)
        .collect();
    for place in &mut places {
        place.row -= old;
    }
    let mut next = Place {
        row: row_index(screen.cursor.point.line),
        column: screen.cursor.point.column.0 + 1,
    };
    let full = blocks && screen.cursor.input_needs_wrap;
    if full {
        places.push(&mut next);
    }
    let wrapped = screen.wrap(columns, lines, blocks, &mut places);
    empty(grid);
    grid.resize(false, grid.screen_lines() + pushed, grid.columns());
    empty(grid);
    grid.resize(false, lines, grid.columns());
    let missing = old.saturating_sub(grid.history_size());
    let region = Line(0)..Line(signed(lines));
    grid.scroll_up(&region, missing);
    if grid.history_size() > 0 && grid.columns() != columns {
        let last = grid.last_column();
        grid[Line(-1)][last].flags.remove(Flags::WRAPLINE);
    }
    grid.scroll_display(Scroll::Bottom);
    grid.scroll_display(Scroll::Delta(signed(offset.saturating_sub(pushed))));
    grid.resize(true, lines, columns);
    let history = grid.history_size();
    let above = wrapped.rows.len().saturating_sub(lines);
    for (index, row) in wrapped.rows.into_iter().enumerate() {
        if index >= lines {
            grid.scroll_up(&region, 1);
        }
        let line = Line(signed(index.min(lines - 1)));
        for (column, cell) in row.into_iter().enumerate() {
            grid[line][Column(column)] = cell;
        }
    }
    for place in places {
        place.row += history;
    }
    let mut point = wrapped.cursor;
    if full {
        point = Point::new(next.row - history, Column(next.column.min(columns - 1)));
    }
    grid.cursor = screen.cursor.clone();
    grid.cursor.point = Point::new(Line(signed(point.line.saturating_sub(above))), point.column);
    grid.cursor.input_needs_wrap = full && next.column == columns;
    saved.point = clamped(saved.point, grid);
    grid.saved_cursor = saved;
    above
}

/// Keeps a place inside a grid's screen.
///
/// # Arguments
/// * `point` - The place.
/// * `grid` - The grid.
///
/// # Returns
/// The place, or the nearest one there is.
fn clamped(point: Point, grid: &Grid<Cell>) -> Point {
    Point::new(
        point.line.min(grid.bottommost_line()),
        point.column.min(grid.last_column()),
    )
}

/// Takes a grid out of a terminal, leaving an empty one of its size.
///
/// # Arguments
/// * `grid` - The terminal's grid.
///
/// # Returns
/// The grid.
fn take(grid: &mut Grid<Cell>) -> Grid<Cell> {
    let empty = Grid::new(grid.screen_lines(), grid.columns(), 0);
    std::mem::replace(grid, empty)
}

/// Empties a grid's screen.
///
/// # Arguments
/// * `grid` - The grid.
fn empty(grid: &mut Grid<Cell>) {
    grid.cursor = Cursor::default();
    grid.reset_region(..);
}

/// Marks a full row as one that goes on in the next one.
///
/// # Arguments
/// * `row` - The row, one cell short when a wide character did not fit.
/// * `columns` - The width.
fn break_row(row: &mut Vec<Cell>, columns: usize) {
    if row.len() < columns {
        let mut spacer = Cell::default();
        spacer.flags.insert(Flags::LEADING_WIDE_CHAR_SPACER);
        row.push(spacer);
    }
    if let Some(cell) = row.last_mut() {
        cell.flags.insert(Flags::WRAPLINE);
    }
}

/// Counts the cells of a row that the host takes to another width.
///
/// # Arguments
/// * `row` - The row.
///
/// # Returns
/// The cells down to the last character that is no blank, or all of a row that goes on in the next one.
fn text_cells(row: &Row<Cell>) -> usize {
    let last = &row[Column(row.len() - 1)];
    if last.flags.contains(Flags::WRAPLINE) {
        let spacer = last.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER);
        return row.len() - usize::from(spacer);
    }
    row.into_iter()
        .rposition(|cell| !blank(cell))
        .map_or(0, |last| last + 1)
}

/// Tells whether a cell shows no character, whatever its colours are.
///
/// # Arguments
/// * `cell` - The cell.
///
/// # Returns
/// True for a space or a tab without marks on it.
fn blank(cell: &Cell) -> bool {
    matches!(cell.c, ' ' | '\t')
        && !cell.flags.contains(Flags::WIDE_CHAR_SPACER)
        && cell.zerowidth().is_none_or(<[char]>::is_empty)
}

/// Converts a line of the screen to an index.
///
/// # Arguments
/// * `line` - The line.
///
/// # Returns
/// The index, 0 for a line in history.
fn row_index(line: Line) -> usize {
    usize::try_from(line.0).unwrap_or(0)
}

/// Converts a count of rows to a line offset.
///
/// # Arguments
/// * `count` - The count.
///
/// # Returns
/// The count as a signed number.
fn signed(count: usize) -> i32 {
    i32::try_from(count).unwrap_or(i32::MAX)
}
