use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, actions};
use rustle_core::i18n::{Language, LanguagePreference, Text};
use rustle_core::settings::SettingChange;
use rustle_core::theme::ThemeMode;
use rustle_ui::input;
use rustle_ui::state::UiExt;

use crate::gallery;
use crate::settings::SettingsCenter;
use crate::settings_window;
use crate::terminal::{ClearBuffer, ResetZoom, ToggleFrameStats, ZoomIn, ZoomOut};
use crate::workspace::Workspace;

actions!(
    rustle,
    [
        Quit,
        CloseWindow,
        CloseSession,
        Minimize,
        ToggleSidebar,
        ShowSessions,
        ShowJobs,
        ShowControl,
        ShowAlias,
        NewSession,
        NewIncognitoSession,
        ClosePane,
        SplitRight,
        SplitDown,
        SelectPaneLeft,
        SelectPaneRight,
        SelectPaneAbove,
        SelectPaneBelow,
        UseSystemAppearance,
        UseDarkAppearance,
        UseLightAppearance,
        UseSystemLanguage,
        UseEnglish,
        UseSpanish,
        ToggleClickSound,
        OpenGallery,
        OpenSettings,
        ResetAllData,
    ]
);

/// Quits through the main window, which asks first while jobs run; quits at once without it.
///
/// # Arguments
/// * `cx` - Application context.
fn quit(cx: &mut App) {
    let asked = cx
        .windows()
        .into_iter()
        .find_map(|handle| handle.downcast::<Workspace>())
        .is_some_and(|handle| {
            handle
                .update(cx, |workspace, window, cx| {
                    workspace.request_quit(window, cx)
                })
                .is_ok()
        });
    if !asked {
        cx.quit();
    }
}

/// Registers application actions, key bindings and the menu bar.
///
/// # Arguments
/// * `cx` - Application context.
pub fn register(cx: &mut App) {
    cx.on_action(|_: &Quit, cx: &mut App| quit(cx));
    cx.on_action(|_: &UseSystemAppearance, cx: &mut App| use_mode(cx, ThemeMode::System));
    cx.on_action(|_: &UseDarkAppearance, cx: &mut App| use_mode(cx, ThemeMode::Dark));
    cx.on_action(|_: &UseLightAppearance, cx: &mut App| use_mode(cx, ThemeMode::Light));
    cx.on_action(|_: &UseSystemLanguage, cx: &mut App| {
        use_language(cx, LanguagePreference::System)
    });
    cx.on_action(|_: &UseEnglish, cx: &mut App| {
        use_language(cx, LanguagePreference::Fixed(Language::En))
    });
    cx.on_action(|_: &UseSpanish, cx: &mut App| {
        use_language(cx, LanguagePreference::Fixed(Language::Es))
    });
    cx.on_action(|_: &ToggleClickSound, cx: &mut App| {
        let muted = cx.click_muted();
        use_click_sound(cx, muted);
    });
    cx.on_action(|_: &OpenGallery, cx: &mut App| gallery::open(cx));
    cx.on_action(|_: &OpenSettings, cx: &mut App| settings_window::open(cx));
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-w", ClosePane, None),
        KeyBinding::new("cmd-d", SplitRight, None),
        KeyBinding::new("cmd-shift-d", SplitDown, None),
        KeyBinding::new("alt-cmd-left", SelectPaneLeft, None),
        KeyBinding::new("alt-cmd-right", SelectPaneRight, None),
        KeyBinding::new("alt-cmd-up", SelectPaneAbove, None),
        KeyBinding::new("alt-cmd-down", SelectPaneBelow, None),
        KeyBinding::new("cmd-shift-w", CloseWindow, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-\\", ToggleSidebar, None),
        KeyBinding::new("cmd-1", ShowSessions, None),
        KeyBinding::new("cmd-2", ShowJobs, None),
        KeyBinding::new("cmd-3", ShowControl, None),
        KeyBinding::new("cmd-4", ShowAlias, None),
        KeyBinding::new("cmd-t", NewSession, None),
        KeyBinding::new("cmd-shift-n", NewIncognitoSession, None),
    ]);
    rebuild_menus(cx);
}

/// Chooses the appearance mode through the settings, so it is saved.
///
/// # Arguments
/// * `cx` - Application context.
/// * `mode` - System, dark or light.
pub fn use_mode(cx: &mut App, mode: ThemeMode) {
    SettingsCenter::change(cx, SettingChange::Mode(mode));
}

/// Chooses the language through the settings, so it is saved.
///
/// # Arguments
/// * `cx` - Application context.
/// * `preference` - System or a fixed language.
pub fn use_language(cx: &mut App, preference: LanguagePreference) {
    SettingsCenter::change(cx, SettingChange::Language(preference));
}

/// Turns the click sound on or off through the settings, so it is saved.
///
/// # Arguments
/// * `cx` - Application context.
/// * `on` - True to hear the click.
pub fn use_click_sound(cx: &mut App, on: bool) {
    SettingsCenter::change(cx, SettingChange::ClickSound(on));
}

/// Rebuilds the localized menu bar from the current UI state.
///
/// # Arguments
/// * `cx` - Application context.
pub fn rebuild_menus(cx: &mut App) {
    let mode = cx.theme_mode();
    let language = cx.language_preference();
    let muted = cx.click_muted();
    let menus = [
        Menu::new(cx.tr(Text::MenuApp)).items([
            MenuItem::action(cx.tr(Text::Settings), OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(cx.tr(Text::ResetAllData), ResetAllData),
            MenuItem::separator(),
            MenuItem::action(cx.tr(Text::Quit), Quit),
        ]),
        Menu::new(cx.tr(Text::MenuFile)).items([
            MenuItem::action(cx.tr(Text::NewSession), NewSession),
            MenuItem::action(cx.tr(Text::NewIncognitoSession), NewIncognitoSession),
            MenuItem::separator(),
            MenuItem::action(cx.tr(Text::SplitRight), SplitRight),
            MenuItem::action(cx.tr(Text::SplitDown), SplitDown),
            MenuItem::separator(),
            MenuItem::action(cx.tr(Text::ClosePane), ClosePane),
            MenuItem::action(cx.tr(Text::CloseSession), CloseSession),
            MenuItem::action(cx.tr(Text::CloseWindow), CloseWindow),
        ]),
        Menu::new(cx.tr(Text::MenuEdit)).items([
            MenuItem::os_action(cx.tr(Text::Undo), input::Undo, OsAction::Undo),
            MenuItem::os_action(cx.tr(Text::Redo), input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(cx.tr(Text::Cut), input::Cut, OsAction::Cut),
            MenuItem::os_action(cx.tr(Text::Copy), input::Copy, OsAction::Copy),
            MenuItem::os_action(cx.tr(Text::Paste), input::Paste, OsAction::Paste),
            MenuItem::os_action(
                cx.tr(Text::SelectAll),
                input::SelectAll,
                OsAction::SelectAll,
            ),
            MenuItem::separator(),
            MenuItem::action(cx.tr(Text::ClearBuffer), ClearBuffer),
        ]),
        Menu::new(cx.tr(Text::MenuView)).items([
            MenuItem::action(cx.tr(Text::ToggleSidebar), ToggleSidebar),
            MenuItem::separator(),
            MenuItem::action(cx.tr(Text::ZoomIn), ZoomIn),
            MenuItem::action(cx.tr(Text::ZoomOut), ZoomOut),
            MenuItem::action(cx.tr(Text::ActualSize), ResetZoom),
            MenuItem::action(cx.tr(Text::FrameStats), ToggleFrameStats)
                .checked(crate::terminal::TerminalSettings::get(cx).show_stats),
            MenuItem::separator(),
            MenuItem::submenu(
                Menu::new(cx.tr(Text::Appearance)).items([
                    MenuItem::action(cx.tr(Text::AppearanceSystem), UseSystemAppearance)
                        .checked(mode == ThemeMode::System),
                    MenuItem::action(cx.tr(Text::AppearanceDark), UseDarkAppearance)
                        .checked(mode == ThemeMode::Dark),
                    MenuItem::action(cx.tr(Text::AppearanceLight), UseLightAppearance)
                        .checked(mode == ThemeMode::Light),
                ]),
            ),
            MenuItem::submenu(
                Menu::new(cx.tr(Text::LanguageMenu)).items([
                    MenuItem::action(cx.tr(Text::LanguageSystem), UseSystemLanguage)
                        .checked(language == LanguagePreference::System),
                    MenuItem::action(Language::En.native_name(), UseEnglish)
                        .checked(language == LanguagePreference::Fixed(Language::En)),
                    MenuItem::action(Language::Es.native_name(), UseSpanish)
                        .checked(language == LanguagePreference::Fixed(Language::Es)),
                ]),
            ),
            MenuItem::action(cx.tr(Text::ClickSound), ToggleClickSound).checked(!muted),
            MenuItem::separator(),
            MenuItem::action(cx.tr(Text::ComponentGallery), OpenGallery),
        ]),
        Menu::new(cx.tr(Text::MenuWindow)).items([
            MenuItem::action(cx.tr(Text::Minimize), Minimize),
            MenuItem::separator(),
            MenuItem::action(cx.tr(Text::SelectPaneLeft), SelectPaneLeft),
            MenuItem::action(cx.tr(Text::SelectPaneRight), SelectPaneRight),
            MenuItem::action(cx.tr(Text::SelectPaneAbove), SelectPaneAbove),
            MenuItem::action(cx.tr(Text::SelectPaneBelow), SelectPaneBelow),
        ]),
    ];
    cx.set_menus(menus);
}
