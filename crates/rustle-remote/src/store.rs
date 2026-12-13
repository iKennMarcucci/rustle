use std::fmt;

use crate::ids::HostUid;
use crate::model::Host;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostStoreError {
    Database(String),
    Corrupt(String),
    UnknownHost,
}

pub trait HostStore {
    /// Lists every saved host.
    ///
    /// # Returns
    /// The hosts, in no particular order.
    ///
    /// # Errors
    /// Returns the storage failure.
    fn hosts(&self) -> Result<Vec<Host>, HostStoreError>;

    /// Inserts a host or replaces the one with the same uid.
    ///
    /// # Arguments
    /// * `host` - The host.
    ///
    /// # Errors
    /// Returns the storage failure; nothing is changed then.
    fn save_host(&mut self, host: &Host) -> Result<(), HostStoreError>;

    /// Deletes a host and clears it as the jump host of the others.
    ///
    /// # Arguments
    /// * `uid` - The host.
    ///
    /// # Returns
    /// The hosts that used it as their jump host.
    ///
    /// # Errors
    /// `UnknownHost`, else the storage failure.
    fn delete_host(&mut self, uid: &HostUid) -> Result<Vec<HostUid>, HostStoreError>;
}

impl fmt::Display for HostStoreError {
    /// Describes the failure.
    ///
    /// # Arguments
    /// * `f` - The formatter.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostStoreError::Database(message) => write!(f, "host index failed: {message}"),
            HostStoreError::Corrupt(message) => write!(f, "stored host data is damaged: {message}"),
            HostStoreError::UnknownHost => write!(f, "unknown host"),
        }
    }
}

impl std::error::Error for HostStoreError {}
