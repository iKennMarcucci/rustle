use gpui::App;
use rustle_core::format;
use rustle_shell::{ShellCatalog, ShellProfile};
use rustle_ui::icon::Icon;
use rustle_ui::overlay::{MenuAction, MenuEntry};
use rustle_ui::state::UiExt;

use crate::platform::{missing_shell, shells};
use crate::settings::SettingsCenter;

/// Finds the shells a session can run and the one the settings prefer.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// The shells installed now.
pub fn shell_catalog(cx: &App) -> ShellCatalog {
    let preferred = cx
        .try_global::<SettingsCenter>()
        .map(|center| center.settings().shell.default.clone())
        .unwrap_or_default();
    ShellCatalog::new(shells(), &preferred)
}

/// Tells whether new sessions of a shell get blocks and the command editor.
///
/// # Arguments
/// * `shell` - The shell.
/// * `cx` - Application context.
///
/// # Returns
/// False for a shell the settings keep as a plain terminal.
pub fn wants_blocks(shell: &ShellProfile, cx: &App) -> bool {
    !cx.try_global::<SettingsCenter>()
        .is_some_and(|center| center.settings().shell.classic.contains(&shell.id))
}

/// Lists a shell the user could install, greyed out, and where to get it.
///
/// # Arguments
/// * `catalog` - The shells found.
/// * `cx` - Application context.
///
/// # Returns
/// The menu entries; none when nothing is missing.
pub fn missing_entries(catalog: &ShellCatalog, cx: &App) -> Vec<MenuEntry> {
    let Some(missing) = missing_shell(catalog.shells()) else {
        return Vec::new();
    };
    let install = format::install(cx.language(), missing.name);
    vec![
        MenuEntry::Action(
            MenuAction::new(missing.name, |_, _| {})
                .icon(Icon::Terminal)
                .disabled(true),
        ),
        MenuEntry::Action(
            MenuAction::new(install, move |_, cx| cx.open_url(missing.url)).icon(Icon::Jump),
        ),
    ]
}
