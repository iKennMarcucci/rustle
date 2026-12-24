#![allow(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustle_core::opening::Opening;
use windows_sys::Win32::Foundation::{
    ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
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
const SHOW: [u8; 4] = *b"show";
const OPEN: [u8; 4] = *b"open";
const VERSION: u8 = 1;
const FOLDER: u8 = 1;
const UNUSABLE: u8 = 2;
const TAKEN: [u8; 5] = *b"shown";
const LATER: [u8; 5] = *b"later";
const BUFFER: u32 = 1024;
const PATIENCE: Duration = Duration::from_secs(3);
const LONGEST: Duration = Duration::from_secs(20);
const READING: Duration = Duration::from_secs(5);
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

enum Reply {
    Taken,
    Later,
    Unknown(u32),
    Absent,
}

pub struct Instance {
    pipe: String,
    closing: Arc<AtomicBool>,
    listener: JoinHandle<()>,
    _running: OwnedHandle,
    _lock: File,
}

/// Makes this process the only Rustle using a state folder, or hands what it should open to the one that already is.
///
/// # Arguments
/// * `state` - The state folder, created when missing.
/// * `opening` - What this copy was started to open.
/// * `later` - Called on a thread of its own with what each later copy should open; it sends an answer once that is done, and dropping the sender makes the copy ask again or take this one's place.
///
/// # Returns
/// `First` to keep while the app runs, `Activated` once the other copy says that it did it, else `Unreachable`.
///
/// # Errors
/// Returns the I/O error when the lock, the mutex or the pipe cannot be created.
pub fn claim(
    state: &Path,
    opening: &Opening,
    later: impl Fn(Opening, Sender<()>) + Send + 'static,
) -> io::Result<Launch> {
    let request = encode(opening);
    let limit = Instant::now() + LONGEST;
    let mut deadline = Instant::now() + PATIENCE;
    let mut older = None;
    let (lock, pipe) = loop {
        let lock = open_lock(state)?;
        let pipe = pipe_name(&state.canonicalize()?);
        if take(&lock)? && state.join(LOCK_FILE).exists() {
            break (lock, pipe);
        }
        match ask(&pipe, &request, older, limit) {
            Reply::Taken => return Ok(Launch::Activated),
            Reply::Later => deadline = Instant::now() + PATIENCE,
            Reply::Unknown(process) if older != Some(process) => {
                older = Some(process);
                deadline = Instant::now() + PATIENCE;
            }
            Reply::Unknown(_) | Reply::Absent => {}
        }
        if Instant::now() >= deadline.min(limit) {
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
        .spawn(move || serve(pipe_end, &stop, &later))?;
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

/// Reports what each later copy should open and answers it, until the instance leaves.
///
/// # Arguments
/// * `pipe_end` - The pipe.
/// * `closing` - Set when the instance leaves.
/// * `later` - Called for each copy that asks.
fn serve(pipe_end: OwnedHandle, closing: &AtomicBool, later: &dyn Fn(Opening, Sender<()>)) {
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
        if connected && let Some(opening) = read_request(&pipe, Instant::now() + READING) {
            let refusal = (opening != Opening::Nothing).then_some(LATER);
            let answer = if is_taken(opening, later, closing) {
                Some(TAKEN)
            } else {
                refusal
            };
            if answer.is_some_and(|answer| pipe.write_all(&answer).is_ok()) {
                receive(&pipe, 1, Instant::now() + READING);
            }
        }
        if !connected {
            thread::sleep(PAUSE);
        }
        unsafe { DisconnectNamedPipe(handle) };
    }
}

/// Hands over what a later copy should open and waits until that is done.
///
/// # Arguments
/// * `opening` - What to open.
/// * `later` - Takes it.
/// * `closing` - Set when the instance leaves.
///
/// # Returns
/// False when it was turned down or the instance leaves first.
fn is_taken(opening: Opening, later: &dyn Fn(Opening, Sender<()>), closing: &AtomicBool) -> bool {
    let (answer, answered) = mpsc::channel();
    later(opening, answer);
    loop {
        match answered.recv_timeout(PAUSE) {
            Ok(()) => return true,
            Err(RecvTimeoutError::Timeout) if !closing.load(Ordering::SeqCst) => {}
            Err(_) => return false,
        }
    }
}

/// Writes what a copy should open as the message for the one that runs.
///
/// # Arguments
/// * `opening` - What to open.
///
/// # Returns
/// `show`, or `open`, the version, the kind, the length and the text in the units Windows names files with.
fn encode(opening: &Opening) -> Vec<u8> {
    let (kind, text) = match opening {
        Opening::Nothing => return SHOW.to_vec(),
        Opening::Folder(folder) => (FOLDER, folder.as_os_str()),
        Opening::Unusable(text) => (UNUSABLE, OsStr::new(text)),
    };
    let mut length = 0u16;
    let text: Vec<u8> = text
        .encode_wide()
        .take(u16::MAX.into())
        .inspect(|_| length += 1)
        .flat_map(u16::to_le_bytes)
        .collect();
    let [low, high] = length.to_le_bytes();
    [&OPEN[..], &[VERSION, kind, low, high], &text].concat()
}

/// Reads the message of a later copy.
///
/// # Arguments
/// * `pipe` - This end of the pipe.
/// * `deadline` - When to stop waiting for the rest of it.
///
/// # Returns
/// What to open, or `None` for a message of another version, garbage or silence.
fn read_request(pipe: &File, deadline: Instant) -> Option<Opening> {
    let verb = receive(pipe, SHOW.len(), deadline)?;
    if verb == SHOW {
        return Some(Opening::Nothing);
    }
    if verb != OPEN {
        return None;
    }
    let [VERSION, kind, low, high] = receive(pipe, 4, deadline)?[..] else {
        return None;
    };
    let length = usize::from(u16::from_le_bytes([low, high]));
    let units: Vec<u16> = receive(pipe, length * size_of::<u16>(), deadline)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .collect();
    let text = OsString::from_wide(&units);
    match kind {
        FOLDER => Some(PathBuf::from(text))
            .filter(|folder| folder.is_absolute())
            .map(Opening::Folder),
        UNUSABLE => Some(Opening::Unusable(text.to_string_lossy().into_owned())),
        _ => None,
    }
}

/// Hands what this copy should open to the running one and waits until it says that it did it.
///
/// # Arguments
/// * `name` - The pipe's name.
/// * `request` - What to open, encoded.
/// * `older` - A running copy that did not know the message, which is only asked to come forward.
/// * `deadline` - When to stop waiting for the answer.
///
/// # Returns
/// What the running copy said; `Absent` also when it runs as administrator.
fn ask(name: &str, request: &[u8], older: Option<u32>, deadline: Instant) -> Reply {
    let mut pipe = match OpenOptions::new().read(true).write(true).open(name) {
        Ok(pipe) => pipe,
        Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY.cast_signed()) => {
            return Reply::Later;
        }
        Err(_) => return Reply::Absent,
    };
    let mut process = 0;
    unsafe {
        if GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut process) != 0 {
            AllowSetForegroundWindow(process);
        }
    }
    let request = if older == Some(process) {
        &SHOW
    } else {
        request
    };
    let sent = pipe.write_all(request);
    let answer = sent
        .ok()
        .and_then(|()| receive(&pipe, TAKEN.len(), deadline));
    match answer {
        Some(answer) if answer == TAKEN => Reply::Taken,
        Some(_) => Reply::Later,
        None => Reply::Unknown(process),
    }
}

/// Reads bytes from a pipe as they come.
///
/// # Arguments
/// * `pipe` - This end.
/// * `count` - How many.
/// * `deadline` - When to stop waiting.
///
/// # Returns
/// The bytes, or `None` when the other end closed the pipe or stayed silent.
fn receive(mut pipe: &File, count: usize, deadline: Instant) -> Option<Vec<u8>> {
    let mut received = vec![0; count];
    let mut filled = 0;
    while filled < count {
        let mut waiting = 0;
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
        if open == 0 || (waiting == 0 && Instant::now() >= deadline) {
            return None;
        }
        if waiting == 0 {
            thread::sleep(SHORT_PAUSE);
            continue;
        }
        let ready = count.min(filled + usize::try_from(waiting).ok()?);
        pipe.read_exact(&mut received[filled..ready]).ok()?;
        filled = ready;
    }
    Some(received)
}

#[cfg(test)]
mod tests {
    use super::*;

    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, GetKernelObjectSecurity};
    use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};

    use crate::identity::own_user;
    use crate::text::from_wide;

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

    fn start(state: &Path, later: impl Fn(Opening, Sender<()>) + Send + 'static) -> Launch {
        claim(state, &Opening::Nothing, later).unwrap()
    }

    fn folder(path: &str) -> Opening {
        Opening::Folder(PathBuf::from(path))
    }

    fn connect(state: &Path) -> File {
        let name = pipe_name(&state.canonicalize().unwrap());
        let deadline = Instant::now() + WAIT;
        loop {
            match OpenOptions::new().read(true).write(true).open(&name) {
                Ok(pipe) => return pipe,
                Err(error) if Instant::now() >= deadline => panic!("{error}"),
                Err(_) => thread::sleep(SHORT_PAUSE),
            }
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
        let first = claim(&scratch.0, &Opening::Nothing, move |opening, answer| {
            assert_eq!(opening, Opening::Nothing);
            sender.send(()).unwrap();
            answer.send(()).unwrap();
        })
        .unwrap();
        assert!(matches!(first, Launch::First(_)));
        assert!(running() && is_running(&scratch.0));
        for _ in 0..50 {
            let again = start(&scratch.0, |_, _| {
                panic!("the second copy is not the first")
            });
            assert!(matches!(again, Launch::Activated));
            shown.try_recv().unwrap();
        }
        let spelled = PathBuf::from(scratch.0.to_string_lossy().to_uppercase());
        assert!(matches!(start(&spelled, |_, _| {}), Launch::Activated));
        shown.try_recv().unwrap();
    }

    #[test]
    fn another_folder_is_another_instance_and_a_closed_one_frees_its_place() {
        let (one, two) = (Scratch::new("one"), Scratch::new("two"));
        let first = start(&one.0, |_, _| {});
        assert!(matches!(first, Launch::First(_)));
        assert!(matches!(start(&two.0, |_, _| {}), Launch::First(_)));
        assert!(!is_running(&two.0));
        drop(first);
        assert!(!is_running(&one.0));
        assert!(matches!(start(&one.0, |_, _| {}), Launch::First(_)));
    }

    #[test]
    fn a_copy_started_while_the_first_one_leaves_takes_its_place() {
        let scratch = Scratch::new("leaving");
        let Launch::First(first) = start(&scratch.0, |_, _| panic!("it is leaving")) else {
            panic!("the folder was in use");
        };
        first.leave();
        let state = scratch.0.clone();
        let later = thread::spawn(move || start(&state, |_, _| {}));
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
        assert!(matches!(start(&scratch.0, |_, _| {}), Launch::First(_)));
        closes.join().unwrap();
    }

    #[test]
    fn nobody_starts_in_a_folder_that_is_kept() {
        let scratch = Scratch::new("kept");
        let lock = keep_out(&scratch.0).unwrap().unwrap();
        assert!(is_running(&scratch.0));
        assert!(keep_out(&scratch.0).unwrap().is_none());
        let state = scratch.0.clone();
        let later = thread::spawn(move || start(&state, |_, _| {}));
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
        let launch = start(&scratch.0, |_, _| {});
        assert!(matches!(launch, Launch::Unreachable));
        assert!(started.elapsed() < PATIENCE + WAIT);
    }

    #[test]
    fn a_folder_reaches_the_first_copy_exactly_as_it_was_given() {
        let scratch = Scratch::new("folder");
        let (sender, asked) = mpsc::channel();
        let _first = start(&scratch.0, move |opening, answer| {
            sender.send(opening).unwrap();
            answer.send(()).unwrap();
        });
        let long = format!(r"C:\{}", ["a folder of a long path"; 1300].join(r"\"));
        let broken = OsString::from_wide(&[0x43, 0x3A, 0x5C, 0xD83D, 0x61]);
        for opening in [
            folder(r"C:\some folder"),
            folder(r"C:\ñandú año\😀 ü"),
            folder(r"C:\100% %TEMP% & ^caret^ !bang! it's ‘so’ [x] (y) {z} $a `b` ; , ="),
            folder(r"C:\"),
            folder(r"\\server\share"),
            folder(&long),
            Opening::Folder(PathBuf::from(broken)),
            Opening::Unusable("--one two “three” 😀".to_string()),
            Opening::Unusable(String::new()),
        ] {
            let launch = claim(&scratch.0, &opening, |_, _| {}).unwrap();
            assert!(matches!(launch, Launch::Activated));
            assert_eq!(asked.try_recv().unwrap(), opening);
        }
    }

    #[test]
    fn copies_started_together_while_the_first_one_starts_are_all_taken_once() {
        let scratch = Scratch::new("together");
        let (sender, waiting) = mpsc::channel();
        let _first = start(&scratch.0, move |opening, answer| {
            sender.send((opening, answer)).unwrap();
        });
        let copies: Vec<_> = (0..12)
            .map(|number| {
                let state = scratch.0.clone();
                thread::spawn(move || {
                    claim(&state, &folder(&format!(r"C:\{number}")), |_, _| {}).unwrap()
                })
            })
            .collect();
        thread::sleep(PATIENCE + PAUSE);
        assert!(copies.iter().all(|copy| !copy.is_finished()));
        let mut taken: Vec<Opening> = (0..copies.len())
            .map(|_| {
                let (opening, answer) = waiting.recv_timeout(WAIT).unwrap();
                answer.send(()).unwrap();
                opening
            })
            .collect();
        for copy in copies {
            assert!(matches!(copy.join().unwrap(), Launch::Activated));
        }
        taken.sort_by_key(|opening| format!("{opening:?}"));
        taken.dedup();
        assert_eq!(taken.len(), 12);
        assert!(waiting.try_recv().is_err());
    }

    #[test]
    fn a_folder_the_first_copy_turns_down_opens_where_its_place_is_taken() {
        let scratch = Scratch::new("turned-down");
        let (sender, asked) = mpsc::channel();
        let first = start(&scratch.0, move |opening, _| sender.send(opening).unwrap());
        let state = scratch.0.clone();
        let later = thread::spawn(move || claim(&state, &folder(r"C:\x"), |_, _| {}).unwrap());
        for _ in 0..3 {
            assert_eq!(asked.recv_timeout(WAIT).unwrap(), folder(r"C:\x"));
        }
        assert!(!later.is_finished());
        drop(first);
        assert!(matches!(later.join().unwrap(), Launch::First(_)));
    }

    #[test]
    fn an_older_copy_that_knows_no_folders_comes_forward() {
        let scratch = Scratch::new("older");
        fs::create_dir_all(&scratch.0).unwrap();
        let lock = open_lock(&scratch.0).unwrap();
        assert!(take(&lock).unwrap());
        let mut pipe = File::from(listen(&pipe_name(&scratch.0.canonicalize().unwrap())).unwrap());
        let older = thread::spawn(move || {
            let mut asked = Vec::new();
            while asked.last() != Some(&SHOW) {
                unsafe { ConnectNamedPipe(pipe.as_raw_handle(), ptr::null_mut()) };
                let mut request = [0; 4];
                pipe.read_exact(&mut request).unwrap();
                if request == SHOW {
                    pipe.write_all(b"shown").unwrap();
                    let _ = pipe.sync_all();
                }
                unsafe { DisconnectNamedPipe(pipe.as_raw_handle()) };
                asked.push(request);
            }
            asked
        });
        let launch = claim(&scratch.0, &folder(r"C:\x"), |_, _| {}).unwrap();
        assert!(matches!(launch, Launch::Activated));
        assert_eq!(older.join().unwrap(), [OPEN, SHOW]);
    }

    #[test]
    fn older_copies_garbage_and_silence_leave_the_first_copy_listening() {
        let scratch = Scratch::new("garbage");
        let (sender, asked) = mpsc::channel();
        let _first = start(&scratch.0, move |opening, answer| {
            sender.send(opening).unwrap();
            answer.send(()).unwrap();
        });
        let mut pipe = connect(&scratch.0);
        pipe.write_all(b"show").unwrap();
        let mut answer = [0; 5];
        pipe.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"shown");
        drop(pipe);
        assert_eq!(asked.try_recv().unwrap(), Opening::Nothing);
        let relative = encode(&folder("x"));
        let mut newer = encode(&folder(r"C:\x"));
        newer[4] = VERSION + 1;
        let mut strange = encode(&folder(r"C:\x"));
        strange[5] = UNUSABLE + 1;
        for garbage in [
            &b"\0\0\0\0\0\0\0\0"[..],
            b"GET / HTTP/1.1",
            b"SHOW",
            &relative,
            &newer,
            &strange,
        ] {
            let mut pipe = connect(&scratch.0);
            pipe.write_all(garbage).unwrap();
            assert!(receive(&pipe, 1, Instant::now() + WAIT).is_none());
        }
        for cut in [0, 2, 4, 7, 9] {
            let whole = encode(&folder(r"C:\x"));
            let mut pipe = connect(&scratch.0);
            pipe.write_all(&whole[..cut]).unwrap();
        }
        let silent = connect(&scratch.0);
        let launch = claim(&scratch.0, &folder(r"C:\x"), |_, _| {}).unwrap();
        assert!(matches!(launch, Launch::Activated));
        drop(silent);
        assert_eq!(asked.try_recv().unwrap(), folder(r"C:\x"));
        assert!(asked.try_recv().is_err());
    }

    #[test]
    fn nobody_but_this_user_and_the_system_may_write_to_the_pipe() {
        let name = pipe_name(Path::new(&format!("access-{}", std::process::id())));
        let pipe = listen(&name).unwrap();
        let mut descriptor = vec![0usize; 512];
        let mut needed = 0;
        let mut text = ptr::null_mut();
        let rules = unsafe {
            assert_ne!(
                GetKernelObjectSecurity(
                    pipe.as_raw_handle(),
                    DACL_SECURITY_INFORMATION,
                    descriptor.as_mut_ptr().cast(),
                    (descriptor.len() * size_of::<usize>()) as u32,
                    &mut needed,
                ),
                0
            );
            assert_ne!(
                ConvertSecurityDescriptorToStringSecurityDescriptorW(
                    descriptor.as_mut_ptr().cast(),
                    SDDL_REVISION_1,
                    DACL_SECURITY_INFORMATION,
                    &mut text,
                    ptr::null_mut(),
                ),
                0
            );
            let rules = from_wide(text).into_string().unwrap();
            LocalFree(text.cast());
            rules
        };
        let own = own_user().unwrap();
        let own = if own.ends_with("-500") { "LA" } else { &own };
        let writers: Vec<&str> = rules
            .split('(')
            .skip(1)
            .map(|rule| rule.trim_end_matches(')'))
            .filter(|rule| rule.split(';').nth(2) != Some("FR"))
            .filter_map(|rule| rule.rsplit(';').next())
            .collect();
        assert!(!writers.is_empty(), "{rules}");
        for writer in writers {
            assert!(["SY", "BA", own].contains(&writer), "{rules}");
        }
    }
}
