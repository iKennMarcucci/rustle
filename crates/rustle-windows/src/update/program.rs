#![allow(unsafe_code)]

use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::os::windows::ffi::OsStringExt;
use std::path::Path;
use std::ptr;

use rustle_update::Version;
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows_sys::Win32::System::SystemInformation::IMAGE_FILE_MACHINE_AMD64;
use windows_sys::core::w;

const HEADER_SIZE: u64 = 4096;
const HEADER_OFFSET: usize = 0x3c;
const DOS_MARK: &[u8] = b"MZ";
const PROGRAM_MARK: &[u8] = b"PE\0\0";

/// Tells whether a program or a library is made for x64 processors.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// False for another processor and for a file that is not a program.
pub fn is_x64(path: &Path) -> bool {
    let mut header = Vec::new();
    let read = File::open(path).and_then(|file| file.take(HEADER_SIZE).read_to_end(&mut header));
    let machine = || {
        let offset = header.get(HEADER_OFFSET..)?.first_chunk()?;
        let start = usize::try_from(u32::from_le_bytes(*offset)).ok()?;
        let rest = header.get(start..)?.strip_prefix(PROGRAM_MARK)?;
        Some(u16::from_le_bytes(*rest.first_chunk()?))
    };
    read.is_ok() && header.starts_with(DOS_MARK) && machine() == Some(IMAGE_FILE_MACHINE_AMD64)
}

/// Reads the version a program says it has.
///
/// # Arguments
/// * `path` - The program.
///
/// # Returns
/// The version in its details, or `None` without one.
pub fn version_of(path: &Path) -> Option<Version> {
    let path = crate::text::wide(path);
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), ptr::null_mut()) };
    let mut details = vec![0u8; usize::try_from(size).ok()?];
    let read =
        unsafe { GetFileVersionInfoW(path.as_ptr(), 0, size, details.as_mut_ptr().cast()) } != 0;
    let mut text = ptr::null_mut();
    let mut length = 0;
    let found = read
        && unsafe {
            VerQueryValueW(
                details.as_ptr().cast(),
                w!(r"\StringFileInfo\040904B0\ProductVersion"),
                &mut text,
                &mut length,
            )
        } != 0;
    let units = found
        .then(|| unsafe { std::slice::from_raw_parts(text.cast::<u16>(), length as usize) })?;
    let text = OsString::from_wide(units).into_string().ok()?;
    Version::parse(text.trim_end_matches('\0'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dirs::{Folder, known_folder};

    #[test]
    fn programs_of_windows_are_told_from_other_files() {
        let system = known_folder(Folder::System).unwrap();
        assert!(is_x64(&system.join("cmd.exe")));
        assert!(!is_x64(&system.with_file_name("SysWOW64").join("cmd.exe")));
        assert!(!is_x64(&system.join("license.rtf")));
        assert!(!is_x64(&system.join("no such file")));
    }

    #[test]
    fn a_version_that_is_not_one_of_rustle_gives_nothing() {
        let system = known_folder(Folder::System).unwrap();
        assert_eq!(version_of(&system.join("cmd.exe")), None);
        assert_eq!(version_of(&system.join("license.rtf")), None);
        assert_eq!(version_of(&system.join("no such file")), None);
    }
}
