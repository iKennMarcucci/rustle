#![allow(unsafe_code)]

use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HGLOBAL, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ACTIVATE_KEYBOARD_LAYOUT_FLAGS, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS,
    KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, LoadKeyboardLayoutW, MAPVK_VK_TO_VSC,
    MapVirtualKeyW, VIRTUAL_KEY, VK_LCONTROL, VK_LEFT, VK_RMENU, VK_SHIFT, VK_UP, VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_INPUTLANGCHANGEREQUEST};
use windows::core::{HSTRING, PCWSTR};

use super::desktop::{Shown, failed, send};
use crate::util::XResult;

const SETTLE: Duration = Duration::from_millis(500);
const STROKE: Duration = Duration::from_millis(15);
const EXTENDED: [VIRTUAL_KEY; 3] = [VK_RMENU, VK_LEFT, VK_UP];

pub struct Layout(HKL);

/// Names the key of a letter or digit, which Windows numbers as ASCII does.
///
/// # Arguments
/// * `key` - The upper case letter or the digit.
///
/// # Returns
/// The key.
pub const fn letter(key: u8) -> VIRTUAL_KEY {
    VIRTUAL_KEY(key as u16)
}

/// Presses keys together and releases them, each with the place it has on a real keyboard.
///
/// # Arguments
/// * `keys` - The keys, modifiers first.
///
/// # Errors
/// Returns an error when another program would get the events or Windows does not take them, with every key released.
pub fn stroke(keys: &[VIRTUAL_KEY]) -> XResult<()> {
    let event = |key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| {
        let place = unsafe { MapVirtualKeyW(u32::from(key.0), MAPVK_VK_TO_VSC) };
        let extended = if EXTENDED.contains(&key) {
            KEYEVENTF_EXTENDEDKEY
        } else {
            KEYBD_EVENT_FLAGS(0)
        };
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    wScan: place as u16,
                    dwFlags: flags | extended,
                    ..Default::default()
                },
            },
        }
    };
    let mut down = Vec::new();
    let mut done = Ok(());
    for key in keys {
        done = send(&[event(*key, KEYBD_EVENT_FLAGS(0))]);
        if done.is_err() {
            break;
        }
        down.push(*key);
        thread::sleep(STROKE);
    }
    for key in down.into_iter().rev() {
        done = done.and(send(&[event(key, KEYEVENTF_KEYUP)]));
        thread::sleep(STROKE);
    }
    done
}

/// Reads the text of the clipboard.
///
/// # Returns
/// The text.
///
/// # Errors
/// Returns an error when there is none.
pub fn clipboard() -> XResult<String> {
    unsafe {
        OpenClipboard(None).map_err(failed("open the clipboard"))?;
        let text = GetClipboardData(u32::from(CF_UNICODETEXT.0)).map(|data| {
            let memory = HGLOBAL(data.0);
            let text = PCWSTR(GlobalLock(memory).cast()).to_string();
            let _ = GlobalUnlock(memory);
            text
        });
        let _ = CloseClipboard();
        text.map_err(failed("read the clipboard"))?
            .map_err(|error| format!("the clipboard holds broken text: {error}"))
    }
}

impl Layout {
    /// Loads a keyboard layout for this session, until the user signs out.
    ///
    /// # Arguments
    /// * `id` - Its number in the registry, such as `0000040a` for Spain.
    ///
    /// # Returns
    /// The layout.
    ///
    /// # Errors
    /// Returns an error when Windows does not have it.
    pub fn load(id: &str) -> XResult<Self> {
        let flags = ACTIVATE_KEYBOARD_LAYOUT_FLAGS(0);
        unsafe { LoadKeyboardLayoutW(&HSTRING::from(id), flags) }
            .map(Self)
            .map_err(failed("load a keyboard layout"))
    }

    /// Finds the keys that type a character.
    ///
    /// # Arguments
    /// * `character` - The character.
    ///
    /// # Returns
    /// The keys, modifiers first.
    ///
    /// # Errors
    /// Returns an error when the layout has no key for it.
    pub fn keys(&self, character: char) -> XResult<Vec<VIRTUAL_KEY>> {
        let mut unit = [0u16; 2];
        character.encode_utf16(&mut unit);
        let [key, held] = unsafe { VkKeyScanExW(unit[0], self.0) }.to_le_bytes();
        if held == u8::MAX {
            return Err(format!("the layout has no key for {character}"));
        }
        let modifiers: &[VIRTUAL_KEY] = match held {
            0 => &[],
            1 => &[VK_SHIFT],
            6 => &[VK_LCONTROL, VK_RMENU],
            _ => return Err(format!("{character} needs the modifiers {held}")),
        };
        Ok([modifiers, &[VIRTUAL_KEY(u16::from(key))]].concat())
    }

    /// Types with the layout in a window from now on.
    ///
    /// # Arguments
    /// * `window` - The window.
    ///
    /// # Errors
    /// Returns an error when the window cannot be told.
    pub fn use_in(&self, window: Shown) -> XResult<()> {
        let change = LPARAM(self.0.0 as isize);
        unsafe {
            PostMessageW(
                Some(window.handle()),
                WM_INPUTLANGCHANGEREQUEST,
                WPARAM(0),
                change,
            )
        }
        .map_err(failed("change the keyboard layout"))?;
        thread::sleep(SETTLE);
        Ok(())
    }
}
