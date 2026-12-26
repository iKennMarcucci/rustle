use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::SystemTime;

use futures::channel::oneshot;
use gpui::Global;
use rustle_session::{Library, Redactor, Retention, SessionUid, StoreError, millis};
use rustle_store::SqliteStore;

use crate::logs;
use crate::platform::random_bytes;

const THREAD_NAME: &str = "rustle-store";

type Job = Box<dyn FnOnce(&mut Library<SqliteStore>) + Send>;

enum Message {
    Job(Job),
    Stop(oneshot::Sender<()>),
}

pub struct Recorder {
    jobs: Sender<Message>,
}

impl Global for Recorder {}

impl Recorder {
    /// Opens the session store on its own thread, repairs it and applies the limits there.
    ///
    /// # Arguments
    /// * `root` - The state root.
    /// * `redactor` - Hides secrets in what is stored.
    /// * `retention` - The storage limits.
    ///
    /// # Returns
    /// The recorder, and a reply that says whether the store opened.
    pub fn start(
        root: PathBuf,
        redactor: Redactor,
        retention: Retention,
    ) -> (Self, oneshot::Receiver<Result<(), StoreError>>) {
        let (jobs, inbox) = mpsc::channel::<Message>();
        let (ready, opened) = oneshot::channel();
        let worker = move || {
            let store = match SqliteStore::open(&root) {
                Ok(store) => store,
                Err(error) => {
                    logs::note(format_args!("the session store did not open: {error:?}"));
                    let _ = ready.send(Err(error));
                    return;
                }
            };
            let mut library = Library::new(store, redactor, retention);
            let _ = ready.send(library.startup(now_ms()).map(|_| ()));
            while let Ok(message) = inbox.recv() {
                match message {
                    Message::Job(job) => job(&mut library),
                    Message::Stop(stopped) => {
                        drop(library);
                        let _ = stopped.send(());
                        return;
                    }
                }
            }
        };
        let _ = thread::Builder::new()
            .name(THREAD_NAME.to_string())
            .spawn(worker);
        (Self { jobs }, opened)
    }

    /// Queues a write; failures are dropped so sessions keep working.
    ///
    /// # Arguments
    /// * `job` - The work, run on the store thread in the order queued.
    pub fn write(
        &self,
        job: impl FnOnce(&mut Library<SqliteStore>) -> Result<(), StoreError> + Send + 'static,
    ) {
        let _ = self.jobs.send(Message::Job(Box::new(move |library| {
            let _ = job(library);
        })));
    }

    /// Queues a read or a write whose result the caller awaits.
    ///
    /// # Arguments
    /// * `job` - The work, run on the store thread after everything queued before it.
    ///
    /// # Returns
    /// The reply; it is cancelled when the store is unavailable.
    pub fn query<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Library<SqliteStore>) -> T + Send + 'static,
    ) -> oneshot::Receiver<T> {
        let (reply, answer) = oneshot::channel();
        let _ = self.jobs.send(Message::Job(Box::new(move |library| {
            let _ = reply.send(job(library));
        })));
        answer
    }

    /// Closes the store after the jobs already queued; later jobs are dropped.
    ///
    /// # Returns
    /// A reply once the store's files are closed; it is cancelled when the store never opened.
    pub fn stop(&self) -> oneshot::Receiver<()> {
        let (stopped, answer) = oneshot::channel();
        let _ = self.jobs.send(Message::Stop(stopped));
        answer
    }

    /// Closes the store only once it is awaited, after whatever is queued until then.
    ///
    /// # Returns
    /// A wait for the store's files to be closed, over at once when the store is unavailable.
    pub fn closing(&self) -> impl Future<Output = ()> + use<> {
        let recorder = Self {
            jobs: self.jobs.clone(),
        };
        async move {
            recorder.stop().await.ok();
        }
    }
}

/// Returns the current time for the store.
///
/// # Returns
/// Unix milliseconds.
pub fn now_ms() -> i64 {
    millis(SystemTime::now())
}

/// Draws a new stored-session id from the system random source.
///
/// # Returns
/// 16 random bytes.
///
/// # Errors
/// Returns the I/O error when the source cannot be read.
pub fn new_uid() -> io::Result<SessionUid> {
    random_bytes().map(SessionUid::from_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    use futures::executor::block_on;
    use futures::future::join;
    use rustle_session::{NewSession, PaneKey, PaneTree, SessionChange, SessionState};
    use rustle_store::INDEX_FILE;
    use rustle_term::{Block, BlockId, BlockInfo, BlockKind, FrozenLine};

    #[test]
    fn jobs_run_in_order_on_the_store_thread() {
        let root = std::env::temp_dir().join(format!("rustle-recorder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (recorder, opened) =
            Recorder::start(root.clone(), Redactor::default(), Retention::default());
        assert_eq!(block_on(opened), Ok(Ok(())));
        let uid = new_uid().unwrap();
        assert_ne!(uid, new_uid().unwrap());
        recorder.write(move |library| {
            library.open(NewSession {
                uid,
                title: "zsh".to_string(),
                layout: "1".to_string(),
                created_ms: now_ms(),
                host: None,
            })
        });
        recorder.write(move |library| {
            library.update(&uid, SessionChange::Title("password=abc".to_string()))
        });
        recorder.write(move |library| library.rename(&uid, Some("work")));
        recorder.write(move |library| library.set_state(&uid, SessionState::Closed, now_ms()));
        let list = block_on(recorder.query(|library| library.list()))
            .unwrap()
            .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "password=***");
        assert_eq!(list[0].state, SessionState::Closed);
        let deleted = block_on(recorder.query(|library| library.delete_history()))
            .unwrap()
            .unwrap();
        assert_eq!(deleted.sessions, 1);
        drop(recorder);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn stopping_closes_the_store_so_its_files_can_go() {
        let root =
            std::env::temp_dir().join(format!("rustle-recorder-stop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (recorder, opened) =
            Recorder::start(root.clone(), Redactor::default(), Retention::default());
        assert_eq!(block_on(opened), Ok(Ok(())));
        let uid = new_uid().unwrap();
        recorder.write(move |library| {
            library.open(NewSession {
                uid,
                title: "zsh".to_string(),
                layout: "1".to_string(),
                created_ms: now_ms(),
                host: None,
            })
        });
        assert_eq!(block_on(recorder.stop()), Ok(()));
        assert!(block_on(recorder.query(|_| ())).is_err());
        let report = rustle_store::purge(std::slice::from_ref(&root));
        assert!(report.failed.is_empty());
        assert!(!root.exists());
        recorder.write(|library| library.delete_history().map(|_| ()));
        assert!(!root.exists());
        assert!(block_on(recorder.stop()).is_err());
    }

    #[test]
    fn the_store_closes_after_what_later_quit_hooks_write_and_keeps_it() {
        let root =
            std::env::temp_dir().join(format!("rustle-recorder-quit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let start = || {
            let (recorder, opened) =
                Recorder::start(root.clone(), Redactor::default(), Retention::default());
            assert_eq!(block_on(opened), Ok(Ok(())));
            recorder
        };
        let recorder = start();
        let uid = new_uid().unwrap();
        recorder.write(move |library| {
            library.open(NewSession {
                uid,
                title: "server".to_string(),
                layout: PaneTree::new().to_layout(),
                created_ms: now_ms(),
                host: Some("host".to_string()),
            })
        });
        let log = root.join(format!("{INDEX_FILE}-wal"));
        let waiting = || std::fs::metadata(&log).map_or(0, |log| log.len());
        block_on(recorder.query(|_| ())).unwrap();
        assert!(waiting() > 0);
        let closing = recorder.closing();
        recorder.write(move |library| {
            let block = Block {
                info: BlockInfo {
                    id: BlockId(1),
                    kind: BlockKind::Process,
                    command: "ssh server".to_string(),
                    cwd: String::new(),
                    exit: Some(0),
                    started: SystemTime::now(),
                    duration: None,
                },
                lines: vec![FrozenLine::notice("still running at quit")],
            };
            library.record(&uid, PaneKey(1), block, None, now_ms())
        });
        let flushed = recorder.query(|_| ());
        assert_eq!(block_on(join(closing, flushed)), ((), Ok(())));
        assert_eq!(waiting(), 0);
        block_on(recorder.closing());
        let recorder = start();
        let stored = block_on(recorder.query(move |library| library.load(&uid)));
        let stored = stored.unwrap().unwrap().unwrap();
        assert_eq!(stored.summary.commands, 1);
        assert_eq!(stored.blocks[0].1.info.command, "ssh server");
        assert_eq!(stored.blocks[0].1.lines[0].text(), "still running at quit");
        block_on(recorder.closing());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_unusable_root_reports_the_failure_and_drops_jobs() {
        let file =
            std::env::temp_dir().join(format!("rustle-recorder-file-{}", std::process::id()));
        std::fs::write(&file, "not a folder").unwrap();
        let (recorder, opened) =
            Recorder::start(file.join("root"), Redactor::default(), Retention::default());
        assert!(matches!(block_on(opened), Ok(Err(StoreError::Io(_)))));
        recorder.write(|library| library.delete_history().map(|_| ()));
        assert!(block_on(recorder.query(|_| ())).is_err());
        block_on(recorder.closing());
        std::fs::remove_file(&file).unwrap();
    }
}
