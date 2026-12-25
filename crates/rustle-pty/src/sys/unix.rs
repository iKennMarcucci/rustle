#![allow(unsafe_code)]

use std::ffi::{CStr, OsString};
use std::fs::File;
use std::io::{self, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::ptr;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use crate::{Capture, Piece, PtySize, SpawnSpec};

const FALLBACK_SHELL: &str = "/bin/zsh";
const SIGNAL_EXIT_BASE: i32 = 128;
const PASSWD_BUFFER: usize = 4096;
const ENDING_SIGNALS: [libc::c_int; 3] = [libc::SIGHUP, libc::SIGTERM, libc::SIGKILL];
const SIGNAL_COUNT: libc::c_int = 32;
const MAX_DESCRIPTOR_SCAN: libc::rlim_t = 65_536;

#[derive(Debug, Clone)]
pub struct ProcessTree {
    group: libc::pid_t,
    terminal: Option<Arc<OwnedFd>>,
}

pub(crate) struct Console(OwnedFd);

pub(crate) struct Writer(File);

pub(crate) struct Child {
    process: std::process::Child,
    terminal: Option<OwnedFd>,
}

pub(crate) struct Spawned {
    pub(crate) console: Console,
    pub(crate) reader: File,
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

impl ProcessTree {
    /// Names the process group a program leads.
    ///
    /// # Arguments
    /// * `pid` - The process that leads the group.
    ///
    /// # Errors
    /// Returns an error when the id does not fit the system's type.
    pub fn of_leader(pid: u32) -> io::Result<Self> {
        let group = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
        Ok(Self {
            group,
            terminal: None,
        })
    }

    /// Stops every process of the tree until it is resumed.
    ///
    /// # Errors
    /// Returns the OS error; a tree that is gone is not an error.
    pub fn suspend(&self) -> io::Result<()> {
        self.signal(libc::SIGSTOP)
    }

    /// Continues every process of the tree.
    ///
    /// # Errors
    /// Returns the OS error; a tree that is gone is not an error.
    pub fn resume(&self) -> io::Result<()> {
        self.signal(libc::SIGCONT)
    }

    /// Asks every process of the tree to end.
    ///
    /// # Errors
    /// Returns the OS error; a tree that is gone is not an error.
    pub fn terminate(&self) -> io::Result<()> {
        self.signal(libc::SIGTERM)
    }

    /// Tells every process of the tree that its terminal is gone.
    ///
    /// # Errors
    /// Returns the OS error; a tree that is gone is not an error.
    pub fn hang_up(&self) -> io::Result<()> {
        self.signal(libc::SIGHUP)
    }

    /// Ends every process of the tree at once.
    ///
    /// # Errors
    /// Returns the OS error; a tree that is gone is not an error.
    pub fn kill(&self) -> io::Result<()> {
        self.signal(libc::SIGKILL)
    }

    /// Tells whether the tree still has a process.
    ///
    /// # Returns
    /// True while one is left.
    pub fn alive(&self) -> bool {
        signal_group(self.group, 0).is_ok()
    }

    /// Tells whether a process belongs to the tree.
    ///
    /// # Arguments
    /// * `pid` - The process.
    ///
    /// # Returns
    /// True when it is in the group.
    pub fn contains(&self, pid: u32) -> bool {
        libc::pid_t::try_from(pid).is_ok_and(|pid| unsafe { libc::getpgid(pid) } == self.group)
    }

    /// Sends a signal to every process of the tree.
    ///
    /// # Arguments
    /// * `signal` - The signal number.
    ///
    /// # Errors
    /// Returns the OS error; a group that is gone or holds no process it may signal is not an error.
    fn signal(&self, signal: libc::c_int) -> io::Result<()> {
        if ENDING_SIGNALS.contains(&signal) {
            self.release_output();
        }
        match signal_group(self.group, signal) {
            Err(error) if matches!(error.raw_os_error(), Some(libc::ESRCH | libc::EPERM)) => Ok(()),
            other => other,
        }
    }
}

impl ProcessTree {
    /// Lets go of output stopped with Control-S, which would keep a program that ends waiting for ever.
    fn release_output(&self) {
        if let Some(terminal) = &self.terminal {
            unsafe { libc::ioctl(terminal.as_raw_fd(), libc::TIOCSTART.into()) };
        }
    }
}

impl Console {
    /// Applies a new grid size, which delivers SIGWINCH to the foreground group.
    ///
    /// # Arguments
    /// * `size` - The new grid and cell size.
    ///
    /// # Returns
    /// False, because input never has to wait for a new size here.
    ///
    /// # Errors
    /// Returns the OS error from `ioctl`.
    pub(crate) fn resize(&self, size: PtySize) -> io::Result<bool> {
        set_window_size(self.0.as_raw_fd(), size).map(|()| false)
    }

    /// Does nothing, because no host keeps a screen of its own here.
    pub(crate) fn clear(&self) {}

    /// Does nothing, because a new size leaves the input queue alone here.
    pub(crate) fn typed(&self, _: &[u8]) {}

    /// Does nothing, because a new size leaves the input queue alone here.
    pub(crate) fn all_read(&self) {}

    /// Says no, because a new size leaves the input queue alone here.
    ///
    /// # Returns
    /// Always false.
    pub(crate) fn unread(&self) -> bool {
        false
    }

    /// Says no, because the kernel empties the input queue at the signal key itself, before the next key comes.
    ///
    /// # Returns
    /// Always false.
    pub(crate) fn flushes_at_signals(&self) -> bool {
        false
    }

    /// Tells whether a program reads whole lines without echo.
    ///
    /// # Returns
    /// True while it does; false when the terminal does not say.
    pub(crate) fn hides_input(&self) -> bool {
        let mut modes = MaybeUninit::<libc::termios>::uninit();
        let known = unsafe { libc::tcgetattr(self.0.as_raw_fd(), modes.as_mut_ptr()) } == 0;
        known
            && unsafe { modes.assume_init() }.c_lflag & (libc::ICANON | libc::ECHO) == libc::ICANON
    }

    /// Empties the terminal's input queue.
    pub(crate) fn drop_unread(&self) {
        unsafe { libc::tcflush(self.0.as_raw_fd(), libc::TCIFLUSH) };
    }
}

impl Writer {
    /// Writes what is queued in order until nobody can queue more.
    ///
    /// # Arguments
    /// * `queue` - The bytes.
    ///
    /// # Errors
    /// Returns the OS error when the terminal is gone.
    pub(crate) fn serve(mut self, queue: &Receiver<Piece>) -> io::Result<()> {
        for piece in queue {
            if let Piece::Bytes(bytes) = piece {
                self.0.write_all(&bytes)?;
            }
        }
        Ok(())
    }
}

impl Child {
    /// Waits for the program to end.
    ///
    /// # Returns
    /// Its exit code, 128 plus the signal that ended it, or -1 when neither is known.
    pub(crate) fn wait(&mut self) -> i32 {
        let code = self.process.wait().map_or(-1, exit_code);
        self.terminal = None;
        code
    }

    /// Looks whether the program has ended, without waiting.
    ///
    /// # Returns
    /// Its exit code as in `wait`, or `None` while it runs.
    ///
    /// # Errors
    /// Returns the OS error from `waitpid`.
    pub(crate) fn try_wait(&mut self) -> io::Result<Option<i32>> {
        Ok(self.process.try_wait()?.map(exit_code))
    }
}

/// Turns an exit status into the code a shell would report.
///
/// # Arguments
/// * `status` - The program's status.
///
/// # Returns
/// The exit code, 128 plus the signal, or -1.
fn exit_code(status: ExitStatus) -> i32 {
    status
        .code()
        .or_else(|| status.signal().map(|signal| SIGNAL_EXIT_BASE + signal))
        .unwrap_or(-1)
}

/// Starts a program on a new PTY as the leader of its own session, whose last output waits to be read.
///
/// # Arguments
/// * `spec` - Program, arguments, environment, working directory and initial size.
///
/// # Returns
/// The PTY, both directions of its stream, the program and its process tree.
///
/// # Errors
/// Returns the OS error when the PTY cannot be opened or the program cannot start.
pub(crate) fn spawn(spec: &SpawnSpec) -> io::Result<Spawned> {
    let (master, slave) = open_pty(spec.size)?;
    let held = slave.try_clone()?;
    let process = build_command(spec, slave)?.spawn()?;
    let pid = process.id();
    Ok(Spawned {
        reader: File::from(master.try_clone()?),
        writer: Writer(File::from(master.try_clone()?)),
        tree: ProcessTree {
            terminal: Some(Arc::new(master.try_clone()?)),
            ..ProcessTree::of_leader(pid)?
        },
        console: Console(master),
        child: Child {
            process,
            terminal: Some(held),
        },
        pid,
    })
}

/// Starts a program without a terminal, reading its output through a pipe.
///
/// # Arguments
/// * `request` - The command line, folder and environment.
///
/// # Returns
/// The program, its output and its process tree.
///
/// # Errors
/// Returns the OS error when the command line is empty or the program cannot start.
pub(crate) fn spawn_hidden(request: &Capture<'_>) -> io::Result<Hidden> {
    let (program, args) = request
        .argv
        .split_first()
        .ok_or(io::ErrorKind::InvalidInput)?;
    let mut command = Command::new(program);
    if request.clear_env {
        command.env_clear();
    }
    let mut child = command
        .args(args)
        .current_dir(request.cwd)
        .envs(request.env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    let output = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
    Ok(Hidden {
        output: File::from(OwnedFd::from(output)),
        tree: ProcessTree::of_leader(child.id())?,
        child: Child {
            process: child,
            terminal: None,
        },
    })
}

/// Builds the command that runs on the PTY slave.
///
/// # Arguments
/// * `spec` - The spawn specification.
/// * `slave` - The slave descriptor used as stdin, stdout and stderr.
///
/// # Returns
/// A command ready to spawn as a session leader owning the terminal.
///
/// # Errors
/// Returns the OS error when the slave descriptor cannot be duplicated.
fn build_command(spec: &SpawnSpec, slave: OwnedFd) -> io::Result<Command> {
    let mut command = Command::new(&spec.program);
    if let Some(argv0) = &spec.argv0 {
        command.arg0(argv0);
    }
    command.args(&spec.args).current_dir(&spec.cwd);
    if spec.clear_env {
        command.env_clear();
    }
    for key in &spec.env_remove {
        command.env_remove(key);
    }
    command.envs(spec.env.iter().map(|(key, value)| (key, value)));
    command
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    unsafe {
        command.pre_exec(child_setup);
    }
    Ok(command)
}

/// Converts a pixel or cell count to the 16-bit field of a `winsize`.
///
/// # Arguments
/// * `value` - The count to convert.
///
/// # Returns
/// The value clamped to `u16::MAX`.
fn clamp_u16(value: u32) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

/// Builds the kernel window size for a PTY size.
///
/// # Arguments
/// * `size` - Grid and cell dimensions.
///
/// # Returns
/// The `winsize` with rows, columns and pixel extents.
fn winsize(size: PtySize) -> libc::winsize {
    libc::winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: clamp_u16(u32::from(size.cols) * u32::from(size.cell_width)),
        ws_ypixel: clamp_u16(u32::from(size.rows) * u32::from(size.cell_height)),
    }
}

/// Turns a libc return code into an `io::Result`.
///
/// # Arguments
/// * `code` - The value returned by the libc call.
///
/// # Errors
/// Returns the last OS error when `code` is negative.
fn check(code: libc::c_int) -> io::Result<libc::c_int> {
    if code < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(code)
    }
}

/// Marks a descriptor close-on-exec.
///
/// # Arguments
/// * `fd` - The descriptor to mark.
///
/// # Errors
/// Returns the OS error from `fcntl`.
fn set_cloexec(fd: RawFd) -> io::Result<()> {
    let flags = check(unsafe { libc::fcntl(fd, libc::F_GETFD) })?;
    check(unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) })?;
    Ok(())
}

/// Opens a master/slave PTY pair with an initial window size.
///
/// # Arguments
/// * `size` - The initial grid and cell size.
///
/// # Returns
/// The master and slave descriptors, both close-on-exec.
///
/// # Errors
/// Returns the OS error from `openpty` or `fcntl`.
fn open_pty(size: PtySize) -> io::Result<(OwnedFd, OwnedFd)> {
    let mut master: RawFd = -1;
    let mut slave: RawFd = -1;
    let mut window = winsize(size);
    check(unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut window,
        )
    })?;
    let master = unsafe { OwnedFd::from_raw_fd(master) };
    let slave = unsafe { OwnedFd::from_raw_fd(slave) };
    set_cloexec(master.as_raw_fd())?;
    set_cloexec(slave.as_raw_fd())?;
    Ok((master, slave))
}

/// Applies a window size to a PTY, which signals SIGWINCH to its foreground group.
///
/// # Arguments
/// * `fd` - The master descriptor.
/// * `size` - The new grid and cell size.
///
/// # Errors
/// Returns the OS error from `ioctl`.
fn set_window_size(fd: RawFd, size: PtySize) -> io::Result<()> {
    let window = winsize(size);
    check(unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &window) })?;
    Ok(())
}

/// Prepares the forked child: new session, controlling terminal and default signal state.
///
/// # Errors
/// Returns the OS error from `setsid` or `ioctl`.
fn child_setup() -> io::Result<()> {
    check(unsafe { libc::setsid() })?;
    check(unsafe { libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY.into(), 0) })?;
    for signal in 1..SIGNAL_COUNT {
        if signal != libc::SIGKILL && signal != libc::SIGSTOP {
            unsafe { libc::signal(signal, libc::SIG_DFL) };
        }
    }
    let mut empty: libc::sigset_t = 0;
    unsafe {
        libc::sigemptyset(&mut empty);
        libc::sigprocmask(libc::SIG_SETMASK, &empty, ptr::null_mut());
    }
    close_inherited_descriptors();
    Ok(())
}

/// Marks every descriptor above stderr close-on-exec so the program inherits only stdio.
fn close_inherited_descriptors() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    let highest = if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } == 0 {
        limit.rlim_cur.min(MAX_DESCRIPTOR_SCAN)
    } else {
        MAX_DESCRIPTOR_SCAN
    };
    let highest = libc::c_int::try_from(highest).unwrap_or(libc::c_int::MAX);
    for fd in (libc::STDERR_FILENO + 1)..highest {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags >= 0 && flags & libc::FD_CLOEXEC == 0 {
            unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
        }
    }
}

/// Sends a signal to every process of a group.
///
/// # Arguments
/// * `group` - The process group id.
/// * `signal` - The signal number.
///
/// # Errors
/// Returns the OS error from `killpg`.
fn signal_group(group: i32, signal: libc::c_int) -> io::Result<()> {
    check(unsafe { libc::killpg(group, signal) })?;
    Ok(())
}

/// Tells whether a process tree can be paused.
///
/// # Returns
/// Always true: `SIGSTOP` reaches the whole group.
pub fn can_pause() -> bool {
    true
}

/// Tells whether a process exists and can be signaled.
///
/// # Arguments
/// * `pid` - The process id.
///
/// # Returns
/// True when `kill(pid, 0)` succeeds.
pub fn process_alive(pid: u32) -> bool {
    libc::pid_t::try_from(pid).is_ok_and(|pid| unsafe { libc::kill(pid, 0) } == 0)
}

/// Reads the current user's passwd entry.
///
/// # Returns
/// The login shell and home directory, or `None` when the entry is missing.
fn passwd_entry() -> Option<(PathBuf, PathBuf)> {
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0 as libc::c_char; PASSWD_BUFFER];
    let mut result: *mut libc::passwd = ptr::null_mut();
    let code = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut result,
        )
    };
    if code != 0 || result.is_null() || entry.pw_shell.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    let shell = unsafe { CStr::from_ptr(entry.pw_shell) }
        .to_bytes()
        .to_vec();
    let home = unsafe { CStr::from_ptr(entry.pw_dir) }.to_bytes().to_vec();
    Some((
        PathBuf::from(OsString::from_vec(shell)),
        PathBuf::from(OsString::from_vec(home)),
    ))
}

/// Returns the user's login shell from the passwd database.
///
/// # Returns
/// The shell path, or `/bin/zsh` when it is missing or not executable.
pub fn user_shell() -> PathBuf {
    passwd_entry()
        .map(|(shell, _)| shell)
        .filter(|shell| shell.is_absolute() && shell.exists())
        .unwrap_or_else(|| PathBuf::from(FALLBACK_SHELL))
}

/// Returns the user's home directory.
///
/// # Returns
/// `$HOME` when set, else the passwd entry, else `/`.
pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .or_else(|| passwd_entry().map(|(_, home)| home))
        .unwrap_or_else(|| PathBuf::from("/"))
}
