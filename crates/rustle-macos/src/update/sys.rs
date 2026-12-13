#![allow(unsafe_code)]

use std::ffi::CString;
use std::io;
use std::mem;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Turns a path into the form system calls take.
///
/// # Arguments
/// * `path` - The path.
///
/// # Errors
/// Returns `InvalidInput` when the path holds a NUL byte.
fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

/// Exchanges two paths in one atomic step.
///
/// # Arguments
/// * `left` - One path.
/// * `right` - The other; both must exist on the same volume.
///
/// # Errors
/// Returns the system error; `Unsupported` or `InvalidInput` when the volume cannot exchange.
pub fn exchange(left: &Path, right: &Path) -> io::Result<()> {
    let (left, right) = (c_path(left)?, c_path(right)?);
    let status = unsafe { libc::renamex_np(left.as_ptr(), right.as_ptr(), libc::RENAME_SWAP) };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Tells whether the current user may create entries in a folder.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Returns
/// True when the system grants write access.
pub fn writable(folder: &Path) -> bool {
    c_path(folder).is_ok_and(|folder| unsafe { libc::access(folder.as_ptr(), libc::W_OK) } == 0)
}

/// Tells whether a path lives on a volume mounted read-only.
///
/// # Arguments
/// * `path` - A path that exists.
///
/// # Returns
/// True for a read-only volume; false when it is writable or cannot be read.
pub fn on_read_only_volume(path: &Path) -> bool {
    let Ok(path) = c_path(path) else {
        return false;
    };
    let mut stats: libc::statfs = unsafe { mem::zeroed() };
    let status = unsafe { libc::statfs(path.as_ptr(), &mut stats) };
    status == 0 && stats.f_flags & (libc::MNT_RDONLY as u32) != 0
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn two_folders_trade_places() {
        let root = std::env::temp_dir().join(format!("rustle-exchange-{}", std::process::id()));
        let (left, right) = (root.join("left"), root.join("right"));
        fs::create_dir_all(&left).unwrap();
        fs::create_dir_all(&right).unwrap();
        fs::write(left.join("mark"), "left").unwrap();
        fs::write(right.join("mark"), "right").unwrap();
        exchange(&left, &right).unwrap();
        assert_eq!(fs::read_to_string(left.join("mark")).unwrap(), "right");
        assert_eq!(fs::read_to_string(right.join("mark")).unwrap(), "left");
        assert!(exchange(&left, &root.join("missing")).is_err());
        assert!(writable(&root));
        assert!(!writable(&root.join("missing")));
        assert!(!on_read_only_volume(&root));
        fs::remove_dir_all(&root).unwrap();
    }
}
