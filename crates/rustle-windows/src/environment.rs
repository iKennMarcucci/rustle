#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;
use std::time::SystemTime;

use rustle_jobs::BaseEnvironment;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::text::from_wide;

const MAX_HOST_NAME: usize = 256;

#[derive(Debug, Clone, Copy)]
pub struct UserEnvironment;

struct Block(*mut c_void);

impl BaseEnvironment for UserEnvironment {
    fn stamps(&self) -> Vec<Option<SystemTime>> {
        vec![Some(SystemTime::now())]
    }

    fn read(&self) -> Option<Vec<(String, String)>> {
        fresh_environment().ok()
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

/// Returns where jobs and connections take their variables from.
///
/// # Returns
/// The user's variables, read again each time because that is cheap here.
pub fn base_environment() -> UserEnvironment {
    UserEnvironment
}

/// Builds the environment a new program of this user would get now, not the one Rustle started with.
///
/// # Returns
/// Names and values, with every name once.
///
/// # Errors
/// Returns the Windows error.
pub fn fresh_environment() -> io::Result<Vec<(String, String)>> {
    let mut token: HANDLE = ptr::null_mut();
    let access = TOKEN_QUERY | TOKEN_DUPLICATE;
    if unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut block = ptr::null_mut();
    if unsafe { CreateEnvironmentBlock(&mut block, token.as_raw_handle(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let block = Block(block);
    Ok(unsafe { read_block(block.0.cast()) })
}

/// Returns this computer's network name.
///
/// # Returns
/// The name, `None` when Windows does not report one.
pub fn host_name() -> Option<String> {
    let mut name = [0u16; MAX_HOST_NAME];
    let mut length = u32::try_from(name.len()).ok()?;
    let read =
        unsafe { GetComputerNameExW(ComputerNameDnsHostname, name.as_mut_ptr(), &mut length) };
    let name = name.get(..usize::try_from(length).ok()?)?;
    (read != 0 && !name.is_empty()).then(|| String::from_utf16_lossy(name))
}

/// Splits an environment block into names and values.
///
/// # Arguments
/// * `block` - NUL-terminated entries, ended by an empty one.
///
/// # Returns
/// The entries, without the hidden ones that keep each drive's folder.
unsafe fn read_block(block: *const u16) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    let mut at = block;
    loop {
        let entry = unsafe { from_wide(at) };
        if entry.is_empty() {
            return entries;
        }
        let entry = entry.to_string_lossy();
        if let Some((name, value)) = entry.split_once('=').filter(|(name, _)| !name.is_empty()) {
            entries.push((name.to_string(), value.to_string()));
        }
        while unsafe { *at } != 0 {
            at = unsafe { at.add(1) };
        }
        at = unsafe { at.add(1) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_environment_holds_the_users_variables_and_none_of_ours() {
        let fresh = base_environment().read().unwrap();
        assert_ne!(base_environment().stamps(), [None]);
        let value = |name: &str| {
            fresh
                .iter()
                .find(|(found, _)| found.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone())
        };
        for name in ["SystemRoot", "USERPROFILE", "LOCALAPPDATA"] {
            assert_eq!(
                value(name).map(|value| value.to_lowercase()),
                std::env::var(name).ok().map(|value| value.to_lowercase()),
                "{name}"
            );
        }
        assert!(value("Path").unwrap().to_lowercase().contains("system32"));
        assert!(std::env::var("CARGO_MANIFEST_DIR").is_ok());
        assert_eq!(value("CARGO_MANIFEST_DIR"), None);
        let mut names: Vec<String> = fresh.iter().map(|(name, _)| name.to_lowercase()).collect();
        names.sort();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count);
    }

    #[test]
    fn a_block_keeps_equals_signs_and_drops_drive_folders() {
        let block: Vec<u16> = "=C:=C:\\work\0A=1=2\0ñ=🚀\0Empty=\0\0"
            .encode_utf16()
            .collect();
        let entry = |name: &str, value: &str| (name.to_string(), value.to_string());
        assert_eq!(
            unsafe { read_block(block.as_ptr()) },
            [entry("A", "1=2"), entry("ñ", "🚀"), entry("Empty", "")]
        );
    }

    #[test]
    fn the_computer_has_a_name() {
        let name = host_name().unwrap();
        let known = std::env::var("COMPUTERNAME").unwrap();
        assert!(
            name.to_uppercase().starts_with(&known.to_uppercase()),
            "{name} {known}"
        );
    }
}
