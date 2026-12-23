#![allow(unsafe_code)]

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_NO_DATA, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use crate::text::wide;

pub const RUNNING_MUTEX: &str = r"Local\io.github.ikennmarcucci.Rustle";
const LOCK_FILE: &str = "rustle.lock";
const REQUEST: &[u8] = b"show";
const BUFFER: u32 = 64;
const PATIENCE: Duration = Duration::from_secs(3);
const PAUSE: Duration = Duration::from_millis(50);
const HASH_START: u64 = 0xcbf2_9ce4_8422_2325;
const HASH_STEP: u64 = 0x0000_0100_0000_01b3;

pub enum Launch {
    First(Instance),
    Activated,
    Unreachable,
}

pub struct Instance {
    pipe: String,
    closing: Arc<AtomicBool>,
    _running: OwnedHandle,
    _lock: File,
}

/// Makes this process the only Rustle using a state folder, or asks the one that already is to come forward.
///
/// # Arguments
/// * `state` - The state folder, created when missing.
/// * `show` - Called on a thread of its own each time a later copy starts.
///
/// # Returns
/// `First` to keep while the app runs, `Activated` when the other copy was told, else `Unreachable`.
///
/// # Errors
/// Returns the I/O error when the lock, the mutex or the pipe cannot be created.
pub fn claim(state: &Path, show: impl Fn() + Send + 'static) -> io::Result<Launch> {
    fs::create_dir_all(state)?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(state.join(LOCK_FILE))?;
    let pipe = pipe_name(&state.canonicalize()?);
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Ok(if ask_to_show(&pipe) {
                Launch::Activated
            } else {
                Launch::Unreachable
            });
        }
        Err(TryLockError::Error(error)) => return Err(error),
    }
    let mutex = unsafe { CreateMutexW(ptr::null(), 0, wide(RUNNING_MUTEX).as_ptr()) };
    let running = owned(mutex)?;
    let listener = listen(&pipe)?;
    let closing = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&closing);
    thread::Builder::new()
        .name("rustle-instance".to_string())
        .spawn(move || serve(listener, &stop, &show))?;
    Ok(Launch::First(Instance {
        pipe,
        closing,
        _running: running,
        _lock: lock,
    }))
}

/// Tells whether a Rustle is using a state folder, without telling it anything.
///
/// # Arguments
/// * `state` - The state folder.
///
/// # Returns
/// True while its lock is held.
pub fn is_running(state: &Path) -> bool {
    File::open(state.join(LOCK_FILE))
        .is_ok_and(|lock| matches!(lock.try_lock(), Err(TryLockError::WouldBlock)))
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::SeqCst);
        let _ = OpenOptions::new().write(true).open(&self.pipe);
    }
}

/// Names the pipe of a state folder.
///
/// # Arguments
/// * `state` - The folder's full path.
///
/// # Returns
/// A name that is the same for every spelling of the folder's letters.
fn pipe_name(state: &Path) -> String {
    let hash = state
        .to_string_lossy()
        .to_lowercase()
        .bytes()
        .fold(HASH_START, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(HASH_STEP)
        });
    format!(r"\\.\pipe\rustle-show-{hash:016x}")
}

/// Takes ownership of a handle a Windows call returned.
///
/// # Arguments
/// * `handle` - The handle, null or invalid when the call failed.
///
/// # Returns
/// The handle, closed on drop.
///
/// # Errors
/// Returns the last Windows error for a failed call.
fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// Creates the pipe later copies write to.
///
/// # Arguments
/// * `name` - The pipe's name.
///
/// # Returns
/// Its only instance.
///
/// # Errors
/// Returns the Windows error, also when another program already has the name.
fn listen(name: &str) -> io::Result<OwnedHandle> {
    owned(unsafe {
        CreateNamedPipeW(
            wide(name).as_ptr(),
            PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            BUFFER,
            BUFFER,
            0,
            ptr::null(),
        )
    })
}

/// Waits for later copies and reports each one, until the instance is dropped.
///
/// # Arguments
/// * `listener` - The pipe.
/// * `closing` - Set when the instance is dropped.
/// * `show` - Called for each copy that asks.
fn serve(listener: OwnedHandle, closing: &AtomicBool, show: &dyn Fn()) {
    let mut pipe = File::from(listener);
    loop {
        let handle = pipe.as_raw_handle();
        let connected = unsafe { ConnectNamedPipe(handle, ptr::null_mut()) } != 0
            || matches!(
                io::Error::last_os_error()
                    .raw_os_error()
                    .map(i32::cast_unsigned),
                Some(ERROR_PIPE_CONNECTED | ERROR_NO_DATA)
            );
        if closing.load(Ordering::SeqCst) {
            return;
        }
        let mut request = [0u8; REQUEST.len()];
        if connected && pipe.read_exact(&mut request).is_ok() && request == REQUEST {
            show();
        }
        if !connected {
            thread::sleep(PAUSE);
        }
        unsafe { DisconnectNamedPipe(handle) };
    }
}

/// Asks the running copy to come forward, waiting while it starts or answers another copy.
///
/// # Arguments
/// * `name` - The pipe's name.
///
/// # Returns
/// True when it was told; false when it cannot be reached, as when it runs as administrator.
fn ask_to_show(name: &str) -> bool {
    let deadline = Instant::now() + PATIENCE;
    loop {
        match OpenOptions::new().write(true).open(name) {
            Ok(mut pipe) => {
                let mut process = 0;
                unsafe {
                    if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut process) != 0 {
                        AllowSetForegroundWindow(process);
                    }
                }
                return pipe.write_all(REQUEST).is_ok();
            }
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return false,
            Err(_) if Instant::now() < deadline => thread::sleep(PAUSE),
            Err(_) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::mpsc;

    use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};

    const WAIT: Duration = Duration::from_secs(5);

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("rustle-instance-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            Self(root)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn running() -> bool {
        let name = wide(RUNNING_MUTEX);
        owned(unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) }).is_ok()
    }

    #[test]
    fn a_second_copy_brings_the_first_one_forward() {
        let scratch = Scratch::new("second");
        let (sender, shown) = mpsc::channel();
        let first = claim(&scratch.0, move || sender.send(()).unwrap()).unwrap();
        assert!(matches!(first, Launch::First(_)));
        assert!(running() && is_running(&scratch.0));
        for _ in 0..50 {
            let again = claim(&scratch.0, || panic!("the second copy is not the first")).unwrap();
            assert!(matches!(again, Launch::Activated));
            shown.recv_timeout(WAIT).unwrap();
        }
        let spelled = PathBuf::from(scratch.0.to_string_lossy().to_uppercase());
        assert!(matches!(claim(&spelled, || {}).unwrap(), Launch::Activated));
        shown.recv_timeout(WAIT).unwrap();
    }

    #[test]
    fn another_folder_is_another_instance_and_a_closed_one_frees_its_place() {
        let (one, two) = (Scratch::new("one"), Scratch::new("two"));
        let first = claim(&one.0, || {}).unwrap();
        assert!(matches!(first, Launch::First(_)));
        assert!(matches!(claim(&two.0, || {}).unwrap(), Launch::First(_)));
        assert!(!is_running(&two.0));
        drop(first);
        assert!(!is_running(&one.0));
        let deadline = Instant::now() + WAIT;
        loop {
            match claim(&one.0, || {}) {
                Ok(Launch::First(_)) => break,
                _ => assert!(Instant::now() < deadline),
            }
            thread::sleep(PAUSE);
        }
    }

    #[test]
    fn a_copy_that_cannot_be_reached_is_told_apart() {
        let scratch = Scratch::new("deaf");
        fs::create_dir_all(&scratch.0).unwrap();
        let lock = File::create(scratch.0.join(LOCK_FILE)).unwrap();
        lock.try_lock().unwrap();
        let started = Instant::now();
        let launch = claim(&scratch.0, || {}).unwrap();
        assert!(matches!(launch, Launch::Unreachable));
        assert!(started.elapsed() < PATIENCE + WAIT);
    }
}
