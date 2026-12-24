use gpui::{
    AnyElement, App, AppContext, Axis, Context, CursorStyle, ElementId, Empty, FontWeight,
    IntoElement, MouseButton, ParentElement, Pixels, Render, RenderOnce, Role, ScrollHandle,
    SharedString, Styled, Window, div, point, prelude::*, px,
};
use rustle_core::metrics::{font_size, font_weight, radius, size, spacing};

use crate::icon::{Icon, IconView};
use crate::state::{ToHsla, UiExt};

const THUMB_MARGIN: f32 = 2.0;

#[derive(IntoElement)]
pub struct Card {
    children: Vec<AnyElement>,
}

impl Card {
    /// Creates an empty bordered card for a group of related controls.
    ///
    /// # Returns
    /// The card.
    pub fn new() -> Self {
        Self {
            children: Vec::new(),
        }
    }
}

impl Default for Card {
    fn default() -> Self {
        Self::new()
    }
}

impl ParentElement for Card {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Card {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S8))
            .p(px(spacing::S8))
            .rounded(px(radius::CONTROL + 2.0))
            .bg(theme.surface[1].hsla())
            .border_1()
            .border_color(theme.border.subtle.hsla())
            .children(self.children)
    }
}

#[derive(IntoElement)]
pub struct SettingRow {
    label: SharedString,
    description: Option<SharedString>,
    control: Option<AnyElement>,
}

impl SettingRow {
    /// Creates a settings row with a label on the left.
    ///
    /// # Arguments
    /// * `label` - What the setting is.
    ///
    /// # Returns
    /// The row, without a description or control yet.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            description: None,
            control: None,
        }
    }

    /// Adds a one-line explanation under the label.
    ///
    /// # Arguments
    /// * `text` - The explanation.
    ///
    /// # Returns
    /// The row.
    pub fn description(mut self, text: impl Into<SharedString>) -> Self {
        self.description = Some(text.into());
        self
    }

    /// Puts the control that changes the setting on the right.
    ///
    /// # Arguments
    /// * `control` - A switch, segmented control, button or field.
    ///
    /// # Returns
    /// The row.
    pub fn control(mut self, control: impl IntoElement) -> Self {
        self.control = Some(control.into_any_element());
        self
    }
}

impl RenderOnce for SettingRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(spacing::S16))
            .py(px(spacing::S12))
            .border_b_1()
            .border_color(theme.border.subtle.hsla())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(spacing::S2))
                    .child(
                        div()
                            .text_size(px(font_size::MD))
                            .font_weight(FontWeight(font_weight::MEDIUM))
                            .text_color(theme.text.primary.hsla())
                            .child(self.label),
                    )
                    .when_some(self.description, |el, text| {
                        el.child(
                            div()
                                .text_size(px(font_size::SM))
                                .text_color(theme.text.secondary.hsla())
                                .child(text),
                        )
                    }),
            )
            .when_some(self.control, |el, control| {
                el.child(div().flex_none().child(control))
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerTone {
    Info,
    Error,
}

#[derive(IntoElement)]
pub struct Banner {
    id: ElementId,
    tone: BannerTone,
    title: SharedString,
    lines: Vec<SharedString>,
    actions: Vec<AnyElement>,
}

impl Banner {
    /// Creates a notice that stays at the top of a page until its cause is gone.
    ///
    /// # Arguments
    /// * `id` - Element id, unique on the page.
    /// * `tone` - Info or error.
    /// * `title` - What the notice is about.
    ///
    /// # Returns
    /// The banner, without details or actions yet.
    pub fn new(id: impl Into<ElementId>, tone: BannerTone, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            tone,
            title: title.into(),
            lines: Vec::new(),
            actions: Vec::new(),
        }
    }

    /// Adds one line of detail under the title.
    ///
    /// # Arguments
    /// * `line` - The detail.
    ///
    /// # Returns
    /// The banner.
    pub fn line(mut self, line: impl Into<SharedString>) -> Self {
        self.lines.push(line.into());
        self
    }

    /// Adds a button under the details.
    ///
    /// # Arguments
    /// * `action` - The button.
    ///
    /// # Returns
    /// The banner.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
}

impl RenderOnce for Banner {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (icon, color) = match self.tone {
            BannerTone::Info => (Icon::Info, theme.status.info),
            BannerTone::Error => (Icon::Warning, theme.status.error),
        };
        let has_actions = !self.actions.is_empty();
        div()
            .id(self.id)
            .role(Role::Alert)
            .aria_label(self.title.clone())
            .flex()
            .gap(px(spacing::S8))
            .p(px(spacing::S12))
            .rounded(px(radius::CONTROL + 2.0))
            .bg(theme.surface[1].hsla())
            .border_1()
            .border_color(color.hsla())
            .child(
                div()
                    .flex_none()
                    .pt(px(1.0))
                    .child(IconView::new(icon, color.hsla())),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(spacing::S4))
                    .child(
                        div()
                            .text_size(px(font_size::MD))
                            .font_weight(FontWeight(font_weight::MEDIUM))
                            .text_color(theme.text.primary.hsla())
                            .child(self.title),
                    )
                    .children(self.lines.into_iter().map(|line| {
                        div()
                            .text_size(px(font_size::SM))
                            .text_color(theme.text.secondary.hsla())
                            .child(line)
                    }))
                    .when(has_actions, |el| {
                        el.child(
                            div()
                                .flex()
                                .gap(px(spacing::S8))
                                .pt(px(spacing::S4))
                                .children(self.actions),
                        )
                    }),
            )
    }
}

pub struct DragGhost;

impl Render for DragGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrollbarDrag {
    pub area: ElementId,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ThumbGeometry {
    top: f32,
    height: f32,
    travel: f32,
    max_offset: f32,
}

/// Computes the scrollbar thumb from the last layout of a scroll handle.
///
/// # Arguments
/// * `handle` - The scroll handle of the scrolling element.
///
/// # Returns
/// The thumb geometry, or `None` when the content fits.
fn thumb_geometry(handle: &ScrollHandle) -> Option<ThumbGeometry> {
    let viewport = f32::from(handle.bounds().size.height);
    let max_offset = f32::from(handle.max_offset().y);
    if max_offset < 0.5 || viewport <= 0.0 {
        return None;
    }
    let track = viewport - 2.0 * THUMB_MARGIN;
    let height = (track * viewport / (viewport + max_offset))
        .max(size::SCROLLBAR_MIN_THUMB)
        .min(track);
    let travel = (track - height).max(0.0);
    let progress = (-f32::from(handle.offset().y) / max_offset).clamp(0.0, 1.0);
    Some(ThumbGeometry {
        top: THUMB_MARGIN + travel * progress,
        height,
        travel,
        max_offset,
    })
}

#[derive(IntoElement)]
pub struct ScrollArea {
    id: ElementId,
    handle: ScrollHandle,
    content: AnyElement,
    max_height: Option<Pixels>,
}

impl ScrollArea {
    /// Wraps content in a vertical scroller with a themed overlay scrollbar.
    ///
    /// # Arguments
    /// * `id` - Stable element id.
    /// * `handle` - A scroll handle owned by the parent view.
    /// * `content` - The scrolled content.
    ///
    /// # Returns
    /// The scroll area.
    pub fn new(id: impl Into<ElementId>, handle: ScrollHandle, content: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            handle,
            content: content.into_any_element(),
            max_height: None,
        }
    }

    /// Makes the area as high as its content up to a limit, instead of filling its parent.
    ///
    /// # Arguments
    /// * `height` - The limit, from which on it scrolls.
    ///
    /// # Returns
    /// The scroll area.
    pub fn max_height(mut self, height: Pixels) -> Self {
        self.max_height = Some(height);
        self
    }
}

impl RenderOnce for ScrollArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let idle = theme.border.strong.hsla();
        let active = theme.text.tertiary.hsla();
        let grab = window.use_keyed_state(
            ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "grab".into()),
            cx,
            |_, _| 0.0_f32,
        );
        let geometry = thumb_geometry(&self.handle);
        let group: SharedString = format!("scroll-{}", self.id).into();
        let area_id = self.id.clone();
        let drag_handle = self.handle.clone();
        let drag_grab = grab.clone();
        div()
            .relative()
            .map(|el| match self.max_height {
                Some(height) => el.w_full().max_h(height).flex().flex_col(),
                None => el.size_full(),
            })
            .min_h_0()
            .group(group.clone())
            .on_drag_move::<ScrollbarDrag>(move |event, window, cx| {
                if event.drag(cx).area != area_id {
                    return;
                }
                let Some(geometry) = thumb_geometry(&drag_handle) else {
                    return;
                };
                cx.set_active_drag_cursor_style(CursorStyle::Arrow, window);
                let top = f32::from(event.event.position.y - drag_handle.bounds().top())
                    - THUMB_MARGIN
                    - *drag_grab.read(cx);
                let progress = if geometry.travel > 0.0 {
                    (top / geometry.travel).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let offset = drag_handle.offset();
                drag_handle.set_offset(point(offset.x, px(-progress * geometry.max_offset)));
                window.refresh();
            })
            .child(
                div()
                    .id(self.id.clone())
                    .map(|el| match self.max_height {
                        Some(_) => el.w_full().min_h_0(),
                        None => el.size_full(),
                    })
                    .overflow_y_scroll()
                    .track_scroll(&self.handle)
                    .child(self.content),
            )
            .when_some(geometry, |el, geometry| {
                let handle = self.handle.clone();
                let drag = ScrollbarDrag {
                    area: self.id.clone(),
                };
                el.child(
                    div()
                        .id(ElementId::NamedChild(
                            std::sync::Arc::new(self.id.clone()),
                            "thumb".into(),
                        ))
                        .absolute()
                        .right(px(THUMB_MARGIN))
                        .top(px(geometry.top))
                        .w(px(size::SCROLLBAR))
                        .h(px(geometry.height))
                        .rounded_full()
                        .bg(idle)
                        .group_hover(group, move |style| {
                            style.w(px(size::SCROLLBAR_HOVER)).bg(active)
                        })
                        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                            let thumb_top = f32::from(handle.bounds().top()) + geometry.top;
                            let offset = f32::from(event.position.y) - thumb_top;
                            grab.update(cx, |grab, _| *grab = offset);
                            cx.stop_propagation();
                        })
                        .on_drag(drag, |_, _, _, cx| cx.new(|_| DragGhost)),
                )
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResizeDrag {
    pub id: SharedString,
}

#[derive(IntoElement)]
pub struct ResizeHandle {
    id: SharedString,
    axis: Axis,
}

impl ResizeHandle {
    /// Creates a hairline divider with a 6 px hit area that starts a `ResizeDrag`.
    ///
    /// # Arguments
    /// * `id` - Identifies the drag in `on_drag_move::<ResizeDrag>` listeners.
    /// * `axis` - `Horizontal` for a vertical line resized left-right, `Vertical` otherwise.
    ///
    /// # Returns
    /// The handle; place it after the panel it resizes.
    pub fn new(id: impl Into<SharedString>, axis: Axis) -> Self {
        Self {
            id: id.into(),
            axis,
        }
    }
}

impl RenderOnce for ResizeHandle {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let line = theme.border.subtle.hsla();
        let highlight = theme.accent.with_alpha(0.5).hsla();
        let hit = size::PANE_GUTTER_HIT;
        let hairline = size::PANE_GUTTER;
        let drag = ResizeDrag {
            id: self.id.clone(),
        };
        let cursor = match self.axis {
            Axis::Horizontal => CursorStyle::ResizeLeftRight,
            Axis::Vertical => CursorStyle::ResizeUpDown,
        };
        let grip = div()
            .id(ElementId::Name(self.id.clone()))
            .flex_none()
            .flex()
            .cursor(cursor)
            .hover(move |style| style.bg(highlight))
            .on_drag(drag, move |_, _, window, cx| {
                cx.set_active_drag_cursor_style(cursor, window);
                cx.new(|_| DragGhost)
            });
        match self.axis {
            Axis::Horizontal => grip
                .w(px(hit))
                .h_full()
                .ml(px(hairline - hit))
                .justify_end()
                .child(div().w(px(hairline)).h_full().bg(line)),
            Axis::Vertical => grip
                .h(px(hit))
                .w_full()
                .mt(px(hairline - hit))
                .flex_col()
                .justify_end()
                .child(div().h(px(hairline)).w_full().bg(line)),
        }
    }
}

/// Clamps a dragged panel size to its limits.
///
/// # Arguments
/// * `proposed` - The size the pointer asks for.
/// * `min` - The minimum size.
/// * `max` - The maximum size.
///
/// # Returns
/// The clamped size.
pub fn clamp_panel(proposed: Pixels, min: f32, max: f32) -> Pixels {
    px(f32::from(proposed).clamp(min, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_panel_sizes() {
        assert_eq!(clamp_panel(px(100.0), 240.0, 520.0), px(240.0));
        assert_eq!(clamp_panel(px(900.0), 240.0, 520.0), px(520.0));
        assert_eq!(clamp_panel(px(300.0), 240.0, 520.0), px(300.0));
    }
}
