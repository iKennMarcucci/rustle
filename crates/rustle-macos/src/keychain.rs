#![allow(unsafe_code, deprecated)]

use std::ffi::{CString, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};

use objc2_core_foundation::{
    CFArray, CFBoolean, CFData, CFDictionary, CFMutableDictionary, CFRetained, CFString, CFType,
};
use objc2_security::{
    SecItemAdd, SecItemCopyMatching, SecItemDelete, SecItemUpdate, SecKeychain, errSecAuthFailed,
    errSecDuplicateItem, errSecInteractionNotAllowed, errSecInvalidOwnerEdit, errSecItemNotFound,
    errSecNoDefaultKeychain, errSecNoSuchKeychain, errSecNotAvailable, errSecUserCanceled,
    kSecAttrAccount, kSecAttrLabel, kSecAttrService, kSecClass, kSecClassGenericPassword,
    kSecMatchLimit, kSecMatchLimitAll, kSecMatchLimitOne, kSecMatchSearchList,
    kSecReturnAttributes, kSecReturnData, kSecUseAuthenticationUI, kSecUseAuthenticationUIFail,
    kSecUseKeychain, kSecValueData,
};
use rustle_core::ports::SecretStore;
use rustle_core::secret::{KEYCHAIN_VARIABLE, Secret, SecretError, SecretId, Service};

const THROWAWAY_PASSWORD: &[u8] = b"rustle-throwaway-keychain";
const DUPLICATE_KEYCHAIN: i32 = -25296;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacKeychain {
    throwaway: Option<PathBuf>,
}

type Dictionary = CFRetained<CFMutableDictionary<CFString, CFType>>;

impl MacKeychain {
    /// Opens the user's default keychain, or the throwaway one `RUSTLE_KEYCHAIN` names.
    ///
    /// # Returns
    /// The store; nothing is touched until the first call.
    pub fn from_env() -> Self {
        match std::env::var_os(KEYCHAIN_VARIABLE).filter(|value| !value.is_empty()) {
            Some(path) => Self::throwaway(Path::new(&path)),
            None => Self::user(),
        }
    }

    /// Uses the user's default keychain, which may show the system access prompt.
    ///
    /// # Returns
    /// The store.
    pub fn user() -> Self {
        Self { throwaway: None }
    }

    /// Uses a throwaway keychain file, created on first use, with user interaction disabled.
    ///
    /// # Arguments
    /// * `path` - The keychain file.
    ///
    /// # Returns
    /// The store, scoped to that file only.
    pub fn throwaway(path: &Path) -> Self {
        Self {
            throwaway: Some(path.to_path_buf()),
        }
    }

    /// Tells whether this store is scoped to a throwaway keychain.
    ///
    /// # Returns
    /// The throwaway file, `None` for the user's keychain.
    pub fn throwaway_path(&self) -> Option<&Path> {
        self.throwaway.as_deref()
    }

    /// Tells whether these secrets are apart from the user's own.
    ///
    /// # Returns
    /// True for a throwaway keychain.
    pub fn is_separate(&self) -> bool {
        self.throwaway.is_some()
    }

    /// Opens the throwaway keychain when there is one.
    ///
    /// # Returns
    /// The unlocked keychain, `None` for the user's keychain.
    ///
    /// # Errors
    /// `Unavailable` when it cannot be created, opened or unlocked.
    fn scope(&self) -> Result<Option<CFRetained<SecKeychain>>, SecretError> {
        self.throwaway.as_deref().map(open_throwaway).transpose()
    }

    /// Builds the query that names one item, or every item of a service.
    ///
    /// # Arguments
    /// * `service` - The service.
    /// * `account` - The account, `None` for all of them.
    /// * `scope` - The throwaway keychain, if any.
    ///
    /// # Returns
    /// The query dictionary.
    fn query(service: Service, account: Option<&str>, scope: Option<&SecKeychain>) -> Dictionary {
        let query = item(service, account);
        if let Some(keychain) = scope {
            let list = CFArray::from_objects(&[keychain]);
            query.set(unsafe { kSecMatchSearchList }, &list);
            query.set(unsafe { kSecUseAuthenticationUI }, unsafe {
                kSecUseAuthenticationUIFail
            });
        }
        query
    }

    /// Lists the accounts stored under a service.
    ///
    /// # Arguments
    /// * `service` - The service.
    /// * `scope` - The throwaway keychain, if any.
    ///
    /// # Returns
    /// The account names.
    ///
    /// # Errors
    /// The keychain failure.
    fn accounts(service: Service, scope: Option<&SecKeychain>) -> Result<Vec<String>, SecretError> {
        let query = Self::query(service, None, scope);
        query.set(unsafe { kSecReturnAttributes }, CFBoolean::new(true));
        query.set(unsafe { kSecMatchLimit }, unsafe { kSecMatchLimitAll });
        let Some(found) = copy_matching(&query)? else {
            return Ok(Vec::new());
        };
        let Ok(list) = found.downcast::<CFArray>() else {
            return Err(SecretError::Failed(0));
        };
        let list = unsafe { list.cast_unchecked::<CFType>() };
        Ok(list
            .iter()
            .filter_map(|entry| entry.downcast::<CFDictionary>().ok())
            .filter_map(|entry| {
                let entry = unsafe { entry.cast_unchecked::<CFString, CFType>() };
                entry.get(unsafe { kSecAttrAccount })
            })
            .filter_map(|account| account.downcast::<CFString>().ok())
            .map(|account| account.to_string())
            .collect())
    }
}

impl SecretStore for MacKeychain {
    fn get(&self, id: &SecretId) -> Result<Option<Secret>, SecretError> {
        let scope = self.scope()?;
        let query = Self::query(id.service, Some(&id.account), scope.as_deref());
        query.set(unsafe { kSecReturnData }, CFBoolean::new(true));
        query.set(unsafe { kSecMatchLimit }, unsafe { kSecMatchLimitOne });
        let Some(found) = copy_matching(&query)? else {
            return Ok(None);
        };
        let Ok(data) = found.downcast::<CFData>() else {
            return Err(SecretError::Invalid);
        };
        Secret::new(data.to_vec())
            .map(Some)
            .map_err(|_| SecretError::Invalid)
    }

    fn exists(&self, id: &SecretId) -> Result<bool, SecretError> {
        let scope = self.scope()?;
        let query = Self::query(id.service, Some(&id.account), scope.as_deref());
        query.set(unsafe { kSecReturnAttributes }, CFBoolean::new(true));
        query.set(unsafe { kSecMatchLimit }, unsafe { kSecMatchLimitOne });
        copy_matching(&query).map(|found| found.is_some())
    }

    fn set(&self, id: &SecretId, secret: &Secret, label: &str) -> Result<(), SecretError> {
        let scope = self.scope()?;
        let data = CFData::from_bytes(secret.expose());
        let label = CFString::from_str(label);
        let attributes = item(id.service, Some(&id.account));
        attributes.set(unsafe { kSecValueData }, &data);
        attributes.set(unsafe { kSecAttrLabel }, &label);
        if let Some(keychain) = scope.as_deref() {
            attributes.set(unsafe { kSecUseKeychain }, keychain);
        }
        let status = unsafe { SecItemAdd(attributes.as_opaque(), ptr::null_mut()) };
        if status != errSecDuplicateItem {
            return checked(status);
        }
        let query = Self::query(id.service, Some(&id.account), scope.as_deref());
        let changes = CFMutableDictionary::<CFString, CFType>::with_capacity(2);
        changes.set(unsafe { kSecValueData }, &data);
        changes.set(unsafe { kSecAttrLabel }, &label);
        checked(unsafe { SecItemUpdate(query.as_opaque(), changes.as_opaque()) })
    }

    fn delete(&self, id: &SecretId) -> Result<bool, SecretError> {
        let scope = self.scope()?;
        let query = Self::query(id.service, Some(&id.account), scope.as_deref());
        match unsafe { SecItemDelete(query.as_opaque()) } {
            0 => Ok(true),
            status if status == errSecItemNotFound => Ok(false),
            status => Err(failure(status)),
        }
    }

    fn delete_all(&self, service: Service) -> Result<usize, SecretError> {
        let accounts = Self::accounts(service, self.scope()?.as_deref())?;
        let mut removed = 0;
        for account in accounts {
            let id = SecretId { service, account };
            if self.delete(&id)? {
                removed += 1;
            }
        }
        Ok(removed)
    }
}

/// Builds the attributes shared by every query and add: class, service and account.
///
/// # Arguments
/// * `service` - The service.
/// * `account` - The account, `None` for all of them.
///
/// # Returns
/// A mutable dictionary to extend.
fn item(service: Service, account: Option<&str>) -> Dictionary {
    let dictionary = CFMutableDictionary::<CFString, CFType>::with_capacity(8);
    dictionary.set(unsafe { kSecClass }, unsafe { kSecClassGenericPassword });
    dictionary.set(
        unsafe { kSecAttrService },
        &CFString::from_str(service.name()),
    );
    if let Some(account) = account {
        dictionary.set(unsafe { kSecAttrAccount }, &CFString::from_str(account));
    }
    dictionary
}

/// Runs a search and takes ownership of what it returns.
///
/// # Arguments
/// * `query` - The search.
///
/// # Returns
/// The result, `None` when nothing matched.
///
/// # Errors
/// The keychain failure.
fn copy_matching(query: &Dictionary) -> Result<Option<CFRetained<CFType>>, SecretError> {
    let mut result: *const CFType = ptr::null();
    let status = unsafe { SecItemCopyMatching(query.as_opaque(), &mut result) };
    if status == errSecItemNotFound {
        return Ok(None);
    }
    checked(status)?;
    Ok(NonNull::new(result.cast_mut()).map(|found| unsafe { CFRetained::from_raw(found) }))
}

/// Creates or opens a throwaway keychain, unlocks it and turns user interaction off.
///
/// # Arguments
/// * `path` - The keychain file.
///
/// # Returns
/// The unlocked keychain.
///
/// # Errors
/// `Unavailable` when the file cannot be created, opened or unlocked.
fn open_throwaway(path: &Path) -> Result<CFRetained<SecKeychain>, SecretError> {
    unsafe { SecKeychain::set_user_interaction_allowed(false) };
    let name = CString::new(path.as_os_str().as_bytes()).map_err(|_| SecretError::Unavailable)?;
    let name = NonNull::new(name.as_ptr().cast_mut()).ok_or(SecretError::Unavailable)?;
    let password = THROWAWAY_PASSWORD.as_ptr().cast::<c_void>();
    let length = THROWAWAY_PASSWORD.len() as u32;
    let mut keychain: *mut SecKeychain = ptr::null_mut();
    let mut status = if path.exists() {
        DUPLICATE_KEYCHAIN
    } else {
        unsafe {
            SecKeychain::create(
                name,
                length,
                password,
                false,
                None,
                NonNull::from(&mut keychain),
            )
        }
    };
    if status == DUPLICATE_KEYCHAIN {
        status = unsafe { SecKeychain::open(name, NonNull::from(&mut keychain)) };
    }
    if status != 0 {
        return Err(SecretError::Unavailable);
    }
    let keychain = NonNull::new(keychain)
        .map(|keychain| unsafe { CFRetained::from_raw(keychain) })
        .ok_or(SecretError::Unavailable)?;
    match unsafe { SecKeychain::unlock(Some(&keychain), length, password, true) } {
        0 => Ok(keychain),
        _ => Err(SecretError::Unavailable),
    }
}

/// Turns a status into a result.
///
/// # Arguments
/// * `status` - The `OSStatus`.
///
/// # Errors
/// The mapped failure for any status other than success.
fn checked(status: i32) -> Result<(), SecretError> {
    match status {
        0 => Ok(()),
        status => Err(failure(status)),
    }
}

/// Maps a failing status to the error the app understands.
///
/// # Arguments
/// * `status` - The `OSStatus`.
///
/// # Returns
/// `Denied`, `Unavailable` or `Failed` with the raw status.
fn failure(status: i32) -> SecretError {
    match status {
        status
            if [
                errSecUserCanceled,
                errSecAuthFailed,
                errSecInteractionNotAllowed,
                errSecInvalidOwnerEdit,
            ]
            .contains(&status) =>
        {
            SecretError::Denied
        }
        status
            if [
                errSecNoDefaultKeychain,
                errSecNotAvailable,
                errSecNoSuchKeychain,
            ]
            .contains(&status) =>
        {
            SecretError::Unavailable
        }
        status => SecretError::Failed(status),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use std::process::Command;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "rustle-keychain-{name}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_nanos())
                    .unwrap_or(0)
            ));
            let _ = std::fs::create_dir_all(&dir);
            Self(dir)
        }

        fn keychain(&self) -> PathBuf {
            self.0.join("test.keychain-db")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = Command::new("/usr/bin/security")
                .arg("delete-keychain")
                .arg(self.keychain())
                .output();
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn search_list() -> String {
        Command::new("/usr/bin/security")
            .args(["list-keychains", "-d", "user"])
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .unwrap_or_default()
    }

    fn secret(text: &str) -> Secret {
        Secret::from_text(text).unwrap()
    }

    #[test]
    fn round_trip_in_a_throwaway_keychain_leaves_the_search_list_alone() {
        let before = search_list();
        let scratch = Scratch::new("round");
        let store = MacKeychain::throwaway(&scratch.keychain());
        let id = SecretId::host("0123456789abcdef0123456789abcdef");
        assert_eq!(store.get(&id), Ok(None));
        assert_eq!(store.exists(&id), Ok(false));
        assert_eq!(store.set(&id, &secret("first"), "Rustle — web"), Ok(()));
        assert!(scratch.keychain().exists());
        assert_eq!(store.exists(&id), Ok(true));
        assert_eq!(store.get(&id), Ok(Some(secret("first"))));
        assert_eq!(store.set(&id, &secret("second"), "Rustle — web 2"), Ok(()));
        assert_eq!(store.get(&id), Ok(Some(secret("second"))));
        let label = Command::new("/usr/bin/security")
            .args([
                "find-generic-password",
                "-s",
                Service::Ssh.name(),
                "-a",
                &id.account,
            ])
            .arg(scratch.keychain())
            .output()
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .unwrap_or_default();
        assert!(
            label.contains("Rustle — web 2") || label.contains("Rustle \\342\\200\\224 web 2"),
            "{label}"
        );
        assert!(!label.contains("second"));
        let other = SecretId::job_variable("job", "TOKEN");
        assert_eq!(
            store.set(&other, &secret("x"), "Rustle — job · TOKEN"),
            Ok(())
        );
        assert_eq!(store.get(&other), Ok(Some(secret("x"))));
        assert_eq!(store.delete(&id), Ok(true));
        assert_eq!(store.delete(&id), Ok(false));
        assert_eq!(store.get(&id), Ok(None));
        assert_eq!(store.get(&other), Ok(Some(secret("x"))));
        assert_eq!(search_list(), before);
    }

    #[test]
    fn delete_all_removes_one_service_only() {
        let scratch = Scratch::new("all");
        let store = MacKeychain::throwaway(&scratch.keychain());
        for account in ["a", "b", "c"] {
            let id = SecretId::host(account);
            assert_eq!(store.set(&id, &secret(account), "Rustle"), Ok(()));
        }
        let job = SecretId::job_variable("j", "V");
        assert_eq!(store.set(&job, &secret("v"), "Rustle"), Ok(()));
        assert_eq!(store.delete_all(Service::Ssh), Ok(3));
        assert_eq!(store.delete_all(Service::Ssh), Ok(0));
        assert_eq!(store.exists(&job), Ok(true));
        assert_eq!(store.delete_all(Service::Jobs), Ok(1));
    }

    #[test]
    fn an_item_of_another_app_is_denied_without_a_prompt() {
        let scratch = Scratch::new("denied");
        let store = MacKeychain::throwaway(&scratch.keychain());
        let mine = SecretId::host("mine");
        assert_eq!(store.set(&mine, &secret("m"), "Rustle"), Ok(()));
        let added = Command::new("/usr/bin/security")
            .args([
                "add-generic-password",
                "-s",
                Service::Ssh.name(),
                "-a",
                "foreign",
                "-w",
                "foreign-value",
            ])
            .arg(scratch.keychain())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        assert!(added);
        let foreign = SecretId::host("foreign");
        assert_eq!(store.exists(&foreign), Ok(true));
        assert_eq!(store.get(&foreign), Err(SecretError::Denied));
        assert_eq!(store.delete(&foreign), Err(SecretError::Denied));
        assert_eq!(store.get(&mine), Ok(Some(secret("m"))));
    }

    #[test]
    fn values_the_app_cannot_use_are_invalid() {
        let scratch = Scratch::new("invalid");
        let store = MacKeychain::throwaway(&scratch.keychain());
        let id = SecretId::host("multi");
        assert_eq!(store.set(&id, &secret("seed"), "Rustle"), Ok(()));
        let updated = Command::new("/usr/bin/security")
            .args([
                "add-generic-password",
                "-U",
                "-A",
                "-s",
                Service::Ssh.name(),
                "-a",
                "lines",
                "-X",
                "610a62",
            ])
            .arg(scratch.keychain())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        assert!(updated);
        assert_eq!(
            store.get(&SecretId::host("lines")),
            Err(SecretError::Invalid)
        );
    }

    #[test]
    fn a_missing_folder_makes_the_keychain_unavailable() {
        let store =
            MacKeychain::throwaway(Path::new("/nonexistent-rustle-folder/test.keychain-db"));
        assert_eq!(
            store.get(&SecretId::host("x")),
            Err(SecretError::Unavailable)
        );
        assert_eq!(
            store.delete_all(Service::Ssh),
            Err(SecretError::Unavailable)
        );
    }

    #[test]
    fn statuses_map_to_the_errors_the_app_shows() {
        assert_eq!(failure(-128), SecretError::Denied);
        assert_eq!(failure(-25293), SecretError::Denied);
        assert_eq!(failure(-25308), SecretError::Denied);
        assert_eq!(failure(-25244), SecretError::Denied);
        assert_eq!(failure(-25307), SecretError::Unavailable);
        assert_eq!(failure(-25291), SecretError::Unavailable);
        assert_eq!(failure(-25294), SecretError::Unavailable);
        assert_eq!(failure(-34018), SecretError::Failed(-34018));
    }

    #[test]
    fn the_hook_picks_the_throwaway_file() {
        assert_eq!(MacKeychain::user().throwaway_path(), None);
        let store = MacKeychain::throwaway(Path::new("/tmp/x.keychain-db"));
        assert_eq!(
            store.throwaway_path(),
            Some(Path::new("/tmp/x.keychain-db"))
        );
        assert!(store.is_separate() && !MacKeychain::user().is_separate());
    }
}
