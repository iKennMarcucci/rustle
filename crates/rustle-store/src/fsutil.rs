use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::platform::retry;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PurgeReport {
    pub removed: Vec<(PathBuf, u64)>,
    pub failed: Vec<(PathBuf, String)>,
}

impl PurgeReport {
    /// Adds up the bytes freed.
    ///
    /// # Returns
    /// The total size of everything removed.
    pub fn bytes_freed(&self) -> u64 {
        self.removed.iter().map(|(_, bytes)| bytes).sum()
    }
}

/// Measures a file or folder without following links.
///
/// # Arguments
/// * `path` - The file, link or folder.
///
/// # Returns
/// The total size in bytes; unreadable entries count as 0.
pub fn tree_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    fs::read_dir(path).map_or(0, |entries| {
        entries
            .flatten()
            .map(|entry| tree_size(&entry.path()))
            .sum()
    })
}

/// Removes a file, link or folder without following links.
///
/// # Arguments
/// * `path` - What to remove.
///
/// # Errors
/// Returns the I/O error.
pub fn remove_path(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        retry(|| fs::remove_dir_all(path))
    } else {
        retry(|| fs::remove_file(path))
    }
}

/// Removes whatever can go of a path that cannot go whole, without following links.
///
/// # Arguments
/// * `path` - The file, link or folder.
///
/// # Returns
/// The first thing that stays with the reason, or `None` when all of it went.
fn remove_rest(path: &Path) -> Option<(PathBuf, io::Error)> {
    let meta = fs::symlink_metadata(path).ok()?;
    let removed = if meta.is_dir() {
        let entries = fs::read_dir(path).into_iter().flatten().flatten();
        let stays = entries.fold(None, |stays, entry| {
            let rest = remove_rest(&entry.path());
            stays.or(rest)
        });
        if stays.is_some() {
            return stays;
        }
        fs::remove_dir(path)
    } else {
        fs::remove_file(path).or_else(|error| fs::remove_dir(path).map_err(|_| error))
    };
    let error = removed.err()?;
    Some((path.to_path_buf(), error))
}

/// Removes every given path that exists, as `rustle --purge-all-data` does.
///
/// # Arguments
/// * `paths` - Files or folders to remove; missing ones are skipped.
///
/// # Returns
/// What was removed whole with its size, and the first thing of each other one that stays with the reason.
pub fn purge(paths: &[PathBuf]) -> PurgeReport {
    let mut report = PurgeReport::default();
    for path in paths {
        if fs::symlink_metadata(path).is_err() {
            continue;
        }
        let bytes = tree_size(path);
        let stays = remove_path(path).err().and_then(|_| remove_rest(path));
        match stays {
            None => report.removed.push((path.clone(), bytes)),
            Some((entry, error)) => report.failed.push((entry, error.to_string())),
        }
    }
    report
}
