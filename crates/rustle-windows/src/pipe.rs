use std::io;
use std::path::Path;

use rustle_remote::{AskpassListener, AskpassStream};

pub struct AskpassEndpoint;

impl AskpassEndpoint {
    /// Would open the pipe ssh's helpers ask through, which this version does not have.
    ///
    /// # Arguments
    /// * `_nonce` - What would make its name unique.
    ///
    /// # Errors
    /// Always returns `Unsupported`.
    pub fn bind(_nonce: &str) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Removes what earlier runs left; a pipe leaves nothing.
    ///
    /// # Returns
    /// Always 0.
    pub fn sweep() -> usize {
        0
    }
}

impl AskpassListener for AskpassEndpoint {
    fn address(&self) -> &Path {
        Path::new("")
    }

    fn accept(&self) -> io::Result<Box<dyn AskpassStream>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn wake(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_no_askpass_pipe_yet() {
        let refused = AskpassEndpoint::bind("00").err().unwrap();
        assert_eq!(refused.kind(), io::ErrorKind::Unsupported);
        assert_eq!(AskpassEndpoint::sweep(), 0);
        let accepted = AskpassEndpoint.accept().err().unwrap();
        assert_eq!(accepted.kind(), io::ErrorKind::Unsupported);
    }
}
