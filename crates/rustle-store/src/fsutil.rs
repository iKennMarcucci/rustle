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

    /// Adds a later purge of the same places, which alone tells what is left.
    ///
    /// # Arguments
    /// * `later` - Its report.
    pub fn follow(&mut self, later: Self) {
        for (path, bytes) in later.removed {
            match self.removed.iter_mut().find(|(known, _)| *known == path) {
                Some((_, freed)) => *freed += bytes,
                None => self.removed.push((path, bytes)),
            }
        }
        self.failed = later.failed;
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

/// Removes a path, or all of it but one file and the folders that lead there.
///
/// # Arguments
/// * `path` - The file, link or folder.
/// * `kept` - The file to leave, when it is in there and not behind a link.
///
/// # Returns
/// The first other thing that stays with the reason, or `None` when all of it went.
fn remove_except(path: &Path, kept: Option<&Path>) -> Option<(PathBuf, io::Error)> {
    if kept == Some(path) {
        return None;
    }
    let leads_there = kept.is_some_and(|file| file.starts_with(path) && file.exists())
        && fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    if !leads_there {
        return remove_path(path).err().and_then(|_| remove_rest(path));
    }
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries.flatten(),
        Err(error) => return Some((path.to_path_buf(), error)),
    };
    let stays = entries.fold(None, |stays, entry| {
        let rest = remove_except(&entry.path(), kept);
        stays.or(rest)
    });
    stays.or_else(|| {
        let error = retry(|| fs::remove_dir(path)).err()?;
        (error.kind() != io::ErrorKind::DirectoryNotEmpty).then(|| (path.to_path_buf(), error))
    })
}

/// Removes every given path that exists, as `rustle --purge-all-data` does.
///
/// # Arguments
/// * `paths` - Files or folders to remove; missing ones are skipped.
///
/// # Returns
/// What was removed whole with its size, and the first thing of each other one that stays with the reason.
pub fn purge(paths: &[PathBuf]) -> PurgeReport {
    purge_all(paths, None)
}

/// Removes every given path that exists, except one file and the folders that lead there.
///
/// # Arguments
/// * `paths` - Files or folders to remove; missing ones are skipped.
/// * `kept` - The file to leave.
///
/// # Returns
/// The report of `purge`, in which the file and its folders do not count as left.
pub fn purge_except(paths: &[PathBuf], kept: &Path) -> PurgeReport {
    purge_all(paths, Some(kept))
}

/// Removes every given path that exists and notes how each one went.
///
/// # Arguments
/// * `paths` - Files or folders to remove; missing ones are skipped.
/// * `kept` - A file to leave.
///
/// # Returns
/// What was removed, and the first thing of each other path that stays with the reason.
fn purge_all(paths: &[PathBuf], kept: Option<&Path>) -> PurgeReport {
    let mut report = PurgeReport::default();
    for path in paths {
        if fs::symlink_metadata(path).is_err() {
            continue;
        }
        let bytes = tree_size(path);
        match remove_except(path, kept) {
            None => report.removed.push((path.clone(), bytes)),
            Some((entry, error)) => report.failed.push((entry, error.to_string())),
        }
    }
    report
}
