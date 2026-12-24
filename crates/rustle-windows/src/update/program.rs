use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use rustle_update::Version;
use windows_sys::Win32::System::SystemInformation::IMAGE_FILE_MACHINE_AMD64;

const HEADER_SIZE: u64 = 4096;
const HEADER_OFFSET: usize = 0x3c;
const DOS_MARK: &[u8] = b"MZ";
const PROGRAM_MARK: &[u8] = b"PE\0\0";
const SECTION_COUNT: usize = 2;
const OPTIONAL_SIZE: usize = 16;
const OPTIONAL_START: usize = 20;
const SECTION_SIZE: usize = 40;
const SECTION_LENGTH: usize = 16;
const SECTION_START: usize = 20;
const RESOURCES: &[u8] = b".rsrc\0";
const VERSION_KEY: &str = "ProductVersion\0";

/// Reads a number of a program's header.
///
/// # Arguments
/// * `bytes` - The header.
/// * `at` - Where the number is.
///
/// # Returns
/// Its bytes, or `None` past the end.
fn field<const SIZE: usize>(bytes: &[u8], at: usize) -> Option<[u8; SIZE]> {
    bytes.get(at..)?.first_chunk().copied()
}

/// Reads the header of a program or a library.
///
/// # Arguments
/// * `file` - The file.
///
/// # Returns
/// What follows its mark, or `None` for a file that is not a program.
fn header_of(file: &File) -> Option<Vec<u8>> {
    let mut start = Vec::new();
    file.take(HEADER_SIZE).read_to_end(&mut start).ok()?;
    let offset = u32::from_le_bytes(field(&start, HEADER_OFFSET)?);
    let header = start
        .strip_prefix(DOS_MARK)
        .and(start.get(usize::try_from(offset).ok()?..))?;
    header.strip_prefix(PROGRAM_MARK).map(<[u8]>::to_vec)
}

/// Tells whether a program or a library is made for x64 processors.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// False for another processor and for a file that is not a program.
pub fn is_x64(path: &Path) -> bool {
    let header = File::open(path).ok().and_then(|file| header_of(&file));
    header.is_some_and(|header| field(&header, 0) == Some(IMAGE_FILE_MACHINE_AMD64.to_le_bytes()))
}

/// Reads the icons and the details of a program from the disk, because Windows answers for a running one from memory.
///
/// # Arguments
/// * `path` - The program.
///
/// # Returns
/// Its resources, or `None` without any.
fn resources_of(path: &Path) -> Option<Vec<u8>> {
    let mut file = File::open(path).ok()?;
    let header = header_of(&file)?;
    let count = u16::from_le_bytes(field(&header, SECTION_COUNT)?);
    let optional = u16::from_le_bytes(field(&header, OPTIONAL_SIZE)?);
    let section = header
        .get(OPTIONAL_START + usize::from(optional)..)?
        .as_chunks::<SECTION_SIZE>()
        .0
        .iter()
        .take(usize::from(count))
        .find(|section| section.starts_with(RESOURCES))?;
    let start = u32::from_le_bytes(field(section, SECTION_START)?);
    let length = u32::from_le_bytes(field(section, SECTION_LENGTH)?);
    let mut resources = Vec::new();
    file.seek(SeekFrom::Start(start.into())).ok()?;
    file.take(length.into()).read_to_end(&mut resources).ok()?;
    Some(resources)
}

/// Reads the version a program says it has.
///
/// # Arguments
/// * `path` - The program.
///
/// # Returns
/// The version in its details, or `None` without one.
pub fn version_of(path: &Path) -> Option<Version> {
    let resources = resources_of(path)?;
    let (units, _) = resources.as_chunks();
    let units: Vec<u16> = units.iter().copied().map(u16::from_le_bytes).collect();
    let key: Vec<u16> = VERSION_KEY.encode_utf16().collect();
    let found = units.windows(key.len()).position(|part| part == key)?;
    let text: Vec<u16> = units
        .into_iter()
        .skip(found + key.len())
        .skip_while(|unit| *unit == 0)
        .take_while(|unit| *unit != 0)
        .collect();
    Version::parse(&String::from_utf16(&text).ok()?)
}

#[cfg(test)]
#[allow(unsafe_code)]
pub mod tests {
    use std::io;
    use std::ptr;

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
