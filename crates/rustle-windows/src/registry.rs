#![allow(unsafe_code)]

use std::ffi::c_void;
use std::ptr;

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_ROUTINE_FLAGS, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    RegCloseKey, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW,
};

use crate::text::{from_wide, wide};

const MAX_TEXT: usize = 1024;
const VERSION_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const SERVER: &str = "Server";

/// Names the Windows this program runs on, for the log and the crash files.
///
/// # Returns
/// A text such as `Windows 11 26100.4061`.
pub fn system_name() -> String {
    let value = |name: &str| text(HKEY_LOCAL_MACHINE, VERSION_KEY, name);
    let edition = match value("InstallationType").as_deref() {
        Some(SERVER) => "Windows Server",
        _ => "Windows 11",
    };
    let build = value("CurrentBuild").unwrap_or_else(|| "?".to_string());
    match number(HKEY_LOCAL_MACHINE, VERSION_KEY, "UBR") {
        Some(update) => format!("{edition} {build}.{update}"),
        None => format!("{edition} {build}"),
    }
}

/// Reads a text value.
///
/// # Arguments
/// * `hive` - The root key.
/// * `key` - The key's path.
/// * `value` - The value's name.
///
/// # Returns
/// The text, or `None` when it is missing, empty or not text.
pub fn text(hive: HKEY, key: &str, value: &str) -> Option<String> {
    let mut text = [0u16; MAX_TEXT];
    let size = u32::try_from(size_of_val(&text)).ok()?;
    let read = read(
        hive,
        key,
        value,
        RRF_RT_REG_SZ,
        text.as_mut_ptr().cast(),
        size,
    );
    let found = unsafe { from_wide(text.as_ptr()) };
    (read && !found.is_empty()).then(|| found.to_string_lossy().into_owned())
}

/// Reads a number value.
///
/// # Arguments
/// * `hive` - The root key.
/// * `key` - The key's path.
/// * `value` - The value's name.
///
/// # Returns
/// The number, or `None` when it is missing or not a number.
fn number(hive: HKEY, key: &str, value: &str) -> Option<u32> {
    let mut number = 0u32;
    let data = ptr::from_mut(&mut number).cast();
    read(hive, key, value, RRF_RT_REG_DWORD, data, u32::BITS / 8).then_some(number)
}

/// Tells when a value of a key last changed.
///
/// # Arguments
/// * `hive` - The root key.
/// * `key` - The key's path.
///
/// # Returns
/// The moment as Windows counts it, or `None` when the key cannot be read.
pub fn changed(hive: HKEY, key: &str) -> Option<u64> {
    let path = wide(key);
    let mut key: HKEY = ptr::null_mut();
    if unsafe { RegOpenKeyExW(hive, path.as_ptr(), 0, KEY_READ, &mut key) } != 0 {
        return None;
    }
    let mut time = FILETIME::default();
    let nothing = ptr::null_mut();
    let status = unsafe {
        RegQueryInfoKeyW(
            key,
            ptr::null_mut(),
            nothing,
            nothing,
            nothing,
            nothing,
            nothing,
            nothing,
            nothing,
            nothing,
            nothing,
            &mut time,
        )
    };
    unsafe { RegCloseKey(key) };
    (status == 0)
        .then(|| u64::from(time.dwHighDateTime) << u32::BITS | u64::from(time.dwLowDateTime))
}

/// Copies a value of one type.
///
/// # Arguments
/// * `hive` - The root key.
/// * `key` - The key's path.
/// * `value` - The value's name.
/// * `kind` - The type it must have.
/// * `data` - Where it goes.
/// * `size` - How many bytes fit there.
///
/// # Returns
/// True when it was read.
fn read(
    hive: HKEY,
    key: &str,
    value: &str,
    kind: REG_ROUTINE_FLAGS,
    data: *mut c_void,
    mut size: u32,
) -> bool {
    let (key, value) = (wide(key), wide(value));
    let status = unsafe {
        RegGetValueW(
            hive,
            key.as_ptr(),
            value.as_ptr(),
            kind,
            ptr::null_mut(),
            data,
            &mut size,
        )
    };
    status == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_that_are_missing_or_of_another_type_give_nothing() {
        let missing = r"Software\NoSuchKey-Rustle";
        assert_eq!(text(HKEY_LOCAL_MACHINE, missing, "x"), None);
        assert_eq!(number(HKEY_LOCAL_MACHINE, missing, "x"), None);
        assert_eq!(text(HKEY_LOCAL_MACHINE, VERSION_KEY, "UBR"), None);
        assert_eq!(
            number(HKEY_LOCAL_MACHINE, VERSION_KEY, "CurrentBuild"),
            None
        );
    }

    #[test]
    fn a_key_tells_when_it_changed() {
        let changed_at = changed(HKEY_LOCAL_MACHINE, VERSION_KEY).unwrap();
        assert!(changed_at > 0);
        assert_eq!(changed(HKEY_LOCAL_MACHINE, VERSION_KEY), Some(changed_at));
        assert_eq!(
            changed(HKEY_LOCAL_MACHINE, r"Software\NoSuchKey-Rustle"),
            None
        );
    }

    #[test]
    fn the_system_is_named_with_its_build() {
        let name = system_name();
        let (edition, build) = name.rsplit_once(' ').unwrap();
        assert!(edition.starts_with("Windows "), "{name}");
        let (build, update) = build.split_once('.').unwrap();
        assert!(build.parse::<u32>().unwrap() >= 26_100, "{name}");
        assert!(update.parse::<u32>().is_ok(), "{name}");
    }
}
