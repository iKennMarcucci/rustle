use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::UNIX_EPOCH;

const FOLDER_MODE: u32 = 0o755;
const FILE_MODE: u32 = 0o644;
const TOML: &str = "toml";

static TEMPORARY_COUNTER: AtomicU64 = AtomicU64::new(0);

pub trait ConfigFs: Send + Sync {
    /// Reads a text file.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Returns
    /// The text, or `None` when there is no file.
    ///
    /// # Errors
    /// Returns the I/O error, `InvalidData` for text that is not UTF-8, `NotFound` for a broken link.
    fn read(&self, path: &Path) -> io::Result<Option<String>>;

    /// Replaces a file in one step, creating its folder when missing.
    ///
    /// # Arguments
    /// * `path` - The file.
    /// * `text` - The new contents.
    ///
    /// # Errors
    /// Returns the I/O error; the old file is then untouched and no temporary file is left.
    fn write(&self, path: &Path, text: &str) -> io::Result<()>;

    /// Lists the `.toml` files of a folder.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    ///
    /// # Returns
    /// The files sorted by path; none when the folder does not exist.
    ///
    /// # Errors
    /// Returns the I/O error.
    fn list(&self, folder: &Path) -> io::Result<Vec<PathBuf>>;

    /// Deletes a file; a missing file is not an error.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Errors
    /// Returns the I/O error.
    fn remove(&self, path: &Path) -> io::Result<()>;

    /// Gives a file's size and modification time.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Returns
    /// Bytes and nanoseconds since 1970, or `None` when there is no file.
    fn stamp(&self, path: &Path) -> Option<(u64, i128)>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RealFs;

impl ConfigFs for RealFs {
    /// Reads a text file.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Returns
    /// The text, or `None` when there is no file.
    ///
    /// # Errors
    /// Returns the I/O error.
    fn read(&self, path: &Path) -> io::Result<Option<String>> {
        match fs::read_to_string(path) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound && !is_link_broken(path) => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Writes a temporary file beside the target, flushes it to disk and renames it over the target.
    ///
    /// # Arguments
    /// * `path` - The file.
    /// * `text` - The new contents.
    ///
    /// # Errors
    /// Returns the I/O error after removing the temporary file.
    fn write(&self, path: &Path, text: &str) -> io::Result<()> {
        let folder = path
            .parent()
            .ok_or_else(|| io::Error::other("the file has no folder"))?;
        DirBuilder::new()
            .recursive(true)
            .mode(FOLDER_MODE)
            .create(folder)?;
        let temporary = temporary_path(path)?;
        let written = write_new(&temporary, text).and_then(|()| fs::rename(&temporary, path));
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        written
    }

    /// Lists the `.toml` files of a folder.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    ///
    /// # Returns
    /// The files sorted by path.
    ///
    /// # Errors
    /// Returns the I/O error.
    fn list(&self, folder: &Path) -> io::Result<Vec<PathBuf>> {
        let entries = match fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut files = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if is_toml(&path) && path.is_file() {
                files.push(path);
            }
        }
        files.sort();
        Ok(files)
    }

    /// Deletes a file.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Errors
    /// Returns the I/O error.
    fn remove(&self, path: &Path) -> io::Result<()> {
        match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Gives a file's size and modification time.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Returns
    /// Bytes and nanoseconds since 1970.
    fn stamp(&self, path: &Path) -> Option<(u64, i128)> {
        let metadata = fs::metadata(path).ok()?;
        let modified = metadata.modified().ok()?;
        let nanos = match modified.duration_since(UNIX_EPOCH) {
            Ok(after) => after.as_nanos() as i128,
            Err(before) => -(before.duration().as_nanos() as i128),
        };
        Some((metadata.len(), nanos))
    }
}

/// Tells whether a file is missing because a link on the way to it leads nowhere.
///
/// # Arguments
/// * `path` - The missing file.
///
/// # Returns
/// True when the file or one of its folders is a link to something that is not there.
fn is_link_broken(path: &Path) -> bool {
    path.ancestors()
        .any(|part| part.is_symlink() && !part.exists())
}

/// Names a temporary file in the target's folder that no other write uses.
///
/// # Arguments
/// * `path` - The target file.
///
/// # Returns
/// A hidden path such as `.config.toml.1234.0.tmp`.
///
/// # Errors
/// Returns an error when the target has no file name.
fn temporary_path(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("the file has no name"))?
        .to_string_lossy();
    let count = TEMPORARY_COUNTER.fetch_add(1, Ordering::Relaxed);
    Ok(path.with_file_name(format!(".{name}.{}.{count}.tmp", std::process::id())))
}

/// Creates a new file with the given text and flushes it to disk.
///
/// # Arguments
/// * `path` - A path that must not exist yet.
/// * `text` - The contents.
///
/// # Errors
/// Returns the I/O error.
fn write_new(path: &Path, text: &str) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(FILE_MODE)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// Tells whether a path names a TOML file.
///
/// # Arguments
/// * `path` - The path.
///
/// # Returns
/// True for a `.toml` extension.
fn is_toml(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == TOML)
}

#[derive(Debug, Default)]
struct MemoryFiles {
    files: BTreeMap<PathBuf, (String, i128)>,
    failure: Option<io::ErrorKind>,
    clock: i128,
}

#[derive(Debug, Default)]
pub struct MemoryFs {
    state: Mutex<MemoryFiles>,
}

impl MemoryFs {
    /// Creates an empty file system.
    ///
    /// # Returns
    /// The file system.
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts a file in place, as a user editing it would.
    ///
    /// # Arguments
    /// * `path` - The file.
    /// * `text` - The contents.
    pub fn put(&self, path: &Path, text: &str) {
        let mut state = self.lock();
        state.clock += 1;
        let clock = state.clock;
        state
            .files
            .insert(path.to_path_buf(), (text.to_string(), clock));
    }

    /// Reads a file directly, without the forced failure.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Returns
    /// The contents, or `None` when there is no file.
    pub fn get(&self, path: &Path) -> Option<String> {
        self.lock().files.get(path).map(|(text, _)| text.clone())
    }

    /// Lists every file.
    ///
    /// # Returns
    /// The paths, sorted.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.lock().files.keys().cloned().collect()
    }

    /// Makes every later operation fail, or work again with `None`.
    ///
    /// # Arguments
    /// * `failure` - The error kind to return.
    pub fn fail_with(&self, failure: Option<io::ErrorKind>) {
        self.lock().failure = failure;
    }

    /// Locks the files, recovering them after a panic in another test thread.
    ///
    /// # Returns
    /// The guard.
    fn lock(&self) -> MutexGuard<'_, MemoryFiles> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Locks the files unless a failure is forced.
    ///
    /// # Returns
    /// The guard.
    ///
    /// # Errors
    /// Returns the forced failure.
    fn checked(&self) -> io::Result<MutexGuard<'_, MemoryFiles>> {
        let state = self.lock();
        match state.failure {
            Some(kind) => Err(io::Error::from(kind)),
            None => Ok(state),
        }
    }
}

impl ConfigFs for MemoryFs {
    /// Reads a file.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Returns
    /// The text, or `None` when there is no file.
    ///
    /// # Errors
    /// Returns the forced failure.
    fn read(&self, path: &Path) -> io::Result<Option<String>> {
        Ok(self
            .checked()?
            .files
            .get(path)
            .map(|(text, _)| text.clone()))
    }

    /// Replaces a file.
    ///
    /// # Arguments
    /// * `path` - The file.
    /// * `text` - The new contents.
    ///
    /// # Errors
    /// Returns the forced failure.
    fn write(&self, path: &Path, text: &str) -> io::Result<()> {
        let mut state = self.checked()?;
        state.clock += 1;
        let clock = state.clock;
        state
            .files
            .insert(path.to_path_buf(), (text.to_string(), clock));
        Ok(())
    }

    /// Lists the `.toml` files directly inside a folder.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    ///
    /// # Returns
    /// The files sorted by path.
    ///
    /// # Errors
    /// Returns the forced failure.
    fn list(&self, folder: &Path) -> io::Result<Vec<PathBuf>> {
        Ok(self
            .checked()?
            .files
            .keys()
            .filter(|path| path.parent() == Some(folder) && is_toml(path))
            .cloned()
            .collect())
    }

    /// Deletes a file.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Errors
    /// Returns the forced failure.
    fn remove(&self, path: &Path) -> io::Result<()> {
        self.checked()?.files.remove(path);
        Ok(())
    }

    /// Gives a file's size and write counter.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Returns
    /// Bytes and the counter value of its last write.
    fn stamp(&self, path: &Path) -> Option<(u64, i128)> {
        self.lock()
            .files
            .get(path)
            .map(|(text, clock)| (text.len() as u64, *clock))
    }
}
