use std::cell::Cell;
use std::time::Duration;

use gpui::{App, Global, Task};
use rustle_core::format;
use rustle_core::i18n::Text;
use rustle_shell::{ShellCatalog, ShellProfile};
use rustle_ui::icon::Icon;
use rustle_ui::overlay::{MenuAction, MenuEntry};
use rustle_ui::state::UiExt;

use crate::platform::{missing_shell, shells};
use crate::settings::SettingsCenter;

const PATIENCE: Duration = Duration::from_millis(50);
const COMMAND_PROMPT: &str = "cmd";

pub struct Shells {
    found: Option<Vec<ShellProfile>>,
    searching: Cell<bool>,
}

impl Global for Shells {}

impl Shells {
    /// Looks for the shells away from the main thread, because the search path may name a folder that does not answer.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The search.
    pub fn search(cx: &App) -> Task<Vec<ShellProfile>> {
        cx.background_executor().spawn(async { shells() })
    }

    /// Keeps what the first search finds.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `search` - The search, begun earlier.
    pub fn start(cx: &mut App, search: Task<Vec<ShellProfile>>) {
        cx.set_global(Self {
            found: None,
            searching: Cell::new(false),
        });
        Self::wait_for(cx, search);
    }

    /// Looks again for what was installed or removed, unless a search is still under way.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn refresh(cx: &mut App) {
        if !cx.global::<Self>().searching.get() {
            let search = Self::search(cx);
            Self::wait_for(cx, search);
        }
    }

    /// Tells whether a search has ended.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// False while no session can start yet.
    pub fn known(cx: &App) -> bool {
        cx.global::<Self>().found.is_some()
    }

    /// Waits for a search as long as nobody notices, and leaves a longer one to end on its own.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `search` - The search.
    fn wait_for(cx: &mut App, search: Task<Vec<ShellProfile>>) {
        match cx
            .foreground_executor()
            .block_with_timeout(PATIENCE, search)
        {
            Ok(found) => Self::keep(cx, found),
            Err(search) => {
                cx.global::<Self>().searching.set(true);
                cx.spawn(async move |cx| {
                    let found = search.await;
                    cx.update(|cx| Self::keep(cx, found));
                })
                .detach();
            }
        }
    }

    /// Keeps the shells found, telling the windows only when they changed.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `found` - The shells.
    fn keep(cx: &mut App, found: Vec<ShellProfile>) {
        let known = cx.global::<Self>();
        known.searching.set(false);
        if known.found.as_ref() != Some(&found) {
            cx.global_mut::<Self>().found = Some(found);
        }
    }
}

/// Gives the shells a session can run and the one the settings prefer.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// The shells the last search found, named in the display language; none before the first one ended.
pub fn shell_catalog(cx: &App) -> ShellCatalog {
    let preferred = &SettingsCenter::get(cx).shell.default;
    let mut found = cx.global::<Shells>().found.clone().unwrap_or_default();
    for shell in &mut found {
        shell.name = shell_name(shell, cx);
    }
    ShellCatalog::new(found, preferred)
}

/// Names a shell in the display language.
///
/// # Arguments
/// * `shell` - The shell.
/// * `cx` - Application context.
///
/// # Returns
/// Its name; only the one of cmd is translated.
pub fn shell_name(shell: &ShellProfile, cx: &App) -> String {
    if shell.id == COMMAND_PROMPT {
        cx.tr(Text::CommandPrompt).to_string()
    } else {
        shell.name.clone()
    }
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
/// The menu entries; none when nothing is missing or the shells are not known yet.
pub fn missing_entries(catalog: &ShellCatalog, cx: &App) -> Vec<MenuEntry> {
    let missing = missing_shell(catalog.shells()).filter(|_| Shells::known(cx));
    let Some(missing) = missing else {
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
