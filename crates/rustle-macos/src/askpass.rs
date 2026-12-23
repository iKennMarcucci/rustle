use std::fs::{self, DirBuilder};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustle_remote::{AskpassListener, AskpassStream, run_helper};

use crate::peer::{Peer, current_uid, peer_closed, peer_of, process_exists, user_temp_dir};

const MAX_SOCKET_PATH: usize = 103;
const FALLBACK_ROOT: &str = "/tmp";
const SOCKET_NAME: &str = "s";
const PREFIX: &str = "rustle-";

#[derive(Debug)]
pub struct AskpassEndpoint {
    dir: PathBuf,
    socket: PathBuf,
    listener: UnixListener,
}

struct Client {
    stream: UnixStream,
    peer: Option<Peer>,
}

impl AskpassEndpoint {
    /// Binds the socket in a fresh private folder under the user's temp folder, or `/tmp`.
    ///
    /// # Arguments
    /// * `nonce` - Random text that makes the folder name unguessable.
    ///
    /// # Returns
    /// The listener.
    ///
    /// # Errors
    /// The I/O error, or `InvalidInput` when no folder gives a short enough path.
    pub fn bind(nonce: &str) -> io::Result<Self> {
        Self::bind_in(socket_roots(), nonce)
    }

    /// Binds the socket in a fresh private folder under the first root that fits.
    ///
    /// # Arguments
    /// * `roots` - Candidate parent folders, in order.
    /// * `nonce` - Random text that makes the folder name unguessable.
    ///
    /// # Returns
    /// The listener.
    ///
    /// # Errors
    /// The I/O error, or `InvalidInput` when no folder gives a short enough path.
    fn bind_in(roots: Vec<PathBuf>, nonce: &str) -> io::Result<Self> {
        let name = folder_name(current_uid(), std::process::id(), nonce);
        let Some(dir) = roots
            .into_iter()
            .map(|root| root.join(&name))
            .find(|dir| dir.join(SOCKET_NAME).as_os_str().len() <= MAX_SOCKET_PATH)
        else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        private_folder(&dir)?;
        let socket = dir.join(SOCKET_NAME);
        match UnixListener::bind(&socket) {
            Ok(listener) => Ok(Self {
                dir,
                socket,
                listener,
            }),
            Err(error) => {
                let _ = fs::remove_dir(&dir);
                Err(error)
            }
        }
    }

    /// Removes what exited Rustle processes of this user left behind.
    ///
    /// # Returns
    /// How many folders were removed.
    pub fn sweep() -> usize {
        sweep_stale(&socket_roots())
    }

    /// Returns the socket's path, given to the helper.
    ///
    /// # Returns
    /// The path.
    fn socket_path(&self) -> &Path {
        &self.socket
    }

    /// Waits for the next connection and reads who made it.
    ///
    /// # Returns
    /// The stream and its peer, or the credential error when the peer already left.
    ///
    /// # Errors
    /// The accept error, which means the listener is unusable.
    fn accept(&self) -> io::Result<(UnixStream, io::Result<Peer>)> {
        let (stream, _) = self.listener.accept()?;
        let peer = peer_of(&stream);
        Ok((stream, peer))
    }

    /// Connects to the socket once so a thread blocked in `accept` returns.
    fn wake(&self) {
        let _ = UnixStream::connect(&self.socket);
    }
}

impl AskpassListener for AskpassEndpoint {
    fn address(&self) -> &Path {
        self.socket_path()
    }

    fn accept(&self) -> io::Result<Box<dyn AskpassStream>> {
        let (stream, peer) = AskpassEndpoint::accept(self)?;
        Ok(Box::new(Client {
            stream,
            peer: peer.ok(),
        }))
    }

    fn wake(&self) {
        AskpassEndpoint::wake(self);
    }
}

impl Read for Client {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stream.read(buffer)
    }
}

impl Write for Client {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

impl AskpassStream for Client {
    fn peer(&self) -> Option<rustle_remote::Peer> {
        let peer = self.peer?;
        Some(rustle_remote::Peer {
            pid: u32::try_from(peer.pid).ok()?,
            same_user: peer.uid == current_uid(),
        })
    }

    fn set_read_limit(&mut self, limit: Option<Duration>) -> io::Result<()> {
        self.stream.set_read_timeout(limit)
    }

    fn peer_left(&self) -> bool {
        peer_closed(&self.stream)
    }
}

impl Drop for AskpassEndpoint {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
        let _ = fs::remove_dir(&self.dir);
    }
}

/// Lists where socket folders may live: the user's temp folder, then `/tmp`.
///
/// # Returns
/// The roots, in order.
fn socket_roots() -> Vec<PathBuf> {
    user_temp_dir()
        .into_iter()
        .chain([PathBuf::from(FALLBACK_ROOT)])
        .collect()
}

/// Answers ssh's askpass call through the running app when this process was started as its helper.
///
/// # Returns
/// The exit status to end with, `None` when this process is not a helper.
pub fn run_askpass_helper() -> Option<i32> {
    run_helper(|socket| UnixStream::connect(socket))
}

/// Removes the socket folders that exited Rustle processes of this user left behind.
///
/// # Arguments
/// * `roots` - The folders to look in.
///
/// # Returns
/// How many folders were removed.
fn sweep_stale(roots: &[PathBuf]) -> usize {
    let uid = current_uid();
    let own = format!("{PREFIX}{uid}-");
    roots
        .iter()
        .filter_map(|root| fs::read_dir(root).ok())
        .flatten()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let Some(rest) = name.to_str().and_then(|name| name.strip_prefix(&own)) else {
                return false;
            };
            let pid = rest
                .split('-')
                .next()
                .and_then(|pid| pid.parse::<i32>().ok());
            pid.is_some_and(|pid| pid != std::process::id() as i32 && !process_exists(pid))
        })
        .filter(|entry| {
            fs::symlink_metadata(entry.path()).is_ok_and(|meta| meta.is_dir() && meta.uid() == uid)
        })
        .filter(|entry| fs::remove_dir_all(entry.path()).is_ok())
        .count()
}

/// Names the socket folder of one Rustle process.
///
/// # Arguments
/// * `uid` - The user.
/// * `pid` - The process.
/// * `nonce` - Random text.
///
/// # Returns
/// `rustle-<uid>-<pid>-<nonce>`.
fn folder_name(uid: u32, pid: u32, nonce: &str) -> String {
    format!("{PREFIX}{uid}-{pid}-{nonce}")
}

/// Creates a folder that did not exist, readable by this user only, and checks it.
///
/// # Arguments
/// * `dir` - The folder.
///
/// # Errors
/// The I/O error, `AlreadyExists`, or `PermissionDenied` when it is not ours and private.
fn private_folder(dir: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    if meta.is_dir() && meta.uid() == current_uid() && meta.mode() & 0o777 == 0o700 {
        Ok(())
    } else {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rustle-sock-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_socket_lives_in_a_private_folder_removed_on_drop() {
        let root = scratch("bind");
        let listener = AskpassEndpoint::bind_in(vec![root.clone()], "abc").unwrap();
        let socket = listener.socket_path().to_path_buf();
        let dir = socket.parent().unwrap().to_path_buf();
        assert!(
            dir.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(&format!("rustle-{}-", current_uid()))
        );
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let mut client = UnixStream::connect(&socket).unwrap();
        client.write_all(b"hi").unwrap();
        let (mut stream, peer) = listener.accept().unwrap();
        let peer = peer.unwrap();
        assert_eq!(peer.pid, std::process::id() as i32);
        assert_eq!(peer.uid, current_uid());
        let mut read = [0u8; 2];
        stream.read_exact(&mut read).unwrap();
        assert_eq!(&read, b"hi");
        drop(listener);
        assert!(!socket.exists());
        assert!(!dir.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_root_too_deep_falls_back_to_the_next_one() {
        let root = scratch("deep");
        let deep = root.join("x".repeat(90));
        fs::create_dir_all(&deep).unwrap();
        let listener = AskpassEndpoint::bind_in(vec![deep.clone(), root.clone()], "n").unwrap();
        assert!(listener.socket_path().starts_with(&root));
        assert!(!listener.socket_path().starts_with(&deep));
        assert!(listener.socket_path().as_os_str().len() <= MAX_SOCKET_PATH);
        assert!(AskpassEndpoint::bind_in(vec![deep], "m").is_err());
        drop(listener);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_existing_folder_is_never_reused() {
        let root = scratch("exists");
        let name = folder_name(current_uid(), std::process::id(), "dup");
        fs::create_dir_all(root.join(&name)).unwrap();
        let error = AskpassEndpoint::bind_in(vec![root.clone()], "dup").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(root.join(&name).exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_real_roots_fit_and_wake_unblocks_accept() {
        let listener = AskpassEndpoint::bind("w").unwrap();
        assert!(listener.socket_path().as_os_str().len() <= MAX_SOCKET_PATH);
        listener.wake();
        let (_, peer) = listener.accept().unwrap();
        assert!(peer.is_err() || peer.is_ok_and(|peer| peer.pid == std::process::id() as i32));
    }

    #[test]
    fn sweep_removes_folders_of_exited_processes_only() {
        let root = scratch("sweep");
        let uid = current_uid();
        let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let dead = child.id();
        child.wait().unwrap();
        let stale = root.join(folder_name(uid, dead, "old"));
        let mine = root.join(folder_name(uid, std::process::id(), "live"));
        let other_user = root.join(folder_name(uid + 1, dead, "x"));
        let unrelated = root.join("rustle-notes");
        for dir in [&stale, &mine, &other_user, &unrelated] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(stale.join(SOCKET_NAME), b"").unwrap();
        assert_eq!(sweep_stale(std::slice::from_ref(&root)), 1);
        assert!(!stale.exists());
        assert!(mine.exists());
        assert!(other_user.exists());
        assert!(unrelated.exists());
        let _ = fs::remove_dir_all(&root);
    }
}
