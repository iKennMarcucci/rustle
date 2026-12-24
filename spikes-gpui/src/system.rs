#![allow(unsafe_code)]

use std::arch::x86_64::_rdtsc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use windows::Win32::Foundation::{COLORREF, FILETIME, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_TIMING_INFO, DWMWA_CLOAK, DWMWA_CLOAKED, DwmFlush, DwmGetCompositionTimingInfo,
    DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    GetDC, GetPixel, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::System::WindowsProgramming::QueryProcessCycleTime;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VIRTUAL_KEY, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUI_INMOVESIZE, GUITHREADINFO, GetClientRect, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW, SC_MOVE,
    SHOW_WINDOW_CMD, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetCursorPos, SetWindowPos,
    ShowWindowAsync, WM_DPICHANGED, WM_KEYDOWN, WM_SYSCOMMAND,
};

#[derive(Clone, Copy)]
pub struct Handle(isize);

pub struct Usage {
    at: Instant,
    clock: u64,
    cycles: u64,
    ticks: Duration,
}

pub struct Spent {
    pub cycles: Duration,
    pub ticks: Duration,
}

pub struct Background<T> {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<T>,
}

impl<T: Send + 'static> Background<T> {
    /// Runs work on its own thread until told to stop.
    ///
    /// # Arguments
    /// * `work` - The work, which must end soon after the flag is set.
    ///
    /// # Returns
    /// The running work.
    pub fn start(work: impl FnOnce(&AtomicBool) -> T + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        Self {
            stop,
            thread: thread::spawn(move || work(&flag)),
        }
    }

    /// Returns whether the work ended.
    pub fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }

    /// Waits for the work and returns its result.
    ///
    /// # Errors
    /// Returns an error when the thread panicked.
    pub fn finish(self) -> Result<T> {
        self.stop.store(true, Ordering::Release);
        self.thread
            .join()
            .map_err(|_| anyhow::anyhow!("a helper thread panicked"))
    }
}

impl Usage {
    /// Reads the processor time this process has used.
    ///
    /// # Errors
    /// Returns an error when Windows does not give it.
    pub fn now() -> Result<Self> {
        let mut cycles = 0;
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        unsafe {
            let process = GetCurrentProcess();
            QueryProcessCycleTime(process, &mut cycles)?;
            GetProcessTimes(process, created, exited, kernel, user)?;
        }
        Ok(Self {
            at: Instant::now(),
            clock: unsafe { _rdtsc() },
            cycles,
            ticks: duration(*kernel) + duration(*user),
        })
    }

    /// Measures the processor time used since this reading.
    ///
    /// # Errors
    /// Returns an error when Windows does not give it.
    pub fn spent(&self) -> Result<Spent> {
        let now = Self::now()?;
        let clock = (now.clock - self.clock) as f64 / now.at.duration_since(self.at).as_secs_f64();
        Ok(Spent {
            cycles: Duration::from_secs_f64((now.cycles - self.cycles) as f64 / clock),
            ticks: now.ticks - self.ticks,
        })
    }
}

impl Handle {
    /// Wraps the handle of a window of this program.
    ///
    /// # Arguments
    /// * `raw` - The handle as a number.
    ///
    /// # Returns
    /// The wrapped handle.
    pub fn new(raw: isize) -> Self {
        Self(raw)
    }

    /// Returns the handle for a system call.
    fn raw(self) -> HWND {
        HWND(self.0 as _)
    }

    /// Returns whether keys go to this window.
    pub fn has_keyboard(self) -> bool {
        unsafe { GetForegroundWindow() == self.raw() }
    }

    /// Checks that this window is in front, before anything is sent to it or read from the screen.
    ///
    /// # Errors
    /// Returns an error when another window has the keyboard or this one is hidden.
    fn stay_in_front(self) -> Result<()> {
        ensure!(
            self.has_keyboard() && !self.is_hidden(),
            "the window is no longer in front"
        );
        Ok(())
    }

    /// Returns whether nobody can see the window: hidden, minimised or on another desktop.
    pub fn is_hidden(self) -> bool {
        let mut cloaked = 0_u32;
        unsafe {
            let asked = DwmGetWindowAttribute(
                self.raw(),
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            );
            !IsWindowVisible(self.raw()).as_bool()
                || IsIconic(self.raw()).as_bool()
                || (asked.is_ok() && cloaked != 0)
        }
    }

    /// Shows, hides, minimises or restores the window.
    ///
    /// # Arguments
    /// * `command` - What to do.
    pub fn show(self, command: SHOW_WINDOW_CMD) {
        let _ = unsafe { ShowWindowAsync(self.raw(), command) };
    }

    /// Hides the window the way another virtual desktop does, or shows it again.
    ///
    /// # Arguments
    /// * `on` - Whether to hide it.
    ///
    /// # Errors
    /// Returns an error when the desktop refuses.
    pub fn cloak(self, on: bool) -> Result<()> {
        let value = i32::from(on);
        unsafe {
            DwmSetWindowAttribute(
                self.raw(),
                DWMWA_CLOAK,
                (&raw const value).cast(),
                size_of::<i32>() as u32,
            )?;
        }
        Ok(())
    }

    /// Starts moving the window with the keyboard, which runs a loop inside Windows.
    ///
    /// # Errors
    /// Returns an error when the message is not delivered.
    pub fn start_moving(self) -> Result<()> {
        unsafe {
            PostMessageW(
                Some(self.raw()),
                WM_SYSCOMMAND,
                WPARAM(SC_MOVE as usize),
                LPARAM(0),
            )?;
        }
        Ok(())
    }

    /// Returns whether Windows runs its own loop to move the window.
    ///
    /// # Errors
    /// Returns an error when the window is gone.
    pub fn is_moving(self) -> Result<bool> {
        let mut thread = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetGUIThreadInfo(GetWindowThreadProcessId(self.raw(), None), &mut thread)? };
        Ok(thread.flags.contains(GUI_INMOVESIZE))
    }

    /// Ends the loop that moves the window, with a message that only this window gets.
    ///
    /// # Errors
    /// Returns an error when the message is not delivered.
    pub fn stop_moving(self) -> Result<()> {
        let escape = WPARAM(usize::from(VK_ESCAPE.0));
        unsafe { PostMessageW(Some(self.raw()), WM_KEYDOWN, escape, LPARAM(0))? };
        Ok(())
    }

    /// Reads the window's rectangle in pixels.
    ///
    /// # Errors
    /// Returns an error when the window is gone.
    fn rectangle(self) -> Result<RECT> {
        let mut rectangle = RECT::default();
        unsafe { GetWindowRect(self.raw(), &mut rectangle)? };
        Ok(rectangle)
    }

    /// Returns the window's dots per inch.
    pub fn dpi(self) -> u32 {
        unsafe { GetDpiForWindow(self.raw()) }
    }

    /// Tells the window that it reached a monitor with another scale.
    ///
    /// # Arguments
    /// * `dpi` - The dots per inch of that monitor.
    ///
    /// # Errors
    /// Returns an error when the window is gone.
    pub fn change_dpi(self, dpi: u32) -> Result<()> {
        let mut rectangle = self.rectangle()?;
        rectangle.right += if dpi == self.dpi() { -40 } else { 40 };
        unsafe {
            SendMessageW(
                self.raw(),
                WM_DPICHANGED,
                Some(WPARAM((dpi | dpi << 16) as usize)),
                Some(LPARAM(&raw const rectangle as isize)),
            );
        }
        Ok(())
    }

    /// Moves and sizes the window.
    ///
    /// # Arguments
    /// * `left`, `top`, `width`, `height` - The new rectangle in pixels.
    ///
    /// # Errors
    /// Returns an error when the window is gone.
    pub fn place(self, left: i32, top: i32, width: i32, height: i32) -> Result<()> {
        let flags = SWP_NOACTIVATE | SWP_NOZORDER;
        unsafe { SetWindowPos(self.raw(), None, left, top, width, height, flags)? };
        Ok(())
    }

    /// Looks on screen at the first rows and columns of the window, which hold no text.
    ///
    /// # Arguments
    /// * `colour` - What fills them when nothing is missing at the right or at the bottom.
    ///
    /// # Returns
    /// Whether they are full, in one picture taken after the desktop composed at least once.
    ///
    /// # Errors
    /// Returns an error when the window is not in front or the screen cannot be read.
    pub fn is_filled(self, colour: u32) -> Result<bool> {
        const INSET: i32 = 12;
        self.stay_in_front()?;
        let mut client = RECT::default();
        let mut origin = POINT::default();
        unsafe {
            DwmFlush()?;
            GetClientRect(self.raw(), &mut client)?;
            ensure!(ClientToScreen(self.raw(), &mut origin).as_bool());
            let (width, height) = (client.right, client.bottom);
            let screen = GetDC(None);
            let picture = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let before = SelectObject(picture, bitmap.into());
            let (x, y) = (origin.x, origin.y);
            let copied = BitBlt(picture, 0, 0, width, height, Some(screen), x, y, SRCCOPY);
            let matches = |x, y| {
                let COLORREF(seen) = GetPixel(picture, x, y);
                (seen & 0xFF) << 16 | seen & 0xFF00 | seen >> 16 & 0xFF == colour
            };
            let filled =
                (0..width).all(|x| matches(x, INSET)) && (0..height).all(|y| matches(INSET, y));
            SelectObject(picture, before);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(picture);
            ReleaseDC(None, screen);
            copied?;
            Ok(filled)
        }
    }

    /// Puts the mouse in the middle of the window.
    ///
    /// # Errors
    /// Returns an error when the window is gone.
    pub fn point_at(self) -> Result<()> {
        let rectangle = self.rectangle()?;
        unsafe {
            SetCursorPos(
                (rectangle.left + rectangle.right) / 2,
                (rectangle.top + rectangle.bottom) / 2,
            )?;
        }
        Ok(())
    }

    /// Presses a key once.
    ///
    /// # Arguments
    /// * `code` - The key.
    ///
    /// # Returns
    /// When it was pressed.
    ///
    /// # Errors
    /// Returns an error when the window is not in front or Windows refuses the key.
    pub fn press(self, code: VIRTUAL_KEY) -> Result<Instant> {
        self.stay_in_front()?;
        let at = Instant::now();
        send(key(code, KEYBD_EVENT_FLAGS::default()))?;
        Ok(at)
    }

    /// Turns the mouse wheel one step.
    ///
    /// # Errors
    /// Returns an error when the window is not in front or Windows refuses the step.
    pub fn wheel(self) -> Result<()> {
        self.stay_in_front()?;
        send(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    mouseData: 120,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    ..Default::default()
                },
            },
        })
    }
}

/// Lets go a key that was pressed, wherever the keyboard is now, so that it does not stay down.
///
/// # Arguments
/// * `code` - The key.
///
/// # Errors
/// Returns an error when Windows refuses it.
pub fn release(code: VIRTUAL_KEY) -> Result<()> {
    send(key(code, KEYEVENTF_KEYUP))
}

/// Builds the event of one key.
///
/// # Arguments
/// * `code` - The key.
/// * `flags` - Whether it goes down or up.
///
/// # Returns
/// The event.
fn key(code: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

/// Sends one event as if it came from the hardware.
///
/// # Arguments
/// * `input` - The event.
///
/// # Errors
/// Returns an error when Windows does not take it.
fn send(input: INPUT) -> Result<()> {
    let taken = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
    ensure!(taken == 1, "Windows blocked the input");
    Ok(())
}

/// Converts a processor time given by Windows.
///
/// # Arguments
/// * `time` - The time in steps of 100 ns.
///
/// # Returns
/// The same time.
fn duration(time: FILETIME) -> Duration {
    let steps = u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    Duration::from_nanos(steps * 100)
}

/// Measures how often the desktop refreshes, which takes about a second.
///
/// # Errors
/// Returns an error when the desktop does not compose.
pub fn measured_rate() -> Result<f64> {
    const REFRESHES: u32 = 60;
    unsafe { DwmFlush()? };
    let start = Instant::now();
    for _ in 0..REFRESHES {
        unsafe { DwmFlush()? };
    }
    Ok(f64::from(REFRESHES) / start.elapsed().as_secs_f64())
}

/// Reads how often the desktop says that it refreshes.
///
/// # Errors
/// Returns an error when the desktop does not say.
pub fn refresh_rate() -> Result<f64> {
    let mut timing = DWM_TIMING_INFO {
        cbSize: size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut timing) }
        .context("reading the refresh rate")?;
    let rate = timing.rateRefresh;
    Ok(f64::from(rate.uiNumerator) / f64::from(rate.uiDenominator.max(1)))
}
