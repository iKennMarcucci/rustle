use std::io::{self, Write};

const BEGIN: &[u8] = b"\x1eRUSTLE-ENV-BEGIN\x1e\n";
const END: &[u8] = b"\x1eRUSTLE-ENV-END\x1e\n";

/// Prints this process's environment in UTF-8 between markers, each `NAME=value` ending in NUL.
///
/// # Returns
/// The exit status: 0 when everything was written.
pub fn print() -> i32 {
    let mut out = BEGIN.to_vec();
    for (name, value) in std::env::vars_os() {
        out.extend_from_slice(name.to_string_lossy().as_bytes());
        out.push(b'=');
        out.extend_from_slice(value.to_string_lossy().as_bytes());
        out.push(0);
    }
    out.extend_from_slice(END);
    let mut stdout = io::stdout().lock();
    i32::from(
        stdout
            .write_all(&out)
            .and_then(|()| stdout.flush())
            .is_err(),
    )
}
