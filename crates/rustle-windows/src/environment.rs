#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, SystemTime};

use rustle_core::shell::{decode_hex, encode_hex};
use rustle_jobs::{BaseEnvironment, StepShell};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows_sys::Win32::System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::dirs::{Folder, known_folder};
use crate::registry;
use crate::text::from_wide;

const MAX_HOST_NAME: usize = 256;
const TICK_NANOS: u64 = 100;
const VARIABLE_KEYS: [(HKEY, &str); 3] = [
    (HKEY_CURRENT_USER, "Environment"),
    (HKEY_CURRENT_USER, "Volatile Environment"),
    (
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
    ),
];
const PROFILES: [&str; 2] = ["profile.ps1", "Microsoft.PowerShell_profile.ps1"];
const BASH_FILES: [&str; 4] = [".bash_profile", ".bash_login", ".profile", ".bashrc"];
const HOME_VARIABLE: &str = "HOME";
const BEGIN: &str = "\u{1e}RUSTLE-ENV-BEGIN\u{1e}";
const END: &str = "\u{1e}RUSTLE-ENV-END\u{1e}";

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

/// Lists what the variables of a shell come from, so that a copy read before can be checked.
///
/// # Arguments
/// * `shell` - The shell.
/// * `program` - Its program.
///
/// # Returns
/// When the variables of the user and the system changed, then each startup file; `None` for what does not exist.
pub fn shell_stamps(shell: StepShell, program: &Path) -> Vec<Option<SystemTime>> {
    let keys = VARIABLE_KEYS.iter().map(|(hive, key)| {
        let ticks = registry::changed(*hive, key)?;
        SystemTime::UNIX_EPOCH.checked_add(Duration::from_nanos(ticks.saturating_mul(TICK_NANOS)))
    });
    let files = startup_files(shell, program);
    keys.chain(
        files
            .iter()
            .map(|file| file.metadata().and_then(|file| file.modified()).ok()),
    )
    .collect()
}

/// Lists the files a shell runs before the first command.
///
/// # Arguments
/// * `shell` - The shell.
/// * `program` - Its program.
///
/// # Returns
/// The files, whether they exist or not.
fn startup_files(shell: StepShell, program: &Path) -> Vec<PathBuf> {
    let (folders, names): (Vec<Option<PathBuf>>, &[&str]) = match shell {
        StepShell::PowerShell | StepShell::WindowsPowerShell => {
            let own = match shell {
                StepShell::PowerShell => "PowerShell",
                _ => "WindowsPowerShell",
            };
            let documents = known_folder(Folder::Documents).map(|folder| folder.join(own));
            (
                vec![program.parent().map(Path::to_path_buf), documents],
                &PROFILES,
            )
        }
        StepShell::GitBash => (vec![bash_home()], &BASH_FILES),
        StepShell::CommandPrompt => (Vec::new(), &[]),
    };
    folders
        .into_iter()
        .flatten()
        .flat_map(|folder| names.iter().map(move |name| folder.join(name)))
        .collect()
}

/// Finds the folder Git Bash takes as home.
///
/// # Returns
/// `HOME` when the user set it, else the profile.
pub fn bash_home() -> Option<PathBuf> {
    fresh_environment()
        .ok()?
        .into_iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(HOME_VARIABLE))
        .map(|(_, value)| PathBuf::from(value))
        .or_else(|| known_folder(Folder::Profile))
}

/// Writes this process's environment so that no shell in between can damage it.
///
/// # Returns
/// Between markers, each `NAME=value` in UTF-8 and ended by NUL, all of it as hexadecimal digits.
pub fn encode_environment() -> String {
    let mut entries = Vec::new();
    for (name, value) in std::env::vars_os() {
        entries.extend_from_slice(name.to_string_lossy().as_bytes());
        entries.push(b'=');
        entries.extend_from_slice(value.to_string_lossy().as_bytes());
        entries.push(0);
    }
    format!("{BEGIN}\n{}\n{END}\n", encode_hex(&entries))
}

/// Reads what `encode_environment` wrote, whatever the startup files printed around it.
///
/// # Arguments
/// * `output` - Everything the shell wrote.
///
/// # Returns
/// The variables in order, or `None` when they are not all there.
pub fn decode_environment(output: &[u8]) -> Option<Vec<(String, String)>> {
    let output = String::from_utf8_lossy(output);
    let (_, rest) = output.split_once(BEGIN)?;
    let (digits, _) = rest.split_once(END)?;
    let digits: Vec<u8> = digits
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    let entries = String::from_utf8(decode_hex(&digits)?).ok()?;
    Some(
        entries
            .split('\0')
            .filter_map(|entry| entry.split_once('='))
            .filter(|(name, _)| !name.is_empty())
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
    )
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
    fn an_environment_comes_back_whole_through_the_noise_of_a_shell() {
        let mut variables = decode_environment(encode_environment().as_bytes()).unwrap();
        variables.sort();
        let mut own: Vec<(String, String)> = std::env::vars()
            .filter(|(name, _)| !name.is_empty())
            .collect();
        own.sort();
        assert_eq!(variables, own);
        let entries = encode_hex("A=x=y\0ñ=🚀\nb\0=C:=C:\\\0".as_bytes());
        let (start, end) = entries.split_at(8);
        let noisy = format!("Hola\r\n{BEGIN}\r\n{start}\r\n{end}\r\n{END}\r\nadiós");
        let entry = |name: &str, value: &str| (name.to_string(), value.to_string());
        assert_eq!(
            decode_environment(noisy.as_bytes()),
            Some(vec![entry("A", "x=y"), entry("ñ", "🚀\nb")])
        );
        assert_eq!(decode_environment(noisy.replace(END, "").as_bytes()), None);
        assert_eq!(decode_environment(b"nothing"), None);
    }

    #[test]
    fn the_stamps_of_a_shell_cover_the_variables_and_its_startup_files() {
        let program = Path::new(r"C:\Program Files\PowerShell\7\pwsh.exe");
        let files = startup_files(StepShell::PowerShell, program);
        assert_eq!(files.len(), 4);
        assert_eq!(files[0], program.with_file_name("profile.ps1"));
        assert!(files[2].ends_with(r"PowerShell\profile.ps1"));
        let windows = startup_files(StepShell::WindowsPowerShell, program);
        assert!(windows[3].ends_with(r"WindowsPowerShell\Microsoft.PowerShell_profile.ps1"));
        assert_eq!(startup_files(StepShell::GitBash, program).len(), 4);
        assert!(startup_files(StepShell::CommandPrompt, program).is_empty());
        let stamps = shell_stamps(StepShell::CommandPrompt, program);
        assert_eq!(stamps.len(), VARIABLE_KEYS.len());
        assert!(stamps[0].is_some() && stamps[2].is_some());
        assert_eq!(shell_stamps(StepShell::CommandPrompt, program), stamps);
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
