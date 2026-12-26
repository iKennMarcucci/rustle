#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::Arc;

use rustle_config::{DiskConfig, RealFs};
use rustle_core::platform::Platform;
use rustle_core::ports::SettingsRepo;
use rustle_core::settings::{SettingChange, Settings};

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("rustle-config-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn config(&self) -> DiskConfig {
        DiskConfig::new(
            Platform::MacOs,
            Arc::new(RealFs),
            self.0.join("config"),
            self.0.join("state"),
        )
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_write_creates_the_folder_and_file_with_public_modes() {
    let scratch = Scratch::new("modes");
    SettingsRepo::write(&scratch.config(), &SettingChange::FontSize(15.0)).unwrap();
    let folder = fs::metadata(scratch.0.join("config"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    let file = fs::metadata(scratch.0.join("config/config.toml"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!((folder, file), (0o755, 0o644));
}

#[test]
fn a_link_to_a_missing_file_or_folder_is_a_file_that_cannot_be_read() {
    let scratch = Scratch::new("links");
    let (link, target) = (scratch.0.join("config"), scratch.0.join("dotfiles"));
    let change = SettingChange::SessionDays(7);
    let config = scratch.config();
    assert_eq!(SettingsRepo::load(&config).unknown_limits(), Vec::new());
    symlink(&target, &link).unwrap();
    assert_eq!(SettingsRepo::load(&config).unknown_limits().len(), 7);
    fs::create_dir(&target).unwrap();
    assert!(SettingsRepo::load(&config).writable);
    let file = link.join("config.toml");
    symlink(scratch.0.join("shared.toml"), &file).unwrap();
    assert!(!SettingsRepo::load(&config).writable);
    assert!(SettingsRepo::write(&config, &change).is_err());
    assert!(file.is_symlink());
    fs::write(
        scratch.0.join("shared.toml"),
        "[limits.sessions]\ndays = 365\n",
    )
    .unwrap();
    let mut expected = Settings::default();
    expected.apply(SettingChange::SessionDays(365));
    assert_eq!(SettingsRepo::load(&config).value, expected);
}
