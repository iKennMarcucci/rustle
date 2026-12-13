use std::io;
use std::sync::mpsc;
use std::thread;

use rustle_core::ports::SecretStore;

type Job = Box<dyn FnOnce(&dyn SecretStore) + Send>;

#[derive(Debug, Clone)]
pub struct SecretWorker {
    sender: mpsc::Sender<Job>,
}

impl SecretWorker {
    /// Starts the thread that owns the store; calls run there, one at a time, in order.
    ///
    /// # Arguments
    /// * `store` - The secret store, which may block on the system access prompt.
    ///
    /// # Returns
    /// The handle; the thread ends when every handle is dropped.
    ///
    /// # Errors
    /// The error when the thread cannot be started.
    pub fn start(store: Box<dyn SecretStore + Send>) -> io::Result<Self> {
        let (sender, receiver) = mpsc::channel::<Job>();
        thread::Builder::new()
            .name("rustle-keychain".to_string())
            .spawn(move || {
                for job in receiver {
                    job(store.as_ref());
                }
            })?;
        Ok(Self { sender })
    }

    /// Queues work on the store without waiting for it.
    ///
    /// # Arguments
    /// * `job` - The work.
    ///
    /// # Returns
    /// False when the worker is gone.
    pub fn submit(&self, job: impl FnOnce(&dyn SecretStore) + Send + 'static) -> bool {
        self.sender.send(Box::new(job)).is_ok()
    }

    /// Runs work on the store and waits for its result.
    ///
    /// # Arguments
    /// * `job` - The work.
    ///
    /// # Returns
    /// Its result, `None` when the worker is gone.
    pub fn call<T: Send + 'static>(
        &self,
        job: impl FnOnce(&dyn SecretStore) -> T + Send + 'static,
    ) -> Option<T> {
        let (sender, receiver) = mpsc::channel();
        if !self.submit(move |store| {
            let _ = sender.send(job(store));
        }) {
            return None;
        }
        receiver.recv().ok()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use rustle_core::secret::{MemorySecrets, Secret, SecretError, SecretId};
    use std::sync::Arc;

    #[test]
    fn calls_run_in_order_on_one_thread() {
        let worker = SecretWorker::start(Box::new(MemorySecrets::new())).unwrap();
        let id = SecretId::host("h");
        let secret = Secret::from_text("pw").unwrap();
        let stored = secret.clone();
        let id_for_set = id.clone();
        assert!(worker.submit(move |store| {
            store.set(&id_for_set, &stored, "Rustle").unwrap();
        }));
        let names = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = names.clone();
        let read = worker.call(move |store| {
            seen.lock()
                .unwrap()
                .push(thread::current().name().map(str::to_string));
            store.get(&id)
        });
        assert_eq!(read, Some(Ok(Some(secret))));
        assert_eq!(
            names.lock().unwrap().as_slice(),
            [Some("rustle-keychain".to_string())]
        );
    }

    #[test]
    fn failures_of_the_store_reach_the_caller() {
        let memory = MemorySecrets::new();
        memory.fail_with(Some(SecretError::Denied));
        let worker = SecretWorker::start(Box::new(memory)).unwrap();
        let read = worker.call(|store| store.get(&SecretId::host("h")));
        assert_eq!(read, Some(Err(SecretError::Denied)));
    }
}
