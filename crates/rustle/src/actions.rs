use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, actions};
use rustle_core::i18n::{Language, LanguagePreference, Text, text};
use rustle_core::platform::Platform;
use rustle_core::settings::SettingChange;
use rustle_core::theme::ThemeMode;
use rustle_ui::input;
use rustle_ui::state::UiExt;

use crate::gallery;
use crate::settings::SettingsCenter;
use crate::settings_window;
use crate::terminal::{
    ClearBuffer, ResetZoom, TerminalSettings, ToggleFrameStats, ZoomIn, ZoomOut,
};
use crate::update::UpdateCenter;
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
        CheckForUpdates,
        ResetAllData,
        OpenAppMenu,
        ToggleFullScreen,
    ]
);

/// Quits through the main window, which asks first while jobs run; quits at once without it.
///
/// # Arguments
/// * `cx` - Application context.
pub(crate) fn quit(cx: &mut App) {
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

/// Registers the application actions.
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
    cx.on_action(|_: &CheckForUpdates, cx: &mut App| {
        UpdateCenter::check_now(cx);
        settings_window::open_updates(cx);
    });
}

/// Gives the keys that always quit, whatever the keymap says.
///
/// # Arguments
/// * `platform` - The system.
///
/// # Returns
/// The ⌘Q binding on macOS; Windows closes the window with its own Alt+F4.
pub fn bindings(platform: Platform) -> Vec<KeyBinding> {
    match platform {
        Platform::MacOs => vec![KeyBinding::new("cmd-q", Quit, None)],
        Platform::Windows => Vec::new(),
    }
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

struct MenuState {
    platform: Platform,
    language: Language,
    preference: LanguagePreference,
    mode: ThemeMode,
    click_sound: bool,
    frame_stats: bool,
}

/// Rebuilds the localized menu bar from the current UI state.
///
/// # Arguments
/// * `cx` - Application context.
pub fn rebuild_menus(cx: &mut App) {
    cx.set_menus(menus(&MenuState {
        platform: cx.platform(),
        language: cx.language(),
        preference: cx.language_preference(),
        mode: cx.theme_mode(),
        click_sound: !cx.click_muted(),
        frame_stats: TerminalSettings::get(cx).show_stats,
    }));
}

/// Lists the application menus: the menu bar of macOS, the menu button of Windows.
///
/// # Arguments
/// * `state` - The system, the language and what is on.
///
/// # Returns
/// The menus, the application's own first.
fn menus(state: &MenuState) -> Vec<Menu> {
    let tr = |key| text(state.platform, state.language, key);
    let full_screen = (state.platform == Platform::Windows)
        .then(|| MenuItem::action(tr(Text::FullScreen), ToggleFullScreen));
    vec![
        Menu::new(tr(Text::MenuApp)).items([
            MenuItem::action(tr(Text::Settings), OpenSettings),
            MenuItem::action(tr(Text::CheckForUpdates), CheckForUpdates),
            MenuItem::separator(),
            MenuItem::os_submenu(tr(Text::MenuServices), SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(tr(Text::ResetAllData), ResetAllData),
            MenuItem::separator(),
            MenuItem::action(tr(Text::Quit), Quit),
        ]),
        Menu::new(tr(Text::MenuFile)).items([
            MenuItem::action(tr(Text::NewSession), NewSession),
            MenuItem::action(tr(Text::NewIncognitoSession), NewIncognitoSession),
            MenuItem::separator(),
            MenuItem::action(tr(Text::SplitRight), SplitRight),
            MenuItem::action(tr(Text::SplitDown), SplitDown),
            MenuItem::separator(),
            MenuItem::action(tr(Text::ClosePane), ClosePane),
            MenuItem::action(tr(Text::CloseSession), CloseSession),
            MenuItem::action(tr(Text::CloseWindow), CloseWindow),
        ]),
        Menu::new(tr(Text::MenuEdit)).items([
            MenuItem::os_action(tr(Text::Undo), input::Undo, OsAction::Undo),
            MenuItem::os_action(tr(Text::Redo), input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(tr(Text::Cut), input::Cut, OsAction::Cut),
            MenuItem::os_action(tr(Text::Copy), input::Copy, OsAction::Copy),
            MenuItem::os_action(tr(Text::Paste), input::Paste, OsAction::Paste),
            MenuItem::os_action(tr(Text::SelectAll), input::SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action(tr(Text::ClearBuffer), ClearBuffer),
        ]),
        Menu::new(tr(Text::MenuView)).items(
            [MenuItem::action(tr(Text::ToggleSidebar), ToggleSidebar)]
                .into_iter()
                .chain(full_screen)
                .chain([
                    MenuItem::separator(),
                    MenuItem::action(tr(Text::ZoomIn), ZoomIn),
                    MenuItem::action(tr(Text::ZoomOut), ZoomOut),
                    MenuItem::action(tr(Text::ActualSize), ResetZoom),
                    MenuItem::action(tr(Text::FrameStats), ToggleFrameStats)
                        .checked(state.frame_stats),
                    MenuItem::separator(),
                    MenuItem::submenu(
                        Menu::new(tr(Text::Appearance)).items([
                            MenuItem::action(tr(Text::AppearanceSystem), UseSystemAppearance)
                                .checked(state.mode == ThemeMode::System),
                            MenuItem::action(tr(Text::AppearanceDark), UseDarkAppearance)
                                .checked(state.mode == ThemeMode::Dark),
                            MenuItem::action(tr(Text::AppearanceLight), UseLightAppearance)
                                .checked(state.mode == ThemeMode::Light),
                        ]),
                    ),
                    MenuItem::submenu(
                        Menu::new(tr(Text::LanguageMenu)).items([
                            MenuItem::action(tr(Text::LanguageSystem), UseSystemLanguage)
                                .checked(state.preference == LanguagePreference::System),
                            MenuItem::action(Language::En.native_name(), UseEnglish).checked(
                                state.preference == LanguagePreference::Fixed(Language::En),
                            ),
                            MenuItem::action(Language::Es.native_name(), UseSpanish).checked(
                                state.preference == LanguagePreference::Fixed(Language::Es),
                            ),
                        ]),
                    ),
                    MenuItem::action(tr(Text::ClickSound), ToggleClickSound)
                        .checked(state.click_sound),
                    MenuItem::separator(),
                    MenuItem::action(tr(Text::ComponentGallery), OpenGallery),
                ]),
        ),
        Menu::new(tr(Text::MenuWindow)).items([
            MenuItem::action(tr(Text::Minimize), Minimize),
            MenuItem::separator(),
            MenuItem::action(tr(Text::SelectPaneLeft), SelectPaneLeft),
            MenuItem::action(tr(Text::SelectPaneRight), SelectPaneRight),
            MenuItem::action(tr(Text::SelectPaneAbove), SelectPaneAbove),
            MenuItem::action(tr(Text::SelectPaneBelow), SelectPaneBelow),
        ]),
    ]
}

#[cfg(test)]
mod tests {
    use gpui::Action;
    use rustle_core::keymap::commands;

    use super::*;
    use crate::keymap::command_action;

    fn state(platform: Platform) -> MenuState {
        MenuState {
            platform,
            language: Language::En,
            preference: LanguagePreference::System,
            mode: ThemeMode::Dark,
            click_sound: true,
            frame_stats: false,
        }
    }

    fn outline(items: &[MenuItem]) -> String {
        items
            .iter()
            .map(|item| match item {
                MenuItem::Separator => "-".to_string(),
                MenuItem::Submenu(menu) => format!("{}({})", menu.name, outline(&menu.items)),
                MenuItem::SystemMenu(menu) => format!("system:{}", menu.name),
                MenuItem::Action { name, checked, .. } if *checked => format!("*{name}"),
                MenuItem::Action { name, .. } => name.to_string(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn actions_of(items: Vec<MenuItem>) -> Vec<Box<dyn Action>> {
        items
            .into_iter()
            .flat_map(|item| match item {
                MenuItem::Action { action, .. } => vec![action],
                MenuItem::Submenu(menu) => actions_of(menu.items),
                _ => Vec::new(),
            })
            .collect()
    }

    #[test]
    fn the_macos_menu_bar_is_the_one_shipped_before_windows() {
        let shown: Vec<String> = menus(&state(Platform::MacOs))
            .iter()
            .map(|menu| format!("{}: {}", menu.name, outline(&menu.items)))
            .collect();
        assert_eq!(
            shown,
            [
                "Rustle: Settings…, Check for Updates…, -, system:Services, -, Reset and Remove All Data…, -, Quit Rustle",
                "File: New session, New Incognito Session, -, Split Right, Split Down, -, Close Pane, Close Session, Close Window",
                "Edit: Undo, Redo, -, Cut, Copy, Paste, Select All, -, Clear Buffer",
                "View: Toggle Sidebar, -, Bigger, Smaller, Default Size, Frame Stats, -, Appearance(Use System Setting, *Dark, Light), Language(*Use System Language, English, Español), *Click Sound, -, Component Gallery",
                "Window: Minimize, -, Select Pane on the Left, Select Pane on the Right, Select Pane Above, Select Pane Below",
            ]
        );
    }

    #[test]
    fn every_windows_command_can_be_reached_with_the_mouse() {
        let elsewhere = [
            ("app.menu", "the menu button"),
            ("sidebar.sessions", "the tab strip"),
            ("sidebar.jobs", "the tab strip"),
            ("sidebar.control", "the tab strip"),
            ("sidebar.alias", "the tab strip"),
            ("terminal.page_up", "the wheel and the scroll bar"),
            ("terminal.page_down", "the wheel and the scroll bar"),
            ("terminal.top", "the wheel and the scroll bar"),
            ("terminal.bottom", "the wheel and the scroll bar"),
        ];
        let listed: Vec<Box<dyn Action>> = menus(&state(Platform::Windows))
            .into_iter()
            .flat_map(|menu| actions_of(menu.items))
            .collect();
        for command in commands(Platform::Windows) {
            let (action, _) = command_action(command.id).unwrap();
            let in_menu = listed.iter().any(|other| other.partial_eq(action.as_ref()));
            let other = elsewhere.iter().any(|(id, _)| *id == command.id);
            assert!(in_menu != other, "{}", command.id);
        }
    }
}
