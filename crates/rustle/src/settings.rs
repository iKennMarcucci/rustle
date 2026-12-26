mod book;
#[cfg(test)]
mod keeping;
mod keys;
pub mod writer;

use std::path::PathBuf;
use std::sync::Arc;

use futures::channel::oneshot;
use gpui::{App, Global, SharedString};
use rustle_config::{DiskConfig, RealFs};
use rustle_core::config::{FileProblem, Stamp, StoreError, StoredTheme, WindowState};
use rustle_core::config_text::{missing_font, problems_summary, store_error, theme_fallback};
use rustle_core::dirs::AppDirs;
use rustle_core::format;
use rustle_core::keymap::Keymap;
use rustle_core::ports::{KeymapRepo, SettingsRepo, ThemeRepo, WindowStateRepo};
use rustle_core::settings::{
    AppearanceSettings, DARK_THEME, LIGHT_THEME, LimitSettings, SettingChange, Settings,
};
use rustle_core::theme::{Appearance, ThemeBase, ThemeFallback, ThemeSet, same_name};
use rustle_ui::overlay::ToastKind;
use rustle_ui::state::{
    UiExt, set_click_muted, set_language_preference, set_theme_mode, set_themes,
};

use crate::actions::rebuild_menus;
use crate::keymap::rebind;
use crate::limits;
use crate::platform::PLATFORM;
use crate::terminal::TerminalSettings;
use crate::workspace::Workspace;

use book::{Refresh, SettingsBook, write_change};
use keys::KeyBook;
use writer::Writer;

const THEMES_DIR: &str = "themes";
const WRITER_GONE: &str = "the settings thread stopped";

pub struct SettingsCenter {
    config_dir: PathBuf,
    book: SettingsBook,
    repo: Arc<dyn SettingsRepo>,
    windows: Arc<dyn WindowStateRepo>,
    window: WindowState,
    theme_repo: Arc<dyn ThemeRepo>,
    library: ThemeLibrary,
    keymap_repo: Arc<dyn KeymapRepo>,
    keys: KeyBook,
    writer: Writer,
}

struct ThemeLibrary {
    stored: Vec<StoredTheme>,
    set: ThemeSet,
    problems: Vec<FileProblem>,
    stamp: Stamp,
}

impl ThemeLibrary {
    /// Reads every theme file.
    ///
    /// # Arguments
    /// * `repo` - Where the themes live.
    ///
    /// # Returns
    /// The usable themes, their set and the problems of the others.
    fn read(repo: &dyn ThemeRepo) -> Self {
        let stamp = repo.stamp();
        let loaded = repo.load();
        let set = ThemeSet::new(
            loaded
                .value
                .iter()
                .map(|stored| stored.base.clone())
                .collect(),
        );
        Self {
            stored: loaded.value,
            set,
            problems: loaded.problems,
            stamp,
        }
    }
}

impl Global for SettingsCenter {}

impl SettingsCenter {
    /// Reads the settings and the window state from Rustle's folders.
    ///
    /// # Arguments
    /// * `dirs` - Rustle's folders.
    ///
    /// # Returns
    /// The center, reading the settings and the state folder.
    pub fn load(dirs: &AppDirs) -> Self {
        let disk = Arc::new(disk_config(dirs));
        Self::with_repos(
            dirs.config.clone(),
            disk.clone(),
            disk.clone(),
            disk.clone(),
            disk,
        )
    }

    /// Reads the settings and the window state from the given stores.
    ///
    /// # Arguments
    /// * `config_dir` - The folder shown to the user, where `config.toml` lives.
    /// * `repo` - Where the settings live.
    /// * `windows` - Where the window frame and sidebar width live.
    /// * `theme_repo` - Where the user's themes live.
    /// * `keymap_repo` - Where the shortcut overrides live.
    ///
    /// # Returns
    /// The center, with its writer thread started.
    pub fn with_repos(
        config_dir: PathBuf,
        repo: Arc<dyn SettingsRepo>,
        windows: Arc<dyn WindowStateRepo>,
        theme_repo: Arc<dyn ThemeRepo>,
        keymap_repo: Arc<dyn KeymapRepo>,
    ) -> Self {
        let book = SettingsBook::new(repo.load(), repo.stamp());
        let window = windows.load().clamped();
        let library = ThemeLibrary::read(theme_repo.as_ref());
        let keys = KeyBook::new(keymap_repo.load(), keymap_repo.stamp());
        Self {
            config_dir,
            book,
            repo,
            windows,
            window,
            theme_repo,
            library,
            keymap_repo,
            keys,
            writer: Writer::start(),
        }
    }

    /// Gives the shortcuts in use.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The keymap.
    pub fn keymap(cx: &App) -> &Keymap {
        cx.global::<Self>().keys.keymap()
    }

    /// Writes the shortcut to show beside a command, as the user has it now.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `id` - The command id.
    ///
    /// # Returns
    /// The label, or `None` when the command has no shortcut.
    pub fn shortcut_label(cx: &App, id: &str) -> Option<SharedString> {
        Self::keymap(cx).label(id).map(SharedString::from)
    }

    /// Says which shortcuts change the font size, as the user has them now.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The sentence, or `None` when no shortcut does.
    pub fn font_size_shortcuts(cx: &App) -> Option<String> {
        let label = |id| Self::keymap(cx).label(id);
        format::font_size_shortcuts(
            cx.language(),
            label("view.zoom_in").as_deref(),
            label("view.zoom_out").as_deref(),
        )
    }

    /// Gives the entries of `keymap.toml` that were skipped.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The problems.
    pub fn keymap_problems(cx: &App) -> &[FileProblem] {
        cx.global::<Self>().keys.problems()
    }

    /// Sums up the skipped entries of `keymap.toml`, for the notice shown at launch.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The text, or `None` when the file is fine.
    pub fn keymap_notice(cx: &App) -> Option<String> {
        problems_summary(PLATFORM, cx.language(), cx.global::<Self>().keys.problems())
    }

    /// Uses new shortcuts at once and writes them on the settings thread.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `keymap` - The new keymap; an unchanged one is ignored.
    pub fn change_keymap(cx: &mut App, keymap: Keymap) {
        let Some(previous) = cx.global_mut::<Self>().keys.begin(keymap.clone()) else {
            return;
        };
        rebind(cx);
        let center = cx.global::<Self>();
        let repo = center.keymap_repo.clone();
        let written = keymap.clone();
        let reply = center
            .writer
            .run(move || repo.write(&written).map(|()| repo.stamp()));
        cx.spawn(async move |cx| {
            let outcome = reply
                .await
                .unwrap_or_else(|_| Err(StoreError::Io(WRITER_GONE.into())));
            cx.update(|cx| Self::keymap_written(cx, &keymap, previous, outcome));
        })
        .detach();
    }

    /// Ends a keymap write: goes back to the previous shortcuts and says why when it failed.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `written` - The keymap written.
    /// * `previous` - The keymap it replaced.
    /// * `outcome` - The file's new stamp, or why it could not be written.
    fn keymap_written(
        cx: &mut App,
        written: &Keymap,
        previous: Keymap,
        outcome: Result<Stamp, StoreError>,
    ) {
        let error = outcome.as_ref().err().cloned();
        if cx
            .global_mut::<Self>()
            .keys
            .finish(written, previous, outcome)
        {
            rebind(cx);
        }
        if let Some(error) = error {
            let message = store_error(cx.language(), &error);
            notify(cx, message);
        }
    }

    /// Reads `keymap.toml` again when it changed outside the app, and binds what it says.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `always` - True to read even when the file's stamp did not change.
    fn reread_keymap(cx: &mut App, always: bool) {
        let repo = cx.global::<Self>().keymap_repo.clone();
        let stamp = repo.stamp();
        let keys = &cx.global::<Self>().keys;
        if keys.is_writing() || !(always || keys.is_stale(&stamp)) {
            return;
        }
        let changed = cx.global_mut::<Self>().keys.refresh(repo.load(), stamp);
        if changed {
            rebind(cx);
        }
        if let Some(message) = Self::keymap_notice(cx) {
            notify(cx, message);
        }
    }

    /// Picks the dark and light themes the settings name, with the reason when a built-in one stands in.
    ///
    /// # Returns
    /// The dark and light themes and their fallbacks.
    pub fn chosen_themes(&self) -> [(ThemeBase, Option<ThemeFallback>); 2] {
        let appearance = &self.book.settings().appearance;
        [
            self.library
                .set
                .resolve(Appearance::Dark, &appearance.dark_theme),
            self.library
                .set
                .resolve(Appearance::Light, &appearance.light_theme),
        ]
    }

    /// Gives the user's themes and the built-in ones.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The set.
    pub fn themes(cx: &App) -> &ThemeSet {
        &cx.global::<Self>().library.set
    }

    /// Gives the user's theme files that could be read.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// Each theme with its file stem.
    pub fn stored_themes(cx: &App) -> &[StoredTheme] {
        &cx.global::<Self>().library.stored
    }

    /// Gives what was wrong with the theme files that could not be used.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The problems.
    pub fn theme_problems(cx: &App) -> &[FileProblem] {
        &cx.global::<Self>().library.problems
    }

    /// Gives the folder that holds the user's theme files.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// `~/.config/rustle/themes`, which may not exist yet.
    pub fn themes_dir(cx: &App) -> PathBuf {
        cx.global::<Self>().config_dir.join(THEMES_DIR)
    }

    /// Sums up why a chosen theme is not shown and what is wrong with the theme files.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// One text per issue, fallbacks first.
    pub fn theme_notices(cx: &App) -> Vec<String> {
        let center = cx.global::<Self>();
        let language = cx.language();
        center
            .chosen_themes()
            .iter()
            .filter_map(|(_, fallback)| fallback.as_ref())
            .map(|fallback| theme_fallback(language, fallback))
            .chain(problems_summary(
                PLATFORM,
                language,
                &center.library.problems,
            ))
            .collect()
    }

    /// Writes a theme file on the settings thread, then uses it and keeps the theme choice in step.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `slug` - The file stem of the theme being replaced, or `None` for a new theme.
    /// * `previous` - The theme as it was before the edit, or `None` for a new theme.
    /// * `theme` - The theme to write.
    /// * `done` - Called with the written file stem, or why it could not be written.
    pub fn save_theme(
        cx: &mut App,
        slug: Option<String>,
        previous: Option<ThemeBase>,
        theme: ThemeBase,
        done: impl FnOnce(Result<String, StoreError>, &mut App) + 'static,
    ) {
        let repo = cx.global::<Self>().theme_repo.clone();
        let written = theme.clone();
        let reply = cx
            .global::<Self>()
            .writer
            .run(move || repo.save(slug.as_deref(), &written));
        cx.spawn(async move |cx| {
            let outcome = reply
                .await
                .unwrap_or_else(|_| Err(StoreError::Io(WRITER_GONE.into())));
            cx.update(|cx| {
                if outcome.is_ok() {
                    let choice = &Self::get(cx).appearance;
                    let follow = choice_after_save(choice, previous.as_ref(), &theme);
                    Self::themes_changed(cx, follow);
                }
                done(outcome, cx);
            });
        })
        .detach();
    }

    /// Deletes a theme file on the settings thread; a deleted theme in use gives way to the built-in one.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `stored` - The theme and its file stem.
    pub fn delete_theme(cx: &mut App, stored: StoredTheme) {
        let repo = cx.global::<Self>().theme_repo.clone();
        let slug = stored.slug.clone();
        let reply = cx.global::<Self>().writer.run(move || repo.delete(&slug));
        cx.spawn(async move |cx| {
            let outcome = reply
                .await
                .unwrap_or_else(|_| Err(StoreError::Io(WRITER_GONE.into())));
            cx.update(|cx| match outcome {
                Ok(()) => {
                    let choice = &Self::get(cx).appearance;
                    let follow = choice_after_delete(choice, &stored.base);
                    Self::themes_changed(cx, follow);
                }
                Err(error) => {
                    let message = store_error(cx.language(), &error);
                    notify(cx, message);
                }
            });
        })
        .detach();
    }

    /// Reads the theme files again after a write, updates the theme choice and repaints.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `follow` - Changes to the dark or light theme choice that keep it on the edited theme.
    fn themes_changed(cx: &mut App, follow: Vec<SettingChange>) {
        let repo = cx.global::<Self>().theme_repo.clone();
        cx.global_mut::<Self>().library = ThemeLibrary::read(repo.as_ref());
        for change in follow {
            Self::change(cx, change);
        }
        use_chosen_themes(cx, false);
    }

    /// Gives the settings read at launch, before the center is installed.
    ///
    /// # Returns
    /// The settings.
    pub fn settings(&self) -> &Settings {
        self.book.settings()
    }

    /// Gives the limits to apply to what is stored.
    ///
    /// # Returns
    /// The limits in use; one whose chosen value `config.toml` does not tell is out of reach.
    pub fn limits(&self) -> LimitSettings {
        self.book.limits()
    }

    /// Tells whether `config.toml` could be used the last time it was read.
    ///
    /// # Returns
    /// False when it could not be read or parsed, so no change can be written.
    pub fn is_usable(&self) -> bool {
        self.book.is_usable()
    }

    /// Gives the window frame and sidebar width saved by the last run.
    ///
    /// # Returns
    /// The state, already clamped to usable values.
    pub fn window_state(&self) -> &WindowState {
        &self.window
    }

    /// Gives the settings in use.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The settings.
    pub fn get(cx: &App) -> &Settings {
        cx.global::<Self>().book.settings()
    }

    /// Gives the problems found the last time the settings were read.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The problems, in line order.
    pub fn problems(cx: &App) -> &[FileProblem] {
        cx.global::<Self>().book.problems()
    }

    /// Gives the folder that holds `config.toml`.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// `~/.config/rustle`, which may not exist yet.
    pub fn config_dir(cx: &App) -> PathBuf {
        cx.global::<Self>().config_dir.clone()
    }

    /// Sums up the problems found reading the settings, for the notice shown at launch.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The text, or `None` when the files are fine.
    pub fn problems_notice(cx: &App) -> Option<String> {
        problems_summary(PLATFORM, cx.language(), cx.global::<Self>().book.problems())
    }

    /// Says that the terminal font named in the settings is not installed.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The notice, or `None` while the font is installed.
    pub fn font_notice(cx: &App) -> Option<String> {
        TerminalSettings::get(cx)
            .missing_family
            .map(|family| missing_font(cx.language(), &family))
    }

    /// Uses a new value of one setting and writes it on the settings thread.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `change` - The new value; invalid or unchanged values are ignored.
    pub fn change(cx: &mut App, change: SettingChange) {
        if !cx.global_mut::<Self>().book.begin(&change) {
            return;
        }
        apply(cx, std::slice::from_ref(&change));
        let center = cx.global::<Self>();
        let repo = center.repo.clone();
        let written = change.clone();
        let reply = center
            .writer
            .run(move || write_change(repo.as_ref(), &written));
        cx.spawn(async move |cx| {
            let outcome = reply
                .await
                .unwrap_or_else(|_| Err(StoreError::Io(WRITER_GONE.into())));
            cx.update(|cx| Self::finished(cx, &change, outcome));
        })
        .detach();
    }

    /// Ends a write: applies a limit known again, or puts the saved value back and says why it failed.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `change` - The change that was written.
    /// * `outcome` - The file's new stamp, or why it could not be written.
    fn finished(cx: &mut App, change: &SettingChange, outcome: Result<Stamp, StoreError>) {
        let error = outcome.as_ref().err().cloned();
        let back = cx.global_mut::<Self>().book.finish(change, outcome);
        if let Some(back) = back {
            apply(cx, &[back]);
        }
        if let Some(error) = error {
            let message = store_error(cx.language(), &error);
            notify(cx, message);
        }
    }

    /// Reads the settings file again when it changed outside the app, and uses what changed.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn reread(cx: &mut App) {
        Self::read_again(cx, false);
    }

    /// Reads the settings file again even when it looks unchanged, as "Read Again" asks.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn reload(cx: &mut App) {
        Self::read_again(cx, true);
    }

    /// Reads the settings, theme and keymap files again, each when it changed or when asked to.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `always` - True to read even when a file's stamp did not change.
    fn read_again(cx: &mut App, always: bool) {
        Self::reread_settings(cx, always);
        Self::reread_themes(cx, always);
        Self::reread_keymap(cx, always);
    }

    /// Reads `config.toml` again and uses what changed, unless a write is under way.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `always` - True to read even when the file's stamp did not change.
    fn reread_settings(cx: &mut App, always: bool) {
        let repo = cx.global::<Self>().repo.clone();
        let stamp = repo.stamp();
        let book = &cx.global::<Self>().book;
        if book.is_writing() || !(always || book.is_stale(&stamp)) {
            return;
        }
        let Refresh { changes, problems } =
            cx.global_mut::<Self>().book.refresh(repo.load(), stamp);
        if !changes.is_empty() {
            apply(cx, &changes);
        }
        if let Some(message) = problems_summary(PLATFORM, cx.language(), &problems) {
            notify(cx, message);
        }
    }

    /// Reads the theme files again when one changed outside the app, and repaints with them.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `always` - True to read even when the folder's stamp did not change.
    fn reread_themes(cx: &mut App, always: bool) {
        let repo = cx.global::<Self>().theme_repo.clone();
        if !always && repo.stamp() == cx.global::<Self>().library.stamp {
            return;
        }
        let library = ThemeLibrary::read(repo.as_ref());
        let problems = problems_summary(PLATFORM, cx.language(), &library.problems);
        cx.global_mut::<Self>().library = library;
        use_chosen_themes(cx, true);
        if let Some(message) = problems {
            notify(cx, message);
        }
    }

    /// Saves the window frame and sidebar width on the settings thread when they changed.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `state` - The state to keep for the next launch.
    pub fn save_window(cx: &mut App, state: WindowState) {
        if cx.global::<Self>().window == state {
            return;
        }
        let center = cx.global_mut::<Self>();
        center.window = state.clone();
        let windows = center.windows.clone();
        drop(center.writer.run(move || windows.save(&state)));
    }

    /// Waits for every write queued so far.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// A reply once the queue is empty; it is cancelled when the thread is gone.
    pub fn flush(cx: &App) -> oneshot::Receiver<()> {
        cx.global::<Self>().writer.run(|| ())
    }
}

/// Points the settings files at Rustle's folders.
///
/// # Arguments
/// * `dirs` - Rustle's folders.
///
/// # Returns
/// The files of the settings folder, and `state.toml` in the state folder.
pub fn disk_config(dirs: &AppDirs) -> DiskConfig {
    DiskConfig::new(
        PLATFORM,
        Arc::new(RealFs),
        dirs.config.clone(),
        dirs.state.clone(),
    )
}

/// Puts setting values into use across the app.
///
/// # Arguments
/// * `cx` - Application context.
/// * `changes` - The values to use.
fn apply(cx: &mut App, changes: &[SettingChange]) {
    let touched = limits::storage_change(changes);
    if touched != limits::StorageChange::default() {
        limits::apply(cx, touched);
    }
    for change in changes {
        match change {
            SettingChange::Language(preference) => set_language_preference(cx, *preference),
            SettingChange::ClickSound(on) => set_click_muted(cx, !on),
            SettingChange::Mode(mode) => set_theme_mode(cx, *mode),
            SettingChange::DarkTheme(_) | SettingChange::LightTheme(_) => {
                use_chosen_themes(cx, true)
            }
            SettingChange::FontFamily(_)
            | SettingChange::FontSize(_)
            | SettingChange::LineHeight(_)
            | SettingChange::Ligatures(_)
            | SettingChange::TerminalCursor(_)
            | SettingChange::EditorCursor(_)
            | SettingChange::CursorBlink(_)
            | SettingChange::CompactBlocks(_)
            | SettingChange::CmdExitCodes(_) => TerminalSettings::apply(cx, change),
            _ => {}
        }
        if matches!(change, SettingChange::FontFamily(_))
            && let Some(notice) = SettingsCenter::font_notice(cx)
        {
            notify(cx, notice);
        }
    }
    rebuild_menus(cx);
}

/// Paints with the dark and light themes the settings name.
///
/// # Arguments
/// * `cx` - Application context.
/// * `explain` - True to say why a built-in theme stands in for one that cannot be used.
fn use_chosen_themes(cx: &mut App, explain: bool) {
    let [(dark, dark_fallback), (light, light_fallback)] =
        cx.global::<SettingsCenter>().chosen_themes();
    set_themes(cx, dark, light);
    if !explain {
        return;
    }
    let language = cx.language();
    for fallback in [dark_fallback, light_fallback].into_iter().flatten() {
        notify(cx, theme_fallback(language, &fallback));
    }
}

/// Names the setting that chooses the theme of an appearance.
///
/// # Arguments
/// * `appearance` - Dark or light.
/// * `name` - The theme name.
///
/// # Returns
/// The change choosing that theme.
fn choose_theme(appearance: Appearance, name: &str) -> SettingChange {
    match appearance {
        Appearance::Dark => SettingChange::DarkTheme(name.into()),
        Appearance::Light => SettingChange::LightTheme(name.into()),
    }
}

/// Gives the theme chosen for an appearance.
///
/// # Arguments
/// * `choice` - The appearance settings.
/// * `appearance` - Dark or light.
///
/// # Returns
/// The theme name in the settings.
fn chosen_name(choice: &AppearanceSettings, appearance: Appearance) -> &str {
    match appearance {
        Appearance::Dark => &choice.dark_theme,
        Appearance::Light => &choice.light_theme,
    }
}

/// Gives the built-in theme of an appearance.
///
/// # Arguments
/// * `appearance` - Dark or light.
///
/// # Returns
/// "Rustle Dark" or "Rustle Light".
fn builtin_name(appearance: Appearance) -> &'static str {
    match appearance {
        Appearance::Dark => DARK_THEME,
        Appearance::Light => LIGHT_THEME,
    }
}

/// Keeps the theme choice on a theme that was just saved under a new name or appearance.
///
/// # Arguments
/// * `choice` - The appearance settings.
/// * `previous` - The theme before the edit, or `None` for a new one.
/// * `saved` - The theme written.
///
/// # Returns
/// The setting changes to make; empty when the edited theme was not chosen.
fn choice_after_save(
    choice: &AppearanceSettings,
    previous: Option<&ThemeBase>,
    saved: &ThemeBase,
) -> Vec<SettingChange> {
    let Some(previous) = previous else {
        return Vec::new();
    };
    let was = previous.appearance;
    if !same_name(chosen_name(choice, was), &previous.name) {
        return Vec::new();
    }
    if saved.appearance != was {
        vec![choose_theme(was, builtin_name(was))]
    } else if chosen_name(choice, was) != saved.name {
        vec![choose_theme(was, &saved.name)]
    } else {
        Vec::new()
    }
}

/// Puts the built-in theme back for an appearance whose chosen theme was deleted.
///
/// # Arguments
/// * `choice` - The appearance settings.
/// * `deleted` - The theme removed.
///
/// # Returns
/// The setting change to make, if the theme was chosen.
fn choice_after_delete(choice: &AppearanceSettings, deleted: &ThemeBase) -> Vec<SettingChange> {
    let appearance = deleted.appearance;
    if same_name(chosen_name(choice, appearance), &deleted.name) {
        vec![choose_theme(appearance, builtin_name(appearance))]
    } else {
        Vec::new()
    }
}

/// Shows a settings notice in the main window once the current update ends.
///
/// # Arguments
/// * `cx` - Application context.
/// * `message` - The text.
fn notify(cx: &mut App, message: String) {
    cx.defer(move |cx| {
        let main = cx
            .windows()
            .into_iter()
            .find_map(|handle| handle.downcast::<Workspace>());
        if let Some(main) = main {
            main.update(cx, |workspace, _, cx| {
                workspace.toast(ToastKind::Error, message, cx)
            })
            .ok();
        }
    });
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use rustle_core::config::ConfigFile;

    #[test]
    fn every_settings_file_is_inside_a_folder_the_purge_removes() {
        let dirs = AppDirs::macos(Path::new("/Users/someone"));
        let disk = disk_config(&dirs);
        let roots = dirs.written();
        let files = [
            ConfigFile::Settings,
            ConfigFile::Keymap(PLATFORM),
            ConfigFile::Theme("nord".into()),
            ConfigFile::WindowState,
            ConfigFile::UpdateMemory,
        ];
        for file in files {
            let path = disk.path(&file);
            assert!(roots.iter().any(|root| path.starts_with(root)), "{path:?}");
        }
        assert!(
            disk.path(&ConfigFile::Settings)
                .ends_with(".config/rustle/config.toml")
        );
        assert!(
            disk.path(&ConfigFile::WindowState)
                .ends_with("io.github.ikennmarcucci.Rustle/state.toml")
        );
    }

    fn theme(name: &str, appearance: Appearance) -> ThemeBase {
        let mut base = match appearance {
            Appearance::Dark => rustle_core::theme::dark_base(),
            Appearance::Light => rustle_core::theme::light_base(),
        };
        base.name = name.into();
        base
    }

    fn choice(dark: &str, light: &str) -> AppearanceSettings {
        let mut appearance = Settings::default().appearance;
        appearance.dark_theme = dark.into();
        appearance.light_theme = light.into();
        appearance
    }

    #[test]
    fn a_renamed_theme_in_use_stays_chosen() {
        let nord = theme("Nord", Appearance::Dark);
        let renamed = theme("Nord Deep", Appearance::Dark);
        let choice = choice("nord", LIGHT_THEME);
        assert_eq!(
            choice_after_save(&choice, Some(&nord), &renamed),
            vec![SettingChange::DarkTheme("Nord Deep".into())]
        );
        assert_eq!(
            choice_after_save(&choice, Some(&nord), &theme("NORD", Appearance::Dark)),
            vec![SettingChange::DarkTheme("NORD".into())]
        );
        assert!(
            choice_after_save(&choice, Some(&nord), &theme("nord", Appearance::Dark)).is_empty()
        );
        let same = choice_after_save(&self::choice("Nord", LIGHT_THEME), Some(&nord), &nord);
        assert!(same.is_empty());
    }

    #[test]
    fn a_theme_in_use_that_changes_appearance_gives_way_to_the_built_in_one() {
        let paper = theme("Paper", Appearance::Light);
        let dark_paper = theme("Paper", Appearance::Dark);
        assert_eq!(
            choice_after_save(&choice(DARK_THEME, "Paper"), Some(&paper), &dark_paper),
            vec![SettingChange::LightTheme(LIGHT_THEME.into())]
        );
    }

    #[test]
    fn themes_not_in_use_and_new_themes_leave_the_choice_alone() {
        let nord = theme("Nord", Appearance::Dark);
        let choice = choice(DARK_THEME, LIGHT_THEME);
        assert!(
            choice_after_save(&choice, Some(&nord), &theme("Polar", Appearance::Dark)).is_empty()
        );
        assert!(choice_after_save(&choice, None, &nord).is_empty());
        assert!(choice_after_delete(&choice, &nord).is_empty());
    }

    #[test]
    fn deleting_the_theme_in_use_goes_back_to_the_built_in_one() {
        let nord = theme("Nord", Appearance::Dark);
        assert_eq!(
            choice_after_delete(&choice("NORD", LIGHT_THEME), &nord),
            vec![SettingChange::DarkTheme(DARK_THEME.into())]
        );
        let paper = theme("Paper", Appearance::Light);
        assert_eq!(
            choice_after_delete(&choice(DARK_THEME, "Paper"), &paper),
            vec![SettingChange::LightTheme(LIGHT_THEME.into())]
        );
    }
}
