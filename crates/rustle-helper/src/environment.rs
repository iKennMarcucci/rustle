use std::io::{self, Write};

use rustle_windows::encode_environment;

/// Prints this process's environment for Rustle, which asked a shell to start this program.
///
/// # Returns
/// The exit status: 0 when everything was written.
pub fn print() -> i32 {
    let mut stdout = io::stdout().lock();
    i32::from(
        stdout
            .write_all(encode_environment().as_bytes())
            .and_then(|()| stdout.flush())
            .is_err(),
    )
}
