use std::collections::BTreeMap;
use std::fmt;

use crate::i18n::Text;

const NAMED_KEYS: [&str; 16] = [
    "enter",
    "escape",
    "tab",
    "space",
    "backspace",
    "delete",
    "insert",
    "left",
    "right",
    "up",
    "down",
    "home",
    "end",
    "pageup",
    "pagedown",
    "menu",
];

const MAX_FUNCTION_KEY: u8 = 20;
const SHIFT_KEYS: [&str; 4] = ["pageup", "pagedown", "home", "end"];

pub const RESERVED: [&str; 7] = [
    "cmd-q",
    "cmd-h",
    "alt-cmd-h",
    "cmd-tab",
    "cmd-space",
    "ctrl-space",
    "cmd-`",
];

pub const FIXED: [&str; 33] = [
    "cmd-c",
    "cmd-v",
    "cmd-x",
    "cmd-a",
    "cmd-z",
    "shift-cmd-z",
    "cmd-left",
    "cmd-right",
    "cmd-up",
    "cmd-down",
    "shift-cmd-left",
    "shift-cmd-right",
    "alt-left",
    "alt-right",
    "alt-shift-left",
    "alt-shift-right",
    "alt-backspace",
    "cmd-backspace",
    "cmd-delete",
    "alt-delete",
    "alt-enter",
    "cmd-enter",
    "ctrl-cmd-space",
    "ctrl-a",
    "ctrl-c",
    "ctrl-d",
    "ctrl-e",
    "ctrl-k",
    "ctrl-l",
    "ctrl-r",
    "ctrl-s",
    "ctrl-u",
    "ctrl-w",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Modifier {
    Function,
    Control,
    Alt,
    Shift,
    Command,
}

impl Modifier {
    /// Names the modifier in GPUI's notation.
    ///
    /// # Returns
    /// The modifier's name in GPUI's notation.
    fn name(self) -> &'static str {
        match self {
            Modifier::Function => "fn",
            Modifier::Control => "ctrl",
            Modifier::Alt => "alt",
            Modifier::Shift => "shift",
            Modifier::Command => "cmd",
        }
    }

    /// Gives the modifier's macOS symbol.
    ///
    /// # Returns
    /// The modifier's macOS symbol.
    fn symbol(self) -> &'static str {
        match self {
            Modifier::Function => "fn",
            Modifier::Control => "⌃",
            Modifier::Alt => "⌥",
            Modifier::Shift => "⇧",
            Modifier::Command => "⌘",
        }
    }

    /// Reads a modifier name.
    ///
    /// # Arguments
    /// * `name` - A modifier name, aliases included.
    ///
    /// # Returns
    /// The modifier, or `None` when the name is not one.
    fn parse(name: &str) -> Option<Self> {
        match name {
            "fn" => Some(Modifier::Function),
            "ctrl" | "control" => Some(Modifier::Control),
            "alt" | "option" | "opt" => Some(Modifier::Alt),
            "shift" => Some(Modifier::Shift),
            "cmd" | "command" | "super" | "platform" => Some(Modifier::Command),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Shortcut {
    modifiers: Vec<Modifier>,
    key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortcutError {
    Empty,
    UnknownModifier(String),
    UnknownKey(String),
    NeedsModifier,
}

impl Shortcut {
    /// Reads a shortcut written in GPUI's notation, such as `cmd-shift-d`.
    ///
    /// # Arguments
    /// * `text` - The shortcut; modifier order and letter case do not matter.
    ///
    /// # Returns
    /// The normalised shortcut.
    ///
    /// # Errors
    /// Returns why the text is not a usable shortcut.
    pub fn parse(text: &str) -> Result<Self, ShortcutError> {
        let text = text.trim().to_lowercase();
        if text.is_empty() {
            return Err(ShortcutError::Empty);
        }
        let (prefix, key) = split_key(&text);
        let mut modifiers = Vec::new();
        for name in prefix.split('-').filter(|name| !name.is_empty()) {
            let modifier =
                Modifier::parse(name).ok_or_else(|| ShortcutError::UnknownModifier(name.into()))?;
            if !modifiers.contains(&modifier) {
                modifiers.push(modifier);
            }
        }
        modifiers.sort();
        let key = normalise_key(key)?;
        let shortcut = Self { modifiers, key };
        if !shortcut.has_command_modifier()
            && !shortcut.is_function_key()
            && !shortcut.is_shifted_scroll_key()
        {
            return Err(ShortcutError::NeedsModifier);
        }
        Ok(shortcut)
    }

    /// Writes the shortcut in GPUI's notation with modifiers in a fixed order.
    ///
    /// # Returns
    /// Text such as `shift-cmd-d`.
    pub fn notation(&self) -> String {
        let mut parts: Vec<&str> = self
            .modifiers
            .iter()
            .map(|modifier| modifier.name())
            .collect();
        parts.push(&self.key);
        parts.join("-")
    }

    /// Writes the shortcut the way macOS menus show it.
    ///
    /// # Returns
    /// Text such as `⇧⌘D`.
    pub fn symbols(&self) -> String {
        let mut text: String = self
            .modifiers
            .iter()
            .map(|modifier| modifier.symbol())
            .collect();
        text.push_str(&key_symbol(&self.key));
        text
    }

    /// Tells whether ⌘, ⌃ or ⌥ is held.
    ///
    /// # Returns
    /// True when ⌘, ⌃ or ⌥ is held.
    fn has_command_modifier(&self) -> bool {
        self.modifiers.iter().any(|modifier| {
            matches!(
                modifier,
                Modifier::Command | Modifier::Control | Modifier::Alt
            )
        })
    }

    /// Tells whether the shortcut is ⇧ with a scrolling key.
    ///
    /// # Returns
    /// True for ⇧ with Page Up, Page Down, Home or End, which terminals use to scroll.
    fn is_shifted_scroll_key(&self) -> bool {
        self.modifiers == [Modifier::Shift] && SHIFT_KEYS.contains(&self.key.as_str())
    }

    /// Tells whether the key is a function key.
    ///
    /// # Returns
    /// True for F1 to F20.
    fn is_function_key(&self) -> bool {
        function_number(&self.key).is_some()
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.notation())
    }
}

/// Splits a lower-case shortcut into its modifier part and its key, where the key may be `-`.
///
/// # Arguments
/// * `text` - The shortcut text.
///
/// # Returns
/// The modifier text and the key text.
fn split_key(text: &str) -> (&str, &str) {
    if text == "-" {
        return ("", "-");
    }
    if let Some(prefix) = text.strip_suffix("--") {
        return (prefix, "-");
    }
    match text.rsplit_once('-') {
        Some((prefix, key)) => (prefix, key),
        None => ("", text),
    }
}

/// Checks a key name and maps its aliases.
///
/// # Arguments
/// * `key` - A lower-case key name or a single printable character.
///
/// # Returns
/// The key as GPUI names it.
///
/// # Errors
/// Returns `Empty` or `UnknownKey` when it names no key.
fn normalise_key(key: &str) -> Result<String, ShortcutError> {
    let key = match key {
        "" => return Err(ShortcutError::Empty),
        "return" => "enter",
        "esc" => "escape",
        "page_up" => "pageup",
        "page_down" => "pagedown",
        other => other,
    };
    let mut chars = key.chars();
    let single = matches!((chars.next(), chars.next()), (Some(character), None) if !character.is_whitespace() && !character.is_control());
    if single || NAMED_KEYS.contains(&key) || function_number(key).is_some() {
        Ok(key.to_string())
    } else if Modifier::parse(key).is_some() {
        Err(ShortcutError::Empty)
    } else {
        Err(ShortcutError::UnknownKey(key.to_string()))
    }
}

/// Reads the number of a function key.
///
/// # Arguments
/// * `key` - A key name.
///
/// # Returns
/// The number of a function key from F1 to F20, or `None`.
fn function_number(key: &str) -> Option<u8> {
    let number: u8 = key.strip_prefix('f')?.parse().ok()?;
    (1..=MAX_FUNCTION_KEY).contains(&number).then_some(number)
}

/// Gives the symbol macOS menus show for a key.
///
/// # Arguments
/// * `key` - A normalised key name.
///
/// # Returns
/// The symbol macOS menus show for the key.
fn key_symbol(key: &str) -> String {
    let symbol = match key {
        "enter" => "↩",
        "escape" => "⎋",
        "tab" => "⇥",
        "space" => "Space",
        "backspace" => "⌫",
        "delete" => "⌦",
        "left" => "←",
        "right" => "→",
        "up" => "↑",
        "down" => "↓",
        "home" => "↖",
        "end" => "↘",
        "pageup" => "⇞",
        "pagedown" => "⇟",
        other => return other.to_uppercase(),
    };
    symbol.to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    pub id: &'static str,
    pub label: Text,
    pub category: Text,
    pub defaults: &'static [&'static str],
}

impl Command {
    /// Parses the command's default shortcuts.
    ///
    /// # Returns
    /// The defaults that parse; all of them do, as a test checks.
    pub fn default_shortcuts(&self) -> Vec<Shortcut> {
        self.defaults
            .iter()
            .filter_map(|text| Shortcut::parse(text).ok())
            .collect()
    }
}

/// Builds a registry entry.
///
/// # Arguments
/// * `id` - The command id.
/// * `label` - The command's name.
/// * `category` - The group it is listed under.
/// * `defaults` - Its default shortcuts in normalised notation.
///
/// # Returns
/// The command.
const fn command(
    id: &'static str,
    label: Text,
    category: Text,
    defaults: &'static [&'static str],
) -> Command {
    Command {
        id,
        label,
        category,
        defaults,
    }
}

pub const COMMANDS: [Command; 31] = [
    command(
        "app.settings",
        Text::Settings,
        Text::CategoryApp,
        &["cmd-,"],
    ),
    command(
        "app.gallery",
        Text::ComponentGallery,
        Text::CategoryApp,
        &[],
    ),
    command(
        "session.new",
        Text::NewSession,
        Text::CategorySessions,
        &["cmd-t"],
    ),
    command(
        "session.new_incognito",
        Text::NewIncognitoSession,
        Text::CategorySessions,
        &["shift-cmd-n"],
    ),
    command(
        "session.close",
        Text::CloseSession,
        Text::CategorySessions,
        &[],
    ),
    command(
        "pane.close",
        Text::ClosePane,
        Text::CategoryPanes,
        &["cmd-w"],
    ),
    command(
        "pane.split_right",
        Text::SplitRight,
        Text::CategoryPanes,
        &["cmd-d"],
    ),
    command(
        "pane.split_down",
        Text::SplitDown,
        Text::CategoryPanes,
        &["shift-cmd-d"],
    ),
    command(
        "pane.focus_left",
        Text::SelectPaneLeft,
        Text::CategoryPanes,
        &["alt-cmd-left"],
    ),
    command(
        "pane.focus_right",
        Text::SelectPaneRight,
        Text::CategoryPanes,
        &["alt-cmd-right"],
    ),
    command(
        "pane.focus_up",
        Text::SelectPaneAbove,
        Text::CategoryPanes,
        &["alt-cmd-up"],
    ),
    command(
        "pane.focus_down",
        Text::SelectPaneBelow,
        Text::CategoryPanes,
        &["alt-cmd-down"],
    ),
    command(
        "sidebar.toggle",
        Text::ToggleSidebar,
        Text::CategorySidebar,
        &["cmd-\\"],
    ),
    command(
        "sidebar.sessions",
        Text::ShowSessionsTab,
        Text::CategorySidebar,
        &["cmd-1"],
    ),
    command(
        "sidebar.jobs",
        Text::ShowJobsTab,
        Text::CategorySidebar,
        &["cmd-2"],
    ),
    command(
        "sidebar.control",
        Text::ShowControlTab,
        Text::CategorySidebar,
        &["cmd-3"],
    ),
    command(
        "sidebar.alias",
        Text::ShowAliasTab,
        Text::CategorySidebar,
        &["cmd-4"],
    ),
    command(
        "terminal.clear",
        Text::ClearBuffer,
        Text::CategoryTerminal,
        &["cmd-k"],
    ),
    command(
        "terminal.page_up",
        Text::ScrollPageUp,
        Text::CategoryTerminal,
        &["shift-pageup"],
    ),
    command(
        "terminal.page_down",
        Text::ScrollPageDown,
        Text::CategoryTerminal,
        &["shift-pagedown"],
    ),
    command(
        "terminal.top",
        Text::ScrollToTop,
        Text::CategoryTerminal,
        &["shift-home", "cmd-home"],
    ),
    command(
        "terminal.bottom",
        Text::ScrollToBottom,
        Text::CategoryTerminal,
        &["shift-end", "cmd-end"],
    ),
    command(
        "view.zoom_in",
        Text::ZoomIn,
        Text::CategoryView,
        &["cmd-=", "cmd-+"],
    ),
    command(
        "view.zoom_out",
        Text::ZoomOut,
        Text::CategoryView,
        &["cmd--"],
    ),
    command(
        "view.zoom_reset",
        Text::ActualSize,
        Text::CategoryView,
        &["cmd-0"],
    ),
    command(
        "view.frame_stats",
        Text::FrameStats,
        Text::CategoryView,
        &["alt-cmd-f"],
    ),
    command(
        "view.system",
        Text::AppearanceSystem,
        Text::CategoryView,
        &[],
    ),
    command("view.dark", Text::AppearanceDark, Text::CategoryView, &[]),
    command("view.light", Text::AppearanceLight, Text::CategoryView, &[]),
    command(
        "window.close",
        Text::CloseWindow,
        Text::CategoryWindow,
        &["shift-cmd-w"],
    ),
    command(
        "window.minimize",
        Text::Minimize,
        Text::CategoryWindow,
        &["cmd-m"],
    ),
];

/// Finds a command by id.
///
/// # Arguments
/// * `id` - The command id such as `session.new`.
///
/// # Returns
/// The command, or `None` when no command has that id.
pub fn find_command(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|command| command.id == id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taken {
    Command(&'static str),
    Fixed,
    Reserved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub shortcut: Shortcut,
    pub commands: Vec<&'static str>,
    pub taken: Option<Taken>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeymapProblem {
    UnknownCommand(String),
    BadShortcut {
        command: String,
        text: String,
        error: ShortcutError,
    },
    Taken {
        command: &'static str,
        shortcut: Shortcut,
        taken: Taken,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Keymap {
    overrides: BTreeMap<&'static str, Vec<Shortcut>>,
}

impl Keymap {
    /// Builds a keymap from the entries of a keymap file, skipping what is unusable.
    ///
    /// # Arguments
    /// * `entries` - Command ids with their shortcut texts; `""` alone means none, all unusable keeps the defaults.
    ///
    /// # Returns
    /// The keymap and one problem per skipped entry or shortcut.
    pub fn from_entries(entries: &[(String, Vec<String>)]) -> (Self, Vec<KeymapProblem>) {
        let mut keymap = Self::default();
        let mut problems = Vec::new();
        for (id, texts) in entries {
            let Some(command) = find_command(id) else {
                problems.push(KeymapProblem::UnknownCommand(id.clone()));
                continue;
            };
            let mut shortcuts = Vec::new();
            let written = texts.iter().filter(|text| !text.trim().is_empty()).count();
            for text in texts.iter().filter(|text| !text.trim().is_empty()) {
                match Shortcut::parse(text) {
                    Ok(shortcut) => match fixed_or_reserved(&shortcut) {
                        Some(taken) => problems.push(KeymapProblem::Taken {
                            command: command.id,
                            shortcut,
                            taken,
                        }),
                        None if !shortcuts.contains(&shortcut) => shortcuts.push(shortcut),
                        None => {}
                    },
                    Err(error) => problems.push(KeymapProblem::BadShortcut {
                        command: id.clone(),
                        text: text.clone(),
                        error,
                    }),
                }
            }
            if written == 0 || !shortcuts.is_empty() {
                keymap.set(command.id, shortcuts);
            }
        }
        (keymap, problems)
    }

    /// Lists the overrides as a keymap file writes them.
    ///
    /// # Returns
    /// Command ids with their shortcut texts, in id order; an empty list means none.
    pub fn entries(&self) -> Vec<(&'static str, Vec<String>)> {
        self.overrides
            .iter()
            .map(|(id, shortcuts)| (*id, shortcuts.iter().map(Shortcut::notation).collect()))
            .collect()
    }

    /// Gives the shortcuts a command answers to now.
    ///
    /// # Arguments
    /// * `id` - The command id.
    ///
    /// # Returns
    /// The override when there is one, else the defaults; empty for an unknown id.
    pub fn shortcuts_of(&self, id: &str) -> Vec<Shortcut> {
        if let Some(shortcuts) = self.overrides.get(id) {
            return shortcuts.clone();
        }
        find_command(id)
            .map(Command::default_shortcuts)
            .unwrap_or_default()
    }

    /// Writes the shortcut to show beside a command.
    ///
    /// # Arguments
    /// * `id` - The command id.
    ///
    /// # Returns
    /// The command's first shortcut as menus show it, or `None` when it has none.
    pub fn label(&self, id: &str) -> Option<String> {
        self.shortcuts_of(id).first().map(Shortcut::symbols)
    }

    /// Tells whether a command still uses its default shortcuts.
    ///
    /// # Arguments
    /// * `id` - The command id.
    ///
    /// # Returns
    /// True when the command has no override.
    pub fn is_default(&self, id: &str) -> bool {
        !self.overrides.contains_key(id)
    }

    /// Gives a command its shortcuts, dropping the override when they equal the defaults.
    ///
    /// # Arguments
    /// * `id` - A command id from `COMMANDS`; others are ignored.
    /// * `shortcuts` - The new shortcuts, possibly none.
    pub fn set(&mut self, id: &str, shortcuts: Vec<Shortcut>) {
        let Some(command) = find_command(id) else {
            return;
        };
        if shortcuts == command.default_shortcuts() {
            self.overrides.remove(command.id);
        } else {
            self.overrides.insert(command.id, shortcuts);
        }
    }

    /// Adds a shortcut to a command, taking it from any other command that had it.
    ///
    /// # Arguments
    /// * `id` - The command id.
    /// * `shortcut` - The shortcut to add.
    ///
    /// # Returns
    /// The commands that lost the shortcut.
    ///
    /// # Errors
    /// Returns the owner when the shortcut is fixed or reserved by macOS; nothing changes.
    pub fn assign(&mut self, id: &str, shortcut: Shortcut) -> Result<Vec<&'static str>, Taken> {
        if let Some(taken) = fixed_or_reserved(&shortcut) {
            return Err(taken);
        }
        let mut losers = Vec::new();
        for command in COMMANDS.iter().filter(|command| command.id != id) {
            let mut shortcuts = self.shortcuts_of(command.id);
            if shortcuts.contains(&shortcut) {
                shortcuts.retain(|other| other != &shortcut);
                self.set(command.id, shortcuts);
                losers.push(command.id);
            }
        }
        let mut shortcuts = self.shortcuts_of(id);
        if !shortcuts.contains(&shortcut) {
            shortcuts.push(shortcut);
        }
        self.set(id, shortcuts);
        Ok(losers)
    }

    /// Finds what already answers to a shortcut, apart from one command.
    ///
    /// # Arguments
    /// * `shortcut` - The shortcut being recorded.
    /// * `except` - The command it is recorded for.
    ///
    /// # Returns
    /// The owner, or `None` when the shortcut is free.
    pub fn owner(&self, shortcut: &Shortcut, except: &str) -> Option<Taken> {
        fixed_or_reserved(shortcut).or_else(|| {
            COMMANDS
                .iter()
                .filter(|command| command.id != except)
                .find(|command| self.shortcuts_of(command.id).contains(shortcut))
                .map(|command| Taken::Command(command.id))
        })
    }

    /// Lists the shortcuts given to more than one command.
    ///
    /// # Returns
    /// One conflict per shared shortcut, in shortcut order.
    pub fn conflicts(&self) -> Vec<Conflict> {
        let mut by_shortcut: BTreeMap<Shortcut, Vec<&'static str>> = BTreeMap::new();
        for command in &COMMANDS {
            for shortcut in self.shortcuts_of(command.id) {
                by_shortcut.entry(shortcut).or_default().push(command.id);
            }
        }
        by_shortcut
            .into_iter()
            .filter_map(|(shortcut, commands)| {
                let taken = fixed_or_reserved(&shortcut);
                (commands.len() > 1 || taken.is_some()).then_some(Conflict {
                    shortcut,
                    commands,
                    taken,
                })
            })
            .collect()
    }

    /// Lists every command with the shortcuts to bind for it.
    ///
    /// # Returns
    /// Command ids and their current shortcuts, in registry order.
    pub fn bindings(&self) -> Vec<(&'static str, Vec<Shortcut>)> {
        COMMANDS
            .iter()
            .map(|command| (command.id, self.shortcuts_of(command.id)))
            .collect()
    }
}

/// Tells whether a shortcut belongs to text editing, the terminal or macOS.
///
/// # Arguments
/// * `shortcut` - The shortcut.
///
/// # Returns
/// `Fixed` or `Reserved`, or `None` when commands may use it.
pub fn fixed_or_reserved(shortcut: &Shortcut) -> Option<Taken> {
    let matches = |list: &[&str]| {
        list.iter()
            .any(|text| Shortcut::parse(text).is_ok_and(|other| &other == shortcut))
    };
    if matches(&RESERVED) {
        Some(Taken::Reserved)
    } else if matches(&FIXED) {
        Some(Taken::Fixed)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Shortcut {
        Shortcut::parse(text).unwrap()
    }

    #[test]
    fn shortcuts_are_normalised_whatever_the_order_and_case() {
        assert_eq!(parse("cmd-shift-d").notation(), "shift-cmd-d");
        assert_eq!(parse("Shift-Cmd-D"), parse("cmd-shift-d"));
        assert_eq!(parse("cmd-alt-left").notation(), "alt-cmd-left");
        assert_eq!(parse("command-option-left"), parse("alt-cmd-left"));
        assert_eq!(parse("cmd-cmd-k").notation(), "cmd-k");
        assert_eq!(parse("ctrl-return").notation(), "ctrl-enter");
        assert_eq!(parse("cmd-page_up").notation(), "cmd-pageup");
        assert_eq!(parse(" cmd-t ").notation(), "cmd-t");
    }

    #[test]
    fn minus_and_plus_keys_survive_the_round_trip() {
        assert_eq!(parse("cmd--").notation(), "cmd--");
        assert_eq!(parse("shift-cmd--").notation(), "shift-cmd--");
        assert_eq!(parse("cmd-+").notation(), "cmd-+");
        assert_eq!(parse("cmd-\\").notation(), "cmd-\\");
        assert_eq!(parse("cmd-,").notation(), "cmd-,");
        for command in &COMMANDS {
            for text in command.defaults {
                let shortcut = parse(text);
                assert_eq!(Shortcut::parse(&shortcut.notation()), Ok(shortcut.clone()));
                assert_eq!(
                    &shortcut.notation(),
                    text,
                    "{} is not written normalised",
                    command.id
                );
            }
        }
    }

    #[test]
    fn a_shortcut_needs_a_command_modifier_or_a_function_key() {
        assert_eq!(Shortcut::parse("a"), Err(ShortcutError::NeedsModifier));
        assert_eq!(
            Shortcut::parse("shift-a"),
            Err(ShortcutError::NeedsModifier)
        );
        assert_eq!(Shortcut::parse("enter"), Err(ShortcutError::NeedsModifier));
        assert_eq!(parse("f5").notation(), "f5");
        assert_eq!(parse("shift-f12").notation(), "shift-f12");
        assert_eq!(
            Shortcut::parse("f21"),
            Err(ShortcutError::UnknownKey("f21".into()))
        );
        assert_eq!(parse("ctrl-a").notation(), "ctrl-a");
        assert_eq!(parse("alt-x").notation(), "alt-x");
        assert_eq!(parse("shift-pageup").notation(), "shift-pageup");
        assert_eq!(
            Shortcut::parse("shift-left"),
            Err(ShortcutError::NeedsModifier)
        );
        assert_eq!(Shortcut::parse("pageup"), Err(ShortcutError::NeedsModifier));
    }

    #[test]
    fn unusable_texts_say_why() {
        assert_eq!(Shortcut::parse(""), Err(ShortcutError::Empty));
        assert_eq!(Shortcut::parse("cmd-"), Err(ShortcutError::Empty));
        assert_eq!(Shortcut::parse("cmd-shift"), Err(ShortcutError::Empty));
        assert_eq!(
            Shortcut::parse("hyper-k"),
            Err(ShortcutError::UnknownModifier("hyper".into()))
        );
        assert_eq!(
            Shortcut::parse("cmd-banana"),
            Err(ShortcutError::UnknownKey("banana".into()))
        );
    }

    #[test]
    fn symbols_follow_the_macos_menu_order() {
        assert_eq!(parse("cmd-shift-d").symbols(), "⇧⌘D");
        assert_eq!(parse("alt-cmd-left").symbols(), "⌥⌘←");
        assert_eq!(parse("ctrl-alt-shift-cmd-k").symbols(), "⌃⌥⇧⌘K");
        assert_eq!(parse("cmd-\\").symbols(), "⌘\\");
        assert_eq!(parse("shift-pageup").symbols(), "⇧⇞");
        assert_eq!(parse("f5").symbols(), "F5");
    }

    #[test]
    fn default_keymap_equals_the_bindings_shipped_before_settings() {
        let shipped = [
            ("cmd-w", "pane.close"),
            ("cmd-d", "pane.split_right"),
            ("cmd-shift-d", "pane.split_down"),
            ("alt-cmd-left", "pane.focus_left"),
            ("alt-cmd-right", "pane.focus_right"),
            ("alt-cmd-up", "pane.focus_up"),
            ("alt-cmd-down", "pane.focus_down"),
            ("cmd-shift-w", "window.close"),
            ("cmd-m", "window.minimize"),
            ("cmd-\\", "sidebar.toggle"),
            ("cmd-1", "sidebar.sessions"),
            ("cmd-2", "sidebar.jobs"),
            ("cmd-3", "sidebar.control"),
            ("cmd-4", "sidebar.alias"),
            ("cmd-t", "session.new"),
            ("cmd-shift-n", "session.new_incognito"),
            ("cmd-k", "terminal.clear"),
            ("shift-pageup", "terminal.page_up"),
            ("shift-pagedown", "terminal.page_down"),
            ("shift-home", "terminal.top"),
            ("shift-end", "terminal.bottom"),
            ("cmd-home", "terminal.top"),
            ("cmd-end", "terminal.bottom"),
            ("cmd-=", "view.zoom_in"),
            ("cmd-+", "view.zoom_in"),
            ("cmd--", "view.zoom_out"),
            ("cmd-0", "view.zoom_reset"),
            ("alt-cmd-f", "view.frame_stats"),
        ];
        let keymap = Keymap::default();
        let mut expected: Vec<(String, &str)> = shipped
            .iter()
            .map(|(text, id)| (parse(text).notation(), *id))
            .collect();
        expected.push(("cmd-,".into(), "app.settings"));
        expected.sort();
        let mut bound: Vec<(String, &str)> = keymap
            .bindings()
            .into_iter()
            .flat_map(|(id, shortcuts)| {
                shortcuts
                    .into_iter()
                    .map(move |shortcut| (shortcut.notation(), id))
            })
            .collect();
        bound.sort();
        assert_eq!(bound, expected);
        assert!(keymap.conflicts().is_empty());
        assert!(keymap.entries().is_empty());
    }

    #[test]
    fn command_ids_are_unique_and_found() {
        let mut ids: Vec<&str> = COMMANDS.iter().map(|command| command.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), COMMANDS.len());
        assert_eq!(
            find_command("session.new").map(|command| command.label),
            Some(Text::NewSession)
        );
        assert!(find_command("session.old").is_none());
        for command in &COMMANDS {
            assert_eq!(
                command.default_shortcuts().len(),
                command.defaults.len(),
                "{}",
                command.id
            );
        }
    }

    #[test]
    fn fixed_and_reserved_lists_parse_and_are_not_defaults() {
        for text in FIXED.iter().chain(RESERVED.iter()) {
            assert_eq!(&parse(text).notation(), text);
        }
        for command in &COMMANDS {
            for shortcut in command.default_shortcuts() {
                assert_eq!(fixed_or_reserved(&shortcut), None, "{}", command.id);
            }
        }
        assert_eq!(fixed_or_reserved(&parse("cmd-q")), Some(Taken::Reserved));
        assert_eq!(fixed_or_reserved(&parse("cmd-c")), Some(Taken::Fixed));
        assert_eq!(fixed_or_reserved(&parse("ctrl-c")), Some(Taken::Fixed));
    }

    #[test]
    fn labels_follow_the_users_keymap() {
        let mut keymap = Keymap::default();
        assert_eq!(keymap.label("session.new").as_deref(), Some("⌘T"));
        assert_eq!(keymap.label("view.zoom_in").as_deref(), Some("⌘="));
        assert_eq!(keymap.label("session.close"), None);
        assert_eq!(keymap.label("nope"), None);
        keymap.set("session.new", vec![parse("shift-cmd-y"), parse("cmd-t")]);
        assert_eq!(keymap.label("session.new").as_deref(), Some("⇧⌘Y"));
        keymap.set("session.new", Vec::new());
        assert_eq!(keymap.label("session.new"), None);
    }

    #[test]
    fn overrides_replace_defaults_and_vanish_when_equal_to_them() {
        let mut keymap = Keymap::default();
        keymap.set("session.new", vec![parse("cmd-y")]);
        assert_eq!(keymap.shortcuts_of("session.new"), vec![parse("cmd-y")]);
        assert!(!keymap.is_default("session.new"));
        assert_eq!(
            keymap.entries(),
            vec![("session.new", vec!["cmd-y".to_string()])]
        );
        keymap.set("session.new", vec![parse("cmd-t")]);
        assert!(keymap.is_default("session.new"));
        keymap.set("pane.close", Vec::new());
        assert!(keymap.shortcuts_of("pane.close").is_empty());
        assert_eq!(keymap.entries(), vec![("pane.close", Vec::new())]);
        keymap.set("no.such", vec![parse("cmd-y")]);
        assert_eq!(keymap.entries().len(), 1);
        assert!(keymap.shortcuts_of("no.such").is_empty());
    }

    #[test]
    fn assigning_a_taken_shortcut_moves_it_and_reports_the_loser() {
        let mut keymap = Keymap::default();
        assert_eq!(
            keymap.owner(&parse("cmd-d"), "session.new"),
            Some(Taken::Command("pane.split_right"))
        );
        assert_eq!(keymap.owner(&parse("cmd-d"), "pane.split_right"), None);
        assert_eq!(
            keymap.assign("session.new", parse("cmd-d")),
            Ok(vec!["pane.split_right"])
        );
        assert_eq!(
            keymap.shortcuts_of("session.new"),
            vec![parse("cmd-t"), parse("cmd-d")]
        );
        assert!(keymap.shortcuts_of("pane.split_right").is_empty());
        assert!(keymap.conflicts().is_empty());
        assert_eq!(keymap.assign("session.new", parse("cmd-d")), Ok(Vec::new()));
        assert_eq!(
            keymap.assign("session.new", parse("cmd-q")),
            Err(Taken::Reserved)
        );
        assert_eq!(
            keymap.assign("session.new", parse("cmd-v")),
            Err(Taken::Fixed)
        );
        assert_eq!(keymap.shortcuts_of("session.new").len(), 2);
    }

    #[test]
    fn conflicts_list_shared_fixed_and_reserved_shortcuts() {
        let mut keymap = Keymap::default();
        keymap.set("session.new", vec![parse("cmd-d")]);
        keymap.set("session.close", vec![parse("cmd-q")]);
        let conflicts = keymap.conflicts();
        assert_eq!(conflicts.len(), 2);
        let shared = conflicts
            .iter()
            .find(|conflict| conflict.shortcut == parse("cmd-d"));
        assert_eq!(
            shared.map(|conflict| conflict.commands.clone()),
            Some(vec!["session.new", "pane.split_right"])
        );
        let reserved = conflicts
            .iter()
            .find(|conflict| conflict.shortcut == parse("cmd-q"));
        assert_eq!(
            reserved.and_then(|conflict| conflict.taken.clone()),
            Some(Taken::Reserved)
        );
    }

    #[test]
    fn file_entries_skip_what_cannot_be_used() {
        let entries = vec![
            (
                "session.new".to_string(),
                vec!["cmd-y".to_string(), "CMD-Y".to_string()],
            ),
            ("pane.close".to_string(), vec!["".to_string()]),
            ("no.such".to_string(), vec!["cmd-j".to_string()]),
            (
                "pane.split_right".to_string(),
                vec!["cmd-banana".to_string(), "cmd-e".to_string()],
            ),
            ("sidebar.toggle".to_string(), vec!["cmd-c".to_string()]),
        ];
        let (keymap, problems) = Keymap::from_entries(&entries);
        assert_eq!(keymap.shortcuts_of("session.new"), vec![parse("cmd-y")]);
        assert!(keymap.shortcuts_of("pane.close").is_empty());
        assert_eq!(
            keymap.shortcuts_of("pane.split_right"),
            vec![parse("cmd-e")]
        );
        assert_eq!(keymap.shortcuts_of("sidebar.toggle"), vec![parse("cmd-\\")]);
        assert_eq!(
            problems,
            vec![
                KeymapProblem::UnknownCommand("no.such".into()),
                KeymapProblem::BadShortcut {
                    command: "pane.split_right".into(),
                    text: "cmd-banana".into(),
                    error: ShortcutError::UnknownKey("banana".into()),
                },
                KeymapProblem::Taken {
                    command: "sidebar.toggle",
                    shortcut: parse("cmd-c"),
                    taken: Taken::Fixed,
                },
            ]
        );
    }
}
