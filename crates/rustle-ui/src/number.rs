use gpui::{
    AppContext, Context, Entity, EventEmitter, Focusable, IntoElement, KeyDownEvent, ParentElement,
    Render, SharedString, Styled, Subscription, Window, div, prelude::*, px,
};

use crate::input::{InputEvent, TextInput};

const WIDTH: f32 = 88.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberEvent {
    Committed(u32),
}

pub struct NumberField {
    input: Entity<TextInput>,
    value: u32,
    min: u32,
    max: u32,
    editing: bool,
    sent: Option<u32>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NumberEvent> for NumberField {}

/// Reads a whole number typed in a field, when it lies in a range.
///
/// # Arguments
/// * `text` - The typed text.
/// * `min` - The smallest value allowed.
/// * `max` - The largest value allowed.
///
/// # Returns
/// The number, or `None` when the text is not a whole number in the range.
pub fn parse_in_range(text: &str, min: u32, max: u32) -> Option<u32> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|value| (min..=max).contains(value))
}

impl NumberField {
    /// Creates a field for a whole number in a range; Enter or leaving it commits, Escape restores.
    ///
    /// # Arguments
    /// * `value` - The value shown.
    /// * `min` - The smallest value allowed.
    /// * `max` - The largest value allowed.
    /// * `window` - The window holding the field.
    /// * `cx` - The field's context.
    ///
    /// # Returns
    /// The field.
    pub fn new(
        value: u32,
        min: u32,
        max: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut input = TextInput::new("", cx).mono();
            input.set_text(&value.to_string(), cx);
            input
        });
        let handle = input.read(cx).focus_handle(cx);
        let subscriptions = vec![
            cx.on_focus(&handle, window, |this, _, _| this.editing = true),
            cx.on_blur(&handle, window, |this, _, cx| {
                this.editing = false;
                this.commit(true, cx);
            }),
            cx.subscribe(&input, |this, _, _: &InputEvent, cx| this.validate(cx)),
        ];
        Self {
            input,
            value,
            min,
            max,
            editing: false,
            sent: None,
            _subscriptions: subscriptions,
        }
    }

    /// Names the field for screen readers.
    ///
    /// # Arguments
    /// * `name` - The name.
    /// * `cx` - The field's context.
    pub fn set_name(&mut self, name: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.set_name(name, cx));
    }

    /// Shows a new value, unless the field is being edited.
    ///
    /// # Arguments
    /// * `value` - The value.
    /// * `cx` - The field's context.
    pub fn set_value(&mut self, value: u32, cx: &mut Context<Self>) {
        self.value = value;
        if !self.editing {
            self.show_value(cx);
        }
    }

    /// Puts the value back in the field, dropping what was typed.
    ///
    /// # Arguments
    /// * `cx` - The field's context.
    pub fn show_value(&mut self, cx: &mut Context<Self>) {
        self.sent = None;
        let text = self.value.to_string();
        self.input.update(cx, |input, cx| {
            input.set_text(&text, cx);
            input.set_invalid(false, cx);
        });
    }

    /// Marks the field red while its text is not a number in the range.
    ///
    /// # Arguments
    /// * `cx` - The field's context.
    fn validate(&mut self, cx: &mut Context<Self>) {
        let valid = parse_in_range(self.input.read(cx).text(), self.min, self.max).is_some();
        self.input
            .update(cx, |input, cx| input.set_invalid(!valid, cx));
    }

    /// Sends a typed number once when it differs from the value; a text out of range is kept or restored.
    ///
    /// # Arguments
    /// * `restore` - True to put the value back when the text is not usable.
    /// * `cx` - The field's context.
    fn commit(&mut self, restore: bool, cx: &mut Context<Self>) {
        match parse_in_range(self.input.read(cx).text(), self.min, self.max) {
            Some(value) if value != self.value && self.sent != Some(value) => {
                self.sent = Some(value);
                cx.emit(NumberEvent::Committed(value));
            }
            Some(_) => {}
            None if restore => self.show_value(cx),
            None => {}
        }
    }
}

impl Render for NumberField {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(WIDTH))
            .flex_none()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "enter" => this.commit(false, cx),
                    "escape" => this.show_value(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(self.input.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_numbers_inside_the_range_are_read() {
        assert_eq!(parse_in_range(" 30 ", 1, 365), Some(30));
        assert_eq!(parse_in_range("1", 1, 365), Some(1));
        assert_eq!(parse_in_range("365", 1, 365), Some(365));
        assert_eq!(parse_in_range("0", 1, 365), None);
        assert_eq!(parse_in_range("366", 1, 365), None);
        assert_eq!(parse_in_range("3.5", 1, 365), None);
        assert_eq!(parse_in_range("-2", 1, 365), None);
        assert_eq!(parse_in_range("", 1, 365), None);
        assert_eq!(parse_in_range("12a", 1, 365), None);
    }
}
