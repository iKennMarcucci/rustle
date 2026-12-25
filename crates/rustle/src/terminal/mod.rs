mod ahead;
mod blocks;
mod command;
mod completion;
mod early;
mod element;
mod folders;
mod generators;
mod glyphs;
mod input;
#[path = "../../../../vendor/gpui_platform_windows/src/key_record.rs"]
#[allow(dead_code, missing_docs, clippy::all)]
pub mod key_record;
mod keys;
mod macros;
mod metrics;
mod names;
mod open;
mod pane;
mod paths;
mod sample;
mod shell;
mod wake;

use std::rc::Rc;

use gpui::{Action, App, Global, KeyBinding, KeyBindingContextPredicate, SharedString, actions};
use rustle_core::metrics::terminal_font;
use rustle_core::platform::Platform;
use rustle_core::settings::{
    CursorSettings, CursorStyle, FONT_SIZE_MAX, FONT_SIZE_MIN, SettingChange, Settings,
};
use rustle_term::CursorShape;
use rustle_ui::input as text_input;
use rustle_ui::state::UiExt;

use crate::platform;
use crate::settings::SettingsCenter;

pub(crate) use blocks::{display_path, format_duration};
pub(crate) use pane::{LOCALE_VARIABLES, REMOVED_ENV, default_locale, palette};
pub use pane::{PaneEvent, PaneStatus, TerminalPane};
pub(crate) use sample::{FontSample, SampleSpan};

const FONT_STEP: f32 = 1.0;

actions!(
    terminal,
    [
        ClearBuffer,
        ScrollPageUp,
        ScrollPageDown,
        ScrollToTop,
        ScrollToBottom,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        ToggleFrameStats,
    ]
);

#[derive(Debug, Clone, PartialEq)]
pub struct TerminalSettings {
    pub family: SharedString,
    pub missing_family: Option<SharedString>,
    pub font_size: f32,
    pub line_height: f32,
    pub ligatures: bool,
    pub cursor: CursorSettings,
    pub compact_blocks: bool,
    pub cmd_exit_codes: bool,
    pub show_stats: bool,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self::from_settings(&Settings::default())
    }
}

impl Global for TerminalSettings {}

/// Tells which cursor a setting draws.
///
/// # Arguments
/// * `style` - The setting.
///
/// # Returns
/// The painted shape.
pub fn cursor_shape(style: CursorStyle) -> CursorShape {
    match style {
        CursorStyle::Block => CursorShape::Block,
        CursorStyle::Bar => CursorShape::Beam,
        CursorStyle::Underline => CursorShape::Underline,
    }
}

impl TerminalSettings {
    /// Takes the terminal's part of the settings, checking that the font family is installed.
    ///
    /// # Arguments
    /// * `settings` - The settings.
    ///
    /// # Returns
    /// The terminal settings; a missing family is swapped for the bundled one and kept as missing.
    fn from_settings(settings: &Settings) -> Self {
        let (family, missing_family) = usable_family(&settings.font.family);
        Self {
            family,
            missing_family,
            font_size: settings.font.size,
            line_height: settings.font.line_height,
            ligatures: settings.font.ligatures,
            cursor: settings.cursor,
            compact_blocks: settings.appearance.compact_blocks,
            cmd_exit_codes: settings.shell.cmd_exit_codes,
            show_stats: false,
        }
    }

    /// Reads the terminal settings.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The current settings, or the defaults before they are installed.
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    /// Changes the settings and lets every pane observe the change.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `change` - Edits the settings.
    fn update(cx: &mut App, change: impl FnOnce(&mut Self)) {
        let mut settings = Self::get(cx);
        change(&mut settings);
        cx.set_global(settings);
    }

    /// Uses a changed setting when it belongs to the terminal.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `change` - The setting and its new value.
    pub fn apply(cx: &mut App, change: &SettingChange) {
        let mut settings = Self::get(cx);
        match change {
            SettingChange::FontFamily(family) => {
                (settings.family, settings.missing_family) = usable_family(family);
            }
            SettingChange::FontSize(size) => settings.font_size = *size,
            SettingChange::LineHeight(height) => settings.line_height = *height,
            SettingChange::Ligatures(on) => settings.ligatures = *on,
            SettingChange::TerminalCursor(style) => settings.cursor.terminal = *style,
            SettingChange::EditorCursor(style) => settings.cursor.editor = *style,
            SettingChange::CursorBlink(on) => settings.cursor.blink = *on,
            SettingChange::CompactBlocks(on) => settings.compact_blocks = *on,
            SettingChange::CmdExitCodes(on) => settings.cmd_exit_codes = *on,
            _ => return,
        }
        if settings != Self::get(cx) {
            cx.set_global(settings);
        }
    }
}

/// Checks that a font family can be drawn, falling back to the bundled one.
///
/// # Arguments
/// * `family` - The family named in the settings.
///
/// # Returns
/// The family to draw with, and the missing family when it had to fall back.
fn usable_family(family: &str) -> (SharedString, Option<SharedString>) {
    if family == terminal_font::FAMILY || platform::family_installed(family) {
        (SharedString::from(family.to_string()), None)
    } else {
        (
            terminal_font::FAMILY.into(),
            Some(SharedString::from(family.to_string())),
        )
    }
}

/// Asks the settings for a font size one step away from the one in use.
///
/// # Arguments
/// * `cx` - Application context.
/// * `step` - Points to add, negative to shrink.
fn zoom(cx: &mut App, step: f32) {
    let size = (TerminalSettings::get(cx).font_size + step).clamp(FONT_SIZE_MIN, FONT_SIZE_MAX);
    SettingsCenter::change(cx, SettingChange::FontSize(size));
}

/// Installs terminal settings and global actions.
///
/// # Arguments
/// * `cx` - Application context.
/// * `settings` - The settings read at launch.
pub fn init(cx: &mut App, settings: &Settings) {
    cx.set_global(TerminalSettings::from_settings(settings));
    cx.background_executor()
        .spawn(async { shell::clear_run_files(&platform::app_dirs().state) })
        .detach();
    cx.on_action(|_: &ZoomIn, cx: &mut App| zoom(cx, FONT_STEP));
    cx.on_action(|_: &ZoomOut, cx: &mut App| zoom(cx, -FONT_STEP));
    cx.on_action(|_: &ResetZoom, cx: &mut App| {
        SettingsCenter::change(cx, SettingChange::FontSize(terminal_font::SIZE))
    });
    cx.on_action(|_: &ToggleFrameStats, cx: &mut App| {
        TerminalSettings::update(cx, |settings| settings.show_stats = !settings.show_stats)
    });
}

/// Lists the keys that edit text in the terminal, whatever the keymap says.
///
/// # Arguments
/// * `platform` - The system; on Windows a running program keeps Ctrl with letters unless something is selected.
///
/// # Returns
/// Each shortcut with its action and key context, first the one menus show for that action.
pub fn editing_keys(platform: Platform) -> Vec<(&'static str, Box<dyn Action>, &'static str)> {
    const ALWAYS: &str = "Terminal";
    const EDITING: &str = "Terminal && editor";
    const SELECTED: &str = "Terminal && selection";
    match platform {
        Platform::MacOs => vec![
            ("cmd-c", Box::new(text_input::Copy), ALWAYS),
            ("cmd-v", Box::new(text_input::Paste), ALWAYS),
            ("cmd-a", Box::new(text_input::SelectAll), ALWAYS),
            ("cmd-x", Box::new(text_input::Cut), ALWAYS),
            ("cmd-z", Box::new(text_input::Undo), ALWAYS),
            ("cmd-shift-z", Box::new(text_input::Redo), ALWAYS),
        ],
        Platform::Windows => vec![
            ("ctrl-shift-c", Box::new(text_input::Copy), ALWAYS),
            ("ctrl-insert", Box::new(text_input::Copy), ALWAYS),
            ("ctrl-c", Box::new(text_input::Copy), SELECTED),
            ("ctrl-shift-v", Box::new(text_input::Paste), ALWAYS),
            ("shift-insert", Box::new(text_input::Paste), ALWAYS),
            ("ctrl-v", Box::new(text_input::Paste), EDITING),
            ("ctrl-shift-a", Box::new(text_input::SelectAll), ALWAYS),
            ("ctrl-a", Box::new(text_input::SelectAll), EDITING),
            ("ctrl-x", Box::new(text_input::Cut), EDITING),
            ("ctrl-z", Box::new(text_input::Undo), EDITING),
            ("ctrl-y", Box::new(text_input::Redo), EDITING),
            ("ctrl-shift-z", Box::new(text_input::Redo), EDITING),
        ],
    }
}

/// Gives the terminal's fixed keys: copy, paste and the other editing keys.
///
/// # Arguments
/// * `cx` - Application context, for the system and its keyboard layout.
///
/// # Returns
/// The bindings, active while a terminal has focus.
pub fn bindings(cx: &App) -> Vec<KeyBinding> {
    editing_keys(cx.platform())
        .into_iter()
        .filter_map(|(keys, action, context)| {
            let context = KeyBindingContextPredicate::parse(context).ok().map(Rc::new);
            KeyBinding::load(keys, action, context, false, None, cx).ok()
        })
        .collect()
}
