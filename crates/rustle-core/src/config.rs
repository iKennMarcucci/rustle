use std::sync::{Mutex, MutexGuard};

use crate::keymap::{Keymap, KeymapProblem};
use crate::metrics::size::{SIDEBAR_MAX, SIDEBAR_MIN};
use crate::platform::Platform;
use crate::ports::{KeymapRepo, SettingsRepo, ThemeRepo, WindowStateRepo};
use crate::settings::{SettingChange, SettingKey, SettingProblem, Settings};
use crate::theme::{Appearance, ThemeBase, ThemeProblem, unique_slug};

pub const MIN_VISIBLE_WIDTH: f32 = 200.0;
pub const MIN_VISIBLE_HEIGHT: f32 = 120.0;
pub const MIN_WINDOW_WIDTH: f32 = 480.0;
pub const MIN_WINDOW_HEIGHT: f32 = 320.0;
pub const MAX_WINDOW_SIDE: f32 = 16384.0;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ConfigFile {
    Settings,
    Keymap(Platform),
    Theme(String),
    WindowState,
    UpdateMemory,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FileIssue {
    Unreadable(String),
    Unparsable(String),
    UnknownKey(String),
    Setting(SettingProblem),
    Keymap(KeymapProblem),
    MissingValue(String),
    BadValue { key: String, text: String },
    Theme(ThemeProblem),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileProblem {
    pub file: ConfigFile,
    pub line: Option<usize>,
    pub issue: FileIssue,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Loaded<T> {
    pub value: T,
    pub problems: Vec<FileProblem>,
    pub writable: bool,
}

impl<T> Loaded<T> {
    /// Wraps a value read without problems.
    ///
    /// # Arguments
    /// * `value` - The value.
    ///
    /// # Returns
    /// The value, writable, with no problems.
    pub fn clean(value: T) -> Self {
        Self {
            value,
            problems: Vec::new(),
            writable: true,
        }
    }
}

impl Loaded<Settings> {
    /// Names the limits whose chosen value the file does not tell.
    ///
    /// # Returns
    /// All for an unusable file, else the refused ones and the unset ones an unknown key may mean.
    pub fn unknown_limits(&self) -> Vec<SettingKey> {
        let defaults = Settings::default();
        let is_unknown = |key: SettingKey| {
            let unset = self.value.get(key) == defaults.get(key);
            self.problems.iter().any(|problem| match &problem.issue {
                FileIssue::Setting(refused) => refused.key == key,
                FileIssue::UnknownKey(path) => unset && is_beside(path, key),
                _ => false,
            })
        };
        SettingKey::ALL
            .into_iter()
            .filter(|key| key.is_limit() && (!self.writable || is_unknown(*key)))
            .collect()
    }
}

/// Tells whether a setting lives in the table an unknown path is in, or under it.
///
/// # Arguments
/// * `path` - The unknown path.
/// * `key` - The setting.
///
/// # Returns
/// True for `limits.sessions.days` beside `limits.sessions.day`, `limits.session` or `limits`.
fn is_beside(path: &str, key: SettingKey) -> bool {
    let table = path.rsplit_once('.').map_or(path, |(table, _)| table);
    key.path()
        .strip_prefix(table)
        .is_some_and(|rest| rest.starts_with('.'))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    Broken(ConfigFile),
    Io(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Stamp(pub Vec<(String, u64, i128)>);

#[derive(Debug, Clone, PartialEq)]
pub struct StoredTheme {
    pub slug: String,
    pub base: ThemeBase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportNote {
    GradientAccent,
    GradientBackground,
    BackgroundImage,
    AppearanceGuessed(Appearance),
    SkippedKey(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    pub base: ThemeBase,
    pub notes: Vec<(Option<usize>, ImportNote)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Frame {
    /// Measures how much of this frame lies inside another.
    ///
    /// # Arguments
    /// * `other` - The other frame, such as a display's visible area.
    ///
    /// # Returns
    /// The width and height of the overlap; zero when they do not meet.
    pub fn overlap(&self, other: &Frame) -> (f32, f32) {
        let width = (self.x + self.width).min(other.x + other.width) - self.x.max(other.x);
        let height = (self.y + self.height).min(other.y + other.height) - self.y.max(other.y);
        (width.max(0.0), height.max(0.0))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedWindow {
    pub frame: Frame,
    pub display: Option<String>,
    pub maximized: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WindowState {
    pub window: Option<SavedWindow>,
    pub sidebar_width: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayArea {
    pub id: String,
    pub frame: Frame,
}

impl WindowState {
    /// Drops values no window could use and brings the sidebar width inside its limits.
    ///
    /// # Returns
    /// The cleaned state.
    pub fn clamped(self) -> Self {
        let usable = |frame: &Frame| {
            [frame.x, frame.y, frame.width, frame.height]
                .iter()
                .all(|value| value.is_finite())
                && (MIN_WINDOW_WIDTH..=MAX_WINDOW_SIDE).contains(&frame.width)
                && (MIN_WINDOW_HEIGHT..=MAX_WINDOW_SIDE).contains(&frame.height)
        };
        Self {
            window: self.window.filter(|saved| usable(&saved.frame)),
            sidebar_width: self
                .sidebar_width
                .filter(|width| width.is_finite())
                .map(|width| width.clamp(SIDEBAR_MIN, SIDEBAR_MAX)),
        }
    }

    /// Decides on which display, and where on it, the window reopens.
    ///
    /// # Arguments
    /// * `displays` - Each connected display and its area, in the coordinates window frames use.
    /// * `forced` - A display the window must open on, such as the live-test one.
    ///
    /// # Returns
    /// The display id and the saved frame when enough of it is visible there, else `None`.
    pub fn restore(
        &self,
        displays: &[DisplayArea],
        forced: Option<&str>,
    ) -> Option<(String, Frame)> {
        let saved = self.window.as_ref()?;
        let target = forced.or(saved.display.as_deref());
        let display = match target {
            Some(id) => displays.iter().find(|display| display.id == id)?,
            None => displays.first()?,
        };
        let (width, height) = saved.frame.overlap(&display.frame);
        (width >= MIN_VISIBLE_WIDTH && height >= MIN_VISIBLE_HEIGHT)
            .then(|| (display.id.clone(), saved.frame))
    }
}

#[derive(Debug, Default)]
struct MemoryState {
    settings: Settings,
    keymap: Keymap,
    themes: Vec<StoredTheme>,
    window: WindowState,
    problems: Vec<FileProblem>,
    writes: Vec<SettingChange>,
    failure: Option<StoreError>,
    broken: bool,
    revision: i128,
}

#[derive(Debug, Default)]
pub struct MemoryConfig {
    state: Mutex<MemoryState>,
}

impl MemoryConfig {
    /// Creates an empty store that starts on the defaults.
    ///
    /// # Returns
    /// The store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes every later write fail with an error, or succeed again with `None`.
    ///
    /// # Arguments
    /// * `failure` - The error to return.
    pub fn fail_with(&self, failure: Option<StoreError>) {
        self.lock().failure = failure;
    }

    /// Marks the files as broken: loads report it and writes are refused.
    ///
    /// # Arguments
    /// * `problems` - The problems a load reports.
    pub fn break_files(&self, problems: Vec<FileProblem>) {
        let mut state = self.lock();
        state.broken = true;
        state.problems = problems;
    }

    /// Changes a setting as an edit made outside the app would.
    ///
    /// # Arguments
    /// * `change` - The new value.
    pub fn edit_outside(&self, change: SettingChange) {
        let mut state = self.lock();
        state.settings.apply(change);
        state.revision += 1;
    }

    /// Lists the setting writes made so far.
    ///
    /// # Returns
    /// Every written change, oldest first.
    pub fn writes(&self) -> Vec<SettingChange> {
        self.lock().writes.clone()
    }

    /// Locks the state, recovering it after a panic in another test thread.
    ///
    /// # Returns
    /// The guard.
    fn lock(&self) -> MutexGuard<'_, MemoryState> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Checks whether a write may happen and counts it.
    ///
    /// # Arguments
    /// * `file` - The file being written.
    ///
    /// # Returns
    /// The locked state, to make the write.
    ///
    /// # Errors
    /// The forced failure, or `Broken` while the files are broken.
    fn writing(&self, file: ConfigFile) -> Result<MutexGuard<'_, MemoryState>, StoreError> {
        let mut state = self.lock();
        if let Some(failure) = state.failure.clone() {
            return Err(failure);
        }
        if state.broken {
            return Err(StoreError::Broken(file));
        }
        state.revision += 1;
        Ok(state)
    }

    /// Wraps a loaded value with the store's problems.
    ///
    /// # Arguments
    /// * `value` - The value.
    ///
    /// # Returns
    /// The value, writable unless the files are broken.
    fn loaded<T>(&self, value: T) -> Loaded<T> {
        let state = self.lock();
        Loaded {
            value,
            problems: state.problems.clone(),
            writable: !state.broken,
        }
    }

    /// Stamps the store with its revision.
    ///
    /// # Returns
    /// A stamp that changes on every write.
    fn revision_stamp(&self) -> Stamp {
        Stamp(vec![("memory".into(), 0, self.lock().revision)])
    }
}

impl SettingsRepo for MemoryConfig {
    /// Reads the settings.
    ///
    /// # Returns
    /// The settings with the store's problems.
    fn load(&self) -> Loaded<Settings> {
        let settings = self.lock().settings.clone();
        self.loaded(settings)
    }

    /// Writes one setting.
    ///
    /// # Arguments
    /// * `change` - The new value.
    ///
    /// # Errors
    /// The forced failure, or `Broken`.
    fn write(&self, change: &SettingChange) -> Result<(), StoreError> {
        let mut state = self.writing(ConfigFile::Settings)?;
        state.settings.apply(change.clone());
        state.writes.push(change.clone());
        Ok(())
    }

    /// Stamps the settings.
    ///
    /// # Returns
    /// The store's revision.
    fn stamp(&self) -> Stamp {
        self.revision_stamp()
    }
}

impl KeymapRepo for MemoryConfig {
    /// Reads the keymap.
    ///
    /// # Returns
    /// The keymap with the store's problems.
    fn load(&self) -> Loaded<Keymap> {
        let keymap = self.lock().keymap.clone();
        self.loaded(keymap)
    }

    /// Writes the keymap.
    ///
    /// # Arguments
    /// * `keymap` - The keymap.
    ///
    /// # Errors
    /// The forced failure, or `Broken`.
    fn write(&self, keymap: &Keymap) -> Result<(), StoreError> {
        self.writing(ConfigFile::Keymap(keymap.platform()))?.keymap = keymap.clone();
        Ok(())
    }

    /// Stamps the keymap.
    ///
    /// # Returns
    /// The store's revision.
    fn stamp(&self) -> Stamp {
        self.revision_stamp()
    }
}

impl ThemeRepo for MemoryConfig {
    /// Reads the user's themes.
    ///
    /// # Returns
    /// The themes with the store's problems.
    fn load(&self) -> Loaded<Vec<StoredTheme>> {
        let themes = self.lock().themes.clone();
        self.loaded(themes)
    }

    /// Writes a theme.
    ///
    /// # Arguments
    /// * `slug` - The theme's file stem, or `None` for a new theme.
    /// * `theme` - The theme.
    ///
    /// # Returns
    /// The file stem used.
    ///
    /// # Errors
    /// The forced failure, or `Broken`.
    fn save(&self, slug: Option<&str>, theme: &ThemeBase) -> Result<String, StoreError> {
        let file = ConfigFile::Theme(slug.unwrap_or_default().to_string());
        let mut state = self.writing(file)?;
        let slug = match slug {
            Some(slug) => slug.to_string(),
            None => {
                let taken: Vec<String> = state
                    .themes
                    .iter()
                    .map(|stored| stored.slug.clone())
                    .collect();
                unique_slug(&theme.name, &taken)
            }
        };
        state.themes.retain(|stored| stored.slug != slug);
        state.themes.push(StoredTheme {
            slug: slug.clone(),
            base: theme.clone(),
        });
        Ok(slug)
    }

    /// Deletes a theme.
    ///
    /// # Arguments
    /// * `slug` - The theme's file stem.
    ///
    /// # Errors
    /// The forced failure, or `Broken`.
    fn delete(&self, slug: &str) -> Result<(), StoreError> {
        self.writing(ConfigFile::Theme(slug.into()))?
            .themes
            .retain(|stored| stored.slug != slug);
        Ok(())
    }

    /// Stamps the themes.
    ///
    /// # Returns
    /// The store's revision.
    fn stamp(&self) -> Stamp {
        self.revision_stamp()
    }
}

impl WindowStateRepo for MemoryConfig {
    /// Reads the window state.
    ///
    /// # Returns
    /// The saved state, cleaned.
    fn load(&self) -> WindowState {
        self.lock().window.clone().clamped()
    }

    /// Writes the window state.
    ///
    /// # Arguments
    /// * `state` - The state.
    ///
    /// # Errors
    /// The forced failure.
    fn save(&self, state: &WindowState) -> Result<(), StoreError> {
        let mut locked = self.lock();
        if let Some(failure) = locked.failure.clone() {
            return Err(failure);
        }
        locked.window = state.clone();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{SettingIssue, SettingKey};
    use crate::theme::dark_base;

    fn frame(x: f32, y: f32, width: f32, height: f32) -> Frame {
        Frame {
            x,
            y,
            width,
            height,
        }
    }

    fn display(id: &str, frame: Frame) -> DisplayArea {
        DisplayArea {
            id: id.into(),
            frame,
        }
    }

    fn saved(frame: Frame, display: Option<&str>) -> WindowState {
        WindowState {
            window: Some(SavedWindow {
                frame,
                display: display.map(String::from),
                maximized: false,
            }),
            sidebar_width: None,
        }
    }

    fn placed(id: &str, frame: Frame) -> Option<(String, Frame)> {
        Some((id.to_string(), frame))
    }

    #[test]
    fn a_saved_frame_comes_back_while_enough_of_it_is_visible() {
        let main = display("main", frame(0.0, 0.0, 1920.0, 1080.0));
        let window = frame(100.0, 100.0, 1000.0, 700.0);
        let only = std::slice::from_ref(&main);
        assert_eq!(
            saved(window, Some("main")).restore(only, None),
            placed("main", window)
        );
        assert_eq!(
            saved(window, None).restore(only, None),
            placed("main", window)
        );
        let edge = frame(1920.0 - 200.0, 1080.0 - 120.0, 800.0, 600.0);
        assert_eq!(
            saved(edge, Some("main")).restore(only, None),
            placed("main", edge)
        );
        let barely = frame(1920.0 - 199.0, 100.0, 800.0, 600.0);
        assert_eq!(saved(barely, Some("main")).restore(only, None), None);
        let above = frame(100.0, -700.0 + 119.0, 1000.0, 700.0);
        assert_eq!(saved(above, Some("main")).restore(only, None), None);
        assert_eq!(WindowState::default().restore(only, None), None);
        assert_eq!(saved(window, None).restore(&[], None), None);
    }

    #[test]
    fn the_window_goes_back_to_its_own_display_while_it_is_connected() {
        let main = display("main", frame(0.0, 0.0, 1920.0, 1080.0));
        let side = display("side", frame(0.0, 0.0, 1280.0, 800.0));
        let window = frame(1000.0, 100.0, 1000.0, 600.0);
        let both = [main.clone(), side.clone()];
        assert_eq!(
            saved(window, Some("main")).restore(&both, None),
            placed("main", window)
        );
        let on_side = frame(100.0, 100.0, 1000.0, 600.0);
        assert_eq!(
            saved(on_side, Some("side")).restore(&both, None),
            placed("side", on_side)
        );
        assert_eq!(
            saved(window, Some("side")).restore(&both, None),
            placed("side", window)
        );
        let past_side = frame(1100.0, 100.0, 1000.0, 600.0);
        assert_eq!(saved(past_side, Some("side")).restore(&both, None), None);
        assert_eq!(saved(on_side, Some("gone")).restore(&both, None), None);
    }

    #[test]
    fn a_display_away_from_the_origin_keeps_its_windows() {
        let main = display("main", frame(0.0, 0.0, 1920.0, 1080.0));
        let left = display("left", frame(-1280.0, 200.0, 1280.0, 800.0));
        let both = [main, left];
        let window = frame(-1200.0, 300.0, 1000.0, 600.0);
        assert_eq!(
            saved(window, Some("left")).restore(&both, None),
            placed("left", window)
        );
        assert_eq!(saved(window, Some("main")).restore(&both, None), None);
    }

    #[test]
    fn a_forced_display_overrides_the_saved_one() {
        let main = display("main", frame(0.0, 0.0, 1920.0, 1080.0));
        let side = display("side", frame(0.0, 0.0, 1280.0, 800.0));
        let window = frame(1000.0, 100.0, 1000.0, 600.0);
        let displays = [main, side];
        assert_eq!(
            saved(window, Some("main")).restore(&displays, Some("side")),
            placed("side", window)
        );
        let wide = frame(1100.0, 100.0, 700.0, 600.0);
        assert_eq!(
            saved(wide, Some("main")).restore(&displays, Some("side")),
            None
        );
        assert_eq!(
            saved(wide, Some("side")).restore(&displays, Some("main")),
            placed("main", wide)
        );
        assert_eq!(
            saved(window, Some("main")).restore(&displays, Some("gone")),
            None
        );
    }

    #[test]
    fn clamping_drops_unusable_frames_and_bounds_the_sidebar() {
        let state = WindowState {
            window: Some(SavedWindow {
                frame: frame(0.0, 0.0, 100.0, 100.0),
                display: None,
                maximized: false,
            }),
            sidebar_width: Some(9000.0),
        }
        .clamped();
        assert_eq!(state.window, None);
        assert_eq!(state.sidebar_width, Some(SIDEBAR_MAX));
        let state = WindowState {
            window: Some(SavedWindow {
                frame: frame(f32::NAN, 0.0, 800.0, 600.0),
                display: None,
                maximized: false,
            }),
            sidebar_width: Some(10.0),
        }
        .clamped();
        assert_eq!(state.window, None);
        assert_eq!(state.sidebar_width, Some(SIDEBAR_MIN));
        let good = saved(frame(-50.0, 20.0, 480.0, 320.0), None).clamped();
        assert!(good.window.is_some());
        assert_eq!(
            WindowState {
                sidebar_width: Some(f32::INFINITY),
                window: None
            }
            .clamped()
            .sidebar_width,
            None
        );
    }

    fn loaded(issues: Vec<FileIssue>, writable: bool) -> Loaded<Settings> {
        let problem = |issue| FileProblem {
            file: ConfigFile::Settings,
            line: None,
            issue,
        };
        Loaded {
            value: Settings::default(),
            problems: issues.into_iter().map(problem).collect(),
            writable,
        }
    }

    #[test]
    fn a_file_that_cannot_be_used_tells_no_limit() {
        for issue in [
            FileIssue::Unreadable("in use".into()),
            FileIssue::Unparsable("expected `=`".into()),
        ] {
            let unknown = loaded(vec![issue], false).unknown_limits();
            assert_eq!(unknown.len(), 7);
            assert!(unknown.into_iter().all(SettingKey::is_limit));
        }
        assert!(loaded(Vec::new(), true).unknown_limits().is_empty());
    }

    #[test]
    fn a_refused_limit_is_unknown_alone() {
        let refused = |key| {
            FileIssue::Setting(SettingProblem {
                key,
                issue: SettingIssue::EmptyText,
            })
        };
        let issues = vec![refused(SettingKey::FontSize), refused(SettingKey::JobDays)];
        assert_eq!(
            loaded(issues, true).unknown_limits(),
            vec![SettingKey::JobDays]
        );
    }

    #[test]
    fn an_unknown_key_may_mean_any_limit_beside_it_that_is_not_set() {
        let unknown = |path: &str| {
            let mut loaded = loaded(vec![FileIssue::UnknownKey(path.into())], true);
            loaded.value.apply(SettingChange::SessionCount(50));
            loaded.unknown_limits()
        };
        let sessions = [
            SettingKey::SessionDays,
            SettingKey::SessionMegabytes,
            SettingKey::TotalMegabytes,
        ];
        assert_eq!(unknown("limits.sessions.day"), sessions);
        for path in ["limits.session", "limits.sessions", "limits"] {
            assert_eq!(unknown(path).len(), 6, "{path}");
        }
        for path in ["font.sizes", "limit", "days"] {
            assert!(unknown(path).is_empty(), "{path}");
        }
    }

    #[test]
    fn settings_problems_name_each_broken_key() {
        let mut settings = Settings::default();
        assert!(settings.problems().is_empty());
        settings.apply(SettingChange::FontSize(80.0));
        settings.apply(SettingChange::Redact(vec!["x".into()]));
        let keys: Vec<SettingKey> = settings
            .problems()
            .into_iter()
            .map(|problem| problem.key)
            .collect();
        assert_eq!(keys, vec![SettingKey::FontSize, SettingKey::Redact]);
        assert!(matches!(
            settings.problems()[0].issue,
            SettingIssue::OutOfRange { .. }
        ));
    }

    #[test]
    fn the_memory_store_records_writes_and_fails_on_demand() {
        let store = MemoryConfig::new();
        let before = SettingsRepo::stamp(&store);
        assert_eq!(
            SettingsRepo::write(&store, &SettingChange::FontSize(15.0)),
            Ok(())
        );
        assert_ne!(SettingsRepo::stamp(&store), before);
        assert_eq!(SettingsRepo::load(&store).value.font.size, 15.0);
        assert_eq!(store.writes(), vec![SettingChange::FontSize(15.0)]);
        store.fail_with(Some(StoreError::Io("disk full".into())));
        assert_eq!(
            SettingsRepo::write(&store, &SettingChange::FontSize(16.0)),
            Err(StoreError::Io("disk full".into()))
        );
        assert_eq!(SettingsRepo::load(&store).value.font.size, 15.0);
        store.fail_with(None);
        store.break_files(vec![FileProblem {
            file: ConfigFile::Settings,
            line: Some(3),
            issue: FileIssue::Unparsable("expected `=`".into()),
        }]);
        let loaded = SettingsRepo::load(&store);
        assert!(!loaded.writable);
        assert_eq!(loaded.problems.len(), 1);
        assert_eq!(
            SettingsRepo::write(&store, &SettingChange::FontSize(16.0)),
            Err(StoreError::Broken(ConfigFile::Settings))
        );
    }

    #[test]
    fn the_memory_store_gives_new_themes_unique_slugs() {
        let store = MemoryConfig::new();
        let mut theme = dark_base();
        theme.name = "Nord".into();
        assert_eq!(
            ThemeRepo::save(&store, None, &theme),
            Ok("nord".to_string())
        );
        theme.name = "NORD!".into();
        assert_eq!(
            ThemeRepo::save(&store, None, &theme),
            Ok("nord-2".to_string())
        );
        theme.appearance = Appearance::Light;
        assert_eq!(
            ThemeRepo::save(&store, Some("nord"), &theme),
            Ok("nord".to_string())
        );
        assert_eq!(ThemeRepo::load(&store).value.len(), 2);
        assert_eq!(store.delete("nord"), Ok(()));
        let left: Vec<String> = ThemeRepo::load(&store)
            .value
            .into_iter()
            .map(|stored| stored.slug)
            .collect();
        assert_eq!(left, vec!["nord-2"]);
    }
}
