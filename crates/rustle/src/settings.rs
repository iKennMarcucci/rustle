mod book;
mod writer;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::channel::oneshot;
use gpui::{App, Global};
use rustle_config::{DiskConfig, RealFs};
use rustle_core::config::{FileProblem, Stamp, StoreError, WindowState};
use rustle_core::config_text::{missing_font, problems_summary, store_error};
use rustle_core::ports::{SettingsRepo, WindowStateRepo};
use rustle_core::settings::{SettingChange, Settings};
use rustle_ui::overlay::ToastKind;
use rustle_ui::state::{UiExt, set_click_muted, set_language_preference, set_theme_mode};

use crate::actions::rebuild_menus;
use crate::terminal::{TerminalSettings, state_root_in};
use crate::workspace::Workspace;

use book::{Refresh, SettingsBook, write_change};
use writer::Writer;

pub const CONFIG_DIR: &str = ".config/rustle";
const WRITER_GONE: &str = "the settings thread stopped";

pub struct SettingsCenter {
    config_dir: PathBuf,
    book: SettingsBook,
    repo: Arc<dyn SettingsRepo>,
    windows: Arc<dyn WindowStateRepo>,
    window: WindowState,
    writer: Writer,
}

impl Global for SettingsCenter {}

impl SettingsCenter {
    /// Reads the settings and the window state from a home folder's files.
    ///
    /// # Arguments
    /// * `home` - The home folder.
    ///
    /// # Returns
    /// The center, reading `~/.config/rustle` and the app's state folder.
    pub fn load(home: &Path) -> Self {
        let disk = Arc::new(disk_config(home));
        Self::with_repos(home.join(CONFIG_DIR), disk.clone(), disk)
    }

    /// Reads the settings and the window state from the given stores.
    ///
    /// # Arguments
    /// * `config_dir` - The folder shown to the user, where `config.toml` lives.
    /// * `repo` - Where the settings live.
    /// * `windows` - Where the window frame and sidebar width live.
    ///
    /// # Returns
    /// The center, with its writer thread started.
    pub fn with_repos(
        config_dir: PathBuf,
        repo: Arc<dyn SettingsRepo>,
        windows: Arc<dyn WindowStateRepo>,
    ) -> Self {
        let book = SettingsBook::new(repo.load(), repo.stamp());
        let window = windows.load().clamped();
        Self {
            config_dir,
            book,
            repo,
            windows,
            window,
            writer: Writer::start(),
        }
    }

    /// Gives the settings read at launch, before the center is installed.
    ///
    /// # Returns
    /// The settings.
    pub fn settings(&self) -> &Settings {
        self.book.settings()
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
        problems_summary(cx.language(), cx.global::<Self>().book.problems())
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

    /// Ends a write: puts the saved value back and says why when it failed.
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

    /// Reads the settings file again and uses what changed, unless a write is under way.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `always` - True to read even when the file's stamp did not change.
    fn read_again(cx: &mut App, always: bool) {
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
        if let Some(message) = problems_summary(cx.language(), &problems) {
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

/// Points the settings files at a home folder.
///
/// # Arguments
/// * `home` - The home folder.
///
/// # Returns
/// The files under `~/.config/rustle`, and `state.toml` in the app's state folder.
fn disk_config(home: &Path) -> DiskConfig {
    DiskConfig::new(Arc::new(RealFs), home.join(CONFIG_DIR), state_root_in(home))
}

/// Puts setting values into use across the app.
///
/// # Arguments
/// * `cx` - Application context.
/// * `changes` - The values to use.
fn apply(cx: &mut App, changes: &[SettingChange]) {
    for change in changes {
        match change {
            SettingChange::Language(preference) => set_language_preference(cx, *preference),
            SettingChange::ClickSound(on) => set_click_muted(cx, !on),
            SettingChange::Mode(mode) => set_theme_mode(cx, *mode),
            SettingChange::FontFamily(_)
            | SettingChange::FontSize(_)
            | SettingChange::LineHeight(_)
            | SettingChange::Ligatures(_)
            | SettingChange::TerminalCursor(_)
            | SettingChange::EditorCursor(_)
            | SettingChange::CursorBlink(_)
            | SettingChange::CompactBlocks(_) => TerminalSettings::apply(cx, change),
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
    use super::*;
    use rustle_core::config::ConfigFile;

    #[test]
    fn every_settings_file_is_inside_a_folder_the_purge_removes() {
        let home = Path::new("/Users/someone");
        let disk = disk_config(home);
        let roots = crate::purge::paths(home);
        let files = [
            ConfigFile::Settings,
            ConfigFile::Keymap,
            ConfigFile::Theme("nord".into()),
            ConfigFile::WindowState,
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
}
