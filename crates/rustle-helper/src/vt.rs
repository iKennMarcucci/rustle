use std::io::{self, Write};

use rustle_windows::enable_vt_output;

const MARKER_START: &str = "RUSTLE_D";
const MARKER_END: &str = "RUSTLE_E";

/// Turns VT output back on for the console this program shares with the shell.
///
/// # Arguments
/// * `code` - The last command's exit code, for Command Prompt, which cannot print its end marker without VT output.
///
/// # Returns
/// The same code, so the shell keeps it; without one, 0 when VT output is on.
pub fn turn_on(code: Option<&str>) -> i32 {
    let turned_on = enable_vt_output();
    let Some(code) = code.and_then(|code| code.parse::<i32>().ok()) else {
        return i32::from(turned_on.is_err());
    };
    let part = |name: &str| std::env::var(name).unwrap_or_default();
    let mut stdout = io::stdout().lock();
    let _ = write!(stdout, "{}{code}{}", part(MARKER_START), part(MARKER_END));
    let _ = stdout.flush();
    code
}
