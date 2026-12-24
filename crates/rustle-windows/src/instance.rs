#![allow(unsafe_code)]

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_NO_DATA, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, PeekNamedPipe,
};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use crate::edition::TEST_COPY;
use crate::text::wide;

pub const RUNNING_MUTEX: &str = if TEST_COPY {
    r"Local\io.github.ikennmarcucci.Rustle.Test"
} else {
    r"Local\io.github.ikennmarcucci.Rustle"
};
pub const LOCK_FILE: &str = "rustle.lock";
const REQUEST: &[u8] = b"show";
const SHOWN: &[u8] = b"shown";
const BUFFER: u32 = 64;
const PATIENCE: Duration = Duration::from_secs(3);
const PAUSE: Duration = Duration::from_millis(50);
const SHORT_PAUSE: Duration = Duration::from_millis(5);
const FAREWELL: Duration = Duration::from_secs(1);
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
    listener: JoinHandle<()>,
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
/// `First` to keep while the app runs, `Activated` once the other copy says it was shown, else `Unreachable`.
///
/// # Errors
/// Returns the I/O error when the lock, the mutex or the pipe cannot be created.
pub fn claim(state: &Path, show: impl Fn() + Send + 'static) -> io::Result<Launch> {
    let deadline = Instant::now() + PATIENCE;
    let (lock, pipe) = loop {
        let lock = open_lock(state)?;
        let pipe = pipe_name(&state.canonicalize()?);
        if take(&lock)? && state.join(LOCK_FILE).exists() {
            break (lock, pipe);
        }
        if ask_to_show(&pipe, deadline) {
            return Ok(Launch::Activated);
        }
        if Instant::now() >= deadline {
            return Ok(Launch::Unreachable);
        }
        thread::sleep(PAUSE);
    };
    let mutex = unsafe { CreateMutexW(ptr::null(), 0, wide(RUNNING_MUTEX).as_ptr()) };
    let running = owned(mutex)?;
    let pipe_end = listen_soon(&pipe)?;
    let closing = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&closing);
    let listener = thread::Builder::new()
        .name("rustle-instance".to_string())
        .spawn(move || serve(pipe_end, &stop, &show))?;
    Ok(Launch::First(Instance {
        pipe,
        closing,
        listener,
        _running: running,
        _lock: lock,
    }))
}

/// Keeps every Rustle out of a state folder, as one that was running would.
///
/// # Arguments
/// * `state` - The state folder, created when missing.
///
/// # Returns
/// The lock to hold meanwhile, or `None` while a Rustle uses the folder.
///
/// # Errors
/// Returns the I/O error when the lock cannot be created.
pub fn keep_out(state: &Path) -> io::Result<Option<File>> {
    let lock = open_lock(state)?;
    Ok(take(&lock)?.then_some(lock))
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

impl Instance {
    /// Stops answering later copies, which then wait for this one to end and take its place.
    pub fn leave(&self) {
        self.closing.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + FAREWELL;
        while !self.listener.is_finished() && Instant::now() < deadline {
            let _ = OpenOptions::new().write(true).open(&self.pipe);
            thread::sleep(SHORT_PAUSE);
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.leave();
    }
}

/// Opens the lock file of a state folder.
///
/// # Arguments
/// * `state` - The folder, created when missing.
///
/// # Errors
/// Returns the I/O error.
fn open_lock(state: &Path) -> io::Result<File> {
    fs::create_dir_all(state)?;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(state.join(LOCK_FILE))
}

/// Takes a lock when it is free.
///
/// # Arguments
/// * `lock` - The lock file.
///
/// # Returns
/// False while another process holds it.
///
/// # Errors
/// Returns the I/O error.
fn take(lock: &File) -> io::Result<bool> {
    match lock.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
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
pub fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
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
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            BUFFER,
            BUFFER,
            0,
            ptr::null(),
        )
    })
}

/// Creates the pipe, again for a while when a Rustle that has just ended still holds its name.
///
/// # Arguments
/// * `name` - The pipe's name.
///
/// # Returns
/// Its only instance.
///
/// # Errors
/// Returns the last Windows error.
fn listen_soon(name: &str) -> io::Result<OwnedHandle> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        match listen(name) {
            Err(_) if Instant::now() < deadline => thread::sleep(PAUSE),
            result => return result,
        }
    }
}

/// Reports each later copy and answers it, until the instance leaves.
///
/// # Arguments
/// * `pipe_end` - The pipe.
/// * `closing` - Set when the instance leaves.
/// * `show` - Called for each copy that asks.
fn serve(pipe_end: OwnedHandle, closing: &AtomicBool, show: &dyn Fn()) {
    let mut pipe = File::from(pipe_end);
    while !closing.load(Ordering::SeqCst) {
        let handle = pipe.as_raw_handle();
        let connected = unsafe { ConnectNamedPipe(handle, ptr::null_mut()) } != 0
            || matches!(
                io::Error::last_os_error()
                    .raw_os_error()
                    .map(i32::cast_unsigned),
                Some(ERROR_PIPE_CONNECTED | ERROR_NO_DATA)
            );
        let mut request = [0u8; REQUEST.len()];
        if connected && pipe.read_exact(&mut request).is_ok() && request == REQUEST {
            show();
            if !closing.load(Ordering::SeqCst) && pipe.write_all(SHOWN).is_ok() {
                let _ = pipe.sync_all();
            }
        }
        if !connected {
            thread::sleep(PAUSE);
        }
        unsafe { DisconnectNamedPipe(handle) };
    }
}

/// Asks the running copy to come forward and waits until it says that it did.
///
/// # Arguments
/// * `name` - The pipe's name.
/// * `deadline` - When to stop waiting for the answer.
///
/// # Returns
/// False when it cannot be asked or does not answer, as when it is closing or runs as administrator.
fn ask_to_show(name: &str, deadline: Instant) -> bool {
    let Ok(mut pipe) = OpenOptions::new().read(true).write(true).open(name) else {
        return false;
    };
    let mut process = 0;
    unsafe {
        if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut process) != 0 {
            AllowSetForegroundWindow(process);
        }
    }
    pipe.write_all(REQUEST).is_ok() && answers(&pipe, deadline)
}

/// Waits for the other end of a pipe to write something.
///
/// # Arguments
/// * `pipe` - This end.
/// * `deadline` - When to stop waiting.
///
/// # Returns
/// False when the other end closed the pipe or stayed silent.
fn answers(pipe: &File, deadline: Instant) -> bool {
    let mut waiting = 0;
    loop {
        let open = unsafe {
            PeekNamedPipe(
                pipe.as_raw_handle(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut waiting,
                ptr::null_mut(),
            )
        };
        if open == 0 || waiting > 0 || Instant::now() >= deadline {
            return open != 0 && waiting > 0;
        }
        thread::sleep(SHORT_PAUSE);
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
            shown.try_recv().unwrap();
        }
        let spelled = PathBuf::from(scratch.0.to_string_lossy().to_uppercase());
        assert!(matches!(claim(&spelled, || {}).unwrap(), Launch::Activated));
        shown.try_recv().unwrap();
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
        assert!(matches!(claim(&one.0, || {}).unwrap(), Launch::First(_)));
    }

    #[test]
    fn a_copy_started_while_the_first_one_leaves_takes_its_place() {
        let scratch = Scratch::new("leaving");
        let Launch::First(first) = claim(&scratch.0, || panic!("it is leaving")).unwrap() else {
            panic!("the folder was in use");
        };
        first.leave();
        let state = scratch.0.clone();
        let later = thread::spawn(move || claim(&state, || {}).unwrap());
        thread::sleep(PAUSE * 6);
        assert!(!later.is_finished());
        drop(first);
        assert!(matches!(later.join().unwrap(), Launch::First(_)));
    }

    #[test]
    fn a_pipe_that_closes_after_the_lock_is_waited_for() {
        let scratch = Scratch::new("late");
        fs::create_dir_all(&scratch.0).unwrap();
        let late = listen(&pipe_name(&scratch.0.canonicalize().unwrap())).unwrap();
        let closes = thread::spawn(move || {
            thread::sleep(PAUSE * 6);
            drop(late);
        });
        assert!(matches!(
            claim(&scratch.0, || {}).unwrap(),
            Launch::First(_)
        ));
        closes.join().unwrap();
    }

    #[test]
    fn nobody_starts_in_a_folder_that_is_kept() {
        let scratch = Scratch::new("kept");
        let lock = keep_out(&scratch.0).unwrap().unwrap();
        assert!(is_running(&scratch.0));
        assert!(keep_out(&scratch.0).unwrap().is_none());
        let state = scratch.0.clone();
        let later = thread::spawn(move || claim(&state, || {}).unwrap());
        thread::sleep(PAUSE * 6);
        assert!(!later.is_finished());
        fs::remove_file(scratch.0.join(LOCK_FILE)).unwrap();
        drop(lock);
        let launch = later.join().unwrap();
        assert!(matches!(launch, Launch::First(_)));
        assert!(is_running(&scratch.0));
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
