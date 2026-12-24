use std::collections::HashSet;
use std::sync::Arc;

use futures::channel::oneshot;
use gpui::{App, Global, Task};
use rustle_core::format::keychain_label;
use rustle_core::i18n::{Text, text};
use rustle_core::ports::SecretStore;
use rustle_core::secret::{Secret, SecretError, SecretId};
use rustle_core::secret_worker::SecretWorker;
use rustle_remote::{
    ConfigHost, ConfigHosts, Host, HostStore, HostStoreError, HostUid, list_order,
};
use rustle_session::Library;
use rustle_store::SqliteStore;
use rustle_ui::state::UiExt;

use crate::jobs::center::Load;
use crate::platform::{PLATFORM, random_bytes};
use crate::recorder::Recorder;
use crate::remote::ssh_config::read_ssh_config;

type Reply<T> = oneshot::Receiver<Result<(Vec<Host>, T), HostStoreError>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretChange {
    Keep,
    Set(Secret),
    Remove,
}

pub struct Keychain(SecretWorker);

impl Global for Keychain {}

impl Keychain {
    /// Makes the Keychain worker reachable from the app.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `worker` - The worker that owns the Keychain adapter.
    pub fn install(cx: &mut App, worker: SecretWorker) {
        cx.set_global(Self(worker));
    }

    /// Returns a handle to the Keychain worker.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The worker, or `None` when none runs.
    pub fn worker(cx: &App) -> Option<SecretWorker> {
        cx.try_global::<Self>().map(|keychain| keychain.0.clone())
    }

    /// Queues work on the Keychain thread and returns its answer as a future.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `job` - The work, given the adapter.
    ///
    /// # Returns
    /// The pending answer, or `None` when no worker runs.
    pub fn ask<T: Send + 'static>(
        cx: &App,
        job: impl FnOnce(&dyn SecretStore) -> T + Send + 'static,
    ) -> Option<oneshot::Receiver<T>> {
        let worker = cx.try_global::<Self>()?;
        let (reply, answer) = oneshot::channel();
        worker
            .0
            .submit(move |store| {
                let _ = reply.send(job(store));
            })
            .then_some(answer)
    }
}

/// Applies a secret change for one host on the Keychain thread.
///
/// # Arguments
/// * `store` - The Keychain adapter.
/// * `uid` - The host.
/// * `name` - The host's name, for the item's label.
/// * `change` - Keep, set or remove.
///
/// # Returns
/// Whether a secret is stored for the host afterwards.
///
/// # Errors
/// Returns the Keychain's refusal or failure.
pub fn secret_step(
    store: &dyn SecretStore,
    uid: &HostUid,
    name: &str,
    change: &SecretChange,
) -> Result<bool, SecretError> {
    let id = SecretId::host(&uid.to_string());
    match change {
        SecretChange::Keep => store.exists(&id),
        SecretChange::Set(secret) => store.set(&id, secret, &keychain_label(name)).map(|()| true),
        SecretChange::Remove => store.delete(&id).map(|_| false),
    }
}

/// Lists which hosts have a stored secret, reading attributes only.
///
/// # Arguments
/// * `store` - The Keychain adapter.
/// * `uids` - The hosts whose method can hold a secret.
///
/// # Returns
/// The hosts with a secret, and the first Keychain error met.
pub fn stored_secrets(
    store: &dyn SecretStore,
    uids: &[HostUid],
) -> (HashSet<HostUid>, Option<SecretError>) {
    let mut stored = HashSet::new();
    let mut problem = None;
    for uid in uids {
        match store.exists(&SecretId::host(&uid.to_string())) {
            Ok(true) => {
                stored.insert(*uid);
            }
            Ok(false) => {}
            Err(error) => {
                problem.get_or_insert(error);
            }
        }
    }
    (stored, problem)
}

/// Deletes a host row, treating a host that is already gone as deleted.
///
/// # Arguments
/// * `store` - The host store.
/// * `uid` - The host.
///
/// # Returns
/// The hosts whose jump host was cleared.
///
/// # Errors
/// Returns the store's failure.
pub fn remove_host(
    store: &mut dyn HostStore,
    uid: &HostUid,
) -> Result<Vec<HostUid>, HostStoreError> {
    match store.delete_host(uid) {
        Err(HostStoreError::UnknownHost) => Ok(Vec::new()),
        other => other,
    }
}

/// Draws a new host id from the system random source.
///
/// # Returns
/// The id, or `None` when the random source cannot be read.
pub fn new_host_uid() -> Option<HostUid> {
    random_bytes().ok().map(HostUid::from_bytes)
}

#[derive(Debug, Clone, Default)]
pub struct HostCenter {
    hosts: Arc<[Host]>,
    stored: Arc<HashSet<HostUid>>,
    load: Load,
    keychain: Option<SecretError>,
    config: Arc<ConfigHosts>,
}

impl Global for HostCenter {}

impl HostCenter {
    /// Returns the saved hosts in list order.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The hosts, empty before the first load.
    pub fn hosts(cx: &App) -> Arc<[Host]> {
        cx.try_global::<Self>()
            .map(|center| Arc::clone(&center.hosts))
            .unwrap_or_default()
    }

    /// Finds a saved host.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `uid` - The host.
    ///
    /// # Returns
    /// A copy of the host, or `None`.
    pub fn host(cx: &App, uid: &HostUid) -> Option<Host> {
        Self::hosts(cx)
            .iter()
            .find(|host| host.uid == *uid)
            .cloned()
    }

    /// Tells whether a host has a secret in the Keychain, as last checked.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `uid` - The host.
    ///
    /// # Returns
    /// True when one is stored.
    pub fn stored(cx: &App, uid: &HostUid) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|center| center.stored.contains(uid))
    }

    /// Returns the state of the last load.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// Pending, ready or the failure.
    pub fn load(cx: &App) -> Load {
        cx.try_global::<Self>()
            .map(|center| center.load.clone())
            .unwrap_or_default()
    }

    /// Returns the Keychain error met by the last check, if any.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The error, or `None` when the Keychain answered.
    pub fn keychain_problem(cx: &App) -> Option<SecretError> {
        cx.try_global::<Self>().and_then(|center| center.keychain)
    }

    /// Returns the hosts of the user's ssh config, as last read.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The entries and read problems, empty before the first read.
    pub fn config(cx: &App) -> Arc<ConfigHosts> {
        cx.try_global::<Self>()
            .map(|center| Arc::clone(&center.config))
            .unwrap_or_default()
    }

    /// Finds an entry of the user's ssh config.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `alias` - The entry's alias.
    ///
    /// # Returns
    /// A copy of the entry, or `None`.
    pub fn config_host(cx: &App, alias: &str) -> Option<ConfigHost> {
        Self::config(cx)
            .hosts
            .iter()
            .find(|host| host.alias == alias)
            .cloned()
    }

    /// Re-reads the user's ssh config off the main thread, keeping the list when nothing changed.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn reload_config(cx: &mut App) {
        let read = cx.background_executor().spawn(async { read_ssh_config() });
        cx.spawn(async move |cx| {
            let config = read.await;
            cx.update(|cx| {
                if *Self::config(cx) != config {
                    Self::update(cx, |center| center.config = Arc::new(config));
                }
            });
        })
        .detach();
    }

    fn update(cx: &mut App, change: impl FnOnce(&mut Self)) {
        let mut center = cx.try_global::<Self>().cloned().unwrap_or_default();
        change(&mut center);
        cx.set_global(center);
    }

    fn set_hosts(cx: &mut App, mut hosts: Vec<Host>) {
        hosts.sort_by(list_order);
        Self::update(cx, |center| {
            center.hosts = hosts.into();
            center.load = Load::Ready;
        });
    }

    fn fail(cx: &mut App, message: String) {
        Self::update(cx, |center| center.load = Load::Failed(message));
    }

    /// Records whether a host has a stored secret after a write that succeeded.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `uid` - The host.
    /// * `stored` - True when one is stored now.
    pub fn mark(cx: &mut App, uid: HostUid, stored: bool) {
        Self::update(cx, |center| {
            let mut set = (*center.stored).clone();
            if stored {
                set.insert(uid);
            } else {
                set.remove(&uid);
            }
            center.stored = Arc::new(set);
            center.keychain = None;
        });
    }

    fn query<T: Send + 'static>(
        cx: &App,
        work: impl FnOnce(&mut SqliteStore) -> Result<T, HostStoreError> + Send + 'static,
    ) -> Option<Reply<T>> {
        let recorder = cx.try_global::<Recorder>()?;
        Some(recorder.query(move |library: &mut Library<SqliteStore>| {
            let store = library.store_mut();
            let value = work(store)?;
            Ok((store.hosts()?, value))
        }))
    }

    fn change<T: Send + 'static>(
        cx: &mut App,
        work: impl FnOnce(&mut SqliteStore) -> Result<T, HostStoreError> + Send + 'static,
    ) -> Task<Result<T, String>> {
        let reply = Self::query(cx, work);
        let language = cx.language();
        cx.spawn(async move |cx| {
            let Some(reply) = reply else {
                return Err(text(PLATFORM, language, Text::HostStoreUnavailable).to_string());
            };
            match reply.await {
                Ok(Ok((hosts, value))) => {
                    cx.update(|cx| Self::set_hosts(cx, hosts));
                    Ok(value)
                }
                Ok(Err(HostStoreError::UnknownHost)) => {
                    Err(text(PLATFORM, language, Text::HostGone).to_string())
                }
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err(text(PLATFORM, language, Text::HostStoreUnavailable).to_string()),
            }
        })
    }

    /// Re-reads the hosts, then which of them have a stored secret.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn reload(cx: &mut App) {
        let task = Self::change(cx, |_| Ok(()));
        cx.spawn(async move |cx| match task.await {
            Ok(()) => cx.update(Self::refresh_stored),
            Err(message) => cx.update(|cx| Self::fail(cx, message)),
        })
        .detach();
    }

    /// Checks, off the main thread, which hosts have a stored secret.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    fn refresh_stored(cx: &mut App) {
        let uids: Vec<HostUid> = Self::hosts(cx)
            .iter()
            .filter(|host| host.secret_kind().is_some())
            .map(|host| host.uid)
            .collect();
        let answer = Keychain::ask(cx, move |store| stored_secrets(store, &uids));
        cx.spawn(async move |cx| {
            let (stored, problem) = match answer {
                Some(answer) => answer
                    .await
                    .unwrap_or((HashSet::new(), Some(SecretError::Unavailable))),
                None => (HashSet::new(), Some(SecretError::Unavailable)),
            };
            cx.update(|cx| {
                Self::update(cx, |center| {
                    center.stored = Arc::new(stored);
                    center.keychain = problem;
                })
            });
        })
        .detach();
    }

    /// Saves a host row.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `host` - The host to insert or replace.
    ///
    /// # Returns
    /// A task that finishes once the list is reloaded.
    pub fn save(cx: &mut App, host: Host) -> Task<Result<(), String>> {
        Self::change(cx, move |store| store.save_host(&host))
    }

    /// Applies a secret change on the Keychain thread and records the outcome.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `host` - The host, for its id and label.
    /// * `change` - Keep, set or remove.
    ///
    /// # Returns
    /// A task that finishes when the Keychain answered.
    pub fn write_secret(
        cx: &mut App,
        host: &Host,
        change: SecretChange,
    ) -> Task<Result<(), SecretError>> {
        if change == SecretChange::Keep {
            return Task::ready(Ok(()));
        }
        let (uid, name) = (host.uid, host.name.clone());
        let answer = Keychain::ask(cx, move |store| secret_step(store, &uid, &name, &change));
        cx.spawn(async move |cx| {
            let stored = match answer {
                Some(answer) => answer.await.unwrap_or(Err(SecretError::Unavailable))?,
                None => return Err(SecretError::Unavailable),
            };
            cx.update(|cx| Self::mark(cx, uid, stored));
            Ok(())
        })
    }

    /// Deletes a host row after its secret is gone.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `uid` - The host.
    ///
    /// # Returns
    /// A task with the hosts whose jump host was cleared.
    pub fn delete(cx: &mut App, uid: HostUid) -> Task<Result<Vec<HostUid>, String>> {
        Self::change(cx, move |store| remove_host(store, &uid))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use rustle_core::secret::MemorySecrets;

    fn uid(byte: u8) -> HostUid {
        HostUid::from_bytes([byte; 16])
    }

    #[test]
    fn a_secret_step_sets_labels_and_removes() {
        let memory = MemorySecrets::new();
        let host = uid(1);
        let secret = Secret::from_text("pw").unwrap();
        let set = SecretChange::Set(secret.clone());
        assert_eq!(secret_step(&memory, &host, "Web", &set), Ok(true));
        let id = SecretId::host(&host.to_string());
        assert_eq!(memory.label(&id).as_deref(), Some("Rustle — Web"));
        assert_eq!(memory.get(&id), Ok(Some(secret)));
        assert_eq!(
            secret_step(&memory, &host, "Web", &SecretChange::Keep),
            Ok(true)
        );
        assert_eq!(
            secret_step(&memory, &host, "Web", &SecretChange::Remove),
            Ok(false)
        );
        assert!(memory.is_empty());
        assert_eq!(
            secret_step(&memory, &host, "Web", &SecretChange::Remove),
            Ok(false)
        );
    }

    #[test]
    fn a_refused_secret_step_changes_nothing() {
        let memory = MemorySecrets::new();
        let host = uid(2);
        let id = SecretId::host(&host.to_string());
        let old = Secret::from_text("old").unwrap();
        memory.set(&id, &old, "Rustle — Db").unwrap();
        for failure in [
            SecretError::Denied,
            SecretError::Unavailable,
            SecretError::Failed(-1),
        ] {
            memory.fail_with(Some(failure));
            let set = SecretChange::Set(Secret::from_text("new").unwrap());
            assert_eq!(secret_step(&memory, &host, "Db", &set), Err(failure));
            assert_eq!(
                secret_step(&memory, &host, "Db", &SecretChange::Remove),
                Err(failure)
            );
            memory.fail_with(None);
            assert_eq!(memory.get(&id), Ok(Some(old.clone())));
        }
    }

    #[test]
    fn the_stored_check_reports_hosts_and_the_first_error() {
        let memory = MemorySecrets::new();
        let (a, b) = (uid(3), uid(4));
        memory
            .set(
                &SecretId::host(&a.to_string()),
                &Secret::from_text("x").unwrap(),
                "Rustle — A",
            )
            .unwrap();
        let (stored, problem) = stored_secrets(&memory, &[a, b]);
        assert_eq!(stored, HashSet::from([a]));
        assert_eq!(problem, None);
        memory.fail_with(Some(SecretError::Unavailable));
        let (stored, problem) = stored_secrets(&memory, &[a, b]);
        assert!(stored.is_empty());
        assert_eq!(problem, Some(SecretError::Unavailable));
    }

    struct Rows(Vec<Host>, bool);

    impl HostStore for Rows {
        fn hosts(&self) -> Result<Vec<Host>, HostStoreError> {
            Ok(self.0.clone())
        }

        fn save_host(&mut self, host: &Host) -> Result<(), HostStoreError> {
            self.0.push(host.clone());
            Ok(())
        }

        fn delete_host(&mut self, uid: &HostUid) -> Result<Vec<HostUid>, HostStoreError> {
            if self.1 {
                return Err(HostStoreError::Database("locked".into()));
            }
            let before = self.0.len();
            self.0.retain(|host| host.uid != *uid);
            if before == self.0.len() {
                return Err(HostStoreError::UnknownHost);
            }
            Ok(Vec::new())
        }
    }

    #[test]
    fn removing_a_host_that_is_gone_counts_as_removed() {
        let mut rows = Rows(vec![Host::new(uid(5), "Web", "web", 0)], false);
        assert_eq!(remove_host(&mut rows, &uid(5)), Ok(Vec::new()));
        assert_eq!(remove_host(&mut rows, &uid(5)), Ok(Vec::new()));
        rows.1 = true;
        assert!(matches!(
            remove_host(&mut rows, &uid(6)),
            Err(HostStoreError::Database(_))
        ));
    }
}
