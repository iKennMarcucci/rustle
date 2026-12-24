use std::fs;
use std::io;
use std::path::Path;

use rustle_update::Version;
use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;

use crate::registry::{set_number, set_text, text};

const ENTRY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\io.github.ikennmarcucci.Rustle_is1";
const FOLDER: &str = "Inno Setup: App Path";
const VERSION: &str = "DisplayVersion";
const MAJOR: [&str; 2] = ["VersionMajor", "MajorVersion"];
const MINOR: [&str; 2] = ["VersionMinor", "MinorVersion"];

/// Makes "Installed apps" say the version a folder holds, when the installer put Rustle there.
///
/// # Arguments
/// * `installed` - The folder.
/// * `version` - The version in it.
///
/// # Errors
/// Returns the Windows error when the entry cannot be written.
pub fn note(installed: &Path, version: &Version) -> io::Result<()> {
    note_in(ENTRY, installed, version)
}

/// Writes a version in one entry when it is about a folder and says another one.
///
/// # Arguments
/// * `entry` - The entry's key.
/// * `installed` - The folder.
/// * `version` - The version.
///
/// # Errors
/// Returns the Windows error.
fn note_in(entry: &str, installed: &Path, version: &Version) -> io::Result<()> {
    let read = |value| text(HKEY_CURRENT_USER, entry, value);
    let shown = version.to_string();
    let about_folder = read(FOLDER).is_some_and(|folder| {
        fs::canonicalize(folder)
            .ok()
            .is_some_and(|folder| fs::canonicalize(installed).ok() == Some(folder))
    });
    if !about_folder || read(VERSION).as_ref() == Some(&shown) {
        return Ok(());
    }
    for (values, number) in [(MAJOR, version.major), (MINOR, version.minor)] {
        for value in values {
            let number = u32::try_from(number).unwrap_or(u32::MAX);
            set_number(HKEY_CURRENT_USER, entry, value, number)?;
        }
    }
    set_text(HKEY_CURRENT_USER, entry, VERSION, &shown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{number, remove};

    #[test]
    fn only_the_entry_of_the_folder_is_brought_up_to_date() {
        let entry = format!(r"Software\Rustle entry test {}", std::process::id());
        let value = |name: &str| text(HKEY_CURRENT_USER, &entry, name);
        let folder = std::env::temp_dir();
        let version = Version::parse("0.12.3-rc.1").unwrap();
        note_in(&entry, &folder, &version).unwrap();
        assert_eq!(value(VERSION), None);
        let place = |place: &Path| {
            let place = place.to_string_lossy().to_uppercase();
            set_text(HKEY_CURRENT_USER, &entry, FOLDER, &place).unwrap();
        };
        place(&folder.join("."));
        set_text(HKEY_CURRENT_USER, &entry, VERSION, "0.6.0").unwrap();
        note_in(&entry, Path::new(r"C:\Windows"), &version).unwrap();
        assert_eq!(value(VERSION).as_deref(), Some("0.6.0"));
        note_in(&entry, &folder, &version).unwrap();
        assert_eq!(value(VERSION).as_deref(), Some("0.12.3-rc.1"));
        for (values, expected) in [(MAJOR, 0), (MINOR, 12)] {
            for name in values {
                assert_eq!(number(HKEY_CURRENT_USER, &entry, name), Some(expected));
            }
        }
        remove(HKEY_CURRENT_USER, &entry).unwrap();
    }
}
