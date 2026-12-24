use std::collections::BTreeMap;
use std::fmt;
use std::sync::Mutex;
use std::sync::atomic::{Ordering, compiler_fence};

use crate::i18n::Language;
use crate::platform::Platform;
use crate::ports::SecretStore;

pub const MAX_SECRET_BYTES: usize = 4096;
pub const MAX_CREDENTIAL_BYTES: usize = 2560;
pub const KEYCHAIN_VARIABLE: &str = "RUSTLE_KEYCHAIN";
const SERVICE_SSH: &str = "io.github.ikennmarcucci.Rustle.ssh";
const SERVICE_JOBS: &str = "io.github.ikennmarcucci.Rustle.jobs";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Service {
    Ssh,
    Jobs,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SecretId {
    pub service: Service,
    pub account: String,
}

pub struct Secret(Vec<u8>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretProblem {
    Empty,
    TooLong,
    TooLongForWindows,
    Multiline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretError {
    Denied,
    Unavailable,
    Invalid,
    Failed(i32),
}

impl Service {
    pub const ALL: [Service; 2] = [Service::Ssh, Service::Jobs];

    /// Returns the Keychain service name of this kind of secret.
    ///
    /// # Returns
    /// The reverse-DNS service string.
    pub fn name(self) -> &'static str {
        match self {
            Service::Ssh => SERVICE_SSH,
            Service::Jobs => SERVICE_JOBS,
        }
    }
}

impl SecretId {
    /// Names the password or passphrase of an SSH host.
    ///
    /// # Arguments
    /// * `host` - The host's uid in its text form.
    ///
    /// # Returns
    /// The id.
    pub fn host(host: &str) -> Self {
        Self {
            service: Service::Ssh,
            account: host.to_string(),
        }
    }

    /// Names the value of a job's secret variable.
    ///
    /// # Arguments
    /// * `job` - The job's uid in its text form.
    /// * `variable` - The variable's name.
    ///
    /// # Returns
    /// The id, with the account `<job>:<variable>`.
    pub fn job_variable(job: &str, variable: &str) -> Self {
        Self {
            service: Service::Jobs,
            account: format!("{job}:{variable}"),
        }
    }
}

impl Secret {
    /// Wraps a secret value after checking it can be handed to a program as one line.
    ///
    /// # Arguments
    /// * `bytes` - The value; may be empty, as a typed answer may.
    ///
    /// # Returns
    /// The secret.
    ///
    /// # Errors
    /// `TooLong` above 4096 bytes, `Multiline` with a line break or NUL; the bytes are wiped then.
    pub fn new(bytes: Vec<u8>) -> Result<Self, SecretProblem> {
        let secret = Self(bytes);
        match secret_problem(secret.expose()) {
            Some(problem @ (SecretProblem::TooLong | SecretProblem::Multiline)) => Err(problem),
            _ => Ok(secret),
        }
    }

    /// Wraps a typed text value.
    ///
    /// # Arguments
    /// * `text` - The value.
    ///
    /// # Returns
    /// The secret.
    ///
    /// # Errors
    /// The same as [`Secret::new`].
    pub fn from_text(text: &str) -> Result<Self, SecretProblem> {
        Self::new(text.as_bytes().to_vec())
    }

    /// Gives access to the value, for the one place that must hand it on.
    ///
    /// # Returns
    /// The bytes.
    pub fn expose(&self) -> &[u8] {
        &self.0
    }

    /// Tells whether the value is empty.
    ///
    /// # Returns
    /// True for an empty secret.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Clone for Secret {
    /// Copies the value into a new buffer that is wiped on its own drop.
    ///
    /// # Returns
    /// The copy.
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl PartialEq for Secret {
    /// Compares two values.
    ///
    /// # Arguments
    /// * `other` - The other secret.
    ///
    /// # Returns
    /// True when the bytes are equal.
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for Secret {}

impl fmt::Debug for Secret {
    /// Prints a placeholder, never the value.
    ///
    /// # Arguments
    /// * `f` - The formatter.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(••••)")
    }
}

impl Drop for Secret {
    /// Overwrites the value before the memory is released.
    fn drop(&mut self) {
        self.0.iter_mut().for_each(|byte| *byte = 0);
        std::hint::black_box(&mut self.0);
        compiler_fence(Ordering::SeqCst);
    }
}

/// Checks whether a value can be stored as a secret.
///
/// # Arguments
/// * `bytes` - The value.
///
/// # Returns
/// The problem, or `None` when it can be saved.
pub fn secret_problem(bytes: &[u8]) -> Option<SecretProblem> {
    if bytes.is_empty() {
        Some(SecretProblem::Empty)
    } else if bytes.len() > MAX_SECRET_BYTES {
        Some(SecretProblem::TooLong)
    } else if bytes.iter().any(|byte| matches!(byte, b'\n' | b'\r' | 0)) {
        Some(SecretProblem::Multiline)
    } else {
        None
    }
}

/// Checks whether the system can keep a value as a secret.
///
/// # Arguments
/// * `platform` - The system.
/// * `bytes` - The value.
///
/// # Returns
/// The problem, or `None` when it can be saved; Windows keeps shorter secrets than macOS.
pub fn saved_secret_problem(platform: Platform, bytes: &[u8]) -> Option<SecretProblem> {
    let too_long = platform == Platform::Windows && bytes.len() > MAX_CREDENTIAL_BYTES;
    secret_problem(bytes).or(too_long.then_some(SecretProblem::TooLongForWindows))
}

impl SecretProblem {
    /// Explains the problem to the user.
    ///
    /// # Arguments
    /// * `language` - The display language.
    ///
    /// # Returns
    /// One short sentence.
    pub fn message(self, language: Language) -> String {
        let (en, es) = match self {
            SecretProblem::Empty => ("Type the secret", "Escribe el secreto"),
            SecretProblem::TooLong => ("Use at most 4096 bytes", "Usa como máximo 4096 bytes"),
            SecretProblem::TooLongForWindows => (
                "Windows keeps secrets of at most 2560 bytes",
                "Windows guarda secretos de 2560 bytes como máximo",
            ),
            SecretProblem::Multiline => ("Use a single line", "Usa una sola línea"),
        };
        match language {
            Language::En => en.to_string(),
            Language::Es => es.to_string(),
        }
    }
}

impl SecretError {
    /// Explains the failure to the user.
    ///
    /// # Arguments
    /// * `platform` - The system the text is shown on.
    /// * `language` - The display language.
    ///
    /// # Returns
    /// One short sentence.
    pub fn message(self, platform: Platform, language: Language) -> String {
        let (the_store, start, store) = match platform {
            Platform::MacOs => ("the Keychain", "The Keychain", "Llavero"),
            Platform::Windows => (
                "Credential Manager",
                "Credential Manager",
                "Administrador de credenciales",
            ),
        };
        match (self, language) {
            (SecretError::Denied, Language::En) => format!("Access to {the_store} was denied"),
            (SecretError::Denied, Language::Es) => format!("Se negó el acceso al {store}"),
            (SecretError::Unavailable, Language::En) => format!("{start} is not available"),
            (SecretError::Unavailable, Language::Es) => format!("El {store} no está disponible"),
            (SecretError::Invalid, Language::En) => "The saved secret is damaged".into(),
            (SecretError::Invalid, Language::Es) => "El secreto guardado está dañado".into(),
            (SecretError::Failed(code), Language::En) => format!("{start} failed ({code})"),
            (SecretError::Failed(code), Language::Es) => format!("El {store} falló ({code})"),
        }
    }
}

impl fmt::Display for SecretError {
    /// Describes the failure in English, for logs.
    ///
    /// # Arguments
    /// * `f` - The formatter.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "secret store: {self:?}")
    }
}

impl std::error::Error for SecretError {}

#[derive(Default)]
pub struct MemorySecrets {
    items: Mutex<BTreeMap<SecretId, (Secret, String)>>,
    failure: Mutex<Option<SecretError>>,
}

impl MemorySecrets {
    /// Creates an empty in-memory store for tests.
    ///
    /// # Returns
    /// The store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes every later call fail with an error, or work again.
    ///
    /// # Arguments
    /// * `failure` - The error to return, or `None` to work normally.
    pub fn fail_with(&self, failure: Option<SecretError>) {
        *self
            .failure
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = failure;
    }

    /// Returns the label saved with an item.
    ///
    /// # Arguments
    /// * `id` - The item.
    ///
    /// # Returns
    /// The label, or `None` when there is no such item.
    pub fn label(&self, id: &SecretId) -> Option<String> {
        self.lock_items().get(id).map(|(_, label)| label.clone())
    }

    /// Counts the items of every service.
    ///
    /// # Returns
    /// The number of items.
    pub fn len(&self) -> usize {
        self.lock_items().len()
    }

    /// Tells whether no item is stored.
    ///
    /// # Returns
    /// True when empty.
    pub fn is_empty(&self) -> bool {
        self.lock_items().is_empty()
    }

    /// Locks the item map, recovering it after a panic in another test thread.
    ///
    /// # Returns
    /// The guard.
    fn lock_items(&self) -> std::sync::MutexGuard<'_, BTreeMap<SecretId, (Secret, String)>> {
        self.items
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Returns the configured failure.
    ///
    /// # Errors
    /// The failure set with [`MemorySecrets::fail_with`].
    fn check(&self) -> Result<(), SecretError> {
        match *self
            .failure
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
        {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl SecretStore for MemorySecrets {
    /// Reads a secret.
    ///
    /// # Arguments
    /// * `id` - The item.
    ///
    /// # Returns
    /// The value, or `None` when there is no such item.
    ///
    /// # Errors
    /// The configured failure.
    fn get(&self, id: &SecretId) -> Result<Option<Secret>, SecretError> {
        self.check()?;
        Ok(self.lock_items().get(id).map(|(secret, _)| secret.clone()))
    }

    /// Tells whether a secret exists.
    ///
    /// # Arguments
    /// * `id` - The item.
    ///
    /// # Returns
    /// True when it exists.
    ///
    /// # Errors
    /// The configured failure.
    fn exists(&self, id: &SecretId) -> Result<bool, SecretError> {
        self.check()?;
        Ok(self.lock_items().contains_key(id))
    }

    /// Writes or replaces a secret.
    ///
    /// # Arguments
    /// * `id` - The item.
    /// * `secret` - The value.
    /// * `label` - The name shown for the item.
    ///
    /// # Errors
    /// The configured failure.
    fn set(&self, id: &SecretId, secret: &Secret, label: &str) -> Result<(), SecretError> {
        self.check()?;
        self.lock_items()
            .insert(id.clone(), (secret.clone(), label.to_string()));
        Ok(())
    }

    /// Deletes a secret.
    ///
    /// # Arguments
    /// * `id` - The item.
    ///
    /// # Returns
    /// True when there was one.
    ///
    /// # Errors
    /// The configured failure.
    fn delete(&self, id: &SecretId) -> Result<bool, SecretError> {
        self.check()?;
        Ok(self.lock_items().remove(id).is_some())
    }

    /// Deletes every secret of a service.
    ///
    /// # Arguments
    /// * `service` - The service.
    ///
    /// # Returns
    /// How many were deleted.
    ///
    /// # Errors
    /// The configured failure.
    fn delete_all(&self, service: Service) -> Result<usize, SecretError> {
        self.check()?;
        let mut items = self.lock_items();
        let before = items.len();
        items.retain(|id, _| id.service != service);
        Ok(before - items.len())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn windows_saves_shorter_secrets_and_says_so() {
        let longest = vec![b'x'; MAX_CREDENTIAL_BYTES];
        let longer = vec![b'x'; MAX_CREDENTIAL_BYTES + 1];
        for platform in Platform::ALL {
            assert_eq!(saved_secret_problem(platform, &longest), None);
            assert_eq!(
                saved_secret_problem(platform, b""),
                Some(SecretProblem::Empty)
            );
        }
        assert_eq!(saved_secret_problem(Platform::MacOs, &longer), None);
        let problem = saved_secret_problem(Platform::Windows, &longer).unwrap();
        assert_eq!(problem, SecretProblem::TooLongForWindows);
        let limit = MAX_CREDENTIAL_BYTES.to_string();
        assert!(problem.message(Language::En).contains(&limit));
        assert!(problem.message(Language::Es).contains(&limit));
    }

    #[test]
    fn secrets_are_one_line_and_never_printed() {
        assert_eq!(secret_problem(b""), Some(SecretProblem::Empty));
        assert_eq!(secret_problem(b"a\nb"), Some(SecretProblem::Multiline));
        assert_eq!(secret_problem(b"a\0b"), Some(SecretProblem::Multiline));
        assert_eq!(secret_problem(b"a\rb"), Some(SecretProblem::Multiline));
        assert_eq!(
            secret_problem(&vec![b'x'; MAX_SECRET_BYTES + 1]),
            Some(SecretProblem::TooLong)
        );
        assert_eq!(secret_problem(&vec![b'x'; MAX_SECRET_BYTES]), None);
        assert!(Secret::new(Vec::new()).is_ok());
        assert_eq!(
            Secret::from_text("two\nlines").err(),
            Some(SecretProblem::Multiline)
        );
        let secret = Secret::from_text("hunter22").unwrap();
        assert_eq!(format!("{secret:?}"), "Secret(••••)");
        assert_eq!(secret.expose(), b"hunter22");
        assert_eq!(secret.clone(), secret);
    }

    #[test]
    fn ids_name_their_service_and_account() {
        let host = SecretId::host("ab");
        assert_eq!(host.service.name(), "io.github.ikennmarcucci.Rustle.ssh");
        assert_eq!(host.account, "ab");
        let job = SecretId::job_variable("cd", "token");
        assert_eq!(job.service.name(), "io.github.ikennmarcucci.Rustle.jobs");
        assert_eq!(job.account, "cd:token");
    }

    #[test]
    fn memory_store_keeps_labels_deletes_by_service_and_fails_on_demand() {
        let store = MemorySecrets::new();
        let host = SecretId::host("h1");
        let job = SecretId::job_variable("j1", "token");
        let secret = Secret::from_text("pw").unwrap();
        store.set(&host, &secret, "Rustle — web").unwrap();
        store.set(&job, &secret, "Rustle — deploy · token").unwrap();
        assert!(store.exists(&host).unwrap());
        assert_eq!(store.get(&host).unwrap(), Some(secret.clone()));
        assert_eq!(store.label(&host).as_deref(), Some("Rustle — web"));
        assert_eq!(store.delete_all(Service::Ssh).unwrap(), 1);
        assert!(!store.exists(&host).unwrap());
        assert_eq!(store.len(), 1);
        store.fail_with(Some(SecretError::Denied));
        assert_eq!(store.get(&job).err(), Some(SecretError::Denied));
        store.fail_with(None);
        assert!(store.delete(&job).unwrap());
        assert!(!store.delete(&job).unwrap());
        assert!(store.is_empty());
    }

    #[test]
    fn every_problem_and_error_has_a_message_in_both_languages() {
        for language in Language::ALL {
            for problem in [
                SecretProblem::Empty,
                SecretProblem::TooLong,
                SecretProblem::TooLongForWindows,
                SecretProblem::Multiline,
            ] {
                assert!(!problem.message(language).is_empty());
            }
            for error in [
                SecretError::Denied,
                SecretError::Unavailable,
                SecretError::Invalid,
                SecretError::Failed(-1),
            ] {
                assert!(!error.message(Platform::MacOs, language).is_empty());
            }
        }
        assert_ne!(
            SecretError::Denied.message(Platform::MacOs, Language::En),
            SecretError::Denied.message(Platform::MacOs, Language::Es)
        );
    }
}
