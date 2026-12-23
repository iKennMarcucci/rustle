#![allow(unsafe_code)]

use std::ffi::{CStr, c_char};
use std::io;
use std::mem;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_ANCESTRY: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    pub uid: u32,
    pub pid: i32,
}

/// Reads the user and the process on the other end of a local socket.
///
/// # Arguments
/// * `stream` - The accepted connection.
///
/// # Returns
/// The peer's effective uid and pid.
///
/// # Errors
/// The system error, or `InvalidData` for an unknown credential layout.
pub fn peer_of(stream: &UnixStream) -> io::Result<Peer> {
    let fd = stream.as_raw_fd();
    let mut credentials: libc::xucred = unsafe { mem::zeroed() };
    let mut length = mem::size_of::<libc::xucred>() as libc::socklen_t;
    let status = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERCRED,
            (&raw mut credentials).cast(),
            &mut length,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    if credentials.cr_version != libc::XUCRED_VERSION {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let mut pid: libc::pid_t = 0;
    let mut length = mem::size_of::<libc::pid_t>() as libc::socklen_t;
    let status = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut length,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Peer {
        uid: credentials.cr_uid,
        pid,
    })
}

/// Tells whether the other end of a local socket closed, without consuming anything.
///
/// # Arguments
/// * `stream` - The connection.
///
/// # Returns
/// True on end of file or an error other than "nothing to read yet".
pub fn peer_closed(stream: &UnixStream) -> bool {
    let mut byte = 0u8;
    let read = unsafe {
        libc::recv(
            stream.as_raw_fd(),
            (&raw mut byte).cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    match read {
        0 => true,
        read if read > 0 => false,
        _ => io::Error::last_os_error().kind() != io::ErrorKind::WouldBlock,
    }
}

/// Reads a process's parent.
///
/// # Arguments
/// * `pid` - The process.
///
/// # Returns
/// The parent pid, `None` when the process is gone or not readable.
pub fn parent_of(pid: i32) -> Option<i32> {
    process_info(pid).map(|info| info.pbi_ppid as i32)
}

/// Tells when this process was created.
///
/// # Returns
/// The moment, `None` when the system does not say.
pub fn process_started() -> Option<SystemTime> {
    let info = process_info(i32::try_from(std::process::id()).ok()?)?;
    let start =
        Duration::from_secs(info.pbi_start_tvsec) + Duration::from_micros(info.pbi_start_tvusec);
    UNIX_EPOCH.checked_add(start)
}

/// Reads what the system knows about a process.
///
/// # Arguments
/// * `pid` - The process.
///
/// # Returns
/// Its record, `None` when the process is gone or not readable.
fn process_info(pid: i32) -> Option<libc::proc_bsdinfo> {
    let mut info: libc::proc_bsdinfo = unsafe { mem::zeroed() };
    let size = mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let written =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (written == size).then_some(info)
}

/// Tells whether a process is a strict descendant of another within `MAX_ANCESTRY` steps.
///
/// # Arguments
/// * `pid` - The process to check.
/// * `ancestor` - The process it must descend from.
///
/// # Returns
/// True when a chain of parents leads from `pid` to `ancestor`.
pub fn descends_from(pid: i32, ancestor: i32) -> bool {
    let mut current = pid;
    for _ in 0..MAX_ANCESTRY {
        match parent_of(current) {
            Some(parent) if parent == ancestor => return true,
            Some(parent) if parent > 1 && parent != current => current = parent,
            _ => return false,
        }
    }
    false
}

/// Returns the effective user id of this process.
///
/// # Returns
/// The uid.
pub fn current_uid() -> u32 {
    unsafe { libc::geteuid() }
}

/// Tells whether a process exists, whoever owns it.
///
/// # Arguments
/// * `pid` - The process.
///
/// # Returns
/// False only when the system says there is no such process.
pub fn process_exists(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    let status = unsafe { libc::kill(pid, 0) };
    status == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// Returns this computer's network name.
///
/// # Returns
/// The name, `None` when the system does not report one.
pub fn host_name() -> Option<String> {
    let mut buffer = [0 as c_char; 256];
    let status = unsafe { libc::gethostname(buffer.as_mut_ptr(), buffer.len() - 1) };
    if status != 0 {
        return None;
    }
    let name = unsafe { CStr::from_ptr(buffer.as_ptr()) }.to_str().ok()?;
    (!name.is_empty()).then(|| name.to_string())
}

/// Returns the per-user temporary folder the system assigns, ignoring `TMPDIR`.
///
/// # Returns
/// The folder, `None` when the system does not report one.
pub fn user_temp_dir() -> Option<PathBuf> {
    let mut buffer = [0 as c_char; 1024];
    let written = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buffer.as_mut_ptr(),
            buffer.len(),
        )
    };
    if written == 0 || written > buffer.len() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(buffer.as_ptr()) };
    let path = PathBuf::from(text.to_str().ok()?);
    path.is_absolute().then_some(path)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use std::os::unix::net::UnixListener;
    use std::process::Command;

    #[test]
    fn a_socket_pair_reports_this_process() {
        let (left, _right) = UnixStream::pair().unwrap();
        let peer = peer_of(&left).unwrap();
        assert_eq!(peer.uid, current_uid());
        assert_eq!(peer.pid, std::process::id() as i32);
    }

    #[test]
    fn a_closed_peer_is_seen_without_reading() {
        use std::io::Write;
        let (left, mut right) = UnixStream::pair().unwrap();
        assert!(!peer_closed(&left));
        right.write_all(b"x").unwrap();
        assert!(!peer_closed(&left));
        drop(right);
        assert!(!peer_closed(&left));
        let (left, right) = UnixStream::pair().unwrap();
        drop(right);
        assert!(peer_closed(&left));
    }

    #[test]
    fn a_child_connecting_is_seen_with_its_pid_and_ancestry() {
        let dir = std::env::temp_dir().join(format!("rustle-peer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s");
        let listener = UnixListener::bind(&path).unwrap();
        let mut child = Command::new("/bin/sh")
            .arg("-c")
            .arg("/usr/bin/nc -U \"$0\" < /dev/null; true")
            .arg(&path)
            .spawn()
            .unwrap();
        let (stream, _) = listener.accept().unwrap();
        let peer = peer_of(&stream).unwrap();
        drop(stream);
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(peer.uid, current_uid());
        assert_ne!(peer.pid, std::process::id() as i32);
        let me = std::process::id() as i32;
        assert!(!descends_from(me, peer.pid));
    }

    #[test]
    fn ancestry_follows_parents_and_stops() {
        let me = std::process::id() as i32;
        let parent = parent_of(me).unwrap();
        assert!(descends_from(me, parent));
        assert!(!descends_from(parent, me));
        assert!(!descends_from(me, me));
        assert!(!descends_from(i32::MAX, me));
        let mut child = Command::new("/bin/sleep").arg("5").spawn().unwrap();
        let pid = child.id() as i32;
        assert!(descends_from(pid, me));
        assert!(descends_from(pid, parent));
        assert!(process_exists(pid));
        let _ = child.kill();
        let _ = child.wait();
        assert!(!process_exists(pid));
        assert!(process_exists(1));
        assert!(!process_exists(0));
    }

    #[test]
    fn this_process_started_a_moment_ago() {
        let age = process_started().unwrap().elapsed().unwrap();
        assert!(age < Duration::from_secs(600), "{age:?}");
    }

    #[test]
    fn the_user_temp_dir_is_private_and_ours() {
        use std::os::unix::fs::MetadataExt;
        let dir = user_temp_dir().unwrap();
        let meta = std::fs::metadata(&dir).unwrap();
        assert_eq!(meta.uid(), current_uid());
        assert_eq!(meta.mode() & 0o077, 0);
    }
}
