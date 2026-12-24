use gpui::{
    App, BoxShadow, ClickEvent, ElementId, Entity, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, Styled, Window, div, point, prelude::*, px,
};
use rustle_core::metrics::{font_size, radius, size, spacing};

use crate::button::{Button, ButtonVariant, ClickHandler, PressKeepsFocus, focus_ring};
use crate::icon::{Icon, IconView};
use crate::input::TextInput;
use crate::state::{ToHsla, UiExt, play_click};

const INVALID_RING_ALPHA: f32 = 0.25;
const CHEVRON: f32 = 14.0;

#[derive(IntoElement)]
pub struct Picker {
    id: ElementId,
    value: SharedString,
    name: Option<SharedString>,
    icon: Option<Icon>,
    muted: bool,
    invalid: bool,
    disabled: bool,
    on_click: Option<ClickHandler>,
}

impl Picker {
    /// Creates a select-style button that opens its menu when clicked.
    ///
    /// # Arguments
    /// * `id` - Element id.
    /// * `value` - The label of the chosen option.
    ///
    /// # Returns
    /// The picker.
    pub fn new(id: impl Into<ElementId>, value: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            value: value.into(),
            name: None,
            icon: None,
            muted: false,
            invalid: false,
            disabled: false,
            on_click: None,
        }
    }

    /// Names the choice for screen readers, which read the value after it.
    ///
    /// # Arguments
    /// * `name` - What is chosen, usually the title beside it.
    ///
    /// # Returns
    /// The picker.
    pub fn named(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Shows an icon before the value.
    ///
    /// # Arguments
    /// * `icon` - The icon.
    ///
    /// # Returns
    /// The picker.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Draws the value in the placeholder color, for a "none" choice.
    ///
    /// # Arguments
    /// * `muted` - True for the placeholder color.
    ///
    /// # Returns
    /// The picker.
    pub fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// Marks the choice as having a problem.
    ///
    /// # Arguments
    /// * `invalid` - True to draw the error border.
    ///
    /// # Returns
    /// The picker.
    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// Turns the picker off.
    ///
    /// # Arguments
    /// * `disabled` - True to ignore clicks.
    ///
    /// # Returns
    /// The picker.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Sets what a click does, usually opening the options menu.
    ///
    /// # Arguments
    /// * `handler` - The click handler.
    ///
    /// # Returns
    /// The picker.
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Picker {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let border = if self.invalid {
            theme.status.error
        } else {
            theme.border.normal
        };
        let ring = if self.invalid {
            vec![BoxShadow {
                color: theme.status.error.with_alpha(INVALID_RING_ALPHA).hsla(),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(size::FOCUS_RING),
                inset: false,
            }]
        } else {
            focus_ring(theme)
        };
        let text = if self.muted {
            theme.text.tertiary
        } else {
            theme.text.primary
        };
        let (hover, icon_color, chevron) = (
            theme.overlay.hover.hsla(),
            theme.text.secondary.hsla(),
            theme.text.tertiary.hsla(),
        );
        div()
            .id(self.id)
            .role(Role::ComboBox)
            .aria_label(self.name.unwrap_or_else(|| self.value.clone()))
            .aria_value(self.value.clone())
            .flex()
            .items_center()
            .gap(px(spacing::S6))
            .w_full()
            .h(px(size::CONTROL_MD))
            .px(px(spacing::S8))
            .rounded(px(radius::CONTROL))
            .bg(theme.background.hsla())
            .border_1()
            .border_color(border.hsla())
            .text_size(px(font_size::BASE))
            .text_color(text.hsla())
            .when_some(self.icon, |el, icon| {
                el.child(IconView::new(icon, icon_color).size(CHEVRON))
            })
            .child(div().flex_1().min_w_0().truncate().child(self.value))
            .child(IconView::new(Icon::ChevronDown, chevron).size(CHEVRON))
            .when(self.disabled, |el| el.opacity(0.4))
            .when(!self.disabled, |el| {
                el.focusable()
                    .press_keeps_focus()
                    .tab_stop(true)
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .focus_visible(move |style| style.shadow(ring))
                    .when_some(self.on_click, |el, handler| {
                        el.on_click(move |event, window, cx| {
                            play_click(cx);
                            handler(event, window, cx);
                        })
                    })
            })
    }
}

#[derive(IntoElement)]
pub struct PathField {
    id: ElementId,
    input: Entity<TextInput>,
    choose: SharedString,
    on_choose: Option<ClickHandler>,
}

impl PathField {
    /// Creates a path input with a button that opens the system file dialog.
    ///
    /// # Arguments
    /// * `id` - Element id of the button.
    /// * `input` - The path input.
    /// * `choose` - The button's label.
    ///
    /// # Returns
    /// The field.
    pub fn new(
        id: impl Into<ElementId>,
        input: Entity<TextInput>,
        choose: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            input,
            choose: choose.into(),
            on_choose: None,
        }
    }

    /// Sets what the button does, usually opening the file dialog.
    ///
    /// # Arguments
    /// * `handler` - The click handler.
    ///
    /// # Returns
    /// The field.
    pub fn on_choose(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_choose = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for PathField {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let button = Button::new(self.id, self.choose)
            .variant(ButtonVariant::Secondary)
            .icon(Icon::Folder);
        let button = match self.on_choose {
            Some(handler) => button.on_click(move |event, window, cx| handler(event, window, cx)),
            None => button.disabled(true),
        };
        div()
            .flex()
            .items_center()
            .gap(px(spacing::S6))
            .child(div().flex_1().min_w_0().child(self.input))
            .child(button)
    }
}
