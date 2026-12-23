#![allow(unsafe_code)]

mod host;
mod job;
mod launch;

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use windows_sys::Win32::Foundation::{
    HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_SHARE_READ, FILE_SHARE_WRITE, FlushFileBuffers, SYNCHRONIZE,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetExitCodeProcess, INFINITE, OpenProcess, TerminateProcess,
    WaitForSingleObject,
};

use crate::{Capture, PtyHandle, PtySize, SpawnSpec};
use host::PseudoConsole;
use job::{Job, Paused};
use launch::{Attributes, Launch, Started, environment_block};

const PIPE_BYTES: u32 = 128 * 1024;
const CLOSE_GRACE_MS: u32 = 5_000;
const ENDED_BY_RUSTLE: u32 = 1;
const UNKNOWN_EXIT: i32 = -1;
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
    job: Job,
    leader: OwnedHandle,
    console: Mutex<Option<PseudoConsole>>,
    paused: Mutex<Vec<Paused>>,
}

pub(crate) struct Console {
    tree: ProcessTree,
    host: ConsoleHost,
}

pub(crate) struct Child {
    process: OwnedHandle,
    output: Option<File>,
}

pub(crate) struct Spawned {
    pub(crate) console: Console,
    pub(crate) reader: File,
    pub(crate) writer: File,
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
    /// * `job` - The job object the program is in.
    /// * `started` - The program.
    /// * `console` - Its pseudoconsole, if it has one.
    ///
    /// # Errors
    /// Returns the Windows error when the process handle cannot be duplicated.
    fn new(job: Job, started: &Started, console: Option<PseudoConsole>) -> io::Result<Self> {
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
    /// Returns `Unsupported` when this Windows cannot pause processes, else the Windows error.
    pub fn suspend(&self) -> io::Result<()> {
        self.0.job.pause(&mut locked(&self.0.paused))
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
    /// Returns the Windows error when the process handle cannot be duplicated.
    pub fn hang_up(&self) -> io::Result<()> {
        self.terminate()?;
        let leader = self.0.leader.try_clone()?;
        if wait(&leader, 0) {
            return Ok(());
        }
        thread::Builder::new()
            .name("rustle-pty-close".to_string())
            .spawn(move || {
                if !wait(&leader, CLOSE_GRACE_MS) {
                    unsafe { TerminateProcess(leader.as_raw_handle(), ENDED_BY_RUSTLE) };
                }
            })
            .map(|_| ())
    }

    /// Ends every process of the tree at once.
    ///
    /// # Errors
    /// Returns the Windows error; a tree that is gone is not an error.
    pub fn kill(&self) -> io::Result<()> {
        self.0.job.end(ENDED_BY_RUSTLE)
    }

    /// Tells whether the tree still has a process.
    ///
    /// # Returns
    /// True while one is left.
    pub fn alive(&self) -> bool {
        self.0.job.active()
    }

    /// Tells whether a process belongs to the tree.
    ///
    /// # Arguments
    /// * `pid` - The process.
    ///
    /// # Returns
    /// True when it is in the tree's job object.
    pub fn contains(&self, pid: u32) -> bool {
        self.0.job.contains(pid)
    }
}

impl Console {
    /// Applies a new grid size, which the host passes on to the programs.
    ///
    /// # Arguments
    /// * `size` - The new grid; the cell size has no use here.
    ///
    /// # Errors
    /// Returns the host's error; a console that is closed is not an error.
    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        match locked(&self.tree.0.console).as_ref() {
            Some(console) => console.resize(size),
            None => Ok(()),
        }
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        drop(locked(&self.tree.0.console).take());
    }
}

impl Child {
    /// Waits for the program to end and for its output to be read.
    ///
    /// # Returns
    /// Its exit code, negative for the codes Windows gives crashed programs, or -1 when unknown.
    pub(crate) fn wait(&mut self) -> i32 {
        if !wait(&self.process, INFINITE) {
            return UNKNOWN_EXIT;
        }
        if let Some(output) = self.output.take() {
            unsafe { FlushFileBuffers(output.as_raw_handle()) };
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

/// Starts a program on a new pseudoconsole, inside a job object of its own.
///
/// # Arguments
/// * `spec` - Program, arguments, environment, working directory and initial size.
///
/// # Returns
/// The console, both directions of its stream, the program and its process tree.
///
/// # Errors
/// Returns the Windows error when the console cannot be opened or the program cannot start.
pub(crate) fn spawn(spec: &SpawnSpec) -> io::Result<Spawned> {
    let inherited: Vec<(String, String)> = if spec.clear_env {
        Vec::new()
    } else {
        launch::own_environment()
    };
    let environment = environment_block(&inherited, &spec.env_remove, &spec.env)?;
    let program = launch::find_program(&spec.program, &spec.cwd, &inherited, &spec.env)?;
    let _launching = locked(&LAUNCHING);
    let (input, writer) = pipe()?;
    let (reader, output) = pipe()?;
    let console = PseudoConsole::create(spec.size, &input, &output)?;
    drop(input);
    let job = Job::create(false)?;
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
        job: &job,
        handles: &[],
    })?;
    console.release();
    let host = console.host();
    let tree = ProcessTree::new(job, &started, Some(console))?;
    Ok(Spawned {
        console: Console {
            tree: tree.clone(),
            host,
        },
        reader,
        writer,
        pid: started.pid,
        child: Child {
            process: started.process,
            output: Some(output),
        },
        tree,
    })
}

/// Starts a program without a window, reading its output through a pipe; it ends with Rustle.
///
/// # Arguments
/// * `request` - The command line, folder and extra environment.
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
    let inherited = launch::own_environment();
    let environment = environment_block(&inherited, &[], request.env)?;
    let program = launch::find_program(Path::new(name), request.cwd, &inherited, request.env)?;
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
        args,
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
        job: &job,
        handles: &[nothing.as_raw_handle(), sink.as_raw_handle()],
    })?;
    Ok(Hidden {
        output,
        tree: ProcessTree::new(job, &started, None)?,
        child: Child {
            process: started.process,
            output: None,
        },
    })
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
