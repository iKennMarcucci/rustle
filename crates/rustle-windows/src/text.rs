#![allow(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};

/// Converts text to the NUL-terminated UTF-16 that Windows calls take.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// The code units with a final zero.
pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

/// Reads NUL-terminated UTF-16 text a Windows call returned.
///
/// # Arguments
/// * `text` - The first code unit; the text must stay valid during the call.
///
/// # Returns
/// The text, empty for a null pointer.
pub unsafe fn from_wide(text: *const u16) -> OsString {
    if text.is_null() {
        return OsString::new();
    }
    let mut length = 0;
    while unsafe { *text.add(length) } != 0 {
        length += 1;
    }
    OsString::from_wide(unsafe { std::slice::from_raw_parts(text, length) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_survives_the_round_trip() {
        for text in ["", "ñandú 🚀", r"C:\Users\Kenn"] {
            let units = wide(text);
            assert_eq!(units.last(), Some(&0));
            assert_eq!(unsafe { from_wide(units.as_ptr()) }, text);
        }
        assert!(unsafe { from_wide(std::ptr::null()) }.is_empty());
    }
}
