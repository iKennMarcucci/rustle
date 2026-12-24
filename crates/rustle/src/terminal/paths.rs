use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use rustle_core::path_style::{is_absolute, native};
use rustle_core::platform::Platform;
use rustle_shell::{PathScanner, ShellKind};

use crate::platform::{expect_empty_drives, is_remote, listed_name};

struct Listing {
    modified: SystemTime,
    names: Vec<String>,
}

#[derive(Default)]
pub struct PathCache {
    listings: Mutex<HashMap<PathBuf, Listing>>,
}

impl PathScanner for PathCache {
    fn executables(&self, directory: &Path) -> Vec<String> {
        expect_empty_drives();
        let Ok(modified) = fs::metadata(directory).and_then(|metadata| metadata.modified()) else {
            return Vec::new();
        };
        let mut listings = self.listings.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(listing) = listings.get(directory)
            && listing.modified == modified
        {
            return listing.names.clone();
        }
        let names = read_executables(directory);
        listings.insert(
            directory.to_path_buf(),
            Listing {
                modified,
                names: names.clone(),
            },
        );
        names
    }

    fn is_directory(&self, path: &Path) -> bool {
        path.is_dir()
    }
}

/// Reads the folder a shell reported.
///
/// # Arguments
/// * `platform` - Where the shell runs.
/// * `reported` - What it said.
///
/// # Returns
/// The path as the system opens it, or `None` for a place that is no folder, such as `HKLM:\Software`.
pub fn folder_of_disk(platform: Platform, reported: &str) -> Option<PathBuf> {
    let folder = native(platform, reported);
    is_absolute(platform, &folder).then(|| PathBuf::from(folder))
}

/// Leaves the folders of other machines out of a `PATH`, because one that does not answer takes long to say so.
///
/// # Arguments
/// * `kind` - The shell family; only those that run on Windows are looked at.
/// * `path` - The value the shell reported.
///
/// # Returns
/// The value with the folders of this machine.
pub fn local_folders(kind: ShellKind, path: &str) -> String {
    if matches!(kind, ShellKind::Zsh | ShellKind::Other) {
        return path.to_string();
    }
    let local: Vec<&str> = path
        .split(';')
        .filter(|folder| !is_remote(Path::new(folder.trim().trim_matches('"'))))
        .collect();
    local.join(";")
}

/// Lists the commands a folder of `PATH` gives, following symbolic links.
///
/// # Arguments
/// * `directory` - The folder.
///
/// # Returns
/// The names that run something, or on Windows every file; empty when the folder cannot be read.
fn read_executables(directory: &Path) -> Vec<String> {
    fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| listed_name(&entry.path()))
        .collect()
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod unix_tests;

    use super::*;

    #[test]
    fn only_folders_of_a_disk_are_folders() {
        for (reported, folder) in [
            (r"C:\Users", Some(r"C:\Users")),
            ("/c/Users", Some(r"C:\Users")),
            (r"\\server\share", Some(r"\\server\share")),
            (r"HKLM:\Software", None),
            (r"Env:\", None),
            ("", None),
        ] {
            let found = folder_of_disk(Platform::Windows, reported);
            assert_eq!(found.as_deref(), folder.map(Path::new), "{reported}");
        }
        let found = folder_of_disk(Platform::MacOs, "/Users/ana");
        assert_eq!(found.as_deref(), Some(Path::new("/Users/ana")));
    }

    #[test]
    fn a_search_path_of_unix_stays_as_it_is() {
        let path = "/usr/bin:/bin;x";
        assert_eq!(local_folders(ShellKind::Zsh, path), path);
    }
}
