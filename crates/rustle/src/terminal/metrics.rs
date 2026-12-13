use std::collections::VecDeque;
use std::time::{Duration, Instant};

use std::sync::Arc;

use gpui::{
    Bounds, Font, FontFeatures, FontStyle, FontWeight, Pixels, Point, SharedString, Size, Window,
    point, px,
};
use rustle_term::{GridSize, Side, ViewportPoint};

use super::TerminalSettings;

pub const PADDING_X: f32 = 10.0;
pub const PADDING_Y: f32 = 6.0;
const FALLBACK_ADVANCE: f32 = 0.6;
const STATS_WINDOW: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellMetrics {
    pub width: Pixels,
    pub height: Pixels,
    pub font_size: Pixels,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    family: SharedString,
    ligatures: bool,
}

impl Face {
    /// Takes the family and ligature choice the terminal draws with.
    ///
    /// # Arguments
    /// * `settings` - The terminal settings.
    ///
    /// # Returns
    /// The face.
    pub fn of(settings: &TerminalSettings) -> Self {
        Self {
            family: settings.family.clone(),
            ligatures: settings.ligatures,
        }
    }

    /// Builds the terminal font for a weight and slant.
    ///
    /// # Arguments
    /// * `bold` - Use the bold face.
    /// * `italic` - Use the italic face.
    ///
    /// # Returns
    /// The font description; ligatures stay at the font's default when on, and are off otherwise.
    pub fn font(&self, bold: bool, italic: bool) -> Font {
        let features = if self.ligatures {
            Vec::new()
        } else {
            vec![("calt".into(), 0), ("liga".into(), 0)]
        };
        Font {
            family: self.family.clone(),
            features: FontFeatures(Arc::new(features)),
            fallbacks: None,
            weight: if bold {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            },
            style: if italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
        }
    }
}

impl CellMetrics {
    /// Measures the cell of the terminal font, snapped to device pixels.
    ///
    /// # Arguments
    /// * `window` - The window, for its text system and scale factor.
    /// * `settings` - The terminal settings: family, size and line height.
    ///
    /// # Returns
    /// The cell width and height.
    pub fn measure(window: &Window, settings: &TerminalSettings) -> Self {
        let size = px(settings.font_size);
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(&Face::of(settings).font(false, false));
        let advance = text_system
            .advance(font_id, size, 'm')
            .map(|advance| advance.width)
            .unwrap_or(size * FALLBACK_ADVANCE);
        let scale = window.scale_factor();
        let snap = |value: Pixels| px((f32::from(value) * scale).round().max(1.0) / scale);
        Self {
            width: snap(advance),
            height: snap(size * settings.line_height),
            font_size: size,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneLayout {
    pub bounds: Bounds<Pixels>,
    pub metrics: CellMetrics,
    pub columns: u16,
    pub rows: u16,
}

impl PaneLayout {
    /// Fits a grid of cells inside the pane bounds.
    ///
    /// # Arguments
    /// * `bounds` - The pane bounds in window coordinates.
    /// * `metrics` - The cell size.
    ///
    /// # Returns
    /// The layout, at least 2 columns by 1 row.
    pub fn new(bounds: Bounds<Pixels>, metrics: CellMetrics) -> Self {
        let fit = |space: Pixels, padding: f32, cell: Pixels| {
            let cells = ((f32::from(space) - 2.0 * padding) / f32::from(cell)).floor();
            cells.clamp(1.0, f32::from(u16::MAX)) as u16
        };
        Self {
            bounds,
            metrics,
            columns: fit(bounds.size.width, PADDING_X, metrics.width).max(2),
            rows: fit(bounds.size.height, PADDING_Y, metrics.height),
        }
    }

    /// Returns the top-left corner of the first cell.
    ///
    /// # Returns
    /// The grid origin in window coordinates.
    pub fn origin(&self) -> Point<Pixels> {
        point(
            self.bounds.left() + px(PADDING_X),
            self.bounds.top() + px(PADDING_Y),
        )
    }

    /// Returns the grid size handed to the terminal and the PTY.
    ///
    /// # Returns
    /// Columns, rows and the cell size in whole pixels.
    pub fn grid_size(&self) -> GridSize {
        let whole = |value: Pixels| f32::from(value).round().clamp(1.0, f32::from(u16::MAX)) as u16;
        GridSize {
            columns: self.columns,
            rows: self.rows,
            cell_width: whole(self.metrics.width),
            cell_height: whole(self.metrics.height),
        }
    }

    /// Returns the bounds of a run of cells.
    ///
    /// # Arguments
    /// * `row` - Viewport row.
    /// * `column` - First column.
    /// * `cells` - Number of columns.
    ///
    /// # Returns
    /// The rectangle in window coordinates.
    pub fn cell_bounds(&self, row: u16, column: u16, cells: u16) -> Bounds<Pixels> {
        let origin = self.origin();
        Bounds::new(
            point(
                origin.x + self.metrics.width * f32::from(column),
                origin.y + self.metrics.height * f32::from(row),
            ),
            Size::new(self.metrics.width * f32::from(cells), self.metrics.height),
        )
    }

    /// Finds the cell under a window position, clamped to the grid.
    ///
    /// # Arguments
    /// * `position` - The mouse position.
    ///
    /// # Returns
    /// The cell and which half of it was hit.
    pub fn cell_at(&self, position: Point<Pixels>) -> (ViewportPoint, Side) {
        let origin = self.origin();
        let x = f32::from(position.x - origin.x) / f32::from(self.metrics.width);
        let y = f32::from(position.y - origin.y) / f32::from(self.metrics.height);
        let column = x.floor().clamp(0.0, f32::from(self.columns - 1)) as u16;
        let row = y.floor().clamp(0.0, f32::from(self.rows.saturating_sub(1))) as u16;
        let side = if x - x.floor() < 0.5 || x < 0.0 {
            Side::Left
        } else {
            Side::Right
        };
        (ViewportPoint { row, column }, side)
    }
}

#[derive(Debug, Default)]
pub struct FrameStats {
    frames: VecDeque<Instant>,
    last_frame_time: Duration,
}

impl FrameStats {
    /// Records a painted frame and how long building it took.
    ///
    /// # Arguments
    /// * `started` - When the frame's prepaint began.
    pub fn record(&mut self, started: Instant) {
        let now = Instant::now();
        self.last_frame_time = now.duration_since(started);
        self.frames.push_back(now);
        while self
            .frames
            .front()
            .is_some_and(|frame| now.duration_since(*frame) > STATS_WINDOW)
        {
            self.frames.pop_front();
        }
    }

    /// Formats the overlay text.
    ///
    /// # Returns
    /// Frames in the last second and the last frame's build time.
    pub fn label(&self) -> String {
        let now = Instant::now();
        let fps = self
            .frames
            .iter()
            .filter(|frame| now.duration_since(**frame) <= STATS_WINDOW)
            .count();
        format!(
            "{fps} fps · {:.1} ms",
            self.last_frame_time.as_secs_f64() * 1000.0
        )
    }
}
