use std::fs::File;
use std::io::{self, Read};

/// Draws fresh bytes from the system's random source.
///
/// # Returns
/// The bytes.
///
/// # Errors
/// Returns the I/O error when `/dev/urandom` cannot be read.
pub fn random_bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_differ() {
        assert_ne!(random_bytes::<16>().ok(), random_bytes::<16>().ok());
        assert!(random_bytes::<32>().is_ok_and(|bytes| bytes != [0; 32]));
    }
}
