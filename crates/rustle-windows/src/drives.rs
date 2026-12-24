#![allow(unsafe_code)]

use std::fs::DirEntry;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, Prefix};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, QueryDosDeviceW,
};
use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetThreadErrorMode};

use crate::text::wide;

const MAX_TARGET: usize = 1024;
const MAX_NESTING: usize = 8;
const REDIRECTED: &str = r"\;";
const ANOTHER_PATH: &str = r"\??\";
const SERVER: &str = r"UNC\";

/// Tells whether a path leads to another machine, without asking that machine.
///
/// # Arguments
/// * `path` - An absolute path.
///
/// # Returns
/// True for `\\server\share` and for a drive letter given to one; what a link inside a drive leads to is not looked at.
pub fn is_remote(path: &Path) -> bool {
    leads_away(path, MAX_NESTING)
}

/// Follows the drives that stand for a folder of another one.
///
/// # Arguments
/// * `path` - An absolute path.
/// * `nesting` - How many more drives to follow.
///
/// # Returns
/// True when the path is not on a disk of this machine.
fn leads_away(path: &Path, nesting: usize) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return true;
    };
    let target = target(letter);
    match target.strip_prefix(ANOTHER_PATH) {
        Some(folder) => {
            folder.starts_with(SERVER) || nesting == 0 || leads_away(Path::new(folder), nesting - 1)
        }
        None => target.contains(REDIRECTED),
    }
}

/// Asks Windows what a drive letter stands for.
///
/// # Arguments
/// * `letter` - The letter.
///
/// # Returns
/// The device or folder, empty for a letter nobody uses.
fn target(letter: u8) -> String {
    let name = wide(format!("{}:", char::from(letter)));
    let mut buffer = [0u16; MAX_TARGET];
    let length = unsafe { QueryDosDeviceW(name.as_ptr(), buffer.as_mut_ptr(), MAX_TARGET as u32) };
    let end = buffer
        .iter()
        .take(length as usize)
        .position(|unit| *unit == 0)
        .unwrap_or(0);
    String::from_utf16_lossy(&buffer[..end])
}

/// Keeps Windows from asking for a disk in a window of its own when this thread looks into an empty drive.
pub fn expect_empty_drives() {
    unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, std::ptr::null_mut()) };
}

/// Reads what a listing already says about an entry, so that a link to a dead server costs nothing.
///
/// # Arguments
/// * `entry` - The entry.
///
/// # Returns
/// Whether it is a folder or a link to one, and whether Windows hides it.
pub fn folder_entry(entry: &DirEntry) -> (bool, bool) {
    let attributes = entry
        .metadata()
        .map_or(0, |metadata| metadata.file_attributes());
    (
        attributes & FILE_ATTRIBUTE_DIRECTORY != 0,
        attributes & FILE_ATTRIBUTE_HIDDEN != 0,
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    use windows_sys::Win32::System::Diagnostics::Debug::GetThreadErrorMode;

    use super::*;

    #[test]
    fn a_thread_that_reads_folders_asks_for_no_disk() {
        let modes = std::thread::spawn(|| {
            let before = unsafe { GetThreadErrorMode() };
            expect_empty_drives();
            [before, unsafe { GetThreadErrorMode() }]
        });
        assert_eq!(modes.join().unwrap(), [0, SEM_FAILCRITICALERRORS]);
    }

    struct Drive(&'static [&'static str]);

    impl Drive {
        fn give(
            letter: &'static str,
            add: (&str, &[&str]),
            remove: &'static [&'static str],
        ) -> Self {
            let status = Command::new(add.0).args(add.1).status().unwrap();
            assert!(status.success(), "{letter}");
            Self(remove)
        }
    }

    impl Drop for Drive {
        fn drop(&mut self) {
            Command::new(self.0[0]).args(&self.0[1..]).status().ok();
        }
    }

    #[test]
    fn servers_and_the_letters_given_to_them_are_told_from_disks() {
        for remote in [
            r"\\rustle-no-such-server\share",
            r"\\rustle-no-such-server\share\deep\folder",
            "//rustle-no-such-server/share",
            r"\\?\UNC\server\share",
            r"\\wsl$\Ubuntu",
            r"\\.\pipe",
        ] {
            assert!(is_remote(Path::new(remote)), "{remote}");
        }
        for local in [r"C:\", r"C:\Windows", r"\\?\C:\Windows", "relative", ""] {
            assert!(!is_remote(Path::new(local)), "{local}");
        }
        let folder = std::env::temp_dir().join(format!("rustle-drive-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let place = folder.to_str().unwrap();
        let _disk = Drive::give("Q:", ("subst", &["Q:", place]), &["subst", "Q:", "/d"]);
        assert!(!is_remote(Path::new(r"Q:\")));
        assert!(!is_remote(Path::new(r"U:\nobody")));
        if std::env::var_os("GITHUB_ACTIONS").is_some() {
            let share = r"\\localhost\C$";
            let _server = Drive::give(
                "R:",
                ("net", &["use", "R:", share]),
                &["net", "use", "R:", "/delete", "/y"],
            );
            assert!(is_remote(Path::new(r"R:\")));
            assert!(is_remote(Path::new(r"r:\Windows")));
            let _nested = Drive::give(
                "S:",
                ("subst", &["S:", r"R:\Windows"]),
                &["subst", "S:", "/d"],
            );
            assert!(is_remote(Path::new(r"S:\")));
            let _direct = Drive::give(
                "T:",
                ("subst", &["T:", r"\\localhost\C$\Windows"]),
                &["subst", "T:", "/d"],
            );
            assert!(is_remote(Path::new(r"T:\")));
        }
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_listing_says_what_is_a_folder_and_what_is_hidden() {
        let folder = std::env::temp_dir().join(format!("rustle-entry-{}", std::process::id()));
        fs::create_dir_all(folder.join("plain")).unwrap();
        fs::create_dir_all(folder.join("secret")).unwrap();
        fs::write(folder.join("file.txt"), "").unwrap();
        fs::write(folder.join(".dot"), "").unwrap();
        let hidden = Command::new("attrib")
            .arg("+h")
            .arg(folder.join("secret"))
            .status();
        assert!(hidden.unwrap().success());
        let link = |name: &str, target: &PathBuf| {
            Command::new("cmd")
                .args(["/d", "/c", "mklink", "/j"])
                .args([&folder.join(name), target])
                .status()
                .unwrap()
        };
        assert!(link("joined", &folder.join("plain")).success());
        let mut found: Vec<(String, bool, bool)> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let (is_folder, hidden) = folder_entry(&entry);
                (entry.file_name().into_string().unwrap(), is_folder, hidden)
            })
            .collect();
        found.sort();
        let expected = [
            (".dot", false, false),
            ("file.txt", false, false),
            ("joined", true, false),
            ("plain", true, false),
            ("secret", true, true),
        ]
        .map(|(name, is_folder, hidden)| (name.to_string(), is_folder, hidden));
        assert_eq!(found, expected);
        fs::remove_dir(folder.join("joined")).unwrap();
        fs::remove_dir_all(&folder).unwrap();
    }
}
