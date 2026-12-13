use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ElementId, Hsla, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Pixels, RenderOnce, Role, SharedString, Styled, Window, canvas, div,
    linear_color_stop, linear_gradient, prelude::*, px,
};
use rustle_core::metrics::spacing;

use crate::button::{PressKeepsFocus, focus_ring};
use crate::layout::DragGhost;
use crate::state::{ToHsla, UiExt};

pub type ChangeHandler = Rc<dyn Fn(&f32, &mut Window, &mut App) + 'static>;

const WIDTH: f32 = 160.0;
const HEIGHT: f32 = 20.0;
const TRACK: f32 = 4.0;
const GRADIENT_TRACK: f32 = 10.0;
const KNOB: f32 = 14.0;
const TO_RIGHT: f32 = 90.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SliderDrag {
    pub slider: ElementId,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub min: f32,
    pub max: f32,
    pub step: f32,
}

impl Range {
    /// Rounds a value to the nearest step inside the range.
    ///
    /// # Arguments
    /// * `value` - Any value.
    ///
    /// # Returns
    /// The stepped value, clamped to the range.
    pub fn snap(&self, value: f32) -> f32 {
        let steps = ((value - self.min) / self.step).round();
        let snapped = self.min + steps * self.step;
        let decimals = 1000.0;
        ((snapped * decimals).round() / decimals).clamp(self.min, self.max)
    }

    /// Places a value along the track.
    ///
    /// # Arguments
    /// * `value` - A value inside the range.
    ///
    /// # Returns
    /// 0 at the minimum, 1 at the maximum.
    pub fn fraction(&self, value: f32) -> f32 {
        if self.max <= self.min {
            return 0.0;
        }
        ((value - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
    }

    /// Reads the value under a point of the track.
    ///
    /// # Arguments
    /// * `x` - The pointer's x.
    /// * `bounds` - The slider's bounds.
    ///
    /// # Returns
    /// The stepped value there.
    pub fn at(&self, x: Pixels, bounds: Bounds<Pixels>) -> f32 {
        let travel = f32::from(bounds.size.width) - KNOB;
        let offset = f32::from(x - bounds.left()) - KNOB / 2.0;
        let fraction = if travel > 0.0 {
            (offset / travel).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.snap(self.min + fraction * (self.max - self.min))
    }

    /// Moves a value by whole steps, or to an end.
    ///
    /// # Arguments
    /// * `value` - The current value.
    /// * `key` - The key pressed.
    ///
    /// # Returns
    /// The new value, or `None` for a key the slider does not use.
    pub fn nudge(&self, value: f32, key: &str) -> Option<f32> {
        let moved = match key {
            "left" | "down" => value - self.step,
            "right" | "up" => value + self.step,
            "pageup" => value + self.step * 10.0,
            "pagedown" => value - self.step * 10.0,
            "home" => self.min,
            "end" => self.max,
            _ => return None,
        };
        Some(self.snap(moved))
    }
}

#[derive(IntoElement)]
pub struct Slider {
    id: ElementId,
    value: f32,
    range: Range,
    label: Option<SharedString>,
    shown: Option<SharedString>,
    gradient: Vec<Hsla>,
    on_change: Option<ChangeHandler>,
}

impl Slider {
    /// Creates a horizontal slider over a stepped range.
    ///
    /// # Arguments
    /// * `id` - Stable element id.
    /// * `value` - The current value.
    /// * `range` - Minimum, maximum and step.
    ///
    /// # Returns
    /// The slider.
    pub fn new(id: impl Into<ElementId>, value: f32, range: Range) -> Self {
        Self {
            id: id.into(),
            value,
            range,
            label: None,
            shown: None,
            gradient: Vec::new(),
            on_change: None,
        }
    }

    /// Paints the track with colors spread evenly from end to end, as color sliders do.
    ///
    /// # Arguments
    /// * `stops` - Two or more colors, left to right.
    ///
    /// # Returns
    /// The slider.
    pub fn gradient(mut self, stops: Vec<Hsla>) -> Self {
        self.gradient = stops;
        self
    }

    /// Names the slider for accessibility.
    ///
    /// # Arguments
    /// * `label` - The name read out.
    ///
    /// # Returns
    /// The slider.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Sets the value text read out and shown beside the track.
    ///
    /// # Arguments
    /// * `shown` - The formatted value, such as "13 pt".
    ///
    /// # Returns
    /// The slider.
    pub fn shown(mut self, shown: impl Into<SharedString>) -> Self {
        self.shown = Some(shown.into());
        self
    }

    /// Sets the handler receiving each new stepped value.
    ///
    /// # Arguments
    /// * `handler` - Called only when the value changes.
    ///
    /// # Returns
    /// The slider.
    pub fn on_change(mut self, handler: impl Fn(&f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let fill = theme.accent_fill.hsla();
        let track = theme.surface[3].hsla();
        let knob = theme.on_accent.hsla();
        let knob_border = theme.accent_fill.hsla();
        let value_color = theme.text.secondary.hsla();
        let ring = focus_ring(theme);
        let range = self.range;
        let value = range.snap(self.value);
        let fraction = range.fraction(value);
        let knob_left = (WIDTH - KNOB) * fraction;
        let bounds = window.use_keyed_state(
            ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "bounds".into()),
            cx,
            |_, _| Bounds::<Pixels>::default(),
        );
        let report = {
            let handler = self.on_change.clone();
            move |next: f32, window: &mut Window, cx: &mut App| {
                if let Some(handler) = handler.as_ref()
                    && (next - value).abs() > f32::EPSILON
                {
                    handler(&next, window, cx);
                }
            }
        };
        let press = report.clone();
        let press_bounds = bounds.clone();
        let drag = report.clone();
        let keys = report;
        let slider = self.id.clone();
        let drag_id = self.id.clone();
        let painted = if self.gradient.len() >= 2 {
            gradient_track(&self.gradient)
        } else {
            plain_track(track, fill, fraction)
        };
        div()
            .flex()
            .items_center()
            .gap(px(spacing::S8))
            .child(
                div()
                    .id(self.id.clone())
                    .role(Role::Slider)
                    .when_some(self.label, |el, label| el.aria_label(label))
                    .when_some(self.shown.clone(), |el, shown| el.aria_value(shown))
                    .aria_numeric_value(f64::from(value))
                    .aria_min_numeric_value(f64::from(range.min))
                    .aria_max_numeric_value(f64::from(range.max))
                    .aria_numeric_value_step(f64::from(range.step))
                    .relative()
                    .flex_none()
                    .w(px(WIDTH))
                    .h(px(HEIGHT))
                    .rounded_full()
                    .focusable()
                    .press_keeps_focus()
                    .tab_stop(true)
                    .cursor_pointer()
                    .focus_visible(move |style| style.shadow(ring))
                    .child(
                        canvas(
                            move |area, _, cx| bounds.update(cx, |stored, _| *stored = area),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(painted)
                    .child(
                        div()
                            .absolute()
                            .top(px((HEIGHT - KNOB) / 2.0))
                            .left(px(knob_left))
                            .size(px(KNOB))
                            .rounded_full()
                            .bg(knob)
                            .border_1()
                            .border_color(knob_border)
                            .shadow_sm(),
                    )
                    .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                        let area = *press_bounds.read(cx);
                        press(range.at(event.position.x, area), window, cx);
                    })
                    .on_drag(SliderDrag { slider }, |_, _, _, cx| cx.new(|_| DragGhost))
                    .on_drag_move::<SliderDrag>(move |event, window, cx| {
                        if event.drag(cx).slider != drag_id {
                            return;
                        }
                        drag(range.at(event.event.position.x, event.bounds), window, cx);
                    })
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        let modified = event.keystroke.modifiers.modified();
                        if let Some(next) = (!modified)
                            .then(|| range.nudge(value, &event.keystroke.key))
                            .flatten()
                        {
                            keys(next, window, cx);
                            cx.stop_propagation();
                        }
                    }),
            )
            .when_some(self.shown, |el, shown| {
                el.child(
                    div()
                        .flex_none()
                        .min_w(px(spacing::S40))
                        .text_color(value_color)
                        .child(shown),
                )
            })
    }
}

/// Draws the plain track with the part up to the value filled.
///
/// # Arguments
/// * `track` - The empty track color.
/// * `fill` - The filled part's color.
/// * `fraction` - Where the value sits, 0 to 1.
///
/// # Returns
/// The track.
fn plain_track(track: Hsla, fill: Hsla, fraction: f32) -> AnyElement {
    div()
        .absolute()
        .left(px(KNOB / 2.0))
        .right(px(KNOB / 2.0))
        .top(px((HEIGHT - TRACK) / 2.0))
        .h(px(TRACK))
        .rounded_full()
        .bg(track)
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(fill)
                .w(px((WIDTH - KNOB) * fraction)),
        )
        .into_any_element()
}

/// Draws a taller track painted with color stops.
///
/// # Arguments
/// * `stops` - Two or more colors, left to right.
///
/// # Returns
/// The track, one two-color gradient per pair of neighbouring stops.
fn gradient_track(stops: &[Hsla]) -> AnyElement {
    let length = WIDTH - KNOB;
    let pieces = stops
        .windows(2)
        .zip(spans(stops.len()))
        .map(|(pair, (start, width))| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(length * start))
                .w(px((length * width).ceil() + 1.0))
                .bg(linear_gradient(
                    TO_RIGHT,
                    linear_color_stop(pair[0], 0.0),
                    linear_color_stop(pair[1], 1.0),
                ))
        });
    div()
        .absolute()
        .left(px(KNOB / 2.0))
        .right(px(KNOB / 2.0))
        .top(px((HEIGHT - GRADIENT_TRACK) / 2.0))
        .h(px(GRADIENT_TRACK))
        .rounded_full()
        .overflow_hidden()
        .children(pieces)
        .into_any_element()
}

/// Splits the track evenly between neighbouring color stops.
///
/// # Arguments
/// * `stops` - How many colors there are.
///
/// # Returns
/// The start and width of each piece, as fractions of the track.
fn spans(stops: usize) -> Vec<(f32, f32)> {
    let pieces = stops.saturating_sub(1);
    (0..pieces)
        .map(|index| {
            let width = 1.0 / pieces as f32;
            (index as f32 * width, width)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    const SIZES: Range = Range {
        min: 8.0,
        max: 32.0,
        step: 1.0,
    };
    const LINES: Range = Range {
        min: 1.0,
        max: 2.0,
        step: 0.05,
    };

    #[test]
    fn values_snap_to_steps_inside_the_range() {
        assert_eq!(SIZES.snap(12.4), 12.0);
        assert_eq!(SIZES.snap(40.0), 32.0);
        assert_eq!(SIZES.snap(2.0), 8.0);
        assert_eq!(LINES.snap(1.26), 1.25);
        assert_eq!(LINES.snap(1.274), 1.25);
        assert_eq!(LINES.snap(1.276), 1.3);
    }

    #[test]
    fn the_track_maps_ends_to_the_range_ends() {
        let bounds = Bounds::new(point(px(100.0), px(0.0)), size(px(WIDTH), px(HEIGHT)));
        assert_eq!(SIZES.at(px(100.0), bounds), 8.0);
        assert_eq!(SIZES.at(px(100.0 + WIDTH), bounds), 32.0);
        assert_eq!(SIZES.at(px(100.0 + WIDTH / 2.0), bounds), 20.0);
        assert_eq!(SIZES.fraction(20.0), 0.5);
    }

    #[test]
    fn keys_move_by_steps_and_jump_to_the_ends() {
        assert_eq!(SIZES.nudge(13.0, "right"), Some(14.0));
        assert_eq!(SIZES.nudge(13.0, "down"), Some(12.0));
        assert_eq!(SIZES.nudge(31.0, "pageup"), Some(32.0));
        assert_eq!(SIZES.nudge(13.0, "home"), Some(8.0));
        assert_eq!(LINES.nudge(1.25, "up"), Some(1.3));
        assert_eq!(SIZES.nudge(13.0, "a"), None);
    }

    #[test]
    fn color_stops_share_the_track_evenly() {
        assert_eq!(spans(2), vec![(0.0, 1.0)]);
        assert_eq!(spans(3), vec![(0.0, 0.5), (0.5, 0.5)]);
        let hue = spans(7);
        assert_eq!(hue.len(), 6);
        let (last_start, last_width) = hue[5];
        assert!((last_start + last_width - 1.0).abs() < 1e-6);
        assert!(spans(1).is_empty());
    }
}
