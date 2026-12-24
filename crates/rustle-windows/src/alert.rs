#![allow(unsafe_code)]

use std::ptr;

use windows_sys::Win32::UI::WindowsAndMessaging::{
    MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW,
};

use crate::text::wide;

/// Shows a message in a window of its own, without GPUI, and waits until the user closes it.
///
/// # Arguments
/// * `title` - The window's title.
/// * `text` - The message.
pub fn alert(title: &str, text: &str) {
    let (title, text) = (wide(title), wide(text));
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        )
    };
}
