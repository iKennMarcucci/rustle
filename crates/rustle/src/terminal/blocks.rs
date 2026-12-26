use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use rustle_core::color::Rgba;
use rustle_core::format;
use rustle_core::i18n::Language;
use rustle_core::path_style;
use rustle_core::theme::Theme;
use rustle_term::{
    BlockId, BlockInfo, BlockKind, CursorSnapshot, FrozenLine, FrozenLink, LiveLink, Phase, Row,
    SelectionSpan, Shed, Snapshot, Terminal, TextRun, UnderlineStyle,
};
use unicode_width::UnicodeWidthChar;

use crate::platform::PLATFORM;

use super::command::EditorRows;

const GAP_ROWS: usize = 1;
const COMPACT_GAP_ROWS: usize = 0;
const STICKY_MAX_ROWS: usize = 3;
const RESTORED_FADE: f32 = 0.45;
const BADGE_GAP: u16 = 2;
const SHORTEST_FOLDER: u16 = 12;
const WORD_SYMBOLS: &str = "_-./~:@%+#=?&";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeKind {
    Separator,
    Failed,
    Selected,
    Sticky,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chrome {
    pub row: i64,
    pub rows: i64,
    pub kind: ChromeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Frozen(usize),
    Running,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Header { slot: Slot, row: usize },
    Line { slot: Slot, line: usize, sub: usize },
    Live { index: usize },
    Chip,
    Editor { row: usize },
    Gap,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockLink {
    Live(LiveLink),
    Frozen {
        slot: Slot,
        line: usize,
        link: FrozenLink,
    },
}

impl BlockLink {
    /// Returns where the link points.
    ///
    /// # Returns
    /// The URL or hyperlink target.
    pub fn target(&self) -> &str {
        match self {
            Self::Live(link) => &link.target,
            Self::Frozen { link, .. } => &link.target,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub row: usize,
    pub column: u16,
}

pub struct Composition {
    pub snapshot: Snapshot,
    pub chrome: Vec<Chrome>,
}

pub struct Labels<'a> {
    pub language: Language,
    pub running: &'a str,
    pub home: &'a str,
}

#[derive(Clone, Copy, Default)]
pub struct Interaction<'a> {
    pub hover: Option<&'a BlockLink>,
    pub editor: Option<&'a EditorRows>,
}

struct LineRows {
    shed: Shed,
    starts: Vec<usize>,
}

impl LineRows {
    /// Starts to follow the lines of a block, none of which is measured yet.
    ///
    /// # Arguments
    /// * `shed` - What the block has let go of so far.
    ///
    /// # Returns
    /// The rows of no line.
    fn after(shed: Shed) -> Self {
        Self {
            shed,
            starts: vec![0],
        }
    }

    /// Forgets the lines that went since the last look and measures those that came.
    ///
    /// # Arguments
    /// * `shed` - What the block has let go of so far.
    /// * `lines` - The lines it has now.
    /// * `columns` - The pane width in cells.
    fn follow(&mut self, shed: Shed, lines: &[FrozenLine], columns: u16) {
        let measured = self.starts.len() - 1;
        let gone = shed.lines.saturating_sub(self.shed.lines).min(measured);
        self.shed = shed;
        if gone > 0 {
            self.starts.drain(..gone);
            let first = self.starts[0];
            self.starts.iter_mut().for_each(|start| *start -= first);
        }
        let mut end = self.rows();
        let new = lines.iter().skip(measured - gone);
        self.starts.extend(new.map(|line| {
            end += line.visual_rows(columns);
            end
        }));
    }

    /// Counts the rows that went since the last look.
    ///
    /// # Arguments
    /// * `shed` - What the block has let go of so far.
    ///
    /// # Returns
    /// The rows as measured here or, with lines that came and went unseen, as the terminal counted them.
    fn gone(&self, shed: Shed) -> usize {
        let lines = shed.lines.saturating_sub(self.shed.lines);
        let unseen = || shed.rows.saturating_sub(self.shed.rows);
        self.starts.get(lines).copied().unwrap_or_else(unseen)
    }

    /// Counts the rows of all lines.
    ///
    /// # Returns
    /// Wrapped rows of every line.
    fn rows(&self) -> usize {
        self.starts.last().copied().unwrap_or(0)
    }

    /// Finds the line holding an output row.
    ///
    /// # Arguments
    /// * `row` - Row counted from the first output row.
    ///
    /// # Returns
    /// The line index and the wrapped row inside it.
    fn locate(&self, row: usize) -> (usize, usize) {
        let line = self.starts.partition_point(|start| *start <= row) - 1;
        (line, row - self.starts[line])
    }
}

struct Measure {
    header: usize,
    output: LineRows,
}

impl Measure {
    /// Counts the header and output rows of a block.
    ///
    /// # Returns
    /// Header and output rows, without the gap after them.
    fn rows(&self) -> usize {
        self.header + self.output.rows()
    }
}

#[derive(Clone, Copy, Default)]
struct LiveLayout {
    header: usize,
    spill: usize,
    chip: usize,
    live: usize,
    live_first: bool,
    editor: usize,
}

impl LiveLayout {
    /// Counts the rows of the live region.
    ///
    /// # Returns
    /// Header, spilled, chip, grid and editor rows.
    fn total(&self) -> usize {
        self.header + self.spill + self.chip + self.live + self.editor
    }
}

#[derive(Default)]
struct BranchEntry {
    value: Option<String>,
    stale: bool,
    pending: bool,
}

#[derive(Default)]
struct ViewMap {
    top: usize,
    total: usize,
    pinned: usize,
    sources: Vec<Source>,
    editor_origin: Option<i64>,
}

#[derive(Default)]
pub struct BlockView {
    columns: u16,
    compact: bool,
    revision: Option<u64>,
    clears: u64,
    first: usize,
    measures: HashMap<BlockId, Measure>,
    starts: Vec<usize>,
    spill: Option<(BlockId, LineRows)>,
    live: LiveLayout,
    editor: Option<usize>,
    scroll: usize,
    last_total: usize,
    selection: Option<(Position, Position)>,
    selected: Option<BlockId>,
    pressed: Option<BlockId>,
    map: ViewMap,
    branches: HashMap<String, BranchEntry>,
    requests: Vec<String>,
}

/// Turns what the top row shows into a row of the header pinned over it.
///
/// # Arguments
/// * `source` - What the row under the header shows.
/// * `row` - The header's row.
///
/// # Returns
/// The header row of the same block.
fn pinned(source: Source, row: usize) -> Source {
    let slot = match source {
        Source::Line { slot, .. } | Source::Header { slot, .. } => slot,
        _ => Slot::Running,
    };
    Source::Header { slot, row }
}

impl BlockView {
    /// Chooses between a blank row after each block and none.
    ///
    /// # Arguments
    /// * `compact` - True to leave no blank row between blocks.
    pub fn set_compact(&mut self, compact: bool) {
        if self.compact != compact {
            self.compact = compact;
            self.revision = None;
        }
    }

    /// Counts the blank rows after each block.
    ///
    /// # Returns
    /// One, or none in compact mode.
    fn gap(&self) -> usize {
        if self.compact {
            COMPACT_GAP_ROWS
        } else {
            GAP_ROWS
        }
    }

    /// Tells whether the view follows new output.
    ///
    /// # Returns
    /// True when scrolled to the bottom.
    pub fn following(&self) -> bool {
        self.scroll == 0
    }

    /// Scrolls the view by rows; positive values move back towards older blocks.
    ///
    /// # Arguments
    /// * `rows` - Rows to move.
    /// * `viewport` - Visible rows.
    pub fn scroll_by(&mut self, rows: i64, viewport: u16) {
        let shown = self.first + usize::from(viewport);
        let limit = self.map.total.saturating_sub(shown);
        let target = i64::try_from(self.scroll).unwrap_or(i64::MAX) + rows;
        self.scroll = usize::try_from(target.max(0)).unwrap_or(0).min(limit);
    }

    /// Scrolls to the oldest block.
    pub fn scroll_to_top(&mut self) {
        self.scroll = usize::MAX;
    }

    /// Follows new output again.
    pub fn scroll_to_bottom(&mut self) {
        self.scroll = 0;
    }

    /// Forgets the selection and the selected block.
    pub fn clear_selection(&mut self) {
        self.selection = None;
        self.selected = None;
    }

    /// Tells what a visible row shows.
    ///
    /// # Arguments
    /// * `row` - Viewport row.
    ///
    /// # Returns
    /// Its source in the last composed frame.
    pub fn source_at(&self, row: u16) -> Option<Source> {
        self.map.sources.get(usize::from(row)).copied()
    }

    /// Tells what became of the text on a visible row, which output may have moved since the last frame.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    /// * `row` - Viewport row of the last frame.
    ///
    /// # Returns
    /// Where the text is now, or `None` when it is gone.
    fn source_now(&mut self, terminal: &Terminal, row: u16) -> Option<Source> {
        self.catch_up(terminal);
        let row = usize::from(row);
        if row < self.map.pinned {
            return Some(pinned(self.locate(terminal, self.map.top)?, row));
        }
        self.locate(terminal, self.map.top + row)
    }

    /// Finds the command editor row drawn on a viewport row.
    ///
    /// # Arguments
    /// * `row` - Viewport row.
    ///
    /// # Returns
    /// The editor row, or `None` when the row shows something else.
    pub fn editor_row(&self, row: u16) -> Option<usize> {
        match self.source_at(row)? {
            Source::Editor { row } => Some(row),
            _ => None,
        }
    }

    /// Returns the viewport row where the command editor's first row is drawn.
    ///
    /// # Returns
    /// The row, negative when scrolled above the top, or `None` without a visible editor.
    pub fn editor_origin(&self) -> Option<i64> {
        self.map.editor_origin
    }

    /// Finds the link under a visible cell.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    /// * `row` - Viewport row.
    /// * `column` - Column.
    ///
    /// # Returns
    /// The link on a frozen line or in the live grid.
    pub fn link_at(&mut self, terminal: &mut Terminal, row: u16, column: u16) -> Option<BlockLink> {
        match self.source_now(terminal, row)? {
            Source::Line { slot, line, sub } => {
                let frozen = self.line(terminal, slot, line)?;
                let index = frozen.index_at(self.columns, sub, column)?;
                let link = frozen.link_at(index)?;
                Some(BlockLink::Frozen { slot, line, link })
            }
            Source::Live { index } => terminal.live_link_at(index, column).map(BlockLink::Live),
            _ => None,
        }
    }

    /// Converts a live grid cell under a visible row to a point on the terminal screen.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    /// * `row` - Viewport row.
    ///
    /// # Returns
    /// The screen row, or `None` when the row is not on the live screen.
    pub fn screen_row(&mut self, terminal: &Terminal, row: u16) -> Option<u16> {
        let Source::Live { index } = self.source_now(terminal, row)? else {
            return None;
        };
        terminal.screen_row(index)
    }

    /// Converts a viewport cell to a position in the whole list.
    ///
    /// # Arguments
    /// * `row` - Viewport row.
    /// * `column` - Column.
    ///
    /// # Returns
    /// The absolute position, which stays that of the same text while the oldest rows go.
    pub fn position(&self, row: u16, column: u16) -> Position {
        Position {
            row: self.map.top + usize::from(row),
            column,
        }
    }

    /// Starts a text selection: a point, the word under it on a double click, the row on a triple click.
    ///
    /// # Arguments
    /// * `terminal` - The terminal, to find word edges.
    /// * `at` - The anchor.
    /// * `clicks` - The click count.
    pub fn start_selection(&mut self, terminal: &Terminal, at: Position, clicks: usize) {
        self.catch_up(terminal);
        self.pressed = self.selected.take();
        let last = self.columns.saturating_sub(1);
        self.selection = Some(match clicks {
            0 | 1 => (at, at),
            2 => {
                let word = |column: u16| self.cell_is_word(terminal, at.row, column);
                if !word(at.column) {
                    (at, at)
                } else {
                    let start = (0..at.column).rev().take_while(|c| word(*c)).last();
                    let end = (at.column + 1..=last).take_while(|c| word(*c)).last();
                    (
                        Position {
                            column: start.unwrap_or(at.column),
                            ..at
                        },
                        Position {
                            column: end.unwrap_or(at.column),
                            ..at
                        },
                    )
                }
            }
            _ => (
                Position { column: 0, ..at },
                Position { column: last, ..at },
            ),
        });
    }

    /// Tells whether a cell holds part of a word.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    /// * `row` - Absolute row.
    /// * `column` - Column.
    ///
    /// # Returns
    /// True for letters, digits and path or URL symbols.
    fn cell_is_word(&self, terminal: &Terminal, row: usize, column: u16) -> bool {
        let text = match self.locate(terminal, row) {
            Some(Source::Line { slot, line, sub }) => self
                .line(terminal, slot, line)
                .map(|frozen| frozen.row_text(self.columns, sub, column..column + 1))
                .unwrap_or_default(),
            Some(Source::Live { index }) => terminal.live_text(index, column..column + 1).0,
            _ => String::new(),
        };
        text.chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || WORD_SYMBOLS.contains(c))
    }

    /// Moves the free end of the selection.
    ///
    /// # Arguments
    /// * `to` - The new end.
    pub fn extend_selection(&mut self, to: Position) {
        if let Some((_, head)) = self.selection.as_mut() {
            *head = to;
        }
    }

    /// Ends a press: a plain click drops the empty selection and toggles the clicked block.
    ///
    /// # Arguments
    /// * `clicked` - The finished block under the mouse.
    pub fn finish_selection(&mut self, clicked: Option<BlockId>) {
        let previous = self.pressed.take();
        if self.selection.is_some_and(|(anchor, head)| anchor == head) {
            self.selection = None;
            self.selected = clicked.filter(|id| previous != Some(*id));
        }
    }

    /// Tells whether text is selected.
    ///
    /// # Returns
    /// True with a non-empty selection.
    pub fn has_selection(&self) -> bool {
        self.selection.is_some()
    }

    /// Selects everything in the list.
    pub fn select_all(&mut self) {
        let last = self.map.total.saturating_sub(1);
        self.selected = None;
        self.selection = Some((
            Position { row: 0, column: 0 },
            Position {
                row: last,
                column: self.columns.saturating_sub(1),
            },
        ));
    }

    /// Selects a whole block.
    ///
    /// # Arguments
    /// * `id` - The block.
    pub fn select_block(&mut self, id: BlockId) {
        self.selection = None;
        self.selected = Some(id);
    }

    /// Returns the selected block.
    ///
    /// # Returns
    /// Its id, if a block is selected.
    pub fn selected_block(&self) -> Option<BlockId> {
        self.selected
    }

    /// Brings the layout of the last frame up to date with output that came since.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    fn catch_up(&mut self, terminal: &Terminal) {
        if self.columns > 0 {
            self.sync(terminal, self.columns, self.editor);
        }
    }

    /// Brings the cached layout up to date with the terminal and the width.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    /// * `columns` - The pane width in cells.
    /// * `editor` - Rows of the command editor shown in place of the shell's input line.
    fn sync(&mut self, terminal: &Terminal, columns: u16, editor: Option<usize>) {
        let gap = self.gap();
        if columns != self.columns {
            self.columns = columns;
            self.measures.clear();
            self.spill = None;
            self.revision = None;
        }
        self.editor = editor;
        let revision = terminal.blocks_revision();
        if self.revision != Some(revision) {
            if self.revision.is_some() {
                self.forget_rows(terminal);
            }
            if self.clears != terminal.clears() {
                self.spill = None;
            }
            self.revision = Some(revision);
            self.clears = terminal.clears();
            for entry in self.branches.values_mut() {
                entry.stale = true;
            }
            let blocks = terminal.blocks();
            self.measures
                .retain(|id, _| blocks.iter().any(|block| block.info.id == *id));
            self.starts.clear();
            let mut start = self.first;
            for block in blocks {
                self.starts.push(start);
                let shed = terminal.shed_by(block.info.id);
                let measure = self
                    .measures
                    .entry(block.info.id)
                    .or_insert_with(|| Measure {
                        header: header_rows(&block.info, columns),
                        output: LineRows::after(shed),
                    });
                measure.output.follow(shed, &block.lines, columns);
                start += measure.rows() + gap;
            }
            self.starts.push(start);
            if self
                .selected
                .is_some_and(|id| !blocks.iter().any(|block| block.info.id == id))
            {
                self.selected = None;
            }
        }
        self.live = self.live_layout(terminal, columns, editor);
    }

    /// Moves the start of the list past what is gone since the last look, so that what is left keeps its rows.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    fn forget_rows(&mut self, terminal: &Terminal) {
        if self.clears != terminal.clears() {
            self.first = self.end();
            self.selection = None;
            self.scroll = 0;
            return;
        }
        let known = !self.measures.is_empty() || self.spill.is_some();
        let left = self.oldest_left(terminal);
        self.first = match left {
            Some((start, _)) => start,
            None if known => self.end(),
            None => self.first,
        };
        self.selection = self
            .selection
            .filter(|(anchor, head)| left.is_some_and(|(_, text)| anchor.max(head).row >= text));
    }

    /// Finds the oldest block of the last look that is still there.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    ///
    /// # Returns
    /// The row where it starts now and the first one whose text is left, or `None` when no row of the last look is.
    fn oldest_left(&self, terminal: &Terminal) -> Option<(usize, usize)> {
        let oldest = terminal.blocks().first().map(|block| &block.info);
        let running = terminal.running_block().map(|(info, _)| info);
        let id = oldest.or(running)?.id;
        let older = self.measures.keys().filter(|other| **other < id).count();
        let start = *self.starts.get(older)?;
        let (header, output) = match (self.measures.get(&id), &self.spill) {
            (Some(measure), _) => (measure.header, &measure.output),
            (None, Some((spilled, output))) if *spilled == id => (self.live.header, output),
            _ => return None,
        };
        let gone = output.gone(terminal.shed_by(id));
        let start = start + gone;
        Some((start, if gone > 0 { start + header } else { start }))
    }

    /// Returns the row after the last one.
    ///
    /// # Returns
    /// The row as of the last look at the terminal.
    fn end(&self) -> usize {
        self.starts.last().copied().unwrap_or(self.first) + self.live.total()
    }

    /// Measures the region below the finished blocks.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    /// * `columns` - The pane width in cells.
    /// * `editor` - Rows of the command editor, which replaces the shell's input line when shown.
    ///
    /// # Returns
    /// Row counts of the running header, spilled lines, prompt chip, live grid and editor.
    fn live_layout(
        &mut self,
        terminal: &Terminal,
        columns: u16,
        editor: Option<usize>,
    ) -> LiveLayout {
        let extent = terminal.live_extent();
        let live = extent.history + extent.used;
        match terminal.running_block() {
            Some((info, spilled)) => {
                let shed = terminal.shed_by(info.id);
                let known = self.spill.take().filter(|(id, _)| *id == info.id);
                let (_, mut output) = known.unwrap_or((info.id, LineRows::after(shed)));
                output.follow(shed, spilled, columns);
                let spill = output.rows();
                self.spill = Some((info.id, output));
                LiveLayout {
                    header: header_rows(info, columns),
                    spill,
                    live,
                    ..LiveLayout::default()
                }
            }
            None => match editor {
                Some(rows) => LiveLayout {
                    chip: 1,
                    live: terminal
                        .live_index(terminal.cursor_position().row)
                        .min(live),
                    live_first: true,
                    editor: rows.max(1),
                    ..LiveLayout::default()
                },
                None => LiveLayout {
                    chip: usize::from(terminal.editing()),
                    live,
                    ..LiveLayout::default()
                },
            },
        }
    }

    /// Finds what an absolute row shows.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    /// * `row` - Row counted from the first one the list ever had.
    ///
    /// # Returns
    /// Its source, or `None` past the end and for rows that are gone.
    fn locate(&self, terminal: &Terminal, row: usize) -> Option<Source> {
        if row < self.first {
            return None;
        }
        let frozen = self.starts.last().copied().unwrap_or(self.first);
        if row < frozen {
            let index = self.starts.partition_point(|start| *start <= row) - 1;
            let block = terminal.blocks().get(index)?;
            let measure = self.measures.get(&block.info.id)?;
            let local = row - self.starts[index];
            let slot = Slot::Frozen(index);
            if local < measure.header {
                return Some(Source::Header { slot, row: local });
            }
            let local = local - measure.header;
            if local < measure.output.rows() {
                let (line, sub) = measure.output.locate(local);
                return Some(Source::Line { slot, line, sub });
            }
            return Some(Source::Gap);
        }
        let mut local = row - frozen;
        let live = self.live;
        if local < live.header {
            return Some(Source::Header {
                slot: Slot::Running,
                row: local,
            });
        }
        local -= live.header;
        if local < live.spill {
            let (_, output) = self.spill.as_ref()?;
            let (line, sub) = output.locate(local);
            let slot = Slot::Running;
            return Some(Source::Line { slot, line, sub });
        }
        local -= live.spill;
        if live.live_first {
            if local < live.live {
                return Some(Source::Live { index: local });
            }
            local -= live.live;
        }
        if local < live.chip {
            return Some(Source::Chip);
        }
        local -= live.chip;
        if !live.live_first {
            if local < live.live {
                return Some(Source::Live { index: local });
            }
            local -= live.live;
        }
        (local < live.editor).then_some(Source::Editor { row: local })
    }

    /// Composes the visible rows of the block list.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    /// * `viewport` - Visible rows.
    /// * `columns` - The pane width in cells.
    /// * `theme` - The UI theme, for headers and chrome.
    /// * `labels` - Translated words and the home folder.
    /// * `interaction` - The link under the mouse while ⌘ is held and the command editor rows.
    ///
    /// # Returns
    /// A snapshot of the visible rows and the block decorations over them.
    pub fn compose(
        &mut self,
        terminal: &mut Terminal,
        viewport: u16,
        columns: u16,
        theme: &Theme,
        labels: &Labels<'_>,
        interaction: Interaction<'_>,
    ) -> Composition {
        self.sync(
            terminal,
            columns,
            interaction.editor.map(|editor| editor.rows.len()),
        );
        let total = self.end();
        let rows = usize::from(viewport);
        if self.scroll > 0 && total > self.last_total {
            self.scroll = self.scroll.saturating_add(total - self.last_total);
        }
        let above = (total - self.first).saturating_sub(rows);
        self.scroll = self.scroll.min(above);
        self.last_total = total;
        let top = self.first + above - self.scroll;
        let mut painter = Painter {
            view: self,
            terminal,
            columns,
            theme,
            labels,
            hover: interaction.hover,
            editor: interaction.editor,
            rows: Vec::with_capacity(rows),
            sources: Vec::with_capacity(rows),
            cursor: None,
            editor_origin: None,
        };
        painter.fill(top, rows.min(total - top));
        let Painter {
            mut rows,
            mut sources,
            cursor,
            editor_origin,
            ..
        } = painter;
        let mut chrome = self.chrome(terminal, top, rows.len());
        let mut pinned_rows = 0;
        if let Some(sticky) = self.sticky(terminal, top, &sources, theme, labels) {
            let count = sticky.len();
            for (index, row) in sticky.into_iter().enumerate() {
                rows[index] = row;
            }
            for (index, source) in sources.iter_mut().take(count).enumerate() {
                *source = pinned(*source, index);
            }
            pinned_rows = count;
            chrome.push(Chrome {
                row: 0,
                rows: i64::try_from(count).unwrap_or(0),
                kind: ChromeKind::Sticky,
            });
        }
        let cursor = cursor.filter(|cursor| {
            !matches!(
                sources.get(usize::from(cursor.row)),
                Some(Source::Header { .. })
            )
        });
        rows.resize_with(usize::from(viewport), Row::default);
        sources.resize(usize::from(viewport), Source::Gap);
        let mut selection = self.selection_spans(top, viewport);
        if let (Some(editor), Some(origin)) = (interaction.editor, editor_origin) {
            selection.extend(editor.selection.iter().filter_map(|span| {
                let row = u16::try_from(origin + i64::from(span.row)).ok()?;
                (row < viewport).then_some(SelectionSpan { row, ..*span })
            }));
        }
        self.map = ViewMap {
            top,
            total,
            pinned: pinned_rows,
            sources,
            editor_origin,
        };
        let (background, foreground) = terminal.default_colors();
        Composition {
            snapshot: Snapshot {
                columns,
                rows,
                background,
                foreground,
                cursor,
                selection,
                display_offset: self.scroll,
                history_size: above,
                alt_screen: false,
            },
            chrome,
        }
    }

    /// Lists the decorations of the visible blocks.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    /// * `top` - First visible absolute row.
    /// * `count` - Visible rows with content.
    ///
    /// # Returns
    /// Separators, failure fills and the selection rail, in viewport rows.
    fn chrome(&self, terminal: &Terminal, top: usize, count: usize) -> Vec<Chrome> {
        let mut chrome = Vec::new();
        let bottom = top + count;
        let blocks = terminal.blocks();
        let first = self.starts.partition_point(|start| *start <= top).max(1) - 1;
        let viewport_row = |row: usize| {
            i64::try_from(row).unwrap_or(i64::MAX) - i64::try_from(top).unwrap_or(i64::MAX)
        };
        for (index, block) in blocks.iter().enumerate().skip(first) {
            let start = self.starts[index];
            if start >= bottom {
                break;
            }
            let Some(measure) = self.measures.get(&block.info.id) else {
                continue;
            };
            let rows = i64::try_from(measure.rows()).unwrap_or(0);
            let row = viewport_row(start);
            if block.info.kind != BlockKind::Background {
                chrome.extend(self.separator(row));
            }
            if block.info.exit.is_some_and(|code| code != 0) {
                chrome.push(Chrome {
                    row,
                    rows,
                    kind: ChromeKind::Failed,
                });
            }
            if self.selected == Some(block.info.id) {
                chrome.push(Chrome {
                    row,
                    rows,
                    kind: ChromeKind::Selected,
                });
            }
        }
        let frozen = self.starts.last().copied().unwrap_or(self.first);
        if self.live.header > 0 && frozen < bottom {
            chrome.extend(self.separator(viewport_row(frozen)));
        }
        chrome
    }

    /// Places the line between a block and the one above it.
    ///
    /// # Arguments
    /// * `row` - The block's first row in the viewport.
    ///
    /// # Returns
    /// The line over the blank rows above the block, or `None` when nothing shows above it.
    fn separator(&self, row: i64) -> Option<Chrome> {
        (row > 0).then(|| Chrome {
            row,
            rows: i64::try_from(self.gap()).unwrap_or(0),
            kind: ChromeKind::Separator,
        })
    }

    /// Builds the header pinned over the top rows while its block's output scrolls under it.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    /// * `top` - First visible absolute row.
    /// * `sources` - What each visible row shows.
    /// * `theme` - The UI theme.
    /// * `labels` - Translated words and the home folder.
    ///
    /// # Returns
    /// The header rows, or `None` when the top row starts or ends a block.
    fn sticky(
        &mut self,
        terminal: &Terminal,
        top: usize,
        sources: &[Source],
        theme: &Theme,
        labels: &Labels<'_>,
    ) -> Option<Vec<Row>> {
        let slot = match sources.first()? {
            Source::Line { slot, .. } => *slot,
            Source::Live { .. } if self.live.header > 0 => Slot::Running,
            _ => return None,
        };
        let (info, end) = match slot {
            Slot::Frozen(index) => {
                let block = terminal.blocks().get(index)?;
                let end = self.starts[index + 1] - self.gap();
                (block.info.clone(), end)
            }
            Slot::Running => (terminal.running_block()?.0.clone(), usize::MAX),
        };
        if info.kind == BlockKind::Background {
            return None;
        }
        let branch = self.branch(&info.cwd);
        let status = failure(&info, theme, labels);
        let mut header = header(
            &info,
            self.columns,
            theme,
            labels,
            branch.as_deref(),
            status,
        );
        header.truncate(STICKY_MAX_ROWS);
        if terminal.is_restored(info.id) {
            dim(&mut header, theme);
        }
        (end > top + header.len() && sources.len() > header.len()).then_some(header)
    }

    /// Clips the selection to the visible rows.
    ///
    /// # Arguments
    /// * `top` - First visible absolute row.
    /// * `viewport` - Visible rows.
    ///
    /// # Returns
    /// The highlighted cells of each visible row.
    fn selection_spans(&self, top: usize, viewport: u16) -> Vec<SelectionSpan> {
        let Some((start, end)) = self.ordered_selection() else {
            return Vec::new();
        };
        (0..viewport)
            .filter_map(|row| {
                let absolute = top + usize::from(row);
                if absolute < start.row || absolute > end.row {
                    return None;
                }
                let first = if absolute == start.row {
                    start.column
                } else {
                    0
                };
                let last = if absolute == end.row {
                    end.column
                } else {
                    self.columns.saturating_sub(1)
                };
                (first <= last).then_some(SelectionSpan {
                    row,
                    column: first,
                    cells: last - first + 1,
                })
            })
            .collect()
    }

    /// Returns the selection with its start first.
    ///
    /// # Returns
    /// Start and end positions, both inclusive.
    fn ordered_selection(&self) -> Option<(Position, Position)> {
        let (anchor, head) = self.selection?;
        Some(if anchor <= head {
            (anchor, head)
        } else {
            (head, anchor)
        })
    }

    /// Copies the selected text, leaving out headers, prompt chip and gaps.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    ///
    /// # Returns
    /// The text, or `None` without a selection.
    pub fn selected_text(&mut self, terminal: &Terminal) -> Option<String> {
        self.catch_up(terminal);
        let (start, end) = self.ordered_selection()?;
        let mut text = String::new();
        let mut joined = true;
        for row in start.row..=end.row.min(self.end().saturating_sub(1)) {
            let first = if row == start.row { start.column } else { 0 };
            let last = if row == end.row {
                end.column + 1
            } else {
                self.columns
            };
            let (piece, continues) = match self.locate(terminal, row) {
                Some(Source::Line { slot, line, sub }) => {
                    let Some(frozen) = self.line(terminal, slot, line) else {
                        continue;
                    };
                    let continues = sub + 1 < frozen.visual_rows(self.columns);
                    (frozen.row_text(self.columns, sub, first..last), continues)
                }
                Some(Source::Live { index }) => terminal.live_text(index, first..last),
                _ => continue,
            };
            if !joined {
                text.push('\n');
            }
            text.push_str(if continues { &piece } else { piece.trim_end() });
            joined = continues;
        }
        Some(text)
    }

    /// Returns the command and output text of a finished block.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    /// * `id` - The block.
    ///
    /// # Returns
    /// The command and the output, or `None` when the block is gone.
    pub fn block_text(terminal: &Terminal, id: BlockId) -> Option<(String, String)> {
        let block = terminal.blocks().iter().find(|block| block.info.id == id)?;
        let mut output = String::new();
        for (index, line) in block.lines.iter().enumerate() {
            if index > 0 && !block.lines[index - 1].continues() {
                output.push('\n');
            }
            output.push_str(line.text());
        }
        Some((block.info.command.clone(), output))
    }

    /// Finds the block a visible row belongs to.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    /// * `row` - Viewport row.
    ///
    /// # Returns
    /// The finished block's id.
    pub fn block_at(&mut self, terminal: &Terminal, row: u16) -> Option<BlockId> {
        match self.source_now(terminal, row)? {
            Source::Header {
                slot: Slot::Frozen(index),
                ..
            }
            | Source::Line {
                slot: Slot::Frozen(index),
                ..
            } => terminal.blocks().get(index).map(|block| block.info.id),
            _ => None,
        }
    }

    /// Looks up a frozen line of a finished or running block.
    ///
    /// # Arguments
    /// * `terminal` - The terminal.
    /// * `slot` - The block.
    /// * `line` - The line index.
    ///
    /// # Returns
    /// The line.
    fn line<'a>(&self, terminal: &'a Terminal, slot: Slot, line: usize) -> Option<&'a FrozenLine> {
        match slot {
            Slot::Frozen(index) => terminal.blocks().get(index)?.lines.get(line),
            Slot::Running => terminal.running_block()?.1.get(line),
        }
    }

    /// Returns the known git branch of a folder, asking for a read when it is unknown or stale.
    ///
    /// # Arguments
    /// * `cwd` - The folder.
    ///
    /// # Returns
    /// The last branch read, or `None` until a read finishes.
    fn branch(&mut self, cwd: &str) -> Option<String> {
        if cwd.is_empty() {
            return None;
        }
        let entry = self
            .branches
            .entry(cwd.to_string())
            .or_insert_with(|| BranchEntry {
                stale: true,
                ..BranchEntry::default()
            });
        if entry.stale && !entry.pending {
            entry.pending = true;
            self.requests.push(cwd.to_string());
        }
        entry.value.clone()
    }

    /// Returns the git branch last read for a folder, without asking for a read.
    ///
    /// # Arguments
    /// * `cwd` - The folder.
    ///
    /// # Returns
    /// The branch, or `None` when unknown or not a repository.
    pub fn known_branch(&self, cwd: &str) -> Option<String> {
        self.branches.get(cwd).and_then(|entry| entry.value.clone())
    }

    /// Takes the folders whose git branch the last frames needed and did not know.
    ///
    /// # Returns
    /// Folders to read off the main thread.
    pub fn take_branch_requests(&mut self) -> Vec<String> {
        std::mem::take(&mut self.requests)
    }

    /// Stores a git branch read off the main thread.
    ///
    /// # Arguments
    /// * `cwd` - The folder.
    /// * `branch` - Its branch.
    ///
    /// # Returns
    /// True when the shown branch changed.
    pub fn set_branch(&mut self, cwd: &str, branch: Option<String>) -> bool {
        let Some(entry) = self.branches.get_mut(cwd) else {
            return false;
        };
        entry.pending = false;
        entry.stale = false;
        let changed = entry.value != branch;
        entry.value = branch;
        changed
    }
}

struct Painter<'a, 'b> {
    view: &'a mut BlockView,
    terminal: &'a mut Terminal,
    columns: u16,
    theme: &'a Theme,
    labels: &'a Labels<'b>,
    hover: Option<&'a BlockLink>,
    editor: Option<&'a EditorRows>,
    rows: Vec<Row>,
    sources: Vec<Source>,
    cursor: Option<CursorSnapshot>,
    editor_origin: Option<i64>,
}

impl Painter<'_, '_> {
    /// Builds the rows of a range of the list.
    ///
    /// # Arguments
    /// * `top` - First absolute row.
    /// * `count` - Number of rows.
    fn fill(&mut self, top: usize, count: usize) {
        let mut row = top;
        let end = top + count;
        while row < end {
            let Some(source) = self.view.locate(self.terminal, row) else {
                break;
            };
            row += match source {
                Source::Header { slot, row: first } => self.header(slot, first, end - row),
                Source::Line { slot, line, sub } => self.line(slot, line, sub, end - row),
                Source::Live { index } => self.live(index, end - row),
                Source::Chip => self.chip(),
                Source::Editor { row: first } => self.editor(first, end - row),
                Source::Gap => {
                    self.push(Row::default(), Source::Gap);
                    1
                }
            };
        }
    }

    /// Adds one row.
    ///
    /// # Arguments
    /// * `row` - The row.
    /// * `source` - What it shows.
    fn push(&mut self, row: Row, source: Source) {
        self.rows.push(row);
        self.sources.push(source);
    }

    /// Adds the visible header rows of a block.
    ///
    /// # Arguments
    /// * `slot` - The block.
    /// * `first` - First header row wanted.
    /// * `room` - Rows left in the viewport.
    ///
    /// # Returns
    /// Rows added.
    fn header(&mut self, slot: Slot, first: usize, room: usize) -> usize {
        let info = match slot {
            Slot::Frozen(index) => self.terminal.blocks().get(index).map(|block| &block.info),
            Slot::Running => self.terminal.running_block().map(|(info, _)| info),
        };
        let Some(info) = info.cloned() else {
            self.push(Row::default(), Source::Gap);
            return 1;
        };
        let branch = self.view.branch(&info.cwd);
        let running = (slot == Slot::Running).then_some(self.labels.running);
        let status = match running {
            Some(label) => Some((label.to_string(), self.theme.accent)),
            None => failure(&info, self.theme, self.labels),
        };
        let mut rows = header(
            &info,
            self.columns,
            self.theme,
            self.labels,
            branch.as_deref(),
            status,
        );
        if self.terminal.is_restored(info.id) {
            dim(&mut rows, self.theme);
        }
        let count = rows.len().saturating_sub(first).min(room).max(1);
        for (index, row) in rows.into_iter().skip(first).take(count).enumerate() {
            self.push(
                row,
                Source::Header {
                    slot,
                    row: first + index,
                },
            );
        }
        count
    }

    /// Adds the visible wrapped rows of one frozen line.
    ///
    /// # Arguments
    /// * `slot` - The block.
    /// * `line` - The line index.
    /// * `sub` - First wrapped row wanted.
    /// * `room` - Rows left in the viewport.
    ///
    /// # Returns
    /// Rows added.
    fn line(&mut self, slot: Slot, line: usize, sub: usize, room: usize) -> usize {
        let hovered = match self.hover {
            Some(BlockLink::Frozen {
                slot: hovered,
                line: index,
                link,
            }) if *hovered == slot && *index == line => Some(link.chars.clone()),
            _ => None,
        };
        let Some(frozen) = self.view.line(self.terminal, slot, line) else {
            self.push(Row::default(), Source::Gap);
            return 1;
        };
        let rows = frozen.visual_rows(self.columns);
        let count = rows.saturating_sub(sub).min(room).max(1);
        let mut built = self
            .terminal
            .frozen_rows(frozen, self.columns, sub..sub + count, hovered);
        if self.restored(slot) {
            dim(&mut built, self.theme);
        }
        for (index, row) in built.into_iter().enumerate() {
            self.push(
                row,
                Source::Line {
                    slot,
                    line,
                    sub: sub + index,
                },
            );
        }
        count
    }

    /// Tells whether a block came from an earlier session.
    ///
    /// # Arguments
    /// * `slot` - The block.
    ///
    /// # Returns
    /// True for restored blocks, which are drawn dimmed.
    fn restored(&self, slot: Slot) -> bool {
        match slot {
            Slot::Frozen(index) => self
                .terminal
                .blocks()
                .get(index)
                .is_some_and(|block| self.terminal.is_restored(block.info.id)),
            Slot::Running => false,
        }
    }

    /// Adds the visible rows of the live grid.
    ///
    /// # Arguments
    /// * `first` - First grid row wanted, counted from the oldest history line.
    /// * `room` - Rows left in the viewport.
    ///
    /// # Returns
    /// Rows added.
    fn live(&mut self, first: usize, room: usize) -> usize {
        let count = (self.view.live.live - first).min(room);
        let base = self.rows.len();
        let hovered = match self.hover {
            Some(BlockLink::Live(link)) => Some(link),
            _ => None,
        };
        let (rows, cursor) = self.terminal.live_rows(first, count, hovered);
        let built = rows.len().max(1);
        for (index, row) in rows.into_iter().enumerate() {
            self.push(
                row,
                Source::Live {
                    index: first + index,
                },
            );
        }
        if self.rows.len() == base {
            self.push(Row::default(), Source::Gap);
        }
        if let Some(cursor) = cursor.and_then(|mut cursor| {
            cursor.row = u16::try_from(base + usize::from(cursor.row)).ok()?;
            Some(cursor)
        }) {
            self.cursor = Some(cursor);
        }
        built
    }

    /// Adds the visible rows of the command editor and its caret.
    ///
    /// # Arguments
    /// * `first` - First editor row wanted.
    /// * `room` - Rows left in the viewport.
    ///
    /// # Returns
    /// Rows added.
    fn editor(&mut self, first: usize, room: usize) -> usize {
        let Some(editor) = self.editor else {
            self.push(Row::default(), Source::Gap);
            return 1;
        };
        let base = self.rows.len();
        let count = editor.rows.len().saturating_sub(first).min(room).max(1);
        for index in first..first + count {
            let row = editor.rows.get(index).cloned().unwrap_or_default();
            self.push(row, Source::Editor { row: index });
        }
        let signed = |value: usize| i64::try_from(value).unwrap_or(i64::MAX);
        self.editor_origin = Some(signed(base) - signed(first));
        if let Some(cursor) = &editor.cursor {
            let row = usize::from(cursor.row);
            if (first..first + count).contains(&row)
                && let Ok(row) = u16::try_from(base + row - first)
            {
                self.cursor = Some(CursorSnapshot {
                    row,
                    ..cursor.clone()
                });
            }
        }
        count
    }

    /// Adds the prompt chip above the input rows.
    ///
    /// # Returns
    /// Rows added.
    fn chip(&mut self) -> usize {
        let cwd = self.terminal.cwd().to_string();
        let branch = self.view.branch(&cwd);
        let mut row = Row::default();
        let mut column = 0;
        let limit = self.columns;
        push_text(
            &mut row,
            &mut column,
            limit,
            &display_path(&cwd, self.labels.home),
            self.theme.accent,
            true,
        );
        if let Some(branch) = branch {
            push_text(
                &mut row,
                &mut column,
                limit,
                &format!("  {branch}"),
                self.theme.text.tertiary,
                false,
            );
        }
        self.push(row, Source::Chip);
        1
    }
}

/// Counts the header rows of a block.
///
/// # Arguments
/// * `info` - The block header.
/// * `columns` - The pane width in cells.
///
/// # Returns
/// Zero for background blocks, else the metadata row plus the wrapped command.
fn header_rows(info: &BlockInfo, columns: u16) -> usize {
    match info.kind {
        BlockKind::Background => 0,
        _ => 1 + wrap_text(info.command.trim_end(), columns).len(),
    }
}

/// Builds the header rows of a block.
///
/// # Arguments
/// * `info` - The block header.
/// * `columns` - The pane width in cells.
/// * `theme` - The UI theme.
/// * `labels` - Translated words and the home folder.
/// * `branch` - The git branch of the block's folder.
/// * `status` - The label at the right end and its color, which the folder makes room for.
///
/// # Returns
/// The metadata row, then the command rows.
fn header(
    info: &BlockInfo,
    columns: u16,
    theme: &Theme,
    labels: &Labels<'_>,
    branch: Option<&str>,
    status: Option<(String, Rgba)>,
) -> Vec<Row> {
    if info.kind == BlockKind::Background {
        return Vec::new();
    }
    let mut meta = Row::default();
    let mut column = 0;
    let folder = display_path(&info.cwd, labels.home);
    let duration = info.duration.map(format_duration);
    let taken = status.as_ref().map_or(0, |(label, _)| badge_width(label));
    let room = columns.checked_sub(taken).unwrap_or(columns);
    let (folder, details) = fit_folder(&folder, branch, duration.as_deref(), room);
    push_text(
        &mut meta,
        &mut column,
        room,
        &folder,
        theme.text.secondary,
        false,
    );
    push_text(
        &mut meta,
        &mut column,
        room,
        &details,
        theme.text.tertiary,
        false,
    );
    if let Some((label, color)) = status {
        badge(&mut meta, &label, color, columns);
    }
    let mut rows = vec![meta];
    for piece in wrap_text(info.command.trim_end(), columns) {
        let mut row = Row::default();
        let mut column = 0;
        push_text(
            &mut row,
            &mut column,
            columns,
            &piece,
            theme.foreground,
            true,
        );
        rows.push(row);
    }
    rows
}

/// Builds the label of a command that failed.
///
/// # Arguments
/// * `info` - The block header.
/// * `theme` - The UI theme.
/// * `labels` - The language.
///
/// # Returns
/// The exit code and its color, or `None` when it did not fail or that is not known.
fn failure(info: &BlockInfo, theme: &Theme, labels: &Labels<'_>) -> Option<(String, Rgba)> {
    let code = info.exit.filter(|code| *code != 0)?;
    let code = format::exit_code(labels.language, code);
    Some((format!("✕ {code}"), theme.status.error))
}

/// Shares a row between a folder and what follows it, which gives way first.
///
/// # Arguments
/// * `folder` - The folder.
/// * `branch` - Its git branch, the first to go.
/// * `duration` - How long the command took.
/// * `room` - The cells for all of them.
///
/// # Returns
/// The folder, with its end kept when it is too long, and the text after it.
fn fit_folder(
    folder: &str,
    branch: Option<&str>,
    duration: Option<&str>,
    room: u16,
) -> (String, String) {
    let least = text_width(folder).min(SHORTEST_FOLDER);
    let mut details: Vec<String> = [branch, duration]
        .into_iter()
        .flatten()
        .map(|detail| format!("  {detail}"))
        .collect();
    while !details.is_empty() && text_width(&details.concat()) + least > room {
        details.remove(0);
    }
    let details = details.concat();
    let folder = keep_end(folder, room.saturating_sub(text_width(&details)));
    (folder, details)
}

/// Shortens text from its start, marked with an ellipsis.
///
/// # Arguments
/// * `text` - The text.
/// * `columns` - The cells it may take.
///
/// # Returns
/// The whole text, or as much of its end as fits.
fn keep_end(text: &str, columns: u16) -> String {
    if text_width(text) <= columns {
        return text.to_string();
    }
    let mut start = text.len();
    for (at, _) in text.char_indices().rev() {
        if text_width(&text[at..]) >= columns {
            break;
        }
        start = at;
    }
    format!("…{}", &text[start..])
}

/// Fades rows toward the background, as restored blocks are drawn.
///
/// # Arguments
/// * `rows` - The rows, changed in place.
/// * `theme` - The UI theme.
fn dim(rows: &mut [Row], theme: &Theme) {
    let background = theme.background;
    for row in rows {
        for run in &mut row.text {
            run.color = run.color.mix(background, RESTORED_FADE);
            run.underline_color = run.underline_color.mix(background, RESTORED_FADE);
        }
        for run in &mut row.backgrounds {
            run.color = run.color.mix(background, RESTORED_FADE);
        }
    }
}

/// Writes a label at the right end of a row when it fits after the existing text.
///
/// # Arguments
/// * `row` - The row.
/// * `label` - The label.
/// * `color` - Its color.
/// * `columns` - The row width in cells.
fn badge(row: &mut Row, label: &str, color: Rgba, columns: u16) {
    let used = row.text.last().map_or(0, |run| run.column + run.cells);
    if used.saturating_add(badge_width(label)) > columns {
        return;
    }
    let mut column = columns - text_width(label);
    push_text(row, &mut column, columns, label, color, true);
}

/// Measures a label at the right end of a row with the space before it.
///
/// # Arguments
/// * `label` - The label.
///
/// # Returns
/// Its cells.
fn badge_width(label: &str) -> u16 {
    text_width(label).saturating_add(BADGE_GAP)
}

/// Appends text to a row, one cell per narrow character and two per wide one.
///
/// # Arguments
/// * `row` - The row.
/// * `column` - The next free column, advanced past the text.
/// * `limit` - The row width; text beyond it is dropped.
/// * `text` - The text.
/// * `color` - Its color.
/// * `bold` - Whether it is bold.
fn push_text(row: &mut Row, column: &mut u16, limit: u16, text: &str, color: Rgba, bold: bool) {
    for character in text.chars() {
        let width = character.width().unwrap_or(0);
        if width == 0 {
            if let Some(last) = row.text.last_mut() {
                last.text.push(character);
            }
            continue;
        }
        let width = u16::try_from(width).unwrap_or(1);
        if *column + width > limit {
            return;
        }
        let wide = width == 2;
        match row.text.last_mut() {
            Some(last)
                if !wide
                    && !last.wide
                    && last.color == color
                    && last.bold == bold
                    && last.column + last.cells == *column =>
            {
                last.text.push(character);
                last.cells += 1;
            }
            _ => row.text.push(TextRun {
                column: *column,
                cells: width,
                text: character.to_string(),
                color,
                bold,
                italic: false,
                underline: UnderlineStyle::None,
                underline_color: color,
                strikethrough: false,
                wide,
            }),
        }
        *column += width;
    }
}

/// Measures text in cells.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// Its width, saturated.
fn text_width(text: &str) -> u16 {
    let width: usize = text.chars().map(|c| c.width().unwrap_or(0)).sum();
    u16::try_from(width).unwrap_or(u16::MAX)
}

/// Splits text into rows of at most a width, at line breaks and where it overflows.
///
/// # Arguments
/// * `text` - The text.
/// * `columns` - The row width in cells.
///
/// # Returns
/// At least one row.
fn wrap_text(text: &str, columns: u16) -> Vec<String> {
    let columns = usize::from(columns.max(2));
    let mut rows = Vec::new();
    for piece in text.split('\n') {
        let mut row = String::new();
        let mut used = 0;
        for character in piece.chars() {
            let width = character.width().unwrap_or(0);
            if used + width > columns {
                rows.push(std::mem::take(&mut row));
                used = 0;
            }
            row.push(character);
            used += width;
        }
        rows.push(row);
    }
    rows
}

/// Shortens a folder under the home folder to `~`.
///
/// # Arguments
/// * `cwd` - The folder.
/// * `home` - The home folder.
///
/// # Returns
/// The display path.
pub(crate) fn display_path(cwd: &str, home: &str) -> String {
    match path_style::after_home(PLATFORM, cwd, home) {
        Some(rest) => format!("~{rest}"),
        None => cwd.to_string(),
    }
}

/// Formats how long a command ran.
///
/// # Arguments
/// * `duration` - The run time.
///
/// # Returns
/// Milliseconds under a second, then seconds, minutes and hours.
pub(crate) fn format_duration(duration: Duration) -> String {
    let millis = duration.as_millis();
    let seconds = duration.as_secs();
    match seconds {
        0 => format!("{millis}ms"),
        1..60 => format!("{:.1}s", duration.as_secs_f32()),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, (seconds % 3600) / 60),
    }
}

/// Reads the checked-out branch of the repository holding a folder; may block on privacy prompts.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Returns
/// The branch, a short commit id when detached, or `None` outside a repository.
pub fn git_branch(folder: &Path) -> Option<String> {
    for current in folder.ancestors() {
        let dot = current.join(".git");
        if dot.is_dir() {
            return head_name(&dot.join("HEAD"));
        }
        if dot.is_file() {
            let link = fs::read_to_string(&dot).ok()?;
            let target = link.strip_prefix("gitdir:")?.trim();
            return head_name(&current.join(target).join("HEAD"));
        }
    }
    None
}

/// Parses a git `HEAD` file.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// The branch name, or the first 7 characters of a detached commit id.
fn head_name(path: &Path) -> Option<String> {
    let head = fs::read_to_string(path).ok()?;
    let head = head.trim();
    match head.strip_prefix("ref: refs/heads/") {
        Some(branch) => Some(branch.to_string()),
        None => Some(head.chars().take(7).collect()),
    }
}

/// Tells whether the pane should show blocks instead of the raw grid.
///
/// # Arguments
/// * `terminal` - The terminal.
///
/// # Returns
/// True once the shell integration started and no full-screen program owns the screen.
pub fn active(terminal: &Terminal) -> bool {
    terminal
        .phase()
        .is_some_and(|phase| phase != Phase::Starting)
        && !terminal.modes().alt_screen
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustle_core::shell::{MarkerKind, encode_marker};
    use rustle_core::theme::Appearance;
    use rustle_term::{CursorShape, GridSize, Palette};

    const NONCE: &str = "00112233445566778899aabbccddeeff";
    const LABELS: Labels<'static> = Labels {
        language: Language::En,
        running: "Running",
        home: "/h",
    };

    fn mark(kind: MarkerKind, payload: &str) -> Vec<u8> {
        encode_marker(NONCE, kind, payload.as_bytes())
    }

    fn prompt() -> Vec<u8> {
        let mut bytes = mark(MarkerKind::State, "/h/src");
        bytes.extend(b"\r");
        bytes.extend(mark(MarkerKind::EditorReady, ""));
        bytes.extend(b"$ ");
        bytes
    }

    fn command(text: &str, output: &str, exit: &str) -> Vec<u8> {
        let mut bytes = format!("{text}\r\n").into_bytes();
        bytes.extend(mark(MarkerKind::CommandStart, text));
        bytes.extend(output.as_bytes());
        bytes.extend(mark(MarkerKind::CommandEnd, exit));
        bytes.extend(prompt());
        bytes
    }

    fn session() -> Terminal {
        let palette = Palette {
            ansi: [Rgba::from_hex(0x808080); 16],
            foreground: Rgba::WHITE,
            background: Rgba::BLACK,
            cursor: Rgba::WHITE,
            link: Rgba::from_hex(0x3DB6E0),
        };
        let size = GridSize {
            columns: 20,
            rows: 6,
            cell_width: 8,
            cell_height: 16,
        };
        let mut term = Terminal::new(size, palette, 1000);
        term.set_marker_nonce(NONCE);
        term.start_shell_blocks();
        let mut bytes = mark(MarkerKind::Ready, "zsh 5.9");
        bytes.extend(prompt());
        bytes.extend(command("seq 4", "1\r\n2\r\n3\r\n4\r\n", "0"));
        bytes.extend(command("false", "", "1"));
        term.feed(&bytes);
        term
    }

    fn text(row: &Row) -> String {
        let mut text = String::new();
        for run in &row.text {
            while text.chars().count() < usize::from(run.column) {
                text.push(' ');
            }
            text.push_str(&run.text);
        }
        match text.split_once("  ") {
            Some((path, rest)) if rest.trim_start().ends_with("ms") || rest.contains("ms ") => {
                let badge = rest.split_once("ms").map_or("", |(_, badge)| badge.trim());
                if badge.is_empty() {
                    path.to_string()
                } else {
                    format!("{path} {badge}")
                }
            }
            _ => text,
        }
    }

    fn compose(view: &mut BlockView, term: &mut Terminal, rows: u16) -> Composition {
        let theme = Theme::builtin(Appearance::Dark);
        view.compose(term, rows, 20, &theme, &LABELS, Interaction::default())
    }

    #[test]
    fn separators_lie_between_blocks_and_never_over_their_text() {
        let mut term = session();
        term.feed(b"sleep 9\r\n");
        term.feed(&mark(MarkerKind::CommandStart, "sleep 9"));
        for (compact, expected) in [(false, [(7, 1), (10, 1)]), (true, [(6, 0), (8, 0)])] {
            let mut view = BlockView::default();
            view.set_compact(compact);
            let all = compose(&mut view, &mut term, 40);
            let found: Vec<(i64, i64)> = all
                .chrome
                .iter()
                .filter(|item| item.kind == ChromeKind::Separator)
                .map(|item| (item.row, item.rows))
                .collect();
            assert_eq!(found, expected, "compact: {compact}");
        }
    }

    #[test]
    fn composition_lists_blocks_then_the_prompt_and_follows_the_bottom() {
        let mut term = session();
        let mut view = BlockView::default();
        let all = compose(&mut view, &mut term, 40);
        let rows: Vec<String> = all.snapshot.rows.iter().map(text).collect();
        assert_eq!(
            rows[..12],
            [
                "~/src",
                "seq 4",
                "1",
                "2",
                "3",
                "4",
                "",
                "~/src ✕ 1",
                "false",
                "",
                "~/src",
                "$",
            ]
        );
        assert_eq!(all.snapshot.cursor.map(|cursor| cursor.row), Some(11));
        assert!(all.chrome.contains(&Chrome {
            row: 7,
            rows: 2,
            kind: ChromeKind::Failed
        }));
        let tail = compose(&mut view, &mut term, 4);
        let rows: Vec<String> = tail.snapshot.rows.iter().map(text).collect();
        assert_eq!(rows, ["false", "", "~/src", "$"]);
        assert_eq!(view.source_at(2), Some(Source::Chip));
        assert_eq!(view.source_at(3), Some(Source::Live { index: 0 }));
        assert_eq!(view.screen_row(&term, 3), Some(0));
        assert_eq!(view.screen_row(&term, 0), None);
        assert_eq!(view.take_branch_requests(), ["/h/src"]);
        assert!(view.take_branch_requests().is_empty());
        assert!(view.set_branch("/h/src", Some("main".into())));
        assert!(!view.set_branch("/h/src", Some("main".into())));
        let branched = compose(&mut view, &mut term, 4);
        assert_eq!(text(&branched.snapshot.rows[2]), "~/src  main");
        assert!(view.take_branch_requests().is_empty());
    }

    fn editor_rows(lines: &[&str]) -> EditorRows {
        let rows = lines
            .iter()
            .map(|line| Row {
                text: vec![TextRun {
                    column: 0,
                    cells: u16::try_from(line.len()).unwrap(),
                    text: line.to_string(),
                    color: Rgba::WHITE,
                    bold: false,
                    italic: false,
                    underline: UnderlineStyle::None,
                    underline_color: Rgba::WHITE,
                    strikethrough: false,
                    wide: false,
                }],
                backgrounds: Vec::new(),
            })
            .collect();
        EditorRows {
            rows,
            cursor: Some(CursorSnapshot {
                row: 1,
                column: 2,
                cells: 1,
                shape: CursorShape::Beam,
                color: Rgba::WHITE,
                glyph: None,
            }),
            selection: vec![SelectionSpan {
                row: 0,
                column: 0,
                cells: 2,
            }],
        }
    }

    #[test]
    fn the_editor_replaces_the_input_line_under_the_chip() {
        let mut term = session();
        term.feed(b"\rjob done\r\n$ ");
        let mut view = BlockView::default();
        let editor = editor_rows(&["ls -l", "ab"]);
        let theme = Theme::builtin(Appearance::Dark);
        let interaction = Interaction {
            hover: None,
            editor: Some(&editor),
        };
        let composed = view.compose(&mut term, 5, 20, &theme, &LABELS, interaction);
        let rows: Vec<String> = composed.snapshot.rows.iter().map(text).collect();
        assert_eq!(rows, ["", "job done", "~/src", "ls -l", "ab"]);
        assert_eq!(view.source_at(1), Some(Source::Live { index: 0 }));
        assert_eq!(view.source_at(2), Some(Source::Chip));
        assert_eq!(view.editor_row(3), Some(0));
        assert_eq!(view.editor_row(4), Some(1));
        assert_eq!(view.editor_row(2), None);
        assert_eq!(view.editor_origin(), Some(3));
        let cursor = composed.snapshot.cursor.unwrap();
        assert_eq!(
            (cursor.row, cursor.column, cursor.shape),
            (4, 2, CursorShape::Beam)
        );
        assert!(composed.snapshot.selection.contains(&SelectionSpan {
            row: 3,
            column: 0,
            cells: 2
        }));
        view.scroll_by(1, 5);
        let scrolled = view.compose(&mut term, 5, 20, &theme, &LABELS, interaction);
        assert_eq!(text(&scrolled.snapshot.rows[4]), "ls -l");
        assert_eq!(view.editor_origin(), Some(4));
        assert_eq!(scrolled.snapshot.cursor, None);
        let plain = compose(&mut view, &mut term, 40);
        assert!(plain.snapshot.rows.iter().map(text).any(|row| row == "$"));
        assert_eq!(view.editor_origin(), None);
    }

    fn url(n: usize) -> String {
        format!("http://a.io/{n}{}", "x".repeat(n % 4))
    }

    struct Flood {
        term: Terminal,
        view: BlockView,
        line: fn(usize) -> String,
        printed: usize,
    }

    impl Flood {
        fn start(term: Terminal, output_limit: usize) -> Self {
            let mut flood = Self {
                term,
                view: BlockView::default(),
                line: url,
                printed: 0,
            };
            flood.term.set_spill_limits(20, 10);
            flood.term.set_output_limit(output_limit);
            flood.term.feed(b"seq\r\n");
            flood.term.feed(&mark(MarkerKind::CommandStart, "seq"));
            flood
        }

        fn print(&mut self, count: usize) {
            for n in self.printed..self.printed + count {
                self.term.feed(((self.line)(n) + "\r\n").as_bytes());
            }
            self.printed += count;
        }

        fn shed(&self) -> usize {
            let running = self.term.running_block().map(|(info, _)| info.id);
            let finished = self.term.blocks().first().map(|block| block.info.id);
            finished
                .or(running)
                .map_or(0, |oldest| self.term.shed_by(oldest).lines)
        }

        fn print_until_lines_go(&mut self) {
            let shed = self.shed();
            while self.shed() == shed {
                self.print(1);
            }
        }

        fn stored(&self, index: usize) -> String {
            let (_, lines) = self.term.running_block().unwrap();
            lines[index].text().to_string()
        }

        fn end(&mut self) {
            self.term.feed(&mark(MarkerKind::CommandEnd, "0"));
            self.term.feed(&prompt());
        }

        fn shown(&mut self) -> [String; 4] {
            let rows = compose(&mut self.view, &mut self.term, 8).snapshot.rows;
            [4, 5, 6, 7].map(|row| text(&rows[row]))
        }

        fn scroll(&mut self, rows: i64) -> [String; 4] {
            self.shown();
            self.view.scroll_by(rows, 8);
            self.shown()
        }

        fn select(&mut self, row: u16, clicks: usize) -> Option<String> {
            let at = self.view.position(row, 0);
            self.view.start_selection(&self.term, at, clicks);
            self.selected()
        }

        fn selected(&mut self) -> Option<String> {
            self.view.selected_text(&self.term)
        }

        fn link(&mut self, row: u16) -> Option<String> {
            let link = self.view.link_at(&mut self.term, row, 0)?;
            Some(link.target().to_string())
        }
    }

    #[test]
    fn what_is_shown_stays_while_the_oldest_lines_of_a_flood_go() {
        let mut flood = Flood::start(session(), 48_000);
        flood.print(300);
        let before = flood.scroll(20);
        assert!(before[0].starts_with("http://a.io/"), "{before:?}");
        assert_eq!(flood.term.blocks().len(), 2);
        let selected = flood.select(5, 3);
        assert_eq!(selected.as_ref(), Some(&before[1]));
        while flood.shed() == 0 {
            flood.print(10);
            assert_eq!(flood.shown(), before);
            assert_eq!(flood.selected(), selected);
        }
        assert!(flood.term.blocks().is_empty());
        let shed = flood.shed();
        while flood.shed() == shed {
            flood.print(10);
            assert_eq!(flood.shown(), before);
            assert_eq!(flood.selected(), selected);
        }
        flood.print(2_000);
        assert_eq!(flood.shown()[0], flood.stored(2));
        assert!(!flood.view.has_selection());
        flood.view.scroll_by(i64::from(u32::MAX), 8);
        flood.view.scroll_by(-1, 8);
        assert_eq!(flood.shown()[0], flood.stored(3));
        let last = url(flood.printed - 1);
        flood.end();
        flood.view.scroll_to_bottom();
        assert_eq!(flood.shown()[0], last);
        let before = flood.scroll(40);
        let lines = flood.term.blocks()[0].lines.len();
        for _ in 0..12 {
            flood.term.feed(&command("more", &"x\r\n".repeat(10), "0"));
            assert_eq!(flood.shown(), before);
        }
        assert!(flood.term.blocks()[0].lines.len() < lines);
    }

    #[test]
    fn what_the_mouse_and_a_copy_take_is_what_the_last_frame_showed() {
        let mut flood = Flood::start(session(), 48_000);
        flood.print(300);
        let before = flood.scroll(20);
        let [first, second, third, _] = before.clone().map(Some);
        assert_eq!(flood.select(5, 3), second);
        flood.print_until_lines_go();
        assert_eq!(flood.selected(), second);
        flood.print_until_lines_go();
        assert_eq!(flood.select(6, 2), third);
        flood.print_until_lines_go();
        assert_eq!(flood.link(4), first);
        assert_eq!(flood.link(0), None);
        flood.end();
        let id = flood.term.blocks()[0].info.id;
        assert_eq!(flood.view.block_at(&flood.term, 0), Some(id));
        assert_eq!(flood.view.block_at(&flood.term, 6), Some(id));
        assert_eq!((flood.link(4), flood.selected()), (first, third));
        assert_eq!(flood.shown(), before);
    }

    #[test]
    fn a_flood_that_ended_since_the_last_frame_stays_where_it_was() {
        for sheds in 1..=2 {
            let mut flood = Flood::start(session(), 48_000);
            flood.print(300);
            let before = flood.scroll(20);
            let selected = flood.select(5, 3);
            for _ in 0..sheds {
                flood.print_until_lines_go();
            }
            flood.end();
            assert_eq!(flood.shown(), before);
            assert_eq!(flood.selected(), selected);
            let shed = flood.shed();
            while flood.shed() == shed {
                flood.term.feed(&command("more", "x\r\n", "0"));
            }
            assert_eq!(flood.shown(), before);
            assert_eq!(flood.selected(), selected);
        }
    }

    #[test]
    fn a_list_whose_text_all_went_unseen_shows_the_oldest_that_is_left() {
        for ends in [false, true] {
            let mut flood = Flood::start(session(), 48_000);
            flood.print(300);
            flood.scroll(20);
            assert!(flood.select(5, 3).is_some());
            flood.print(2_000);
            let oldest = flood.stored(2);
            if ends {
                flood.end();
            }
            assert_eq!(flood.shown()[0], oldest);
            assert_eq!(flood.selected(), None);
            assert!(!flood.view.has_selection());
        }
    }

    #[test]
    fn a_list_nobody_looks_at_keeps_its_place_until_its_text_is_gone() {
        let mut unmeasured = 0;
        for start in 200..280 {
            for sheds in 1.. {
                let mut flood = Flood::start(session(), 48_000);
                flood.term.set_spill_limits(80, 40);
                flood.line = |n| format!("{n:06}漢字漢字漢字漢").repeat(1 + n % 3);
                flood.print(start);
                let before = flood.scroll(8);
                let rows = compose(&mut flood.view, &mut flood.term, 8).snapshot.rows;
                let first: usize = text(&rows[2])[..6].parse().unwrap();
                let selected = flood.select(5, 3);
                let (_, seen) = flood.view.spill.as_ref().unwrap();
                let measured = seen.shed.lines + seen.starts.len() - 1;
                for _ in 0..sheds {
                    flood.print_until_lines_go();
                }
                if first < flood.shed() {
                    break;
                }
                unmeasured += usize::from(flood.shed() > measured);
                if start % 2 == 0 {
                    flood.end();
                }
                assert_eq!(flood.shown(), before, "{start} {sheds}");
                assert_eq!(flood.selected(), selected, "{start} {sheds}");
            }
        }
        assert!(unmeasured > 10, "{unmeasured}");
    }

    #[test]
    fn lines_that_stay_are_not_measured_again_when_older_ones_go() {
        let mut flood = Flood::start(session(), 48_000);
        flood.print(300);
        flood.shown();
        let mark_rows = |output: &mut LineRows| *output.starts.last_mut().unwrap() += 1_000;
        let (_, output) = flood.view.spill.as_mut().unwrap();
        mark_rows(output);
        let rows = output.rows();
        let marked = output.shed.lines + output.starts.len() - 1;
        flood.print_until_lines_go();
        flood.shown();
        let (_, output) = flood.view.spill.as_ref().unwrap();
        let shed = output.shed;
        assert!(shed.lines > 0 && shed.lines < marked);
        assert_eq!(output.starts[marked - shed.lines], rows - shed.rows);
        flood.end();
        flood.shown();
        let id = flood.term.blocks()[0].info.id;
        let lines = flood.term.blocks()[0].lines.len();
        mark_rows(&mut flood.view.measures.get_mut(&id).unwrap().output);
        let shed = flood.shed();
        while flood.shed() == shed {
            flood.term.feed(&command("more", "x\r\n", "0"));
            flood.shown();
        }
        let left = lines - (flood.shed() - shed);
        assert_eq!(flood.view.measures[&id].output.rows(), left + 1_000);
    }

    #[test]
    fn a_selection_loses_only_the_text_that_is_gone() {
        let mut flood = Flood::start(session(), 48_000);
        flood.print(300);
        flood.shown();
        flood.view.select_all();
        flood.print_until_lines_go();
        let shed = flood.shed();
        let selected = flood.selected().unwrap();
        let expected: Vec<String> = (shed..=300).map(url).collect();
        assert_eq!(selected.lines().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn the_last_line_that_goes_takes_its_selection_along_and_the_next_one_keeps_it() {
        let mut flood = Flood::start(session(), 48_000);
        flood.print(300);
        flood.print_until_lines_go();
        let gone = flood.shed();
        for (line, stays) in [(gone - 1, false), (gone, true)] {
            let mut flood = Flood::start(session(), 48_000);
            flood.print(300);
            flood.shown();
            let output = flood.view.starts.last().unwrap() + flood.view.live.header;
            let at = Position {
                row: output + line,
                column: 0,
            };
            flood.view.start_selection(&flood.term, at, 3);
            let text = Some(url(line));
            assert_eq!(flood.selected(), text);
            flood.print_until_lines_go();
            assert_eq!(flood.selected(), text.filter(|_| stays));
            assert_eq!(flood.view.has_selection(), stays);
        }
    }

    #[test]
    fn a_clear_drops_the_selection_and_follows_the_output_again() {
        let mut fresh = session();
        fresh.clear_buffer();
        let mut first = Flood::start(fresh, 48_000);
        assert!(first.term.blocks().is_empty());
        first.line = |n| url(n).repeat(3);
        first.print(40);
        first.line = url;
        first.scroll(10);
        assert!(first.select(5, 3).is_some());
        let clear = mark(MarkerKind::Clear, "");
        first.term.feed(&clear);
        first.print(100);
        assert_eq!(first.selected(), None);
        assert!(!first.view.has_selection());
        let shown = compose(&mut first.view, &mut first.term, 90).snapshot.rows;
        assert!(first.view.following());
        let fresh = compose(&mut BlockView::default(), &mut first.term, 90);
        assert_eq!(shown, fresh.snapshot.rows);
        let mut idle = session();
        let mut view = BlockView::default();
        compose(&mut view, &mut idle, 40);
        view.start_selection(&idle, view.position(11, 0), 3);
        assert!(view.selected_text(&idle).is_some());
        idle.feed(&clear);
        assert_eq!(view.selected_text(&idle), None);
        assert!(!view.has_selection());
    }

    #[test]
    fn scrolling_pins_the_header_of_the_block_under_the_top() {
        let mut term = session();
        let mut view = BlockView::default();
        compose(&mut view, &mut term, 4);
        view.scroll_by(6, 4);
        let composed = compose(&mut view, &mut term, 4);
        let rows: Vec<String> = composed.snapshot.rows.iter().map(text).collect();
        assert_eq!(rows, ["~/src", "seq 4", "3", "4"]);
        assert!(
            composed
                .chrome
                .iter()
                .any(|item| item.kind == ChromeKind::Sticky)
        );
        assert!(!view.following());
        view.scroll_to_top();
        let top = compose(&mut view, &mut term, 4);
        assert_eq!(text(&top.snapshot.rows[0]), "~/src");
        assert_eq!(text(&top.snapshot.rows[2]), "1");
        assert!(
            top.chrome
                .iter()
                .all(|item| item.kind != ChromeKind::Sticky)
        );
    }

    #[test]
    fn selection_copies_output_only_and_clicks_toggle_blocks() {
        let mut term = session();
        let mut view = BlockView::default();
        compose(&mut view, &mut term, 40);
        let start = view.position(1, 0);
        view.start_selection(&term, start, 1);
        view.extend_selection(view.position(4, 3));
        assert_eq!(view.selected_text(&term).as_deref(), Some("1\n2\n3"));
        view.finish_selection(None);
        assert!(view.has_selection());
        let click = view.position(3, 0);
        let clicked = view.block_at(&term, 3);
        view.start_selection(&term, click, 1);
        view.finish_selection(clicked);
        assert!(!view.has_selection());
        assert_eq!(view.selected_block(), clicked);
        view.start_selection(&term, click, 1);
        view.finish_selection(clicked);
        assert_eq!(view.selected_block(), None);
        let (command, output) = BlockView::block_text(&term, clicked.unwrap()).unwrap();
        assert_eq!((command.as_str(), output.as_str()), ("seq 4", "1\n2\n3\n4"));
        view.start_selection(&term, view.position(1, 1), 2);
        assert_eq!(view.selected_text(&term).as_deref(), Some(""));
        view.start_selection(&term, view.position(3, 0), 2);
        assert_eq!(view.selected_text(&term).as_deref(), Some("2"));
        view.start_selection(&term, view.position(11, 0), 3);
        assert_eq!(view.selected_text(&term).as_deref(), Some("$"));
    }

    #[test]
    fn text_helpers_wrap_shorten_and_format() {
        assert_eq!(wrap_text("abcdef\nxy", 4), vec!["abcd", "ef", "xy"]);
        assert_eq!(wrap_text("中中中", 4), vec!["中中", "中"]);
        assert_eq!(wrap_text("", 4), vec![""]);
        assert_eq!(display_path("/Users/a", "/Users/a"), "~");
        assert_eq!(display_path("/Users/a/src", "/Users/a"), "~/src");
        assert_eq!(display_path("/Users/ab", "/Users/a"), "/Users/ab");
        assert_eq!(format_duration(Duration::from_millis(42)), "42ms");
        assert_eq!(format_duration(Duration::from_millis(1500)), "1.5s");
        assert_eq!(format_duration(Duration::from_secs(125)), "2m 05s");
        assert_eq!(format_duration(Duration::from_secs(3725)), "1h 02m");
    }

    #[test]
    fn git_heads_resolve_branches_worktrees_and_detached_commits() {
        let root = std::env::temp_dir().join(format!("rustle-git-{}", std::process::id()));
        let repo = root.join("repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(repo.join("src/deep")).unwrap();
        fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feature/x\n").unwrap();
        assert_eq!(
            git_branch(&repo.join("src/deep")).as_deref(),
            Some("feature/x")
        );
        let worktree = root.join("worktree");
        fs::create_dir_all(root.join("gitdir")).unwrap();
        fs::create_dir_all(&worktree).unwrap();
        fs::write(root.join("gitdir/HEAD"), "0123456789abcdef\n").unwrap();
        fs::write(worktree.join(".git"), "gitdir: ../gitdir\n").unwrap();
        assert_eq!(git_branch(&worktree).as_deref(), Some("0123456"));
        assert_eq!(git_branch(Path::new("/")), None);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn badges_sit_at_the_right_edge_only_when_they_fit() {
        let mut row = Row::default();
        let mut column = 0;
        push_text(&mut row, &mut column, 20, "~/a", Rgba::WHITE, false);
        badge(&mut row, "✕ 1", Rgba::WHITE, 20);
        assert_eq!(row.text.last().map(|run| run.column), Some(17));
        let mut full = Row::default();
        let mut column = 0;
        push_text(&mut full, &mut column, 6, "~/abcd", Rgba::WHITE, false);
        badge(&mut full, "✕ 1", Rgba::WHITE, 6);
        assert_eq!(full.text.len(), 1);
    }

    #[test]
    fn a_long_folder_leaves_room_for_the_status() {
        let fit = |room| fit_folder("~/projects/rustle", Some("main"), Some("3.1s"), room);
        assert_eq!(fit(29), ("~/projects/rustle".into(), "  main  3.1s".into()));
        assert_eq!(fit(26), ("…ojects/rustle".into(), "  main  3.1s".into()));
        assert_eq!(fit(20), ("…ojects/rustle".into(), "  3.1s".into()));
        assert_eq!(fit(15), ("…rojects/rustle".into(), String::new()));
        assert_eq!(keep_end("ab中中", 4), "…中");
        assert_eq!(keep_end("abc", 1), "…");
    }

    #[test]
    fn a_blank_that_completing_a_name_left_takes_no_row_of_its_own() {
        for (command, columns, rows) in [("cat file ", 4, 3), ("cat file ", 9, 2), ("a\nb ", 1, 3)]
        {
            let info = BlockInfo {
                command: command.to_string(),
                ..session().blocks().last().unwrap().info.clone()
            };
            assert_eq!(header_rows(&info, columns), rows, "{command:?}");
        }
    }

    #[test]
    fn a_failed_command_shows_its_code_after_any_folder() {
        let theme = Theme::builtin(Appearance::Dark);
        let info = BlockInfo {
            cwd: format!("/tmp/{}end", "deep/".repeat(20)),
            exit: Some(1),
            ..session().blocks().last().unwrap().info.clone()
        };
        let status = failure(&info, &theme, &LABELS);
        let rows = header(&info, 20, &theme, &LABELS, Some("main"), status);
        let meta: String = rows[0].text.iter().map(|run| run.text.as_str()).collect();
        assert!(meta.starts_with('…') && meta.contains("/end"), "{meta}");
        assert!(meta.ends_with("✕ 1") && !meta.contains("main"), "{meta}");
        assert_eq!(rows[0].text.last().map(|run| run.column), Some(17));
        let fine = BlockInfo {
            exit: Some(0),
            ..info
        };
        assert_eq!(failure(&fine, &theme, &LABELS), None);
    }
}
