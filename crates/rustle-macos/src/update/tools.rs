use std::fs::DirBuilder;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

pub const CURL: &str = "/usr/bin/curl";
pub const CODESIGN: &str = "/usr/bin/codesign";
pub const HDIUTIL: &str = "/usr/bin/hdiutil";
pub const DITTO: &str = "/usr/bin/ditto";
pub const SHASUM: &str = "/usr/bin/shasum";
pub const PLUTIL: &str = "/usr/bin/plutil";
pub const OPEN: &str = "/usr/bin/open";
pub const SHELL: &str = "/bin/sh";
pub const BUNDLE_ID: &str = "io.github.ikennmarcucci.Rustle";
pub const APP_NAME: &str = "Rustle.app";
pub const BINARY: &str = "Contents/MacOS/rustle";

const PIN_LENGTH: usize = 40;
const PRIVATE_MODE: u32 = 0o700;
const POLL: Duration = Duration::from_millis(100);

/// Checks that a text is a certificate hash as the pin file writes it.
///
/// # Arguments
/// * `pin` - The text.
///
/// # Returns
/// True for 40 lowercase hexadecimal digits.
pub fn is_pin(pin: &str) -> bool {
    pin.len() == PIN_LENGTH
        && pin
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Writes the requirement a disk image signed with the pinned certificate meets.
///
/// # Arguments
/// * `pin` - The certificate's SHA-1 in lowercase hex.
///
/// # Returns
/// The `codesign -R` argument.
pub fn image_requirement(pin: &str) -> String {
    format!("-R=certificate leaf = H\"{pin}\"")
}

/// Writes the requirement Rustle's bundle signed with the pinned certificate meets.
///
/// # Arguments
/// * `pin` - The certificate's SHA-1 in lowercase hex.
///
/// # Returns
/// The `codesign -R` argument.
pub fn bundle_requirement(pin: &str) -> String {
    format!("-R=identifier \"{BUNDLE_ID}\" and certificate leaf = H\"{pin}\"")
}

/// Runs a tool to its end with no input, keeping what it printed.
///
/// # Arguments
/// * `command` - The tool and its arguments.
///
/// # Returns
/// Its exit status and output.
///
/// # Errors
/// Returns the error when the tool cannot start.
pub fn finish(command: &mut Command) -> io::Result<Output> {
    command.stdin(Stdio::null()).output()
}

/// Runs a tool that prints little, with no input, to its end or until it is told to stop.
///
/// # Arguments
/// * `command` - The tool and its arguments.
/// * `cancel` - Set to true to stop it.
///
/// # Returns
/// Its exit status and output, or `None` when it was stopped.
///
/// # Errors
/// Returns the error when the tool cannot start.
pub fn finish_unless(command: &mut Command, cancel: &AtomicBool) -> io::Result<Option<Output>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        if child.try_wait()?.is_some() {
            return child.wait_with_output().map(Some);
        }
        thread::sleep(POLL);
    }
}

/// Tells whether a tool ran and exited with success.
///
/// # Arguments
/// * `command` - The tool and its arguments.
///
/// # Returns
/// True only for a zero exit status.
pub fn succeeds(command: &mut Command) -> bool {
    finish(command).is_ok_and(|output| output.status.success())
}

/// Creates a folder only its owner can enter, with its parents.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Errors
/// Returns the I/O error.
pub fn private_dir(folder: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(PRIVATE_MODE)
        .create(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requirements_name_the_pinned_leaf() {
        let pin = "4db9561d5bacf98a5196ca05518f4ac2055dd312";
        assert!(is_pin(pin));
        assert!(!is_pin(&pin.to_uppercase()));
        assert!(!is_pin(&pin[1..]));
        assert!(!is_pin("\" or anchor apple"));
        assert_eq!(
            image_requirement(pin),
            "-R=certificate leaf = H\"4db9561d5bacf98a5196ca05518f4ac2055dd312\""
        );
        assert_eq!(
            bundle_requirement(pin),
            "-R=identifier \"io.github.ikennmarcucci.Rustle\" and certificate leaf = H\"4db9561d5bacf98a5196ca05518f4ac2055dd312\""
        );
    }
}
