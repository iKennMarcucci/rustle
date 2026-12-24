use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustle_core::config::{
    ConfigFile, FileIssue, FileProblem, Loaded, Stamp, StoreError, StoredTheme, WindowState,
};
use rustle_core::config_text::file_name;
use rustle_core::keymap::Keymap;
use rustle_core::platform::Platform;
use rustle_core::ports::{KeymapRepo, SettingsRepo, ThemeRepo, WindowStateRepo};
use rustle_core::settings::{SettingChange, Settings};
use rustle_core::theme::{ThemeBase, ThemeProblem, unique_slug};
use rustle_update::{MemoryRepo, UpdateMemory};

use crate::doc::Located;
use crate::fs::ConfigFs;
use crate::keymap_file::{read_keymap, write_keymap};
use crate::settings_file::{read_settings, write_setting};
use crate::state_file::{read_state, write_state};
use crate::theme_file::{read_theme, write_theme};
use crate::update_file::{read_update_memory, write_update_memory};

const THEMES_DIR: &str = "themes";

pub struct DiskConfig {
    platform: Platform,
    fs: Arc<dyn ConfigFs>,
    config_dir: PathBuf,
    state_dir: PathBuf,
}

impl DiskConfig {
    /// Creates the store over a config folder and a state folder.
    ///
    /// # Arguments
    /// * `platform` - The system whose shortcuts are kept; each has its own file.
    /// * `fs` - The file system.
    /// * `config_dir` - The folder of `config.toml`, the shortcuts and `themes`.
    /// * `state_dir` - The folder of `state.toml`.
    ///
    /// # Returns
    /// The store; nothing is created until something is written.
    pub fn new(
        platform: Platform,
        fs: Arc<dyn ConfigFs>,
        config_dir: PathBuf,
        state_dir: PathBuf,
    ) -> Self {
        Self {
            platform,
            fs,
            config_dir,
            state_dir,
        }
    }

    /// Gives the folder the user edits.
    ///
    /// # Returns
    /// The config folder.
    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    /// Gives the path of a configuration file.
    ///
    /// # Arguments
    /// * `file` - The file.
    ///
    /// # Returns
    /// Its full path.
    pub fn path(&self, file: &ConfigFile) -> PathBuf {
        let folder = match file {
            ConfigFile::Settings | ConfigFile::Keymap(_) | ConfigFile::Theme(_) => &self.config_dir,
            ConfigFile::WindowState | ConfigFile::UpdateMemory => &self.state_dir,
        };
        folder.join(file_name(file))
    }

    /// Names the file that holds the shortcuts of this system.
    ///
    /// # Returns
    /// The file.
    fn keymap_file(&self) -> ConfigFile {
        ConfigFile::Keymap(self.platform)
    }

    /// Gives the folder of the user's themes.
    ///
    /// # Returns
    /// The themes folder.
    pub fn themes_dir(&self) -> PathBuf {
        self.config_dir.join(THEMES_DIR)
    }

    /// Reads and parses one file.
    ///
    /// # Arguments
    /// * `file` - The file.
    /// * `parse` - Reads its text into a value and the problems found.
    /// * `default` - The value when the file is missing or unusable.
    ///
    /// # Returns
    /// The value, the file's problems, and whether it may be written.
    fn load_file<T>(
        &self,
        file: ConfigFile,
        parse: impl FnOnce(&str) -> Result<(T, Vec<Located>), Located>,
        default: T,
    ) -> Loaded<T> {
        let broken = |problem: Located, default| Loaded {
            value: default,
            problems: vec![located(&file, problem)],
            writable: false,
        };
        match self.fs.read(&self.path(&file)) {
            Ok(None) => Loaded::clean(default),
            Err(error) => broken((None, FileIssue::Unreadable(error.to_string())), default),
            Ok(Some(text)) => match parse(&text) {
                Ok((value, problems)) => Loaded {
                    value,
                    problems: problems
                        .into_iter()
                        .map(|problem| located(&file, problem))
                        .collect(),
                    writable: true,
                },
                Err(problem) => broken(problem, default),
            },
        }
    }

    /// Rewrites one file from its current text.
    ///
    /// # Arguments
    /// * `file` - The file.
    /// * `edit` - Builds the new text from the current one, or `None` when there is no file.
    ///
    /// # Errors
    /// Returns `Broken` when the current text does not parse, or the I/O error.
    fn edit_file(
        &self,
        file: ConfigFile,
        edit: impl FnOnce(Option<&str>) -> Result<String, Located>,
    ) -> Result<(), StoreError> {
        let path = self.path(&file);
        let current = self.fs.read(&path).map_err(io_error)?;
        let text = edit(current.as_deref()).map_err(|_| StoreError::Broken(file))?;
        self.fs.write(&path, &text).map_err(io_error)
    }

    /// Stamps the given files.
    ///
    /// # Arguments
    /// * `paths` - The files.
    ///
    /// # Returns
    /// The size and time of each file that exists.
    fn stamp_paths(&self, paths: &[PathBuf]) -> Stamp {
        Stamp(
            paths
                .iter()
                .filter_map(|path| {
                    let (size, modified) = self.fs.stamp(path)?;
                    Some((path.to_string_lossy().into_owned(), size, modified))
                })
                .collect(),
        )
    }

    /// Lists the theme files.
    ///
    /// # Returns
    /// The files' paths.
    ///
    /// # Errors
    /// Returns the I/O error.
    fn theme_files(&self) -> io::Result<Vec<PathBuf>> {
        self.fs.list(&self.themes_dir())
    }
}

impl SettingsRepo for DiskConfig {
    /// Reads `config.toml`.
    ///
    /// # Returns
    /// The settings and the file's problems.
    fn load(&self) -> Loaded<Settings> {
        self.load_file(ConfigFile::Settings, read_settings, Settings::default())
    }

    /// Writes one setting into `config.toml`.
    ///
    /// # Arguments
    /// * `change` - The new value.
    ///
    /// # Errors
    /// Returns `Broken` when the file does not parse, or the I/O error.
    fn write(&self, change: &SettingChange) -> Result<(), StoreError> {
        self.edit_file(ConfigFile::Settings, |text| write_setting(text, change))
    }

    /// Stamps `config.toml`.
    ///
    /// # Returns
    /// Its size and time.
    fn stamp(&self) -> Stamp {
        self.stamp_paths(&[self.path(&ConfigFile::Settings)])
    }
}

impl KeymapRepo for DiskConfig {
    /// Reads the shortcuts of this system.
    ///
    /// # Returns
    /// The keymap and the skipped entries.
    fn load(&self) -> Loaded<Keymap> {
        self.load_file(
            self.keymap_file(),
            |text| read_keymap(self.platform, text),
            Keymap::new(self.platform),
        )
    }

    /// Writes the overrides into this system's file.
    ///
    /// # Arguments
    /// * `keymap` - The keymap.
    ///
    /// # Errors
    /// Returns `Broken` when the file does not parse, or the I/O error.
    fn write(&self, keymap: &Keymap) -> Result<(), StoreError> {
        self.edit_file(self.keymap_file(), |text| write_keymap(text, keymap))
    }

    /// Stamps this system's shortcut file.
    ///
    /// # Returns
    /// Its size and time.
    fn stamp(&self) -> Stamp {
        self.stamp_paths(&[self.path(&self.keymap_file())])
    }
}

impl ThemeRepo for DiskConfig {
    /// Reads every theme file, keeping one theme per name.
    ///
    /// # Returns
    /// The usable themes and the problems of the others.
    fn load(&self) -> Loaded<Vec<StoredTheme>> {
        let files = match self.theme_files() {
            Ok(files) => files,
            Err(error) => {
                let problem = FileProblem {
                    file: ConfigFile::Theme(String::new()),
                    line: None,
                    issue: FileIssue::Unreadable(error.to_string()),
                };
                return Loaded {
                    value: Vec::new(),
                    problems: vec![problem],
                    writable: false,
                };
            }
        };
        let mut themes: Vec<StoredTheme> = Vec::new();
        let mut problems = Vec::new();
        for path in files {
            let slug = stem(&path);
            let file = ConfigFile::Theme(slug.clone());
            let text = match self.fs.read(&path) {
                Ok(Some(text)) => text,
                Ok(None) => continue,
                Err(error) => {
                    problems.push(located(
                        &file,
                        (None, FileIssue::Unreadable(error.to_string())),
                    ));
                    continue;
                }
            };
            match read_theme(&text) {
                Ok((base, notes)) => {
                    problems.extend(notes.into_iter().map(|note| located(&file, note)));
                    let names: Vec<&str> = themes
                        .iter()
                        .map(|stored| stored.base.name.as_str())
                        .collect();
                    let blocking: Vec<ThemeProblem> = base
                        .problems(&names)
                        .into_iter()
                        .filter(ThemeProblem::blocks_saving)
                        .collect();
                    if blocking.is_empty() {
                        themes.push(StoredTheme { slug, base });
                    } else {
                        problems.extend(
                            blocking
                                .into_iter()
                                .map(|problem| located(&file, (None, FileIssue::Theme(problem)))),
                        );
                    }
                }
                Err(errors) => {
                    problems.extend(errors.into_iter().map(|error| located(&file, error)))
                }
            }
        }
        Loaded {
            value: themes,
            problems,
            writable: true,
        }
    }

    /// Writes a theme file, choosing a free file name for a new theme.
    ///
    /// # Arguments
    /// * `slug` - The file stem of the theme being replaced, or `None`.
    /// * `theme` - The theme.
    ///
    /// # Returns
    /// The file stem written.
    ///
    /// # Errors
    /// Returns the I/O error.
    fn save(&self, slug: Option<&str>, theme: &ThemeBase) -> Result<String, StoreError> {
        let slug = match slug {
            Some(slug) => slug.to_string(),
            None => {
                let taken: Vec<String> = self
                    .theme_files()
                    .map_err(io_error)?
                    .iter()
                    .map(|path| stem(path))
                    .collect();
                unique_slug(&theme.name, &taken)
            }
        };
        self.fs
            .write(
                &self.path(&ConfigFile::Theme(slug.clone())),
                &write_theme(theme),
            )
            .map_err(io_error)?;
        Ok(slug)
    }

    /// Deletes a theme file.
    ///
    /// # Arguments
    /// * `slug` - The theme's file stem.
    ///
    /// # Errors
    /// Returns the I/O error.
    fn delete(&self, slug: &str) -> Result<(), StoreError> {
        self.fs
            .remove(&self.path(&ConfigFile::Theme(slug.into())))
            .map_err(io_error)
    }

    /// Stamps every theme file.
    ///
    /// # Returns
    /// The size and time of each.
    fn stamp(&self) -> Stamp {
        self.stamp_paths(&self.theme_files().unwrap_or_default())
    }
}

impl WindowStateRepo for DiskConfig {
    /// Reads `state.toml`.
    ///
    /// # Returns
    /// The saved state, cleaned; empty when missing or unreadable.
    fn load(&self) -> WindowState {
        match self.fs.read(&self.path(&ConfigFile::WindowState)) {
            Ok(Some(text)) => read_state(&text),
            _ => WindowState::default(),
        }
    }

    /// Writes `state.toml`.
    ///
    /// # Arguments
    /// * `state` - The state.
    ///
    /// # Errors
    /// Returns the I/O error.
    fn save(&self, state: &WindowState) -> Result<(), StoreError> {
        self.fs
            .write(&self.path(&ConfigFile::WindowState), &write_state(state))
            .map_err(io_error)
    }
}

/// Attaches a file to a located issue.
///
/// # Arguments
/// * `file` - The file.
/// * `problem` - The line and issue.
///
/// # Returns
/// The file problem.
fn located(file: &ConfigFile, (line, issue): Located) -> FileProblem {
    FileProblem {
        file: file.clone(),
        line,
        issue,
    }
}

/// Reads a file's name without its extension.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// The stem, or an empty text.
fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Turns an I/O error into a store error.
///
/// # Arguments
/// * `error` - The error.
///
/// # Returns
/// `StoreError::Io` with the error's text.
fn io_error(error: io::Error) -> StoreError {
    StoreError::Io(error.to_string())
}
impl MemoryRepo for DiskConfig {
    /// Reads `update.toml`.
    ///
    /// # Returns
    /// What the updater remembers; empty when the file is missing or unreadable.
    fn load(&self) -> UpdateMemory {
        match self.fs.read(&self.path(&ConfigFile::UpdateMemory)) {
            Ok(Some(text)) => read_update_memory(&text),
            _ => UpdateMemory::default(),
        }
    }

    /// Writes `update.toml`.
    ///
    /// # Arguments
    /// * `memory` - What the updater remembers.
    ///
    /// # Errors
    /// Returns the write error's text.
    fn save(&self, memory: &UpdateMemory) -> Result<(), String> {
        self.fs
            .write(
                &self.path(&ConfigFile::UpdateMemory),
                &write_update_memory(memory),
            )
            .map_err(|error| error.to_string())
    }
}
