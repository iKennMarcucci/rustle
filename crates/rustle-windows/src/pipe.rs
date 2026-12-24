#![allow(unsafe_code)]

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustle_remote::{AskpassListener, AskpassStream, Peer};
use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, HANDLE, LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, SetKernelObjectSecurity,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_WRITE_DATA,
    PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, WRITE_DAC, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, PeekNamedPipe,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};

use crate::files::askpass_helper;
use crate::identity::{own_logon, own_user, user_of};
use crate::instance::owned;
use crate::text::wide;

const PIPES: &str = r"\\.\pipe\";
const PLACES: usize = 8;
const BUFFER: u32 = 20 * 1024;
const WHILE_CREATING: &str = "GA";
const LONGEST_PATH: usize = 32_768;
const CLIENT_ACCESS: u32 = FILE_GENERIC_READ | FILE_WRITE_DATA;
const WRITE_LIMIT: Duration = Duration::from_secs(5);
const FAREWELL: Duration = Duration::from_secs(2);
const BUSY_LIMIT: Duration = Duration::from_secs(120);
const PAUSE: Duration = Duration::from_millis(10);

pub struct AskpassEndpoint {
    address: PathBuf,
    helper: PathBuf,
    listening: Mutex<Vec<Place>>,
    returned: Arc<Returned>,
}

struct Returned {
    places: Mutex<Vec<Place>>,
    changed: OwnedHandle,
    woken: AtomicBool,
}

struct Place {
    pipe: OwnedHandle,
    operation: Operation,
    connecting: bool,
}

struct Operation {
    done: OwnedHandle,
    state: Box<UnsafeCell<OVERLAPPED>>,
}

struct Conversation {
    place: Option<Place>,
    returned: Arc<Returned>,
    helper: PathBuf,
    read_limit: Option<Duration>,
    answered: bool,
}

struct Descriptor(PSECURITY_DESCRIPTOR);

unsafe impl Send for Operation {}

impl AskpassEndpoint {
    /// Opens the pipe on which the program that comes with this copy asks for passwords.
    ///
    /// # Arguments
    /// * `nonce` - What makes its name unique and impossible to guess.
    ///
    /// # Returns
    /// The endpoint.
    ///
    /// # Errors
    /// Returns an error when that program is missing, the name is taken or Windows refuses.
    pub fn bind(nonce: &str) -> io::Result<Self> {
        Self::for_helper(nonce, &askpass_helper()?)
    }

    /// Opens a pipe that answers one program only, whoever else knows its name.
    ///
    /// # Arguments
    /// * `nonce` - What makes its name unique and impossible to guess.
    /// * `helper` - The program.
    ///
    /// # Returns
    /// The endpoint.
    ///
    /// # Errors
    /// Returns an error when the program is missing, the name is taken or Windows refuses.
    pub fn for_helper(nonce: &str, helper: &Path) -> io::Result<Self> {
        let address = format!("{PIPES}rustle-{}-{nonce}", std::process::id());
        let logon = own_logon()?;
        let creating = Descriptor::allowing(WHILE_CREATING, &logon)?;
        let first = create(
            &address,
            WRITE_DAC | FILE_FLAG_FIRST_PIPE_INSTANCE,
            &creating,
        )?;
        let others = (1..PLACES).map(|_| create(&address, 0, &creating));
        let pipes: Vec<OwnedHandle> = std::iter::once(Ok(first))
            .chain(others)
            .collect::<io::Result<_>>()?;
        let serving = Descriptor::allowing(&format!("{CLIENT_ACCESS:#x}"), &logon)?;
        let raw = pipes
            .first()
            .map_or(ptr::null_mut(), AsRawHandle::as_raw_handle);
        if unsafe { SetKernelObjectSecurity(raw, DACL_SECURITY_INFORMATION, serving.0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let places = pipes
            .into_iter()
            .map(Place::new)
            .collect::<io::Result<Vec<Place>>>()?;
        Ok(Self {
            address: PathBuf::from(address),
            helper: fs::canonicalize(helper)?,
            listening: Mutex::new(Vec::new()),
            returned: Arc::new(Returned {
                places: Mutex::new(places),
                changed: event(false)?,
                woken: AtomicBool::new(false),
            }),
        })
    }

    /// Removes what earlier runs left; a pipe leaves nothing.
    ///
    /// # Returns
    /// Always 0.
    pub fn sweep() -> usize {
        0
    }
}

impl AskpassListener for AskpassEndpoint {
    fn address(&self) -> &Path {
        &self.address
    }

    fn accept(&self) -> io::Result<Box<dyn AskpassStream>> {
        let mut listening = lock(&self.listening);
        loop {
            if self.returned.woken.swap(false, Ordering::SeqCst) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            for mut place in std::mem::take(&mut *lock(&self.returned.places)) {
                place.listen()?;
                listening.push(place);
            }
            let events: Vec<HANDLE> = std::iter::once(&self.returned.changed)
                .chain(listening.iter().map(|place| &place.operation.done))
                .map(AsRawHandle::as_raw_handle)
                .collect();
            let count = u32::try_from(events.len()).map_err(io::Error::other)?;
            let first = unsafe { WaitForMultipleObjects(count, events.as_ptr(), 0, INFINITE) };
            let Some(arrived) = usize::try_from(first - WAIT_OBJECT_0)
                .ok()
                .filter(|index| *index < events.len())
            else {
                return Err(io::Error::last_os_error());
            };
            let Some(index) = arrived.checked_sub(1) else {
                continue;
            };
            let mut place = listening.swap_remove(index);
            if place.arrived() {
                return Ok(Box::new(Conversation {
                    place: Some(place),
                    returned: Arc::clone(&self.returned),
                    helper: self.helper.clone(),
                    read_limit: None,
                    answered: false,
                }));
            }
            self.returned.take_back(place);
        }
    }

    fn wake(&self) {
        self.returned.woken.store(true, Ordering::SeqCst);
        unsafe { SetEvent(self.returned.changed.as_raw_handle()) };
    }
}

impl Returned {
    /// Hangs up on whoever used a place and offers it to the next program.
    ///
    /// # Arguments
    /// * `place` - The place.
    fn take_back(&self, place: Place) {
        unsafe { DisconnectNamedPipe(place.pipe.as_raw_handle()) };
        lock(&self.places).push(place);
        unsafe { SetEvent(self.changed.as_raw_handle()) };
    }
}

impl Place {
    /// Prepares one end of the pipe.
    ///
    /// # Arguments
    /// * `pipe` - The end.
    ///
    /// # Returns
    /// The place, not listening yet.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn new(pipe: OwnedHandle) -> io::Result<Self> {
        Ok(Self {
            pipe,
            operation: Operation {
                done: event(true)?,
                state: Box::default(),
            },
            connecting: false,
        })
    }

    /// Starts waiting for a program; its arrival sets the operation's event.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn listen(&mut self) -> io::Result<()> {
        let pipe = self.pipe.as_raw_handle();
        loop {
            let started = self
                .operation
                .start(|state| unsafe { ConnectNamedPipe(pipe, state) });
            self.connecting = started.is_ok();
            match started {
                Err(error) if is(&error, ERROR_PIPE_CONNECTED) => {
                    unsafe { SetEvent(self.operation.done.as_raw_handle()) };
                    return Ok(());
                }
                Err(error) if is(&error, ERROR_NO_DATA) => {
                    unsafe { DisconnectNamedPipe(pipe) };
                }
                started => return started,
            }
        }
    }

    /// Ends the wait of a place whose event is set.
    ///
    /// # Returns
    /// True when a program is connected.
    fn arrived(&mut self) -> bool {
        !std::mem::take(&mut self.connecting) || self.operation.finish(&self.pipe, None).is_ok()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if self.connecting {
            let _ = self.operation.finish(&self.pipe, Some(Duration::ZERO));
        }
    }
}

impl Operation {
    /// Starts a call that Windows may finish later.
    ///
    /// # Arguments
    /// * `call` - Makes the call with the state it was given.
    ///
    /// # Errors
    /// Returns the Windows error of a call that did not start.
    fn start(&self, call: impl FnOnce(*mut OVERLAPPED) -> i32) -> io::Result<()> {
        let state = self.state.get();
        unsafe {
            *state = OVERLAPPED {
                hEvent: self.done.as_raw_handle(),
                ..Default::default()
            };
        }
        if call(state) != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if is(&error, ERROR_IO_PENDING) {
            Ok(())
        } else {
            Err(error)
        }
    }

    /// Waits for a started call and takes it back when its time is over.
    ///
    /// # Arguments
    /// * `pipe` - The pipe it was made on.
    /// * `limit` - How long to wait, `None` for as long as it takes.
    ///
    /// # Returns
    /// The bytes it moved.
    ///
    /// # Errors
    /// Returns `TimedOut` when the time was over, else the Windows error.
    fn finish(&self, pipe: &OwnedHandle, limit: Option<Duration>) -> io::Result<usize> {
        let pipe = pipe.as_raw_handle();
        let limit = limit.map_or(INFINITE, |limit| {
            u32::try_from(limit.as_millis()).unwrap_or(INFINITE)
        });
        let mut moved = 0;
        let done = unsafe {
            if WaitForSingleObject(self.done.as_raw_handle(), limit) == WAIT_TIMEOUT {
                CancelIoEx(pipe, self.state.get());
            }
            GetOverlappedResult(pipe, self.state.get(), &mut moved, 1)
        };
        if done != 0 {
            return usize::try_from(moved).map_err(io::Error::other);
        }
        let error = io::Error::last_os_error();
        if is(&error, ERROR_OPERATION_ABORTED) {
            Err(io::ErrorKind::TimedOut.into())
        } else {
            Err(error)
        }
    }
}

impl Conversation {
    /// Runs a read or a write to its end.
    ///
    /// # Arguments
    /// * `limit` - How long it may take.
    /// * `call` - Makes the call on the pipe with a state.
    ///
    /// # Returns
    /// The bytes it moved.
    ///
    /// # Errors
    /// Returns `TimedOut` or the Windows error.
    fn transfer(
        &self,
        limit: Option<Duration>,
        call: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32,
    ) -> io::Result<usize> {
        let place = self.place.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        let pipe = place.pipe.as_raw_handle();
        place.operation.start(|state| call(pipe, state))?;
        place.operation.finish(&place.pipe, limit)
    }
}

impl Read for Conversation {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let length = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        let start = buffer.as_mut_ptr();
        let read = self.transfer(self.read_limit, |pipe, state| unsafe {
            ReadFile(pipe, start, length, ptr::null_mut(), state)
        });
        match read {
            Err(error) if is(&error, ERROR_BROKEN_PIPE) => Ok(0),
            read => read,
        }
    }
}

impl Write for Conversation {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let length = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
        self.answered = true;
        self.transfer(Some(WRITE_LIMIT), |pipe, state| unsafe {
            WriteFile(pipe, bytes.as_ptr(), length, ptr::null_mut(), state)
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl AskpassStream for Conversation {
    fn peer(&self) -> Option<Peer> {
        let mut pid = 0;
        let pipe = self.place.as_ref()?.pipe.as_raw_handle();
        if unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) } == 0 {
            return None;
        }
        let access = PROCESS_QUERY_LIMITED_INFORMATION;
        let process = owned(unsafe { OpenProcess(access, 0, pid) }).ok()?;
        let image = fs::canonicalize(image_of(&process)?).ok()?;
        let user = user_of(process.as_raw_handle()).ok()?;
        (image == self.helper).then(|| Peer {
            pid,
            same_user: own_user().is_ok_and(|own| own == user),
        })
    }

    fn set_read_limit(&mut self, limit: Option<Duration>) -> io::Result<()> {
        self.read_limit = limit;
        Ok(())
    }

    fn peer_left(&self) -> bool {
        self.place.as_ref().is_none_or(|place| {
            let nothing = ptr::null_mut::<u32>();
            let pipe = place.pipe.as_raw_handle();
            let open =
                unsafe { PeekNamedPipe(pipe, ptr::null_mut(), 0, nothing, nothing, nothing) };
            open == 0
        })
    }
}

impl Drop for Conversation {
    fn drop(&mut self) {
        let deadline = Instant::now() + FAREWELL;
        while self.answered && !self.peer_left() && Instant::now() < deadline {
            thread::sleep(PAUSE);
        }
        if let Some(place) = self.place.take() {
            self.returned.take_back(place);
        }
    }
}

impl Descriptor {
    /// Describes a pipe that one identity may use and nobody else.
    ///
    /// # Arguments
    /// * `rights` - What it may do, as Windows writes access rights.
    /// * `who` - Its security identifier.
    ///
    /// # Returns
    /// The descriptor.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn allowing(rights: &str, who: &str) -> io::Result<Self> {
        let text = wide(format!("D:P(A;;{rights};;;{who})"));
        let mut descriptor = ptr::null_mut();
        let made = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        };
        if made == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0.cast::<c_void>()) };
    }
}

/// Opens the app's askpass pipe for a helper, waiting while others are being asked.
///
/// # Arguments
/// * `address` - The pipe's name; anything that is not a pipe of this PC is refused.
///
/// # Returns
/// The connection, on which the app learns who this program is but cannot act as it.
///
/// # Errors
/// Returns `InvalidInput` for another kind of name, else the Windows error.
pub fn connect(address: &Path) -> io::Result<File> {
    if !address.to_str().is_some_and(|name| name.starts_with(PIPES)) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let deadline = Instant::now() + BUSY_LIMIT;
    loop {
        let opened = OpenOptions::new()
            .access_mode(CLIENT_ACCESS)
            .share_mode(0)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(address);
        match opened {
            Err(error) if is(&error, ERROR_PIPE_BUSY) && Instant::now() < deadline => {
                thread::sleep(PAUSE);
            }
            opened => return opened,
        }
    }
}

/// Creates one end of the pipe.
///
/// # Arguments
/// * `address` - The pipe's name.
/// * `more` - Further flags.
/// * `descriptor` - Who may use it; Windows reads it for the first end only.
///
/// # Returns
/// The end.
///
/// # Errors
/// Returns the Windows error, also when another program has the name.
fn create(address: &str, more: u32, descriptor: &Descriptor) -> io::Result<OwnedHandle> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    owned(unsafe {
        CreateNamedPipeW(
            wide(address).as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | more,
            PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PLACES as u32,
            BUFFER,
            BUFFER,
            0,
            &attributes,
        )
    })
}

/// Creates an event nobody else can name.
///
/// # Arguments
/// * `stays_set` - Whether it stays set after a wait.
///
/// # Returns
/// The event, not set.
///
/// # Errors
/// Returns the Windows error.
fn event(stays_set: bool) -> io::Result<OwnedHandle> {
    owned(unsafe { CreateEventW(ptr::null(), i32::from(stays_set), 0, ptr::null()) })
}

/// Finds the program file a process runs.
///
/// # Arguments
/// * `process` - The process.
///
/// # Returns
/// Its path, `None` when Windows does not say.
fn image_of(process: &OwnedHandle) -> Option<PathBuf> {
    let mut path = vec![0u16; LONGEST_PATH];
    let mut length = u32::try_from(path.len()).ok()?;
    let found = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            path.as_mut_ptr(),
            &mut length,
        )
    };
    let path = path.get(..usize::try_from(length).ok()?)?;
    (found != 0).then(|| PathBuf::from(String::from_utf16_lossy(path)))
}

/// Tells whether an error is one of Windows' own.
///
/// # Arguments
/// * `error` - The error.
/// * `code` - The Windows code.
///
/// # Returns
/// True for that code.
fn is(error: &io::Error, code: u32) -> bool {
    error.raw_os_error().map(i32::cast_unsigned) == Some(code)
}

/// Locks a list whatever happened to the thread that held it.
///
/// # Arguments
/// * `list` - The list.
///
/// # Returns
/// Its contents.
fn lock<T>(list: &Mutex<T>) -> MutexGuard<'_, T> {
    list.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread::JoinHandle;

    use rustle_core::shell::encode_hex;
    use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;

    use crate::random::random_bytes;

    const SHORT: Duration = Duration::from_millis(200);
    const CLOCK_TICK: Duration = Duration::from_millis(16);

    fn this_program() -> PathBuf {
        std::env::current_exe().unwrap()
    }

    fn endpoint(helper: &Path) -> AskpassEndpoint {
        let nonce = encode_hex(&random_bytes::<8>().unwrap());
        AskpassEndpoint::for_helper(&nonce, helper).unwrap()
    }

    fn dial(endpoint: &AskpassEndpoint) -> JoinHandle<File> {
        let address = endpoint.address().to_path_buf();
        thread::spawn(move || connect(&address).unwrap())
    }

    fn pair(endpoint: &AskpassEndpoint) -> (Box<dyn AskpassStream>, File) {
        let client = dial(endpoint);
        (endpoint.accept().unwrap(), client.join().unwrap())
    }

    #[test]
    fn the_helper_is_recognised_and_both_ends_talk() {
        let endpoint = endpoint(&this_program());
        let name = endpoint.address().to_string_lossy().into_owned();
        let start = format!(r"\\.\pipe\rustle-{}-", std::process::id());
        assert!(name.starts_with(&start), "{name}");
        for round in 0..3 * PLACES {
            let (mut server, mut client) = pair(&endpoint);
            let peer = server.peer().unwrap();
            assert_eq!((peer.pid, peer.same_user), (std::process::id(), true));
            let sent = vec![round as u8; BUFFER as usize * 2];
            let expected = sent.clone();
            let writing = thread::spawn(move || {
                client.write_all(&sent).unwrap();
                client
            });
            let mut read = vec![0; expected.len()];
            server.read_exact(&mut read).unwrap();
            assert_eq!(read, expected);
            let mut client = writing.join().unwrap();
            assert!(!server.peer_left());
            server.write_all(b"answer").unwrap();
            let closing = thread::spawn(move || drop(server));
            thread::sleep(PAUSE);
            let mut answer = [0; 6];
            client.read_exact(&mut answer).unwrap();
            assert_eq!(&answer, b"answer");
            drop(client);
            closing.join().unwrap();
        }
    }

    #[test]
    fn a_foreign_program_that_knows_the_name_is_nobody() {
        let endpoint = endpoint(Path::new(r"C:\Windows\System32\cmd.exe"));
        let (server, mut client) = pair(&endpoint);
        assert_eq!(server.peer(), None);
        drop(server);
        assert_eq!(client.read(&mut [0; 1]).ok().unwrap_or_default(), 0);
    }

    #[test]
    fn nobody_else_can_serve_the_name() {
        let endpoint = endpoint(&this_program());
        let name = endpoint.address().to_str().unwrap();
        let mine = Descriptor::allowing("GA", &own_user().unwrap()).unwrap();
        for flags in [0, FILE_FLAG_FIRST_PIPE_INSTANCE] {
            let refused = create(name, flags, &mine).unwrap_err();
            assert!(is(&refused, ERROR_ACCESS_DENIED), "{refused}");
        }
        let full = OpenOptions::new().read(true).write(true).open(name);
        assert!(is(&full.unwrap_err(), ERROR_ACCESS_DENIED));
        let (server, _client) = pair(&endpoint);
        assert!(server.peer().is_some());
    }

    #[test]
    fn a_silent_helper_runs_out_of_time_and_one_that_leaves_is_noticed() {
        let endpoint = endpoint(&this_program());
        let (mut server, mut client) = pair(&endpoint);
        server.set_read_limit(Some(SHORT)).unwrap();
        let started = Instant::now();
        let late = server.read(&mut [0; 4]).unwrap_err();
        assert_eq!(late.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() + CLOCK_TICK >= SHORT);
        client.write_all(b"here").unwrap();
        let mut read = [0; 4];
        server.read_exact(&mut read).unwrap();
        assert_eq!(&read, b"here");
        assert!(!server.peer_left());
        drop(client);
        assert!(server.peer_left());
        assert_eq!(server.read(&mut read).unwrap(), 0);
    }

    #[test]
    fn one_more_helper_than_places_waits_for_its_turn() {
        let endpoint = endpoint(&this_program());
        let mut busy: Vec<_> = (0..PLACES).map(|_| pair(&endpoint)).collect();
        let waiting = dial(&endpoint);
        thread::sleep(SHORT);
        assert!(!waiting.is_finished());
        drop(busy.pop());
        assert!(endpoint.accept().unwrap().peer().is_some());
        waiting.join().unwrap();
    }

    #[test]
    fn a_listener_that_is_woken_stops_waiting() {
        let endpoint = Arc::new(endpoint(&this_program()));
        let (done, ended) = mpsc::channel();
        let waiting = Arc::clone(&endpoint);
        thread::spawn(move || {
            let kind = waiting.accept().err().map(|error| error.kind());
            done.send(kind).unwrap();
        });
        assert!(ended.recv_timeout(SHORT).is_err());
        endpoint.wake();
        assert_eq!(
            ended.recv_timeout(WRITE_LIMIT).unwrap(),
            Some(io::ErrorKind::Interrupted)
        );
        assert_eq!(AskpassEndpoint::sweep(), 0);
    }

    #[test]
    fn a_helper_opens_pipes_of_this_pc_only() {
        for other in [r"C:\Windows\win.ini", r"\\server\pipe\rustle-1", "", "NUL"] {
            let refused = connect(Path::new(other)).unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::InvalidInput, "{other}");
        }
        let missing = connect(Path::new(r"\\.\pipe\rustle-none")).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        assert!(AskpassEndpoint::bind("00").is_err());
    }
}
