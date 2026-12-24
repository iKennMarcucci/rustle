use std::rc::Rc;

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, SharedString};
use rustle_core::keymap::{Keymap, Shortcut, commands};
use rustle_core::platform::Platform;
use rustle_ui::input;
use rustle_ui::state::UiExt;

use crate::actions::{
    self, ClosePane, CloseSession, CloseWindow, Minimize, NewIncognitoSession, NewSession,
    OpenAppMenu, OpenGallery, OpenSettings, SelectPaneAbove, SelectPaneBelow, SelectPaneLeft,
    SelectPaneRight, ShowAlias, ShowControl, ShowJobs, ShowSessions, SplitDown, SplitRight,
    ToggleFullScreen, ToggleSidebar, UseDarkAppearance, UseLightAppearance, UseSystemAppearance,
    rebuild_menus,
};
use crate::settings::SettingsCenter;
use crate::settings_window;
use crate::terminal::{
    self, ClearBuffer, ResetZoom, ScrollPageDown, ScrollPageUp, ScrollToBottom, ScrollToTop,
    ToggleFrameStats, ZoomIn, ZoomOut,
};
use crate::workspace;

const TERMINAL: &str = "Terminal";

type Planned = (Shortcut, Box<dyn Action>, Option<&'static str>);

/// Binds a command's action everywhere.
///
/// # Arguments
/// * `action` - The action.
///
/// # Returns
/// The action with no key context.
fn anywhere(action: impl Action) -> Option<(Box<dyn Action>, Option<&'static str>)> {
    Some((Box::new(action), None))
}

/// Binds a command's action only while a terminal has focus.
///
/// # Arguments
/// * `action` - The action.
///
/// # Returns
/// The action with the terminal's key context.
fn in_terminal(action: impl Action) -> Option<(Box<dyn Action>, Option<&'static str>)> {
    Some((Box::new(action), Some(TERMINAL)))
}

/// Gives the action a command runs and the key context it is bound in.
///
/// # Arguments
/// * `id` - The command id.
///
/// # Returns
/// The action and context, or `None` for an unknown id.
pub fn command_action(id: &str) -> Option<(Box<dyn Action>, Option<&'static str>)> {
    match id {
        "app.settings" => anywhere(OpenSettings),
        "app.gallery" => anywhere(OpenGallery),
        "session.new" => anywhere(NewSession),
        "session.new_incognito" => anywhere(NewIncognitoSession),
        "session.close" => anywhere(CloseSession),
        "pane.close" => anywhere(ClosePane),
        "pane.split_right" => anywhere(SplitRight),
        "pane.split_down" => anywhere(SplitDown),
        "pane.focus_left" => anywhere(SelectPaneLeft),
        "pane.focus_right" => anywhere(SelectPaneRight),
        "pane.focus_up" => anywhere(SelectPaneAbove),
        "pane.focus_down" => anywhere(SelectPaneBelow),
        "sidebar.toggle" => anywhere(ToggleSidebar),
        "sidebar.sessions" => anywhere(ShowSessions),
        "sidebar.jobs" => anywhere(ShowJobs),
        "sidebar.control" => anywhere(ShowControl),
        "sidebar.alias" => anywhere(ShowAlias),
        "terminal.clear" => in_terminal(ClearBuffer),
        "terminal.page_up" => in_terminal(ScrollPageUp),
        "terminal.page_down" => in_terminal(ScrollPageDown),
        "terminal.top" => in_terminal(ScrollToTop),
        "terminal.bottom" => in_terminal(ScrollToBottom),
        "view.zoom_in" => anywhere(ZoomIn),
        "view.zoom_out" => anywhere(ZoomOut),
        "view.zoom_reset" => anywhere(ResetZoom),
        "view.frame_stats" => anywhere(ToggleFrameStats),
        "view.system" => anywhere(UseSystemAppearance),
        "view.dark" => anywhere(UseDarkAppearance),
        "view.light" => anywhere(UseLightAppearance),
        "window.close" => anywhere(CloseWindow),
        "window.minimize" => anywhere(Minimize),
        "window.full_screen" => anywhere(ToggleFullScreen),
        "app.menu" => anywhere(OpenAppMenu),
        _ => None,
    }
}

/// Lists every shortcut of a keymap with the action it runs.
///
/// # Arguments
/// * `keymap` - The keymap.
///
/// # Returns
/// One entry per shortcut, in registry order.
fn planned(keymap: &Keymap) -> Vec<Planned> {
    keymap
        .bindings()
        .into_iter()
        .flat_map(|(id, shortcuts)| {
            shortcuts.into_iter().filter_map(move |shortcut| {
                command_action(id).map(|(action, context)| (shortcut, action, context))
            })
        })
        .collect()
}

/// Turns the keymap's shortcuts into key bindings.
///
/// # Arguments
/// * `keymap` - The keymap.
/// * `cx` - Application context, for the keyboard layout.
///
/// # Returns
/// The bindings that GPUI accepts.
fn command_bindings(keymap: &Keymap, cx: &App) -> Vec<KeyBinding> {
    planned(keymap)
        .into_iter()
        .filter_map(|(shortcut, action, context)| {
            let predicate = context
                .and_then(|context| KeyBindingContextPredicate::parse(context).ok())
                .map(Rc::new);
            KeyBinding::load(&shortcut.notation(), action, predicate, false, None, cx).ok()
        })
        .collect()
}

/// Gives the key that saves a form or runs a job from any of its fields.
///
/// # Arguments
/// * `platform` - The system.
///
/// # Returns
/// The key in GPUI's notation.
pub fn submit_key(platform: Platform) -> &'static str {
    match platform {
        Platform::MacOs => "cmd-enter",
        Platform::Windows => "ctrl-enter",
    }
}

/// Writes the shortcut that runs an action, as the user has it now.
///
/// # Arguments
/// * `cx` - Application context.
/// * `action` - The action.
///
/// # Returns
/// The label, or `None` when no shortcut runs it.
pub fn action_label(cx: &App, action: &dyn Action) -> Option<SharedString> {
    let platform = cx.platform();
    let command = commands(platform)
        .find(|command| command_action(command.id).is_some_and(|(own, _)| own.partial_eq(action)));
    if let Some(command) = command {
        return SettingsCenter::shortcut_label(cx, command.id);
    }
    terminal::editing_keys(platform)
        .into_iter()
        .find(|(_, own, _)| own.partial_eq(action))
        .and_then(|(keys, ..)| Shortcut::parse(keys).ok())
        .map(|shortcut| shortcut.label(platform).into())
}

/// Binds the fixed keys and the keymap's shortcuts again, then rebuilds the menus and redraws the labels.
///
/// # Arguments
/// * `cx` - Application context.
pub fn rebind(cx: &mut App) {
    let platform = cx.platform();
    let commands = command_bindings(SettingsCenter::keymap(cx), cx);
    let terminal = terminal::bindings(cx);
    cx.clear_key_bindings();
    cx.bind_keys(input::bindings(platform));
    cx.bind_keys(terminal);
    cx.bind_keys(commands);
    cx.bind_keys(actions::bindings(platform));
    cx.bind_keys(workspace::bindings(platform));
    cx.bind_keys(settings_window::bindings());
    rebuild_menus(cx);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use rustle_core::keymap::{Taken, fixed_or_reserved};

    use super::*;

    const SHIPPED: [(&str, &str, Option<&str>); 29] = [
        ("cmd-,", "rustle::OpenSettings", None),
        ("cmd-t", "rustle::NewSession", None),
        ("shift-cmd-n", "rustle::NewIncognitoSession", None),
        ("cmd-w", "rustle::ClosePane", None),
        ("cmd-d", "rustle::SplitRight", None),
        ("shift-cmd-d", "rustle::SplitDown", None),
        ("alt-cmd-left", "rustle::SelectPaneLeft", None),
        ("alt-cmd-right", "rustle::SelectPaneRight", None),
        ("alt-cmd-up", "rustle::SelectPaneAbove", None),
        ("alt-cmd-down", "rustle::SelectPaneBelow", None),
        ("cmd-\\", "rustle::ToggleSidebar", None),
        ("cmd-1", "rustle::ShowSessions", None),
        ("cmd-2", "rustle::ShowJobs", None),
        ("cmd-3", "rustle::ShowControl", None),
        ("cmd-4", "rustle::ShowAlias", None),
        ("cmd-k", "terminal::ClearBuffer", Some("Terminal")),
        ("shift-pageup", "terminal::ScrollPageUp", Some("Terminal")),
        (
            "shift-pagedown",
            "terminal::ScrollPageDown",
            Some("Terminal"),
        ),
        ("shift-home", "terminal::ScrollToTop", Some("Terminal")),
        ("cmd-home", "terminal::ScrollToTop", Some("Terminal")),
        ("shift-end", "terminal::ScrollToBottom", Some("Terminal")),
        ("cmd-end", "terminal::ScrollToBottom", Some("Terminal")),
        ("cmd-=", "terminal::ZoomIn", None),
        ("cmd-+", "terminal::ZoomIn", None),
        ("cmd--", "terminal::ZoomOut", None),
        ("cmd-0", "terminal::ResetZoom", None),
        ("alt-cmd-f", "terminal::ToggleFrameStats", None),
        ("shift-cmd-w", "rustle::CloseWindow", None),
        ("cmd-m", "rustle::Minimize", None),
    ];

    fn sorted(
        mut list: Vec<(String, String, Option<String>)>,
    ) -> Vec<(String, String, Option<String>)> {
        list.sort();
        list.dedup();
        list
    }

    #[test]
    fn every_command_runs_an_action() {
        for command in Platform::ALL.into_iter().flat_map(commands) {
            assert!(command_action(command.id).is_some(), "{}", command.id);
        }
        assert!(command_action("app.nothing").is_none());
    }

    #[test]
    fn the_default_keymap_binds_what_the_app_shipped_before() {
        let shipped: Vec<(String, String, Option<String>)> = SHIPPED
            .iter()
            .map(|(keys, action, context)| {
                (
                    Shortcut::parse(keys).unwrap().notation(),
                    action.to_string(),
                    context.map(str::to_string),
                )
            })
            .collect();
        let bound = planned(&Keymap::default())
            .into_iter()
            .map(|(shortcut, action, context)| {
                (
                    shortcut.notation(),
                    action.name().to_string(),
                    context.map(str::to_string),
                )
            })
            .collect();
        assert_eq!(sorted(bound), sorted(shipped));
    }
    #[test]
    fn windows_binds_every_command_of_its_table_without_the_windows_key() {
        let bound: Vec<(String, &str)> = planned(&Keymap::new(Platform::Windows))
            .into_iter()
            .map(|(shortcut, action, _)| (shortcut.notation(), action.name()))
            .collect();
        for (keys, action) in [
            ("ctrl-,", "rustle::OpenSettings"),
            ("ctrl-shift-t", "rustle::NewSession"),
            ("ctrl-shift-w", "rustle::ClosePane"),
            ("alt-left", "rustle::SelectPaneLeft"),
            ("ctrl-1", "rustle::ShowSessions"),
            ("ctrl-shift-home", "terminal::ScrollToTop"),
            ("ctrl--", "terminal::ZoomOut"),
            ("f11", "rustle::ToggleFullScreen"),
            ("ctrl-shift-space", "rustle::OpenAppMenu"),
        ] {
            assert!(bound.contains(&(keys.to_string(), action)), "{keys}");
        }
        assert!(bound.iter().all(|(keys, _)| !keys.contains("cmd")));
    }

    #[test]
    fn fixed_keys_belong_to_their_system() {
        for platform in Platform::ALL {
            let quits = actions::bindings(platform).len();
            assert_eq!(quits, usize::from(platform == Platform::MacOs));
            let submit = Shortcut::parse(submit_key(platform)).unwrap();
            assert_eq!(
                fixed_or_reserved(platform, &submit),
                Some(Taken::Fixed),
                "{platform:?}"
            );
            for (keys, action, context) in terminal::editing_keys(platform) {
                assert!(KeyBindingContextPredicate::parse(context).is_ok());
                if let Ok(shortcut) = Shortcut::parse(keys) {
                    assert_eq!(
                        fixed_or_reserved(platform, &shortcut),
                        Some(Taken::Fixed),
                        "{keys} for {}",
                        action.name()
                    );
                }
            }
        }
        let copies = |platform| {
            terminal::editing_keys(platform)
                .into_iter()
                .filter(|(_, action, _)| action.partial_eq(&input::Copy))
                .map(|(keys, _, context)| (keys, context))
                .collect::<Vec<_>>()
        };
        assert_eq!(copies(Platform::MacOs), [("cmd-c", TERMINAL)]);
        assert_eq!(
            copies(Platform::Windows),
            [
                ("ctrl-shift-c", TERMINAL),
                ("ctrl-insert", TERMINAL),
                ("ctrl-c", "Terminal && selection"),
            ]
        );
    }
}
