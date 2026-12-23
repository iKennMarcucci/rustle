use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rustle_alias::{AliasFs, Creation, FsError, FsErrorKind, MAX_FILE_BYTES};

use crate::platform::{create_folder, fill_and_swap};

const MAX_LINKS: usize = 40;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, Default)]
pub struct FileAliasFs;

impl AliasFs for FileAliasFs {
    fn read(&self, path: &Path) -> Result<Option<String>, FsError> {
        let real = self.resolve(path);
        let file = match File::open(&real) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(fs_error(&real, &error)),
        };
        let metadata = file.metadata().map_err(|error| fs_error(&real, &error))?;
        if !metadata.is_file() {
            return Err(FsError {
                path: real,
                kind: FsErrorKind::Other,
                message: "not a regular file".to_string(),
            });
        }
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| fs_error(&real, &error))?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err(FsError {
                path: real,
                kind: FsErrorKind::TooLarge,
                message: format!("larger than {MAX_FILE_BYTES} bytes"),
            });
        }
        String::from_utf8(bytes).map(Some).map_err(|_| FsError {
            path: real,
            kind: FsErrorKind::NotText,
            message: "not UTF-8 text".to_string(),
        })
    }

    fn write(&self, path: &Path, text: &str, creation: Creation) -> Result<(), FsError> {
        let real = self.resolve(path);
        write_atomic(&real, text, creation).map_err(|error| fs_error(&real, &error))
    }

    fn resolve(&self, path: &Path) -> PathBuf {
        let mut current = path.to_path_buf();
        for _ in 0..MAX_LINKS {
            let Ok(target) = fs::read_link(&current) else {
                return current;
            };
            current = match current.parent() {
                Some(parent) if target.is_relative() => parent.join(target),
                _ => target,
            };
        }
        current
    }
}

/// Replaces a file through a temporary sibling, keeping the access rights of the file it replaces.
///
/// # Arguments
/// * `path` - The real file, symlinks already followed.
/// * `text` - The new contents.
/// * `creation` - Who can read a file or folder that does not exist yet.
///
/// # Errors
/// Any I/O error; the temporary file is removed and the original stays as it was.
fn write_atomic(path: &Path, text: &str, creation: Creation) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no parent folder"))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    if !parent.is_dir() {
        create_folder(parent, creation)?;
    }
    let temp = parent.join(format!(
        ".{}.rustle-{}-{}",
        name.to_string_lossy(),
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let result = fill_and_swap(&temp, path, text, creation);
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Turns an I/O error into the port's error.
///
/// # Arguments
/// * `path` - The file involved.
/// * `error` - The error.
///
/// # Returns
/// `Denied` for permission and read-only errors, else `Other`.
fn fs_error(path: &Path, error: &io::Error) -> FsError {
    let kind = match error.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => FsErrorKind::Denied,
        _ => FsErrorKind::Other,
    };
    FsError {
        path: path.to_path_buf(),
        kind,
        message: error.to_string(),
    }
}
