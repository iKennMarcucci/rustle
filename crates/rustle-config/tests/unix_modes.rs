#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;

use rustle_config::{DiskConfig, RealFs};
use rustle_core::platform::Platform;
use rustle_core::ports::SettingsRepo;
use rustle_core::settings::SettingChange;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_write_creates_the_folder_and_file_with_public_modes() {
    let path = std::env::temp_dir().join(format!("rustle-config-modes-{}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    let scratch = Scratch(path);
    let config = DiskConfig::new(
        Platform::MacOs,
        Arc::new(RealFs),
        scratch.0.join("config"),
        scratch.0.join("state"),
    );
    SettingsRepo::write(&config, &SettingChange::FontSize(15.0)).unwrap();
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
