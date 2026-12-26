mod capture;
mod sys;

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread;

pub use capture::{Capture, capture};
pub use sys::*;

const READ_BUFFER: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtySize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Pane,
    JobStep,
    Connection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnSpec {
    pub purpose: Purpose,
    pub program: PathBuf,
    pub argv0: Option<String>,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    pub clear_env: bool,
    pub size: PtySize,
}

pub type OutputCallback = Box<dyn FnMut(&[u8], &PtyWriter) + Send>;
pub type ClosedCallback = Box<dyn FnOnce() + Send>;
pub type ExitCallback = Box<dyn FnOnce(i32) + Send>;

pub struct PtyCallbacks {
    pub output: OutputCallback,
    pub closed: ClosedCallback,
    pub exited: ExitCallback,
}

pub(crate) enum Piece {
    Bytes(Vec<u8>),
    Resized,
}

#[derive(Clone)]
pub struct PtyWriter(Sender<Piece>);

impl PtyWriter {
    /// Queues bytes for the PTY; writes happen in order on the writer thread.
    ///
    /// # Arguments
    /// * `bytes` - The bytes to send to the program.
    ///
    /// # Returns
    /// False when the writer thread has stopped.
    pub fn write(&self, bytes: Vec<u8>) -> bool {
        bytes.is_empty() || self.0.send(Piece::Bytes(bytes)).is_ok()
    }
}

pub struct PtyHandle {
    console: Console,
    pid: u32,
    tree: ProcessTree,
    writer: PtyWriter,
    exited: Arc<AtomicBool>,
}

impl PtyHandle {
    /// Spawns a program on a new PTY and starts its reader, writer and waiter threads.
    ///
    /// # Arguments
    /// * `spec` - What it is for, program, arguments, environment, working directory and initial size.
    /// * `callbacks` - Receivers for output, end of output and exit status.
    ///
    /// # Returns
    /// A handle that writes to the PTY, resizes it and hangs it up on drop.
    ///
    /// # Errors
    /// Returns the OS error when the PTY cannot be opened or the program cannot start.
    pub fn spawn(spec: SpawnSpec, callbacks: PtyCallbacks) -> io::Result<Self> {
        let Spawned {
            console,
            mut reader,
            writer: sink,
            mut child,
            pid,
            tree,
        } = sys::spawn(&spec)?;
        let exited = Arc::new(AtomicBool::new(false));
        let (input, queue) = mpsc::channel();
        let writer = PtyWriter(input);
        let reply_writer = writer.clone();
        let PtyCallbacks {
            mut output,
            closed,
            exited: on_exit,
        } = callbacks;

        spawn_thread("rustle-pty-read", move || {
            let mut buffer = vec![0u8; READ_BUFFER];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => output(&buffer[..count], &reply_writer),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            closed();
        })?;

        spawn_thread("rustle-pty-write", move || {
            let _ = sink.serve(&queue);
        })?;

        let exited_flag = Arc::clone(&exited);
        spawn_thread("rustle-pty-wait", move || {
            let code = child.wait();
            exited_flag.store(true, Ordering::SeqCst);
            on_exit(code);
        })?;

        Ok(Self {
            console,
            pid,
            tree,
            writer,
            exited,
        })
    }

    /// Queues bytes for the PTY; writes happen in order on the writer thread.
    ///
    /// # Arguments
    /// * `bytes` - The bytes to send to the program.
    ///
    /// # Returns
    /// False when the writer thread has stopped.
    pub fn write(&self, bytes: Vec<u8>) -> bool {
        self.console.typed(&bytes);
        self.writer.write(bytes)
    }

    /// Notes that the program said it has read all input, as a shell does when it starts a line.
    pub fn all_read(&self) {
        self.console.all_read();
    }

    /// Tells whether the program may not have read everything yet and would lose it with a new size.
    ///
    /// # Returns
    /// True until an MSYS2 program answered the last input and went quiet, never for others.
    pub fn unread(&self) -> bool {
        self.console.unread()
    }

    /// Tells whether a key that sends a signal takes the keys right behind it along, even if they come a moment later.
    ///
    /// # Returns
    /// True for an MSYS2 program, whose runtime empties the console when it finds such a key.
    pub fn flushes_at_signals(&self) -> bool {
        self.console.flushes_at_signals()
    }

    /// Applies a new grid size and tells the program about it.
    ///
    /// # Arguments
    /// * `size` - The new grid and cell size.
    ///
    /// # Errors
    /// Returns the OS error when the terminal refuses the size.
    pub fn resize(&self, size: PtySize) -> io::Result<()> {
        if self.console.resize(size)? {
            let _ = self.writer.0.send(Piece::Resized);
        }
        Ok(())
    }

    /// Clears a screen that a console host keeps besides Rustle's, all but the cursor's row, which goes to the top.
    pub fn clear(&self) {
        self.console.clear();
    }

    /// Tells whether a program is reading a line without showing it, as password questions do.
    ///
    /// # Returns
    /// True while typed text stays hidden and could be left unread.
    pub fn hides_input(&self) -> bool {
        self.console.hides_input()
    }

    /// Drops the typed text that no program has read, such as half a password for a question that gave up.
    pub fn drop_unread(&self) {
        self.console.drop_unread();
    }

    /// Returns the process id of the spawned program.
    ///
    /// # Returns
    /// The pid.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Returns every process the spawned program started or joined, itself included.
    ///
    /// # Returns
    /// The tree, which outlives the program while it has other processes.
    pub fn tree(&self) -> &ProcessTree {
        &self.tree
    }

    /// Tells whether the spawned program has exited.
    ///
    /// # Returns
    /// True once the waiter thread has reaped it.
    pub fn has_exited(&self) -> bool {
        self.exited.load(Ordering::SeqCst)
    }
}

impl Drop for PtyHandle {
    fn drop(&mut self) {
        if !self.has_exited() {
            let _ = self.tree.hang_up();
        }
    }
}

/// Starts a named thread.
///
/// # Arguments
/// * `name` - Thread name shown in debuggers and crash logs.
/// * `body` - The thread body.
///
/// # Errors
/// Returns the OS error when the thread cannot be created.
fn spawn_thread(name: &str, body: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new()
        .name(name.to_string())
        .spawn(body)
        .map(|_| ())
}

/// Builds the `argv[0]` that makes a shell start as a login shell.
///
/// # Arguments
/// * `shell` - Path of the shell binary.
///
/// # Returns
/// The file name prefixed with a dash, such as `-zsh`.
pub fn login_argv0(shell: &Path) -> String {
    let name = shell
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "sh".to_string());
    format!("-{name}")
}
