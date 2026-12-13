use gpui::{
    AnyElement, AppContext, Context, Entity, FontWeight, IntoElement, KeyDownEvent, ParentElement,
    Styled, Subscription, div, prelude::*, px,
};
use rustle_core::i18n::Text;
use rustle_core::metrics::{font_size, font_weight, radius, spacing, terminal_font};
use rustle_core::settings::{SettingChange, redact_entry_problem};
use rustle_ui::button::{Button, ButtonSize, IconButton};
use rustle_ui::icon::{Icon, IconView};
use rustle_ui::input::{InputEvent, TextInput};
use rustle_ui::state::{ToHsla, UiExt};

use super::SettingsView;
use crate::settings::SettingsCenter;

const BUILT_IN_RULES: [Text; 8] = [
    Text::RuleAws,
    Text::RuleGithub,
    Text::RuleSlack,
    Text::RuleJwt,
    Text::RuleBearer,
    Text::RuleUrlPassword,
    Text::RulePrivateKey,
    Text::RuleAssignment,
];

pub(super) struct RedactInput {
    input: Entity<TextInput>,
    problem: Option<Text>,
    _subscription: Subscription,
}

/// Checks a typed entry against the list it would join.
///
/// # Arguments
/// * `entry` - The typed entry, already trimmed.
/// * `entries` - The entries in use.
///
/// # Returns
/// Why it can't be added, or `None` when it can.
pub fn entry_problem(entry: &str, entries: &[String]) -> Option<Text> {
    if redact_entry_problem(entry) {
        Some(Text::RedactTooShort)
    } else if entries.iter().any(|known| known == entry) {
        Some(Text::RedactDuplicate)
    } else {
        None
    }
}

impl SettingsView {
    /// Creates the field for new entries the first time the Privacy section is shown.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    pub(super) fn prepare_redact_input(&mut self, cx: &mut Context<Self>) {
        if self.redact_input.is_some() {
            return;
        }
        let placeholder = cx.tr(Text::RedactPlaceholder);
        let input = cx.new(|cx| TextInput::new(placeholder, cx).mono());
        let subscription = cx.subscribe(&input, |this, input, _: &InputEvent, cx| {
            if let Some(redact) = this.redact_input.as_mut() {
                redact.problem = None;
            }
            input.update(cx, |input, cx| input.set_invalid(false, cx));
            cx.notify();
        });
        self.redact_input = Some(RedactInput {
            input,
            problem: None,
            _subscription: subscription,
        });
    }

    /// Puts the new-entry hint in the display language.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    pub(super) fn retitle_redact_input(&mut self, cx: &mut Context<Self>) {
        let placeholder = cx.tr(Text::RedactPlaceholder);
        if let Some(redact) = &self.redact_input {
            redact
                .input
                .update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        }
    }

    /// Adds the typed entry to the hidden texts, or says why it can't.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn add_redact_entry(&mut self, cx: &mut Context<Self>) {
        let Some(redact) = self.redact_input.as_mut() else {
            return;
        };
        let entry = redact.input.read(cx).text().trim().to_string();
        let mut entries = SettingsCenter::get(cx).privacy.redact.clone();
        if let Some(problem) = entry_problem(&entry, &entries) {
            redact.problem = Some(problem);
            redact
                .input
                .update(cx, |input, cx| input.set_invalid(true, cx));
            cx.notify();
            return;
        }
        redact.problem = None;
        redact.input.update(cx, |input, cx| input.set_text("", cx));
        entries.push(entry);
        SettingsCenter::change(cx, SettingChange::Redact(entries));
        cx.notify();
    }

    /// Removes an entry from the hidden texts.
    ///
    /// # Arguments
    /// * `entry` - The entry.
    /// * `cx` - The view's context.
    fn remove_redact_entry(&mut self, entry: &str, cx: &mut Context<Self>) {
        let entries: Vec<String> = SettingsCenter::get(cx)
            .privacy
            .redact
            .iter()
            .filter(|known| *known != entry)
            .cloned()
            .collect();
        SettingsCenter::change(cx, SettingChange::Redact(entries));
    }

    /// Renders the Privacy section: the hidden texts, the field to add one, and the built-in rules.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The rows.
    pub(super) fn render_privacy(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let entries = SettingsCenter::get(cx).privacy.redact.clone();
        let mut rows = vec![
            div()
                .pb(px(spacing::S8))
                .text_size(px(font_size::SM))
                .text_color(theme.text.secondary.hsla())
                .child(cx.tr(Text::PrivacyIntro))
                .into_any_element(),
            self.render_privacy_title(Text::RedactTitle, Text::RedactHint, cx),
            self.render_redact_add(cx),
        ];
        if entries.is_empty() {
            rows.push(
                div()
                    .py(px(spacing::S8))
                    .text_size(px(font_size::SM))
                    .text_color(theme.text.tertiary.hsla())
                    .child(cx.tr(Text::RedactEmpty))
                    .into_any_element(),
            );
        }
        rows.extend(
            entries
                .iter()
                .enumerate()
                .map(|(index, entry)| self.render_redact_entry(index, entry, cx)),
        );
        rows.push(self.render_privacy_title(
            Text::BuiltinRulesTitle,
            Text::BuiltinRulesDescription,
            cx,
        ));
        rows.extend(BUILT_IN_RULES.iter().map(|rule| {
            div()
                .flex()
                .items_center()
                .gap(px(spacing::S8))
                .py(px(spacing::S4))
                .text_size(px(font_size::SM))
                .child(IconView::new(Icon::Lock, theme.text.tertiary.hsla()).size(12.0))
                .child(cx.tr(*rule))
                .into_any_element()
        }));
        rows
    }

    /// Renders a group title with its description.
    ///
    /// # Arguments
    /// * `title` - The group's name.
    /// * `description` - A line under it.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The title block.
    fn render_privacy_title(
        &self,
        title: Text,
        description: Text,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S2))
            .pt(px(spacing::S16))
            .pb(px(spacing::S8))
            .child(
                div()
                    .text_size(px(font_size::MD))
                    .font_weight(FontWeight(font_weight::SEMIBOLD))
                    .child(cx.tr(title)),
            )
            .child(
                div()
                    .text_size(px(font_size::SM))
                    .text_color(theme.text.tertiary.hsla())
                    .child(cx.tr(description)),
            )
            .into_any_element()
    }

    /// Renders the field and button that add an entry, with the reason one was refused.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The row.
    fn render_redact_add(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(redact) = self.redact_input.as_ref() else {
            return div().into_any_element();
        };
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S4))
            .pb(px(spacing::S8))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::S8))
                    .child(
                        div()
                            .flex_1()
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                if event.keystroke.key == "enter" {
                                    this.add_redact_entry(cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .child(redact.input.clone()),
                    )
                    .child(
                        Button::new("redact-add", cx.tr(Text::RedactAdd))
                            .on_click(cx.listener(|this, _, _, cx| this.add_redact_entry(cx))),
                    ),
            )
            .children(redact.problem.map(|problem| {
                div()
                    .text_size(px(font_size::SM))
                    .text_color(theme.status.error.hsla())
                    .child(cx.tr(problem))
            }))
            .into_any_element()
    }

    /// Renders one hidden text with its remove button.
    ///
    /// # Arguments
    /// * `index` - Its place in the list.
    /// * `entry` - The entry.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The row.
    fn render_redact_entry(&self, index: usize, entry: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let removed = entry.to_string();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(spacing::S8))
            .px(px(spacing::S8))
            .py(px(spacing::S4))
            .mb(px(spacing::S4))
            .rounded(px(radius::CONTROL))
            .bg(theme.surface[2].hsla())
            .child(
                div()
                    .text_size(px(font_size::SM))
                    .font_family(terminal_font::FAMILY)
                    .child(entry.to_string()),
            )
            .child(
                IconButton::new(
                    ("redact-remove", index),
                    Icon::Close,
                    cx.tr(Text::RedactRemove),
                )
                .size(ButtonSize::Small)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.remove_redact_entry(&removed, cx);
                })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_and_repeated_entries_are_refused() {
        let entries = vec!["sk_live_*".to_string()];
        assert_eq!(entry_problem("x", &entries), Some(Text::RedactTooShort));
        assert_eq!(entry_problem("x*", &entries), Some(Text::RedactTooShort));
        assert_eq!(entry_problem("", &entries), Some(Text::RedactTooShort));
        assert_eq!(
            entry_problem("sk_live_*", &entries),
            Some(Text::RedactDuplicate)
        );
        assert_eq!(entry_problem("tok_*", &entries), None);
        assert_eq!(entry_problem("hunter22", &entries), None);
    }
}
