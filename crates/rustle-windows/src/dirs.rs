#![allow(unsafe_code)]

use std::path::PathBuf;
use std::ptr;

use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Documents, FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramFiles,
    FOLDERID_RoamingAppData, FOLDERID_System, SHGetKnownFolderPath,
};

use crate::text::from_wide;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    Profile,
    LocalData,
    RoamingData,
    Documents,
    Programs,
    System,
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
        Folder::RoamingData => &FOLDERID_RoamingAppData,
        Folder::Documents => &FOLDERID_Documents,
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
            (Folder::RoamingData, "APPDATA"),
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
        assert!(
            known_folder(Folder::System)
                .unwrap()
                .join("cmd.exe")
                .is_file()
        );
    }
}
