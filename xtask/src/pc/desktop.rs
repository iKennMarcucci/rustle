#![allow(unsafe_code)]

use std::ffi::c_void;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HGLOBAL, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_CONTROLTYPE_ID,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ACTIVATE_KEYBOARD_LAYOUT_FLAGS, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE,
    KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, LoadKeyboardLayoutW,
    MAPVK_VK_TO_VSC, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT,
    MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_DOWN, VK_END, VK_HOME, VK_INSERT, VK_LCONTROL,
    VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_RMENU, VK_SHIFT, VK_UP, VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, IsZoomed, PostMessageW, SWP_NOZORDER, SetCursorPos, SetForegroundWindow,
    SetWindowPos, WM_INPUTLANGCHANGEREQUEST,
};
use windows::core::{BOOL, Error, HSTRING, PCWSTR};

use crate::util::XResult;

const POLL: Duration = Duration::from_millis(100);
const SETTLE: Duration = Duration::from_millis(500);
const STROKE: Duration = Duration::from_millis(15);
const EXTENDED: [VIRTUAL_KEY; 10] = [
    VK_RMENU, VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_HOME, VK_END, VK_PRIOR, VK_NEXT, VK_INSERT,
];

#[derive(Clone, Copy, PartialEq)]
pub struct Shown(HWND);

pub struct Control {
    pub name: String,
    pub kind: UIA_CONTROLTYPE_ID,
    pub area: RECT,
}

pub struct Layout(HKL);

pub struct Desktop {
    automation: IUIAutomation,
}

struct Search {
    process: u32,
    found: Vec<HWND>,
}

/// Explains which call to Windows failed.
///
/// # Arguments
/// * `call` - What was being done.
///
/// # Returns
/// A function that writes the error.
fn failed(call: &str) -> impl Fn(Error) -> String {
    move |error| format!("could not {call}: {error}")
}

/// Collects the visible windows of one process.
///
/// # Arguments
/// * `window` - A top-level window.
/// * `search` - The address of a `Search`.
///
/// # Returns
/// Always true, to see every window.
unsafe extern "system" fn collect(window: HWND, search: LPARAM) -> BOOL {
    let search = unsafe { &mut *(search.0 as *mut Search) };
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    if process == search.process && unsafe { IsWindowVisible(window) }.as_bool() {
        search.found.push(window);
    }
    true.into()
}

/// Waits until something is true.
///
/// # Arguments
/// * `what` - What is awaited, for the error.
/// * `limit` - How long to wait.
/// * `ready` - Gives the value once it is there.
///
/// # Returns
/// The value.
///
/// # Errors
/// Returns an error when the time runs out.
pub fn wait_for<T>(
    what: &str,
    limit: Duration,
    mut ready: impl FnMut() -> Option<T>,
) -> XResult<T> {
    let start = Instant::now();
    loop {
        if let Some(value) = ready() {
            return Ok(value);
        }
        if start.elapsed() > limit {
            return Err(format!("{what} did not happen in {limit:?}"));
        }
        thread::sleep(POLL);
    }
}

impl Shown {
    /// Finds a visible window of a process by its title.
    ///
    /// # Arguments
    /// * `process` - The process id.
    /// * `title` - The whole title.
    ///
    /// # Returns
    /// The window, or `None` while there is none.
    pub fn find(process: u32, title: &str) -> Option<Self> {
        let mut search = Search {
            process,
            found: Vec::new(),
        };
        let address = LPARAM(&raw mut search as isize);
        unsafe { EnumWindows(Some(collect), address) }.ok()?;
        search
            .found
            .into_iter()
            .map(Shown)
            .find(|window| window.title() == title)
    }

    /// Reads the window's title.
    ///
    /// # Returns
    /// The title, empty when it has none.
    fn title(self) -> String {
        let mut text = [0u16; 256];
        let length = unsafe { GetWindowTextW(self.0, &mut text) };
        String::from_utf16_lossy(&text[..usize::try_from(length).unwrap_or(0)])
    }

    /// Tells whether the window still exists and can be seen.
    ///
    /// # Returns
    /// False once it is closed.
    pub fn is_open(self) -> bool {
        unsafe { IsWindow(Some(self.0)).as_bool() && IsWindowVisible(self.0).as_bool() }
    }

    /// Tells whether the window is maximised.
    ///
    /// # Returns
    /// True while it fills its display.
    pub fn is_maximized(self) -> bool {
        unsafe { IsZoomed(self.0) }.as_bool()
    }

    /// Brings the window to the front at a place and size.
    ///
    /// # Arguments
    /// * `area` - Left, top, width and height in pixels.
    ///
    /// # Errors
    /// Returns an error when the window cannot be moved.
    pub fn place(self, area: [i32; 4]) -> XResult<()> {
        let [left, top, width, height] = area;
        unsafe {
            SetWindowPos(self.0, None, left, top, width, height, SWP_NOZORDER)
                .map_err(failed("move the window"))?;
            let _ = SetForegroundWindow(self.0);
        }
        thread::sleep(SETTLE);
        Ok(())
    }

    /// Types with a layout in this window from now on.
    ///
    /// # Arguments
    /// * `layout` - The layout.
    ///
    /// # Errors
    /// Returns an error when the window cannot be told.
    pub fn use_layout(self, layout: &Layout) -> XResult<()> {
        let change = LPARAM(layout.0.0 as isize);
        unsafe { PostMessageW(Some(self.0), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), change) }
            .map_err(failed("change the keyboard layout"))?;
        thread::sleep(SETTLE);
        Ok(())
    }

    /// Reads where the window is.
    ///
    /// # Returns
    /// Its rectangle in pixels.
    ///
    /// # Errors
    /// Returns an error when the window is gone.
    pub fn area(self) -> XResult<RECT> {
        let mut area = RECT::default();
        unsafe { GetWindowRect(self.0, &mut area) }.map_err(failed("find the window"))?;
        Ok(area)
    }
}

/// Copies part of the screen.
///
/// # Arguments
/// * `area` - The part, in pixels.
///
/// # Returns
/// The width and the pixels, as `png::encode` takes them.
///
/// # Errors
/// Returns an error when Windows gives no pixels.
pub fn capture(area: RECT) -> XResult<(usize, Vec<u8>)> {
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    let row = usize::try_from(width).map_err(|_| "the window has no width")?;
    let rows = usize::try_from(height).map_err(|_| "the window has no height")?;
    let mut pixels = vec![0u8; row * rows * 4];
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let read = unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let before = SelectObject(memory, bitmap.into());
        let copied = BitBlt(
            memory,
            0,
            0,
            width,
            height,
            Some(screen),
            area.left,
            area.top,
            SRCCOPY,
        );
        SelectObject(memory, before);
        let read = copied.map(|()| {
            GetDIBits(
                memory,
                bitmap,
                0,
                height as u32,
                Some(pixels.as_mut_ptr().cast::<c_void>()),
                &mut info,
                DIB_RGB_COLORS,
            )
        });
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        read
    };
    match read.map_err(failed("copy the screen"))? {
        0 => Err("the screen gave no pixels".to_string()),
        _ => Ok((row, pixels)),
    }
}

/// Sends events as if they came from the mouse or the keyboard.
///
/// # Arguments
/// * `events` - The events.
///
/// # Errors
/// Returns an error when Windows does not take them all.
fn send(events: &[INPUT]) -> XResult<()> {
    let sent = unsafe { SendInput(events, size_of::<INPUT>() as i32) };
    if sent as usize == events.len() {
        Ok(())
    } else {
        Err(format!("only {sent} of {} events were sent", events.len()))
    }
}

/// Moves the pointer.
///
/// # Arguments
/// * `x` - Pixels from the left of the screen.
/// * `y` - Pixels from the top.
///
/// # Errors
/// Returns an error when Windows refuses.
pub fn point_at(x: i32, y: i32) -> XResult<()> {
    unsafe { SetCursorPos(x - 1, y) }.map_err(failed("move the pointer"))?;
    thread::sleep(POLL);
    unsafe { SetCursorPos(x, y) }.map_err(failed("move the pointer"))?;
    thread::sleep(SETTLE);
    Ok(())
}

/// Presses and releases the left button where the pointer is.
///
/// # Errors
/// Returns an error when Windows does not take the events.
pub fn click() -> XResult<()> {
    let event = |flags: MOUSE_EVENT_FLAGS| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    send(&[event(MOUSEEVENTF_LEFTDOWN)])?;
    thread::sleep(POLL);
    send(&[event(MOUSEEVENTF_LEFTUP)])?;
    thread::sleep(SETTLE);
    Ok(())
}

/// Presses keys together and releases them, each with the place it has on a real keyboard.
///
/// # Arguments
/// * `keys` - The keys, modifiers first.
///
/// # Errors
/// Returns an error when Windows does not take the events.
pub fn strike(keys: &[VIRTUAL_KEY]) -> XResult<()> {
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
    for key in keys {
        send(&[event(*key, KEYBD_EVENT_FLAGS(0))])?;
        thread::sleep(STROKE);
    }
    for key in keys.iter().rev() {
        send(&[event(*key, KEYEVENTF_KEYUP)])?;
        thread::sleep(STROKE);
    }
    Ok(())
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
}

impl Desktop {
    /// Connects to UI Automation, which screen readers use too.
    ///
    /// # Returns
    /// The connection.
    ///
    /// # Errors
    /// Returns an error when Windows has none.
    pub fn connect() -> XResult<Self> {
        let automation = unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(failed("start COM"))?;
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        };
        Ok(Self {
            automation: automation.map_err(failed("start UI Automation"))?,
        })
    }

    /// Lists what a screen reader finds in a window.
    ///
    /// # Arguments
    /// * `window` - The window.
    ///
    /// # Returns
    /// Every element with its name, kind and place.
    ///
    /// # Errors
    /// Returns an error when the window does not answer.
    pub fn controls(&self, window: Shown) -> XResult<Vec<Control>> {
        let read = || unsafe {
            let root = self.automation.ElementFromHandle(window.0)?;
            let all = root.FindAll(
                TreeScope_Descendants,
                &self.automation.CreateTrueCondition()?,
            )?;
            (0..all.Length()?)
                .map(|index| {
                    let element = all.GetElement(index)?;
                    Ok(Control {
                        name: element.CurrentName()?.to_string(),
                        kind: element.CurrentControlType()?,
                        area: element.CurrentBoundingRectangle()?,
                    })
                })
                .collect::<windows::core::Result<Vec<Control>>>()
        };
        read().map_err(failed("read the names of the controls"))
    }
}
