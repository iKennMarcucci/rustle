#![allow(unsafe_code)]

use std::ffi::{CString, c_int, c_void};
use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::ptr;

use rustle_alias::Creation;

use crate::segment::{Codec, DEFLATE, MIN_COMPRESSED};

const PRIVATE_FOLDER: u32 = 0o700;
const PRIVATE_FILE: u32 = 0o600;
const SHARED_FILE: u32 = 0o644;
const MODE_BITS: u32 = 0o7777;
const COMPRESSION_LZFSE: c_int = 0x801;
const LZFSE: Codec = Codec {
    id: 1,
    encode: lzfse_encode,
    decode: lzfse_decode,
};

pub const CODECS: &[Codec] = &[LZFSE, DEFLATE];

#[link(name = "compression")]
unsafe extern "C" {
    fn compression_encode_buffer(
        destination: *mut u8,
        destination_size: usize,
        source: *const u8,
        source_size: usize,
        scratch: *mut c_void,
        algorithm: c_int,
    ) -> usize;
    fn compression_decode_buffer(
        destination: *mut u8,
        destination_size: usize,
        source: *const u8,
        source_size: usize,
        scratch: *mut c_void,
        algorithm: c_int,
    ) -> usize;
}

/// Compresses bytes with Apple's LZFSE.
///
/// # Arguments
/// * `raw` - The data.
///
/// # Returns
/// The compressed bytes, or `None` when they would not be smaller.
pub fn lzfse_encode(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() < MIN_COMPRESSED {
        return None;
    }
    let mut out = vec![0u8; raw.len()];
    let written = unsafe {
        compression_encode_buffer(
            out.as_mut_ptr(),
            out.len(),
            raw.as_ptr(),
            raw.len(),
            ptr::null_mut(),
            COMPRESSION_LZFSE,
        )
    };
    if written == 0 || written >= raw.len() {
        return None;
    }
    out.truncate(written);
    Some(out)
}

/// Decompresses LZFSE data of a known size.
///
/// # Arguments
/// * `data` - The compressed bytes.
/// * `raw_len` - The size before compression.
///
/// # Returns
/// The original bytes, or `None` when the data does not decode to exactly that size.
pub fn lzfse_decode(data: &[u8], raw_len: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; raw_len.checked_add(1)?];
    let written = unsafe {
        compression_decode_buffer(
            out.as_mut_ptr(),
            out.len(),
            data.as_ptr(),
            data.len(),
            ptr::null_mut(),
            COMPRESSION_LZFSE,
        )
    };
    if written != raw_len {
        return None;
    }
    out.truncate(raw_len);
    Some(out)
}

/// Gives a path the form SQLite opens.
///
/// # Arguments
/// * `path` - The database file.
///
/// # Returns
/// The path's bytes, or `None` when it holds a NUL byte.
pub fn sqlite_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

/// Creates a folder and its missing parents, readable only by the user.
///
/// # Arguments
/// * `path` - The folder.
///
/// # Errors
/// Returns the I/O error.
pub fn private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(PRIVATE_FOLDER)
        .create(path)?;
    fs::set_permissions(path, Permissions::from_mode(PRIVATE_FOLDER))
}

/// Makes files created with some options readable only by the user.
///
/// # Arguments
/// * `options` - The options to change.
///
/// # Returns
/// The same options.
pub fn private_file(options: &mut OpenOptions) -> &mut OpenOptions {
    options.mode(PRIVATE_FILE)
}

/// Runs a rename or removal; nothing on this system holds a file against it.
///
/// # Arguments
/// * `operation` - The operation.
///
/// # Errors
/// Returns the operation's error.
pub fn retry(mut operation: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    operation()
}

/// Creates the folder of an alias or startup file.
///
/// # Arguments
/// * `folder` - The missing folder.
/// * `creation` - Whether the file is private.
///
/// # Errors
/// Returns the I/O error.
pub fn create_folder(folder: &Path, creation: Creation) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    if creation == Creation::Private {
        builder.mode(PRIVATE_FOLDER);
    }
    builder.create(folder)
}

/// Writes a temporary file with its final mode and renames it over the target.
///
/// # Arguments
/// * `temp` - The temporary file, which must not exist.
/// * `path` - The file to replace; its mode is kept.
/// * `text` - The contents.
/// * `creation` - The mode when there is no file yet.
///
/// # Errors
/// Any I/O error.
pub fn fill_and_swap(temp: &Path, path: &Path, text: &str, creation: Creation) -> io::Result<()> {
    let mode = match fs::metadata(path) {
        Ok(metadata) => metadata.permissions().mode() & MODE_BITS,
        Err(error) if error.kind() == io::ErrorKind::NotFound => match creation {
            Creation::Private => PRIVATE_FILE,
            Creation::Shared => SHARED_FILE,
        },
        Err(error) => return Err(error),
    };
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(PRIVATE_FILE)
        .open(temp)?;
    file.write_all(text.as_bytes())?;
    file.set_permissions(Permissions::from_mode(mode))?;
    file.sync_all()?;
    drop(file);
    fs::rename(temp, path)
}
