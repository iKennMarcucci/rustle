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
pub mod tests {
    use std::io;

    use windows_sys::Win32::System::LibraryLoader::{
        BeginUpdateResourceW, EndUpdateResourceW, UpdateResourceW,
    };

    use super::super::patiently;
    use super::*;
    use crate::dirs::{Folder, known_folder};

    const RT_VERSION: usize = 16;
    const ENGLISH: u16 = 0x409;
    const FIXED_START: [u32; 2] = [0xfeef_04bd, 0x1_0000];
    const FIXED_SIZE: usize = 52;

    fn node(key: &str, is_text: bool, value: &[u8], child: &[u8]) -> Vec<u8> {
        let length = value.len() / if is_text { 2 } else { 1 };
        let mut node = vec![0; 2];
        node.extend((length as u16).to_le_bytes());
        node.extend(u16::from(is_text).to_le_bytes());
        node.extend(key.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        for part in [value, child] {
            node.resize(node.len().next_multiple_of(4), 0);
            node.extend(part);
        }
        let length = node.len() as u16;
        node[..2].copy_from_slice(&length.to_le_bytes());
        node
    }

    pub fn stamp(path: &Path, version: &str) {
        let text: Vec<u8> = version
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        let line = node("ProductVersion", true, &text, &[]);
        let table = node(
            "StringFileInfo",
            true,
            &[],
            &node("040904B0", true, &[], &line),
        );
        let mut fixed: Vec<u8> = FIXED_START
            .iter()
            .flat_map(|part| part.to_le_bytes())
            .collect();
        fixed.resize(FIXED_SIZE, 0);
        let details = node("VS_VERSION_INFO", false, &fixed, &table);
        let name = crate::text::wide(path);
        let written = patiently(|| unsafe {
            let update = BeginUpdateResourceW(name.as_ptr(), 0);
            let taken = UpdateResourceW(
                update,
                ptr::without_provenance(RT_VERSION),
                ptr::without_provenance(1),
                ENGLISH,
                details.as_ptr().cast(),
                details.len() as u32,
            ) != 0;
            if EndUpdateResourceW(update, i32::from(!taken)) != 0 && taken {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        });
        written.unwrap();
    }

    #[test]
    fn the_version_in_the_details_of_a_program_is_read() {
        let copy = std::env::temp_dir().join(format!("rustle stamp {}.exe", std::process::id()));
        std::fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
        assert_eq!(version_of(&copy), None);
        for version in ["0.6.0", "0.12.3-rc.1"] {
            stamp(&copy, version);
            assert_eq!(version_of(&copy), Version::parse(version));
        }
        std::fs::remove_file(&copy).unwrap();
    }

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
