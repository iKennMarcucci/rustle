#![allow(unsafe_code)]

use std::path::{Path, PathBuf};
use std::ptr;

use rustle_core::dirs::{AppDirs, CONFIG_DIR};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_LocalAppData, FOLDERID_Profile,
    FOLDERID_ProgramFiles, FOLDERID_Programs, FOLDERID_System, SHGetKnownFolderPath,
};

use crate::edition::{TEST_COPY, TEST_COPY_NAME};
use crate::text::from_wide;

const STATE: &str = "Rustle";
const LOCAL_DATA: &str = r"AppData\Local";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    Profile,
    LocalData,
    Documents,
    Desktop,
    StartMenu,
    Programs,
    System,
}

/// Places Rustle's folders where programs of this user keep them.
///
/// # Returns
/// The settings in the profile and the rest in this PC's own application data, or all in the test copy's folder.
pub fn app_dirs() -> AppDirs {
    let home = known_folder(Folder::Profile).unwrap_or_default();
    let local = known_folder(Folder::LocalData).unwrap_or_else(|| home.join(LOCAL_DATA));
    let dirs = placed(&home, &local);
    if TEST_COPY {
        dirs.moved_to(&local.join(TEST_COPY_NAME))
    } else {
        dirs
    }
}

/// Places Rustle's folders in a profile.
///
/// # Arguments
/// * `home` - The profile folder.
/// * `local` - Its application data that never leaves this PC.
///
/// # Returns
/// The folders.
fn placed(home: &Path, local: &Path) -> AppDirs {
    let state = local.join(STATE);
    AppDirs {
        home: home.to_path_buf(),
        settings_home: home.to_path_buf(),
        config: home.join(CONFIG_DIR).components().collect(),
        cache: state.join("cache"),
        logs: state.join("logs"),
        state,
    }
}

/// Asks Windows where one of the user's or the system's folders is, wherever it was moved to.
///
/// # Arguments
/// * `folder` - Which folder.
///
/// # Returns
/// Its absolute path, or `None` when Windows does not know it.
pub fn known_folder(folder: Folder) -> Option<PathBuf> {
    let id = match folder {
        Folder::Profile => &FOLDERID_Profile,
        Folder::LocalData => &FOLDERID_LocalAppData,
        Folder::Documents => &FOLDERID_Documents,
        Folder::Desktop => &FOLDERID_Desktop,
        Folder::StartMenu => &FOLDERID_Programs,
        Folder::Programs => &FOLDERID_ProgramFiles,
        Folder::System => &FOLDERID_System,
    };
    let mut text = ptr::null_mut();
    let status = unsafe { SHGetKnownFolderPath(id, 0, ptr::null_mut(), &mut text) };
    let path = PathBuf::from(unsafe { from_wide(text) });
    unsafe { CoTaskMemFree(text.cast()) };
    (status >= 0 && path.is_absolute()).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_folder_is_found_and_matches_the_environment() {
        for (folder, variable) in [
            (Folder::Profile, "USERPROFILE"),
            (Folder::LocalData, "LOCALAPPDATA"),
            (Folder::Programs, "ProgramFiles"),
        ] {
            let found = known_folder(folder).unwrap();
            let expected = std::env::var(variable).unwrap();
            assert_eq!(
                found.to_string_lossy().to_lowercase(),
                expected.to_lowercase(),
                "{folder:?}"
            );
        }
        assert!(known_folder(Folder::Documents).is_some());
        assert!(known_folder(Folder::Desktop).is_some());
        let menu = known_folder(Folder::StartMenu).unwrap();
        assert!(menu.ends_with(r"Start Menu\Programs"), "{menu:?}");
        assert!(
            known_folder(Folder::System)
                .unwrap()
                .join("cmd.exe")
                .is_file()
        );
    }

    #[test]
    fn settings_live_in_the_profile_and_the_rest_in_local_data() {
        let dirs = app_dirs();
        let home = known_folder(Folder::Profile).unwrap();
        let local = known_folder(Folder::LocalData).unwrap();
        assert_eq!(dirs, placed(&home, &local));
        assert_eq!(dirs.config, home.join(".config").join("rustle"));
        assert_eq!(dirs.state, local.join("Rustle"));
        assert!(dirs.cache.starts_with(&dirs.state) && dirs.logs.starts_with(&dirs.state));
        assert!(dirs.is_default());
        let moved = dirs.moved_to(Path::new(r"D:\isolated"));
        assert!(
            moved
                .written()
                .iter()
                .all(|place| place.starts_with(r"D:\isolated"))
        );
    }
}
