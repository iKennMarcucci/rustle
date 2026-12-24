use gpui::{
    AnyElement, App, AppContext, Context, Entity, Focusable, IntoElement, KeyBinding,
    ParentElement, SharedString, Styled, Subscription, Window, actions, div, prelude::*, px,
};
use rustle_core::format;
use rustle_core::i18n::{Language, Text, text};
use rustle_core::metrics::{font_size, spacing};
use rustle_core::platform::Platform;
use rustle_core::secret::{Secret, SecretProblem, saved_secret_problem};
use rustle_jobs::{Job, MIN_MASKED_CHARS, Trigger, ValueProblem, Variable, value_problem};
use rustle_ui::button::{Button, ButtonVariant};
use rustle_ui::input::{InputEvent, TextInput};
use rustle_ui::overlay::Modal;
use rustle_ui::state::{ToHsla, UiExt};
use rustle_ui::switch::Switch;

use super::Workspace;
use crate::jobs::center::JobCenter;
use crate::jobs::secrets::{ReadFailure, SecretChanges};
use crate::keymap::submit_key;
use crate::platform::PLATFORM;
use crate::remote::center::SecretChange;

const PLAY_CONTEXT: &str = "JobPlay";
const MAX_TAB_HOPS: usize = 128;

actions!(
    play,
    [RunPlay, SubmitPlayField, NextPlayField, PreviousPlayField]
);

struct PlayField {
    name: String,
    secret: bool,
    remember: bool,
    failure: Option<String>,
    input: Entity<TextInput>,
    _subscription: Subscription,
}

pub(super) struct PlayDialog {
    job: Job,
    fields: Vec<PlayField>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FieldNote {
    Error(String),
    Hint(String),
}

/// Gives Enter, ⌘↩ and Tab inside the run dialog.
///
/// # Arguments
/// * `platform` - The system.
///
/// # Returns
/// The bindings.
pub fn bindings(platform: Platform) -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("enter", SubmitPlayField, Some(PLAY_CONTEXT)),
        KeyBinding::new(submit_key(platform), RunPlay, Some(PLAY_CONTEXT)),
        KeyBinding::new("tab", NextPlayField, Some(PLAY_CONTEXT)),
        KeyBinding::new("shift-tab", PreviousPlayField, Some(PLAY_CONTEXT)),
    ]
}

/// Picks the value a variable's field starts with.
///
/// # Arguments
/// * `variable` - The variable.
///
/// # Returns
/// Empty for a secret, else the last value typed, else the default.
pub(super) fn starting_value(variable: &Variable) -> String {
    if variable.secret {
        return String::new();
    }
    variable
        .last
        .clone()
        .or_else(|| variable.default.clone())
        .unwrap_or_default()
}

/// Says what to show under a field.
///
/// # Arguments
/// * `platform` - The system the text is shown on.
/// * `language` - The display language.
/// * `value` - The field's text.
/// * `secret` - True for a secret variable.
/// * `remember` - True when the secret is to be kept in the Keychain.
///
/// # Returns
/// The problem with the value, else a hint for secrets, else `None`.
pub(super) fn field_note(
    platform: Platform,
    language: Language,
    value: &str,
    secret: bool,
    remember: bool,
) -> Option<FieldNote> {
    match value_problem(value) {
        Some(ValueProblem::Empty) | None => {}
        Some(problem) => return Some(FieldNote::Error(problem.message(language))),
    }
    if !secret {
        return None;
    }
    let short = !value.is_empty() && value.chars().count() < MIN_MASKED_CHARS;
    let hint = match (short, remember) {
        (true, _) => Text::ShortSecret,
        (false, true) => Text::SecretKeptHint,
        (false, false) => Text::SecretNotSaved,
    };
    Some(FieldNote::Hint(text(platform, language, hint).to_string()))
}

/// Picks the variables the run dialog asks for.
///
/// # Arguments
/// * `job` - The job.
/// * `failures` - The stored secrets that could not be read.
///
/// # Returns
/// Each variable that is not a readable stored secret, in order.
pub(super) fn asked_variables(job: &Job, failures: &[ReadFailure]) -> Vec<Variable> {
    job.variables()
        .into_iter()
        .filter(|variable| {
            let failed = failures.iter().any(|(name, _)| *name == variable.name);
            !(variable.secret && variable.stored) || failed
        })
        .collect()
}

/// Tells whether every value may be used.
///
/// # Arguments
/// * `values` - The fields' texts.
///
/// # Returns
/// True when no value is empty, too long or on several lines.
pub(super) fn values_ready<'a>(mut values: impl Iterator<Item = &'a str>) -> bool {
    values.all(|value| value_problem(value).is_none())
}

impl PlayDialog {
    /// Reads the fields' values.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// Name and value pairs, in field order.
    fn values(&self, cx: &App) -> Vec<(String, String)> {
        self.fields
            .iter()
            .map(|field| (field.name.clone(), field.input.read(cx).text().to_string()))
            .collect()
    }

    /// Tells whether the job can run with the fields as they are.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// True when every value may be used.
    fn ready(&self, cx: &App) -> bool {
        let typed = |field: &PlayField| field.input.read(cx).text();
        values_ready(self.fields.iter().map(typed))
            && self
                .fields
                .iter()
                .all(|field| self.secret_problem(field, cx).is_none())
    }

    /// Finds what keeps a typed secret from being used or remembered.
    ///
    /// # Arguments
    /// * `field` - The field.
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The problem in the display language; `None` for plain and usable values.
    fn secret_problem(&self, field: &PlayField, cx: &App) -> Option<String> {
        let value = field.input.read(cx).text();
        if !field.secret || value.is_empty() {
            return None;
        }
        if let Some(problem) = self.job.secret_problem(&field.name, value) {
            return Some(problem.message(cx.language()));
        }
        saved_secret_problem(PLATFORM, value.as_bytes())
            .filter(|problem| field.remember && *problem == SecretProblem::TooLongForWindows)
            .map(|problem| problem.message(cx.language()))
    }

    /// Lists the typed secrets to keep in the Keychain once the run starts.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// One write per secret field with Remember on.
    fn remembered_secrets(&self, cx: &App) -> SecretChanges {
        self.fields
            .iter()
            .filter(|field| field.secret && field.remember)
            .filter_map(|field| {
                let secret = Secret::from_text(field.input.read(cx).text()).ok()?;
                Some((field.name.clone(), SecretChange::Set(secret)))
            })
            .collect()
    }
}

impl Workspace {
    /// Opens the dialog that asks for a job's variables and focuses the first field to fill.
    ///
    /// # Arguments
    /// * `job` - The job.
    /// * `values` - Values typed before, kept in their fields.
    /// * `failures` - Stored secrets that could not be read, asked again with why.
    /// * `remembered` - Secrets whose Remember switch starts on.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn open_play_dialog(
        &mut self,
        job: Job,
        values: Vec<(String, String)>,
        failures: Vec<ReadFailure>,
        remembered: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let language = cx.language();
        let fields: Vec<PlayField> = asked_variables(&job, &failures)
            .into_iter()
            .map(|variable| {
                let value = values
                    .iter()
                    .find(|(name, _)| *name == variable.name)
                    .map(|(_, value)| value.clone())
                    .unwrap_or_else(|| starting_value(&variable));
                let failure = failures
                    .iter()
                    .find(|(name, _)| *name == variable.name)
                    .map(|(name, error)| {
                        format::keychain_read_problem(PLATFORM, language, name, *error)
                    });
                let secret = variable.secret;
                let remember = secret && (variable.stored || remembered.contains(&variable.name));
                let input = cx.new(|cx| {
                    let input = TextInput::new(variable.name.clone(), cx).mono();
                    let mut input = if secret { input.masked() } else { input };
                    input.set_text_selected(&value, cx);
                    input
                });
                let subscription = cx
                    .subscribe(&input, |_: &mut Workspace, _, _: &InputEvent, cx| {
                        cx.notify()
                    });
                PlayField {
                    name: variable.name,
                    secret,
                    remember,
                    failure,
                    input,
                    _subscription: subscription,
                }
            })
            .collect();
        let first = fields
            .iter()
            .find(|field| field.input.read(cx).text().is_empty())
            .or(fields.first());
        if let Some(first) = first {
            first.input.focus_handle(cx).focus(window, cx);
        }
        self.runs.play = Some(PlayDialog { job, fields });
        cx.notify();
    }

    /// Turns a secret field's Remember switch on or off.
    ///
    /// # Arguments
    /// * `name` - The variable.
    /// * `remember` - True to keep the value in the Keychain.
    /// * `cx` - The view's context.
    fn set_play_remember(&mut self, name: &str, remember: bool, cx: &mut Context<Self>) {
        if let Some(field) = self
            .runs
            .play
            .as_mut()
            .and_then(|dialog| dialog.fields.iter_mut().find(|field| field.name == name))
        {
            field.remember = remember;
        }
        cx.notify();
    }

    /// Closes the run dialog without running.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn close_play_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.runs.play = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Runs the job with the dialog's values, remembering plain ones and the secrets marked for the Keychain.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn confirm_play(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.runs.play.as_ref() else {
            return;
        };
        if !dialog.ready(cx) {
            return;
        }
        let values = dialog.values(cx);
        let secrets = dialog.remembered_secrets(cx);
        let remembered: Vec<(String, String)> = dialog
            .fields
            .iter()
            .zip(&values)
            .filter(|(field, _)| !field.secret)
            .map(|(_, value)| value.clone())
            .collect();
        let job = dialog.job.clone();
        self.runs.play = None;
        if !remembered.is_empty() {
            JobCenter::remember(cx, job.uid, remembered).detach();
        }
        self.focus_active(window, cx);
        self.run_with_secrets(job, values, Trigger::Manual, secrets, window, cx);
        cx.notify();
    }

    /// Runs on Enter in a field; Enter on a button is left to the button.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn submit_play_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let in_field = self.runs.play.as_ref().is_some_and(|dialog| {
            dialog
                .fields
                .iter()
                .any(|field| field.input.focus_handle(cx).is_focused(window))
        });
        if in_field {
            self.confirm_play(window, cx);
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
    fn move_play_field(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self.runs.modal_focus.clone();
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

    /// Renders the run dialog.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The dialog, or `None` when it is closed.
    pub(super) fn render_play_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.runs.play.as_ref()?;
        let theme = cx.theme().clone();
        let language = cx.language();
        let ready = dialog.ready(cx);
        let fields = dialog.fields.iter().enumerate().map(|(index, field)| {
            let typed = field.input.read(cx).text();
            let note = match (&field.failure, typed.is_empty()) {
                (Some(failure), true) => Some(FieldNote::Error(failure.clone())),
                _ => dialog
                    .secret_problem(field, cx)
                    .map(FieldNote::Error)
                    .or_else(|| {
                        field_note(PLATFORM, language, typed, field.secret, field.remember)
                    }),
            };
            let (line, color) = match note {
                Some(FieldNote::Error(line)) => (Some(line), theme.status.error),
                Some(FieldNote::Hint(line)) => (Some(line), theme.text.tertiary),
                None => (None, theme.text.tertiary),
            };
            let name = field.name.clone();
            let entity = cx.entity().downgrade();
            let remember = field.secret.then(|| {
                Switch::new(("job-play-remember", index), field.remember)
                    .label(cx.tr(Text::RememberInKeychain))
                    .on_toggle(move |remember, _, cx| {
                        entity
                            .update(cx, |this, cx| this.set_play_remember(&name, *remember, cx))
                            .ok();
                    })
            });
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::S4))
                .child(
                    div()
                        .text_size(px(font_size::SM))
                        .text_color(theme.text.secondary.hsla())
                        .child(field.name.clone()),
                )
                .child(field.input.clone())
                .children(line.map(|line| {
                    div()
                        .text_size(px(font_size::SM))
                        .text_color(color.hsla())
                        .child(line)
                }))
                .children(remember)
        });
        let entity = cx.entity().downgrade();
        let modal = Modal::new(
            "job-play",
            SharedString::from(format::play_title(language, &dialog.job.name)),
            cx.tr(Text::PlayBody),
            move |window, cx| {
                entity
                    .update(cx, |this, cx| this.close_play_dialog(window, cx))
                    .ok();
            },
        )
        .focus(self.runs.modal_focus.clone())
        .content(
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::S12))
                .children(fields),
        )
        .action(
            Button::new("job-play-cancel", cx.tr(Text::Cancel))
                .variant(ButtonVariant::Secondary)
                .on_click(cx.listener(|this, _, window, cx| this.close_play_dialog(window, cx))),
        )
        .action(
            Button::new("job-play-run", cx.tr(Text::RunJob))
                .variant(ButtonVariant::Primary)
                .disabled(!ready)
                .on_click(cx.listener(|this, _, window, cx| this.confirm_play(window, cx))),
        );
        Some(
            div()
                .key_context(PLAY_CONTEXT)
                .on_action(
                    cx.listener(|this, _: &RunPlay, window, cx| this.confirm_play(window, cx)),
                )
                .on_action(cx.listener(|this, _: &SubmitPlayField, window, cx| {
                    this.submit_play_field(window, cx)
                }))
                .on_action(cx.listener(|this, _: &NextPlayField, window, cx| {
                    this.move_play_field(true, window, cx)
                }))
                .on_action(cx.listener(|this, _: &PreviousPlayField, window, cx| {
                    this.move_play_field(false, window, cx)
                }))
                .child(modal)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variable(default: Option<&str>, last: Option<&str>, secret: bool) -> Variable {
        Variable {
            name: "target".to_string(),
            default: default.map(str::to_string),
            secret,
            stored: false,
            last: last.map(str::to_string),
        }
    }

    #[test]
    fn fields_start_with_the_last_value_then_the_default_and_secrets_empty() {
        assert_eq!(
            starting_value(&variable(Some("staging"), None, false)),
            "staging"
        );
        assert_eq!(
            starting_value(&variable(Some("staging"), Some("prod"), false)),
            "prod"
        );
        assert_eq!(starting_value(&variable(None, None, false)), "");
        assert_eq!(starting_value(&variable(Some("x"), Some("y"), true)), "");
    }

    #[test]
    fn run_waits_until_every_value_is_usable() {
        assert!(values_ready(["a", "b"].into_iter()));
        assert!(values_ready(std::iter::empty()));
        assert!(!values_ready(["a", ""].into_iter()));
        assert!(!values_ready(["a\nb"].into_iter()));
        let long = "x".repeat(5000);
        assert!(!values_ready([long.as_str()].into_iter()));
    }

    #[test]
    fn notes_explain_problems_and_how_secrets_are_kept() {
        assert_eq!(
            field_note(Platform::MacOs, Language::En, "", false, false),
            None
        );
        assert_eq!(
            field_note(Platform::MacOs, Language::En, "prod", false, true),
            None
        );
        assert!(matches!(
            field_note(Platform::MacOs, Language::Es, "a\nb", false, false),
            Some(FieldNote::Error(_))
        ));
        assert_eq!(
            field_note(Platform::MacOs, Language::En, "", true, false),
            Some(FieldNote::Hint("Secret · not saved".to_string()))
        );
        assert_eq!(
            field_note(Platform::MacOs, Language::Es, "abc", true, true),
            Some(FieldNote::Hint(
                "Con menos de 4 caracteres no se oculta en el registro".to_string()
            ))
        );
        assert_eq!(
            field_note(Platform::MacOs, Language::En, "abcd", true, false),
            Some(FieldNote::Hint("Secret · not saved".to_string()))
        );
        assert_eq!(
            field_note(Platform::MacOs, Language::En, "abcd", true, true),
            Some(FieldNote::Hint(
                "Kept in your Keychain; runs use it without asking.".to_string()
            ))
        );
    }

    #[test]
    fn the_dialog_skips_stored_secrets_unless_they_could_not_be_read() {
        let job = Job {
            uid: rustle_jobs::JobUid::from_bytes([1; 16]),
            name: "Deploy".to_string(),
            description: String::new(),
            shell: None,
            steps: vec![rustle_jobs::Step::new(
                "deploy {{target}} {{token}} {{key}}",
            )],
            variables: Vec::new(),
            env: Vec::new(),
            cwd: String::new(),
            mode: rustle_jobs::Mode::Visible,
            schedule: rustle_jobs::Schedule::Off,
            created_ms: 0,
            updated_ms: 0,
        };
        let job = Job {
            variables: vec![
                Variable::named("target"),
                Variable {
                    secret: true,
                    stored: true,
                    ..Variable::named("token")
                },
                Variable {
                    secret: true,
                    ..Variable::named("key")
                },
            ],
            ..job
        };
        let names = |variables: Vec<Variable>| -> Vec<String> {
            variables
                .into_iter()
                .map(|variable| variable.name)
                .collect()
        };
        assert_eq!(names(asked_variables(&job, &[])), ["target", "key"]);
        let failed = vec![("token".to_string(), None)];
        assert_eq!(
            names(asked_variables(&job, &failed)),
            ["target", "token", "key"]
        );
    }
}
