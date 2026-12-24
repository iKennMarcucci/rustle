use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustle_core::secret::{Secret, SecretError, SecretId};
use rustle_core::secret_worker::SecretWorker;

use crate::askpass::{Action, AskNote, Connection, Effect, Expected, Phase, Prompt, classify};
use crate::endpoint::{AskpassListener, AskpassStream};
use crate::ids::HostUid;
use crate::model::SecretKind;
use crate::wire::{
    MAX_REQUEST_BYTES, Reply, Request, SOCKET_VARIABLE, TOKEN_VARIABLE, Token, decode_request,
    encode_reply, frame_length,
};

pub const ASKPASS_VARIABLE: &str = "SSH_ASKPASS";
pub const REQUIRE_VARIABLE: &str = "SSH_ASKPASS_REQUIRE";
const REQUIRE_FORCE: &str = "force";
const READ_TIMEOUT: Duration = Duration::from_secs(5);
const ATTACH_WAIT: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(50);
const TICK: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConnectionId(pub u64);

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
pub type EventSink = Arc<dyn Fn(BrokerEvent) + Send + Sync>;
pub type Members = Arc<dyn Fn(u32) -> bool + Send + Sync>;

pub struct BrokerConfig {
    pub helper: PathBuf,
    pub clock: Clock,
    pub on_event: EventSink,
}

#[derive(Debug, Clone)]
pub struct Registration {
    pub token: Token,
    pub expected: Vec<Expected>,
    pub labels: Vec<(HostUid, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseFailure {
    Missing,
    Keychain(SecretError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    PeerUnknown,
    OtherUser(u32),
    Malformed,
    UnknownToken,
    NotDescendant(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogAnswer {
    Reply { secret: Secret, save: bool },
    Cancel,
}

pub struct Dialog {
    pub connection: ConnectionId,
    pub id: u64,
    pub action: Action,
    pub prompt: String,
    pub release: Option<ReleaseFailure>,
    answer: mpsc::Sender<DialogAnswer>,
}

#[derive(Debug)]
pub enum BrokerEvent {
    Dialog(Dialog),
    DialogClosed {
        connection: ConnectionId,
        id: u64,
    },
    Notice {
        connection: ConnectionId,
        text: String,
    },
    Released {
        connection: ConnectionId,
        host: HostUid,
    },
    Phase {
        connection: ConnectionId,
        phase: Phase,
    },
    Saved {
        connection: ConnectionId,
        host: HostUid,
        result: Result<(), SecretError>,
    },
    Suspect {
        connection: ConnectionId,
        host: HostUid,
    },
    Refused(Refusal),
}

struct Live {
    token: Token,
    machine: Connection,
    members: Option<Members>,
    labels: Vec<(HostUid, String)>,
    pending: HashMap<HostUid, Secret>,
    turn: Arc<Mutex<()>>,
}

struct Shared {
    listener: Box<dyn AskpassListener>,
    helper: PathBuf,
    secrets: SecretWorker,
    clock: Clock,
    on_event: EventSink,
    live: Mutex<HashMap<ConnectionId, Live>>,
    next_connection: AtomicU64,
    next_dialog: AtomicU64,
    stopping: AtomicBool,
}

pub struct Broker {
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
    ticker: Option<JoinHandle<()>>,
}

impl Dialog {
    /// Sends the user's answer back to the waiting helper.
    ///
    /// # Arguments
    /// * `answer` - What the user typed or chose.
    ///
    /// # Returns
    /// False when the request is no longer waiting.
    pub fn answer(&self, answer: DialogAnswer) -> bool {
        self.answer.send(answer).is_ok()
    }
}

impl fmt::Debug for Dialog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dialog")
            .field("connection", &self.connection)
            .field("id", &self.id)
            .field("action", &self.action)
            .field("prompt", &self.prompt)
            .field("release", &self.release)
            .finish()
    }
}

impl Broker {
    /// Starts the threads that serve the askpass helpers.
    ///
    /// # Arguments
    /// * `config` - Helper program, clock and event sink.
    /// * `listener` - Where the helpers connect.
    /// * `secrets` - The worker that reads and writes the secret store.
    ///
    /// # Returns
    /// The running broker; dropping it stops the threads and closes the listener.
    ///
    /// # Errors
    /// The error when a thread cannot be created.
    pub fn start(
        config: BrokerConfig,
        listener: Box<dyn AskpassListener>,
        secrets: SecretWorker,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            listener,
            helper: config.helper,
            secrets,
            clock: config.clock,
            on_event: config.on_event,
            live: Mutex::new(HashMap::new()),
            next_connection: AtomicU64::new(1),
            next_dialog: AtomicU64::new(1),
            stopping: AtomicBool::new(false),
        });
        let accepting = shared.clone();
        let accept = thread::Builder::new()
            .name("rustle-askpass".to_string())
            .spawn(move || accept_loop(&accepting))?;
        let ticking = shared.clone();
        let ticker = thread::Builder::new()
            .name("rustle-askpass-tick".to_string())
            .spawn(move || {
                while !ticking.stopping.load(Ordering::SeqCst) {
                    thread::park_timeout(TICK);
                    ticking.tick();
                }
            })?;
        Ok(Self {
            shared,
            accept: Some(accept),
            ticker: Some(ticker),
        })
    }

    /// Returns the address the helper connects to.
    ///
    /// # Returns
    /// A socket path or a pipe name.
    pub fn socket_path(&self) -> &Path {
        self.shared.listener.address()
    }

    /// Registers a connection before its ssh starts.
    ///
    /// # Arguments
    /// * `registration` - Its token, the hosts of its chain and their Keychain labels.
    ///
    /// # Returns
    /// The connection's id.
    pub fn register(&self, registration: Registration) -> ConnectionId {
        let id = ConnectionId(self.shared.next_connection.fetch_add(1, Ordering::SeqCst));
        self.shared.lock().insert(
            id,
            Live {
                token: registration.token,
                machine: Connection::new(registration.expected),
                members: None,
                labels: registration.labels,
                pending: HashMap::new(),
                turn: Arc::new(Mutex::new(())),
            },
        );
        id
    }

    /// Records how to tell the processes of the connection's ssh, which every helper must be one of.
    ///
    /// # Arguments
    /// * `id` - The connection.
    /// * `members` - Tells whether a process belongs to the connection.
    pub fn attach(&self, id: ConnectionId, members: Members) {
        if let Some(live) = self.shared.lock().get_mut(&id) {
            live.members = Some(members);
        }
    }

    /// Records that the connection's ssh exited and forgets its token.
    ///
    /// # Arguments
    /// * `id` - The connection.
    /// * `code` - Its exit status.
    pub fn ended(&self, id: ConnectionId, code: i32) {
        let Some(mut live) = self.shared.lock().remove(&id) else {
            return;
        };
        for effect in live.machine.ended(code) {
            if let Effect::Suspect(host) = effect {
                self.shared.emit(BrokerEvent::Suspect {
                    connection: id,
                    host,
                });
            }
        }
        self.shared.emit(BrokerEvent::Phase {
            connection: id,
            phase: Phase::Ended(code),
        });
    }

    /// Advances every connection's clock, committing the saves that became due.
    pub fn tick(&self) {
        self.shared.tick();
    }

    /// Returns where a connection is.
    ///
    /// # Arguments
    /// * `id` - The connection.
    ///
    /// # Returns
    /// The phase, `None` once it ended.
    pub fn phase(&self, id: ConnectionId) -> Option<Phase> {
        self.shared.lock().get(&id).map(|live| live.machine.phase())
    }

    /// Lists the variables that make ssh call the helper for this connection.
    ///
    /// # Arguments
    /// * `token` - The connection's token.
    ///
    /// # Returns
    /// `SSH_ASKPASS`, `SSH_ASKPASS_REQUIRE`, the socket and the token.
    pub fn askpass_env(&self, token: &Token) -> Vec<(String, String)> {
        vec![
            (
                ASKPASS_VARIABLE.to_string(),
                self.shared.helper.to_string_lossy().into_owned(),
            ),
            (REQUIRE_VARIABLE.to_string(), REQUIRE_FORCE.to_string()),
            (
                SOCKET_VARIABLE.to_string(),
                self.socket_path().to_string_lossy().into_owned(),
            ),
            (TOKEN_VARIABLE.to_string(), token.to_hex()),
        ]
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        self.shared.listener.wake();
        if let Some(ticker) = self.ticker.take() {
            ticker.thread().unpark();
            let _ = ticker.join();
        }
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
        self.shared.lock().clear();
    }
}

impl Shared {
    /// Locks the live connections, recovering from a panicked holder.
    ///
    /// # Returns
    /// The guard.
    fn lock(&self) -> MutexGuard<'_, HashMap<ConnectionId, Live>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hands an event to the app.
    ///
    /// # Arguments
    /// * `event` - The event.
    fn emit(&self, event: BrokerEvent) {
        (self.on_event)(event);
    }

    /// Runs work on a live connection.
    ///
    /// # Arguments
    /// * `id` - The connection.
    /// * `work` - The work.
    ///
    /// # Returns
    /// Its result, `None` once the connection ended.
    fn with_live<T>(&self, id: ConnectionId, work: impl FnOnce(&mut Live) -> T) -> Option<T> {
        self.lock().get_mut(&id).map(work)
    }

    /// Finds the connection a token belongs to, comparing every token in constant time.
    ///
    /// # Arguments
    /// * `token` - The token the helper sent.
    ///
    /// # Returns
    /// The connection and its turn lock.
    fn find(&self, token: &Token) -> Option<(ConnectionId, Arc<Mutex<()>>)> {
        let live = self.lock();
        let mut found = None;
        for (id, entry) in live.iter() {
            if entry.token.matches(token) {
                found = Some((*id, entry.turn.clone()));
            }
        }
        found
    }

    /// Waits briefly for the processes of a connection that was just spawned.
    ///
    /// # Arguments
    /// * `id` - The connection.
    ///
    /// # Returns
    /// How to tell them, `None` when it ended or never attached.
    fn attached(&self, id: ConnectionId) -> Option<Members> {
        let deadline = Instant::now() + ATTACH_WAIT;
        loop {
            match self.with_live(id, |live| live.members.clone()) {
                None => return None,
                Some(Some(members)) => return Some(members),
                Some(None) if Instant::now() >= deadline => return None,
                Some(None) => thread::sleep(POLL),
            }
        }
    }

    /// Advances every connection's clock and commits the saves that became due.
    fn tick(&self) {
        let now = (self.clock)();
        let mut saves = Vec::new();
        let mut phases = Vec::new();
        for (id, live) in self.lock().iter_mut() {
            let before = live.machine.phase();
            for effect in live.machine.tick(now) {
                if let Effect::Store(host) = effect
                    && let Some(secret) = live.pending.remove(&host)
                {
                    saves.push((*id, host, secret, label_of(live, host)));
                }
            }
            if live.machine.phase() != before {
                phases.push((*id, live.machine.phase()));
            }
        }
        for (connection, phase) in phases {
            self.emit(BrokerEvent::Phase { connection, phase });
        }
        for (connection, host, secret, label) in saves {
            let sink = self.on_event.clone();
            let submitted = self.secrets.submit(move |store| {
                let result = store.set(&SecretId::host(&host.to_string()), &secret, &label);
                sink(BrokerEvent::Saved {
                    connection,
                    host,
                    result,
                });
            });
            if !submitted {
                self.emit(BrokerEvent::Saved {
                    connection,
                    host,
                    result: Err(SecretError::Unavailable),
                });
            }
        }
    }

    /// Checks a helper's request and works out the reply.
    ///
    /// # Arguments
    /// * `stream` - The helper's connection.
    ///
    /// # Returns
    /// The reply, `None` when the request was dropped because its connection ended.
    ///
    /// # Errors
    /// Why the request was refused without a reply.
    fn handle(&self, stream: &mut dyn AskpassStream) -> Result<Option<Reply>, Refusal> {
        let peer = stream.peer().ok_or(Refusal::PeerUnknown)?;
        if !peer.same_user {
            return Err(Refusal::OtherUser(peer.pid));
        }
        let request = read_request(stream).ok_or(Refusal::Malformed)?;
        let (id, turn) = self.find(&request.token).ok_or(Refusal::UnknownToken)?;
        let members = self.attached(id).ok_or(Refusal::UnknownToken)?;
        if !members(peer.pid) {
            return Err(Refusal::NotDescendant(peer.pid));
        }
        let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(self.answer(id, &request, stream))
    }

    /// Decides a request and carries the decision out.
    ///
    /// # Arguments
    /// * `id` - The connection.
    /// * `request` - The helper's request.
    /// * `stream` - The helper's connection, watched while a dialog is open.
    ///
    /// # Returns
    /// The reply, `None` when the connection ended meanwhile.
    fn answer(
        &self,
        id: ConnectionId,
        request: &Request,
        stream: &dyn AskpassStream,
    ) -> Option<Reply> {
        let prompt = classify(request.kind, &request.prompt);
        let now = (self.clock)();
        let action = self.with_live(id, |live| live.machine.decide(&prompt, now))?;
        match action {
            Action::Release(host) => match self.read_secret(host) {
                Ok(secret) => {
                    self.emit(BrokerEvent::Released {
                        connection: id,
                        host,
                    });
                    Some(Reply::Answer(secret))
                }
                Err(failure) => {
                    self.with_live(id, |live| live.machine.release_failed(host))?;
                    let ask = Action::Ask {
                        host: Some(host),
                        kind: secret_kind(&prompt),
                        note: AskNote::None,
                    };
                    self.dialog(id, ask, &request.prompt, Some(failure), stream)
                }
            },
            Action::Show(text) => {
                self.emit(BrokerEvent::Notice {
                    connection: id,
                    text,
                });
                Some(Reply::Cancel)
            }
            Action::Refuse => Some(Reply::Cancel),
            action => self.dialog(id, action, &request.prompt, None, stream),
        }
    }

    /// Reads a host's stored secret on the Keychain worker.
    ///
    /// # Arguments
    /// * `host` - The host.
    ///
    /// # Returns
    /// The secret.
    ///
    /// # Errors
    /// `Missing` when nothing is stored, or the Keychain failure.
    fn read_secret(&self, host: HostUid) -> Result<Secret, ReleaseFailure> {
        let id = SecretId::host(&host.to_string());
        match self.secrets.call(move |store| store.get(&id)) {
            Some(Ok(Some(secret))) => Ok(secret),
            Some(Ok(None)) => Err(ReleaseFailure::Missing),
            Some(Err(error)) => Err(ReleaseFailure::Keychain(error)),
            None => Err(ReleaseFailure::Keychain(SecretError::Unavailable)),
        }
    }

    /// Asks the app to show a dialog and waits for the answer, the helper leaving or ssh ending.
    ///
    /// # Arguments
    /// * `id` - The connection.
    /// * `action` - What to ask.
    /// * `prompt` - The text ssh printed.
    /// * `release` - Why a stored secret could not be used, if that is why it asks.
    /// * `stream` - The helper's connection.
    ///
    /// # Returns
    /// The reply, `None` when the dialog closed without one.
    fn dialog(
        &self,
        id: ConnectionId,
        action: Action,
        prompt: &str,
        release: Option<ReleaseFailure>,
        stream: &dyn AskpassStream,
    ) -> Option<Reply> {
        let host = match &action {
            Action::Ask { host, .. } => *host,
            _ => None,
        };
        let (sender, receiver) = mpsc::channel();
        let dialog = self.next_dialog.fetch_add(1, Ordering::SeqCst);
        self.emit(BrokerEvent::Dialog(Dialog {
            connection: id,
            id: dialog,
            action,
            prompt: prompt.to_string(),
            release,
            answer: sender,
        }));
        loop {
            match receiver.recv_timeout(POLL) {
                Ok(DialogAnswer::Reply { secret, save }) => {
                    let now = (self.clock)();
                    let kept = secret.clone();
                    self.with_live(id, move |live| {
                        live.machine.answered(host, save, now);
                        if let Some(host) = host {
                            if save {
                                live.pending.insert(host, kept);
                            } else {
                                live.pending.remove(&host);
                            }
                        }
                    })?;
                    return Some(Reply::Answer(secret));
                }
                Ok(DialogAnswer::Cancel) | Err(RecvTimeoutError::Disconnected) => {
                    self.with_live(id, |live| live.machine.cancelled());
                    return Some(Reply::Cancel);
                }
                Err(RecvTimeoutError::Timeout) => {
                    let alive = self.with_live(id, |_| ()).is_some();
                    if !alive || stream.peer_left() {
                        self.with_live(id, |live| live.machine.cancelled());
                        drop(receiver);
                        self.emit(BrokerEvent::DialogClosed {
                            connection: id,
                            id: dialog,
                        });
                        return None;
                    }
                }
            }
        }
    }
}

/// Accepts helper connections until the broker stops, one thread per request.
///
/// # Arguments
/// * `shared` - The broker's state.
fn accept_loop(shared: &Arc<Shared>) {
    loop {
        let accepted = shared.listener.accept();
        if shared.stopping.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = accepted else {
            thread::sleep(POLL);
            continue;
        };
        let serving = shared.clone();
        let _ = thread::Builder::new()
            .name("rustle-askpass-request".to_string())
            .spawn(move || serve(&serving, stream));
    }
}

/// Serves one helper connection: checks it, works out the reply and writes it.
///
/// # Arguments
/// * `shared` - The broker's state.
/// * `stream` - The helper's connection.
fn serve(shared: &Shared, mut stream: Box<dyn AskpassStream>) {
    match shared.handle(stream.as_mut()) {
        Ok(Some(reply)) => {
            let mut framed = encode_reply(&reply);
            let _ = stream.write_all(&framed);
            framed.fill(0);
        }
        Ok(None) => {}
        Err(refusal) => shared.emit(BrokerEvent::Refused(refusal)),
    }
}

/// Reads one request frame, giving up after a few seconds.
///
/// # Arguments
/// * `stream` - The helper's connection.
///
/// # Returns
/// The request, `None` when it is late, too long or malformed.
fn read_request(stream: &mut dyn AskpassStream) -> Option<Request> {
    stream.set_read_limit(Some(READ_TIMEOUT)).ok()?;
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).ok()?;
    let length = frame_length(header, MAX_REQUEST_BYTES).ok()?;
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).ok()?;
    stream.set_read_limit(None).ok()?;
    decode_request(&body).ok()
}

/// Tells which secret a prompt asks for.
///
/// # Arguments
/// * `prompt` - The classified prompt.
///
/// # Returns
/// Passphrase for a key prompt, password otherwise.
fn secret_kind(prompt: &Prompt) -> SecretKind {
    match prompt {
        Prompt::Passphrase { .. } => SecretKind::Passphrase,
        _ => SecretKind::Password,
    }
}

/// Finds the Keychain label of a host of the connection.
///
/// # Arguments
/// * `live` - The connection.
/// * `host` - The host.
///
/// # Returns
/// The label, or a generic one.
fn label_of(live: &Live, host: HostUid) -> String {
    live.labels
        .iter()
        .find(|(uid, _)| *uid == host)
        .map_or_else(|| "Rustle".to_string(), |(_, label)| label.clone())
}
