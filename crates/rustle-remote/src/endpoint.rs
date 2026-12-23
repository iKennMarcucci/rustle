use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    pub pid: u32,
    pub same_user: bool,
}

pub trait AskpassStream: Read + Write + Send {
    /// Returns who is on the other side, as the system reported it when the connection was accepted.
    ///
    /// # Returns
    /// The process and whether it runs as this user, `None` when the system could not tell.
    fn peer(&self) -> Option<Peer>;

    /// Limits how long a read waits for bytes.
    ///
    /// # Arguments
    /// * `limit` - The longest wait, or `None` to wait forever.
    ///
    /// # Errors
    /// Returns the I/O error when the limit cannot be set.
    fn set_read_limit(&mut self, limit: Option<Duration>) -> io::Result<()>;

    /// Tells whether the other side left, without consuming anything.
    ///
    /// # Returns
    /// True once the connection is closed or broken.
    fn peer_left(&self) -> bool;
}

pub trait AskpassListener: Send + Sync {
    /// Returns the address given to the helper.
    ///
    /// # Returns
    /// A socket path or a pipe name.
    fn address(&self) -> &Path;

    /// Waits for the next helper.
    ///
    /// # Returns
    /// The connection.
    ///
    /// # Errors
    /// Returns the I/O error when nothing could be accepted.
    fn accept(&self) -> io::Result<Box<dyn AskpassStream>>;

    /// Makes a thread blocked in `accept` return.
    fn wake(&self);
}
