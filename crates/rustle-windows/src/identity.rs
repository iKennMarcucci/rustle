#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::ptr;

use windows_sys::Win32::Foundation::{HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{
    GetTokenInformation, PSID, TOKEN_GROUPS, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER,
    TokenLogonSid, TokenUser,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::instance::owned;
use crate::text::from_wide;

/// Names the user a process runs as.
///
/// # Arguments
/// * `process` - A handle that may query the process.
///
/// # Returns
/// The user's security identifier, such as `S-1-5-21-…`.
///
/// # Errors
/// Returns the Windows error.
pub fn user_of(process: HANDLE) -> io::Result<String> {
    let user = token_information(process, TokenUser)?;
    unsafe { sid_text((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid) }
}

/// Names the user this process runs as.
///
/// # Returns
/// The user's security identifier.
///
/// # Errors
/// Returns the Windows error.
pub fn own_user() -> io::Result<String> {
    user_of(unsafe { GetCurrentProcess() })
}

/// Names what only the programs of this sign-in have in common.
///
/// # Returns
/// The logon identifier, or the user's where a service started this process.
///
/// # Errors
/// Returns the Windows error.
pub fn own_logon() -> io::Result<String> {
    match token_information(unsafe { GetCurrentProcess() }, TokenLogonSid) {
        Ok(groups) => unsafe { sid_text((*groups.as_ptr().cast::<TOKEN_GROUPS>()).Groups[0].Sid) },
        Err(_) => own_user(),
    }
}

/// Writes a security identifier as text.
///
/// # Arguments
/// * `sid` - The identifier, which must be valid during the call.
///
/// # Returns
/// Its text.
///
/// # Errors
/// Returns the Windows error.
pub unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let owned = unsafe { from_wide(text) };
    unsafe { LocalFree(text.cast::<c_void>()) };
    Ok(owned.to_string_lossy().into_owned())
}

/// Reads one kind of information from a process's access token.
///
/// # Arguments
/// * `process` - A handle that may query the process.
/// * `kind` - What to read.
///
/// # Returns
/// Memory that holds the structure of that kind and what it points to.
///
/// # Errors
/// Returns the Windows error.
fn token_information(process: HANDLE, kind: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<usize>> {
    let mut token = ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = owned(token)?;
    let mut bytes = 0;
    unsafe { GetTokenInformation(token.as_raw_handle(), kind, ptr::null_mut(), 0, &mut bytes) };
    let mut memory = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            kind,
            memory.as_mut_ptr().cast(),
            bytes,
            &mut bytes,
        )
    };
    if read == 0 || memory.is_empty() {
        return Err(io::Error::last_os_error());
    }
    Ok(memory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_belongs_to_a_user_and_a_sign_in() {
        let user = own_user().unwrap();
        assert!(user.starts_with("S-1-5-"), "{user}");
        let logon = own_logon().unwrap();
        assert!(logon.starts_with("S-1-5-5-") || logon == user, "{logon}");
        assert!(user_of(ptr::null_mut()).is_err());
    }
}
