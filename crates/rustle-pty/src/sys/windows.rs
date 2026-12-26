#![allow(unsafe_code)]

mod host;
mod job;
mod launch;
mod settle;

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Instant;

use windows_sys::Win32::Foundation::{
    HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_SHARE_READ, FILE_SHARE_WRITE, FlushFileBuffers, ReadFile, SYNCHRONIZE,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetExitCodeProcess, GetProcessId, INFINITE, OpenProcess, TerminateProcess,
    WaitForSingleObject,
};

use crate::{Capture, Piece, PtyHandle, PtySize, Purpose, SpawnSpec};
use host::PseudoConsole;
use job::{Job, Paused};
pub use launch::own_environment;
use launch::{Attributes, Launch, Started, environment_block};
use settle::{Settling, Step, Unread, answers_cursor, behind_signal, needs_reading};

const PIPE_BYTES: u32 = 128 * 1024;
const CLOSE_GRACE_MS: u32 = 5_000;
const ENDED_BY_RUSTLE: u32 = 1;
const UNKNOWN_EXIT: i32 = -1;
const MSYS_RUNTIMES: [&str; 2] = ["msys-2.0.dll", r"usr\bin\msys-2.0.dll"];
const LINUX_LAUNCHERS: [&str; 3] = ["bash", "sh", "wsl"];

static LAUNCHING: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleHost {
    Bundled,
    System,
}

#[derive(Debug, Clone)]
pub struct ProcessTree(Arc<Tree>);

#[derive(Debug)]
struct Tree {
    job: Option<Job>,
    leader: OwnedHandle,
    console: Mutex<Option<PseudoConsole>>,
    paused: Mutex<Vec<Paused>>,
}

pub(crate) struct Console {
    tree: ProcessTree,
    host: ConsoleHost,
    unread: Option<Arc<Unread>>,
}

#[derive(Debug, Default)]
struct Delivery {
    steps: Mutex<u64>,
    changed: Condvar,
}

pub(crate) struct Reader {
    pipe: File,
    delivery: Arc<Delivery>,
    unread: Option<Arc<Unread>>,
}

pub(crate) struct Writer {
    pipe: File,
    tree: ProcessTree,
    unread: Option<Arc<Unread>>,
}

pub(crate) struct Child {
    process: OwnedHandle,
    output: Option<(File, Arc<Delivery>)>,
}

pub(crate) struct Spawned {
    pub(crate) console: Console,
    pub(crate) reader: Reader,
    pub(crate) writer: Writer,
    pub(crate) child: Child,
    pub(crate) pid: u32,
    pub(crate) tree: ProcessTree,
}

pub(crate) struct Hidden {
    pub(crate) output: File,
    pub(crate) child: Child,
    pub(crate) tree: ProcessTree,
}

impl PtyHandle {
    /// Tells which console host this program runs under.
    ///
    /// # Returns
    /// `System` when Rustle's own host was missing or blocked, so shell blocks cannot be trusted.
    pub fn console_host(&self) -> ConsoleHost {
        self.console.host
    }
}

impl ProcessTree {
    /// Gathers a started program and what it will start.
    ///
    /// # Arguments
    /// * `job` - The job object the program is in; a pane's has none.
    /// * `started` - The program.
    /// * `console` - Its pseudoconsole, if it has one.
    ///
    /// # Errors
    /// Returns the Windows error when the process handle cannot be duplicated.
    fn new(
        job: Option<Job>,
        started: &Started,
        console: Option<PseudoConsole>,
    ) -> io::Result<Self> {
        Ok(Self(Arc::new(Tree {
            job,
            leader: started.process.try_clone()?,
            console: Mutex::new(console),
            paused: Mutex::new(Vec::new()),
        })))
    }

    /// Stops every process of the tree until it is resumed or Rustle ends.
    ///
    /// # Errors
    /// Returns `Unsupported` for a pane and when this Windows cannot pause processes, else the Windows error.
    pub fn suspend(&self) -> io::Result<()> {
        let job = self.0.job.as_ref().ok_or(io::ErrorKind::Unsupported)?;
        job.pause(&mut locked(&self.0.paused))
    }

    /// Continues every process of the tree.
    ///
    /// # Errors
    /// Never fails: letting go of a pause always resumes the process.
    pub fn resume(&self) -> io::Result<()> {
        locked(&self.0.paused).clear();
        Ok(())
    }

    /// Asks every program on the tree's console to end, as closing its window would.
    ///
    /// # Errors
    /// Never fails; a tree that is gone is not an error.
    pub fn terminate(&self) -> io::Result<()> {
        self.resume()?;
        drop(locked(&self.0.console).take());
        Ok(())
    }

    /// Closes the tree's console, then ends its first program if it is still there after five seconds.
    ///
    /// # Errors
    /// Returns the Windows error when the thread that waits cannot start.
    pub fn hang_up(&self) -> io::Result<()> {
        self.terminate()?;
        if wait(&self.0.leader, 0) {
            return Ok(());
        }
        let tree = self.clone();
        thread::Builder::new()
            .name("rustle-pty-close".to_string())
            .spawn(move || {
                if !wait(&tree.0.leader, CLOSE_GRACE_MS) {
                    let _ = end(&tree.0.leader);
                }
            })
            .map(|_| ())
    }

    /// Ends every process of the tree at once, of a pane only its first program.
    ///
    /// # Errors
    /// Returns the Windows error; a tree that is gone is not an error.
    pub fn kill(&self) -> io::Result<()> {
        match &self.0.job {
            Some(job) => job.end(ENDED_BY_RUSTLE),
            None => end(&self.0.leader),
        }
    }

    /// Tells whether the tree still has a process, of a pane whether its first program runs.
    ///
    /// # Returns
    /// True while one is left.
    pub fn alive(&self) -> bool {
        match &self.0.job {
            Some(job) => job.active(),
            None => !wait(&self.0.leader, 0),
        }
    }

    /// Tells whether a process belongs to the tree.
    ///
    /// # Arguments
    /// * `pid` - The process.
    ///
    /// # Returns
    /// True when it is in the tree's job object or, in a pane, its first program.
    pub fn contains(&self, pid: u32) -> bool {
        match &self.0.job {
            Some(job) => job.contains(pid),
            None => pid == unsafe { GetProcessId(self.0.leader.as_raw_handle()) },
        }
    }
}

impl Console {
    /// Applies a new grid size, which the host passes on to the programs.
    ///
    /// # Arguments
    /// * `size` - The new grid; the cell size has no use here.
    ///
    /// # Returns
    /// True when columns or rows changed, which is all that programs are told.
    ///
    /// # Errors
    /// Returns the host's error; a console that is closed is not an error.
    pub(crate) fn resize(&self, size: PtySize) -> io::Result<bool> {
        match locked(&self.tree.0.console).as_ref() {
            Some(console) => {
                let changed = console.grid() != (size.cols, size.rows);
                console.resize(size)?;
                Ok(changed)
            }
            None => Ok(false),
        }
    }

    /// Clears the host's screen, all but the cursor's row.
    pub(crate) fn clear(&self) {
        if let Some(console) = locked(&self.tree.0.console).as_ref() {
            console.clear();
        }
    }

    /// Notes that input is about to be queued for an MSYS2 program.
    ///
    /// # Arguments
    /// * `bytes` - The input.
    pub(crate) fn typed(&self, bytes: &[u8]) {
        if let Some(unread) = self.unread.as_ref().filter(|_| needs_reading(bytes)) {
            unread.sent(Instant::now());
        }
    }

    /// Notes that an MSYS2 program has read all input.
    pub(crate) fn all_read(&self) {
        if let Some(unread) = &self.unread {
            unread.all_read();
        }
    }

    /// Tells whether an MSYS2 program may have input left to read, which a new size could make it lose.
    ///
    /// # Returns
    /// True until it answered the last input and went quiet, never for other programs.
    pub(crate) fn unread(&self) -> bool {
        let unread = self.unread.as_ref();
        unread.is_some_and(|unread| unread.any(Instant::now()))
    }

    /// Tells whether the program's runtime empties the console when it finds a key that sends a signal.
    ///
    /// # Returns
    /// True for an MSYS2 program.
    pub(crate) fn flushes_at_signals(&self) -> bool {
        self.unread.is_some()
    }

    /// Says no, because the console host never gives back a part of a line that a program was reading.
    ///
    /// # Returns
    /// Always false.
    pub(crate) fn hides_input(&self) -> bool {
        false
    }

    /// Does nothing, because hidden text never stays behind here.
    pub(crate) fn drop_unread(&self) {}
}

impl Drop for Console {
    fn drop(&mut self) {
        drop(locked(&self.tree.0.console).take());
    }
}

impl Delivery {
    /// Notes that output is about to leave the pipe.
    fn begin(&self) {
        *locked(&self.steps) |= 1;
    }

    /// Notes that everything read so far was delivered.
    fn finish(&self) {
        let mut steps = locked(&self.steps);
        *steps += *steps % 2;
        self.changed.notify_all();
    }

    /// Waits until the output that has left the pipe is delivered.
    fn wait(&self) {
        let mut steps = locked(&self.steps);
        let now = *steps;
        while *steps == now && now % 2 == 1 {
            steps = self
                .changed
                .wait(steps)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl Read for Reader {
    /// Reads output, which counts as delivered when the next read begins.
    ///
    /// # Arguments
    /// * `buffer` - Where the output goes.
    ///
    /// # Returns
    /// How many bytes came; 0 once every program and the host let go of the console.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.delivery.finish();
        wait_for_data(&self.pipe);
        self.delivery.begin();
        let count = self.pipe.read(buffer);
        if !matches!(count, Ok(1..)) {
            self.delivery.finish();
        } else if let Some(unread) = &self.unread {
            unread.answered(Instant::now());
        }
        count
    }
}

impl Writer {
    /// Writes what is queued in order; input waits until an MSYS2 program has taken a new size, and then a signal key.
    ///
    /// # Arguments
    /// * `queue` - The bytes, and the sizes the host was given.
    ///
    /// # Errors
    /// Returns the Windows error when the host is gone.
    pub(crate) fn serve(mut self, queue: &Receiver<Piece>) -> io::Result<()> {
        let mut settling: Option<Settling> = None;
        let mut flushes: Option<Instant> = None;
        let mut input = Vec::new();
        let mut typed = false;
        loop {
            let piece = match settling.as_ref().map(Settling::due).or(flushes) {
                Some(due) => queue.recv_timeout(due.saturating_duration_since(Instant::now())),
                None => queue.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            let now = Instant::now();
            let kept = settling.is_some() || flushes.is_some();
            match piece {
                Ok(Piece::Bytes(bytes)) if answers_cursor(&bytes) => {
                    self.pipe.write_all(&bytes)?;
                    if let Some(state) = settling.as_mut() {
                        state.answered(now);
                    }
                }
                Ok(Piece::Bytes(bytes)) => {
                    typed |= needs_reading(&bytes);
                    input.extend(bytes);
                }
                Ok(Piece::Resized) => {
                    settling = self.unread.is_some().then(|| Settling::new(now));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return self.pipe.write_all(&input),
            }
            match settling.as_mut().map(|state| state.step(now)) {
                Some(Step::Nudge) => self.nudge()?,
                Some(Step::Finished) => settling = None,
                Some(Step::Wait) | None => {}
            }
            flushes = flushes.filter(|until| now < *until);
            if input.is_empty() {
                continue;
            }
            if settling.is_none() && flushes.is_none() {
                let behind = behind_signal(&input).filter(|_| kept);
                let later = behind.map_or_else(Vec::new, |at| input.split_off(at));
                self.pipe.write_all(&std::mem::replace(&mut input, later))?;
                flushes = behind.map(|_| Instant::now() + settle::FLUSH);
            }
            if let Some(unread) = self.unread.as_ref().filter(|_| typed) {
                unread.sent(if input.is_empty() {
                    Instant::now()
                } else {
                    now + settle::LONGEST
                });
            }
            typed &= !input.is_empty();
        }
    }

    /// Wakes a program that may be stuck after a change of size.
    ///
    /// # Errors
    /// Returns the host's error.
    fn nudge(&self) -> io::Result<()> {
        match locked(&self.tree.0.console).as_ref() {
            Some(console) => console.nudge(),
            None => Ok(()),
        }
    }
}

impl Child {
    /// Waits for the program to end and for its output to be delivered.
    ///
    /// # Returns
    /// Its exit code, negative for the codes Windows gives crashed programs, or -1 when unknown.
    pub(crate) fn wait(&mut self) -> i32 {
        if !wait(&self.process, INFINITE) {
            return UNKNOWN_EXIT;
        }
        if let Some((output, delivery)) = self.output.take() {
            unsafe { FlushFileBuffers(output.as_raw_handle()) };
            delivery.wait();
        }
        self.exit_code()
    }

    /// Looks whether the program has ended, without waiting.
    ///
    /// # Returns
    /// Its exit code as in `wait`, or `None` while it runs.
    ///
    /// # Errors
    /// Never fails.
    pub(crate) fn try_wait(&mut self) -> io::Result<Option<i32>> {
        Ok(wait(&self.process, 0).then(|| self.exit_code()))
    }

    /// Reads the code of a program that has ended.
    ///
    /// # Returns
    /// The code, or -1 when it cannot be read.
    fn exit_code(&self) -> i32 {
        let mut code = 0;
        if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } == 0 {
            return UNKNOWN_EXIT;
        }
        code.cast_signed()
    }
}

/// Gives the variables a program starts from before its own are added.
///
/// # Arguments
/// * `clear` - True when the ones added are all it may have.
///
/// # Returns
/// Rustle's own variables, or none.
fn inherited_environment(clear: bool) -> Vec<(String, String)> {
    if clear { Vec::new() } else { own_environment() }
}

/// Tells whether a program belongs to an MSYS2 folder, such as Git Bash.
///
/// # Arguments
/// * `program` - The program's path.
///
/// # Returns
/// True when the MSYS2 runtime is beside it or in the `usr` folder next to its own.
fn uses_msys(program: &Path) -> bool {
    program
        .ancestors()
        .skip(1)
        .take(2)
        .any(|folder| MSYS_RUNTIMES.iter().any(|name| folder.join(name).exists()))
}

/// Starts a program on a new pseudoconsole, inside a job object of its own unless it is a pane's.
///
/// # Arguments
/// * `spec` - What it is for, program, arguments, environment, working directory and initial size.
///
/// # Returns
/// The console, both directions of its stream, the program and its process tree.
///
/// # Errors
/// Returns the Windows error when the console cannot be opened or the program cannot start.
pub(crate) fn spawn(spec: &SpawnSpec) -> io::Result<Spawned> {
    let inherited = inherited_environment(spec.clear_env);
    let environment = environment_block(&inherited, &spec.env_remove, &spec.env)?;
    let program = launch::find_program(&spec.program, &spec.cwd, &inherited, &spec.env)?;
    let _launching = locked(&LAUNCHING);
    let (input, writer) = pipe()?;
    let (reader, output) = pipe()?;
    let console = PseudoConsole::create(spec.size, &input, &output)?;
    drop(input);
    let job = match spec.purpose {
        Purpose::Pane => None,
        Purpose::JobStep => Some(Job::create(false)?),
        Purpose::Connection => Some(Job::create(true)?),
    };
    let started = Launch {
        program: &program,
        args: &spec.args,
        folder: &spec.cwd,
        environment: &environment,
        streams: None,
        flags: 0,
    }
    .start(&Attributes {
        console: Some(&console),
        job: job.as_ref(),
        handles: &[],
    })?;
    console.release();
    let host = console.host();
    let tree = ProcessTree::new(job, &started, Some(console))?;
    let delivery = Arc::new(Delivery::default());
    let unread = uses_msys(&program).then(Arc::default);
    Ok(Spawned {
        console: Console {
            tree: tree.clone(),
            host,
            unread: unread.clone(),
        },
        reader: Reader {
            pipe: reader,
            delivery: Arc::clone(&delivery),
            unread: unread.clone(),
        },
        writer: Writer {
            pipe: writer,
            tree: tree.clone(),
            unread,
        },
        pid: started.pid,
        child: Child {
            process: started.process,
            output: Some((output, delivery)),
        },
        tree,
    })
}

/// Starts a program without a window, reading its output through a pipe; it ends with Rustle.
///
/// # Arguments
/// * `request` - The command line, folder and environment.
///
/// # Returns
/// The program, its output and its process tree.
///
/// # Errors
/// Returns an error when the command line is empty, names a program that may belong to Linux, or cannot start.
pub(crate) fn spawn_hidden(request: &Capture<'_>) -> io::Result<Hidden> {
    let (name, args) = request
        .argv
        .split_first()
        .ok_or(io::ErrorKind::InvalidInput)?;
    if may_start_linux(name) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("`{name}` may start Linux, so it needs a full path"),
        ));
    }
    let inherited = inherited_environment(request.clear_env);
    let environment = environment_block(&inherited, &[], request.env)?;
    let (program, args) =
        launch::hidden_command(Path::new(name), args, request.cwd, &inherited, request.env)?;
    let _launching = locked(&LAUNCHING);
    let (output, sink) = pipe()?;
    let nothing = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open("NUL")?;
    let (nothing, sink) = (inheritable(nothing)?, inheritable(sink)?);
    let job = Job::create(true)?;
    let started = Launch {
        program: &program,
        args: &args,
        folder: request.cwd,
        environment: &environment,
        streams: Some([
            nothing.as_raw_handle(),
            sink.as_raw_handle(),
            nothing.as_raw_handle(),
        ]),
        flags: CREATE_NO_WINDOW,
    }
    .start(&Attributes {
        console: None,
        job: Some(&job),
        handles: &[nothing.as_raw_handle(), sink.as_raw_handle()],
    })?;
    Ok(Hidden {
        output,
        tree: ProcessTree::new(Some(job), &started, None)?,
        child: Child {
            process: started.process,
            output: None,
        },
    })
}

/// Tells whether this Windows can pause a process tree.
///
/// # Returns
/// False when it lacks the functions, so `suspend` answers `Unsupported`.
pub fn can_pause() -> bool {
    job::can_pause()
}

/// Tells whether a process id still refers to a live process.
///
/// # Arguments
/// * `pid` - The process id to probe.
///
/// # Returns
/// True when the process exists and has not ended.
pub fn process_alive(pid: u32) -> bool {
    owned(unsafe { OpenProcess(SYNCHRONIZE, 0, pid) })
        .is_ok_and(|process| wait_status(&process, 0) == WAIT_TIMEOUT)
}

/// Tells whether a program's bare name may be the one that starts Linux.
///
/// # Arguments
/// * `name` - The program as asked for.
///
/// # Returns
/// True for `bash`, `sh` and `wsl` without a folder.
fn may_start_linux(name: &str) -> bool {
    let path = Path::new(name);
    let bare = path.components().count() == 1 && !path.has_root();
    bare && path.file_stem().is_some_and(|stem| {
        LINUX_LAUNCHERS
            .iter()
            .any(|launcher| stem.eq_ignore_ascii_case(launcher))
    })
}

/// Creates a one-way pipe whose ends no other program inherits.
///
/// # Returns
/// The end to read from and the end to write to.
///
/// # Errors
/// Returns the Windows error.
fn pipe() -> io::Result<(File, File)> {
    let (mut read, mut write): (HANDLE, HANDLE) = (ptr::null_mut(), ptr::null_mut());
    if unsafe { CreatePipe(&mut read, &mut write, ptr::null(), PIPE_BYTES) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((File::from(owned(read)?), File::from(owned(write)?)))
}

/// Waits until a pipe has something to read or its other end is closed.
///
/// # Arguments
/// * `pipe` - The pipe's reading end.
fn wait_for_data(pipe: &File) {
    let (mut nothing, mut count) = (0, 0);
    unsafe {
        ReadFile(
            pipe.as_raw_handle(),
            &mut nothing,
            0,
            &mut count,
            ptr::null_mut(),
        )
    };
}

/// Lets the next program inherit a file.
///
/// # Arguments
/// * `file` - The file.
///
/// # Returns
/// The same file.
///
/// # Errors
/// Returns the Windows error.
fn inheritable(file: File) -> io::Result<File> {
    let marked = unsafe {
        SetHandleInformation(
            file.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    };
    if marked == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}

/// Takes ownership of a handle a Windows call returned.
///
/// # Arguments
/// * `handle` - The handle, null when the call failed.
///
/// # Returns
/// The handle, closed on drop.
///
/// # Errors
/// Returns the last Windows error for a failed call.
fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// Ends one process at once.
///
/// # Arguments
/// * `process` - The process.
///
/// # Errors
/// Returns the Windows error; a process that has ended is not an error.
fn end(process: &OwnedHandle) -> io::Result<()> {
    let ended = wait(process, 0)
        || unsafe { TerminateProcess(process.as_raw_handle(), ENDED_BY_RUSTLE) } != 0;
    if ended {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Waits for a process to end.
///
/// # Arguments
/// * `process` - The process.
/// * `milliseconds` - How long to wait.
///
/// # Returns
/// True when it has ended.
fn wait(process: &OwnedHandle, milliseconds: u32) -> bool {
    wait_status(process, milliseconds) == WAIT_OBJECT_0
}

/// Waits for a process and gives Windows' answer.
///
/// # Arguments
/// * `process` - The process.
/// * `milliseconds` - How long to wait.
///
/// # Returns
/// `WAIT_OBJECT_0`, `WAIT_TIMEOUT` or `WAIT_FAILED`.
fn wait_status(process: &OwnedHandle, milliseconds: u32) -> u32 {
    unsafe { WaitForSingleObject(process.as_raw_handle(), milliseconds) }
}

/// Locks a value, recovering it after a panic in another thread.
///
/// # Arguments
/// * `value` - The value.
///
/// # Returns
/// The guard.
fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}
