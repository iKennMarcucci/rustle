use gpui::{
    App, ClickEvent, ElementId, Hsla, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    Styled, Window, div, prelude::*, px,
};
use rustle_core::metrics::radius;

use crate::button::{ClickHandler, focus_ring};
use crate::state::{ToHsla, UiExt, play_click};

const SIZE: f32 = 24.0;
const SELECTED_RING: f32 = 2.0;

#[derive(IntoElement)]
pub struct ColorSwatch {
    id: ElementId,
    color: Hsla,
    label: SharedString,
    size: f32,
    selected: bool,
    on_click: Option<ClickHandler>,
}

impl ColorSwatch {
    /// Creates a square showing one color.
    ///
    /// # Arguments
    /// * `id` - Stable element id.
    /// * `color` - The color shown.
    /// * `label` - The name read out, such as "Red, #E0574A".
    ///
    /// # Returns
    /// The swatch.
    pub fn new(id: impl Into<ElementId>, color: Hsla, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            color,
            label: label.into(),
            size: SIZE,
            selected: false,
            on_click: None,
        }
    }

    /// Sets the side length.
    ///
    /// # Arguments
    /// * `size` - Width and height in points.
    ///
    /// # Returns
    /// The swatch.
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// Marks the swatch as the one being edited.
    ///
    /// # Arguments
    /// * `selected` - True to draw the selection ring.
    ///
    /// # Returns
    /// The swatch.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Sets the click handler.
    ///
    /// # Arguments
    /// * `handler` - Called after the click sound.
    ///
    /// # Returns
    /// The swatch.
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for ColorSwatch {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let ring = focus_ring(theme);
        let border = theme.border.strong.hsla();
        let selected = theme.accent.hsla();
        let handler = self.on_click;
        div()
            .id(self.id)
            .role(Role::Button)
            .aria_label(self.label)
            .aria_selected(self.selected)
            .flex_none()
            .size(px(self.size))
            .p(px(SELECTED_RING))
            .rounded(px(radius::CONTROL + SELECTED_RING))
            .border_1()
            .border_color(if self.selected {
                selected
            } else {
                gpui::transparent_black()
            })
            .focusable()
            .tab_stop(true)
            .focus_visible(move |style| style.shadow(ring))
            .when(handler.is_some(), |el| el.cursor_pointer())
            .when_some(handler, |el, handler| {
                el.on_click(move |event, window, cx| {
                    play_click(cx);
                    handler(event, window, cx);
                })
            })
            .child(
                div()
                    .size_full()
                    .rounded(px(radius::CONTROL))
                    .bg(self.color)
                    .border_1()
                    .border_color(border),
            )
    }
}
