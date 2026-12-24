use gpui::{AnyElement, ClipboardItem, Context, IntoElement, ParentElement, Styled, div, px};
use rustle_core::format;
use rustle_core::i18n::{Language, Text};
use rustle_core::metrics::{font_size, radius, spacing, terminal_font};
use rustle_core::settings::{SettingChange, UpdateChannel};
use rustle_ui::button::{Button, ButtonSize, ButtonVariant};
use rustle_ui::icon::Icon;
use rustle_ui::layout::{Banner, BannerTone, SettingRow};
use rustle_ui::list::Segmented;
use rustle_ui::state::{ToHsla, UiExt};
use rustle_ui::switch::Switch;
use rustle_update::{Stage, UpdateState};

use super::SettingsView;
use crate::platform::{INSTALL_COMMAND, PLATFORM};
use crate::settings::SettingsCenter;
use crate::update::{UpdateCenter, now};

const MS_PER_SECOND: i64 = 1000;

/// Describes where the updater stands.
///
/// # Arguments
/// * `language` - The display language.
/// * `state` - The updater's state.
/// * `last_check` - When the last check succeeded, in Unix seconds.
/// * `now` - The time, in Unix seconds.
///
/// # Returns
/// One line, empty when nothing has happened yet.
pub fn status_line(
    language: Language,
    state: &UpdateState,
    last_check: Option<u64>,
    now: u64,
) -> String {
    let checked = |at: u64| {
        let millis = |seconds: u64| {
            i64::try_from(seconds)
                .unwrap_or(i64::MAX)
                .saturating_mul(MS_PER_SECOND)
        };
        format::update_checked(language, &format::ago(language, millis(now), millis(at)))
    };
    let text = |key| rustle_core::i18n::text(PLATFORM, language, key).to_string();
    match state {
        UpdateState::Idle => last_check.map(checked).unwrap_or_default(),
        UpdateState::Checking { .. } => text(Text::UpdateChecking),
        UpdateState::UpToDate { at } => checked(*at),
        UpdateState::Available(release) => {
            format::update_available(language, &release.version.to_string())
        }
        UpdateState::Downloading { release, received } => {
            format::update_downloading(language, *received, release.asset.size)
        }
        UpdateState::Verifying(_) => text(Text::UpdateVerifying),
        UpdateState::Ready { version } => format::update_ready(language, &version.to_string()),
        UpdateState::Failed { stage, problem, .. } => format::update_problem(
            language,
            *stage == Stage::Check,
            rustle_core::i18n::text(PLATFORM, language, problem.text()),
        ),
    }
}

impl SettingsView {
    /// Renders the Updates section.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The version and status row, the manual-install banner when needed, and the two settings.
    pub(super) fn render_updates(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let settings = SettingsCenter::get(cx).updates;
        let state = UpdateCenter::state(cx).clone();
        let refusal = UpdateCenter::refusal(cx);
        let running = UpdateCenter::running(cx).to_string();
        let status = status_line(cx.language(), &state, UpdateCenter::last_check(cx), now());
        let shown = if status.is_empty() {
            running
        } else {
            format!("{running} · {status}")
        };
        let mut rows = vec![
            SettingRow::new(cx.tr(Text::UpdateVersionLabel))
                .description(shown)
                .control(self.render_update_actions(&state, refusal.is_none(), cx))
                .into_any_element(),
        ];
        if let Some(reason) = refusal {
            rows.push(self.render_manual_install(reason.text(), cx));
        }
        let channels = UpdateChannel::ALL;
        let selected = channels
            .iter()
            .position(|channel| *channel == settings.channel)
            .unwrap_or(0);
        rows.push(
            SettingRow::new(cx.tr(Text::UpdateCheckLabel))
                .description(cx.tr(Text::UpdateCheckDescription))
                .control(
                    Switch::new("settings-update-check", settings.check)
                        .named(cx.tr(Text::UpdateCheckLabel))
                        .on_toggle(|on, _, cx| {
                            SettingsCenter::change(cx, SettingChange::UpdateCheck(*on))
                        }),
                )
                .into_any_element(),
        );
        rows.push(
            SettingRow::new(cx.tr(Text::UpdateChannelLabel))
                .description(cx.tr(Text::UpdateChannelDescription))
                .control(
                    Segmented::new(
                        "settings-update-channel",
                        vec![
                            cx.tr(Text::ChannelAuto).into(),
                            cx.tr(Text::ChannelStable).into(),
                            cx.tr(Text::ChannelPrerelease).into(),
                        ],
                        selected,
                    )
                    .named(cx.tr(Text::UpdateChannelLabel))
                    .on_select(move |index, _, cx| {
                        SettingsCenter::change(cx, SettingChange::UpdateChannel(channels[*index]))
                    }),
                )
                .into_any_element(),
        );
        rows
    }

    /// Renders the buttons that fit where the updater stands.
    ///
    /// # Arguments
    /// * `state` - The updater's state.
    /// * `can_install` - Whether this copy may update itself.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// A row of small buttons.
    fn render_update_actions(
        &self,
        state: &UpdateState,
        can_install: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let small =
            |id: &'static str, label: &'static str| Button::new(id, label).size(ButtonSize::Small);
        let check = small("settings-update-check-now", cx.tr(Text::CheckNow))
            .disabled(state.is_busy())
            .on_click(|_, _, cx| UpdateCenter::check_now(cx));
        let mut buttons: Vec<AnyElement> = Vec::new();
        match state {
            UpdateState::Available(_) => {
                buttons.push(
                    small("settings-update-notes", cx.tr(Text::WhatsNew))
                        .variant(ButtonVariant::Ghost)
                        .on_click(|_, _, cx| UpdateCenter::whats_new(cx))
                        .into_any_element(),
                );
                buttons.push(
                    small("settings-update-skip", cx.tr(Text::SkipVersion))
                        .on_click(|_, _, cx| UpdateCenter::skip(cx))
                        .into_any_element(),
                );
                if can_install {
                    buttons.push(
                        small("settings-update-now", cx.tr(Text::UpdateNow))
                            .variant(ButtonVariant::Primary)
                            .icon(Icon::Update)
                            .on_click(|_, _, cx| UpdateCenter::update(cx))
                            .into_any_element(),
                    );
                }
            }
            UpdateState::Downloading { .. } | UpdateState::Verifying(_) => buttons.push(
                small("settings-update-cancel", cx.tr(Text::Cancel))
                    .on_click(|_, _, cx| UpdateCenter::cancel(cx))
                    .into_any_element(),
            ),
            UpdateState::Ready { .. } => buttons.push(
                small("settings-update-restart", cx.tr(Text::RestartToUpdate))
                    .variant(ButtonVariant::Primary)
                    .on_click(|_, _, cx| UpdateCenter::restart(cx))
                    .into_any_element(),
            ),
            UpdateState::Failed {
                release: Some(_), ..
            } if can_install => {
                buttons.push(check.into_any_element());
                buttons.push(
                    small("settings-update-retry", cx.tr(Text::Retry))
                        .variant(ButtonVariant::Primary)
                        .on_click(|_, _, cx| UpdateCenter::update(cx))
                        .into_any_element(),
                );
            }
            _ => buttons.push(check.into_any_element()),
        }
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(spacing::S6))
            .children(buttons)
    }

    /// Renders why this copy cannot update itself and the command that installs updates instead.
    ///
    /// # Arguments
    /// * `reason` - The text that explains why.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// A banner with the command and a copy button.
    fn render_manual_install(&self, reason: Text, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S8))
            .py(px(spacing::S8))
            .child(
                Banner::new(
                    "settings-update-manual",
                    BannerTone::Info,
                    cx.tr(Text::UpdateManualTitle),
                )
                .line(cx.tr(reason))
                .line(cx.tr(Text::UpdateManualHint))
                .action(
                    Button::new("settings-update-copy", cx.tr(Text::Copy))
                        .size(ButtonSize::Small)
                        .icon(Icon::Copy)
                        .on_click(|_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                INSTALL_COMMAND.to_string(),
                            ))
                        }),
                ),
            )
            .child(
                div()
                    .px(px(spacing::S8))
                    .py(px(spacing::S6))
                    .rounded(px(radius::CONTROL))
                    .bg(theme.surface[1].hsla())
                    .border_1()
                    .border_color(theme.border.subtle.hsla())
                    .font_family(terminal_font::FAMILY)
                    .text_size(px(font_size::SM))
                    .text_color(theme.text.secondary.hsla())
                    .child(INSTALL_COMMAND),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use rustle_update::{Asset, Problem, Release, Version};

    use super::*;

    fn release() -> Release {
        Release {
            version: Version::parse("0.5.1").unwrap(),
            page_url: String::new(),
            asset: Asset {
                name: String::new(),
                url: String::new(),
                size: 200,
                sha256: None,
            },
        }
    }

    #[test]
    fn the_status_line_says_where_the_updater_stands_in_both_languages() {
        let now = 1_800_000_000;
        assert_eq!(status_line(Language::En, &UpdateState::Idle, None, now), "");
        assert_eq!(
            status_line(Language::Es, &UpdateState::Idle, Some(now - 300), now),
            "Al día · comprobado hace 5 min"
        );
        assert_eq!(
            status_line(Language::En, &UpdateState::UpToDate { at: now }, None, now),
            "Up to date · checked just now"
        );
        assert_eq!(
            status_line(
                Language::Es,
                &UpdateState::Downloading {
                    release: release(),
                    received: 84
                },
                None,
                now
            ),
            "Descargando… 42 %"
        );
        assert_eq!(
            status_line(Language::En, &UpdateState::Available(release()), None, now),
            "Rustle 0.5.1 is available"
        );
        assert_eq!(
            status_line(
                Language::Es,
                &UpdateState::Failed {
                    stage: Stage::Verify,
                    problem: Problem::BadSignature,
                    release: Some(release())
                },
                None,
                now
            ),
            "No se pudo actualizar Rustle: La descarga no está firmada por Rustle"
        );
    }
}
