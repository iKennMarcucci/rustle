use std::path::{Path, PathBuf};

pub const DATA_ROOT_VARIABLE: &str = "RUSTLE_DATA_ROOT";
pub const CONFIG_DIR: &str = ".config/rustle";
pub const LOCK_FILE: &str = "rustle.lock";
const MAC_STATE: &str = "Library/Application Support/io.github.ikennmarcucci.Rustle";
const MAC_CACHE: &str = "Library/Caches/io.github.ikennmarcucci.Rustle";
const MAC_LOGS: &str = "Library/Logs/Rustle";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    pub home: PathBuf,
    pub settings_home: PathBuf,
    pub config: PathBuf,
    pub state: PathBuf,
    pub cache: PathBuf,
    pub logs: PathBuf,
}

impl AppDirs {
    /// Places Rustle's folders where macOS apps keep them.
    ///
    /// # Arguments
    /// * `home` - The user's home folder.
    ///
    /// # Returns
    /// The folders, all inside the home folder.
    pub fn macos(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            settings_home: home.to_path_buf(),
            config: home.join(CONFIG_DIR),
            state: home.join(MAC_STATE),
            cache: home.join(MAC_CACHE),
            logs: home.join(MAC_LOGS),
        }
    }

    /// Moves every folder Rustle writes to under one root, for isolated runs.
    ///
    /// # Arguments
    /// * `root` - The new root.
    ///
    /// # Returns
    /// The moved folders; the user's home stays.
    pub fn moved_to(self, root: &Path) -> Self {
        Self {
            home: self.home,
            settings_home: root.to_path_buf(),
            config: root.join(CONFIG_DIR).components().collect(),
            state: root.join("state"),
            cache: root.join("cache"),
            logs: root.join("logs"),
        }
    }

    /// Tells whether the folders are the user's own, not an isolated run's.
    ///
    /// # Returns
    /// False after `moved_to`.
    pub fn is_default(&self) -> bool {
        self.settings_home == self.home
    }

    /// Lists every folder Rustle writes to.
    ///
    /// # Returns
    /// The state, settings, logs and cache folders.
    pub fn written(&self) -> [&Path; 4] {
        [&self.state, &self.config, &self.logs, &self.cache]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_folders_live_under_the_home_folder() {
        let home = Path::new("/Users/someone");
        let dirs = AppDirs::macos(home);
        assert_eq!(dirs.home, home);
        assert_eq!(dirs.config, home.join(".config/rustle"));
        assert_eq!(
            dirs.state,
            home.join("Library/Application Support/io.github.ikennmarcucci.Rustle")
        );
        assert_eq!(
            dirs.cache,
            home.join("Library/Caches/io.github.ikennmarcucci.Rustle")
        );
        assert_eq!(dirs.logs, home.join("Library/Logs/Rustle"));
        assert!(dirs.is_default());
    }

    #[test]
    fn a_data_root_moves_every_folder_and_keeps_the_home() {
        let home = Path::new("/Users/someone");
        let root = Path::new("/tmp/isolated");
        let dirs = AppDirs::macos(home).moved_to(root);
        assert_eq!(dirs.home, home);
        assert!(!dirs.is_default());
        for folder in dirs.written() {
            assert!(folder.starts_with(root), "{folder:?}");
        }
        assert_eq!(dirs.config, dirs.settings_home.join(CONFIG_DIR));
    }
}
