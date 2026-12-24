#![allow(unsafe_code)]

use std::io;
use std::ptr;

use rustle_core::ports::SecretStore;
use rustle_core::secret::{KEYCHAIN_VARIABLE, Secret, SecretError, SecretId, Service};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, ERROR_NO_SUCH_LOGON_SESSION, ERROR_NOT_FOUND,
    FILETIME,
};
use windows_sys::Win32::Security::Credentials::{
    CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_MAX_USERNAME_LENGTH, CRED_PERSIST_LOCAL_MACHINE,
    CRED_PERSIST_SESSION, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredEnumerateW, CredFree,
    CredReadW, CredWriteW,
};

use crate::edition::{TEST_COPY, TEST_COPY_NAME};
use crate::text::{from_wide, wide};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretVault {
    prefix: Option<String>,
}

struct Credential(*mut CREDENTIALW);

struct CredentialList {
    entries: *mut *mut CREDENTIALW,
    count: usize,
}

impl SecretVault {
    /// Opens Credential Manager, with the name prefix `RUSTLE_KEYCHAIN` gives when it is set or the test copy's own.
    ///
    /// # Returns
    /// The store; nothing is touched until the first call.
    pub fn from_env() -> Self {
        Self {
            prefix: std::env::var(KEYCHAIN_VARIABLE)
                .ok()
                .filter(|prefix| !prefix.is_empty())
                .or_else(|| TEST_COPY.then(|| format!("{TEST_COPY_NAME}/"))),
        }
    }

    /// Tells whether these credentials are apart from the user's own.
    ///
    /// # Returns
    /// True when their names have a prefix.
    pub fn is_separate(&self) -> bool {
        self.prefix.is_some()
    }

    /// Keeps credentials apart under a name prefix and only until the user signs out.
    ///
    /// # Arguments
    /// * `prefix` - What every credential name starts with.
    ///
    /// # Returns
    /// The store.
    pub fn throwaway(prefix: &str) -> Self {
        Self {
            prefix: Some(prefix.to_string()),
        }
    }

    /// Builds the name of one credential, or the start of every name of a service.
    ///
    /// # Arguments
    /// * `service` - The service.
    /// * `account` - The account, or `*` for all of them.
    ///
    /// # Returns
    /// The name Windows stores the credential under.
    fn target(&self, service: Service, account: &str) -> String {
        let prefix = self.prefix.as_deref().unwrap_or_default();
        format!("{prefix}{}/{account}", service.name())
    }

    /// Reads one credential.
    ///
    /// # Arguments
    /// * `id` - The item.
    ///
    /// # Returns
    /// The credential, or `None` when there is none.
    ///
    /// # Errors
    /// `Denied`, `Unavailable` or `Failed`.
    fn read(&self, id: &SecretId) -> Result<Option<Credential>, SecretError> {
        let name = wide(self.target(id.service, &id.account));
        let mut found = ptr::null_mut();
        let read = unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) };
        if read != 0 {
            return Ok(Some(Credential(found)));
        }
        match last_failure() {
            None => Ok(None),
            Some(error) => Err(error),
        }
    }

    /// Lists the names of every credential of a service.
    ///
    /// # Arguments
    /// * `service` - The service.
    ///
    /// # Returns
    /// The names Windows stores them under.
    ///
    /// # Errors
    /// `Denied`, `Unavailable` or `Failed`.
    fn targets(&self, service: Service) -> Result<Vec<Vec<u16>>, SecretError> {
        let filter = wide(self.target(service, "*"));
        let mut count = 0;
        let mut entries = ptr::null_mut();
        if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut entries) } == 0 {
            return last_failure().map_or(Ok(Vec::new()), Err);
        }
        let list = CredentialList {
            entries,
            count: usize::try_from(count).unwrap_or(0),
        };
        let entries = unsafe { std::slice::from_raw_parts(list.entries, list.count) };
        Ok(entries
            .iter()
            .filter(|entry| unsafe { (***entry).Type } == CRED_TYPE_GENERIC)
            .map(|entry| wide(unsafe { from_wide((**entry).TargetName) }))
            .collect())
    }
}

impl SecretStore for SecretVault {
    fn get(&self, id: &SecretId) -> Result<Option<Secret>, SecretError> {
        let Some(credential) = self.read(id)? else {
            return Ok(None);
        };
        Secret::new(credential.value().to_vec())
            .map(Some)
            .map_err(|_| SecretError::Invalid)
    }

    fn exists(&self, id: &SecretId) -> Result<bool, SecretError> {
        self.read(id).map(|found| found.is_some())
    }

    fn set(&self, id: &SecretId, secret: &Secret, label: &str) -> Result<(), SecretError> {
        let value = secret.expose();
        let size = u32::try_from(value.len())
            .ok()
            .filter(|size| *size <= CRED_MAX_CREDENTIAL_BLOB_SIZE)
            .ok_or(SecretError::Failed(ERROR_INVALID_PARAMETER as i32))?;
        let mut name = wide(self.target(id.service, &id.account));
        let shown: String = label
            .chars()
            .take(CRED_MAX_USERNAME_LENGTH as usize / 2 - 1)
            .collect();
        let mut user = wide(shown);
        let credential = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            Comment: ptr::null_mut(),
            LastWritten: FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            },
            CredentialBlobSize: size,
            CredentialBlob: value.as_ptr().cast_mut(),
            Persist: if self.prefix.is_some() {
                CRED_PERSIST_SESSION
            } else {
                CRED_PERSIST_LOCAL_MACHINE
            },
            AttributeCount: 0,
            Attributes: ptr::null_mut(),
            TargetAlias: ptr::null_mut(),
            UserName: user.as_mut_ptr(),
        };
        if unsafe { CredWriteW(&credential, 0) } != 0 {
            return Ok(());
        }
        Err(last_failure().unwrap_or(SecretError::Failed(ERROR_NOT_FOUND as i32)))
    }

    fn delete(&self, id: &SecretId) -> Result<bool, SecretError> {
        remove(&wide(self.target(id.service, &id.account)))
    }

    fn delete_all(&self, service: Service) -> Result<usize, SecretError> {
        let mut removed = 0;
        for name in self.targets(service)? {
            if remove(&name)? {
                removed += 1;
            }
        }
        Ok(removed)
    }
}

impl Credential {
    /// Returns the stored value.
    ///
    /// # Returns
    /// The bytes, which are wiped when the credential is dropped.
    fn value(&self) -> &[u8] {
        let (start, size) = unsafe { ((*self.0).CredentialBlob, (*self.0).CredentialBlobSize) };
        if start.is_null() {
            return &[];
        }
        unsafe { std::slice::from_raw_parts(start, usize::try_from(size).unwrap_or(0)) }
    }
}

impl Drop for Credential {
    fn drop(&mut self) {
        let value = self.value();
        let start = value.as_ptr().cast_mut();
        for index in 0..value.len() {
            unsafe { start.add(index).write_volatile(0) };
        }
        unsafe { CredFree(self.0.cast()) };
    }
}

impl Drop for CredentialList {
    fn drop(&mut self) {
        unsafe { CredFree(self.entries.cast()) };
    }
}

/// Deletes one credential.
///
/// # Arguments
/// * `name` - The NUL-terminated name Windows stores it under.
///
/// # Returns
/// True when there was one.
///
/// # Errors
/// `Denied`, `Unavailable` or `Failed`.
fn remove(name: &[u16]) -> Result<bool, SecretError> {
    if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
        return Ok(true);
    }
    last_failure().map_or(Ok(false), Err)
}

/// Turns the last Windows error into the port's error.
///
/// # Returns
/// `None` when there is no such credential, else what went wrong.
fn last_failure() -> Option<SecretError> {
    let code = io::Error::last_os_error().raw_os_error().unwrap_or(0);
    match u32::try_from(code).unwrap_or(0) {
        ERROR_NOT_FOUND => None,
        ERROR_NO_SUCH_LOGON_SESSION => Some(SecretError::Unavailable),
        ERROR_ACCESS_DENIED => Some(SecretError::Denied),
        _ => Some(SecretError::Failed(code)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(SecretVault);

    impl Scratch {
        fn new(tag: &str) -> Self {
            Self(SecretVault::throwaway(&format!(
                "RustleTest-{tag}-{}:",
                std::process::id()
            )))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            for service in Service::ALL {
                let _ = self.0.delete_all(service);
            }
        }
    }

    fn secret(text: &str) -> Secret {
        Secret::from_text(text).unwrap()
    }

    #[test]
    fn secrets_are_written_replaced_read_and_deleted() {
        let vault = Scratch::new("cycle");
        let id = SecretId::host("0f".repeat(16).as_str());
        assert_eq!(vault.0.get(&id), Ok(None));
        assert_eq!(vault.0.exists(&id), Ok(false));
        vault
            .0
            .set(&id, &secret("contraseña 🔑"), "Servidor")
            .unwrap();
        assert_eq!(vault.0.get(&id), Ok(Some(secret("contraseña 🔑"))));
        assert_eq!(vault.0.exists(&id), Ok(true));
        vault.0.set(&id, &secret("two"), "Servidor").unwrap();
        assert_eq!(vault.0.get(&id), Ok(Some(secret("two"))));
        assert_eq!(vault.0.delete(&id), Ok(true));
        assert_eq!(vault.0.delete(&id), Ok(false));
        assert_eq!(vault.0.get(&id), Ok(None));
    }

    #[test]
    fn deleting_a_service_leaves_the_other_one_and_other_prefixes() {
        let vault = Scratch::new("all");
        let other = Scratch::new("all-other");
        for name in ["a", "b", "c"] {
            let id = SecretId::job_variable("job", name);
            vault.0.set(&id, &secret(name), "Job").unwrap();
        }
        let host = SecretId::host("h");
        vault.0.set(&host, &secret("pw"), "Host").unwrap();
        let foreign = SecretId::job_variable("job", "a");
        other.0.set(&foreign, &secret("keep"), "Job").unwrap();
        assert_eq!(vault.0.delete_all(Service::Jobs), Ok(3));
        assert_eq!(vault.0.delete_all(Service::Jobs), Ok(0));
        assert_eq!(vault.0.exists(&host), Ok(true));
        assert_eq!(other.0.get(&foreign), Ok(Some(secret("keep"))));
    }

    #[test]
    fn the_size_limit_is_2560_bytes_and_a_longer_value_changes_nothing() {
        let vault = Scratch::new("size");
        let id = SecretId::host("size");
        let largest = secret(&"x".repeat(2560));
        vault.0.set(&id, &largest, &"n".repeat(600)).unwrap();
        assert_eq!(vault.0.get(&id), Ok(Some(largest.clone())));
        assert_eq!(
            vault.0.set(&id, &secret(&"y".repeat(2561)), "Host"),
            Err(SecretError::Failed(87))
        );
        assert_eq!(vault.0.get(&id), Ok(Some(largest)));
    }

    #[test]
    fn names_that_differ_only_in_case_are_the_same_credential() {
        let vault = Scratch::new("case");
        let lower = SecretId::job_variable("job", "token");
        let upper = SecretId::job_variable("job", "TOKEN");
        vault.0.set(&lower, &secret("one"), "Job").unwrap();
        assert_eq!(vault.0.get(&upper), Ok(Some(secret("one"))));
    }
}
