#![allow(unsafe_code)]

use std::ffi::c_void;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Ole::{SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetUBound};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, TreeScope_Descendants, UIA_CONTROLTYPE_ID,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEINPUT, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, IsZoomed, SWP_NOZORDER, SetCursorPos, SetForegroundWindow, SetWindowPos,
};
use windows::core::{BOOL, Error};

use super::front::{may_send, pointer_is_in};
use crate::util::XResult;

const POLL: Duration = Duration::from_millis(100);
const SETTLE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, PartialEq)]
pub struct Shown(HWND);

pub struct Control {
    pub id: Vec<i32>,
    pub name: String,
    pub kind: UIA_CONTROLTYPE_ID,
    pub area: RECT,
}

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
pub fn failed(call: &str) -> impl Fn(Error) -> String {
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
    if owner(window) == search.process && unsafe { IsWindowVisible(window) }.as_bool() {
        search.found.push(window);
    }
    true.into()
}

/// Reads the number that stays with an element while it exists.
///
/// # Arguments
/// * `element` - The element.
///
/// # Returns
/// Its parts.
///
/// # Errors
/// Returns an error when the element is gone.
fn identify(element: &IUIAutomationElement) -> windows::core::Result<Vec<i32>> {
    unsafe {
        let parts = element.GetRuntimeId()?;
        let read = SafeArrayGetUBound(parts, 1).and_then(|last| {
            (0..=last)
                .map(|place| {
                    let mut part = 0i32;
                    SafeArrayGetElement(parts, &place, (&raw mut part).cast())?;
                    Ok(part)
                })
                .collect()
        });
        SafeArrayDestroy(parts)?;
        read
    }
}

/// Finds the process a window belongs to.
///
/// # Arguments
/// * `window` - The window.
///
/// # Returns
/// The process id, 0 when there is no such window.
pub fn owner(window: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

/// Reads what a screen reader says of an element.
///
/// # Arguments
/// * `element` - The element.
///
/// # Returns
/// Its identity, name, kind and place.
///
/// # Errors
/// Returns an error when it is gone.
fn describe(element: &IUIAutomationElement) -> windows::core::Result<Control> {
    let id = identify(element)?;
    unsafe {
        Ok(Control {
            id,
            name: element.CurrentName()?.to_string(),
            kind: element.CurrentControlType()?,
            area: element.CurrentBoundingRectangle()?,
        })
    }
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
        Self::all(process)
            .into_iter()
            .find(|window| window.title() == title)
    }

    /// Lists the visible windows of a process.
    ///
    /// # Arguments
    /// * `process` - The process id.
    ///
    /// # Returns
    /// The windows, the topmost first.
    pub fn all(process: u32) -> Vec<Self> {
        let mut search = Search {
            process,
            found: Vec::new(),
        };
        let address = LPARAM(&raw mut search as isize);
        let _ = unsafe { EnumWindows(Some(collect), address) };
        search.found.into_iter().map(Shown).collect()
    }

    /// Gives the window's handle for other calls to Windows.
    ///
    /// # Returns
    /// The handle.
    pub fn handle(self) -> HWND {
        self.0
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
        self.stretch(area)?;
        let _ = unsafe { SetForegroundWindow(self.0) };
        thread::sleep(SETTLE);
        Ok(())
    }

    /// Moves the window without waiting for what it draws.
    ///
    /// # Arguments
    /// * `area` - Left, top, width and height in pixels.
    ///
    /// # Errors
    /// Returns an error when the window cannot be moved.
    pub fn stretch(self, area: [i32; 4]) -> XResult<()> {
        let [left, top, width, height] = area;
        unsafe { SetWindowPos(self.0, None, left, top, width, height, SWP_NOZORDER) }
            .map_err(failed("move the window"))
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
/// Returns an error when another program would get one or Windows does not take them all.
pub fn send(events: &[INPUT]) -> XResult<()> {
    events.iter().try_for_each(may_send)?;
    deliver(events)
}

/// Sends events without asking which program gets them.
///
/// # Arguments
/// * `events` - The events.
///
/// # Errors
/// Returns an error when Windows does not take them all.
fn deliver(events: &[INPUT]) -> XResult<()> {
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
/// Returns an error when another program would get the events or Windows does not take them.
pub fn click() -> XResult<()> {
    press_button(MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, send)
}

/// Presses and releases the left button where the pointer is, in a program the suite opened itself.
///
/// # Arguments
/// * `window` - A window of that program.
///
/// # Errors
/// Returns an error when another program would get the click or Windows does not take it.
pub fn click_in(window: Shown) -> XResult<()> {
    pointer_is_in(window)?;
    press_button(MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, deliver)
}

/// Presses and releases the right button where the pointer is.
///
/// # Errors
/// Returns an error when another program would get the events or Windows does not take them.
pub fn right_click() -> XResult<()> {
    press_button(MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, send)
}

/// Presses and releases a button of the mouse.
///
/// # Arguments
/// * `down` - The event of the press.
/// * `up` - The event of the release.
/// * `send` - Sends them.
///
/// # Errors
/// Returns an error when the events are not sent.
fn press_button(
    down: MOUSE_EVENT_FLAGS,
    up: MOUSE_EVENT_FLAGS,
    send: fn(&[INPUT]) -> XResult<()>,
) -> XResult<()> {
    let event = |flags: MOUSE_EVENT_FLAGS| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    send(&[event(down)])?;
    thread::sleep(POLL);
    send(&[event(up)])?;
    thread::sleep(SETTLE);
    Ok(())
}

/// Presses keys together and releases them.
///
/// # Arguments
/// * `keys` - The keys, modifiers first.
///
/// # Errors
/// Returns an error when another program would get the events or Windows does not take them.
pub fn strike(keys: &[VIRTUAL_KEY]) -> XResult<()> {
    let event = |key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let down = keys.iter().map(|key| event(*key, KEYBD_EVENT_FLAGS(0)));
    let up = keys.iter().rev().map(|key| event(*key, KEYEVENTF_KEYUP));
    send(&down.chain(up).collect::<Vec<_>>())?;
    thread::sleep(SETTLE);
    Ok(())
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
                .map(|index| describe(&all.GetElement(index)?))
                .collect::<windows::core::Result<Vec<Control>>>()
        };
        read().map_err(failed("read the names of the controls"))
    }

    /// Reads what has the keyboard.
    ///
    /// # Returns
    /// The control, or `None` while there is none.
    pub fn focused(&self) -> Option<Control> {
        describe(&unsafe { self.automation.GetFocusedElement() }.ok()?).ok()
    }
}
