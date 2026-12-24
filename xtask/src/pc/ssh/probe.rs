#![allow(unsafe_code)]

use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};

use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress};
use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Threading::{
    CreateRemoteThread, OpenProcess, PROCESS_ALL_ACCESS, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_VM_READ,
};

use crate::pc::desktop::failed;
use crate::util::{XResult, io_context};

const PARAMETERS: usize = 0x20;
const COMMAND_LINE: usize = 0x70;
const ENVIRONMENT: usize = 0x80;
const ENVIRONMENT_SIZE: usize = 0x3F0;
const MOST_INFLATED: usize = 4 * 1024 * 1024;
const NOWHERE: usize = 0x10;

#[repr(C)]
#[derive(Default)]
struct Basics {
    status: usize,
    block: usize,
    rest: [usize; 4],
}

struct Open(HANDLE);

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

impl Open {
    /// Copies memory of the process.
    ///
    /// # Arguments
    /// * `address` - Where it starts.
    /// * `length` - How many bytes.
    ///
    /// # Returns
    /// The bytes.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn read(&self, address: usize, length: usize) -> XResult<Vec<u8>> {
        let mut bytes = vec![0u8; length];
        let target = bytes.as_mut_ptr().cast::<c_void>();
        unsafe { ReadProcessMemory(self.0, address as *const c_void, target, length, None) }
            .map_err(failed("read a process"))?;
        Ok(bytes)
    }

    /// Reads a number of the size of an address.
    ///
    /// # Arguments
    /// * `address` - Where it is.
    ///
    /// # Returns
    /// The number.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn number(&self, address: usize) -> XResult<usize> {
        let bytes = self.read(address, size_of::<usize>())?;
        let bytes = bytes.try_into().map_err(|_| "a short number".to_string())?;
        Ok(usize::from_le_bytes(bytes))
    }
}

/// Reads the command line and the environment a process was started with.
///
/// # Arguments
/// * `id` - The process.
///
/// # Returns
/// Both as text, one variable on each line.
///
/// # Errors
/// Returns an error when the process is gone or cannot be read.
pub fn told_to(id: u32) -> XResult<String> {
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ;
    let process =
        Open(unsafe { OpenProcess(access, false, id) }.map_err(failed("look at a process"))?);
    let mut basics = Basics::default();
    let mut length = 0;
    unsafe {
        NtQueryInformationProcess(
            process.0,
            ProcessBasicInformation,
            (&raw mut basics).cast(),
            size_of::<Basics>() as u32,
            &mut length,
        )
    }
    .ok()
    .map_err(failed("ask about a process"))?;
    let parameters = process.number(basics.block + PARAMETERS)?;
    let line_bytes = process.number(parameters + COMMAND_LINE)? & usize::from(u16::MAX);
    let line = process.number(parameters + COMMAND_LINE + size_of::<usize>())?;
    let mut told = process.read(line, line_bytes)?;
    told.extend([0, 0]);
    let size = process.number(parameters + ENVIRONMENT_SIZE)?;
    told.extend(process.read(process.number(parameters + ENVIRONMENT)?, size)?);
    let units: Vec<u16> = told
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    Ok(String::from_utf16_lossy(&units).replace('\0', "\n"))
}

/// Makes a process run code at an address that has none, which ends it as a broken driver would.
///
/// # Arguments
/// * `id` - The process.
///
/// # Errors
/// Returns the Windows error.
pub fn crash(id: u32) -> XResult<()> {
    let process =
        Open(unsafe { OpenProcess(PROCESS_ALL_ACCESS, false, id) }.map_err(failed("open Rustle"))?);
    let nowhere = Some(unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*mut c_void) -> u32>(NOWHERE)
    });
    unsafe { CreateRemoteThread(process.0, None, 0, nowhere, None, 0, None) }
        .map(|thread| drop(Open(thread)))
        .map_err(failed("crash Rustle"))
}

/// Finds the files that hold some texts, also inside what Rustle compressed, in one reading of each file.
///
/// # Arguments
/// * `folder` - Where to look, with its folders.
/// * `texts` - The texts.
///
/// # Returns
/// The files of each text.
///
/// # Errors
/// Returns an error when a file cannot be read.
pub fn files_with(folder: &Path, texts: &[&str]) -> XResult<Vec<Vec<PathBuf>>> {
    let mut search = Search::new(texts);
    let mut found = vec![Vec::new(); texts.len()];
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).map_err(io_context("list a folder"))? {
            let path = entry.map_err(io_context("list a folder"))?.path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let bytes = fs::read(&path).map_err(io_context(format!("read {}", path.display())))?;
            for (files, held) in found.iter_mut().zip(search.held_by(&bytes)) {
                if held {
                    files.push(path.clone());
                }
            }
        }
    }
    Ok(found)
}

struct Search {
    needles: Vec<[Vec<u8>; 2]>,
    engine: DecompressorOxide,
    inflated: Vec<u8>,
}

impl Search {
    /// Prepares a search for texts as they are and as Windows writes them.
    ///
    /// # Arguments
    /// * `texts` - The texts.
    ///
    /// # Returns
    /// The search, with the memory it uses for every file.
    fn new(texts: &[&str]) -> Self {
        Self {
            needles: texts
                .iter()
                .map(|text| {
                    let wide = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
                    [text.as_bytes().to_vec(), wide]
                })
                .collect(),
            engine: DecompressorOxide::new(),
            inflated: vec![0; MOST_INFLATED],
        }
    }

    /// Tells which texts some bytes hold, plain or deflated from any point.
    ///
    /// # Arguments
    /// * `bytes` - The bytes.
    ///
    /// # Returns
    /// One answer for each text.
    fn held_by(&mut self, bytes: &[u8]) -> Vec<bool> {
        let mut held = vec![false; self.needles.len()];
        self.mark(bytes, &mut held);
        for start in 0..bytes.len() {
            self.engine.init();
            let (status, _, size) = decompress(
                &mut self.engine,
                &bytes[start..],
                &mut self.inflated,
                0,
                TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
            );
            if status == TINFLStatus::Done {
                self.mark(&self.inflated[..size], &mut held);
            }
        }
        held
    }

    /// Notes the texts that some bytes hold as they are.
    ///
    /// # Arguments
    /// * `bytes` - The bytes.
    /// * `held` - The answers so far.
    fn mark(&self, bytes: &[u8], held: &mut [bool]) {
        for (needles, held) in self.needles.iter().zip(held) {
            *held = *held
                || needles
                    .iter()
                    .any(|needle| bytes.windows(needle.len()).any(|window| window == needle));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use miniz_oxide::deflate::compress_to_vec;

    use super::*;

    #[test]
    fn a_text_is_found_in_every_form_a_file_can_hold_it() {
        let text = "a throwaway phrase";
        let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let long = format!("{text} ").repeat(40);
        let packed = [&b"header"[..], &compress_to_vec(long.as_bytes(), 6), b"end"].concat();
        assert!(
            !packed
                .windows(text.len())
                .any(|part| part == text.as_bytes())
        );
        let mut search = Search::new(&[text, "another phrase"]);
        for bytes in [text.as_bytes(), &wide, &packed] {
            assert_eq!(search.held_by(bytes), [true, false]);
        }
        assert_eq!(search.held_by(b"nothing"), [false, false]);
    }

    #[test]
    fn a_process_shows_its_command_line_and_its_variables() {
        let mut child = Command::new("ping.exe")
            .args(["-n", "30", "127.0.0.1"])
            .env("RUSTLE_TOLD", "año")
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let told = told_to(child.id());
        child.kill().unwrap();
        child.wait().unwrap();
        let told = told.unwrap();
        assert!(told.contains("-n 30 127.0.0.1"), "{told}");
        assert!(told.contains("\nRUSTLE_TOLD=año\n"), "{told}");
    }
}
