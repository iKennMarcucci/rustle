use gpui::{
    AnyElement, AppContext, Context, Entity, FontWeight, IntoElement, Keystroke, OperatingSystem,
    ParentElement, Role, Styled, Subscription, Window, div, prelude::*, px,
};
use rustle_core::config_text::{and_more, file_problem, taken_by};
use rustle_core::i18n::{Text, text};
use rustle_core::keymap::{Command, Keymap, Shortcut, ShortcutError, Taken, commands};
use rustle_core::metrics::{font_size, font_weight, spacing};
use rustle_core::platform::Platform;
use rustle_ui::button::{Button, ButtonSize, ButtonVariant, IconButton};
use rustle_ui::icon::Icon;
use rustle_ui::input::{InputEvent, TextInput};
use rustle_ui::layout::{Banner, BannerTone};
use rustle_ui::overlay::Modal;
use rustle_ui::state::{ToHsla, UiExt};

use super::SettingsView;
use crate::platform::PLATFORM;
use crate::settings::SettingsCenter;

const SHOWN_PROBLEMS: usize = 4;
const MODIFIER_KEYS: [&str; 5] = ["shift", "control", "alt", "platform", "function"];
const CHIPS_PER_COMMAND: usize = 8;

pub(super) struct KeySearch {
    input: Entity<TextInput>,
    query: String,
    _subscription: Subscription,
}

pub(super) struct Recording {
    command: &'static str,
    replacing: Option<Shortcut>,
    hint: Option<String>,
    conflict: Option<(Shortcut, &'static str)>,
    _intercept: Subscription,
}

/// Tells whether a command is listed for a search.
///
/// # Arguments
/// * `label` - The command's name in the display language.
/// * `query` - The search text.
///
/// # Returns
/// True when the query is empty or found in the name, case and spaces around ignored.
fn matches(label: &str, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty() || label.to_lowercase().contains(&query)
}

/// Gives a command's shortcuts with one of them replaced or a new one added.
///
/// # Arguments
/// * `current` - The command's shortcuts now.
/// * `replacing` - The shortcut being changed, or `None` to add one.
/// * `shortcut` - The new shortcut.
///
/// # Returns
/// The list, in the same order, without repeats.
fn with_shortcut(
    current: Vec<Shortcut>,
    replacing: Option<&Shortcut>,
    shortcut: Shortcut,
) -> Vec<Shortcut> {
    let mut list = current;
    match replacing.and_then(|old| list.iter().position(|other| other == old)) {
        Some(index) => list[index] = shortcut,
        None => list.push(shortcut),
    }
    let mut seen = Vec::new();
    list.retain(|item| {
        let first = !seen.contains(item);
        seen.push(item.clone());
        first
    });
    list
}

/// Gives the keymap after a command answers to a recorded shortcut, taking it from any other command.
///
/// # Arguments
/// * `keymap` - The keymap now.
/// * `id` - The command id.
/// * `replacing` - The shortcut being changed, or `None` to add one.
/// * `shortcut` - The recorded shortcut, free or used only by other commands.
///
/// # Returns
/// The new keymap.
fn recorded_keymap(
    keymap: &Keymap,
    id: &str,
    replacing: Option<&Shortcut>,
    shortcut: Shortcut,
) -> Keymap {
    let mut next = keymap.clone();
    let list = with_shortcut(next.shortcuts_of(id), replacing, shortcut.clone());
    next.assign(id, shortcut).ok();
    next.set(id, list);
    next
}

/// Gives the keymap after a command goes back to its default shortcuts, taking them from others.
///
/// # Arguments
/// * `keymap` - The keymap now.
/// * `command` - The command.
///
/// # Returns
/// The new keymap.
fn reset_keymap(keymap: &Keymap, command: &Command) -> Keymap {
    let mut next = keymap.clone();
    let defaults = command.default_shortcuts(keymap.platform());
    for shortcut in &defaults {
        next.assign(command.id, shortcut.clone()).ok();
    }
    next.set(command.id, defaults);
    next
}

/// Gives the keymap after a command loses one shortcut.
///
/// # Arguments
/// * `keymap` - The keymap now.
/// * `id` - The command id.
/// * `shortcut` - The shortcut to drop.
///
/// # Returns
/// The new keymap.
fn without_shortcut(keymap: &Keymap, id: &str, shortcut: &Shortcut) -> Keymap {
    let mut next = keymap.clone();
    let list = next
        .shortcuts_of(id)
        .into_iter()
        .filter(|other| other != shortcut)
        .collect();
    next.set(id, list);
    next
}

impl SettingsView {
    /// Creates the command search field the first time the Keyboard section is shown.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    pub(super) fn prepare_key_search(&mut self, cx: &mut Context<Self>) {
        if self.key_search.is_some() {
            return;
        }
        let placeholder = cx.tr(Text::SearchCommands);
        let input = cx.new(|cx| TextInput::new(placeholder, cx));
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            let InputEvent::Changed(text) = event;
            if let Some(search) = this.key_search.as_mut() {
                search.query = text.clone();
                cx.notify();
            }
        });
        self.key_search = Some(KeySearch {
            input,
            query: String::new(),
            _subscription: subscription,
        });
    }

    /// Puts the command search's hint in the display language.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    pub(super) fn retitle_key_search(&mut self, cx: &mut Context<Self>) {
        let placeholder = cx.tr(Text::SearchCommands);
        if let Some(search) = &self.key_search {
            search
                .input
                .update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        }
    }

    /// Starts listening for a new shortcut for a command; every key goes to the recorder meanwhile.
    ///
    /// # Arguments
    /// * `command` - The command id.
    /// * `replacing` - The shortcut being changed, or `None` to add one.
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    fn start_recording(
        &mut self,
        command: &'static str,
        replacing: Option<Shortcut>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = window.window_handle();
        let view = cx.entity().downgrade();
        let intercept = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() != handle {
                return;
            }
            let keystroke = event.keystroke.clone();
            if view
                .update(cx, |this, cx| this.recorded(&keystroke, cx))
                .is_ok()
            {
                cx.stop_propagation();
            }
        });
        self.focus.focus(window, cx);
        self.recording = Some(Recording {
            command,
            replacing,
            hint: None,
            conflict: None,
            _intercept: intercept,
        });
        cx.notify();
    }

    /// Stops listening for a shortcut and gives the keys back to the app.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    pub(super) fn stop_recording(&mut self, cx: &mut Context<Self>) {
        if self.recording.take().is_some() {
            cx.notify();
        }
    }

    /// Handles a key pressed while recording.
    ///
    /// # Arguments
    /// * `keystroke` - The key with its modifiers.
    /// * `cx` - The view's context.
    fn recorded(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let Some(recording) = self.recording.as_ref() else {
            return;
        };
        let plain = keystroke.modifiers.number_of_modifiers() == 0;
        let key = keystroke.key.as_str();
        if MODIFIER_KEYS.contains(&key) {
            return;
        }
        match (plain, key) {
            (true, "escape") => return self.stop_recording(cx),
            (true, "enter") if recording.conflict.is_some() => return self.replace_conflict(cx),
            (true, "backspace" | "delete") => return self.remove_recorded(cx),
            _ => {}
        }
        match Shortcut::parse(&keystroke.unparse(OperatingSystem::Mac)) {
            Ok(shortcut) => self.try_shortcut(shortcut, cx),
            Err(ShortcutError::Empty) => {}
            Err(_) => {
                let hint = cx.tr(Text::ShortcutNeedsModifier).to_string();
                if let Some(recording) = self.recording.as_mut() {
                    recording.hint = Some(hint);
                    recording.conflict = None;
                }
                cx.notify();
            }
        }
    }

    /// Saves a recorded shortcut when it is free, else says who has it.
    ///
    /// # Arguments
    /// * `shortcut` - The recorded shortcut.
    /// * `cx` - The view's context.
    fn try_shortcut(&mut self, shortcut: Shortcut, cx: &mut Context<Self>) {
        let Some(recording) = self.recording.as_ref() else {
            return;
        };
        if recording.replacing.as_ref() == Some(&shortcut) {
            return self.stop_recording(cx);
        }
        let owner = SettingsCenter::keymap(cx).owner(&shortcut, recording.command);
        let language = cx.language();
        let Some(recording) = self.recording.as_mut() else {
            return;
        };
        let types = PLATFORM == Platform::Windows && shortcut.may_type();
        match owner {
            None if types => {
                recording.hint = Some(format!(
                    "{} {}",
                    shortcut.label(PLATFORM),
                    text(PLATFORM, language, Text::AltGrWarning)
                ));
                recording.conflict = None;
            }
            None => return self.save_recorded(shortcut, cx),
            Some(Taken::Command(other)) => {
                recording.hint = None;
                recording.conflict = Some((shortcut, other));
            }
            Some(taken) => {
                recording.hint = Some(format!(
                    "{} {}",
                    shortcut.label(PLATFORM),
                    taken_by(PLATFORM, language, &taken)
                ));
                recording.conflict = None;
            }
        }
        cx.notify();
    }

    /// Gives the recorded shortcut to the command, taking it from any other command.
    ///
    /// # Arguments
    /// * `shortcut` - The shortcut.
    /// * `cx` - The view's context.
    fn save_recorded(&mut self, shortcut: Shortcut, cx: &mut Context<Self>) {
        let Some(recording) = self.recording.take() else {
            return;
        };
        let keymap = recorded_keymap(
            SettingsCenter::keymap(cx),
            recording.command,
            recording.replacing.as_ref(),
            shortcut,
        );
        SettingsCenter::change_keymap(cx, keymap);
        cx.notify();
    }

    /// Takes the shortcut another command had, as "Replace" asks.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn replace_conflict(&mut self, cx: &mut Context<Self>) {
        let conflict = self
            .recording
            .as_ref()
            .and_then(|recording| recording.conflict.clone());
        if let Some((shortcut, _)) = conflict {
            self.save_recorded(shortcut, cx);
        }
    }

    /// Removes the shortcut being changed, as ⌫ asks while recording.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn remove_recorded(&mut self, cx: &mut Context<Self>) {
        let Some(recording) = self.recording.take() else {
            return;
        };
        if let Some(old) = &recording.replacing {
            let keymap = without_shortcut(SettingsCenter::keymap(cx), recording.command, old);
            SettingsCenter::change_keymap(cx, keymap);
        }
        cx.notify();
    }

    /// Renders the Keyboard section: problems, search, and the commands by category.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The rows.
    pub(super) fn render_keyboard(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows: Vec<AnyElement> = Vec::new();
        rows.extend(self.render_keymap_problems(cx));
        let keymap = SettingsCenter::keymap(cx).clone();
        let query = self
            .key_search
            .as_ref()
            .map(|search| search.query.clone())
            .unwrap_or_default();
        rows.push(
            div()
                .flex()
                .items_center()
                .gap(px(spacing::S8))
                .pb(px(spacing::S12))
                .child(
                    div()
                        .flex_1()
                        .children(self.key_search.as_ref().map(|search| search.input.clone())),
                )
                .child(
                    Button::new("keys-reset-all", cx.tr(Text::ResetAllShortcuts))
                        .size(ButtonSize::Small)
                        .disabled(keymap == Keymap::new(PLATFORM))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.stop_recording(cx);
                            this.resetting_keys = true;
                            this.focus.focus(window, cx);
                            cx.notify();
                        })),
                )
                .into_any_element(),
        );
        let conflicted: Vec<Shortcut> = keymap
            .conflicts()
            .into_iter()
            .map(|conflict| conflict.shortcut)
            .collect();
        let mut categories: Vec<Text> = Vec::new();
        for command in commands(PLATFORM) {
            if !categories.contains(&command.category) {
                categories.push(command.category);
            }
        }
        let mut listed = false;
        for category in categories {
            let commands: Vec<(usize, &Command)> = commands(PLATFORM)
                .enumerate()
                .filter(|(_, command)| {
                    command.category == category && matches(cx.tr(command.label), &query)
                })
                .collect();
            if commands.is_empty() {
                continue;
            }
            listed = true;
            rows.push(self.render_category(category, cx));
            for (index, command) in commands {
                rows.push(self.render_command(index, command, &keymap, &conflicted, cx));
            }
        }
        if !listed {
            let theme = cx.theme().clone();
            rows.push(
                div()
                    .py(px(spacing::S16))
                    .text_color(theme.text.secondary.hsla())
                    .child(cx.tr(Text::NoCommandsFound))
                    .into_any_element(),
            );
        }
        rows
    }

    /// Renders the banner listing the skipped entries of `keymap.toml`.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The banner, or `None` when the file is fine.
    fn render_keymap_problems(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let problems = SettingsCenter::keymap_problems(cx);
        if problems.is_empty() {
            return None;
        }
        let language = cx.language();
        let mut banner = Banner::new(
            "keymap-problems",
            BannerTone::Error,
            cx.tr(Text::KeymapProblemsTitle),
        );
        for problem in problems.iter().take(SHOWN_PROBLEMS) {
            banner = banner.line(file_problem(PLATFORM, language, problem));
        }
        if problems.len() > SHOWN_PROBLEMS {
            banner = banner.line(and_more(language, problems.len() - SHOWN_PROBLEMS));
        }
        Some(
            div()
                .pb(px(spacing::S12))
                .child(
                    banner.action(
                        Button::new("keymap-read-again", cx.tr(Text::ReadAgain))
                            .size(ButtonSize::Small)
                            .on_click(|_, _, cx| SettingsCenter::reload(cx)),
                    ),
                )
                .into_any_element(),
        )
    }

    /// Renders a category title.
    ///
    /// # Arguments
    /// * `category` - The category's name.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The title.
    fn render_category(&self, category: Text, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        div()
            .pt(px(spacing::S12))
            .pb(px(spacing::S4))
            .text_size(px(font_size::SM))
            .font_weight(FontWeight(font_weight::SEMIBOLD))
            .text_color(theme.text.secondary.hsla())
            .child(cx.tr(category))
            .into_any_element()
    }

    /// Renders one command with its shortcuts, or the recorder while it is being changed.
    ///
    /// # Arguments
    /// * `index` - The command's place in the registry, for element ids.
    /// * `command` - The command.
    /// * `keymap` - The keymap in use.
    /// * `conflicted` - Shortcuts given to more than one command in the file.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The row.
    fn render_command(
        &self,
        index: usize,
        command: &'static Command,
        keymap: &Keymap,
        conflicted: &[Shortcut],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let recording = self
            .recording
            .as_ref()
            .filter(|recording| recording.command == command.id);
        let controls = match recording {
            Some(recording) => self.render_recorder(recording, cx),
            None => self.render_shortcuts(index, command, keymap, conflicted, cx),
        };
        let row = div()
            .id(("key-command", index))
            .role(Role::Group)
            .aria_label(cx.tr(command.label))
            .flex()
            .items_center()
            .gap(px(spacing::S12))
            .min_h(px(36.0))
            .py(px(spacing::S4))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(cx.tr(command.label)),
            )
            .child(controls);
        div()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(theme.border.subtle.hsla())
            .when(recording.is_some(), |el| {
                el.on_mouse_down_out(cx.listener(|this, _, _, cx| this.stop_recording(cx)))
            })
            .child(row)
            .children(recording.map(|recording| self.render_recording_note(recording, cx)))
            .into_any_element()
    }

    /// Renders a command's shortcut chips with the add and reset buttons.
    ///
    /// # Arguments
    /// * `index` - The command's place in the registry, for element ids.
    /// * `command` - The command.
    /// * `keymap` - The keymap in use.
    /// * `conflicted` - Shortcuts given to more than one command in the file.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The controls.
    fn render_shortcuts(
        &self,
        index: usize,
        command: &'static Command,
        keymap: &Keymap,
        conflicted: &[Shortcut],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let shortcuts = keymap.shortcuts_of(command.id);
        let id = command.id;
        let chips = shortcuts.iter().enumerate().map(|(place, shortcut)| {
            let replacing = shortcut.clone();
            let variant = if conflicted.contains(shortcut) {
                ButtonVariant::Danger
            } else {
                ButtonVariant::Secondary
            };
            Button::new(
                ("key-chip", index * CHIPS_PER_COMMAND + place),
                shortcut.label(PLATFORM),
            )
            .size(ButtonSize::Small)
            .variant(variant)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.start_recording(id, Some(replacing.clone()), window, cx)
            }))
            .into_any_element()
        });
        let chips: Vec<AnyElement> = chips.collect();
        let empty = chips.is_empty();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(spacing::S4))
            .children(chips)
            .when(empty, |el| {
                el.child(
                    div()
                        .text_size(px(font_size::SM))
                        .text_color(theme.text.tertiary.hsla())
                        .child(cx.tr(Text::NoShortcut)),
                )
            })
            .child(
                IconButton::new(("key-add", index), Icon::Plus, cx.tr(Text::AddShortcut))
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_recording(id, None, window, cx)
                    })),
            )
            .when(!keymap.is_default(command.id), |el| {
                el.child(
                    IconButton::new(
                        ("key-reset", index),
                        Icon::History,
                        cx.tr(Text::ResetShortcut),
                    )
                    .size(ButtonSize::Small)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.stop_recording(cx);
                        let keymap = reset_keymap(SettingsCenter::keymap(cx), command);
                        SettingsCenter::change_keymap(cx, keymap);
                    })),
                )
            })
            .into_any_element()
    }

    /// Renders the field that waits for the new shortcut.
    ///
    /// # Arguments
    /// * `recording` - The recording under way.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The field.
    fn render_recorder(&self, recording: &Recording, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let shown = recording
            .conflict
            .as_ref()
            .map(|(shortcut, _)| shortcut.label(PLATFORM))
            .unwrap_or_else(|| cx.tr(Text::PressShortcut).to_string());
        div()
            .flex_none()
            .px(px(spacing::S8))
            .py(px(spacing::S4))
            .rounded(px(6.0))
            .border_1()
            .border_color(theme.accent.hsla())
            .bg(theme.accent_fill.hsla())
            .text_size(px(font_size::SM))
            .text_color(theme.text.primary.hsla())
            .child(shown)
            .into_any_element()
    }

    /// Renders the line under a command being recorded: help, why a key was refused, or a conflict.
    ///
    /// # Arguments
    /// * `recording` - The recording under way.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The line.
    fn render_recording_note(&self, recording: &Recording, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let line = div()
            .flex()
            .items_center()
            .gap(px(spacing::S8))
            .pb(px(spacing::S8))
            .text_size(px(font_size::SM));
        if let Some((shortcut, other)) = &recording.conflict {
            let text = format!(
                "{} {}",
                shortcut.label(PLATFORM),
                taken_by(PLATFORM, cx.language(), &Taken::Command(other))
            );
            return line
                .child(
                    div()
                        .flex_1()
                        .text_color(theme.status.warn.hsla())
                        .child(text),
                )
                .child(
                    Button::new("key-replace", cx.tr(Text::ReplaceShortcut))
                        .size(ButtonSize::Small)
                        .variant(ButtonVariant::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.replace_conflict(cx))),
                )
                .child(
                    Button::new("key-cancel", cx.tr(Text::Cancel))
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, _, cx| this.stop_recording(cx))),
                )
                .into_any_element();
        }
        let (text, color) = match &recording.hint {
            Some(hint) => (hint.clone(), theme.status.warn),
            None => (cx.tr(Text::RecordingHelp).to_string(), theme.text.secondary),
        };
        line.child(div().text_color(color.hsla()).child(text))
            .into_any_element()
    }

    /// Renders the dialog asking to reset every shortcut.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The dialog, or `None` when nothing is asked.
    pub(super) fn render_reset_keys(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.resetting_keys {
            return None;
        }
        let view = cx.entity().downgrade();
        Some(
            Modal::new(
                "keys-reset-dialog",
                cx.tr(Text::ResetAllShortcutsTitle),
                cx.tr(Text::ResetAllShortcutsBody),
                move |_, cx| {
                    view.update(cx, |this, cx| {
                        this.resetting_keys = false;
                        cx.notify();
                    })
                    .ok();
                },
            )
            .focus(self.focus.clone())
            .action(
                Button::new("keys-reset-cancel", cx.tr(Text::Cancel)).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.resetting_keys = false;
                        cx.notify();
                    },
                )),
            )
            .action(
                Button::new("keys-reset-confirm", cx.tr(Text::ResetAllShortcutsConfirm))
                    .variant(ButtonVariant::Danger)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.resetting_keys = false;
                        SettingsCenter::change_keymap(cx, Keymap::new(PLATFORM));
                        cx.notify();
                    })),
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use rustle_core::keymap::find_command;

    use super::*;

    fn parse(text: &str) -> Shortcut {
        Shortcut::parse(text).unwrap()
    }

    #[test]
    fn the_search_finds_names_whatever_the_case() {
        assert!(matches("New Session", ""));
        assert!(matches("New Session", "  sess "));
        assert!(matches("Nueva sesión", "SESIÓN"));
        assert!(!matches("Split Right", "zoom"));
    }

    #[test]
    fn a_changed_shortcut_keeps_its_place_and_an_added_one_goes_last() {
        let list = vec![parse("cmd-="), parse("cmd-+")];
        assert_eq!(
            with_shortcut(list.clone(), Some(&parse("cmd-=")), parse("cmd-i")),
            vec![parse("cmd-i"), parse("cmd-+")]
        );
        assert_eq!(
            with_shortcut(list.clone(), None, parse("cmd-i")),
            vec![parse("cmd-="), parse("cmd-+"), parse("cmd-i")]
        );
        assert_eq!(
            with_shortcut(list, Some(&parse("cmd-=")), parse("cmd-+")),
            vec![parse("cmd-+")]
        );
    }

    #[test]
    fn a_recorded_shortcut_is_taken_from_the_command_that_had_it() {
        let keymap = recorded_keymap(&Keymap::default(), "pane.split_right", None, parse("cmd-t"));
        assert_eq!(
            keymap.shortcuts_of("pane.split_right"),
            vec![parse("cmd-d"), parse("cmd-t")]
        );
        assert!(keymap.shortcuts_of("session.new").is_empty());
        let replaced = recorded_keymap(
            &keymap,
            "pane.split_right",
            Some(&parse("cmd-d")),
            parse("cmd-e"),
        );
        assert_eq!(
            replaced.shortcuts_of("pane.split_right"),
            vec![parse("cmd-e"), parse("cmd-t")]
        );
    }

    #[test]
    fn reset_brings_the_defaults_back_and_takes_them_from_others() {
        let keymap = recorded_keymap(&Keymap::default(), "pane.split_right", None, parse("cmd-t"));
        let session = find_command(Platform::MacOs, "session.new").unwrap();
        let reset = reset_keymap(&keymap, session);
        assert!(reset.is_default("session.new"));
        assert_eq!(reset.shortcuts_of("pane.split_right"), vec![parse("cmd-d")]);
        assert!(reset.is_default("pane.split_right"));
        let removed = without_shortcut(&reset, "session.new", &parse("cmd-t"));
        assert!(removed.shortcuts_of("session.new").is_empty());
        assert!(!removed.is_default("session.new"));
    }
}
