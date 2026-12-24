mod curl;
mod entry;
mod program;
mod release;
mod swap;
mod verify;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use rustle_update::{BundleFacts, BundleProbe, staging_path};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, ERROR_USER_MAPPED_FILE,
};

use crate::edition::{OFFICIAL_BUILD, UPDATES_ITSELF};
use crate::files::HELPER;
use crate::signature::SIGNATURE_SUFFIX;
use release::{CONSOLE_FOLDER, PROGRAM};

pub use curl::{Download, Feed};
pub use swap::Install;
pub use verify::Verify;

pub const INSTALL_COMMAND: &str = if OFFICIAL_BUILD {
    concat!(
        "irm https://raw.githubusercontent.com/iKennMarcucci/rustle/v",
        env!("CARGO_PKG_VERSION"),
        "/packaging/windows/install.ps1 | iex"
    )
} else {
    "start https://github.com/iKennMarcucci/rustle/releases"
};
const PATIENCE: Duration = Duration::from_millis(1500);
const PAUSE: Duration = Duration::from_millis(50);
const CHECK: &str = "check";

pub struct Probe {
    folder: Option<PathBuf>,
}

/// Names the detached signature that travels beside a file.
///
/// # Arguments
/// * `file` - The file.
///
/// # Returns
/// Its path with `.p7s` added.
pub fn signature_of(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(SIGNATURE_SUFFIX);
    PathBuf::from(name)
}

/// Tells whether an error means that another program holds a file.
///
/// # Arguments
/// * `error` - The error.
///
/// # Returns
/// True for what Windows answers about files that are open, locked or running.
fn is_held(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::ResourceBusy
        || matches!(
            error.raw_os_error().map(i32::cast_unsigned),
            Some(
                ERROR_ACCESS_DENIED
                    | ERROR_SHARING_VIOLATION
                    | ERROR_LOCK_VIOLATION
                    | ERROR_USER_MAPPED_FILE
            )
        )
}

/// Tries something again while another program holds a file it needs.
///
/// # Arguments
/// * `deadline` - When to give up.
/// * `action` - What to do.
///
/// # Errors
/// Returns the last I/O error.
fn until<T>(deadline: Instant, action: impl Fn() -> io::Result<T>) -> io::Result<T> {
    loop {
        match action() {
            Err(error) if is_held(&error) && Instant::now() < deadline => thread::sleep(PAUSE),
            outcome => return outcome,
        }
    }
}

/// Tries something again for a short while when another program holds a file it needs.
///
/// # Arguments
/// * `action` - What to do.
///
/// # Errors
/// Returns the last I/O error.
fn patiently<T>(action: impl Fn() -> io::Result<T>) -> io::Result<T> {
    until(Instant::now() + PATIENCE, action)
}

/// Removes a file or a folder but for what is in use, never following a link.
///
/// # Arguments
/// * `path` - What to remove; a missing path is fine.
fn clear(path: &Path) {
    let is_folder = fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    if !is_folder {
        let _ = fs::remove_file(path);
        return;
    }
    for entry in fs::read_dir(path).into_iter().flatten().flatten() {
        clear(&entry.path());
    }
    let _ = fs::remove_dir(path);
}

impl Probe {
    /// Makes a probe of the running copy.
    ///
    /// # Arguments
    /// * `_pin` - The certificate official builds are signed with.
    ///
    /// # Returns
    /// The probe.
    pub fn current(_pin: &str) -> Self {
        let program = std::env::current_exe().ok();
        Self {
            folder: program.and_then(|program| program.parent().map(Path::to_path_buf)),
        }
    }
}

/// Tries what a swap needs of a folder: new files, and a second name for one.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Returns
/// Whether a file could be written and whether the disk can give it that second name.
fn try_out(folder: &Path) -> (bool, bool) {
    let staging = staging_path(folder);
    let (first, second) = (
        staging.join(CHECK),
        staging.join(CHECK).with_extension("link"),
    );
    clear(&second);
    let writes = fs::create_dir_all(&staging).is_ok() && fs::write(&first, CHECK).is_ok();
    let links = writes && fs::hard_link(&first, &second).is_ok();
    clear(&second);
    clear(&first);
    let _ = fs::remove_dir(&staging);
    (writes, links)
}

impl BundleProbe for Probe {
    fn facts(&self) -> BundleFacts {
        let folder = self.folder.clone().filter(|folder| {
            [PROGRAM, HELPER, CONSOLE_FOLDER]
                .iter()
                .all(|name| folder.join(name).exists())
        });
        let (writes, links) = folder.as_deref().map(try_out).unwrap_or_default();
        BundleFacts {
            bundle: folder,
            read_only_volume: writes && !links,
            folder_writable: writes,
            official: UPDATES_ITSELF,
        }
    }
}

#[cfg(test)]
mod tests;
