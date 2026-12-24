mod font;
mod keyboard;
mod limits;
mod privacy;
mod shell;
mod theme_editor;
mod themes;
mod updates;

use std::fs;
use std::path::Path;

use gpui::{
    AnyElement, App, AppContext, Bounds, Context, DisplayId, FocusHandle, FontWeight, Global,
    IntoElement, KeyBinding, ParentElement, Render, ScrollHandle, Styled, Subscription,
    TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions, actions, div, prelude::*,
    px, size,
};
use rustle_core::config::{ConfigFile, StoredTheme};
use rustle_core::config_text::{file_name, file_problem};
use rustle_core::i18n::{Language, LanguagePreference, Text};
use rustle_core::metrics::{font_size, font_weight, spacing};
use rustle_core::path_style;
use rustle_core::platform::Platform;
use rustle_core::settings::{CursorStyle, SettingChange};
use rustle_core::theme::{Appearance, ThemeMode};
use rustle_ui::button::{Button, ButtonSize, ButtonVariant};
use rustle_ui::caption::CaptionButtons;
use rustle_ui::icon::Icon;
use rustle_ui::layout::{Banner, BannerTone, ScrollArea, SettingRow};
use rustle_ui::list::{NavRow, Segmented};
use rustle_ui::state::{
    ToHsla, UiExt, UiState, appearance_of, set_system_appearance, set_theme_preview,
};
use rustle_ui::switch::Switch;

use crate::actions::{
    ClosePane, CloseWindow, Minimize, ResetAllData, use_click_sound, use_language, use_mode,
};
use crate::chrome::{TITLEBAR_HEIGHT, drag_area, title_insets, traffic_light_position};
use crate::platform::{PLATFORM, home_dir};
use crate::settings::SettingsCenter;
use crate::shells::Shells;
use crate::trace;
use crate::update::UpdateCenter;
use crate::workspace::Workspace;

const CONTEXT: &str = "Settings";
const OUTSIDE_DIALOGS: &str = "Settings && !Dialog";

actions!(settings_window, [NextControl, PreviousControl]);

const NAV_WIDTH: f32 = 188.0;
const CONTENT_MAX_WIDTH: f32 = 560.0;

#[derive(Default)]
struct SettingsWindow(Option<WindowHandle<SettingsView>>);

impl Global for SettingsWindow {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    General,
    Appearance,
    Themes,
    Font,
    Keyboard,
    Limits,
    Privacy,
    Updates,
    Data,
}

impl Section {
    const ALL: [Section; 9] = [
        Section::General,
        Section::Appearance,
        Section::Themes,
        Section::Font,
        Section::Keyboard,
        Section::Limits,
        Section::Privacy,
        Section::Updates,
        Section::Data,
    ];

    /// Names the section in the list.
    ///
    /// # Returns
    /// The text key of its name.
    fn label(self) -> Text {
        match self {
            Section::General => Text::SectionGeneral,
            Section::Appearance => Text::Appearance,
            Section::Themes => Text::SectionThemes,
            Section::Font => Text::SectionFont,
            Section::Keyboard => Text::SectionKeyboard,
            Section::Limits => Text::SectionLimits,
            Section::Privacy => Text::SectionPrivacy,
            Section::Updates => Text::UpdatesSection,
            Section::Data => Text::SectionData,
        }
    }

    /// Picks the section's icon.
    ///
    /// # Returns
    /// The icon.
    fn icon(self) -> Icon {
        match self {
            Section::General => Icon::Gear,
            Section::Appearance => Icon::Appearance,
            Section::Themes => Icon::Palette,
            Section::Font => Icon::Font,
            Section::Keyboard => Icon::Keyboard,
            Section::Limits => Icon::Clock,
            Section::Privacy => Icon::Lock,
            Section::Updates => Icon::Update,
            Section::Data => Icon::Folder,
        }
    }
}

/// Gives Tab and Shift-Tab to move between the Settings controls, unless a dialog keeps them.
///
/// # Returns
/// The bindings.
pub fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("tab", NextControl, Some(OUTSIDE_DIALOGS)),
        KeyBinding::new("shift-tab", PreviousControl, Some(OUTSIDE_DIALOGS)),
    ]
}

/// Opens the Settings window once the current update ends, so the main window can be asked for its display.
///
/// # Arguments
/// * `cx` - Application context.
pub fn open(cx: &mut App) {
    cx.defer(|cx| show_at(cx, None));
}

/// Opens the Settings window on the Updates section.
///
/// # Arguments
/// * `cx` - Application context.
pub fn open_updates(cx: &mut App) {
    cx.defer(|cx| show_at(cx, Some(Section::Updates)));
}

/// Opens the Settings window on the main window's display, or brings it forward when open.
///
/// # Arguments
/// * `cx` - Application context.
/// * `section` - The section to show, or `None` to keep the one shown.
fn show_at(cx: &mut App, section: Option<Section>) {
    SettingsCenter::reread(cx);
    if let Some(handle) = cx
        .try_global::<SettingsWindow>()
        .and_then(|global| global.0)
        && handle
            .update(cx, |view, window, cx| {
                if let Some(section) = section {
                    view.show(section, window, cx);
                }
                window.activate_window()
            })
            .is_ok()
    {
        return;
    }
    let display = main_display(cx);
    let options = WindowOptions {
        focus: !crate::starts_in_background(),
        display_id: display,
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            display,
            size(px(760.0), px(560.0)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(cx.tr(Text::SettingsWindowTitle).into()),
            appears_transparent: true,
            traffic_light_position: Some(traffic_light_position()),
        }),
        window_min_size: Some(size(px(640.0), px(480.0))),
        inactive_frame_interval: None,
        ..Default::default()
    };
    let opening = cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            let mut view = SettingsView::new(window, cx);
            if let Some(section) = section {
                view.section = section;
            }
            view
        })
    });
    cx.spawn(async move |cx| {
        if let Ok(handle) = opening.await {
            cx.update(|cx| cx.set_global(SettingsWindow(Some(handle))));
        }
    })
    .detach();
}

/// Finds the display the main window is on.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// The display, or `None` for the primary one.
fn main_display(cx: &mut App) -> Option<DisplayId> {
    let main = cx
        .windows()
        .into_iter()
        .find_map(|handle| handle.downcast::<Workspace>())?;
    main.update(cx, |_, window, cx| {
        window.display(cx).map(|display| display.id())
    })
    .ok()
    .flatten()
}

/// Asks the main window to run the reset flow, bringing it forward when Settings is in use.
///
/// # Arguments
/// * `settings_active` - Whether the Settings window is the active one.
/// * `cx` - Application context.
fn ask_reset(settings_active: bool, cx: &mut App) {
    let main = cx
        .windows()
        .into_iter()
        .find_map(|handle| handle.downcast::<Workspace>());
    if let Some(main) = main {
        main.update(cx, |_, window, cx| {
            if settings_active {
                window.activate_window();
            }
            window.dispatch_action(Box::new(ResetAllData), cx);
        })
        .ok();
    }
}

/// Shows a folder in Finder, creating it first so a fresh install has something to show.
///
/// # Arguments
/// * `folder` - The folder.
/// * `cx` - Application context.
fn reveal_folder(folder: &Path, cx: &mut App) {
    if fs::create_dir_all(folder).is_ok() {
        cx.reveal_path(folder);
    }
}

/// Builds the Block / Bar / Underline choice of a cursor setting.
///
/// # Arguments
/// * `id` - Element id.
/// * `current` - The style in use.
/// * `change` - Wraps the chosen style into its setting.
/// * `cx` - Application context, for the labels.
///
/// # Returns
/// The segmented control.
fn cursor_choice(
    id: &'static str,
    current: CursorStyle,
    change: fn(CursorStyle) -> SettingChange,
    cx: &App,
) -> Segmented {
    let selected = CursorStyle::ALL
        .iter()
        .position(|style| *style == current)
        .unwrap_or(0);
    Segmented::new(
        id,
        vec![
            cx.tr(Text::CursorBlock).into(),
            cx.tr(Text::CursorBar).into(),
            cx.tr(Text::CursorUnderline).into(),
        ],
        selected,
    )
    .on_select(move |index, _, cx| SettingsCenter::change(cx, change(CursorStyle::ALL[*index])))
}

/// Writes a path with the home folder as `~`.
///
/// # Arguments
/// * `path` - The path.
///
/// # Returns
/// The path for display.
fn tilde(path: &Path) -> String {
    path_style::shorten_home(
        PLATFORM,
        &path.to_string_lossy(),
        &home_dir().to_string_lossy(),
    )
}

pub struct SettingsView {
    focus: FocusHandle,
    section: Section,
    scroll: ScrollHandle,
    font_menu: Option<font::FontMenu>,
    theme_menu: Option<Appearance>,
    shell_menu: bool,
    editor: Option<theme_editor::ThemeEditor>,
    deleting: Option<StoredTheme>,
    import_problem: Option<Vec<String>>,
    key_search: Option<keyboard::KeySearch>,
    recording: Option<keyboard::Recording>,
    resetting_keys: bool,
    limit_fields: Option<limits::LimitFields>,
    lowering: Option<limits::Lowering>,
    redact_input: Option<privacy::RedactInput>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    /// Creates the Settings view.
    ///
    /// # Arguments
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The view, showing General.
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = vec![
            cx.observe_window_appearance(window, |_, window, cx| {
                set_system_appearance(cx, appearance_of(window.appearance()));
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    SettingsCenter::reread(cx);
                    Shells::refresh(cx);
                } else {
                    this.stop_recording(cx);
                }
            }),
            cx.observe_global_in::<UiState>(window, |this, window, cx| {
                window.set_window_title(cx.tr(Text::SettingsWindowTitle));
                this.retitle_key_search(cx);
                this.retitle_redact_input(cx);
                this.retitle_limit_fields(cx);
            }),
            cx.observe_global::<SettingsCenter>(|this, cx| {
                this.sync_limit_fields(cx);
                cx.notify();
            }),
            cx.observe_global::<UpdateCenter>(|_, cx| cx.notify()),
            cx.observe_global::<Shells>(|_, cx| cx.notify()),
            cx.on_release(|_, cx| set_theme_preview(cx, None)),
        ];
        if cx.platform() == Platform::Windows {
            subscriptions
                .push(cx.on_focus_lost(window, |this, window, cx| this.focus.focus(window, cx)));
        }
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            focus,
            section: Section::General,
            scroll: ScrollHandle::new(),
            font_menu: None,
            theme_menu: None,
            shell_menu: false,
            editor: None,
            deleting: None,
            import_problem: None,
            key_search: None,
            recording: None,
            resetting_keys: false,
            limit_fields: None,
            lowering: None,
            redact_input: None,
            _subscriptions: subscriptions,
        }
    }

    /// Shows another section from its top.
    ///
    /// # Arguments
    /// * `section` - The section.
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    fn show(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        if self.section != section {
            self.section = section;
            self.scroll = ScrollHandle::new();
            self.font_menu = None;
            self.theme_menu = None;
            self.shell_menu = false;
            self.recording = None;
            match section {
                Section::Keyboard => self.prepare_key_search(cx),
                Section::Limits => self.prepare_limits(window, cx),
                Section::Privacy => self.prepare_redact_input(cx),
                _ => {}
            }
            cx.notify();
        }
    }

    /// Renders the title bar.
    ///
    /// # Arguments
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// A bar that moves the window and names it.
    fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let insets = title_insets(window);
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(TITLEBAR_HEIGHT))
            .pl(px(insets.left.max(spacing::S16)))
            .pr(px(spacing::S16 + insets.right))
            .border_b_1()
            .border_color(theme.border.subtle.hsla())
            .child(
                drag_area("settings-titlebar")
                    .flex()
                    .items_center()
                    .text_size(px(font_size::MD))
                    .font_weight(FontWeight(font_weight::SEMIBOLD))
                    .child(cx.tr(Text::SettingsWindowTitle)),
            )
    }

    /// Renders the section list.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// One entry per section.
    fn render_nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(spacing::S2))
            .w(px(NAV_WIDTH))
            .h_full()
            .p(px(spacing::S8))
            .bg(theme.surface[1].hsla())
            .border_r_1()
            .border_color(theme.border.subtle.hsla())
            .children(Section::ALL.into_iter().map(|section| {
                NavRow::new(
                    ("settings-section", section as usize),
                    section.icon(),
                    cx.tr(section.label()),
                )
                .selected(self.section == section)
                .on_click(cx.listener(move |this, _, window, cx| this.show(section, window, cx)))
            }))
    }

    /// Renders the banner listing the problems found in the settings files.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The banner, or `None` when the files are fine.
    fn render_problems(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let problems = SettingsCenter::problems(cx);
        if problems.is_empty() {
            return None;
        }
        let language = cx.language();
        let lines: Vec<String> = problems
            .iter()
            .map(|problem| file_problem(PLATFORM, language, problem))
            .collect();
        let file = SettingsCenter::config_dir(cx).join(file_name(&ConfigFile::Settings));
        let mut banner = Banner::new(
            "settings-problems",
            BannerTone::Error,
            cx.tr(Text::SettingsProblemsTitle),
        );
        for line in lines {
            banner = banner.line(line);
        }
        Some(
            banner
                .action(
                    Button::new("settings-reveal-file", cx.tr(Text::RevealFile))
                        .size(ButtonSize::Small)
                        .on_click(move |_, _, cx| cx.reveal_path(&file)),
                )
                .action(
                    Button::new("settings-read-again", cx.tr(Text::ReadAgain))
                        .size(ButtonSize::Small)
                        .on_click(|_, _, cx| SettingsCenter::reload(cx)),
                )
                .into_any_element(),
        )
    }

    /// Renders the General section.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The language, shell and click sound rows.
    fn render_general(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let general = SettingsCenter::get(cx).general.clone();
        let languages = [
            LanguagePreference::System,
            LanguagePreference::Fixed(Language::En),
            LanguagePreference::Fixed(Language::Es),
        ];
        let selected = languages
            .iter()
            .position(|language| *language == general.language)
            .unwrap_or(0);
        let shell = self.render_shell_choice(cx);
        let blocks = self.render_block_choices(cx);
        let language = SettingRow::new(cx.tr(Text::LanguageMenu))
            .description(cx.tr(Text::LanguageDescription))
            .control(
                Segmented::new(
                    "settings-language",
                    vec![
                        cx.tr(Text::SystemOption).into(),
                        Language::En.native_name().into(),
                        Language::Es.native_name().into(),
                    ],
                    selected,
                )
                .named(cx.tr(Text::LanguageMenu))
                .on_select(move |index, _, cx| use_language(cx, languages[*index])),
            )
            .into_any_element();
        let sound = SettingRow::new(cx.tr(Text::ClickSound))
            .description(cx.tr(Text::ClickSoundDescription))
            .control(
                Switch::new("settings-click-sound", general.click_sound)
                    .named(cx.tr(Text::ClickSound))
                    .on_toggle(|on, _, cx| use_click_sound(cx, *on)),
            )
            .into_any_element();
        std::iter::once(language)
            .chain(shell)
            .chain(blocks)
            .chain(Some(sound))
            .collect()
    }

    /// Renders the Appearance section.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The mode, compact blocks and cursor rows.
    fn render_appearance(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let modes = [ThemeMode::System, ThemeMode::Dark, ThemeMode::Light];
        let settings = SettingsCenter::get(cx).clone();
        let current = settings.appearance.mode;
        let selected = modes.iter().position(|mode| *mode == current).unwrap_or(0);
        let cursor = settings.cursor;
        let themes = self.render_theme_choices(cx);
        let mode = vec![
            SettingRow::new(cx.tr(Text::AppearanceMode))
                .description(cx.tr(Text::AppearanceModeDescription))
                .control(
                    Segmented::new(
                        "settings-mode",
                        vec![
                            cx.tr(Text::SystemOption).into(),
                            cx.tr(Text::AppearanceDark).into(),
                            cx.tr(Text::AppearanceLight).into(),
                        ],
                        selected,
                    )
                    .named(cx.tr(Text::AppearanceMode))
                    .on_select(move |index, _, cx| use_mode(cx, modes[*index])),
                )
                .into_any_element(),
        ];
        let rest = vec![
            SettingRow::new(cx.tr(Text::CompactBlocks))
                .description(cx.tr(Text::CompactBlocksDescription))
                .control(
                    Switch::new("settings-compact", settings.appearance.compact_blocks)
                        .named(cx.tr(Text::CompactBlocks))
                        .on_toggle(|on, _, cx| {
                            SettingsCenter::change(cx, SettingChange::CompactBlocks(*on))
                        }),
                )
                .into_any_element(),
            SettingRow::new(cx.tr(Text::TerminalCursor))
                .description(cx.tr(Text::TerminalCursorDescription))
                .control(
                    cursor_choice(
                        "settings-terminal-cursor",
                        cursor.terminal,
                        SettingChange::TerminalCursor,
                        cx,
                    )
                    .named(cx.tr(Text::TerminalCursor)),
                )
                .into_any_element(),
            SettingRow::new(cx.tr(Text::EditorCursor))
                .description(cx.tr(Text::EditorCursorDescription))
                .control(
                    cursor_choice(
                        "settings-editor-cursor",
                        cursor.editor,
                        SettingChange::EditorCursor,
                        cx,
                    )
                    .named(cx.tr(Text::EditorCursor)),
                )
                .into_any_element(),
            SettingRow::new(cx.tr(Text::CursorBlink))
                .description(cx.tr(Text::CursorBlinkDescription))
                .control(
                    Switch::new("settings-cursor-blink", cursor.blink)
                        .named(cx.tr(Text::CursorBlink))
                        .on_toggle(|on, _, cx| {
                            SettingsCenter::change(cx, SettingChange::CursorBlink(*on))
                        }),
                )
                .into_any_element(),
        ];
        mode.into_iter().chain(themes).chain(rest).collect()
    }

    /// Renders the Data section.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The settings folder and reset rows.
    fn render_data(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let folder = SettingsCenter::config_dir(cx);
        let shown = format!(
            "{} · {}",
            cx.tr(Text::SettingsFolderDescription),
            tilde(&folder)
        );
        vec![
            SettingRow::new(cx.tr(Text::SettingsFolder))
                .description(shown)
                .control(
                    Button::new("settings-reveal-folder", cx.tr(Text::RevealInFinder))
                        .size(ButtonSize::Small)
                        .icon(Icon::Folder)
                        .on_click(move |_, _, cx| reveal_folder(&folder, cx)),
                )
                .into_any_element(),
            SettingRow::new(cx.tr(Text::ResetAllDataLabel))
                .description(cx.tr(Text::ResetDescription))
                .control(
                    Button::new("settings-reset", cx.tr(Text::ResetButton))
                        .size(ButtonSize::Small)
                        .variant(ButtonVariant::Danger)
                        .on_click(|_, window, cx| ask_reset(window.is_window_active(), cx)),
                )
                .into_any_element(),
        ]
    }

    /// Renders the shown section under its title.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The scrollable page.
    fn render_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let rows = match self.section {
            Section::General => self.render_general(cx),
            Section::Appearance => self.render_appearance(cx),
            Section::Themes => self.render_themes(cx),
            Section::Font => self.render_font(cx),
            Section::Keyboard => self.render_keyboard(cx),
            Section::Limits => self.render_limits(cx),
            Section::Privacy => self.render_privacy(cx),
            Section::Updates => self.render_updates(cx),
            Section::Data => self.render_data(cx),
        };
        let page = div()
            .flex()
            .flex_col()
            .max_w(px(CONTENT_MAX_WIDTH))
            .gap(px(spacing::S8))
            .px(px(spacing::S24))
            .py(px(spacing::S20))
            .child(
                div()
                    .text_size(px(font_size::XL))
                    .font_weight(FontWeight(font_weight::SEMIBOLD))
                    .text_color(theme.text.primary.hsla())
                    .child(cx.tr(self.section.label())),
            )
            .children(self.render_problems(cx))
            .child(div().flex().flex_col().children(rows));
        div().flex_1().min_w_0().h_full().child(ScrollArea::new(
            "settings-page",
            self.scroll.clone(),
            page,
        ))
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        trace::presented("settings", window, cx);
        let theme = cx.theme().clone();
        div()
            .id("settings")
            .key_context(CONTEXT)
            .on_action(|_: &NextControl, window, cx| window.focus_next(cx))
            .on_action(|_: &PreviousControl, window, cx| window.focus_prev(cx))
            .track_focus(&self.focus)
            .on_action(|_: &ClosePane, window, _| window.remove_window())
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background.hsla())
            .text_color(theme.text.primary.hsla())
            .text_size(px(font_size::BASE))
            .child(self.render_titlebar(window, cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_nav(cx))
                    .child(self.render_page(cx)),
            )
            .children(self.render_delete_theme(cx))
            .children(self.render_reset_keys(cx))
            .children(self.render_lowering(cx))
            .child(CaptionButtons)
    }
}

#[cfg(test)]
mod tests {
    use gpui::KeyContext;
    use rustle_ui::overlay::DIALOG_CONTEXT;

    use super::*;

    #[test]
    fn a_dialog_keeps_tab_from_the_controls_it_covers() {
        let stack = |names: &[&'static str]| -> Vec<KeyContext> {
            names
                .iter()
                .map(|name| KeyContext::parse(name).unwrap())
                .collect()
        };
        for binding in bindings() {
            let predicate = binding.predicate().unwrap();
            assert!(predicate.eval(&stack(&[CONTEXT])));
            assert!(!predicate.eval(&stack(&[CONTEXT, DIALOG_CONTEXT])));
        }
    }
}
