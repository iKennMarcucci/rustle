use gpui::{
    AnyElement, Context, Entity, Focusable, IntoElement, KeyDownEvent, ParentElement, Role,
    SharedString, Styled, Subscription, Window, anchored, deferred, div, prelude::*, px,
};
use rustle_core::i18n::Text;
use rustle_core::metrics::{font_size, radius, spacing, terminal_font};
use rustle_core::settings::{
    FONT_SIZE_MAX, FONT_SIZE_MIN, LINE_HEIGHT_MAX, LINE_HEIGHT_MIN, SettingChange,
};
use rustle_ui::icon::{Icon, IconView};
use rustle_ui::input::{InputEvent, TextInput};
use rustle_ui::layout::SettingRow;
use rustle_ui::picker::Picker;
use rustle_ui::slider::{Range, Slider};
use rustle_ui::state::{ToHsla, UiExt, play_click};
use rustle_ui::switch::Switch;

use super::SettingsView;
use crate::platform;
use crate::settings::SettingsCenter;
use crate::terminal::{FontSample, SampleSpan, TerminalSettings};

const MENU_WIDTH: f32 = 280.0;
const MENU_LIST_HEIGHT: f32 = 240.0;
const MENU_ROW: f32 = 28.0;
const SIZE_RANGE: Range = Range {
    min: FONT_SIZE_MIN,
    max: FONT_SIZE_MAX,
    step: 1.0,
};
const LINE_HEIGHT_RANGE: Range = Range {
    min: LINE_HEIGHT_MIN,
    max: LINE_HEIGHT_MAX,
    step: 0.05,
};

pub struct FontMenu {
    search: Entity<TextInput>,
    families: Vec<SharedString>,
    query: String,
    _subscription: Subscription,
}

/// Lists the families the picker offers: the bundled one first, then the installed monospaced ones.
///
/// # Arguments
/// * `installed` - Installed monospaced families, sorted.
///
/// # Returns
/// The families without repeats.
pub fn offered_families(installed: Vec<String>) -> Vec<SharedString> {
    std::iter::once(terminal_font::FAMILY.to_string())
        .chain(
            installed
                .into_iter()
                .filter(|family| family != terminal_font::FAMILY),
        )
        .map(SharedString::from)
        .collect()
}

/// Keeps the families whose name contains the query, ignoring case.
///
/// # Arguments
/// * `families` - The offered families.
/// * `query` - The typed text.
///
/// # Returns
/// The matching families, in order.
pub fn matching<'a>(families: &'a [SharedString], query: &str) -> Vec<&'a SharedString> {
    let query = query.trim().to_lowercase();
    families
        .iter()
        .filter(|family| family.to_lowercase().contains(&query))
        .collect()
}

impl SettingsView {
    /// Opens the font list with its search field focused.
    ///
    /// # Arguments
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    pub(super) fn open_font_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = cx.tr(Text::SearchFonts);
        let search = cx.new(|cx| TextInput::new(placeholder, cx));
        let subscription = cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            let InputEvent::Changed(text) = event;
            if let Some(menu) = this.font_menu.as_mut() {
                menu.query = text.clone();
                cx.notify();
            }
        });
        search.read(cx).focus_handle(cx).focus(window, cx);
        self.font_menu = Some(FontMenu {
            search,
            families: offered_families(platform::monospaced_families()),
            query: String::new(),
            _subscription: subscription,
        });
        cx.notify();
    }

    /// Closes the font list and gives focus back to the window.
    ///
    /// # Arguments
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    pub(super) fn close_font_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.font_menu.take().is_some() {
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    /// Uses a family from the list and closes it.
    ///
    /// # Arguments
    /// * `family` - The chosen family.
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    fn pick_family(&mut self, family: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        play_click(cx);
        SettingsCenter::change(cx, SettingChange::FontFamily(family.to_string()));
        self.close_font_menu(window, cx);
    }

    /// Renders the Font section.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The family, size, line height, ligature and preview rows.
    pub(super) fn render_font(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let font = SettingsCenter::get(cx).font.clone();
        let missing = TerminalSettings::get(cx).missing_family.is_some();
        let family_label: SharedString = if missing {
            format!("{} ({})", font.family, cx.tr(Text::NotInstalled)).into()
        } else {
            font.family.clone().into()
        };
        let picker = div()
            .child(
                Picker::new("settings-font-family", family_label)
                    .named(cx.tr(Text::FontFamily))
                    .invalid(missing)
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.font_menu.is_some() {
                            this.close_font_menu(window, cx);
                        } else {
                            this.open_font_menu(window, cx);
                        }
                    })),
            )
            .children(self.render_font_menu(&font.family, cx));
        vec![
            SettingRow::new(cx.tr(Text::FontFamily))
                .description(cx.tr(Text::FontFamilyDescription))
                .control(picker)
                .into_any_element(),
            SettingRow::new(cx.tr(Text::FontSizeLabel))
                .when_some(SettingsCenter::font_size_shortcuts(cx), |row, text| {
                    row.description(text)
                })
                .control(
                    Slider::new("settings-font-size", font.size, SIZE_RANGE)
                        .label(cx.tr(Text::FontSizeLabel))
                        .shown(format!("{:.0} pt", font.size))
                        .on_change(|size, _, cx| {
                            SettingsCenter::change(cx, SettingChange::FontSize(*size))
                        }),
                )
                .into_any_element(),
            SettingRow::new(cx.tr(Text::LineHeight))
                .description(cx.tr(Text::LineHeightDescription))
                .control(
                    Slider::new("settings-line-height", font.line_height, LINE_HEIGHT_RANGE)
                        .label(cx.tr(Text::LineHeight))
                        .shown(format!("{:.2}", font.line_height))
                        .on_change(|height, _, cx| {
                            SettingsCenter::change(cx, SettingChange::LineHeight(*height))
                        }),
                )
                .into_any_element(),
            SettingRow::new(cx.tr(Text::Ligatures))
                .description(cx.tr(Text::LigaturesDescription))
                .control(
                    Switch::new("settings-ligatures", font.ligatures)
                        .named(cx.tr(Text::Ligatures))
                        .on_toggle(|on, _, cx| {
                            SettingsCenter::change(cx, SettingChange::Ligatures(*on))
                        }),
                )
                .into_any_element(),
            self.render_preview(cx),
        ]
    }

    /// Renders a few terminal lines drawn with the chosen font.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The labelled preview.
    fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let span = |text: &'static str, color, bold: bool, italic: bool| SampleSpan {
            text,
            color,
            bold,
            italic,
        };
        let lines = vec![
            vec![
                span("~/projects/rustle", theme.text.secondary, false, false),
                span("  main", theme.accent, false, false),
            ],
            vec![
                span("$ ", theme.accent, true, false),
                span("cargo build --release", theme.foreground, false, false),
            ],
            vec![
                span("fn ", theme.ansi[5], false, false),
                span(
                    "main() -> Result<(), Error> {",
                    theme.foreground,
                    false,
                    false,
                ),
            ],
            vec![
                span("    a != b && c >= d => ", theme.foreground, false, false),
                span("\"0O 1lI\"", theme.ansi[2], false, false),
            ],
            vec![
                span("bold", theme.foreground, true, false),
                span("  ", theme.foreground, false, false),
                span("italic", theme.foreground, false, true),
                span("  ", theme.foreground, false, false),
                span("Ñandú ✓ ⏎", theme.ansi[3], false, false),
            ],
        ];
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S8))
            .py(px(spacing::S12))
            .child(
                div()
                    .text_size(px(font_size::MD))
                    .child(cx.tr(Text::FontPreview)),
            )
            .child(
                div()
                    .id("settings-font-preview")
                    .role(Role::Image)
                    .aria_label(cx.tr(Text::FontPreview))
                    .p(px(spacing::S12))
                    .rounded(px(radius::MENU))
                    .bg(theme.background.hsla())
                    .border_1()
                    .border_color(theme.border.subtle.hsla())
                    .overflow_hidden()
                    .child(FontSample::new(lines)),
            )
            .into_any_element()
    }

    /// Renders the open font list under the picker.
    ///
    /// # Arguments
    /// * `current` - The family in the settings.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The floating list, or `None` while it is closed.
    fn render_font_menu(&self, current: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.font_menu.as_ref()?;
        let theme = cx.theme().clone();
        let hover = theme.overlay.hover.hsla();
        let found = matching(&menu.families, &menu.query);
        let first = found.first().map(|family| (*family).clone());
        let rows = found.into_iter().enumerate().map(|(index, family)| {
            let chosen = family.as_ref() == current;
            let pick = family.clone();
            div()
                .id(("settings-font-option", index))
                .role(Role::MenuItem)
                .aria_label(family.clone())
                .aria_selected(chosen)
                .flex()
                .items_center()
                .gap(px(spacing::S8))
                .h(px(MENU_ROW))
                .px(px(spacing::S8))
                .rounded(px(radius::CONTROL))
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_family(pick.clone(), window, cx)
                }))
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .font_family(family.clone())
                        .text_size(px(font_size::BASE))
                        .child(family.clone()),
                )
                .when(chosen, |el| {
                    el.child(IconView::new(Icon::Check, theme.accent.hsla()).size(14.0))
                })
        });
        let list = div()
            .id("settings-font-list")
            .role(Role::Menu)
            .max_h(px(MENU_LIST_HEIGHT))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .children(rows);
        let panel = div()
            .id("settings-font-menu")
            .occlude()
            .w(px(MENU_WIDTH))
            .mt(px(spacing::S4))
            .p(px(spacing::S4))
            .flex()
            .flex_col()
            .gap(px(spacing::S4))
            .rounded(px(radius::MENU))
            .bg(theme.surface[1].hsla())
            .border_1()
            .border_color(theme.border.normal.hsla())
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_font_menu(window, cx)))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.close_font_menu(window, cx),
                    "enter" => {
                        if let Some(family) = first.clone() {
                            this.pick_family(family, window, cx);
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(menu.search.clone())
            .child(list);
        Some(
            deferred(
                anchored()
                    .snap_to_window_with_margin(px(spacing::S8))
                    .child(panel),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_family_comes_first_and_only_once() {
        let offered = offered_families(vec![
            "Andale Mono".into(),
            terminal_font::FAMILY.into(),
            "Menlo".into(),
        ]);
        let names: Vec<&str> = offered.iter().map(|family| family.as_ref()).collect();
        assert_eq!(names, vec![terminal_font::FAMILY, "Andale Mono", "Menlo"]);
    }

    #[test]
    fn the_search_ignores_case_and_spaces_around() {
        let offered = offered_families(vec!["Menlo".into(), "PT Mono".into()]);
        let names = |query: &str| -> Vec<String> {
            matching(&offered, query)
                .into_iter()
                .map(|family| family.to_string())
                .collect()
        };
        assert_eq!(names(" mono "), vec![terminal_font::FAMILY, "PT Mono"]);
        assert_eq!(names("MEN"), vec!["Menlo"]);
        assert!(names("zzz").is_empty());
        assert_eq!(names("").len(), 3);
    }
}
