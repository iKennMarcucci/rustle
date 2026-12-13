use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustle_core::secret::{Secret, SecretError, SecretId};
use rustle_remote::{
    Action, AskNote, Connection, Effect, Expected, HostUid, MAX_REQUEST_BYTES, Phase, Prompt,
    Reply, Request, SOCKET_VARIABLE, SecretKind, TOKEN_BYTES, TOKEN_VARIABLE, Token, classify,
    decode_request, encode_reply, frame_length,
};

use crate::askpass::AskpassListener;
use crate::peer::{Peer, current_uid, descends_from, peer_closed};
use crate::secrets::SecretWorker;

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

pub struct BrokerConfig {
    pub helper: PathBuf,
    pub nonce: String,
    pub roots: Vec<PathBuf>,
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
    NotDescendant(i32),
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
    ssh_pid: Option<i32>,
    labels: Vec<(HostUid, String)>,
    pending: HashMap<HostUid, Secret>,
    turn: Arc<Mutex<()>>,
}

struct Shared {
    listener: AskpassListener,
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
    /// Binds the askpass socket and starts the threads that serve it.
    ///
    /// # Arguments
    /// * `config` - Helper program, socket folder, clock and event sink.
    /// * `secrets` - The worker that reads and writes the Keychain.
    ///
    /// # Returns
    /// The running broker; dropping it stops the threads and removes the socket.
    ///
    /// # Errors
    /// The error when the socket or a thread cannot be created.
    pub fn start(config: BrokerConfig, secrets: SecretWorker) -> io::Result<Self> {
        let listener = AskpassListener::bind_in(config.roots, &config.nonce)?;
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

    /// Returns the socket the helper connects to.
    ///
    /// # Returns
    /// The path.
    pub fn socket_path(&self) -> &Path {
        self.shared.listener.socket_path()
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
                ssh_pid: None,
                labels: registration.labels,
                pending: HashMap::new(),
                turn: Arc::new(Mutex::new(())),
            },
        );
        id
    }

    /// Records the pid of the connection's ssh, which every helper must descend from.
    ///
    /// # Arguments
    /// * `id` - The connection.
    /// * `ssh_pid` - The ssh process.
    pub fn attach(&self, id: ConnectionId, ssh_pid: i32) {
        if let Some(live) = self.shared.lock().get_mut(&id) {
            live.ssh_pid = Some(ssh_pid);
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

    /// Waits briefly for the ssh pid of a connection that was just spawned.
    ///
    /// # Arguments
    /// * `id` - The connection.
    ///
    /// # Returns
    /// The pid, `None` when it ended or never attached.
    fn attached(&self, id: ConnectionId) -> Option<i32> {
        let deadline = Instant::now() + ATTACH_WAIT;
        loop {
            match self.with_live(id, |live| live.ssh_pid) {
                None => return None,
                Some(Some(pid)) => return Some(pid),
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
    /// * `peer` - Who connected.
    ///
    /// # Returns
    /// The reply, `None` when the request was dropped because its connection ended.
    ///
    /// # Errors
    /// Why the request was refused without a reply.
    fn handle(
        &self,
        stream: &mut UnixStream,
        peer: io::Result<Peer>,
    ) -> Result<Option<Reply>, Refusal> {
        let peer = peer.map_err(|_| Refusal::PeerUnknown)?;
        if peer.uid != current_uid() {
            return Err(Refusal::OtherUser(peer.uid));
        }
        let request = read_request(stream).ok_or(Refusal::Malformed)?;
        let (id, turn) = self.find(&request.token).ok_or(Refusal::UnknownToken)?;
        let ssh_pid = self.attached(id).ok_or(Refusal::UnknownToken)?;
        if !descends_from(peer.pid, ssh_pid) {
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
    fn answer(&self, id: ConnectionId, request: &Request, stream: &UnixStream) -> Option<Reply> {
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
        stream: &UnixStream,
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
                    if !alive || helper_left(stream) {
                        self.with_live(id, |live| live.machine.cancelled());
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
        let Ok((stream, peer)) = accepted else {
            thread::sleep(POLL);
            continue;
        };
        let serving = shared.clone();
        let _ = thread::Builder::new()
            .name("rustle-askpass-request".to_string())
            .spawn(move || serve(&serving, stream, peer));
    }
}

/// Serves one helper connection: checks it, works out the reply and writes it.
///
/// # Arguments
/// * `shared` - The broker's state.
/// * `stream` - The helper's connection.
/// * `peer` - Who connected.
fn serve(shared: &Shared, mut stream: UnixStream, peer: io::Result<Peer>) {
    match shared.handle(&mut stream, peer) {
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
fn read_request(stream: &mut UnixStream) -> Option<Request> {
    stream.set_read_timeout(Some(READ_TIMEOUT)).ok()?;
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).ok()?;
    let length = frame_length(header, MAX_REQUEST_BYTES).ok()?;
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).ok()?;
    stream.set_read_timeout(None).ok()?;
    decode_request(&body).ok()
}

/// Tells whether the helper closed its end while a dialog was open.
///
/// # Arguments
/// * `stream` - The helper's connection.
///
/// # Returns
/// True on end of file or an error.
fn helper_left(stream: &UnixStream) -> bool {
    peer_closed(stream)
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

/// Draws fresh random bytes from the system generator.
///
/// # Returns
/// The bytes.
///
/// # Errors
/// The error when `/dev/urandom` cannot be read.
fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Makes a fresh connection token.
///
/// # Returns
/// 32 random bytes.
///
/// # Errors
/// The error when the system generator cannot be read.
pub fn fresh_token() -> io::Result<Token> {
    random::<TOKEN_BYTES>().map(Token::from_bytes)
}

/// Makes random text for the socket folder's name.
///
/// # Returns
/// 16 lowercase hex characters.
///
/// # Errors
/// The error when the system generator cannot be read.
pub fn fresh_nonce() -> io::Result<String> {
    Ok(random::<8>()?
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::helper::ask;
    use crate::peer::parent_of;
    use rustle_core::ports::SecretStore;
    use rustle_core::secret::MemorySecrets;
    use rustle_remote::{PromptKind, QUIET_MS, Wanted};
    use std::sync::atomic::AtomicI64;

    const KEY: &str = "/Users/ana/.ssh/id_test";

    struct Harness {
        broker: Broker,
        events: mpsc::Receiver<BrokerEvent>,
        now: Arc<AtomicI64>,
        secrets: Arc<MemorySecrets>,
    }

    struct Shared2(Arc<MemorySecrets>);

    impl SecretStore for Shared2 {
        fn get(&self, id: &SecretId) -> Result<Option<Secret>, SecretError> {
            self.0.get(id)
        }
        fn exists(&self, id: &SecretId) -> Result<bool, SecretError> {
            self.0.exists(id)
        }
        fn set(&self, id: &SecretId, secret: &Secret, label: &str) -> Result<(), SecretError> {
            self.0.set(id, secret, label)
        }
        fn delete(&self, id: &SecretId) -> Result<bool, SecretError> {
            self.0.delete(id)
        }
        fn delete_all(&self, service: rustle_core::secret::Service) -> Result<usize, SecretError> {
            self.0.delete_all(service)
        }
    }

    impl Harness {
        fn new() -> Self {
            let secrets = Arc::new(MemorySecrets::new());
            let worker = SecretWorker::start(Box::new(Shared2(secrets.clone()))).unwrap();
            let (sender, events) = mpsc::channel();
            let sender = Mutex::new(sender);
            let now = Arc::new(AtomicI64::new(1_000));
            let clock_now = now.clone();
            let broker = Broker::start(
                BrokerConfig {
                    helper: PathBuf::from("/bin/false"),
                    nonce: fresh_nonce().unwrap(),
                    roots: crate::askpass::socket_roots(),
                    clock: Arc::new(move || clock_now.load(Ordering::SeqCst)),
                    on_event: Arc::new(move |event| {
                        let _ = sender.lock().unwrap().send(event);
                    }),
                },
                worker,
            )
            .unwrap();
            Self {
                broker,
                events,
                now,
                secrets,
            }
        }

        fn connect(&self, expected: Vec<Expected>) -> (ConnectionId, Token) {
            let token = fresh_token().unwrap();
            let id = self.broker.register(Registration {
                token,
                expected,
                labels: vec![(uid(1), "Rustle — web".to_string())],
            });
            let me = std::process::id() as i32;
            self.broker.attach(id, parent_of(me).unwrap());
            (id, token)
        }

        fn ask(
            &self,
            token: Token,
            kind: PromptKind,
            prompt: &str,
        ) -> thread::JoinHandle<io::Result<Reply>> {
            let socket = self.broker.socket_path().to_path_buf();
            let request = Request {
                token,
                kind,
                prompt: prompt.to_string(),
            };
            thread::spawn(move || ask(&socket, &request))
        }

        fn next(&self) -> BrokerEvent {
            self.events.recv_timeout(Duration::from_secs(5)).unwrap()
        }

        fn store(&self, text: &str) {
            self.secrets
                .set(
                    &SecretId::host(&uid(1).to_string()),
                    &secret(text),
                    "Rustle",
                )
                .unwrap();
        }
    }

    fn uid(byte: u8) -> HostUid {
        HostUid::from_bytes([byte; 16])
    }

    fn secret(text: &str) -> Secret {
        Secret::from_text(text).unwrap()
    }

    fn passphrase(stored: bool) -> Expected {
        Expected {
            host: uid(1),
            user: "ana".into(),
            hostname: "web.example".into(),
            wanted: Wanted::Passphrase(KEY.into()),
            stored,
            suspect: false,
        }
    }

    fn passphrase_prompt() -> String {
        format!("Enter passphrase for key '{KEY}': ")
    }

    #[test]
    fn a_stored_passphrase_is_released_once_then_asked() {
        let harness = Harness::new();
        harness.store("pp");
        let (id, token) = harness.connect(vec![passphrase(true)]);
        let reply = harness
            .ask(token, PromptKind::Answer, &passphrase_prompt())
            .join()
            .unwrap();
        assert_eq!(reply.unwrap(), Reply::Answer(secret("pp")));
        assert!(matches!(harness.next(), BrokerEvent::Released { host, .. } if host == uid(1)));
        let second = harness.ask(token, PromptKind::Answer, &passphrase_prompt());
        let BrokerEvent::Dialog(dialog) = harness.next() else {
            panic!("expected a dialog");
        };
        assert_eq!(dialog.connection, id);
        assert_eq!(
            dialog.action,
            Action::Ask {
                host: Some(uid(1)),
                kind: SecretKind::Passphrase,
                note: AskNote::SavedRejected
            }
        );
        assert!(dialog.answer(DialogAnswer::Cancel));
        assert_eq!(second.join().unwrap().unwrap(), Reply::Cancel);
        harness.broker.ended(id, 255);
        assert!(matches!(
            harness.next(),
            BrokerEvent::Phase {
                phase: Phase::Ended(255),
                ..
            }
        ));
        let reply = harness
            .ask(token, PromptKind::Answer, &passphrase_prompt())
            .join()
            .unwrap();
        assert!(reply.is_err());
        assert!(matches!(
            harness.next(),
            BrokerEvent::Refused(Refusal::UnknownToken)
        ));
    }

    #[test]
    fn a_typed_secret_is_saved_after_the_quiet_period() {
        let harness = Harness::new();
        let (id, token) = harness.connect(vec![passphrase(false)]);
        let waiting = harness.ask(token, PromptKind::Answer, &passphrase_prompt());
        let BrokerEvent::Dialog(dialog) = harness.next() else {
            panic!("expected a dialog");
        };
        assert_eq!(dialog.release, None);
        dialog.answer(DialogAnswer::Reply {
            secret: secret("typed"),
            save: true,
        });
        assert_eq!(
            waiting.join().unwrap().unwrap(),
            Reply::Answer(secret("typed"))
        );
        harness.broker.tick();
        assert_eq!(harness.broker.phase(id), Some(Phase::Authenticating));
        assert!(harness.secrets.is_empty());
        harness.now.fetch_add(QUIET_MS, Ordering::SeqCst);
        harness.broker.tick();
        let mut saw_phase = false;
        let mut saw_save = false;
        while !(saw_phase && saw_save) {
            match harness.next() {
                BrokerEvent::Phase {
                    phase: Phase::Connected,
                    ..
                } => saw_phase = true,
                BrokerEvent::Saved { host, result, .. } => {
                    assert_eq!(host, uid(1));
                    assert_eq!(result, Ok(()));
                    saw_save = true;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        let id_of = SecretId::host(&uid(1).to_string());
        assert_eq!(harness.secrets.get(&id_of), Ok(Some(secret("typed"))));
        assert_eq!(
            harness.secrets.label(&id_of).as_deref(),
            Some("Rustle — web")
        );
    }

    #[test]
    fn a_missing_secret_falls_back_to_a_question_saying_why() {
        let harness = Harness::new();
        let (_, token) = harness.connect(vec![passphrase(true)]);
        let waiting = harness.ask(token, PromptKind::Answer, &passphrase_prompt());
        let BrokerEvent::Dialog(dialog) = harness.next() else {
            panic!("expected a dialog");
        };
        assert_eq!(dialog.release, Some(ReleaseFailure::Missing));
        assert_eq!(
            dialog.action,
            Action::Ask {
                host: Some(uid(1)),
                kind: SecretKind::Passphrase,
                note: AskNote::None
            }
        );
        dialog.answer(DialogAnswer::Reply {
            secret: secret("x"),
            save: false,
        });
        assert_eq!(waiting.join().unwrap().unwrap(), Reply::Answer(secret("x")));
        harness.secrets.fail_with(Some(SecretError::Denied));
        let (_, other) = harness.connect(vec![passphrase(true)]);
        let waiting = harness.ask(other, PromptKind::Answer, &passphrase_prompt());
        let BrokerEvent::Dialog(dialog) = harness.next() else {
            panic!("expected a dialog");
        };
        assert_eq!(
            dialog.release,
            Some(ReleaseFailure::Keychain(SecretError::Denied))
        );
        drop(dialog);
        assert_eq!(waiting.join().unwrap().unwrap(), Reply::Cancel);
    }

    #[test]
    fn host_keys_notices_and_unknown_prompts_go_to_the_user() {
        let harness = Harness::new();
        let (_, token) = harness.connect(vec![passphrase(false)]);
        let text = "The authenticity of host 'x' can't be established.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ";
        let waiting = harness.ask(token, PromptKind::Answer, text);
        let BrokerEvent::Dialog(dialog) = harness.next() else {
            panic!("expected a dialog");
        };
        assert_eq!(dialog.action, Action::ConfirmHostKey(text.to_string()));
        dialog.answer(DialogAnswer::Reply {
            secret: secret("yes"),
            save: true,
        });
        assert_eq!(
            waiting.join().unwrap().unwrap(),
            Reply::Answer(secret("yes"))
        );
        let notice = harness.ask(token, PromptKind::Notice, "Touch your key");
        assert_eq!(notice.join().unwrap().unwrap(), Reply::Cancel);
        assert!(
            matches!(harness.next(), BrokerEvent::Notice { text, .. } if text == "Touch your key")
        );
        let waiting = harness.ask(token, PromptKind::Answer, "Verification code: ");
        let BrokerEvent::Dialog(dialog) = harness.next() else {
            panic!("expected a dialog");
        };
        assert_eq!(
            dialog.action,
            Action::AskOther("Verification code: ".to_string())
        );
        dialog.answer(DialogAnswer::Reply {
            secret: secret("123456"),
            save: true,
        });
        assert_eq!(
            waiting.join().unwrap().unwrap(),
            Reply::Answer(secret("123456"))
        );
        harness.now.fetch_add(QUIET_MS, Ordering::SeqCst);
        harness.broker.tick();
        assert!(matches!(
            harness.next(),
            BrokerEvent::Phase {
                phase: Phase::Connected,
                ..
            }
        ));
        assert!(harness.secrets.is_empty());
    }

    #[test]
    fn an_open_dialog_closes_when_ssh_ends_or_the_helper_leaves() {
        let harness = Harness::new();
        let (id, token) = harness.connect(vec![passphrase(false)]);
        let waiting = harness.ask(token, PromptKind::Answer, &passphrase_prompt());
        let BrokerEvent::Dialog(dialog) = harness.next() else {
            panic!("expected a dialog");
        };
        harness.broker.ended(id, 1);
        let mut closed = false;
        for _ in 0..2 {
            match harness.next() {
                BrokerEvent::DialogClosed { id: closed_id, .. } => {
                    assert_eq!(closed_id, dialog.id);
                    closed = true;
                }
                BrokerEvent::Phase {
                    phase: Phase::Ended(1),
                    ..
                } => {}
                other => panic!("unexpected {other:?}"),
            }
        }
        assert!(closed);
        assert!(waiting.join().unwrap().is_err());
        assert!(!dialog.answer(DialogAnswer::Cancel));
        let (_, token) = harness.connect(vec![passphrase(false)]);
        let mut stream = UnixStream::connect(harness.broker.socket_path()).unwrap();
        stream
            .write_all(&rustle_remote::encode_request(&Request {
                token,
                kind: PromptKind::Answer,
                prompt: passphrase_prompt(),
            }))
            .unwrap();
        let BrokerEvent::Dialog(dialog) = harness.next() else {
            panic!("expected a dialog");
        };
        drop(stream);
        assert!(matches!(harness.next(), BrokerEvent::DialogClosed { id, .. } if id == dialog.id));
    }

    #[test]
    fn bad_tokens_strangers_and_garbage_are_refused() {
        let harness = Harness::new();
        let (_, _) = harness.connect(vec![passphrase(false)]);
        let reply = harness
            .ask(
                fresh_token().unwrap(),
                PromptKind::Answer,
                &passphrase_prompt(),
            )
            .join()
            .unwrap();
        assert!(reply.is_err());
        assert!(matches!(
            harness.next(),
            BrokerEvent::Refused(Refusal::UnknownToken)
        ));
        let token = fresh_token().unwrap();
        let id = harness.broker.register(Registration {
            token,
            expected: vec![passphrase(false)],
            labels: Vec::new(),
        });
        let mut sleeper = std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .unwrap();
        harness.broker.attach(id, sleeper.id() as i32);
        let reply = harness
            .ask(token, PromptKind::Answer, &passphrase_prompt())
            .join()
            .unwrap();
        assert!(reply.is_err());
        assert!(
            matches!(harness.next(), BrokerEvent::Refused(Refusal::NotDescendant(pid)) if pid == std::process::id() as i32)
        );
        let _ = sleeper.kill();
        let _ = sleeper.wait();
        let mut stream = UnixStream::connect(harness.broker.socket_path()).unwrap();
        stream.write_all(&[0, 0, 0, 3, 9, 9, 9]).unwrap();
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest);
        assert!(rest.is_empty());
        assert!(matches!(
            harness.next(),
            BrokerEvent::Refused(Refusal::Malformed)
        ));
    }

    #[test]
    fn the_askpass_environment_names_the_helper_socket_and_token() {
        let harness = Harness::new();
        let token = Token::from_bytes([0xab; TOKEN_BYTES]);
        let env = harness.broker.askpass_env(&token);
        assert_eq!(
            env[0],
            (ASKPASS_VARIABLE.to_string(), "/bin/false".to_string())
        );
        assert_eq!(env[1], (REQUIRE_VARIABLE.to_string(), "force".to_string()));
        assert_eq!(env[2].1, harness.broker.socket_path().to_string_lossy());
        assert_eq!(
            env[3],
            (TOKEN_VARIABLE.to_string(), "ab".repeat(TOKEN_BYTES))
        );
        let socket = harness.broker.socket_path().to_path_buf();
        drop(harness);
        assert!(!socket.exists());
    }
}
