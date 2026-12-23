#![allow(unsafe_code)]

use std::io;
use std::ptr;

use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};

/// Draws bytes from the system's cryptographic random source.
///
/// # Returns
/// The bytes.
///
/// # Errors
/// Returns an error when Windows cannot give random bytes.
pub fn random_bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    let length = u32::try_from(N).map_err(io::Error::other)?;
    let status = unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            bytes.as_mut_ptr(),
            length,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(io::Error::other(format!(
            "the random source failed with {status:#010x}"
        )));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn draws_differ_and_use_every_byte() {
        let draws: HashSet<[u8; 32]> = (0..64).map(|_| random_bytes().unwrap()).collect();
        assert_eq!(draws.len(), 64);
        for index in 0..32 {
            assert!(draws.iter().any(|draw| draw[index] != 0));
        }
    }
}
