#![allow(unsafe_code)]

use std::ffi::{CStr, c_char};
use std::ptr;

const VERSION_KEY: &CStr = c"kern.osproductversion";
const TEXT_BYTES: usize = 256;

/// Returns this computer's network name.
///
/// # Returns
/// The name, `None` when the system does not report one.
pub fn host_name() -> Option<String> {
    let mut buffer = [0 as c_char; TEXT_BYTES];
    let status = unsafe { libc::gethostname(buffer.as_mut_ptr(), buffer.len() - 1) };
    (status == 0).then(|| text(&buffer)).flatten()
}

/// Names the system and its version, for crash reports.
///
/// # Returns
/// Text such as `macOS 14.5`, without a number when the system does not report one.
pub fn system_name() -> String {
    let mut buffer = [0 as c_char; TEXT_BYTES];
    let mut length = buffer.len() - 1;
    let status = unsafe {
        libc::sysctlbyname(
            VERSION_KEY.as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut length,
            ptr::null_mut(),
            0,
        )
    };
    match (status == 0).then(|| text(&buffer)).flatten() {
        Some(version) => format!("macOS {version}"),
        None => "macOS".to_string(),
    }
}

/// Reads the text a system call left in a buffer whose last byte it never touched.
///
/// # Arguments
/// * `buffer` - The buffer, which held only zeros before.
///
/// # Returns
/// The text, or `None` when it is empty or not UTF-8.
fn text(buffer: &[c_char; TEXT_BYTES]) -> Option<String> {
    let text = unsafe { CStr::from_ptr(buffer.as_ptr()) }.to_str().ok()?;
    (!text.is_empty()).then(|| text.to_string())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn the_computer_and_the_system_have_names() {
        let output = |program: &str, args: &[&str]| {
            let output = std::process::Command::new(program)
                .args(args)
                .output()
                .unwrap();
            String::from_utf8(output.stdout).unwrap().trim().to_string()
        };
        assert_eq!(host_name(), Some(output("/bin/hostname", &[])));
        let version = output("/usr/bin/sw_vers", &["-productVersion"]);
        assert_eq!(system_name(), format!("macOS {version}"));
    }
}
