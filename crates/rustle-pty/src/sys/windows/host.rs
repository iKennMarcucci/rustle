use std::cell::Cell;
use std::ffi::{CStr, OsString};
use std::fs::File;
use std::io;
use std::mem;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{LazyLock, Once};

use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_NO_DATA, HANDLE, HMODULE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Console::{COORD, HPCON, SetConsoleCtrlHandler};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::System::Threading::{
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::core::{HRESULT, w};

use super::launch::wide;
use super::{ConsoleHost, owned};
use crate::PtySize;

const PIN: &str = include_str!("../../../../../packaging/windows/conpty.toml");
const FOLDER: &str = "conpty";
const LIBRARY: &str = "conpty.dll";
const HOST_PROGRAM: &str = "OpenConsole.exe";
const WIDTH_PER_CODEPOINT: u32 = 0x10;
const MAX_IMAGE_PATH: usize = 32_768;
const FROM_WIN32: u32 = 0x8007_0000;

static BUNDLED: LazyLock<Option<Library>> = LazyLock::new(Library::bundled);
static SYSTEM: LazyLock<Option<Library>> = LazyLock::new(Library::system);
static CTRL_C: Once = Once::new();

type Create = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT;
type Resize = unsafe extern "system" fn(HPCON, COORD) -> HRESULT;
type Clear = unsafe extern "system" fn(HPCON, i32) -> HRESULT;
type Close = unsafe extern "system" fn(HPCON);
type Release = unsafe extern "system" fn(HPCON) -> HRESULT;
type HostProcess = unsafe extern "system" fn(HPCON, u32, *mut HANDLE) -> HRESULT;

struct Library {
    create: Create,
    resize: Resize,
    clear: Option<Clear>,
    close: Close,
    release: Release,
    host_process: Option<HostProcess>,
    host_program: Option<PathBuf>,
    flags: u32,
}

pub struct PseudoConsole {
    handle: HPCON,
    library: &'static Library,
    size: Cell<PtySize>,
}

impl std::fmt::Debug for PseudoConsole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PseudoConsole").field(&self.handle).finish()
    }
}

impl Library {
    /// Loads the console host that comes with Rustle, from its folder beside the program.
    ///
    /// # Returns
    /// The library, or `None` when a file is missing or Windows refuses to load it.
    fn bundled() -> Option<Self> {
        let program = std::env::current_exe().ok()?;
        let folder = program.parent()?.join(FOLDER).join(pinned_version()?);
        let host_program = folder.join(HOST_PROGRAM);
        if !host_program.is_file() {
            return None;
        }
        let module = unsafe {
            LoadLibraryExW(
                wide(folder.join(LIBRARY)).as_ptr(),
                ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return None;
        }
        Some(unsafe {
            Self {
                create: mem::transmute::<usize, Create>(address(
                    module,
                    c"ConptyCreatePseudoConsole",
                )?),
                resize: mem::transmute::<usize, Resize>(address(
                    module,
                    c"ConptyResizePseudoConsole",
                )?),
                clear: Some(mem::transmute::<usize, Clear>(address(
                    module,
                    c"ConptyClearPseudoConsole",
                )?)),
                close: mem::transmute::<usize, Close>(address(
                    module,
                    c"ConptyClosePseudoConsole",
                )?),
                release: mem::transmute::<usize, Release>(address(
                    module,
                    c"ConptyReleasePseudoConsole",
                )?),
                host_process: Some(mem::transmute::<usize, HostProcess>(address(
                    module,
                    c"ConptyDuplicateHostProcessHandle",
                )?)),
                host_program: Some(host_program),
                flags: WIDTH_PER_CODEPOINT,
            }
        })
    }

    /// Finds the console host inside Windows.
    ///
    /// # Returns
    /// The library, or `None` on a Windows older than Rustle supports.
    fn system() -> Option<Self> {
        let module = unsafe { GetModuleHandleW(w!("kernel32.dll")) };
        Some(unsafe {
            Self {
                create: mem::transmute::<usize, Create>(address(module, c"CreatePseudoConsole")?),
                resize: mem::transmute::<usize, Resize>(address(module, c"ResizePseudoConsole")?),
                clear: None,
                close: mem::transmute::<usize, Close>(address(module, c"ClosePseudoConsole")?),
                release: mem::transmute::<usize, Release>(address(
                    module,
                    c"ReleasePseudoConsole",
                )?),
                host_process: None,
                host_program: None,
                flags: 0,
            }
        })
    }
}

impl PseudoConsole {
    /// Opens a pseudoconsole, with Rustle's own host when it can be loaded.
    ///
    /// # Arguments
    /// * `size` - The initial grid.
    /// * `input` - The end of the input pipe the host reads.
    /// * `output` - The end of the output pipe the host writes.
    ///
    /// # Errors
    /// Returns the host's error, or `Unsupported` without any host.
    pub fn create(size: PtySize, input: &File, output: &File) -> io::Result<Self> {
        CTRL_C.call_once(|| unsafe {
            SetConsoleCtrlHandler(None, 0);
        });
        let library = BUNDLED
            .as_ref()
            .or(SYSTEM.as_ref())
            .ok_or(io::ErrorKind::Unsupported)?;
        let mut handle = 0;
        checked(unsafe {
            (library.create)(
                coordinates(size),
                input.as_raw_handle(),
                output.as_raw_handle(),
                library.flags,
                &mut handle,
            )
        })?;
        Ok(Self {
            handle,
            library,
            size: Cell::new(size),
        })
    }

    /// Gives the value the process attribute takes.
    ///
    /// # Returns
    /// The raw handle.
    pub fn raw(&self) -> HPCON {
        self.handle
    }

    /// Lets the host end by itself when the last program leaves, which ends the output.
    pub fn release(&self) {
        unsafe { (self.library.release)(self.handle) };
    }

    /// Applies a new grid size.
    ///
    /// # Arguments
    /// * `size` - The new grid.
    ///
    /// # Errors
    /// Returns the host's error; a host that has ended is not an error.
    pub fn resize(&self, size: PtySize) -> io::Result<()> {
        self.size.set(size);
        match checked(unsafe { (self.library.resize)(self.handle, coordinates(size)) }) {
            Err(error)
                if matches!(
                    error.raw_os_error().map(i32::cast_unsigned),
                    Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA)
                ) =>
            {
                Ok(())
            }
            result => result,
        }
    }

    /// Tells how many columns and rows the host has.
    ///
    /// # Returns
    /// The grid last applied.
    pub fn grid(&self) -> (u16, u16) {
        let size = self.size.get();
        (size.cols, size.rows)
    }

    /// Adds a row and takes it away, which wakes a program without a change of size.
    ///
    /// # Errors
    /// Returns the host's error.
    pub fn nudge(&self) -> io::Result<()> {
        let size = self.size.get();
        self.resize(PtySize {
            rows: size.rows + 1,
            ..size
        })?;
        self.resize(size)
    }

    /// Clears the host's screen, all but the cursor's row, which goes to the top; Windows' own host cannot.
    pub fn clear(&self) {
        if let Some(clear) = self.library.clear {
            unsafe { clear(self.handle, 1) };
        }
    }

    /// Asks which host really runs, because Microsoft's library falls back to the one in Windows by itself.
    ///
    /// # Returns
    /// `Bundled` only when the running program is the one beside the library.
    pub fn host(&self) -> ConsoleHost {
        let running = self.host_image().and_then(|path| path.canonicalize().ok());
        let expected = self
            .library
            .host_program
            .as_ref()
            .and_then(|path| path.canonicalize().ok());
        if running.is_some() && running == expected {
            ConsoleHost::Bundled
        } else {
            ConsoleHost::System
        }
    }

    /// Reads the path of the host's program.
    ///
    /// # Returns
    /// The path, or `None` when the library cannot tell or the host has ended.
    fn host_image(&self) -> Option<PathBuf> {
        let mut process: HANDLE = ptr::null_mut();
        let duplicate = self.library.host_process?;
        checked(unsafe { duplicate(self.handle, PROCESS_QUERY_LIMITED_INFORMATION, &mut process) })
            .ok()?;
        image_path(&owned(process).ok()?)
    }
}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        unsafe { (self.library.close)(self.handle) };
    }
}

/// Reads the pinned version of the console host, which names its folder.
///
/// # Returns
/// The version, such as `1.25.261221001`.
fn pinned_version() -> Option<&'static Path> {
    PIN.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == "version")
        .map(|(_, value)| Path::new(value.trim().trim_matches('"')))
}

/// Finds a function of a loaded library.
///
/// # Arguments
/// * `module` - The library.
/// * `name` - The function's name.
///
/// # Returns
/// Its address, or `None` when the library lacks it.
pub fn address(module: HMODULE, name: &CStr) -> Option<usize> {
    unsafe { GetProcAddress(module, name.as_ptr().cast()) }.map(|function| function as usize)
}

/// Reads the full path of a process' program.
///
/// # Arguments
/// * `process` - The process, opened for limited queries.
///
/// # Returns
/// The path, or `None` when Windows cannot tell.
fn image_path(process: &OwnedHandle) -> Option<PathBuf> {
    if process.as_raw_handle() == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut text = vec![0u16; MAX_IMAGE_PATH];
    let mut length = u32::try_from(text.len()).ok()?;
    let read = unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, text.as_mut_ptr(), &mut length)
    };
    let text = text.get(..usize::try_from(length).ok()?)?;
    (read != 0).then(|| PathBuf::from(OsString::from_wide(text)))
}

/// Converts a grid size to console coordinates, which start at one.
///
/// # Arguments
/// * `size` - The grid.
///
/// # Returns
/// The coordinates, clamped to what the console holds.
fn coordinates(size: PtySize) -> COORD {
    let clamp = |count: u16| i16::try_from(count.max(1)).unwrap_or(i16::MAX);
    COORD {
        X: clamp(size.cols),
        Y: clamp(size.rows),
    }
}

/// Turns a COM status into an `io::Result`.
///
/// # Arguments
/// * `status` - The status.
///
/// # Errors
/// Returns the Windows error inside it, or the status itself.
fn checked(status: HRESULT) -> io::Result<()> {
    if status >= 0 {
        return Ok(());
    }
    let status = status.cast_unsigned();
    if status & 0xFFFF_0000 == FROM_WIN32 {
        return Err(io::Error::from_raw_os_error(
            (status & 0xFFFF).cast_signed(),
        ));
    }
    Err(io::Error::other(format!(
        "the console host failed with {status:#010x}"
    )))
}
