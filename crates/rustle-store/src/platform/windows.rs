#![allow(unsafe_code)]

use std::ffi::{CString, OsStr};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::thread;
use std::time::Duration;

use rustle_alias::Creation;
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
    ERROR_UNABLE_TO_MOVE_REPLACEMENT, ERROR_UNABLE_TO_MOVE_REPLACEMENT_2,
    ERROR_UNABLE_TO_REMOVE_REPLACED,
};
use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

use crate::segment::{Codec, DEFLATE};

const ATTEMPTS: u32 = 10;
const FIRST_PAUSE: Duration = Duration::from_millis(25);

pub const CODECS: &[Codec] = &[DEFLATE];

/// Gives a path the form SQLite opens.
///
/// # Arguments
/// * `path` - The database file.
///
/// # Returns
/// The path in UTF-8, or `None` when it is not Unicode or holds a NUL.
pub fn sqlite_path(path: &Path) -> Option<CString> {
    CString::new(path.to_str()?).ok()
}

/// Creates a folder and its missing parents, with the access rights of the profile it is in.
///
/// # Arguments
/// * `path` - The folder.
///
/// # Errors
/// Returns the I/O error.
pub fn private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)
}

/// Leaves the options as they are, because a file inherits its folder's access rights.
///
/// # Arguments
/// * `options` - The options.
///
/// # Returns
/// The same options.
pub fn private_file(options: &mut OpenOptions) -> &mut OpenOptions {
    options
}

/// Runs a rename or removal again, with growing pauses, while another program holds the file.
///
/// # Arguments
/// * `operation` - The operation.
///
/// # Errors
/// Returns the operation's last error.
pub fn retry(mut operation: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for attempt in 1..ATTEMPTS {
        match operation() {
            Err(error) if is_in_use(&error) => thread::sleep(FIRST_PAUSE * attempt),
            result => return result,
        }
    }
    operation()
}

/// Tells whether an error can mean that another program has the file open.
///
/// # Arguments
/// * `error` - The error.
///
/// # Returns
/// True for access denied, for sharing and lock violations and for a swap that stopped.
fn is_in_use(error: &io::Error) -> bool {
    error
        .raw_os_error()
        .and_then(|code| u32::try_from(code).ok())
        .is_some_and(|code| {
            matches!(
                code,
                ERROR_ACCESS_DENIED
                    | ERROR_SHARING_VIOLATION
                    | ERROR_LOCK_VIOLATION
                    | ERROR_UNABLE_TO_REMOVE_REPLACED
                    | ERROR_UNABLE_TO_MOVE_REPLACEMENT
                    | ERROR_UNABLE_TO_MOVE_REPLACEMENT_2
            )
        })
}

/// Creates the folder of an alias or startup file.
///
/// # Arguments
/// * `folder` - The missing folder.
/// * `_creation` - Not needed: the folder inherits its access rights.
///
/// # Errors
/// Returns the I/O error.
pub fn create_folder(folder: &Path, _creation: Creation) -> io::Result<()> {
    fs::create_dir_all(folder)
}

/// Writes a temporary file and puts it in the target's place, keeping the access rights of a file that was there.
///
/// # Arguments
/// * `temp` - The temporary file, which must not exist.
/// * `path` - The file to replace.
/// * `bytes` - The contents.
/// * `_creation` - Not needed: a new file inherits its access rights.
///
/// # Errors
/// Any I/O error.
pub fn fill_and_swap(
    temp: &Path,
    path: &Path,
    bytes: &[u8],
    _creation: Creation,
) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    match fs::metadata(path) {
        Ok(_) => {
            let backup = temp.with_added_extension("bak");
            retry(|| replace(temp, path, &backup))?;
            let _ = retry(|| fs::remove_file(&backup));
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => retry(|| fs::rename(temp, path)),
        Err(error) => Err(error),
    }
}

/// Swaps an existing file for a new one, leaving the old one as a backup.
///
/// # Arguments
/// * `new` - The file with the new contents.
/// * `path` - The existing file.
/// * `backup` - Where the old file goes.
///
/// # Errors
/// Returns the error from `ReplaceFileW` with the old file in its place, or one that says where it is.
fn replace(new: &Path, path: &Path, backup: &Path) -> io::Result<()> {
    let (target, source, spare) = (
        wide(path.as_os_str()),
        wide(new.as_os_str()),
        wide(backup.as_os_str()),
    );
    let replaced = unsafe {
        ReplaceFileW(
            target.as_ptr(),
            source.as_ptr(),
            spare.as_ptr(),
            0,
            ptr::null(),
            ptr::null(),
        )
    };
    if replaced == 0 {
        return Err(put_back(backup, path, io::Error::last_os_error()));
    }
    Ok(())
}

/// Puts the old file back when a swap stopped half-way.
///
/// # Arguments
/// * `backup` - Where the old file is then.
/// * `path` - Its place.
/// * `error` - Why the swap stopped.
///
/// # Returns
/// The same error, or one that names the backup when the old file could not be put back.
fn put_back(backup: &Path, path: &Path, error: io::Error) -> io::Error {
    if path.exists() || !backup.exists() {
        return error;
    }
    match retry(|| fs::rename(backup, path)) {
        Ok(()) => error,
        Err(_) => io::Error::other(format!("{error}; the file is now {}", backup.display())),
    }
}

/// Converts text to the NUL-terminated UTF-16 that Windows calls take.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// The code units with a final zero.
fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::fs::File;
    use std::os::windows::fs::OpenOptionsExt;

    use super::*;

    const SHARE_READ_WRITE: u32 = 0x3;

    fn stopped() -> io::Error {
        io::Error::from_raw_os_error(ERROR_UNABLE_TO_MOVE_REPLACEMENT_2.cast_signed())
    }

    fn hold(path: &Path) -> File {
        OpenOptions::new()
            .read(true)
            .share_mode(SHARE_READ_WRITE)
            .open(path)
            .unwrap()
    }

    #[test]
    fn a_swap_that_stops_half_way_loses_no_file() {
        let folder = std::env::temp_dir().join(format!("rustle-half-way-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let (path, backup) = (folder.join("profile.ps1"), folder.join("old.bak"));
        fs::write(&backup, "old").unwrap();
        let held = hold(&backup);
        let error = put_back(&backup, &path, stopped());
        assert!(error.to_string().contains("old.bak"), "{error}");
        assert!(!is_in_use(&error) && backup.exists());
        let reader = thread::spawn(move || {
            thread::sleep(FIRST_PAUSE * 8);
            drop(held);
        });
        let error = put_back(&backup, &path, stopped());
        reader.join().unwrap();
        assert!(is_in_use(&error));
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
        fs::write(&backup, "older").unwrap();
        put_back(&backup, &path, stopped());
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
        fs::remove_dir_all(&folder).unwrap();
    }
}
