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
/// True for access denied and for sharing and lock violations.
fn is_in_use(error: &io::Error) -> bool {
    error
        .raw_os_error()
        .and_then(|code| u32::try_from(code).ok())
        .is_some_and(|code| {
            matches!(
                code,
                ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION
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
/// * `text` - The contents.
/// * `_creation` - Not needed: a new file inherits its access rights.
///
/// # Errors
/// Any I/O error.
pub fn fill_and_swap(temp: &Path, path: &Path, text: &str, _creation: Creation) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(temp)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    match fs::metadata(path) {
        Ok(_) => retry(|| replace(temp, path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => retry(|| fs::rename(temp, path)),
        Err(error) => Err(error),
    }
}

/// Swaps an existing file for a new one through a backup, which is put back when the swap stops half-way.
///
/// # Arguments
/// * `new` - The file with the new contents.
/// * `path` - The existing file.
///
/// # Errors
/// Returns the error from `ReplaceFileW` or from removing the backup.
fn replace(new: &Path, path: &Path) -> io::Result<()> {
    let backup = new.with_added_extension("bak");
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
        let error = io::Error::last_os_error();
        if fs::symlink_metadata(path).is_err() {
            let _ = fs::rename(&backup, path);
        }
        return Err(error);
    }
    retry(|| fs::remove_file(&backup))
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
