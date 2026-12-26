use gpui::{
    AnyElement, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Styled,
    Subscription, Task, Window, div, px,
};
use rustle_core::format;
use rustle_core::i18n::Text;
use rustle_core::metrics::{font_size, font_weight, spacing};
use rustle_core::settings::{LimitSettings, SettingChange, SettingKey, SettingValue, Settings};
use rustle_ui::button::{Button, ButtonVariant};
use rustle_ui::layout::SettingRow;
use rustle_ui::number::{NumberEvent, NumberField};
use rustle_ui::overlay::Modal;
use rustle_ui::state::{ToHsla, UiExt};

use super::SettingsView;
use crate::limits::{self, Removal, StoreUse};
use crate::settings::SettingsCenter;

struct LimitRow {
    key: SettingKey,
    label: Text,
    description: Text,
    unit: Option<Text>,
}

const SESSION_ROWS: [LimitRow; 4] = [
    LimitRow {
        key: SettingKey::SessionDays,
        label: Text::SessionDaysLabel,
        description: Text::SessionDaysDescription,
        unit: Some(Text::UnitDays),
    },
    LimitRow {
        key: SettingKey::SessionCount,
        label: Text::SessionCountLabel,
        description: Text::SessionCountDescription,
        unit: None,
    },
    LimitRow {
        key: SettingKey::SessionMegabytes,
        label: Text::SessionSizeLabel,
        description: Text::SessionSizeDescription,
        unit: Some(Text::UnitMegabytes),
    },
    LimitRow {
        key: SettingKey::TotalMegabytes,
        label: Text::TotalSizeLabel,
        description: Text::TotalSizeDescription,
        unit: Some(Text::UnitMegabytes),
    },
];

const JOB_ROWS: [LimitRow; 3] = [
    LimitRow {
        key: SettingKey::JobRuns,
        label: Text::JobRunsLabel,
        description: Text::JobRunsDescription,
        unit: None,
    },
    LimitRow {
        key: SettingKey::JobDays,
        label: Text::JobDaysLabel,
        description: Text::JobDaysDescription,
        unit: Some(Text::UnitDays),
    },
    LimitRow {
        key: SettingKey::RunMegabytes,
        label: Text::RunSizeLabel,
        description: Text::RunSizeDescription,
        unit: Some(Text::UnitMegabytes),
    },
];

pub(super) struct LimitFields {
    limits: LimitSettings,
    fields: Vec<(SettingKey, Entity<NumberField>)>,
    usage: Option<StoreUse>,
    usage_task: Option<Task<()>>,
    asking: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

pub(super) struct Lowering {
    change: SettingChange,
    removal: Removal,
}

/// Reads a limit from the settings.
///
/// # Arguments
/// * `settings` - The settings.
/// * `key` - A limit key.
///
/// # Returns
/// The limit, or 0 for a key that is not a whole number.
fn limit_of(settings: &Settings, key: SettingKey) -> u32 {
    match settings.get(key).value() {
        SettingValue::Integer(value) => u32::try_from(value).unwrap_or(0),
        _ => 0,
    }
}

/// Gives a limit key's allowed range.
///
/// # Arguments
/// * `key` - A limit key.
///
/// # Returns
/// `(min, max)`.
fn bounds(key: SettingKey) -> (u32, u32) {
    key.range()
        .map_or((0, u32::MAX), |(min, max)| (min as u32, max as u32))
}

impl SettingsView {
    /// Creates the number fields the first time the Limits section is shown, then reads the store's use.
    ///
    /// # Arguments
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    pub(super) fn prepare_limits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.limit_fields.is_none() {
            let settings = SettingsCenter::get(cx).clone();
            let mut fields = Vec::new();
            let mut subscriptions = Vec::new();
            for row in SESSION_ROWS.iter().chain(JOB_ROWS.iter()) {
                let key = row.key;
                let (min, max) = bounds(key);
                let value = limit_of(&settings, key);
                let field = cx.new(|cx| NumberField::new(value, min, max, window, cx));
                subscriptions.push(cx.subscribe_in(
                    &field,
                    window,
                    move |this, _, event, window, cx| {
                        let NumberEvent::Committed(value) = *event;
                        this.propose_limit(key, value, window, cx);
                    },
                ));
                fields.push((key, field));
            }
            self.limit_fields = Some(LimitFields {
                limits: cx.global::<SettingsCenter>().limits(),
                fields,
                usage: None,
                usage_task: None,
                asking: None,
                _subscriptions: subscriptions,
            });
            self.retitle_limit_fields(cx);
        }
        self.read_store_use(cx);
    }

    /// Names the fields after their rows in the display language.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    pub(super) fn retitle_limit_fields(&mut self, cx: &mut Context<Self>) {
        let Some(fields) = self.limit_fields.as_ref() else {
            return;
        };
        let rows = SESSION_ROWS.iter().chain(JOB_ROWS.iter());
        for (row, (_, field)) in rows.zip(&fields.fields) {
            let name = cx.tr(row.label);
            field.update(cx, |field, cx| field.set_name(name, cx));
        }
    }

    /// Reads how many sessions and runs are stored, after the store has applied any pending limit.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    pub(super) fn read_store_use(&mut self, cx: &mut Context<Self>) {
        let Some(reply) = limits::store_use(cx) else {
            return;
        };
        let Some(fields) = self.limit_fields.as_mut() else {
            return;
        };
        fields.usage_task = Some(cx.spawn(async move |this, cx| {
            let Ok(usage) = reply.await else {
                return;
            };
            this.update(cx, |this, cx| {
                if let Some(fields) = this.limit_fields.as_mut() {
                    fields.usage = Some(usage);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Shows the limits in use in the fields not being edited, and reads the store again when they changed.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    pub(super) fn sync_limit_fields(&mut self, cx: &mut Context<Self>) {
        let settings = SettingsCenter::get(cx).clone();
        let Some(fields) = self.limit_fields.as_mut() else {
            return;
        };
        for (key, field) in &fields.fields {
            let value = limit_of(&settings, *key);
            field.update(cx, |field, cx| field.set_value(value, cx));
        }
        let limits = cx.global::<SettingsCenter>().limits();
        if std::mem::replace(&mut fields.limits, limits) != limits {
            self.read_store_use(cx);
        }
    }

    /// Puts the limits in use back in every field, dropping what was typed.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn restore_limit_fields(&mut self, cx: &mut Context<Self>) {
        let Some(fields) = self.limit_fields.as_ref() else {
            return;
        };
        for (_, field) in &fields.fields {
            field.update(cx, |field, cx| field.show_value(cx));
        }
    }

    /// Uses a typed limit: a raise at once, a lower one after saying what it removes.
    ///
    /// # Arguments
    /// * `key` - The limit.
    /// * `value` - The new value, inside the range.
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    fn propose_limit(
        &mut self,
        key: SettingKey,
        value: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(change) = SettingChange::read(key, &SettingValue::Integer(i64::from(value))) else {
            return;
        };
        let Some(reply) = limits::preview(cx, &change) else {
            SettingsCenter::change(cx, change);
            return;
        };
        let task = cx.spawn_in(window, async move |this, cx| {
            let removal = reply.await.ok().flatten();
            this.update_in(cx, |this, window, cx| match removal {
                Some(removal) if !removal.is_empty() => {
                    this.lowering = Some(Lowering { change, removal });
                    this.focus.focus(window, cx);
                    cx.notify();
                }
                _ => SettingsCenter::change(cx, change),
            })
            .ok();
        });
        if let Some(fields) = self.limit_fields.as_mut() {
            fields.asking = Some(task);
        }
    }

    /// Closes the lowering dialog, applying the limit when asked to.
    ///
    /// # Arguments
    /// * `apply` - True to use the lower limit and remove what it says.
    /// * `cx` - The view's context.
    fn end_lowering(&mut self, apply: bool, cx: &mut Context<Self>) {
        let Some(lowering) = self.lowering.take() else {
            return;
        };
        if apply {
            SettingsCenter::change(cx, lowering.change);
        } else {
            self.restore_limit_fields(cx);
        }
        cx.notify();
    }

    /// Renders the Limits section: session limits, then job run limits, each with what is stored.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The rows.
    pub(super) fn render_limits(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let language = cx.language();
        let usage = self.limit_fields.as_ref().and_then(|fields| fields.usage);
        let mut rows = vec![self.render_limit_group(
            Text::LimitsSessionsTitle,
            Text::LimitsSessionsNote,
            usage.map(|usage| {
                format::stored_sessions(language, usage.sessions, usage.session_bytes)
            }),
            cx,
        )];
        rows.extend(
            SESSION_ROWS
                .iter()
                .map(|row| self.render_limit_row(row, cx)),
        );
        rows.push(self.render_limit_group(
            Text::LimitsJobsTitle,
            Text::LimitsJobsNote,
            usage.map(|usage| format::stored_runs(language, usage.runs, usage.run_bytes)),
            cx,
        ));
        rows.extend(JOB_ROWS.iter().map(|row| self.render_limit_row(row, cx)));
        rows
    }

    /// Renders a group title with its note and what is stored.
    ///
    /// # Arguments
    /// * `title` - The group's name.
    /// * `note` - A line under it.
    /// * `usage` - What is stored, once read.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The title block.
    fn render_limit_group(
        &self,
        title: Text,
        note: Text,
        usage: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S2))
            .pt(px(spacing::S16))
            .pb(px(spacing::S4))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(font_size::MD))
                            .font_weight(FontWeight(font_weight::SEMIBOLD))
                            .child(cx.tr(title)),
                    )
                    .children(usage.map(|usage| {
                        div()
                            .text_size(px(font_size::SM))
                            .text_color(theme.text.secondary.hsla())
                            .child(usage)
                    })),
            )
            .child(
                div()
                    .text_size(px(font_size::SM))
                    .text_color(theme.text.tertiary.hsla())
                    .child(cx.tr(note)),
            )
            .into_any_element()
    }

    /// Renders one limit with its number field and unit.
    ///
    /// # Arguments
    /// * `row` - The limit.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The row.
    fn render_limit_row(&self, row: &LimitRow, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let field = self.limit_fields.as_ref().and_then(|fields| {
            fields
                .fields
                .iter()
                .find(|(key, _)| *key == row.key)
                .map(|(_, field)| field.clone())
        });
        let unit = row.unit.map(|unit| cx.tr(unit));
        SettingRow::new(cx.tr(row.label))
            .description(cx.tr(row.description))
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::S8))
                    .children(field)
                    .child(
                        div()
                            .w(px(36.0))
                            .text_size(px(font_size::SM))
                            .text_color(theme.text.secondary.hsla())
                            .children(unit),
                    ),
            )
            .into_any_element()
    }

    /// Renders the dialog that says what a lower limit removes.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The dialog, or `None` when nothing is asked.
    pub(super) fn render_lowering(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let lowering = self.lowering.as_ref()?;
        let language = cx.language();
        let body = match lowering.removal {
            Removal::Sessions(cost) => {
                format::session_removal(language, cost.deleted, cost.trimmed, cost.bytes)
            }
            Removal::Runs(cost) => format::run_removal(language, cost.runs, cost.bytes),
        };
        let view = cx.entity().downgrade();
        Some(
            Modal::new(
                "limits-lower-dialog",
                cx.tr(Text::LowerLimitTitle),
                body,
                move |_, cx| {
                    view.update(cx, |this, cx| this.end_lowering(false, cx))
                        .ok();
                },
            )
            .focus(self.focus.clone())
            .action(
                Button::new("limits-lower-cancel", cx.tr(Text::Cancel))
                    .on_click(cx.listener(|this, _, _, cx| this.end_lowering(false, cx))),
            )
            .action(
                Button::new("limits-lower-confirm", cx.tr(Text::LowerLimitConfirm))
                    .variant(ButtonVariant::Danger)
                    .on_click(cx.listener(|this, _, _, cx| this.end_lowering(true, cx))),
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_limit_row_reads_a_whole_number_in_its_range() {
        let settings = Settings::default();
        for row in SESSION_ROWS.iter().chain(JOB_ROWS.iter()) {
            let (min, max) = bounds(row.key);
            let value = limit_of(&settings, row.key);
            assert!(min >= 1 && min <= value && value <= max, "{:?}", row.key);
        }
        assert_eq!(limit_of(&settings, SettingKey::TotalMegabytes), 512);
        assert_eq!(bounds(SettingKey::TotalMegabytes), (16, 8192));
    }
}
