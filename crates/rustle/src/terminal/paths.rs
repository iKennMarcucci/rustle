use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use rustle_shell::PathScanner;

use crate::platform::listed_name;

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
}
