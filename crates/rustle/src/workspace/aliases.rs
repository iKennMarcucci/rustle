use std::path::Path;

use gpui::{
    AnyElement, App, AppContext, ClickEvent, ClipboardItem, Context, Entity, FocusHandle,
    Focusable, FontWeight, IntoElement, KeyBinding, MouseButton, MouseDownEvent, ParentElement,
    Pixels, Point, Role, ScrollHandle, Styled, Subscription, Window, actions, div, prelude::*, px,
};
use rustle_alias::{
    Alias, AliasShell, Managed, Problem, SaveError, aliases_of, delete, description_problem,
    name_problem, name_problem_in, save, value_problem, value_problem_in,
};
use rustle_core::dirs::AppDirs;
use rustle_core::format;
use rustle_core::i18n::{Language, Text, text};
use rustle_core::metrics::{font_size, font_weight, size, spacing};
use rustle_core::platform::Platform;
use rustle_shell::{ShellCatalog, ShellProfile};
use rustle_store::FileAliasFs;
use rustle_ui::button::{Button, ButtonSize, ButtonVariant, IconButton};
use rustle_ui::field::{Field, FieldMessage};
use rustle_ui::icon::{Icon, IconView};
use rustle_ui::input::{InputEvent, TextInput};
use rustle_ui::list::ListRow;
use rustle_ui::overlay::{MenuEntry, Modal, PopoverMenu, ToastKind};
use rustle_ui::state::{ToHsla, UiExt};
use rustle_ui::switch::Switch;

use super::Workspace;
use super::history::{fold_header, folded_contains, section};
use super::rc::{RcPanel, read_user_rc, should_offer};
use crate::aliases::{AliasBook, BookError, RcEntry, alias_shell, in_file, with_windows_aliases};
use crate::platform::{PLATFORM, app_dirs};
use crate::shells::{Shells, shell_catalog};

const FORM_CONTEXT: &str = "AliasForm";
const FOLD_AT: usize = 20;
const CMD: &str = "cmd";

actions!(aliases, [SaveAlias, CancelAlias, NextField, PreviousField]);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AliasRow {
    Managed(String),
    Shell(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AliasConfirm {
    Delete(String),
    Discard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    Save {
        previous: Option<String>,
        alias: Alias,
    },
    Delete(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Note {
    Problem(Problem),
    HidesCommand,
    ReplacesShellAlias,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FormField {
    Name,
    Command,
    Description,
}

impl FormField {
    /// Gives the label above the field, which is also its name for screen readers, and the example inside it.
    ///
    /// # Returns
    /// The label and the example.
    fn texts(self) -> (Text, Text) {
        match self {
            FormField::Name => (Text::Name, Text::AliasNamePlaceholder),
            FormField::Command => (Text::Command, Text::AliasCommandPlaceholder),
            FormField::Description => (Text::Description, Text::DescriptionPlaceholder),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FormNotes {
    name: Option<Note>,
    command: Option<Note>,
    description: Option<Note>,
    shells: Option<Note>,
}

impl FormNotes {
    /// Tells whether nothing keeps the alias from being saved.
    ///
    /// # Returns
    /// True when no field has an error; hints do not count.
    fn can_save(&self) -> bool {
        [&self.name, &self.command, &self.description, &self.shells]
            .iter()
            .all(|note| !matches!(note, Some(Note::Problem(_))))
    }
}

struct Failure {
    change: Change,
    message: String,
}

struct AliasForm {
    previous: Option<Alias>,
    name: Entity<TextInput>,
    command: Entity<TextInput>,
    description: Entity<TextInput>,
    shells: Vec<AliasShell>,
    name_edited: bool,
    command_edited: bool,
    tried: bool,
    _subscriptions: Vec<Subscription>,
}

impl AliasForm {
    /// Returns the inputs in Tab order.
    ///
    /// # Returns
    /// Name, command and description.
    fn inputs(&self) -> [&Entity<TextInput>; 3] {
        [&self.name, &self.command, &self.description]
    }

    /// Builds the alias the form describes.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The alias, with the name and description trimmed and the command kept as typed.
    fn draft(&self, cx: &App) -> Alias {
        Alias::new(
            self.name.read(cx).text().trim(),
            self.command.read(cx).text(),
            Some(self.description.read(cx).text()),
        )
        .in_shells(&self.shells)
    }

    /// Tells whether the form differs from what it opened with.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// True when closing it would lose typing.
    fn dirty(&self, cx: &App) -> bool {
        let draft = self.draft(cx);
        match &self.previous {
            Some(previous) => draft != *previous,
            None => {
                !draft.name.is_empty() || !draft.value.is_empty() || draft.description.is_some()
            }
        }
    }
}

pub(super) struct AliasTab {
    form: Option<AliasForm>,
    row_menu: Option<(AliasRow, Point<Pixels>)>,
    confirm: Option<AliasConfirm>,
    modal_focus: FocusHandle,
    shell_open: Option<bool>,
    failure: Option<Failure>,
    saving: bool,
    retired: Vec<Alias>,
    rc: RcPanel,
    rc_scroll: ScrollHandle,
}

impl AliasTab {
    /// Creates the Alias tab state with the list showing.
    ///
    /// # Arguments
    /// * `modal_focus` - The handle confirmations focus to receive Escape.
    ///
    /// # Returns
    /// No form, menu or confirmation open.
    pub(super) fn new(modal_focus: FocusHandle) -> Self {
        Self {
            form: None,
            row_menu: None,
            confirm: None,
            modal_focus,
            shell_open: None,
            failure: None,
            saving: false,
            retired: Vec::new(),
            rc: RcPanel::default(),
            rc_scroll: ScrollHandle::new(),
        }
    }

    /// Returns how far the dialog of the startup files is scrolled.
    ///
    /// # Returns
    /// A clone of the handle.
    pub(super) fn rc_scroll(&self) -> ScrollHandle {
        self.rc_scroll.clone()
    }

    /// Returns the startup files and the dialog that edits them.
    ///
    /// # Returns
    /// The panel.
    pub(super) fn rc(&self) -> &RcPanel {
        &self.rc
    }

    /// Returns the startup files and the dialog that edits them, to change.
    ///
    /// # Returns
    /// The panel.
    pub(super) fn rc_mut(&mut self) -> &mut RcPanel {
        &mut self.rc
    }

    /// Returns the handle the tab's dialogs focus to receive Escape.
    ///
    /// # Returns
    /// A clone of the handle.
    pub(super) fn modal_focus(&self) -> FocusHandle {
        self.modal_focus.clone()
    }

    /// Focuses the dialogs' handle so Escape reaches the open dialog.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn focus_modal(&self, window: &mut Window, cx: &mut App) {
        self.modal_focus.focus(window, cx);
    }

    /// Tells whether the form replaces the list.
    ///
    /// # Returns
    /// True while an alias is created or edited.
    pub(super) fn editing(&self) -> bool {
        self.form.is_some()
    }

    /// Returns the focus handle of the open form's name field.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The handle, or `None` without a form.
    pub(super) fn name_focus(&self, cx: &App) -> Option<FocusHandle> {
        self.form.as_ref().map(|form| form.name.focus_handle(cx))
    }
}

/// Gives Enter, Escape and Tab inside the alias form; on Windows Tab goes round every control instead.
///
/// # Arguments
/// * `platform` - The system.
///
/// # Returns
/// The bindings.
pub fn bindings(platform: Platform) -> Vec<KeyBinding> {
    let mut bindings = vec![
        KeyBinding::new("enter", SaveAlias, Some(FORM_CONTEXT)),
        KeyBinding::new("escape", CancelAlias, Some(FORM_CONTEXT)),
    ];
    if platform == Platform::MacOs {
        bindings.extend([
            KeyBinding::new("tab", NextField, Some(FORM_CONTEXT)),
            KeyBinding::new("shift-tab", PreviousField, Some(FORM_CONTEXT)),
        ]);
    }
    bindings
}

/// Checks the name typed in the form.
///
/// # Arguments
/// * `name` - The trimmed name.
/// * `previous` - The name being edited, or `None` for a new alias.
/// * `managed` - The aliases Rustle manages.
/// * `shell` - The aliases the focused shell reports.
/// * `names_command` - True when the shell already runs a command, builtin or function by that name.
///
/// # Returns
/// An error, a hint, or `None`.
pub(super) fn name_note(
    name: &str,
    previous: Option<&str>,
    managed: &[Alias],
    shell: &[(String, String)],
    names_command: bool,
) -> Option<Note> {
    if let Some(problem) = name_problem(name) {
        return Some(Note::Problem(problem));
    }
    if managed
        .iter()
        .any(|alias| alias.name == name && Some(alias.name.as_str()) != previous)
    {
        return Some(Note::Problem(Problem::Duplicate));
    }
    let managed_name = managed.iter().any(|alias| alias.name == name);
    if !managed_name && shell.iter().any(|(shell_name, _)| shell_name == name) {
        return Some(Note::ReplacesShellAlias);
    }
    names_command.then_some(Note::HidesCommand)
}

/// Checks the name typed in the form of Windows, where an alias is for some shells only.
///
/// # Arguments
/// * `draft` - The alias as typed.
/// * `previous` - The name being edited, or `None` for a new alias.
/// * `managed` - The aliases Rustle manages.
/// * `focused` - The shell of the focused session.
/// * `reported` - The aliases that shell reports.
/// * `names_command` - True when that shell already runs a command, builtin or function by that name.
///
/// # Returns
/// An error, a hint about the focused shell when the alias is for it, or `None`.
pub(super) fn marked_name_note(
    draft: &Alias,
    previous: Option<&str>,
    managed: &[Alias],
    focused: Option<AliasShell>,
    reported: &[(String, String)],
    names_command: bool,
) -> Option<Note> {
    if let Some(problem) = name_problem_in(&draft.name, &draft.shells) {
        return Some(Note::Problem(problem));
    }
    let mut others = managed
        .iter()
        .filter(|alias| Some(alias.name.as_str()) != previous);
    if others.any(|alias| alias.clashes_with(draft)) {
        return Some(Note::Problem(Problem::Duplicate));
    }
    let shell = focused.filter(|shell| draft.shells.contains(shell))?;
    let same = |name: &str| shell.same_name(name, &draft.name);
    let here = aliases_of(managed, Some(shell));
    if here.iter().any(|alias| same(&alias.name)) {
        return None;
    }
    if reported.iter().any(|(name, _)| same(name)) {
        return Some(Note::ReplacesShellAlias);
    }
    names_command.then_some(Note::HidesCommand)
}

/// Hides the "empty" errors until the user has typed in the field or tried to save.
///
/// # Arguments
/// * `note` - The field's note.
/// * `shown` - True once empty errors may show.
///
/// # Returns
/// The note to show.
pub(super) fn visible_note(note: Option<Note>, shown: bool) -> Option<Note> {
    match note {
        Some(Note::Problem(Problem::EmptyName | Problem::EmptyValue)) if !shown => None,
        other => other,
    }
}

/// Describes a problem with an alias in the user's language.
///
/// # Arguments
/// * `language` - The display language.
/// * `problem` - The problem.
///
/// # Returns
/// The message.
pub(super) fn problem_text(language: Language, problem: &Problem) -> String {
    let key = match problem {
        Problem::BadCharacter(character) => {
            return format::alias_bad_character(language, *character);
        }
        Problem::BadStart(character) => return format::alias_bad_start(language, *character),
        Problem::EmptyName => Text::AliasEmptyName,
        Problem::NameTooLong => Text::AliasNameTooLong,
        Problem::ReservedWord => Text::AliasReservedWord,
        Problem::Duplicate => Text::AliasDuplicate,
        Problem::EmptyValue => Text::AliasEmptyCommand,
        Problem::ValueTooLong => Text::AliasCommandTooLong,
        Problem::MultilineValue | Problem::MultilineDescription => Text::AliasOneLine,
        Problem::DescriptionTooLong => Text::AliasDescriptionTooLong,
        Problem::NoShell => Text::AliasNoShell,
        Problem::Unusable(shell) => {
            return format::alias_unusable(language, shell_label(language, *shell));
        }
        Problem::Unfinished(shell) => {
            return format::alias_unfinished(language, shell_label(language, *shell));
        }
    };
    text(PLATFORM, language, key).to_string()
}

/// Names a shell the way the form lists it.
///
/// # Arguments
/// * `language` - The display language.
/// * `shell` - The shell; both PowerShells are one.
///
/// # Returns
/// The name.
fn shell_label(language: Language, shell: AliasShell) -> &'static str {
    match shell {
        AliasShell::PowerShell => "PowerShell",
        AliasShell::CommandPrompt => text(PLATFORM, language, Text::CommandPrompt),
        AliasShell::GitBash => "Git Bash",
    }
}

/// Picks the shell to use an alias in.
///
/// # Arguments
/// * `catalog` - The shells of this computer.
/// * `has_it` - Tells whether a shell has the alias.
///
/// # Returns
/// The preferred shell, else the first other one that has it, or `None` when no shell does.
fn shell_with(
    catalog: &ShellCatalog,
    has_it: impl Fn(&ShellProfile) -> bool,
) -> Option<ShellProfile> {
    let others = catalog.shells().iter().cloned();
    std::iter::once(catalog.preferred())
        .chain(others)
        .find(has_it)
}

/// Explains why no shell of this computer has an alias.
///
/// # Arguments
/// * `language` - The display language.
/// * `alias` - The alias.
///
/// # Returns
/// Its first problem, or the shells that are missing.
fn unplayable_text(language: Language, alias: &Alias) -> String {
    let problems = alias.shell_problems();
    let shells: Vec<&str> = alias
        .shells
        .iter()
        .map(|shell| shell_label(language, *shell))
        .collect();
    problems.first().map_or_else(
        || format::alias_shell_missing(language, &shells.join(", ")),
        |problem| problem_text(language, problem),
    )
}

/// Turns a note into the line under a field.
///
/// # Arguments
/// * `language` - The display language.
/// * `note` - The note.
/// * `name` - The trimmed name, quoted by the hints.
///
/// # Returns
/// An error or a hint.
fn note_message(language: Language, note: &Note, name: &str) -> FieldMessage {
    match note {
        Note::Problem(problem) => FieldMessage::Error(problem_text(language, problem).into()),
        Note::HidesCommand => {
            FieldMessage::Hint(format::alias_hides_command(language, name).into())
        }
        Note::ReplacesShellAlias => {
            FieldMessage::Hint(format::alias_replaces_shell_alias(language, name).into())
        }
    }
}

/// Picks the managed aliases that pass the search.
///
/// # Arguments
/// * `aliases` - The managed aliases, in file order.
/// * `query` - The trimmed search text.
///
/// # Returns
/// The aliases whose name, command or description contains the query.
pub(super) fn managed_matches<'a>(aliases: &'a [Alias], query: &str) -> Vec<&'a Alias> {
    aliases
        .iter()
        .filter(|alias| {
            folded_contains(&alias.name, query)
                || folded_contains(&alias.value, query)
                || alias
                    .description
                    .as_deref()
                    .is_some_and(|description| folded_contains(description, query))
        })
        .collect()
}

/// Picks the shell's own aliases that Rustle does not manage and that pass the search.
///
/// # Arguments
/// * `shell` - The aliases the shell reports.
/// * `managed` - The aliases Rustle manages.
/// * `retired` - Aliases Rustle removed, which the shell keeps until its next prompt.
/// * `query` - The trimmed search text.
///
/// # Returns
/// Name and command pairs sorted by name.
pub(super) fn shell_matches<'a>(
    shell: &'a [(String, String)],
    managed: &[Alias],
    retired: &[Alias],
    query: &str,
) -> Vec<&'a (String, String)> {
    let mut rows: Vec<&(String, String)> = shell
        .iter()
        .filter(|(name, value)| {
            !managed.iter().any(|alias| &alias.name == name)
                && !retired
                    .iter()
                    .any(|alias| &alias.name == name && &alias.value == value)
                && (folded_contains(name, query) || folded_contains(value, query))
        })
        .collect();
    rows.sort_by(|left, right| left.0.cmp(&right.0));
    rows
}

/// Tells whether a read-only section that folds is open.
///
/// # Arguments
/// * `choice` - What the user last chose, if anything.
/// * `count` - How many rows it holds.
/// * `searching` - True while the search has text.
///
/// # Returns
/// Open while searching, else the user's choice, else open up to 20 entries.
pub(super) fn section_open(choice: Option<bool>, count: usize, searching: bool) -> bool {
    searching || choice.unwrap_or(count <= FOLD_AT)
}

/// Returns what play types into the editor.
///
/// # Arguments
/// * `name` - The alias name.
///
/// # Returns
/// The name and a space, ready for arguments.
pub(super) fn play_text(name: &str) -> String {
    format!("{name} ")
}

/// Writes a change to the alias file.
///
/// # Arguments
/// * `change` - The save or delete.
/// * `home` - The home folder.
///
/// # Returns
/// The managed aliases as the file holds them afterwards.
///
/// # Errors
/// Returns the problems with the alias, or why the file could not be read or written.
fn run_change(change: &Change, home: &Path) -> Result<Managed, SaveError> {
    let file = match change {
        Change::Save { previous, alias } => {
            save(&FileAliasFs, home, previous.as_deref(), alias.clone())?
        }
        Change::Delete(name) => delete(&FileAliasFs, home, name).map_err(SaveError::Fs)?,
    };
    Ok(in_file(file))
}

/// Makes a change the way this system keeps its aliases.
///
/// # Arguments
/// * `change` - The save or delete.
/// * `dirs` - Rustle's folders.
///
/// # Returns
/// The managed aliases afterwards.
///
/// # Errors
/// Returns the problems with the alias, or why a file could not be read or written.
fn change_aliases(change: &Change, dirs: &AppDirs) -> Result<Managed, SaveError> {
    match PLATFORM {
        Platform::MacOs => run_change(change, &dirs.settings_home),
        Platform::Windows => with_windows_aliases(dirs, |book| match change {
            Change::Save { previous, alias } => book.save(previous.as_deref(), alias),
            Change::Delete(name) => book.delete(name).map_err(SaveError::Fs),
        }),
    }
}

impl Workspace {
    /// Returns which shell of the alias form the focused session runs.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The shell, or `None` without a session and on macOS.
    fn focused_alias_shell(&self, cx: &App) -> Option<AliasShell> {
        alias_shell(self.active_pane()?.read(cx).shell())
    }

    /// Returns the aliases the focused pane's shell reported at its last prompt.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// Name and command pairs, empty without an integrated shell.
    fn focused_shell_aliases(&self, cx: &App) -> Vec<(String, String)> {
        self.active_pane()
            .map(|pane| pane.read(cx).shell_aliases())
            .unwrap_or_default()
    }

    /// Opens the alias form in place of the list.
    ///
    /// # Arguments
    /// * `previous` - The alias to edit, or `None` for a new one.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn open_alias_form(
        &mut self,
        previous: Option<Alias>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = previous.clone().unwrap_or_else(|| Alias::new("", "", None));
        let make = |field: FormField, value: &str, cx: &mut Context<Self>| {
            let (label, example) = field.texts();
            let (label, example) = (cx.tr(label), cx.tr(example));
            cx.new(|cx| {
                let input = TextInput::new(example, cx);
                let mut input = match field {
                    FormField::Name | FormField::Command => input.mono(),
                    FormField::Description => input,
                };
                input.set_text(value, cx);
                input.set_name(label, cx);
                input
            })
        };
        let name = make(FormField::Name, &initial.name, cx);
        let command = make(FormField::Command, &initial.value, cx);
        let note = initial.description.as_deref().unwrap_or_default();
        let description = make(FormField::Description, note, cx);
        let subscriptions = [
            (&name, FormField::Name),
            (&command, FormField::Command),
            (&description, FormField::Description),
        ]
        .into_iter()
        .map(|(input, field)| {
            cx.subscribe(input, move |this: &mut Self, _, _: &InputEvent, cx| {
                this.alias_input_changed(field, cx)
            })
        })
        .collect();
        name.focus_handle(cx).focus(window, cx);
        let shells = match (&previous, cx.platform()) {
            (Some(alias), _) => alias.shells.clone(),
            (None, Platform::MacOs) => Vec::new(),
            (None, Platform::Windows) => {
                let focused = self.focused_alias_shell(cx);
                vec![focused.unwrap_or(AliasShell::PowerShell)]
            }
        };
        self.aliases.form = Some(AliasForm {
            previous,
            name,
            command,
            description,
            shells,
            name_edited: false,
            command_edited: false,
            tried: false,
            _subscriptions: subscriptions,
        });
        self.aliases.failure = None;
        self.aliases.row_menu = None;
        self.refresh_invalid(cx);
        cx.notify();
    }

    /// Records which field changed and updates the error states.
    ///
    /// # Arguments
    /// * `field` - The field the user typed in.
    /// * `cx` - The view's context.
    fn alias_input_changed(&mut self, field: FormField, cx: &mut Context<Self>) {
        let Some(form) = self.aliases.form.as_mut() else {
            return;
        };
        match field {
            FormField::Name => form.name_edited = true,
            FormField::Command => form.command_edited = true,
            FormField::Description => {}
        }
        self.refresh_invalid(cx);
        cx.notify();
    }

    /// Marks the alias of the open form for a shell, or takes the mark away.
    ///
    /// # Arguments
    /// * `shell` - The shell.
    /// * `on` - Whether the alias is for it.
    /// * `cx` - The view's context.
    fn set_alias_shell(&mut self, shell: AliasShell, on: bool, cx: &mut Context<Self>) {
        let Some(form) = self.aliases.form.as_mut() else {
            return;
        };
        form.shells.retain(|other| *other != shell);
        if on {
            form.shells.push(shell);
        }
        self.refresh_invalid(cx);
        cx.notify();
    }

    /// Computes the notes of every field of the open form.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The notes before hiding empty errors, or `None` without a form.
    fn form_notes(&self, cx: &App) -> Option<FormNotes> {
        let form = self.aliases.form.as_ref()?;
        let draft = form.draft(cx);
        let managed = AliasBook::aliases(cx);
        let shell = self.focused_shell_aliases(cx);
        let names_command = self
            .active_pane()
            .is_some_and(|pane| pane.read(cx).names_command(&draft.name));
        let previous = form.previous.as_ref().map(|alias| alias.name.as_str());
        let description = draft
            .description
            .as_deref()
            .and_then(description_problem)
            .map(Note::Problem);
        Some(match cx.platform() {
            Platform::MacOs => FormNotes {
                name: name_note(&draft.name, previous, &managed, &shell, names_command),
                command: value_problem(&draft.value).map(Note::Problem),
                description,
                shells: None,
            },
            Platform::Windows => FormNotes {
                name: marked_name_note(
                    &draft,
                    previous,
                    &managed,
                    self.focused_alias_shell(cx),
                    &shell,
                    names_command,
                ),
                command: value_problem_in(&draft.value, &draft.shells).map(Note::Problem),
                description,
                shells: draft
                    .shells
                    .is_empty()
                    .then_some(Note::Problem(Problem::NoShell)),
            },
        })
    }

    /// Returns the notes the form shows, with empty errors hidden until they matter.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The visible notes, or `None` without a form.
    fn shown_notes(&self, cx: &App) -> Option<FormNotes> {
        let form = self.aliases.form.as_ref()?;
        let notes = self.form_notes(cx)?;
        Some(FormNotes {
            name: visible_note(notes.name, form.name_edited || form.tried),
            command: visible_note(notes.command, form.command_edited || form.tried),
            description: notes.description,
            shells: notes.shells,
        })
    }

    /// Draws each input of the form in the error color while its error shows.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn refresh_invalid(&mut self, cx: &mut Context<Self>) {
        let Some(notes) = self.shown_notes(cx) else {
            return;
        };
        let Some(form) = self.aliases.form.as_ref() else {
            return;
        };
        let pairs = [
            (form.name.clone(), notes.name),
            (form.command.clone(), notes.command),
            (form.description.clone(), notes.description),
        ];
        for (input, note) in pairs {
            let invalid = matches!(note, Some(Note::Problem(_)));
            input.update(cx, |input, cx| input.set_invalid(invalid, cx));
        }
    }

    /// Saves the form when nothing is wrong with it.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn save_alias_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.aliases.form.as_mut() else {
            return;
        };
        form.tried = true;
        self.refresh_invalid(cx);
        cx.notify();
        let ready = self.form_notes(cx).is_some_and(|notes| notes.can_save());
        let Some(form) = self.aliases.form.as_ref() else {
            return;
        };
        if !ready || self.aliases.saving {
            return;
        }
        let change = Change::Save {
            previous: form.previous.as_ref().map(|alias| alias.name.clone()),
            alias: form.draft(cx),
        };
        self.apply_alias_change(change, window, cx);
    }

    /// Saves the alias on Enter; on Windows, Enter on a button presses it.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn submit_alias_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typing = self.aliases.form.as_ref().is_some_and(|form| {
            let mut fields = form.inputs().into_iter();
            fields.any(|input| input.focus_handle(cx).is_focused(window))
        });
        if typing || cx.platform() == Platform::MacOs {
            self.save_alias_form(window, cx);
        } else {
            cx.propagate();
        }
    }

    /// Closes the form, asking first when it holds changes.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn cancel_alias_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dirty = self
            .aliases
            .form
            .as_ref()
            .is_some_and(|form| form.dirty(cx));
        if dirty {
            self.ask_alias(AliasConfirm::Discard, window, cx);
        } else {
            self.close_alias_form(window, cx);
        }
    }

    /// Closes the form and gives the terminal its focus back.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn close_alias_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.aliases.form = None;
        self.aliases.failure = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Moves the focus to the next or previous field of the form.
    ///
    /// # Arguments
    /// * `forward` - True for the next field.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn move_field(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.aliases.form.as_ref() else {
            return;
        };
        let handles = form.inputs().map(|input| input.focus_handle(cx));
        let current = handles
            .iter()
            .position(|handle| handle.is_focused(window))
            .unwrap_or(0);
        let next = if forward {
            (current + 1) % handles.len()
        } else {
            (current + handles.len() - 1) % handles.len()
        };
        handles[next].focus(window, cx);
    }

    /// Writes a save or a delete off the main thread, then updates every pane.
    ///
    /// # Arguments
    /// * `change` - The save or delete.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn apply_alias_change(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        self.aliases.saving = true;
        let dirs = app_dirs();
        let job = change.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (result, rc) = cx
                .background_executor()
                .spawn(async move { (change_aliases(&job, &dirs), read_user_rc()) })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.alias_change_done(change, result, rc, window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Shows what a save or delete did.
    ///
    /// # Arguments
    /// * `change` - The save or delete.
    /// * `result` - The aliases afterwards, or the error.
    /// * `rc` - The startup files read after the write.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn alias_change_done(
        &mut self,
        change: Change,
        result: Result<Managed, SaveError>,
        rc: Vec<RcEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.aliases.saving = false;
        self.aliases.rc.set_entries(rc);
        match result {
            Ok(managed) => {
                let before = AliasBook::aliases(cx);
                let aliases = &managed.aliases;
                let offer = matches!(change, Change::Save { .. })
                    && self.aliases.rc.can_change()
                    && should_offer(before.len(), aliases, self.aliases.rc.entries());
                self.aliases.retired.extend(
                    before
                        .iter()
                        .filter(|old| !aliases.iter().any(|alias| alias.name == old.name))
                        .cloned(),
                );
                AliasBook::set(cx, managed);
                self.aliases.failure = None;
                if self.aliases.form.is_some() {
                    self.close_alias_form(window, cx);
                }
                if offer {
                    self.open_rc_dialog(true, window, cx);
                }
            }
            Err(SaveError::Invalid(problems)) => {
                AliasBook::reload(cx);
                let language = cx.language();
                if let Some(problem) = problems.first() {
                    let message = problem_text(language, problem);
                    self.toasts
                        .update(cx, |toasts, cx| toasts.push(ToastKind::Error, message, cx));
                }
            }
            Err(SaveError::Fs(error)) => {
                let message = cx.tr(Text::AliasSaveFailed);
                self.toasts
                    .update(cx, |toasts, cx| toasts.push(ToastKind::Error, message, cx));
                self.aliases.failure = Some(Failure {
                    change,
                    message: error.message,
                });
            }
        }
        self.refresh_invalid(cx);
        cx.notify();
    }

    /// Types an alias into the focused terminal, or into a new session of a shell that has it when that one is busy or does not.
    ///
    /// # Arguments
    /// * `name` - The alias name.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn play_alias(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = play_text(name);
        let managed = AliasBook::aliases(cx);
        let alias = managed.iter().find(|alias| alias.name == name).cloned();
        let played = alias.clone();
        let has_it = move |shell: &ShellProfile| match (&alias, alias_shell(shell)) {
            (Some(alias), Some(shell)) => alias.works_in(shell),
            _ => true,
        };
        if let Some(pane) = self.active_pane().cloned()
            && has_it(pane.read(cx).shell())
            && pane.update(cx, |pane, cx| pane.type_command(&text, window, cx))
        {
            return;
        }
        let type_it = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(shell) = shell_with(&shell_catalog(cx), has_it) {
                this.open_session(shell, false, window, cx);
                if let Some(pane) = this.active_pane().cloned() {
                    pane.update(cx, |pane, _| pane.type_when_ready(&text));
                }
            } else if let Some(alias) = played {
                let message = unplayable_text(cx.language(), &alias);
                this.toasts
                    .update(cx, |toasts, cx| toasts.push(ToastKind::Error, message, cx));
            }
        };
        Shells::refresh(cx);
        self.with_shells(type_it, window, cx);
    }

    /// Copies a command to the clipboard.
    ///
    /// # Arguments
    /// * `command` - The command.
    /// * `cx` - The view's context.
    fn copy_alias_command(&mut self, command: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(command.to_string()));
        let message = cx.tr(Text::Copied);
        self.toasts.update(cx, |toasts, cx| {
            toasts.push(ToastKind::Success, message, cx)
        });
    }

    /// Opens the menu of an alias row.
    ///
    /// # Arguments
    /// * `row` - The alias.
    /// * `position` - Where the menu opens, in window coordinates.
    /// * `cx` - The view's context.
    fn open_alias_menu(&mut self, row: AliasRow, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.aliases.row_menu = Some((row, position));
        cx.notify();
    }

    /// Opens a confirmation about aliases.
    ///
    /// # Arguments
    /// * `confirm` - What would happen.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn ask_alias(&mut self, confirm: AliasConfirm, window: &mut Window, cx: &mut Context<Self>) {
        self.aliases.confirm = Some(confirm);
        self.aliases.modal_focus.focus(window, cx);
        cx.notify();
    }

    /// Closes the alias confirmation without doing anything.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn dismiss_alias_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.aliases.confirm = None;
        match self.aliases.form.as_ref() {
            Some(form) => form.name.focus_handle(cx).focus(window, cx),
            None => self.focus_active(window, cx),
        }
        cx.notify();
    }

    /// Does what the alias confirmation asked about.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn accept_alias_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.aliases.confirm.take() else {
            return;
        };
        match confirm {
            AliasConfirm::Delete(name) => {
                self.apply_alias_change(Change::Delete(name), window, cx);
                match self.aliases.form.as_ref() {
                    Some(form) => form.name.focus_handle(cx).focus(window, cx),
                    None => self.focus_active(window, cx),
                }
            }
            AliasConfirm::Discard => self.close_alias_form(window, cx),
        }
        cx.notify();
    }

    /// Runs the change that failed again.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn retry_alias_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.aliases.saving {
            return;
        }
        if let Some(failure) = self.aliases.failure.take() {
            self.apply_alias_change(failure.change, window, cx);
        }
        cx.notify();
    }

    /// Lists the actions of an alias row.
    ///
    /// # Arguments
    /// * `row` - The alias.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// Type, edit, copy and delete for Rustle's aliases; type and copy for the shell's.
    fn alias_entries(&self, row: &AliasRow, cx: &Context<Self>) -> Vec<MenuEntry> {
        match row {
            AliasRow::Managed(name) => {
                let Some(alias) = AliasBook::aliases(cx)
                    .iter()
                    .find(|alias| &alias.name == name)
                    .cloned()
                else {
                    return Vec::new();
                };
                let (play, edit, copy, remove) = (
                    alias.name.clone(),
                    alias.clone(),
                    alias.value.clone(),
                    alias.name,
                );
                vec![
                    MenuEntry::Action(self.menu_action(
                        cx.tr(Text::TypeInTerminal),
                        Icon::Play,
                        cx,
                        move |this, window, cx| this.play_alias(&play, window, cx),
                    )),
                    MenuEntry::Action(self.menu_action(
                        cx.tr(Text::Edit),
                        Icon::Pencil,
                        cx,
                        move |this, window, cx| {
                            this.open_alias_form(Some(edit.clone()), window, cx)
                        },
                    )),
                    MenuEntry::Action(self.menu_action(
                        cx.tr(Text::CopyCommand),
                        Icon::Copy,
                        cx,
                        move |this, _, cx| this.copy_alias_command(&copy, cx),
                    )),
                    MenuEntry::Separator,
                    MenuEntry::Action(self.menu_action(
                        cx.tr(Text::Delete),
                        Icon::Trash,
                        cx,
                        move |this, window, cx| {
                            this.ask_alias(AliasConfirm::Delete(remove.clone()), window, cx)
                        },
                    )),
                ]
            }
            AliasRow::Shell(name) => {
                let Some((_, value)) = self
                    .focused_shell_aliases(cx)
                    .into_iter()
                    .find(|(shell_name, _)| shell_name == name)
                else {
                    return Vec::new();
                };
                let play = name.clone();
                vec![
                    MenuEntry::Action(self.menu_action(
                        cx.tr(Text::TypeInTerminal),
                        Icon::Play,
                        cx,
                        move |this, window, cx| this.play_alias(&play, window, cx),
                    )),
                    MenuEntry::Action(self.menu_action(
                        cx.tr(Text::CopyCommand),
                        Icon::Copy,
                        cx,
                        move |this, _, cx| this.copy_alias_command(&value, cx),
                    )),
                ]
            }
        }
    }

    /// Renders the alias menu and confirmation over the window.
    ///
    /// # Arguments
    /// * `height` - The window's height.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The overlays that are open.
    pub(super) fn render_alias_overlays(
        &mut self,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        if let Some((row, position)) = self.aliases.row_menu.clone() {
            let entries = self.alias_entries(&row, cx);
            let entity = cx.entity().downgrade();
            overlays.push(
                PopoverMenu::new("alias-row-menu", entries, move |_, cx| {
                    entity
                        .update(cx, |this, cx| {
                            this.aliases.row_menu = None;
                            cx.notify();
                        })
                        .ok();
                })
                .label(cx.tr(Text::AliasOptions))
                .at(position)
                .into_any_element(),
            );
        }
        if let Some(confirm) = self.aliases.confirm.clone() {
            overlays.push(self.render_alias_confirm(&confirm, cx));
        }
        overlays.extend(self.render_rc_dialog(height, cx));
        overlays
    }

    /// Renders an alias confirmation dialog.
    ///
    /// # Arguments
    /// * `confirm` - What would happen.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The dialog.
    fn render_alias_confirm(&self, confirm: &AliasConfirm, cx: &mut Context<Self>) -> AnyElement {
        let (title, body, accept) = match confirm {
            AliasConfirm::Delete(_) => {
                (Text::DeleteAliasTitle, Text::DeleteAliasBody, Text::Delete)
            }
            AliasConfirm::Discard => (Text::DiscardTitle, Text::DiscardBody, Text::Discard),
        };
        let entity = cx.entity().downgrade();
        Modal::new(
            "alias-confirm",
            cx.tr(title),
            cx.tr(body),
            move |window, cx| {
                entity
                    .update(cx, |this, cx| this.dismiss_alias_confirm(window, cx))
                    .ok();
            },
        )
        .focus(self.aliases.modal_focus.clone())
        .action(
            Button::new("alias-confirm-cancel", cx.tr(Text::Cancel))
                .variant(ButtonVariant::Secondary)
                .on_click(
                    cx.listener(|this, _, window, cx| this.dismiss_alias_confirm(window, cx)),
                ),
        )
        .action(
            Button::new("alias-confirm-accept", cx.tr(accept))
                .variant(ButtonVariant::Danger)
                .on_click(cx.listener(|this, _, window, cx| this.accept_alias_confirm(window, cx))),
        )
        .into_any_element()
    }

    /// Renders the banner of a failed write, an unreadable alias file or a shell left with the old aliases.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The banner with Retry, or `None` when nothing failed.
    fn render_alias_banner(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (title, detail, retry_write) = match (&self.aliases.failure, AliasBook::error(cx)) {
            (Some(failure), _) => (Text::AliasSaveFailed, failure.message.clone(), true),
            (None, Some(BookError::Unread(error))) if !self.aliases.editing() => {
                (Text::AliasReadFailed, error.message, false)
            }
            (None, Some(BookError::Outdated(error))) if !self.aliases.editing() => {
                let file = error.path.file_name().unwrap_or_default().to_string_lossy();
                let detail = format!("{file}: {}", error.message);
                (Text::AliasesOutdated, detail, false)
            }
            _ => return None,
        };
        let theme = cx.theme().clone();
        let banner = div()
            .id("alias-banner")
            .role(Role::Alert)
            .aria_label(cx.tr(title))
            .mx(px(spacing::S12))
            .mb(px(spacing::S8))
            .p(px(spacing::S8))
            .flex()
            .flex_col()
            .gap(px(spacing::S6))
            .rounded(px(spacing::S6))
            .border_1()
            .border_color(theme.status.error.hsla())
            .bg(theme.status.error.with_alpha(0.08).hsla())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::S6))
                    .child(IconView::new(Icon::Error, theme.status.error.hsla()))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(font_size::SM))
                            .font_weight(FontWeight(font_weight::MEDIUM))
                            .text_color(theme.text.primary.hsla())
                            .child(cx.tr(title)),
                    ),
            )
            .child(
                div()
                    .text_size(px(font_size::XS))
                    .text_color(theme.text.secondary.hsla())
                    .child(detail),
            )
            .child(
                div().flex().justify_end().child(
                    Button::new("alias-retry", cx.tr(Text::Retry))
                        .variant(ButtonVariant::Secondary)
                        .size(ButtonSize::Small)
                        .disabled(self.aliases.saving)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if retry_write {
                                this.retry_alias_change(window, cx);
                            } else {
                                AliasBook::reload(cx);
                            }
                        })),
                ),
            );
        Some(banner.into_any_element())
    }

    /// Renders the Alias tab below the search field: banner, Rustle's aliases and the shell's.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The list, or the empty state when there is nothing to show.
    pub(super) fn render_aliases(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.history.query().trim().to_string();
        let managed = AliasBook::aliases(cx);
        let here = aliases_of(&managed, self.focused_alias_shell(cx));
        let shell = self.focused_shell_aliases(cx);
        let retired = &self.aliases.retired;
        let unmanaged = shell_matches(&shell, &here, retired, "").len();
        let banner = self.render_alias_banner(cx);
        if managed.is_empty() && unmanaged == 0 && query.is_empty() {
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .children(banner)
                .child(self.render_empty_state(cx))
                .child(self.render_rc_footer(cx))
                .into_any_element();
        }
        let managed_rows: Vec<AnyElement> = managed_matches(&managed, &query)
            .into_iter()
            .enumerate()
            .map(|(index, alias)| self.render_alias_row(index, alias, cx))
            .collect();
        let shell_rows = shell_matches(&shell, &here, &self.aliases.retired, &query);
        let open = section_open(self.aliases.shell_open, unmanaged, !query.is_empty());
        let shell_elements: Vec<AnyElement> = if open {
            shell_rows
                .iter()
                .enumerate()
                .map(|(index, (name, value))| self.render_shell_row(index, name, value, cx))
                .collect()
        } else {
            Vec::new()
        };
        let nothing = managed_rows.is_empty() && shell_rows.is_empty();
        let theme = cx.theme().clone();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .children(banner)
            .child(
                div()
                    .id("alias-list")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::S2))
                    .overflow_y_scroll()
                    .when(!managed_rows.is_empty(), |el| {
                        el.child(section(cx.tr(Text::RustleAliases), cx))
                    })
                    .children(managed_rows)
                    .when(!shell_rows.is_empty(), |el| {
                        el.child(self.render_shell_header(open, shell_rows.len(), cx))
                    })
                    .children(shell_elements)
                    .when(nothing, |el| {
                        el.child(
                            div()
                                .px(px(spacing::S12 + spacing::S6))
                                .py(px(spacing::S12))
                                .text_size(px(font_size::SM))
                                .text_color(theme.text.tertiary.hsla())
                                .child(cx.tr(Text::NoMatches)),
                        )
                    }),
            )
            .child(self.render_rc_footer(cx))
            .into_any_element()
    }

    /// Renders a row of one of Rustle's aliases.
    ///
    /// # Arguments
    /// * `index` - The row's position, for element ids.
    /// * `alias` - The alias.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The row, opening the form on click and the menu on a right click.
    fn render_alias_row(&self, index: usize, alias: &Alias, cx: &Context<Self>) -> AnyElement {
        let what = alias.description.as_ref().unwrap_or(&alias.value);
        let shells = alias.shells.iter();
        let subtitle = std::iter::once(what.as_str())
            .chain(shells.map(|shell| match shell {
                AliasShell::CommandPrompt => CMD,
                _ => shell_label(cx.language(), *shell),
            }))
            .collect::<Vec<_>>()
            .join(" · ");
        let (edit, play, menu_row, menu_more) = (
            alias.clone(),
            alias.name.clone(),
            AliasRow::Managed(alias.name.clone()),
            AliasRow::Managed(alias.name.clone()),
        );
        let item = ListRow::new(("alias", index), alias.name.clone())
            .mono()
            .subtitle(subtitle)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_alias_form(Some(edit.clone()), window, cx)
            }))
            .trailing(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::S2))
                    .child(
                        IconButton::new(
                            ("alias-play", index),
                            Icon::Play,
                            cx.tr(Text::TypeInTerminal),
                        )
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.play_alias(&play, window, cx);
                            },
                        )),
                    )
                    .child(
                        IconButton::new(
                            ("alias-more", index),
                            Icon::More,
                            cx.tr(Text::AliasOptions),
                        )
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(
                            move |this, event: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.open_alias_menu(menu_more.clone(), event.position(), cx);
                            },
                        )),
                    ),
            );
        div()
            .id(("alias-wrap", index))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_alias_menu(menu_row.clone(), event.position, cx)
                }),
            )
            .child(item)
            .into_any_element()
    }

    /// Renders the header of the shell's aliases, which folds the section.
    ///
    /// # Arguments
    /// * `open` - True while the section shows its rows.
    /// * `count` - How many rows it holds.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The clickable header.
    fn render_shell_header(&self, open: bool, count: usize, cx: &Context<Self>) -> AnyElement {
        fold_header(
            "shell-aliases-toggle",
            cx.tr(Text::ShellAliases),
            count,
            open,
            cx,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.aliases.shell_open = Some(!open);
            cx.notify();
        }))
        .into_any_element()
    }

    /// Renders a read-only row of one of the shell's aliases.
    ///
    /// # Arguments
    /// * `index` - The row's position, for element ids.
    /// * `name` - The alias name.
    /// * `value` - Its command.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The row, with play and copy.
    fn render_shell_row(
        &self,
        index: usize,
        name: &str,
        value: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (play, copy, menu_row) = (
            name.to_string(),
            value.to_string(),
            AliasRow::Shell(name.to_string()),
        );
        let item = ListRow::new(("shell-alias", index), name.to_string())
            .mono()
            .subtitle(value.to_string())
            .trailing(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::S2))
                    .child(
                        IconButton::new(
                            ("shell-alias-play", index),
                            Icon::Play,
                            cx.tr(Text::TypeInTerminal),
                        )
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.play_alias(&play, window, cx);
                            },
                        )),
                    )
                    .child(
                        IconButton::new(
                            ("shell-alias-copy", index),
                            Icon::Copy,
                            cx.tr(Text::CopyCommand),
                        )
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.copy_alias_command(&copy, cx);
                        })),
                    ),
            );
        div()
            .id(("shell-alias-wrap", index))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_alias_menu(menu_row.clone(), event.position, cx)
                }),
            )
            .child(item)
            .into_any_element()
    }

    /// Renders the shells an alias of Windows can be for.
    ///
    /// # Arguments
    /// * `chosen` - The shells switched on.
    /// * `missing` - True while the alias needs one.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// A switch per shell under one title, with the error when none is on.
    fn render_alias_shells(
        &self,
        chosen: &[AliasShell],
        missing: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let title = cx.tr(Text::AliasShells);
        let small = |color: gpui::Hsla, text: &'static str| {
            div()
                .text_size(px(font_size::SM))
                .text_color(color)
                .child(text)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S8))
            .child(small(theme.text.secondary.hsla(), title))
            .children(AliasShell::ALL.into_iter().map(|shell| {
                let label = shell_label(cx.language(), shell);
                let entity = cx.entity().downgrade();
                Switch::new(shell.id(), chosen.contains(&shell))
                    .label(label)
                    .named(format!("{title}: {label}"))
                    .on_toggle(move |on, _, cx| {
                        entity
                            .update(cx, |this, cx| this.set_alias_shell(shell, *on, cx))
                            .ok();
                    })
            }))
            .when(missing, |el| {
                el.child(small(theme.status.error.hsla(), cx.tr(Text::AliasNoShell)))
            })
            .into_any_element()
    }

    /// Renders the alias form that replaces the tab's header, search and list.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The form, or nothing when it is closed.
    pub(super) fn render_alias_form(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(notes) = self.shown_notes(cx) else {
            return div().into_any_element();
        };
        let can_save = self.form_notes(cx).is_some_and(|notes| notes.can_save());
        let banner = self.render_alias_banner(cx);
        let Some(form) = self.aliases.form.as_ref() else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let language = cx.language();
        let name = form.draft(cx).name;
        let message = |note: &Option<Note>| {
            note.as_ref()
                .map(|note| note_message(language, note, &name))
        };
        let label = |field: FormField| cx.tr(field.texts().0);
        let editing = form.previous.clone();
        let title = if editing.is_some() {
            Text::EditAlias
        } else {
            Text::NewAlias
        };
        let saving = self.aliases.saving;
        div()
            .key_context(FORM_CONTEXT)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .on_action(
                cx.listener(|this, _: &SaveAlias, window, cx| this.submit_alias_field(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &CancelAlias, window, cx| this.cancel_alias_form(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NextField, window, cx| this.move_field(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PreviousField, window, cx| {
                    this.move_field(false, window, cx)
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::S4))
                    .h(px(size::TAB_STRIP))
                    .pl(px(spacing::S8))
                    .pr(px(spacing::S8))
                    .child(
                        IconButton::new("alias-back", Icon::ChevronLeft, cx.tr(Text::Back))
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_alias_form(window, cx)
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(font_size::BASE))
                            .font_weight(FontWeight(font_weight::SEMIBOLD))
                            .text_color(theme.text.primary.hsla())
                            .child(cx.tr(title)),
                    ),
            )
            .children(banner)
            .child(
                div()
                    .id("alias-form")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::S12))
                    .px(px(spacing::S12))
                    .pb(px(spacing::S12))
                    .child(
                        Field::new(label(FormField::Name), form.name.clone())
                            .message(message(&notes.name)),
                    )
                    .child(
                        Field::new(label(FormField::Command), form.command.clone())
                            .message(message(&notes.command)),
                    )
                    .child(
                        Field::new(label(FormField::Description), form.description.clone())
                            .message(message(&notes.description)),
                    )
                    .when(cx.platform() == Platform::Windows, |el| {
                        el.child(self.render_alias_shells(&form.shells, notes.shells.is_some(), cx))
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(spacing::S8))
                    .px(px(spacing::S12))
                    .py(px(spacing::S8))
                    .border_t_1()
                    .border_color(theme.border.subtle.hsla())
                    .child(div().when_some(editing, |el, alias| {
                        el.child(
                            Button::new("alias-delete", cx.tr(Text::Delete))
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::Small)
                                .icon(Icon::Trash)
                                .disabled(saving)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.ask_alias(
                                        AliasConfirm::Delete(alias.name.clone()),
                                        window,
                                        cx,
                                    )
                                })),
                        )
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(spacing::S6))
                            .child(
                                Button::new("alias-cancel", cx.tr(Text::Cancel))
                                    .variant(ButtonVariant::Secondary)
                                    .size(ButtonSize::Small)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_alias_form(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("alias-save", cx.tr(Text::Save))
                                    .variant(ButtonVariant::Primary)
                                    .size(ButtonSize::Small)
                                    .disabled(!can_save || saving)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_alias_form(window, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod unix_tests;

    use super::*;

    struct TempHome(std::path::PathBuf);

    impl TempHome {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "rustle-alias-tab-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn alias(name: &str, value: &str, description: Option<&str>) -> Alias {
        Alias::new(name, value, description)
    }

    fn shell(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn every_field_is_named_by_its_label_and_never_by_its_example() {
        let fields = [
            (FormField::Name, "Nombre"),
            (FormField::Command, "Comando"),
            (FormField::Description, "Descripción (opcional)"),
        ];
        for (field, name) in fields {
            let (label, example) = field.texts();
            for platform in Platform::ALL {
                assert_eq!(text(platform, Language::Es, label), name);
                for language in Language::ALL {
                    let [label, example] =
                        [label, example].map(|key| text(platform, language, key));
                    assert_ne!(label, example);
                }
            }
        }
    }

    #[test]
    fn tab_goes_round_the_fields_on_macos_and_every_control_on_windows() {
        let tabs = |platform| {
            bindings(platform)
                .iter()
                .filter(|binding| binding.keystrokes()[0].inner().key == "tab")
                .count()
        };
        assert_eq!(tabs(Platform::MacOs), 2);
        assert_eq!(tabs(Platform::Windows), 0);
    }

    #[test]
    fn name_errors_come_before_hints() {
        let managed = vec![alias("gs", "git status", None), alias("ll", "ls -la", None)];
        let reported = shell(&[("ll", "ls -la"), ("la", "ls -A")]);
        let note = |name: &str, previous: Option<&str>, command: bool| {
            name_note(name, previous, &managed, &reported, command)
        };
        assert_eq!(
            note("", None, false),
            Some(Note::Problem(Problem::EmptyName))
        );
        assert_eq!(
            note("a b", None, false),
            Some(Note::Problem(Problem::BadCharacter(' ')))
        );
        assert_eq!(
            note("-x", None, false),
            Some(Note::Problem(Problem::BadStart('-')))
        );
        assert_eq!(
            note("if", None, true),
            Some(Note::Problem(Problem::ReservedWord))
        );
        assert_eq!(
            note("gs", None, false),
            Some(Note::Problem(Problem::Duplicate))
        );
        assert_eq!(
            note("gs", Some("ll"), false),
            Some(Note::Problem(Problem::Duplicate))
        );
        assert_eq!(note("gs", Some("gs"), false), None);
        assert_eq!(note("la", None, true), Some(Note::ReplacesShellAlias));
        assert_eq!(note("ll", Some("ll"), true), Some(Note::HidesCommand));
        assert_eq!(note("ls", None, true), Some(Note::HidesCommand));
        assert_eq!(note("mine", None, false), None);
    }

    #[test]
    fn empty_errors_wait_until_the_field_was_used() {
        let empty = Some(Note::Problem(Problem::EmptyName));
        assert_eq!(visible_note(empty.clone(), false), None);
        assert_eq!(visible_note(empty.clone(), true), empty);
        let value = Some(Note::Problem(Problem::EmptyValue));
        assert_eq!(visible_note(value.clone(), false), None);
        let bad = Some(Note::Problem(Problem::BadCharacter('/')));
        assert_eq!(visible_note(bad.clone(), false), bad);
        assert_eq!(
            visible_note(Some(Note::HidesCommand), false),
            Some(Note::HidesCommand)
        );
    }

    #[test]
    fn hints_do_not_block_saving() {
        let notes = FormNotes {
            name: Some(Note::HidesCommand),
            command: None,
            description: None,
            shells: None,
        };
        assert!(notes.can_save());
        let blocked = FormNotes {
            name: None,
            command: Some(Note::Problem(Problem::EmptyValue)),
            description: None,
            shells: None,
        };
        assert!(!blocked.can_save());
        let nowhere = FormNotes {
            shells: Some(Note::Problem(Problem::NoShell)),
            ..notes
        };
        assert!(!nowhere.can_save());
    }

    #[test]
    fn a_marked_name_is_checked_in_its_shells_and_hints_at_the_focused_one() {
        let (powershell, bash) = (AliasShell::PowerShell, AliasShell::GitBash);
        let marked = |name: &str, shells: &[AliasShell]| alias(name, "x", None).in_shells(shells);
        let managed = [marked("gs", &[powershell]), marked("ll", &[bash])];
        let reported = shell(&[("gp", "Get-ItemProperty"), ("ll", "ls")]);
        let note = |draft: &Alias, previous, command| {
            marked_name_note(
                draft,
                previous,
                &managed,
                Some(powershell),
                &reported,
                command,
            )
        };
        let problem = |problem| Some(Note::Problem(problem));
        assert_eq!(
            note(&marked("if", &[powershell]), None, false),
            problem(Problem::Unusable(powershell))
        );
        assert_eq!(note(&marked("if", &[]), None, false), None);
        let taken = marked("GS", &[powershell]);
        assert_eq!(note(&taken, None, false), problem(Problem::Duplicate));
        assert_eq!(note(&taken, Some("gs"), false), None);
        assert_eq!(note(&marked("GS", &[bash]), None, true), None);
        let replaces = Some(Note::ReplacesShellAlias);
        assert_eq!(note(&marked("GP", &[powershell]), None, false), replaces);
        assert_eq!(note(&marked("gp", &[bash]), None, true), None);
        let hides = Some(Note::HidesCommand);
        assert_eq!(note(&marked("git", &[powershell]), None, true), hides);
        assert_eq!(note(&marked("git", &[powershell]), None, false), None);
    }

    #[test]
    fn every_problem_has_a_message_in_both_languages() {
        let problems = [
            Problem::EmptyName,
            Problem::NameTooLong,
            Problem::BadCharacter('/'),
            Problem::BadStart('%'),
            Problem::ReservedWord,
            Problem::Duplicate,
            Problem::EmptyValue,
            Problem::ValueTooLong,
            Problem::MultilineValue,
            Problem::DescriptionTooLong,
            Problem::MultilineDescription,
            Problem::NoShell,
            Problem::Unusable(AliasShell::CommandPrompt),
            Problem::Unfinished(AliasShell::GitBash),
        ];
        for language in Language::ALL {
            for problem in &problems {
                assert!(!problem_text(language, problem).is_empty());
            }
        }
        assert!(problem_text(Language::En, &Problem::BadCharacter('/')).contains('/'));
        assert!(problem_text(Language::Es, &Problem::BadStart('%')).contains('%'));
        assert_ne!(
            problem_text(Language::En, &Problem::Duplicate),
            problem_text(Language::Es, &Problem::Duplicate)
        );
    }

    #[test]
    fn search_matches_name_command_and_description() {
        let managed = vec![
            alias("gs", "git status", Some("Show changes")),
            alias("dc", "docker compose", None),
        ];
        let names = |query: &str| {
            managed_matches(&managed, query)
                .into_iter()
                .map(|alias| alias.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(""), ["gs", "dc"]);
        assert_eq!(names("GS"), ["gs"]);
        assert_eq!(names("compose"), ["dc"]);
        assert_eq!(names("changes"), ["gs"]);
        assert!(names("nothing").is_empty());
    }

    #[test]
    fn shell_section_skips_managed_and_retired_aliases_and_sorts() {
        let managed = vec![alias("gs", "git status", None)];
        let retired = vec![alias("gd", "git diff", None), alias("ll", "ls -l", None)];
        let reported = shell(&[
            ("ll", "ls -la"),
            ("gs", "git status"),
            ("ga", "git add"),
            ("gd", "git diff"),
        ]);
        let names = |query: &str| {
            shell_matches(&reported, &managed, &retired, query)
                .into_iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(""), ["ga", "ll"]);
        assert_eq!(names("git"), ["ga"]);
        assert_eq!(names("LS"), ["ll"]);
    }

    #[test]
    fn shell_section_folds_when_long() {
        assert!(section_open(None, 0, false));
        assert!(section_open(None, FOLD_AT, false));
        assert!(!section_open(None, FOLD_AT + 1, false));
        assert!(section_open(None, FOLD_AT + 1, true));
        assert!(section_open(Some(true), 100, false));
        assert!(!section_open(Some(false), 1, false));
    }

    #[test]
    fn play_types_the_name_and_a_space() {
        assert_eq!(play_text("gs"), "gs ");
    }

    #[test]
    fn changes_write_the_file_and_report_problems() {
        let home = TempHome::new();
        let saved = run_change(
            &Change::Save {
                previous: None,
                alias: alias("gs", "git status", Some("Show changes")),
            },
            home.path(),
        )
        .unwrap();
        assert_eq!(
            saved.aliases,
            vec![alias("gs", "git status", Some("Show changes"))]
        );
        let renamed = run_change(
            &Change::Save {
                previous: Some("gs".into()),
                alias: alias("gst", "git status -sb", None),
            },
            home.path(),
        )
        .unwrap();
        assert_eq!(renamed.aliases, vec![alias("gst", "git status -sb", None)]);
        let duplicate = run_change(
            &Change::Save {
                previous: None,
                alias: alias("gst", "git stash", None),
            },
            home.path(),
        );
        assert!(
            matches!(duplicate, Err(SaveError::Invalid(problems)) if problems == [Problem::Duplicate])
        );
        let deleted = run_change(&Change::Delete("gst".into()), home.path()).unwrap();
        assert!(deleted.aliases.is_empty());
    }

    #[test]
    fn an_alias_plays_in_a_shell_that_has_it_and_says_which_one_is_missing() {
        let installed = |ids: &[&str]| {
            let profile = |id: &&str| ShellProfile {
                id: id.to_string(),
                ..ShellProfile::login("/bin/sh".into())
            };
            ShellCatalog::new(ids.iter().map(profile).collect(), "powershell")
        };
        let played = |alias: &Alias, catalog: &ShellCatalog| {
            let has_it = |shell: &ShellProfile| {
                AliasShell::from_id(&shell.id).is_some_and(|shell| alias.works_in(shell))
            };
            shell_with(catalog, has_it).map(|shell| shell.id)
        };
        let all = installed(&["pwsh", "powershell", "cmd", "git-bash"]);
        let without_git = installed(&["powershell", "cmd"]);
        let everywhere = alias("gs", "git status", None).in_shells(&AliasShell::ALL);
        assert_eq!(played(&everywhere, &all).as_deref(), Some("powershell"));
        let bash = alias("ll", "ls -la", None).in_shells(&[AliasShell::GitBash]);
        assert_eq!(played(&bash, &all).as_deref(), Some("git-bash"));
        assert_eq!(played(&bash, &without_git), None);
        assert_eq!(
            unplayable_text(Language::En, &bash),
            "This alias needs Git Bash, which is not installed"
        );
        let nowhere = alias("ll", "ls -la", None).in_shells(&[]);
        assert_eq!(played(&nowhere, &all), None);
        assert_eq!(
            unplayable_text(Language::Es, &nowhere),
            "Elige al menos un shell"
        );
    }
}
