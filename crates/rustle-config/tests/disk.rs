#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustle_config::{ConfigFs, DiskConfig, MemoryFs, RealFs};
use rustle_core::config::{ConfigFile, FileIssue, Frame, SavedWindow, StoreError, WindowState};
use rustle_core::keymap::{Keymap, Shortcut};
use rustle_core::platform::Platform;
use rustle_core::ports::{KeymapRepo, SettingsRepo, ThemeRepo, WindowStateRepo};
use rustle_core::settings::{SettingChange, Settings};
use rustle_core::theme::{ThemeProblem, dark_base, light_base};
use rustle_update::{MemoryRepo, UpdateMemory, Version};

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

    fn files(&self) -> Vec<String> {
        let mut found = Vec::new();
        collect(&self.0, &self.0, &mut found);
        found.sort();
        found
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn collect(root: &Path, folder: &Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(root, &path, found);
        } else {
            found.push(
                path.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/"),
            );
        }
    }
}

fn memory() -> (Arc<MemoryFs>, DiskConfig) {
    let fs = Arc::new(MemoryFs::new());
    let config = DiskConfig::new(
        Platform::MacOs,
        fs.clone(),
        PathBuf::from("/home/.config/rustle"),
        PathBuf::from("/home/state"),
    );
    (fs, config)
}

#[test]
fn missing_files_give_defaults_and_create_nothing() {
    let scratch = Scratch::new("missing");
    let config = scratch.config();
    let settings = SettingsRepo::load(&config);
    assert_eq!(settings.value, Settings::default());
    assert!(settings.problems.is_empty() && settings.writable);
    assert_eq!(KeymapRepo::load(&config).value, Keymap::default());
    assert!(ThemeRepo::load(&config).value.is_empty());
    assert_eq!(WindowStateRepo::load(&config), WindowState::default());
    assert_eq!(SettingsRepo::stamp(&config).0.len(), 0);
    assert!(scratch.files().is_empty());
    assert!(!scratch.0.join("config").exists());
}

#[test]
fn a_write_creates_the_folder_and_file() {
    let scratch = Scratch::new("write");
    let config = scratch.config();
    SettingsRepo::write(&config, &SettingChange::FontSize(15.0)).unwrap();
    assert_eq!(scratch.files(), vec!["config/config.toml"]);
    assert_eq!(
        fs::read_to_string(scratch.0.join("config/config.toml")).unwrap(),
        "[font]\nsize = 15\n"
    );
    assert_eq!(SettingsRepo::load(&config).value.font.size, 15.0);
}

#[test]
fn a_broken_file_gives_defaults_refuses_writes_and_stays_untouched() {
    let scratch = Scratch::new("broken");
    let config = scratch.config();
    let path = scratch.0.join("config/config.toml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let broken = "[font]\nsize = 15\nfamily = \"Menlo\n";
    fs::write(&path, broken).unwrap();
    let loaded = SettingsRepo::load(&config);
    assert_eq!(loaded.value, Settings::default());
    assert!(!loaded.writable);
    assert_eq!(loaded.problems.len(), 1);
    assert_eq!(loaded.problems[0].file, ConfigFile::Settings);
    assert_eq!(loaded.problems[0].line, Some(3));
    assert!(matches!(loaded.problems[0].issue, FileIssue::Unparsable(_)));
    assert_eq!(
        SettingsRepo::write(&config, &SettingChange::FontSize(9.0)),
        Err(StoreError::Broken(ConfigFile::Settings))
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), broken);
    assert_eq!(scratch.files(), vec!["config/config.toml"]);
}

#[test]
fn a_failed_write_leaves_no_temporary_file_and_the_old_file_in_place() {
    let scratch = Scratch::new("atomic");
    let target = scratch.0.join("config/keymap.toml");
    fs::create_dir_all(target.join("blocker")).unwrap();
    let error = RealFs
        .write(&target, "\"session.new\" = \"cmd-y\"\n")
        .unwrap_err();
    assert_ne!(error.kind(), io::ErrorKind::NotFound);
    let left: Vec<String> = fs::read_dir(scratch.0.join("config"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, vec!["keymap.toml"]);
    assert!(target.join("blocker").is_dir());
}

#[test]
fn a_bad_value_costs_only_that_key_and_is_reported() {
    let (fs, config) = memory();
    fs.put(
        Path::new("/home/.config/rustle/config.toml"),
        "[font]\nsize = 99\nfamily = \"Menlo\"\n",
    );
    let loaded = SettingsRepo::load(&config);
    assert!(loaded.writable);
    assert_eq!(loaded.value.font.family, "Menlo");
    assert_eq!(loaded.value.font.size, 13.0);
    assert_eq!(loaded.problems.len(), 1);
    assert_eq!(loaded.problems[0].line, Some(2));
}

#[test]
fn stamps_change_when_a_file_changes() {
    let (fs, config) = memory();
    let before = SettingsRepo::stamp(&config);
    SettingsRepo::write(&config, &SettingChange::Ligatures(true)).unwrap();
    let written = SettingsRepo::stamp(&config);
    assert_ne!(written, before);
    fs.put(
        Path::new("/home/.config/rustle/config.toml"),
        "[font]\nligatures = false\n",
    );
    assert_ne!(SettingsRepo::stamp(&config), written);
    assert!(!SettingsRepo::load(&config).value.font.ligatures);
}

#[test]
fn io_failures_are_reported_and_leave_defaults() {
    let (fs, config) = memory();
    fs.fail_with(Some(io::ErrorKind::PermissionDenied));
    let loaded = SettingsRepo::load(&config);
    assert!(!loaded.writable);
    assert!(matches!(loaded.problems[0].issue, FileIssue::Unreadable(_)));
    assert!(matches!(
        SettingsRepo::write(&config, &SettingChange::FontSize(9.0)),
        Err(StoreError::Io(_))
    ));
    assert!(!ThemeRepo::load(&config).writable);
}

#[test]
fn keymap_overrides_round_trip_through_the_file() {
    let (fs, config) = memory();
    let mut keymap = Keymap::default();
    keymap.set("session.new", vec![Shortcut::parse("cmd-y").unwrap()]);
    KeymapRepo::write(&config, &keymap).unwrap();
    assert_eq!(
        fs.get(Path::new("/home/.config/rustle/keymap.toml")),
        Some("\"session.new\" = \"cmd-y\"\n".to_string())
    );
    assert_eq!(KeymapRepo::load(&config).value, keymap);
}

#[test]
fn windows_shortcuts_never_touch_the_file_of_a_mac_that_shares_the_folder() {
    let folder = Path::new("/home/.config/rustle");
    let mac = "# mine\n\"session.new\" = \"cmd-y\"\n";
    let fs = Arc::new(MemoryFs::new());
    fs.put(&folder.join("keymap.toml"), mac);
    let on = |platform| {
        DiskConfig::new(
            platform,
            fs.clone(),
            folder.to_path_buf(),
            PathBuf::from("/home/state"),
        )
    };
    let windows = on(Platform::Windows);
    let mut keymap = KeymapRepo::load(&windows).value;
    assert_eq!(keymap, Keymap::new(Platform::Windows));
    keymap.set(
        "session.new",
        vec![Shortcut::parse("ctrl-shift-y").unwrap()],
    );
    keymap.set("app.menu", Vec::new());
    KeymapRepo::write(&windows, &keymap).unwrap();
    assert_eq!(
        fs.get(&folder.join("keymap.windows.toml")),
        Some("\"session.new\" = \"ctrl-shift-y\"\n\"app.menu\" = \"\"\n".to_string())
    );
    assert_eq!(KeymapRepo::load(&windows).value, keymap);
    KeymapRepo::write(&windows, &Keymap::new(Platform::Windows)).unwrap();
    assert_eq!(fs.get(&folder.join("keymap.toml")), Some(mac.to_string()));
    let own = KeymapRepo::load(&on(Platform::MacOs)).value;
    assert_eq!(
        own.shortcuts_of("session.new"),
        vec![Shortcut::parse("cmd-y").unwrap()]
    );
}

#[test]
fn themes_round_trip_with_free_file_names() {
    let scratch = Scratch::new("themes");
    let config = scratch.config();
    let mut nord = dark_base();
    nord.name = "Nord".into();
    assert_eq!(
        ThemeRepo::save(&config, None, &nord),
        Ok("nord".to_string())
    );
    let mut other = light_base();
    other.name = "nord!".into();
    assert_eq!(
        ThemeRepo::save(&config, None, &other),
        Ok("nord-2".to_string())
    );
    let loaded = ThemeRepo::load(&config);
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    let slugs: Vec<&str> = loaded
        .value
        .iter()
        .map(|stored| stored.slug.as_str())
        .collect();
    assert_eq!(slugs, vec!["nord-2", "nord"]);
    assert_eq!(loaded.value[1].base, nord);
    nord.accent = light_base().accent;
    assert_eq!(
        ThemeRepo::save(&config, Some("nord"), &nord),
        Ok("nord".to_string())
    );
    assert_eq!(ThemeRepo::load(&config).value[1].base.accent, nord.accent);
    config.delete("nord").unwrap();
    assert_eq!(scratch.files(), vec!["config/themes/nord-2.toml"]);
}

#[test]
fn clashing_and_broken_theme_files_are_reported_and_skipped() {
    let (fs, config) = memory();
    let mut first = dark_base();
    first.name = "Ocean".into();
    ThemeRepo::save(&config, Some("a-ocean"), &first).unwrap();
    first.name = "OCEAN".into();
    ThemeRepo::save(&config, Some("b-ocean"), &first).unwrap();
    ThemeRepo::save(&config, Some("c-builtin"), &dark_base()).unwrap();
    fs.put(
        Path::new("/home/.config/rustle/themes/d-broken.toml"),
        "name = \"Broken\"\n",
    );
    fs.put(
        Path::new("/home/.config/rustle/themes/notes.txt"),
        "ignored",
    );
    let loaded = ThemeRepo::load(&config);
    let slugs: Vec<&str> = loaded
        .value
        .iter()
        .map(|stored| stored.slug.as_str())
        .collect();
    assert_eq!(slugs, vec!["a-ocean"]);
    let issue_of = |slug: &str| {
        loaded
            .problems
            .iter()
            .find(|problem| problem.file == ConfigFile::Theme(slug.into()))
            .map(|problem| problem.issue.clone())
    };
    assert_eq!(
        issue_of("b-ocean"),
        Some(FileIssue::Theme(ThemeProblem::DuplicateName))
    );
    assert_eq!(
        issue_of("c-builtin"),
        Some(FileIssue::Theme(ThemeProblem::ReservedName))
    );
    assert!(matches!(
        issue_of("d-broken"),
        Some(FileIssue::MissingValue(_))
    ));
}

#[test]
fn window_state_round_trips_and_is_clamped() {
    let scratch = Scratch::new("state");
    let config = scratch.config();
    let state = WindowState {
        window: Some(SavedWindow {
            frame: Frame {
                x: 10.0,
                y: 20.0,
                width: 1000.0,
                height: 700.0,
            },
            display: Some("display-1".into()),
            maximized: false,
        }),
        sidebar_width: Some(9999.0),
    };
    WindowStateRepo::save(&config, &state).unwrap();
    assert_eq!(scratch.files(), vec!["state/state.toml"]);
    let loaded = WindowStateRepo::load(&config);
    assert_eq!(loaded.window, state.window);
    assert_eq!(
        loaded.sidebar_width,
        Some(rustle_core::metrics::size::SIDEBAR_MAX)
    );
}

#[test]
fn update_memory_round_trips_beside_the_window_state() {
    let scratch = Scratch::new("update");
    let config = scratch.config();
    assert_eq!(MemoryRepo::load(&config), UpdateMemory::default());
    assert!(scratch.files().is_empty());
    let kept = UpdateMemory {
        last_check: Some(1_800_000_000),
        etag: Some("W/\"abc\"".into()),
        skipped: Version::parse("0.5.1"),
        staged: Version::parse("0.5.2-rc.1"),
    };
    MemoryRepo::save(&config, &kept).unwrap();
    assert_eq!(scratch.files(), vec!["state/update.toml"]);
    assert_eq!(MemoryRepo::load(&config), kept);
    WindowStateRepo::save(&config, &WindowState::default()).unwrap();
    assert_eq!(MemoryRepo::load(&config), kept);
    let (fs, broken) = memory();
    fs.fail_with(Some(io::ErrorKind::PermissionDenied));
    assert!(MemoryRepo::save(&broken, &UpdateMemory::default()).is_err());
}

#[test]
fn every_file_lives_under_the_two_folders_purge_removes() {
    let (_, config) = memory();
    for file in [
        ConfigFile::Settings,
        ConfigFile::Keymap(Platform::MacOs),
        ConfigFile::Theme("nord".into()),
    ] {
        assert!(
            config.path(&file).starts_with("/home/.config/rustle"),
            "{file:?}"
        );
    }
    for file in [ConfigFile::WindowState, ConfigFile::UpdateMemory] {
        assert!(config.path(&file).starts_with("/home/state"), "{file:?}");
    }
    assert_eq!(config.config_dir(), Path::new("/home/.config/rustle"));
}

#[test]
fn a_theme_file_is_listed_whatever_the_case_of_its_extension() {
    let scratch = Scratch::new("extension");
    fs::write(scratch.0.join("Nord.TOML"), "").unwrap();
    fs::write(scratch.0.join("notes.txt"), "").unwrap();
    assert_eq!(
        RealFs.list(&scratch.0).unwrap(),
        [scratch.0.join("Nord.TOML")]
    );
}
