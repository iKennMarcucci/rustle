use std::path::{Path, PathBuf};

use futures::channel::oneshot;
use gpui::{
    AnyElement, App, Context, FontWeight, IntoElement, ParentElement, Role, SharedString, Styled,
    Window, anchored, deferred, div, prelude::*, px,
};
use rustle_config::read_warp;
use rustle_core::config::{FileIssue, StoredTheme};
use rustle_core::config_text::{and_more, file_issue, file_problem, import_note, with_line};
use rustle_core::i18n::{Language, Text, text};
use rustle_core::metrics::{font_size, font_weight, radius, spacing};
use rustle_core::platform::Platform;
use rustle_core::theme::{Appearance, ThemeBase, dark_base, free_name, light_base, same_name};
use rustle_ui::button::{Button, ButtonSize, ButtonVariant, IconButton};
use rustle_ui::icon::{Icon, IconView};
use rustle_ui::layout::{Banner, BannerTone, SettingRow};
use rustle_ui::overlay::Modal;
use rustle_ui::picker::Picker;
use rustle_ui::state::{ToHsla, UiExt, play_click};

use super::SettingsView;
use crate::platform::{PLATFORM, choose_file, home_dir};
use crate::settings::SettingsCenter;

const WARP_THEMES: [&str; 2] = [".warp", "themes"];
const WARP_THEMES_ON_WINDOWS: [&str; 4] = ["warp", "Warp", "data", "themes"];
const ROAMING_VARIABLE: &str = "APPDATA";
const MAX_IMPORT_BYTES: u64 = 1024 * 1024;
const SHOWN_PROBLEMS: usize = 4;
const CHIP_WIDTH: f32 = 56.0;
const CHIP_HEIGHT: f32 = 36.0;
const DOT: f32 = 6.0;
const MENU_WIDTH: f32 = 240.0;
const MENU_ROW: f32 = 28.0;
const CHIP_COLORS: [usize; 4] = [1, 2, 4, 5];

/// Reads a Warp theme file for import.
///
/// # Arguments
/// * `language` - The display language.
/// * `path` - The chosen file.
///
/// # Returns
/// The theme and notes on what changed, or the lines explaining the failure.
pub fn read_import(
    language: Language,
    path: &Path,
) -> Result<(ThemeBase, Vec<String>), Vec<String>> {
    let unreadable = |error: std::io::Error| {
        vec![file_issue(
            PLATFORM,
            language,
            &FileIssue::Unreadable(error.to_string()),
        )]
    };
    let size = std::fs::metadata(path).map_err(unreadable)?.len();
    if size > MAX_IMPORT_BYTES {
        return Err(vec![text(PLATFORM, language, Text::ThemeFileTooBig).into()]);
    }
    let content = std::fs::read_to_string(path).map_err(unreadable)?;
    let name = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().replace(['_', '-'], " "))
        .unwrap_or_default();
    match read_warp(&content, name.trim()) {
        Ok(mut imported) => {
            imported
                .notes
                .sort_by_key(|(line, _)| line.unwrap_or(usize::MAX));
            let notes = imported
                .notes
                .iter()
                .map(|(line, note)| import_note(language, *line, note))
                .collect();
            Ok((imported.base, notes))
        }
        Err(errors) => {
            let hidden = errors.len().saturating_sub(SHOWN_PROBLEMS);
            let shown = errors
                .into_iter()
                .take(SHOWN_PROBLEMS)
                .map(|(line, issue)| {
                    with_line(language, line, file_issue(PLATFORM, language, &issue))
                });
            Err(shown
                .chain((hidden > 0).then(|| and_more(language, hidden)))
                .collect())
        }
    }
}

/// Picks the folder the import chooser opens at.
///
/// # Arguments
/// * `platform` - The system.
/// * `home` - The home folder.
/// * `roaming` - Where Windows keeps the settings of programs, if known.
///
/// # Returns
/// The first folder of Warp's themes that exists, else the home folder.
fn import_folder(platform: Platform, home: &Path, roaming: Option<PathBuf>) -> PathBuf {
    let inside = |folder: PathBuf, names: &[&str]| {
        names.iter().fold(folder, |folder, name| folder.join(name))
    };
    let on_windows = roaming
        .filter(|_| platform == Platform::Windows)
        .map(|folder| inside(folder, &WARP_THEMES_ON_WINDOWS));
    on_windows
        .into_iter()
        .chain([inside(home.to_path_buf(), &WARP_THEMES)])
        .find(|folder| folder.is_dir())
        .unwrap_or_else(|| home.to_path_buf())
}

/// Gives the built-in theme of an appearance.
///
/// # Arguments
/// * `appearance` - Dark or light.
///
/// # Returns
/// Rustle Dark or Rustle Light.
fn builtin(appearance: Appearance) -> ThemeBase {
    match appearance {
        Appearance::Dark => dark_base(),
        Appearance::Light => light_base(),
    }
}

/// Lists every theme name in use, built-in ones included.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// The names.
fn names_in_use(cx: &App) -> Vec<String> {
    [dark_base().name, light_base().name]
        .into_iter()
        .chain(
            SettingsCenter::stored_themes(cx)
                .iter()
                .map(|stored| stored.base.name.clone()),
        )
        .collect()
}

/// Finds a free name close to a wanted one.
///
/// # Arguments
/// * `wanted` - The name to start from.
/// * `cx` - Application context.
///
/// # Returns
/// The wanted name or a numbered variant.
fn unused_name(wanted: &str, cx: &App) -> String {
    let names = names_in_use(cx);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    free_name(wanted, &names)
}

/// Tells whether a theme is the one used for its appearance.
///
/// # Arguments
/// * `theme` - The theme.
/// * `cx` - Application context.
///
/// # Returns
/// True when it is the chosen theme, or the built-in one standing in for a missing choice.
fn in_use(theme: &ThemeBase, cx: &App) -> bool {
    cx.global::<SettingsCenter>()
        .chosen_themes()
        .iter()
        .any(|(used, _)| used.appearance == theme.appearance && same_name(&used.name, &theme.name))
}

/// Draws a small sample of a theme: its background, text and a few terminal colors.
///
/// # Arguments
/// * `theme` - The theme.
///
/// # Returns
/// The chip.
fn chip(theme: &ThemeBase) -> AnyElement {
    div()
        .flex_none()
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(spacing::S2))
        .w(px(CHIP_WIDTH))
        .h(px(CHIP_HEIGHT))
        .px(px(spacing::S8))
        .rounded(px(radius::CONTROL))
        .bg(theme.background.hsla())
        .border_1()
        .border_color(theme.foreground.with_alpha(0.2).hsla())
        .child(
            div()
                .text_size(px(font_size::SM))
                .font_weight(FontWeight(font_weight::SEMIBOLD))
                .text_color(theme.foreground.hsla())
                .child("Aa"),
        )
        .child(
            div()
                .flex()
                .gap(px(spacing::S2))
                .children(CHIP_COLORS.map(|index| {
                    div()
                        .size(px(DOT))
                        .rounded_full()
                        .bg(theme.ansi[index].hsla())
                })),
        )
        .into_any_element()
}

impl SettingsView {
    /// Opens the editor on a copy of a theme.
    ///
    /// # Arguments
    /// * `theme` - The theme copied.
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    fn duplicate_theme(&mut self, theme: ThemeBase, window: &mut Window, cx: &mut Context<Self>) {
        let mut draft = theme;
        let wanted = format!("{} {}", draft.name, cx.tr(Text::ThemeCopy));
        draft.name = unused_name(&wanted, cx);
        self.open_editor(None, None, draft, Vec::new(), window, cx);
    }

    /// Opens the editor on a new theme based on the built-in one shown now.
    ///
    /// # Arguments
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    fn new_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut draft = builtin(cx.theme().appearance);
        draft.name = unused_name(cx.tr(Text::NewThemeName), cx);
        self.open_editor(None, None, draft, Vec::new(), window, cx);
    }

    /// Asks for a Warp theme file and opens it in the editor.
    ///
    /// # Arguments
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    fn import_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (sender, chosen) = oneshot::channel();
        let roaming = std::env::var_os(ROAMING_VARIABLE).map(PathBuf::from);
        choose_file(
            &import_folder(PLATFORM, &home_dir(), roaming),
            cx.tr(Text::ImportPrompt),
            move |path| {
                let _ = sender.send(path);
            },
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(path)) = chosen.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| this.imported(&path, window, cx))
                .ok();
        })
        .detach();
    }

    /// Opens an imported theme as an unsaved draft, or shows why it could not be read.
    ///
    /// # Arguments
    /// * `path` - The chosen file.
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    fn imported(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match read_import(cx.language(), path) {
            Ok((mut draft, notes)) => {
                self.import_problem = None;
                draft.name = unused_name(&draft.name, cx);
                self.open_editor(None, None, draft, notes, window, cx);
            }
            Err(lines) => {
                self.import_problem = Some(lines);
                cx.notify();
            }
        }
    }

    /// Asks before deleting a theme file.
    ///
    /// # Arguments
    /// * `stored` - The theme.
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    fn ask_delete_theme(
        &mut self,
        stored: StoredTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.deleting = Some(stored);
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Deletes the theme the dialog asked about.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn delete_asked_theme(&mut self, cx: &mut Context<Self>) {
        if let Some(stored) = self.deleting.take() {
            SettingsCenter::delete_theme(cx, stored);
        }
        cx.notify();
    }

    /// Renders the Themes section: the editor while a theme is edited, else the list.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The rows.
    pub(super) fn render_themes(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.editor.is_some() {
            return self.render_editor(cx);
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        let language = cx.language();
        let problems = SettingsCenter::theme_problems(cx);
        if !problems.is_empty() {
            let mut banner = Banner::new(
                "theme-problems",
                BannerTone::Error,
                cx.tr(Text::ThemeProblemsTitle),
            );
            for problem in problems.iter().take(SHOWN_PROBLEMS) {
                banner = banner.line(file_problem(PLATFORM, language, problem));
            }
            if problems.len() > SHOWN_PROBLEMS {
                banner = banner.line(and_more(language, problems.len() - SHOWN_PROBLEMS));
            }
            rows.push(
                banner
                    .action(
                        Button::new("theme-read-again", cx.tr(Text::ReadAgain))
                            .size(ButtonSize::Small)
                            .on_click(|_, _, cx| SettingsCenter::reload(cx)),
                    )
                    .into_any_element(),
            );
        }
        if let Some(lines) = &self.import_problem {
            let mut banner = Banner::new(
                "theme-import-problem",
                BannerTone::Error,
                cx.tr(Text::ImportFailedTitle),
            );
            for line in lines {
                banner = banner.line(line.clone());
            }
            rows.push(
                banner
                    .action(
                        Button::new("theme-import-dismiss", cx.tr(Text::Dismiss))
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.import_problem = None;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        let after_banner = !rows.is_empty();
        rows.push(
            div()
                .flex()
                .gap(px(spacing::S8))
                .pb(px(spacing::S8))
                .when(after_banner, |el| el.pt(px(spacing::S12)))
                .child(
                    Button::new("theme-new", cx.tr(Text::NewTheme))
                        .size(ButtonSize::Small)
                        .variant(ButtonVariant::Primary)
                        .icon(Icon::Plus)
                        .on_click(cx.listener(|this, _, window, cx| this.new_theme(window, cx))),
                )
                .child(
                    Button::new("theme-import", cx.tr(Text::ImportWarpTheme))
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, window, cx| this.import_theme(window, cx))),
                )
                .into_any_element(),
        );
        let mut stored: Vec<StoredTheme> = SettingsCenter::stored_themes(cx).to_vec();
        stored.sort_by_key(|theme| theme.base.name.to_lowercase());
        for (index, theme) in [dark_base(), light_base()].into_iter().enumerate() {
            rows.push(self.render_theme_row(index, theme, None, cx));
        }
        for (index, stored) in stored.into_iter().enumerate() {
            let theme = stored.base.clone();
            rows.push(self.render_theme_row(index + 2, theme, Some(stored), cx));
        }
        rows
    }

    /// Renders one theme in the list with its actions.
    ///
    /// # Arguments
    /// * `index` - Position in the list, for element ids.
    /// * `theme` - The theme.
    /// * `stored` - Its file, or `None` for a built-in theme.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The row.
    fn render_theme_row(
        &self,
        index: usize,
        theme: ThemeBase,
        stored: Option<StoredTheme>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().clone();
        let appearance = match theme.appearance {
            Appearance::Dark => cx.tr(Text::AppearanceDark),
            Appearance::Light => cx.tr(Text::AppearanceLight),
        };
        let mut details = vec![appearance.to_string()];
        if stored.is_none() {
            details.push(cx.tr(Text::BuiltInTheme).into());
        }
        if in_use(&theme, cx) {
            details.push(cx.tr(Text::ThemeInUse).into());
        }
        let copy = theme.clone();
        let mut actions = div().flex().flex_none().items_center().gap(px(spacing::S4));
        if let Some(stored) = stored.clone() {
            let edited = stored.clone();
            actions = actions.child(
                IconButton::new(("theme-edit", index), Icon::Pencil, cx.tr(Text::Edit))
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_editor(
                            Some(edited.slug.clone()),
                            Some(edited.base.clone()),
                            edited.base.clone(),
                            Vec::new(),
                            window,
                            cx,
                        )
                    })),
            );
        }
        actions = actions.child(
            IconButton::new(
                ("theme-duplicate", index),
                Icon::Duplicate,
                cx.tr(Text::Duplicate),
            )
            .size(ButtonSize::Small)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.duplicate_theme(copy.clone(), window, cx)
            })),
        );
        if let Some(stored) = stored {
            let file = SettingsCenter::themes_dir(cx).join(format!("{}.toml", stored.slug));
            actions = actions
                .child(
                    IconButton::new(
                        ("theme-reveal", index),
                        Icon::Folder,
                        cx.tr(Text::RevealInFinder),
                    )
                    .size(ButtonSize::Small)
                    .on_click(move |_, _, cx| cx.reveal_path(&file)),
                )
                .child(
                    IconButton::new(("theme-delete", index), Icon::Trash, cx.tr(Text::Delete))
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.ask_delete_theme(stored.clone(), window, cx)
                        })),
                );
        }
        div()
            .id(("theme-row", index))
            .flex()
            .items_center()
            .gap(px(spacing::S12))
            .py(px(spacing::S8))
            .border_b_1()
            .border_color(colors.border.subtle.hsla())
            .child(chip(&theme))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(spacing::S2))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(font_size::MD))
                            .font_weight(FontWeight(font_weight::MEDIUM))
                            .child(theme.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(font_size::SM))
                            .text_color(colors.text.secondary.hsla())
                            .child(details.join(" · ")),
                    ),
            )
            .child(actions)
            .into_any_element()
    }

    /// Renders the dialog asking to delete a theme.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The dialog, or `None` when nothing is asked.
    pub(super) fn render_delete_theme(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.deleting.as_ref()?;
        let view = cx.entity().downgrade();
        Some(
            Modal::new(
                "theme-delete-dialog",
                cx.tr(Text::DeleteThemeTitle),
                cx.tr(Text::DeleteThemeBody),
                move |_, cx| {
                    view.update(cx, |this, cx| {
                        this.deleting = None;
                        cx.notify();
                    })
                    .ok();
                },
            )
            .focus(self.focus.clone())
            .action(
                Button::new("theme-delete-cancel", cx.tr(Text::Cancel)).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.deleting = None;
                        cx.notify();
                    },
                )),
            )
            .action(
                Button::new("theme-delete-confirm", cx.tr(Text::Delete))
                    .variant(ButtonVariant::Danger)
                    .on_click(cx.listener(|this, _, _, cx| this.delete_asked_theme(cx))),
            )
            .into_any_element(),
        )
    }

    /// Renders the dark and light theme rows of the Appearance section.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// One row per appearance, with its theme picker.
    pub(super) fn render_theme_choices(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        [
            (
                Appearance::Dark,
                Text::DarkTheme,
                Text::DarkThemeDescription,
            ),
            (
                Appearance::Light,
                Text::LightTheme,
                Text::LightThemeDescription,
            ),
        ]
        .into_iter()
        .map(|(appearance, label, description)| {
            let shown = SettingsCenter::get(cx).appearance.clone();
            let name = match appearance {
                Appearance::Dark => shown.dark_theme,
                Appearance::Light => shown.light_theme,
            };
            let usable = SettingsCenter::themes(cx)
                .of(appearance)
                .iter()
                .any(|theme| same_name(&theme.name, &name));
            let picker = div()
                .child(
                    Picker::new(("settings-theme", appearance as usize), name.clone())
                        .named(cx.tr(label))
                        .invalid(!usable)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.theme_menu = if this.theme_menu == Some(appearance) {
                                None
                            } else {
                                Some(appearance)
                            };
                            cx.notify();
                        })),
                )
                .children(
                    (self.theme_menu == Some(appearance))
                        .then(|| self.render_theme_menu(appearance, &name, cx)),
                );
            SettingRow::new(cx.tr(label))
                .description(cx.tr(description))
                .control(picker)
                .into_any_element()
        })
        .collect()
    }

    /// Renders the list of themes of one appearance under its picker.
    ///
    /// # Arguments
    /// * `appearance` - Dark or light.
    /// * `current` - The theme chosen now.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The floating list.
    fn render_theme_menu(
        &self,
        appearance: Appearance,
        current: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let hover = theme.overlay.hover.hsla();
        let rows = SettingsCenter::themes(cx)
            .of(appearance)
            .into_iter()
            .enumerate()
            .map(|(index, option)| {
                let chosen = same_name(&option.name, current);
                let name: SharedString = option.name.clone().into();
                let pick = option.name.clone();
                div()
                    .id(("settings-theme-option", index))
                    .role(Role::MenuItem)
                    .aria_label(name.clone())
                    .aria_selected(chosen)
                    .flex()
                    .items_center()
                    .gap(px(spacing::S8))
                    .h(px(MENU_ROW))
                    .px(px(spacing::S8))
                    .rounded(px(radius::CONTROL))
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .when(PLATFORM == Platform::Windows, |el| {
                        el.focusable()
                            .tab_stop(true)
                            .focus_visible(move |style| style.bg(hover))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        play_click(cx);
                        this.theme_menu = None;
                        let change = match appearance {
                            Appearance::Dark => {
                                rustle_core::settings::SettingChange::DarkTheme(pick.clone())
                            }
                            Appearance::Light => {
                                rustle_core::settings::SettingChange::LightTheme(pick.clone())
                            }
                        };
                        SettingsCenter::change(cx, change);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(spacing::S12))
                            .rounded_full()
                            .bg(option.background.hsla())
                            .border_1()
                            .border_color(option.foreground.with_alpha(0.3).hsla()),
                    )
                    .child(div().flex_1().truncate().child(name))
                    .when(chosen, |el| {
                        el.child(IconView::new(Icon::Check, theme.accent.hsla()).size(14.0))
                    })
            });
        let panel = div()
            .id(("settings-theme-menu", appearance as usize))
            .role(Role::Menu)
            .occlude()
            .w(px(MENU_WIDTH))
            .mt(px(spacing::S4))
            .p(px(spacing::S4))
            .flex()
            .flex_col()
            .rounded(px(radius::MENU))
            .bg(theme.surface[1].hsla())
            .border_1()
            .border_color(theme.border.normal.hsla())
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.theme_menu = None;
                cx.notify();
            }))
            .children(rows);
        deferred(
            anchored()
                .snap_to_window_with_margin(px(spacing::S8))
                .child(panel),
        )
        .with_priority(1)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "rustle-import-{}-{}",
            std::process::id(),
            name.replace('.', "-")
        ));
        std::fs::create_dir_all(&folder).unwrap();
        folder.join(name)
    }

    const WARP: &str = "accent: '#268bd2'\nbackground: '#002b36'\nforeground: '#839496'\ndetails: darker\nterminal_colors:\n  normal:\n    black: '#073642'\n    red: '#dc322f'\n    green: '#859900'\n    yellow: '#b58900'\n    blue: '#268bd2'\n    magenta: '#d33682'\n    cyan: '#2aa198'\n    white: '#eee8d5'\n  bright:\n    black: '#002b36'\n    red: '#cb4b16'\n    green: '#586e75'\n    yellow: '#657b83'\n    blue: '#839496'\n    magenta: '#6c71c4'\n    cyan: '#93a1a1'\n    white: '#fdf6e3'\n";

    #[test]
    fn a_warp_file_opens_as_a_theme_named_after_the_file() {
        let path = scratch("solarized_dark.yaml");
        std::fs::write(&path, WARP).unwrap();
        let (theme, notes) = read_import(Language::En, &path).unwrap();
        assert_eq!(theme.name, "solarized dark");
        assert_eq!(theme.appearance, Appearance::Dark);
        assert!(notes.is_empty());
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_broken_or_huge_file_explains_itself_with_the_line() {
        let path = scratch("broken.yaml");
        std::fs::write(&path, "accent: '#268bd2'\nbackground: '#002b36'\n").unwrap();
        let lines = read_import(Language::En, &path).unwrap_err();
        assert_eq!(lines.len(), SHOWN_PROBLEMS + 1);
        assert!(
            lines[SHOWN_PROBLEMS].starts_with("and ") && lines[SHOWN_PROBLEMS].ends_with(" more")
        );
        let huge = scratch("huge.yaml");
        std::fs::write(&huge, "#".repeat(MAX_IMPORT_BYTES as usize + 1)).unwrap();
        assert_eq!(
            read_import(Language::Es, &huge).unwrap_err(),
            vec!["El archivo pesa más de 1 MB".to_string()]
        );
        let missing = read_import(Language::En, Path::new("/nonexistent/rustle.yaml"));
        assert!(missing.unwrap_err()[0].starts_with("can't be read"));
        std::fs::remove_file(&path).ok();
        std::fs::remove_file(&huge).ok();
    }

    #[test]
    fn the_chooser_starts_in_the_warp_folder_when_there_is_one() {
        let home = scratch("home").with_extension("");
        std::fs::create_dir_all(&home).unwrap();
        let roaming = home.join("Roaming");
        let folder = |platform| import_folder(platform, &home, Some(roaming.clone()));
        let own = roaming
            .join("warp")
            .join("Warp")
            .join("data")
            .join("themes");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        assert_eq!(Platform::ALL.map(folder), [home.clone(), home.clone()]);
        std::fs::create_dir_all(&own).unwrap();
        assert_eq!(Platform::ALL.map(folder), [home.clone(), own.clone()]);
        let shared = home.join(".warp").join("themes");
        std::fs::create_dir_all(&shared).unwrap();
        assert_eq!(Platform::ALL.map(folder), [shared.clone(), own]);
        assert_eq!(import_folder(Platform::Windows, &home, None), shared);
        std::fs::remove_dir_all(&home).ok();
    }
}
