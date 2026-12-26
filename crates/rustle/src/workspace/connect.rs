use gpui::{
    AnyElement, App, AppContext, Context, Entity, Focusable, IntoElement, KeyBinding,
    ParentElement, Styled, Window, actions, div, prelude::*, px,
};
use rustle_core::format;
use rustle_core::i18n::{Language, Text, text};
use rustle_core::metrics::{font_size, spacing, terminal_font};
use rustle_core::platform::Platform;
use rustle_core::secret::Secret;
use rustle_remote::{
    Action, AskNote, ConnectionId, Dialog, DialogAnswer, Phase, ReleaseFailure, SecretKind,
};
use rustle_ui::button::{Button, ButtonVariant};
use rustle_ui::input::TextInput;
use rustle_ui::overlay::Modal;
use rustle_ui::state::{ToHsla, UiExt};
use rustle_ui::switch::Switch;

use super::Workspace;
use super::remotes::{LinkKey, LinkState};
use crate::platform::PLATFORM;
use crate::remote::center::HostCenter;

const DIALOG_CONTEXT: &str = "SshDialog";
const MAX_TAB_HOPS: usize = 128;
const CONFIRMED: &str = "yes";

actions!(
    ssh_dialog,
    [SubmitSshDialog, NextSshField, PreviousSshField]
);

pub(super) struct Pending {
    pub(super) key: LinkKey,
    pub(super) dialog: Dialog,
    input: Option<Entity<TextInput>>,
    save: bool,
    reveal: bool,
    problem: Option<String>,
}

/// Gives Enter and Tab inside the connect dialogs.
///
/// # Returns
/// The bindings.
pub fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("enter", SubmitSshDialog, Some(DIALOG_CONTEXT)),
        KeyBinding::new("tab", NextSshField, Some(DIALOG_CONTEXT)),
        KeyBinding::new("shift-tab", PreviousSshField, Some(DIALOG_CONTEXT)),
    ]
}

/// Says why a secret is asked although one is saved, or that the last answer failed.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `note` - The machine's note.
/// * `release` - Why the saved secret could not be read, if that is why it asks.
///
/// # Returns
/// The lines to show above the field, most specific first.
pub(super) fn ask_notes(
    platform: Platform,
    language: Language,
    note: AskNote,
    release: Option<ReleaseFailure>,
) -> Vec<String> {
    let mut lines = Vec::new();
    match release {
        Some(ReleaseFailure::Missing) => {
            lines.push(text(platform, language, Text::SavedMissing).to_string())
        }
        Some(ReleaseFailure::Keychain(error)) => {
            lines.push(format::keychain_failure(
                platform,
                language,
                &error.message(platform, language),
            ));
        }
        None => {}
    }
    match note {
        AskNote::SavedRejected => {
            lines.push(text(platform, language, Text::SavedNotAccepted).to_string())
        }
        AskNote::TryAgain => {
            lines.push(text(platform, language, Text::AnswerNotAccepted).to_string())
        }
        AskNote::None => {}
    }
    lines
}

/// Decides whether a typed secret is offered for the Keychain at first.
///
/// # Arguments
/// * `note` - The machine's note.
/// * `matches` - True when the host's method keeps this kind of secret.
///
/// # Returns
/// True to start with the switch on.
pub(super) fn save_by_default(note: AskNote, matches: bool) -> bool {
    matches || note == AskNote::SavedRejected
}

/// Builds the answer to a dialog from what the user typed.
///
/// # Arguments
/// * `action` - What ssh asked.
/// * `typed` - The field's bytes, for questions with a field.
/// * `save` - The Keychain switch.
///
/// # Returns
/// The answer, or the problem with the typed value.
pub(super) fn dialog_answer(
    action: &Action,
    typed: &[u8],
    save: bool,
) -> Result<DialogAnswer, rustle_core::secret::SecretProblem> {
    match action {
        Action::Ask { host, .. } => {
            let secret = Secret::new(typed.to_vec())?;
            let save = save && host.is_some() && !secret.is_empty();
            Ok(DialogAnswer::Reply { secret, save })
        }
        Action::AskOther(_) => Ok(DialogAnswer::Reply {
            secret: Secret::new(typed.to_vec())?,
            save: false,
        }),
        Action::ConfirmHostKey(_) | Action::Confirm(_) => Ok(DialogAnswer::Reply {
            secret: Secret::from_text(CONFIRMED)?,
            save: false,
        }),
        Action::Release(_) | Action::Show(_) | Action::Refuse => Ok(DialogAnswer::Cancel),
    }
}

impl Workspace {
    /// Queues a dialog of a connection, showing it now when its session is in front.
    ///
    /// # Arguments
    /// * `dialog` - The broker's request.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn dialog_arrived(
        &mut self,
        dialog: Dialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let connected = self.links.phase(dialog.connection) == Some(Phase::Connected);
        let Some(link) = self.link_by_broker(dialog.connection) else {
            dialog.answer(DialogAnswer::Cancel);
            return;
        };
        link.asked = true;
        if !connected {
            link.state = LinkState::Connecting;
            link.connected = None;
        }
        let (key, session) = (link.key, link.session);
        let (input, save) = match &dialog.action {
            Action::Ask { host, kind, note } => {
                let matches = host
                    .and_then(|uid| HostCenter::host(cx, &uid))
                    .and_then(|host| host.secret_kind())
                    == Some(*kind);
                let name = cx.tr(secret_name(*kind));
                (
                    Some(masked_input(true, name, "", cx)),
                    save_by_default(*note, matches),
                )
            }
            Action::AskOther(prompt) => {
                (Some(masked_input(true, prompt.trim_end(), "", cx)), false)
            }
            Action::ConfirmHostKey(_) | Action::Confirm(_) => (None, false),
            Action::Release(_) | Action::Show(_) | Action::Refuse => {
                dialog.answer(DialogAnswer::Cancel);
                return;
            }
        };
        let id = dialog.id;
        self.links.dialogs.push(Pending {
            key,
            dialog,
            input,
            save,
            reveal: false,
            problem: None,
        });
        if self.active != Some(session) {
            self.announce_waiting(key, cx);
        } else if self
            .shown_dialog()
            .is_some_and(|pending| pending.dialog.id == id)
        {
            self.focus_dialog(window, cx);
        }
        cx.notify();
    }

    /// Drops a dialog the broker closed because ssh or the helper went away.
    ///
    /// # Arguments
    /// * `connection` - The broker's id for the attempt.
    /// * `id` - The dialog.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn dialog_closed(
        &mut self,
        connection: ConnectionId,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) =
            self.links.dialogs.iter().position(|pending| {
                pending.dialog.connection == connection && pending.dialog.id == id
            })
        else {
            return;
        };
        let shown = self.shown_index() == Some(index);
        self.links.dialogs.remove(index);
        if shown {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    /// Finds the dialog shown now: the first one of the session in front.
    ///
    /// # Returns
    /// Its index in the queue.
    fn shown_index(&self) -> Option<usize> {
        let active = self.active?;
        self.links.dialogs.iter().position(|pending| {
            self.link(pending.key)
                .is_some_and(|link| link.session == active)
        })
    }

    fn shown_dialog(&self) -> Option<&Pending> {
        self.shown_index().map(|index| &self.links.dialogs[index])
    }

    /// Gives the keyboard to the dialog shown now.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// False when no dialog is shown.
    pub(super) fn focus_dialog(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(pending) = self.shown_dialog() else {
            return false;
        };
        match &pending.input {
            Some(input) => input.focus_handle(cx).focus(window, cx),
            None => self.links.modal_focus.focus(window, cx),
        }
        true
    }

    /// Sends the shown dialog's answer to ssh.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn answer_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.shown_index() else {
            return;
        };
        let language = cx.language();
        let pending = &self.links.dialogs[index];
        let typed = pending
            .input
            .as_ref()
            .map(|input| input.read(cx).text().as_bytes().to_vec())
            .unwrap_or_default();
        match dialog_answer(&pending.dialog.action, &typed, pending.save) {
            Ok(answer) => {
                let pending = self.links.dialogs.remove(index);
                pending.dialog.answer(answer);
                self.focus_active(window, cx);
            }
            Err(problem) => {
                self.links.dialogs[index].problem = Some(problem.message(language));
            }
        }
        cx.notify();
    }

    /// Cancels the shown dialog, which ends ssh's question with no answer.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn cancel_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.shown_index() else {
            return;
        };
        let pending = self.links.dialogs.remove(index);
        pending.dialog.answer(DialogAnswer::Cancel);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Answers on Enter in the field; Enter elsewhere is left to the focused control.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn submit_dialog_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let in_field = self
            .shown_dialog()
            .and_then(|pending| pending.input.as_ref())
            .is_some_and(|input| input.focus_handle(cx).is_focused(window));
        if in_field {
            self.answer_dialog(window, cx);
        } else {
            cx.propagate();
        }
    }

    /// Moves the focus to the next or previous control of the dialog.
    ///
    /// # Arguments
    /// * `forward` - True for the next control.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn move_dialog_field(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self.links.modal_focus.clone();
        for _ in 0..MAX_TAB_HOPS {
            if forward {
                window.focus_next(cx);
            } else {
                window.focus_prev(cx);
            }
            if scope.contains_focused(window, cx) {
                return;
            }
        }
    }

    /// Turns the Keychain switch of the shown dialog on or off.
    ///
    /// # Arguments
    /// * `save` - The new value.
    /// * `cx` - The view's context.
    fn set_dialog_save(&mut self, save: bool, cx: &mut Context<Self>) {
        if let Some(index) = self.shown_index() {
            self.links.dialogs[index].save = save;
        }
        cx.notify();
    }

    /// Shows or hides what is typed in the shown dialog's field.
    ///
    /// # Arguments
    /// * `reveal` - True to show it.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn set_dialog_reveal(&mut self, reveal: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.shown_index() else {
            return;
        };
        let Some(old) = self.links.dialogs[index].input.clone() else {
            return;
        };
        let typed = old.read(cx).text().to_string();
        let name = self.links.dialogs[index].dialog.prompt.trim_end();
        let input = masked_input(!reveal, name, &typed, cx);
        old.update(cx, |old, cx| old.set_text("", cx));
        input.focus_handle(cx).focus(window, cx);
        self.links.dialogs[index].input = Some(input);
        self.links.dialogs[index].reveal = reveal;
        cx.notify();
    }

    /// Renders the dialog of the session in front, if one waits.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The dialog, or `None`.
    pub(super) fn render_link_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.shown_dialog()?;
        let link = self.link(pending.key)?;
        let language = cx.language();
        let theme = cx.theme().clone();
        let prompt = pending.dialog.prompt.trim_end().to_string();
        let line = |content: String, color: rustle_core::color::Rgba| {
            div()
                .text_size(px(font_size::SM))
                .text_color(color.hsla())
                .child(content)
        };
        let problem = pending
            .problem
            .clone()
            .map(|problem| line(problem, theme.status.error));
        let entity = cx.entity().downgrade();
        let (title, body, accept, content) = match &pending.dialog.action {
            Action::Ask { host, kind, note } => {
                let title = format::secret_title(
                    language,
                    *kind == SecretKind::Passphrase,
                    &link.name_of(*host),
                );
                let notes = ask_notes(PLATFORM, language, *note, pending.dialog.release);
                let label = if *note == AskNote::SavedRejected {
                    Text::ReplaceSaved
                } else {
                    Text::SaveInKeychain
                };
                let toggle = entity.clone();
                let switch = host.is_some().then(|| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::S4))
                        .child(
                            Switch::new("ssh-dialog-save", pending.save)
                                .label(cx.tr(label))
                                .on_toggle(move |checked, _, cx| {
                                    toggle
                                        .update(cx, |this, cx| this.set_dialog_save(*checked, cx))
                                        .ok();
                                }),
                        )
                        .when(pending.save, |el| {
                            el.child(line(
                                cx.tr(Text::SecretKeychainHint).to_string(),
                                theme.text.tertiary,
                            ))
                        })
                });
                let content = div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::S8))
                    .children(notes.into_iter().map(|note| line(note, theme.status.warn)))
                    .children(pending.input.clone())
                    .children(problem)
                    .children(switch)
                    .into_any_element();
                (title, prompt, Text::Connect, content)
            }
            Action::AskOther(_) => {
                let toggle = entity.clone();
                let revealed = pending.reveal;
                let content = div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::S8))
                    .children(pending.input.clone())
                    .children(problem)
                    .child(
                        Switch::new("ssh-dialog-reveal", revealed)
                            .label(cx.tr(Text::ShowAnswer))
                            .on_toggle(move |checked, window, cx| {
                                toggle
                                    .update(cx, |this, cx| {
                                        this.set_dialog_reveal(*checked, window, cx)
                                    })
                                    .ok();
                            }),
                    )
                    .child(line(
                        cx.tr(Text::NothingSaved).to_string(),
                        theme.text.tertiary,
                    ))
                    .into_any_element();
                (
                    cx.tr(Text::SshAsks).to_string(),
                    prompt,
                    Text::Continue,
                    content,
                )
            }
            Action::ConfirmHostKey(_) | Action::Confirm(_) => {
                let host_key = matches!(pending.dialog.action, Action::ConfirmHostKey(_));
                let content = div()
                    .id("ssh-dialog-text")
                    .flex()
                    .flex_col()
                    .max_h(px(320.0))
                    .overflow_y_scroll()
                    .font_family(terminal_font::FAMILY)
                    .text_size(px(font_size::SM))
                    .text_color(theme.text.primary.hsla())
                    .children(prompt.lines().map(|line| div().child(line.to_string())))
                    .into_any_element();
                let (title, accept) = if host_key {
                    (Text::HostKeyTitle, Text::TrustAndConnect)
                } else {
                    (Text::SshAsks, Text::Allow)
                };
                (cx.tr(title).to_string(), String::new(), accept, content)
            }
            Action::Release(_) | Action::Show(_) | Action::Refuse => return None,
        };
        let dismiss = entity.clone();
        let modal = Modal::new("ssh-dialog", title, body, move |window, cx| {
            dismiss
                .update(cx, |this, cx| this.cancel_dialog(window, cx))
                .ok();
        })
        .focus(self.links.modal_focus.clone())
        .content(content)
        .action(
            Button::new("ssh-dialog-cancel", cx.tr(Text::Cancel))
                .variant(ButtonVariant::Secondary)
                .on_click(cx.listener(|this, _, window, cx| this.cancel_dialog(window, cx))),
        )
        .action(
            Button::new("ssh-dialog-accept", cx.tr(accept))
                .variant(ButtonVariant::Primary)
                .on_click(cx.listener(|this, _, window, cx| this.answer_dialog(window, cx))),
        );
        Some(
            div()
                .key_context(DIALOG_CONTEXT)
                .on_action(cx.listener(|this, _: &SubmitSshDialog, window, cx| {
                    this.submit_dialog_field(window, cx)
                }))
                .on_action(cx.listener(|this, _: &NextSshField, window, cx| {
                    this.move_dialog_field(true, window, cx)
                }))
                .on_action(cx.listener(|this, _: &PreviousSshField, window, cx| {
                    this.move_dialog_field(false, window, cx)
                }))
                .child(modal)
                .into_any_element(),
        )
    }
}

/// Creates a dialog field holding a value.
///
/// # Arguments
/// * `masked` - True to hide what is typed.
/// * `name` - What screen readers call it.
/// * `value` - The starting text.
/// * `cx` - The view's context.
///
/// # Returns
/// The field.
fn masked_input(
    masked: bool,
    name: &str,
    value: &str,
    cx: &mut Context<Workspace>,
) -> Entity<TextInput> {
    let name = name.to_string();
    cx.new(|cx| {
        let input = TextInput::new("", cx).mono();
        let mut input = if masked { input.masked() } else { input };
        input.set_text(value, cx);
        input.set_name(name, cx);
        input
    })
}

fn secret_name(kind: SecretKind) -> Text {
    match kind {
        SecretKind::Passphrase => Text::Passphrase,
        SecretKind::Password => Text::AuthPassword,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use rustle_core::secret::{SecretError, SecretProblem};
    use rustle_remote::HostUid;

    use super::*;

    fn ask(host: Option<HostUid>) -> Action {
        Action::Ask {
            host,
            kind: SecretKind::Password,
            note: AskNote::None,
        }
    }

    #[test]
    fn answers_carry_the_typed_secret_and_save_only_for_a_known_host() {
        let host = Some(HostUid::from_bytes([1; 16]));
        let Ok(DialogAnswer::Reply { secret, save }) = dialog_answer(&ask(host), b"pw", true)
        else {
            panic!("expected a reply");
        };
        assert_eq!((secret.expose(), save), (b"pw".as_slice(), true));
        let Ok(DialogAnswer::Reply { save, .. }) = dialog_answer(&ask(None), b"pw", true) else {
            panic!("expected a reply");
        };
        assert!(!save);
        let Ok(DialogAnswer::Reply { save, .. }) = dialog_answer(&ask(host), b"", true) else {
            panic!("expected a reply");
        };
        assert!(!save);
        let Ok(DialogAnswer::Reply { save, .. }) =
            dialog_answer(&Action::AskOther("Code:".to_string()), b"123456", true)
        else {
            panic!("expected a reply");
        };
        assert!(!save);
        let Ok(DialogAnswer::Reply { secret, .. }) = dialog_answer(
            &Action::ConfirmHostKey("fingerprint".to_string()),
            b"",
            false,
        ) else {
            panic!("expected a reply");
        };
        assert_eq!(secret.expose(), b"yes");
        assert!(matches!(
            dialog_answer(&ask(host), b"a\nb", true),
            Err(SecretProblem::Multiline)
        ));
        assert!(matches!(
            dialog_answer(&Action::Refuse, b"", false),
            Ok(DialogAnswer::Cancel)
        ));
    }

    #[test]
    fn notes_say_why_a_saved_secret_was_not_used() {
        assert!(ask_notes(Platform::MacOs, Language::En, AskNote::None, None).is_empty());
        assert_eq!(
            ask_notes(
                Platform::MacOs,
                Language::En,
                AskNote::SavedRejected,
                Some(ReleaseFailure::Keychain(SecretError::Denied))
            ),
            [
                "Keychain: Access to the Keychain was denied".to_string(),
                "The saved one was not accepted".to_string()
            ]
        );
        assert_eq!(
            ask_notes(
                Platform::MacOs,
                Language::Es,
                AskNote::TryAgain,
                Some(ReleaseFailure::Missing)
            ),
            [
                "El secreto guardado ya no está en el Llavero".to_string(),
                "No fue aceptada — inténtalo de nuevo".to_string()
            ]
        );
        assert_eq!(
            ask_notes(
                Platform::Windows,
                Language::En,
                AskNote::None,
                Some(ReleaseFailure::Keychain(SecretError::Unavailable))
            ),
            ["Credential Manager: Credential Manager is not available"]
        );
        assert!(save_by_default(AskNote::None, true));
        assert!(save_by_default(AskNote::SavedRejected, false));
        assert!(!save_by_default(AskNote::TryAgain, false));
    }
}
