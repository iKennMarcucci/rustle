use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId, Pixels,
    TextAlign, Window, point, relative,
};
use rustle_core::color::Rgba;
use rustle_term::{TextRun, UnderlineStyle};
use rustle_ui::state::ToHsla;

use super::TerminalSettings;
use super::element::shape_run;
use super::metrics::{CellMetrics, Face};

pub struct SampleSpan {
    pub text: &'static str,
    pub color: Rgba,
    pub bold: bool,
    pub italic: bool,
}

pub struct FontSample {
    lines: Vec<Vec<SampleSpan>>,
}

pub struct SamplePaint {
    metrics: CellMetrics,
    lines: Vec<Vec<(gpui::Point<Pixels>, gpui::ShapedLine)>>,
}

impl FontSample {
    /// Creates a few lines drawn exactly as the terminal draws its text.
    ///
    /// # Arguments
    /// * `lines` - Coloured spans of each line.
    ///
    /// # Returns
    /// The element.
    pub fn new(lines: Vec<Vec<SampleSpan>>) -> Self {
        Self { lines }
    }
}

/// Turns a sample span into the run the terminal would shape for those cells.
///
/// # Arguments
/// * `span` - The span.
/// * `column` - Its first column.
///
/// # Returns
/// The run.
fn run_of(span: &SampleSpan, column: u16) -> TextRun {
    TextRun {
        column,
        cells: u16::try_from(span.text.chars().count()).unwrap_or(u16::MAX),
        text: span.text.to_string(),
        color: span.color,
        bold: span.bold,
        italic: span.italic,
        underline: UnderlineStyle::None,
        underline_color: span.color,
        strikethrough: false,
        wide: false,
    }
}

impl Element for FontSample {
    type RequestLayoutState = CellMetrics;
    type PrepaintState = SamplePaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let metrics = CellMetrics::measure(window, &TerminalSettings::get(cx));
        let rows = u16::try_from(self.lines.len()).unwrap_or(u16::MAX);
        let mut style = gpui::Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = (metrics.height * f32::from(rows)).into();
        (window.request_layout(style, [], cx), metrics)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        metrics: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let face = Face::of(&TerminalSettings::get(cx));
        let lines = self
            .lines
            .iter()
            .enumerate()
            .map(|(row, spans)| {
                let top = bounds.top() + metrics.height * row as f32;
                let mut column = 0u16;
                spans
                    .iter()
                    .map(|span| {
                        let run = run_of(span, column);
                        column = column.saturating_add(run.cells);
                        let origin =
                            point(bounds.left() + metrics.width * f32::from(run.column), top);
                        let line = shape_run(&run, span.color.hsla(), &face, metrics, window);
                        (origin, line)
                    })
                    .collect()
            })
            .collect();
        SamplePaint {
            metrics: *metrics,
            lines,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        painted: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            for (origin, line) in painted.lines.iter().flatten() {
                line.paint(
                    *origin,
                    painted.metrics.height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                )
                .ok();
            }
        });
    }
}
