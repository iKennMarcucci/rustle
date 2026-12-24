#![allow(unsafe_code)]

use std::path::{Path, PathBuf};
use std::thread;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FileOpenDialog, IFileOpenDialog,
    IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{HSTRING, Result};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

/// Shows the Windows file chooser opened at `directory` and hands the chosen file to `done`.
///
/// # Arguments
/// * `directory` - The folder the chooser starts in.
/// * `prompt` - The title of the confirm button.
/// * `done` - Called once, on another thread, with the chosen file, or `None` when cancelled or unavailable.
pub fn choose_file(
    directory: &Path,
    prompt: &str,
    done: impl FnOnce(Option<PathBuf>) + Send + 'static,
) {
    let owner = unsafe { GetActiveWindow() } as isize;
    let (directory, prompt) = (directory.to_path_buf(), prompt.to_string());
    let shown = thread::Builder::new()
        .name("rustle-file-dialog".to_string())
        .spawn(move || done(run(&directory, &prompt, owner)));
    drop(shown);
}

/// Shows the chooser on the calling thread and waits for the answer.
///
/// # Arguments
/// * `directory` - The folder the chooser starts in.
/// * `prompt` - The title of the confirm button.
/// * `owner` - The window the chooser belongs to, or 0.
///
/// # Returns
/// The chosen file, or `None` when cancelled or unavailable.
fn run(directory: &Path, prompt: &str, owner: isize) -> Option<PathBuf> {
    let started =
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    if started.is_err() {
        return None;
    }
    let owner = (owner != 0).then_some(HWND(owner as *mut _));
    let chosen = prepare(directory, prompt).and_then(|dialog| ask(&dialog, owner));
    unsafe { CoUninitialize() };
    chosen.ok()
}

/// Builds a chooser for one existing file.
///
/// # Arguments
/// * `directory` - The folder it starts in; Windows picks one when this is missing.
/// * `prompt` - The title of the confirm button.
///
/// # Returns
/// The chooser, not shown yet.
///
/// # Errors
/// Returns the COM error.
fn prepare(directory: &Path, prompt: &str) -> Result<IFileOpenDialog> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let options = dialog.GetOptions()?;
        dialog.SetOptions(options | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_NOCHANGEDIR)?;
        dialog.SetOkButtonLabel(&HSTRING::from(prompt))?;
        let folder: Result<IShellItem> =
            SHCreateItemFromParsingName(&HSTRING::from(directory.as_os_str()), None);
        if let Ok(folder) = folder {
            dialog.SetFolder(&folder)?;
        }
        Ok(dialog)
    }
}

/// Shows a chooser and waits for it to close.
///
/// # Arguments
/// * `dialog` - The chooser.
/// * `owner` - The window it belongs to.
///
/// # Returns
/// The chosen file.
///
/// # Errors
/// Returns an error when it is cancelled or cannot be shown.
fn ask(dialog: &IFileOpenDialog, owner: Option<HWND>) -> Result<PathBuf> {
    unsafe {
        dialog.Show(owner)?;
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = PathBuf::from(name.to_hstring().to_os_string());
        CoTaskMemFree(Some(name.0.cast()));
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, IsWindowVisible, PostMessageW, WM_CLOSE, WM_COMMAND,
    };
    use windows::core::BOOL;

    const WAIT: Duration = Duration::from_secs(20);
    const OK_BUTTON: usize = 1;

    unsafe extern "system" fn first_visible(window: HWND, found: LPARAM) -> BOOL {
        if unsafe { IsWindowVisible(window) }.as_bool() {
            unsafe { *(found.0 as *mut isize) = window.0 as isize };
            return BOOL(0);
        }
        BOOL(1)
    }

    fn answer(message: u32, button: usize, name: Option<&str>) -> Option<Result<PathBuf>> {
        let folder = std::env::temp_dir().join(format!("rustle-dialog-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("clave ñ.txt"), "x").unwrap();
        let name = name.map(str::to_string);
        let (thread_sender, thread_receiver) = mpsc::channel();
        let (sender, receiver) = mpsc::channel();
        let started_in = folder.clone();
        thread::spawn(move || {
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.unwrap();
            let dialog = prepare(&started_in, "Elegir").unwrap();
            if let Some(name) = name {
                unsafe { dialog.SetFileName(&HSTRING::from(name)) }.unwrap();
            }
            let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
            thread_sender.send(id).unwrap();
            let _ = sender.send(ask(&dialog, None));
        });
        let id = thread_receiver.recv_timeout(WAIT).unwrap();
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            let mut window: isize = 0;
            unsafe {
                let _ = EnumThreadWindows(
                    id,
                    Some(first_visible),
                    LPARAM(std::ptr::from_mut(&mut window) as isize),
                );
                if window != 0 {
                    let _ = PostMessageW(
                        Some(HWND(window as *mut _)),
                        message,
                        WPARAM(button),
                        LPARAM(0),
                    );
                }
            }
            if let Ok(result) = receiver.recv_timeout(Duration::from_millis(300)) {
                std::fs::remove_dir_all(&folder).unwrap();
                return Some(result);
            }
        }
        None
    }

    #[test]
    fn the_chooser_gives_the_file_or_nothing_when_closed() {
        assert!(answer(WM_CLOSE, 0, None).unwrap().is_err());
        let chosen = answer(WM_COMMAND, OK_BUTTON, Some("clave ñ.txt"))
            .unwrap()
            .unwrap();
        assert_eq!(chosen.file_name().unwrap(), "clave ñ.txt");
    }
}
