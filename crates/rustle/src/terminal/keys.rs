use gpui::{KeyDownEvent, Keystroke};
use rustle_core::platform::Platform;
use rustle_editor::{Buffer, Motion};
use rustle_shell::ShellKind;
use rustle_term::{Key, Modifiers, NamedKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKey {
    Enter,
    Newline,
    Delete(Motion),
    Move(Motion, bool),
    Up(bool),
    Down(bool),
    Clear,
    Interrupt,
    EndOfInput,
    ClearScreen,
    Collapse,
    Search(bool),
    Page(bool),
    Complete,
    Ignore,
}

/// Converts GPUI modifiers to terminal modifiers.
///
/// # Arguments
/// * `modifiers` - The GPUI modifier state.
///
/// # Returns
/// Shift, Option, Control and Command flags.
pub fn modifiers(modifiers: &gpui::Modifiers) -> Modifiers {
    Modifiers {
        shift: modifiers.shift,
        alt: modifiers.alt,
        control: modifiers.control,
        command: modifiers.platform,
    }
}

/// Names the key context of a terminal, so shortcuts can depend on what it shows.
///
/// # Arguments
/// * `editing` - Whether the command editor takes the keys.
/// * `copyable` - Whether something is selected.
///
/// # Returns
/// The context words.
pub fn context(editing: bool, copyable: bool) -> &'static str {
    match (editing, copyable) {
        (false, false) => "Terminal",
        (true, false) => "Terminal editor",
        (false, true) => "Terminal selection",
        (true, true) => "Terminal editor selection",
    }
}

/// Takes the selected text of an editor to copy it; on Windows the selection goes, so the next Ctrl+C cancels the line.
///
/// # Arguments
/// * `platform` - The system.
/// * `editor` - The editor's text.
///
/// # Returns
/// The text.
pub fn copied_text(platform: Platform, editor: &mut Buffer) -> String {
    let text = editor.selected_text().to_string();
    if platform == Platform::Windows {
        editor.set_cursor(editor.cursor(), false);
    }
    text
}

/// Tells whether the key that opens links with a click is held.
///
/// # Arguments
/// * `platform` - The system.
/// * `modifiers` - The GPUI modifier state.
///
/// # Returns
/// True for ⌘ on macOS and Ctrl on Windows.
pub fn opens_links(platform: Platform, modifiers: &gpui::Modifiers) -> bool {
    match platform {
        Platform::MacOs => modifiers.platform,
        Platform::Windows => modifiers.control,
    }
}

/// Tells whether Ctrl+D on an empty line ends the shell.
///
/// # Arguments
/// * `platform` - The system.
/// * `kind` - The shell's family.
///
/// # Returns
/// True for every shell on macOS and for Git Bash on Windows, whose other shells have no end of input.
pub fn ends_with_eof(platform: Platform, kind: ShellKind) -> bool {
    platform == Platform::MacOs || kind == ShellKind::Bash
}

/// Maps a GPUI key name to a terminal named key.
///
/// # Arguments
/// * `key` - The GPUI key name, such as `pageup` or `f5`.
///
/// # Returns
/// The named key, or `None` for printable keys.
fn named_key(key: &str) -> Option<NamedKey> {
    let named = match key {
        "enter" => NamedKey::Enter,
        "tab" => NamedKey::Tab,
        "backspace" => NamedKey::Backspace,
        "escape" => NamedKey::Escape,
        "up" => NamedKey::Up,
        "down" => NamedKey::Down,
        "left" => NamedKey::Left,
        "right" => NamedKey::Right,
        "home" => NamedKey::Home,
        "end" => NamedKey::End,
        "pageup" => NamedKey::PageUp,
        "pagedown" => NamedKey::PageDown,
        "insert" => NamedKey::Insert,
        "delete" => NamedKey::Delete,
        other => {
            let number = other.strip_prefix('f')?.parse::<u8>().ok()?;
            NamedKey::Function(number)
        }
    };
    Some(named)
}

/// Picks the key presses the terminal encodes itself; a press that types a character, as AltGr does, is left to text input.
///
/// # Arguments
/// * `platform` - The system.
/// * `event` - The key that went down.
///
/// # Returns
/// The terminal key and modifiers, or `None` when the text input path or the system should handle it.
pub fn pressed_key(platform: Platform, event: &KeyDownEvent) -> Option<(Key, Modifiers)> {
    let keystroke = &event.keystroke;
    if event.prefer_character_input
        || (platform == Platform::Windows && belongs_to_windows(keystroke))
    {
        return None;
    }
    terminal_key(keystroke).or_else(|| match platform {
        Platform::MacOs => None,
        Platform::Windows => {
            alt_character(keystroke).map(|key| (Key::Char(key), modifiers(&keystroke.modifiers)))
        }
    })
}

/// Tells whether Windows itself answers to a key: Alt+F4 closes, Alt+Space opens the window's menu and Alt with digits types a code.
///
/// # Arguments
/// * `keystroke` - The key that went down.
///
/// # Returns
/// True when the terminal must not take it.
fn belongs_to_windows(keystroke: &Keystroke) -> bool {
    let held = &keystroke.modifiers;
    let key = keystroke.key.as_str();
    let digit = key.len() == 1 && key.as_bytes()[0].is_ascii_digit();
    held.platform || (held.alt && !held.control && (digit || matches!(key, "f4" | "space")))
}

/// Finds the character of a key pressed with Alt alone, which programs expect after an Escape.
///
/// # Arguments
/// * `keystroke` - The key that went down.
///
/// # Returns
/// The character as typed, upper case with Shift, or `None` for any other key.
fn alt_character(keystroke: &Keystroke) -> Option<char> {
    if !keystroke.modifiers.alt || keystroke.modifiers.control {
        return None;
    }
    let mut typed = keystroke
        .key_char
        .as_ref()
        .unwrap_or(&keystroke.key)
        .chars();
    let character = typed.next()?;
    typed.next().is_none().then_some(character)
}

/// Picks the keystrokes the terminal encodes itself instead of leaving them to the IME.
///
/// # Arguments
/// * `keystroke` - The key that went down.
///
/// # Returns
/// The terminal key and modifiers, or `None` when the text input path should handle it.
fn terminal_key(keystroke: &Keystroke) -> Option<(Key, Modifiers)> {
    let held = modifiers(&keystroke.modifiers);
    if let Some(named) = named_key(&keystroke.key) {
        return Some((Key::Named(named), held));
    }
    if !keystroke.modifiers.control || keystroke.modifiers.platform {
        return None;
    }
    let character = match keystroke.key.as_str() {
        "space" => ' ',
        key => {
            let mut chars = key.chars();
            let first = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            first
        }
    };
    Some((Key::Char(character), held))
}

/// Maps a key to a command editor action; printable text is left to the input method.
///
/// # Arguments
/// * `platform` - The system.
/// * `event` - The key that went down.
///
/// # Returns
/// The action, or `None` for keys that type text or belong to the system.
pub fn editor_key(platform: Platform, event: &KeyDownEvent) -> Option<EditKey> {
    let keystroke = &event.keystroke;
    match platform {
        Platform::MacOs => mac_editor_key(keystroke),
        Platform::Windows if event.prefer_character_input || belongs_to_windows(keystroke) => None,
        Platform::Windows => windows_editor_key(keystroke),
    }
}

/// Maps a key to a command editor action as Windows text fields do: Ctrl by word, Home and End by line, no Alt.
///
/// # Arguments
/// * `keystroke` - The key that went down.
///
/// # Returns
/// The action, or `None` for keys that type text.
fn windows_editor_key(keystroke: &Keystroke) -> Option<EditKey> {
    let held = &keystroke.modifiers;
    let shift = held.shift;
    if held.control && !held.alt {
        return Some(match keystroke.key.as_str() {
            "left" => EditKey::Move(Motion::WordLeft, shift),
            "right" => EditKey::Move(Motion::WordRight, shift),
            "home" => EditKey::Move(Motion::Start, shift),
            "end" => EditKey::Move(Motion::End, shift),
            "backspace" => EditKey::Delete(Motion::WordLeft),
            "delete" => EditKey::Delete(Motion::WordRight),
            key => return control_key(key),
        });
    }
    let arrow = matches!(keystroke.key.as_str(), "left" | "right" | "up" | "down");
    if alt_character(keystroke).is_some() || (held.alt && arrow) {
        return Some(EditKey::Ignore);
    }
    mac_editor_key(keystroke)
}

/// Maps a key to a command editor action the way macOS text fields do, with ⌥ by word and ⌘ by line.
///
/// # Arguments
/// * `keystroke` - The key that went down.
///
/// # Returns
/// The action, or `None` for keys that type text.
fn mac_editor_key(keystroke: &Keystroke) -> Option<EditKey> {
    let held = &keystroke.modifiers;
    let shift = held.shift;
    if held.control && !held.platform && !held.alt {
        return control_key(keystroke.key.as_str());
    }
    let word = held.alt;
    let line = held.platform;
    let key = match keystroke.key.as_str() {
        "enter" if shift || word => EditKey::Newline,
        "enter" if line => EditKey::Ignore,
        "enter" => EditKey::Enter,
        "backspace" if line => EditKey::Delete(Motion::LineStart),
        "backspace" if word => EditKey::Delete(Motion::WordLeft),
        "backspace" => EditKey::Delete(Motion::Left),
        "delete" if line => EditKey::Delete(Motion::LineEnd),
        "delete" if word => EditKey::Delete(Motion::WordRight),
        "delete" => EditKey::Delete(Motion::Right),
        "left" if line => EditKey::Move(Motion::LineStart, shift),
        "left" if word => EditKey::Move(Motion::WordLeft, shift),
        "left" => EditKey::Move(Motion::Left, shift),
        "right" if line => EditKey::Move(Motion::LineEnd, shift),
        "right" if word => EditKey::Move(Motion::WordRight, shift),
        "right" => EditKey::Move(Motion::Right, shift),
        "up" if line => EditKey::Move(Motion::Start, shift),
        "up" => EditKey::Up(shift),
        "down" if line => EditKey::Move(Motion::End, shift),
        "down" => EditKey::Down(shift),
        "home" => EditKey::Move(Motion::LineStart, shift),
        "end" => EditKey::Move(Motion::LineEnd, shift),
        "pageup" => EditKey::Page(true),
        "pagedown" => EditKey::Page(false),
        "escape" => EditKey::Collapse,
        "tab" if !shift => EditKey::Complete,
        "tab" | "insert" => EditKey::Ignore,
        other if named_key(other).is_some() => EditKey::Ignore,
        _ => return None,
    };
    Some(key)
}

/// Maps a ⌃ combination to the editing action shells use it for.
///
/// # Arguments
/// * `key` - The GPUI key name.
///
/// # Returns
/// The action; unknown combinations are swallowed.
pub fn control_key(key: &str) -> Option<EditKey> {
    let action = match key {
        "a" => EditKey::Move(Motion::LineStart, false),
        "e" => EditKey::Move(Motion::LineEnd, false),
        "b" => EditKey::Move(Motion::Left, false),
        "f" => EditKey::Move(Motion::Right, false),
        "p" => EditKey::Up(false),
        "n" => EditKey::Down(false),
        "h" => EditKey::Delete(Motion::Left),
        "w" => EditKey::Delete(Motion::WordLeft),
        "k" => EditKey::Delete(Motion::LineEnd),
        "u" => EditKey::Clear,
        "c" => EditKey::Interrupt,
        "g" => EditKey::Collapse,
        "r" => EditKey::Search(true),
        "s" => EditKey::Search(false),
        "d" => EditKey::EndOfInput,
        "l" => EditKey::ClearScreen,
        "enter" => EditKey::Newline,
        _ => EditKey::Ignore,
    };
    Some(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keystroke(text: &'static str) -> Keystroke {
        Keystroke::parse(text).unwrap_or_else(|_| Keystroke::default())
    }

    fn down(text: &'static str) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: keystroke(text),
            is_held: false,
            prefer_character_input: false,
        }
    }

    #[test]
    fn named_and_control_keys_are_encoded_by_the_terminal() {
        assert_eq!(
            terminal_key(&keystroke("enter")).map(|(key, _)| key),
            Some(Key::Named(NamedKey::Enter))
        );
        assert_eq!(
            terminal_key(&keystroke("f12")).map(|(key, _)| key),
            Some(Key::Named(NamedKey::Function(12)))
        );
        assert_eq!(
            terminal_key(&keystroke("ctrl-c")).map(|(key, _)| key),
            Some(Key::Char('c'))
        );
        assert_eq!(
            terminal_key(&keystroke("ctrl-space")).map(|(key, _)| key),
            Some(Key::Char(' '))
        );
        let (_, held) =
            terminal_key(&keystroke("alt-left")).unwrap_or((Key::Char('x'), Modifiers::default()));
        assert!(held.alt);
    }

    #[test]
    fn a_press_that_types_a_character_is_left_to_text_input() {
        let press = |prefer_character_input| KeyDownEvent {
            keystroke: keystroke("ctrl-alt-q"),
            is_held: false,
            prefer_character_input,
        };
        assert_eq!(pressed_key(Platform::MacOs, &press(true)), None);
        assert_eq!(
            pressed_key(Platform::MacOs, &press(false)).map(|(key, _)| key),
            Some(Key::Char('q'))
        );
    }

    #[test]
    fn printable_and_command_keys_are_left_to_text_input_and_bindings() {
        assert!(terminal_key(&keystroke("a")).is_none());
        assert!(terminal_key(&keystroke("shift-a")).is_none());
        assert!(terminal_key(&keystroke("alt-e")).is_none());
        assert!(terminal_key(&keystroke("cmd-c")).is_none());
        assert!(terminal_key(&keystroke("ctrl-cmd-f")).is_none());
    }

    #[test]
    fn editor_keys_follow_macos_and_shell_conventions() {
        let key = |text: &'static str| editor_key(Platform::MacOs, &down(text));
        assert_eq!(key("enter"), Some(EditKey::Enter));
        assert_eq!(key("shift-enter"), Some(EditKey::Newline));
        assert_eq!(
            key("alt-backspace"),
            Some(EditKey::Delete(Motion::WordLeft))
        );
        assert_eq!(
            key("cmd-backspace"),
            Some(EditKey::Delete(Motion::LineStart))
        );
        assert_eq!(key("shift-left"), Some(EditKey::Move(Motion::Left, true)));
        assert_eq!(
            key("alt-shift-right"),
            Some(EditKey::Move(Motion::WordRight, true))
        );
        assert_eq!(
            key("cmd-left"),
            Some(EditKey::Move(Motion::LineStart, false))
        );
        assert_eq!(key("cmd-up"), Some(EditKey::Move(Motion::Start, false)));
        assert_eq!(key("shift-down"), Some(EditKey::Down(true)));
        assert_eq!(key("ctrl-a"), Some(EditKey::Move(Motion::LineStart, false)));
        assert_eq!(key("ctrl-k"), Some(EditKey::Delete(Motion::LineEnd)));
        assert_eq!(key("ctrl-c"), Some(EditKey::Interrupt));
        assert_eq!(key("ctrl-g"), Some(EditKey::Collapse));
        assert_eq!(key("ctrl-s"), Some(EditKey::Search(false)));
        assert_eq!(key("ctrl-u"), Some(EditKey::Clear));
        assert_eq!(key("ctrl-d"), Some(EditKey::EndOfInput));
        assert_eq!(key("ctrl-l"), Some(EditKey::ClearScreen));
        assert_eq!(key("ctrl-r"), Some(EditKey::Search(true)));
        assert_eq!(key("ctrl-t"), Some(EditKey::Ignore));
        assert_eq!(key("tab"), Some(EditKey::Complete));
        assert_eq!(key("shift-tab"), Some(EditKey::Ignore));
        assert_eq!(key("f5"), Some(EditKey::Ignore));
        assert_eq!(key("escape"), Some(EditKey::Collapse));
        assert_eq!(key("a"), None);
        assert_eq!(key("shift-a"), None);
        assert_eq!(key("alt-e"), None);
        assert_eq!(key("cmd-c"), None);
    }
    #[test]
    fn windows_editor_keys_follow_text_fields_and_keep_the_shell_ones() {
        let key = |text: &'static str| editor_key(Platform::Windows, &down(text));
        for (text, motion) in [
            ("ctrl-left", Motion::WordLeft),
            ("ctrl-right", Motion::WordRight),
            ("home", Motion::LineStart),
            ("end", Motion::LineEnd),
            ("ctrl-home", Motion::Start),
            ("ctrl-end", Motion::End),
            ("ctrl-e", Motion::LineEnd),
        ] {
            assert_eq!(key(text), Some(EditKey::Move(motion, false)), "{text}");
        }
        assert_eq!(
            key("ctrl-shift-left"),
            Some(EditKey::Move(Motion::WordLeft, true))
        );
        assert_eq!(
            key("shift-home"),
            Some(EditKey::Move(Motion::LineStart, true))
        );
        assert_eq!(
            key("ctrl-backspace"),
            Some(EditKey::Delete(Motion::WordLeft))
        );
        assert_eq!(key("ctrl-delete"), Some(EditKey::Delete(Motion::WordRight)));
        assert_eq!(key("ctrl-k"), Some(EditKey::Delete(Motion::LineEnd)));
        assert_eq!(key("ctrl-w"), Some(EditKey::Delete(Motion::WordLeft)));
        assert_eq!(key("ctrl-u"), Some(EditKey::Clear));
        assert_eq!(key("ctrl-l"), Some(EditKey::ClearScreen));
        assert_eq!(key("ctrl-r"), Some(EditKey::Search(true)));
        assert_eq!(key("ctrl-c"), Some(EditKey::Interrupt));
        assert_eq!(key("ctrl-d"), Some(EditKey::EndOfInput));
        assert_eq!(key("shift-enter"), Some(EditKey::Newline));
        assert_eq!(key("enter"), Some(EditKey::Enter));
        assert_eq!(key("up"), Some(EditKey::Up(false)));
        assert_eq!(key("tab"), Some(EditKey::Complete));
        for text in ["alt-b", "alt-left", "alt-shift-right", "alt-up", "alt-down"] {
            assert_eq!(key(text), Some(EditKey::Ignore), "{text}");
        }
        assert_eq!(key("a"), None);
        assert_eq!(key("shift-a"), None);
    }

    #[test]
    fn windows_keeps_its_own_keys_and_typed_characters() {
        for text in ["alt-f4", "alt-space", "alt-1", "cmd-left", "cmd-e"] {
            assert_eq!(pressed_key(Platform::Windows, &down(text)), None, "{text}");
            assert_eq!(editor_key(Platform::Windows, &down(text)), None, "{text}");
        }
        let typed = KeyDownEvent {
            prefer_character_input: true,
            ..down("ctrl-alt-q->@")
        };
        assert_eq!(pressed_key(Platform::Windows, &typed), None);
        assert_eq!(editor_key(Platform::Windows, &typed), None);
        let pressed = |text| pressed_key(Platform::Windows, &down(text)).map(|(key, _)| key);
        assert_eq!(pressed("alt-b"), Some(Key::Char('b')));
        assert_eq!(pressed("alt-shift-b->B"), Some(Key::Char('B')));
        assert_eq!(pressed("alt-."), Some(Key::Char('.')));
        assert_eq!(pressed("alt-left"), Some(Key::Named(NamedKey::Left)));
        assert_eq!(pressed("ctrl-alt-x"), Some(Key::Char('x')));
        assert_eq!(pressed("ctrl-v"), Some(Key::Char('v')));
        assert_eq!(pressed("f4"), Some(Key::Named(NamedKey::Function(4))));
        assert_eq!(pressed("b"), None);
        assert_eq!(pressed_key(Platform::MacOs, &down("alt-b")), None);
    }

    #[test]
    fn only_windows_drops_the_selection_it_copied() {
        for (platform, left) in [(Platform::MacOs, "git status"), (Platform::Windows, "")] {
            let mut editor = Buffer::new();
            editor.insert("git status");
            editor.select_all();
            assert_eq!(copied_text(platform, &mut editor), "git status");
            assert_eq!(editor.selected_text(), left);
            assert_eq!(editor.text(), "git status");
        }
    }

    #[test]
    fn links_and_end_of_input_follow_the_system() {
        let held = |text: &'static str| keystroke(text).modifiers;
        assert!(opens_links(Platform::MacOs, &held("cmd-a")));
        assert!(!opens_links(Platform::MacOs, &held("ctrl-a")));
        assert!(opens_links(Platform::Windows, &held("ctrl-a")));
        assert!(!opens_links(Platform::Windows, &held("cmd-a")));
        for kind in [ShellKind::Zsh, ShellKind::Bash, ShellKind::Other] {
            assert!(ends_with_eof(Platform::MacOs, kind));
        }
        assert!(ends_with_eof(Platform::Windows, ShellKind::Bash));
        assert!(!ends_with_eof(Platform::Windows, ShellKind::Other));
    }
}
