#![allow(unsafe_code)]

use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::io::{Error, Read, Result, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{FILETIME, HANDLE, HMODULE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{COORD, HPCON};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetProcessId, GetProcessTimes,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject,
};
use windows_sys::core::HRESULT;

const PIPE_BYTES: u32 = 128 * 1024;
const PER_CODEPOINT_WIDTH: u32 = 0x10;
const CLOSE_WAIT_MS: u32 = 5_000;

type Create = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT;
type Resize = unsafe extern "system" fn(HPCON, COORD) -> HRESULT;
type Release = unsafe extern "system" fn(HPCON) -> HRESULT;
type Close = unsafe extern "system" fn(HPCON);
type HostProcess = unsafe extern "system" fn(HPCON, u32, *mut HANDLE) -> HRESULT;

#[derive(Clone, Copy)]
struct Library {
    create: Create,
    resize: Resize,
    close: Close,
    release: Option<Release>,
    host: Option<HostProcess>,
}

pub struct Spec<'a> {
    pub command_line: &'a str,
    pub folder: &'a Path,
    pub env: &'a [(String, String)],
    pub size: (u16, u16),
    pub job: bool,
}

pub struct Pty {
    library: Library,
    console: HPCON,
    process: OwnedHandle,
    job: Option<OwnedHandle>,
    input: File,
    pub pid: u32,
    pub output: Receiver<(Instant, Vec<u8>)>,
}

impl Library {
    /// Loads the console library from a folder, or the one inside Windows.
    ///
    /// # Arguments
    /// * `folder` - Where `conpty.dll` is, or `None` for the inbox host.
    ///
    /// # Returns
    /// Its functions.
    ///
    /// # Errors
    /// Returns the system error when the library or a function is missing.
    fn open(folder: Option<&Path>) -> Result<Self> {
        let module = match folder {
            Some(folder) => {
                let path = wide(folder.join("conpty.dll").as_os_str());
                let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
                unsafe { LoadLibraryExW(path.as_ptr(), std::ptr::null_mut(), flags) }
            }
            None => unsafe { GetModuleHandleW(wide(OsStr::new("kernel32.dll")).as_ptr()) },
        };
        if module.is_null() {
            return Err(Error::last_os_error());
        }
        let prefix = if folder.is_some() { "Conpty" } else { "" };
        let find = |name: &str| symbol(module, &format!("{prefix}{name}"));
        let missing = || Error::other("a console function is missing");
        let create = find("CreatePseudoConsole").ok_or_else(missing)?;
        let resize = find("ResizePseudoConsole").ok_or_else(missing)?;
        let close = find("ClosePseudoConsole").ok_or_else(missing)?;
        unsafe {
            Ok(Self {
                create: std::mem::transmute::<*const c_void, Create>(create),
                resize: std::mem::transmute::<*const c_void, Resize>(resize),
                close: std::mem::transmute::<*const c_void, Close>(close),
                release: find("ReleasePseudoConsole")
                    .map(|found| std::mem::transmute::<*const c_void, Release>(found)),
                host: find("DuplicateHostProcessHandle")
                    .map(|found| std::mem::transmute::<*const c_void, HostProcess>(found)),
            })
        }
    }
}

impl Pty {
    /// Starts a program inside a new pseudoconsole.
    ///
    /// # Arguments
    /// * `folder` - The bundled host's folder, or `None` for the inbox host.
    /// * `spec` - What to start.
    ///
    /// # Returns
    /// The running program, with a thread reading its output.
    ///
    /// # Errors
    /// Returns the system error from the first call that fails.
    pub fn start(folder: Option<&Path>, spec: &Spec<'_>) -> Result<Self> {
        let library = Library::open(folder)?;
        let (host_input, input) = pipe()?;
        let (output, host_output) = pipe()?;
        let mut console: HPCON = 0;
        let flags = if folder.is_some() {
            PER_CODEPOINT_WIDTH
        } else {
            0
        };
        let code = unsafe {
            (library.create)(
                coord(spec.size),
                host_input.as_raw_handle(),
                host_output.as_raw_handle(),
                flags,
                &mut console,
            )
        };
        if code < 0 {
            return Err(Error::from_raw_os_error(code));
        }
        drop((host_input, host_output));
        let job = if spec.job { Some(new_job()?) } else { None };
        let started = start_process(console, job.as_ref(), spec);
        let (process, pid) = match started {
            Ok(started) => started,
            Err(error) => {
                unsafe { (library.close)(console) };
                return Err(error);
            }
        };
        if let Some(release) = library.release {
            unsafe { release(console) };
        }
        let (sender, receiver) = mpsc::channel();
        let mut output = File::from(output);
        std::thread::spawn(move || {
            let mut buffer = vec![0; 64 * 1024];
            while let Ok(read @ 1..) = output.read(&mut buffer) {
                if sender
                    .send((Instant::now(), buffer[..read].to_vec()))
                    .is_err()
                {
                    break;
                }
            }
        });
        Ok(Self {
            library,
            console,
            process,
            job,
            input: File::from(input),
            pid,
            output: receiver,
        })
    }

    /// Sends bytes as typed input.
    ///
    /// # Arguments
    /// * `bytes` - The input.
    ///
    /// # Errors
    /// Returns the pipe's error.
    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.input.write_all(bytes)
    }

    /// Changes the size of the host's screen.
    ///
    /// # Arguments
    /// * `size` - Columns and rows.
    ///
    /// # Returns
    /// False when the host refused.
    pub fn resize(&self, size: (u16, u16)) -> bool {
        unsafe { (self.library.resize)(self.console, coord(size)) >= 0 }
    }

    /// Finds the console host that serves this program.
    ///
    /// # Returns
    /// Its image path and private bytes, or `None` for a library that does not export the question.
    ///
    /// # Errors
    /// Returns the system error when the library has the question and it fails.
    pub fn host(&self) -> Result<Option<(PathBuf, u64)>> {
        let Some(ask) = self.library.host else {
            return Ok(None);
        };
        let mut handle: HANDLE = std::ptr::null_mut();
        let code = unsafe { ask(self.console, PROCESS_QUERY_LIMITED_INFORMATION, &mut handle) };
        if code < 0 {
            return Err(Error::from_raw_os_error(code));
        }
        let process = unsafe { OwnedHandle::from_raw_handle(handle) };
        Ok(Some((image(&process)?, private_bytes(&process))))
    }

    /// Finds the process id of the console host that serves this program.
    ///
    /// # Returns
    /// The id, or `None` when the library or Windows does not tell.
    pub fn host_id(&self) -> Option<u32> {
        let mut handle: HANDLE = std::ptr::null_mut();
        let code = unsafe {
            (self.library.host?)(self.console, PROCESS_QUERY_LIMITED_INFORMATION, &mut handle)
        };
        if code < 0 {
            return None;
        }
        let process = unsafe { OwnedHandle::from_raw_handle(handle) };
        Some(unsafe { GetProcessId(process.as_raw_handle()) }).filter(|id| *id != 0)
    }

    /// Tells whether the program belongs to the job object it was started in.
    ///
    /// # Returns
    /// False without a job object.
    pub fn in_job(&self) -> bool {
        let mut inside = 0;
        self.job.as_ref().is_some_and(|job| {
            let asked = unsafe {
                IsProcessInJob(
                    self.process.as_raw_handle(),
                    job.as_raw_handle(),
                    &mut inside,
                )
            };
            asked != 0 && inside != 0
        })
    }
}

impl Drop for Pty {
    /// Closes the console, then ends the program if it is still there after the grace period.
    fn drop(&mut self) {
        unsafe {
            (self.library.close)(self.console);
            let handle = self.process.as_raw_handle();
            if WaitForSingleObject(handle, CLOSE_WAIT_MS) != WAIT_OBJECT_0 {
                TerminateProcess(handle, 1);
            }
        }
    }
}

/// Starts the program attached to the console, inside a job object when there is one.
///
/// # Arguments
/// * `console` - The pseudoconsole.
/// * `job` - The job object.
/// * `spec` - What to start.
///
/// # Returns
/// The process and its id.
///
/// # Errors
/// Returns the system error.
fn start_process(
    console: HPCON,
    job: Option<&OwnedHandle>,
    spec: &Spec<'_>,
) -> Result<(OwnedHandle, u32)> {
    let mut bytes = 0;
    let count = if job.is_some() { 2 } else { 1 };
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), count, 0, &mut bytes) };
    let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    let list: LPPROC_THREAD_ATTRIBUTE_LIST = storage.as_mut_ptr().cast();
    check(unsafe { InitializeProcThreadAttributeList(list, count, 0, &mut bytes) })?;
    let jobs = [job.map_or(std::ptr::null_mut(), AsRawHandle::as_raw_handle)];
    let mut result = add_attribute(
        list,
        PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
        console as *const c_void,
        size_of::<HPCON>(),
    );
    if result.is_ok() && job.is_some() {
        result = add_attribute(
            list,
            PROC_THREAD_ATTRIBUTE_JOB_LIST,
            jobs.as_ptr().cast(),
            size_of::<HANDLE>(),
        );
    }
    let started = result.and_then(|()| create(list, spec));
    unsafe { DeleteProcThreadAttributeList(list) };
    started
}

/// Adds one attribute to a process attribute list.
///
/// # Arguments
/// * `list` - The list.
/// * `attribute` - Its number.
/// * `value` - The value or a pointer to it, as the attribute asks.
/// * `bytes` - The value's size.
///
/// # Errors
/// Returns the system error.
fn add_attribute(
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
    attribute: u32,
    value: *const c_void,
    bytes: usize,
) -> Result<()> {
    check(unsafe {
        UpdateProcThreadAttribute(
            list,
            0,
            attribute as usize,
            value,
            bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    })
}

/// Calls `CreateProcessW` with a prepared attribute list.
///
/// # Arguments
/// * `list` - The attributes.
/// * `spec` - What to start.
///
/// # Returns
/// The process and its id.
///
/// # Errors
/// Returns the system error.
fn create(list: LPPROC_THREAD_ATTRIBUTE_LIST, spec: &Spec<'_>) -> Result<(OwnedHandle, u32)> {
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = u32::try_from(size_of::<STARTUPINFOEXW>()).unwrap_or(0);
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.lpAttributeList = list;
    let mut command_line = wide(OsStr::new(spec.command_line));
    let folder = wide(spec.folder.as_os_str());
    let environment = environment_block(spec.env);
    let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    check(unsafe {
        CreateProcessW(
            std::ptr::null(),
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            environment.as_ptr().cast(),
            folder.as_ptr(),
            (&raw const startup).cast(),
            &mut process,
        )
    })?;
    drop(unsafe { OwnedHandle::from_raw_handle(process.hThread) });
    let handle = unsafe { OwnedHandle::from_raw_handle(process.hProcess) };
    Ok((handle, process.dwProcessId))
}

/// Builds an environment from this process's own plus changes; an empty value removes a name.
///
/// # Arguments
/// * `changes` - Names and values.
///
/// # Returns
/// The block `CreateProcessW` reads.
fn environment_block(changes: &[(String, String)]) -> Vec<u16> {
    let changed = |name: &OsStr| {
        changes
            .iter()
            .any(|(key, _)| name.eq_ignore_ascii_case(OsStr::new(key)))
    };
    let mut block = Vec::new();
    let mut push = |name: &OsStr, value: &OsStr| {
        block.extend(name.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    };
    for (name, value) in std::env::vars_os().filter(|(name, _)| !changed(name)) {
        push(&name, &value);
    }
    for (name, value) in changes.iter().filter(|(_, value)| !value.is_empty()) {
        push(OsStr::new(name), OsStr::new(value));
    }
    block.push(0);
    block
}

/// Creates a pipe.
///
/// # Returns
/// The reading and the writing end.
///
/// # Errors
/// Returns the system error.
fn pipe() -> Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write) = (std::ptr::null_mut(), std::ptr::null_mut());
    check(unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), PIPE_BYTES) })?;
    unsafe {
        Ok((
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        ))
    }
}

/// Creates an unnamed job object with no limits.
///
/// # Returns
/// Its handle.
///
/// # Errors
/// Returns the system error.
fn new_job() -> Result<OwnedHandle> {
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        return Err(Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(job) })
}

/// Makes Windows end everything this process starts from now on together with it.
///
/// # Errors
/// Returns the system error.
pub fn take_children_along() -> Result<()> {
    let job = new_job()?;
    let mut limits = unsafe { std::mem::zeroed::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    check(unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    })?;
    check(unsafe { AssignProcessToJobObject(job.as_raw_handle(), GetCurrentProcess()) })?;
    let _ = job.into_raw_handle();
    Ok(())
}

/// Ends another process at once, as Task Manager does.
///
/// # Arguments
/// * `pid` - The process.
///
/// # Returns
/// False when it could not be ended.
pub fn kill(pid: u32) -> bool {
    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    unsafe { TerminateProcess(process.as_raw_handle(), 1) != 0 }
}

/// Reads how much processor time a process has used.
///
/// # Arguments
/// * `pid` - The process.
///
/// # Returns
/// The time, or `None` when it cannot be read.
pub fn processor_time(pid: u32) -> Option<Duration> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut times: [FILETIME; 4] = unsafe { std::mem::zeroed() };
    let [created, ended, kernel, user] = &mut times;
    let read = unsafe { GetProcessTimes(process.as_raw_handle(), created, ended, kernel, user) };
    let ticks =
        |time: &FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    (read != 0).then(|| Duration::from_nanos((ticks(&times[2]) + ticks(&times[3])) * 100))
}

/// Reads the path of a process's program.
///
/// # Arguments
/// * `process` - The process.
///
/// # Returns
/// The path.
///
/// # Errors
/// Returns the system error.
fn image(process: &OwnedHandle) -> Result<PathBuf> {
    let mut text = vec![0u16; 1024];
    let mut length = 1024;
    check(unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, text.as_mut_ptr(), &mut length)
    })?;
    text.truncate(usize::try_from(length).unwrap_or(0));
    Ok(PathBuf::from(String::from_utf16_lossy(&text)))
}

/// Reads the private working set of a process, the number Task Manager shows.
///
/// # Arguments
/// * `process` - The process.
///
/// # Returns
/// Bytes, 0 when Windows does not tell.
fn private_bytes(process: &OwnedHandle) -> u64 {
    let mut counters: PROCESS_MEMORY_COUNTERS_EX2 = unsafe { std::mem::zeroed() };
    let bytes = u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX2>()).unwrap_or(0);
    let pointer: *mut PROCESS_MEMORY_COUNTERS = (&raw mut counters).cast();
    unsafe { GetProcessMemoryInfo(process.as_raw_handle(), pointer, bytes) };
    u64::try_from(counters.PrivateWorkingSetSize).unwrap_or(0)
}

/// Finds a function in a loaded library.
///
/// # Arguments
/// * `module` - The library.
/// * `name` - The exported name.
///
/// # Returns
/// Its address, or `None`.
fn symbol(module: HMODULE, name: &str) -> Option<*const c_void> {
    let name = format!("{name}\0");
    unsafe { GetProcAddress(module, name.as_ptr()) }.map(|found| found as *const c_void)
}

/// Turns a failed call into an error.
///
/// # Arguments
/// * `result` - What the call returned, zero on failure.
///
/// # Errors
/// Returns the last system error.
fn check(result: i32) -> Result<()> {
    if result == 0 {
        Err(Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Converts columns and rows for the console functions.
///
/// # Arguments
/// * `size` - Columns and rows.
///
/// # Returns
/// The size.
fn coord(size: (u16, u16)) -> COORD {
    COORD {
        X: i16::try_from(size.0).unwrap_or(i16::MAX),
        Y: i16::try_from(size.1).unwrap_or(i16::MAX),
    }
}

/// Converts text to UTF-16 with a final zero.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// The code units.
pub fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}
