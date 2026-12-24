#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rustle_core::platform::Platform;
use rustle_core::ports::SecretStore;
use rustle_core::secret::{MemorySecrets, Secret, SecretId};
use rustle_core::secret_worker::SecretWorker;
use rustle_remote::{
    AskpassListener, AskpassStream, Broker, BrokerConfig, BrokerEvent, ConnectionId, DialogAnswer,
    Expected, HostUid, Peer, PromptKind, Refusal, Registration, Reply, Request, TOKEN_BYTES, Token,
    Wanted, ask, encode_request,
};

const ADDRESS: &str = "test-pipe";
const HELPER: u32 = 700;
const PATIENCE: Duration = Duration::from_secs(5);

struct End {
    incoming: Receiver<Vec<u8>>,
    outgoing: Sender<Vec<u8>>,
    unread: Vec<u8>,
    limit: Option<Duration>,
    peer: Option<Peer>,
    here: Arc<AtomicBool>,
    there: Arc<AtomicBool>,
}

impl Read for End {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.unread.is_empty() {
            let limit = self.limit.unwrap_or(PATIENCE);
            self.unread = match self.incoming.recv_timeout(limit) {
                Ok(bytes) => bytes,
                Err(RecvTimeoutError::Disconnected) => return Ok(0),
                Err(RecvTimeoutError::Timeout) => return Err(io::ErrorKind::TimedOut.into()),
            };
        }
        let count = buffer.len().min(self.unread.len());
        buffer[..count].copy_from_slice(&self.unread[..count]);
        self.unread.drain(..count);
        Ok(count)
    }
}

impl Write for End {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.outgoing
            .send(bytes.to_vec())
            .map(|()| bytes.len())
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for End {
    fn drop(&mut self) {
        self.here.store(false, Ordering::SeqCst);
    }
}

impl AskpassStream for End {
    fn peer(&self) -> Option<Peer> {
        self.peer
    }

    fn set_read_limit(&mut self, limit: Option<Duration>) -> io::Result<()> {
        self.limit = limit;
        Ok(())
    }

    fn peer_left(&self) -> bool {
        !self.there.load(Ordering::SeqCst)
    }
}

fn pipe(peer: Option<Peer>) -> (End, End) {
    let (to_broker, from_helper) = mpsc::channel();
    let (to_helper, from_broker) = mpsc::channel();
    let broker_here = Arc::new(AtomicBool::new(true));
    let helper_here = Arc::new(AtomicBool::new(true));
    let end = |incoming, outgoing, here: &Arc<_>, there: &Arc<_>, peer| End {
        incoming,
        outgoing,
        unread: Vec::new(),
        limit: None,
        peer,
        here: Arc::clone(here),
        there: Arc::clone(there),
    };
    (
        end(from_helper, to_helper, &broker_here, &helper_here, peer),
        end(from_broker, to_broker, &helper_here, &broker_here, None),
    )
}

struct Pipes {
    arrivals: Mutex<Receiver<Option<End>>>,
    waker: Sender<Option<End>>,
}

impl AskpassListener for Pipes {
    fn address(&self) -> &Path {
        Path::new(ADDRESS)
    }

    fn accept(&self) -> io::Result<Box<dyn AskpassStream>> {
        match self.arrivals.lock().unwrap().recv() {
            Ok(Some(end)) => Ok(Box::new(end)),
            _ => Err(io::ErrorKind::Interrupted.into()),
        }
    }

    fn wake(&self) {
        self.waker.send(None).ok();
    }
}

struct Harness {
    broker: Broker,
    connect: Sender<Option<End>>,
    events: Receiver<BrokerEvent>,
}

impl Harness {
    fn new() -> Self {
        let secrets = MemorySecrets::new();
        let secret = Secret::from_text("stored").unwrap();
        secrets
            .set(&SecretId::host(&host().to_string()), &secret, "Rustle")
            .unwrap();
        let (connect, arrivals) = mpsc::channel();
        let (sender, events) = mpsc::channel();
        let sender = Mutex::new(sender);
        let broker = Broker::start(
            BrokerConfig {
                helper: PathBuf::from("helper"),
                clock: Arc::new(|| 1_000),
                on_event: Arc::new(move |event| {
                    sender.lock().unwrap().send(event).ok();
                }),
            },
            Box::new(Pipes {
                arrivals: Mutex::new(arrivals),
                waker: connect.clone(),
            }),
            SecretWorker::start(Box::new(secrets)).unwrap(),
        )
        .unwrap();
        Self {
            broker,
            connect,
            events,
        }
    }

    fn register(&self, stored: bool) -> (ConnectionId, Token) {
        let token = Token::from_bytes([7; TOKEN_BYTES]);
        let id = self.broker.register(Registration {
            token,
            expected: vec![Expected {
                platform: Platform::MacOs,
                host: host(),
                user: "ana".into(),
                hostname: "web.example".into(),
                wanted: Wanted::Password,
                stored,
                suspect: false,
            }],
            labels: Vec::new(),
        });
        self.broker.attach(id, Arc::new(|pid| pid == HELPER));
        (id, token)
    }

    fn open(&self, pid: u32, same_user: bool) -> End {
        let (broker, helper) = pipe(Some(Peer { pid, same_user }));
        self.connect.send(Some(broker)).unwrap();
        helper
    }

    fn next(&self) -> BrokerEvent {
        self.events.recv_timeout(PATIENCE).expect("no event")
    }
}

fn host() -> HostUid {
    HostUid::from_bytes([1; 16])
}

fn request(token: Token) -> Request {
    Request {
        token,
        kind: PromptKind::Answer,
        prompt: "ana@web.example's password: ".to_string(),
    }
}

#[test]
fn a_member_of_the_connection_gets_the_stored_secret() {
    let harness = Harness::new();
    let (_, token) = harness.register(true);
    let reply = ask(&mut harness.open(HELPER, true), &request(token)).unwrap();
    assert_eq!(reply, Reply::Answer(Secret::from_text("stored").unwrap()));
    assert!(matches!(harness.next(), BrokerEvent::Released { host: uid, .. } if uid == host()));
}

#[test]
fn other_users_strangers_and_unknown_peers_get_nothing() {
    let harness = Harness::new();
    let (_, token) = harness.register(true);
    assert!(ask(&mut harness.open(HELPER, false), &request(token)).is_err());
    assert!(matches!(
        harness.next(),
        BrokerEvent::Refused(Refusal::OtherUser(HELPER))
    ));
    assert!(ask(&mut harness.open(HELPER + 1, true), &request(token)).is_err());
    assert!(matches!(
        harness.next(),
        BrokerEvent::Refused(Refusal::NotDescendant(pid)) if pid == HELPER + 1
    ));
    let (broker, mut helper) = pipe(None);
    harness.connect.send(Some(broker)).unwrap();
    assert!(ask(&mut helper, &request(token)).is_err());
    assert!(matches!(
        harness.next(),
        BrokerEvent::Refused(Refusal::PeerUnknown)
    ));
}

#[test]
fn a_helper_that_leaves_closes_its_dialog() {
    let harness = Harness::new();
    let (_, token) = harness.register(false);
    let mut helper = harness.open(HELPER, true);
    helper.write_all(&encode_request(&request(token))).unwrap();
    let BrokerEvent::Dialog(dialog) = harness.next() else {
        panic!("expected a dialog");
    };
    drop(helper);
    assert!(matches!(harness.next(), BrokerEvent::DialogClosed { id, .. } if id == dialog.id));
    assert!(!dialog.answer(DialogAnswer::Cancel));
}

#[test]
fn the_address_reaches_the_helper_and_dropping_the_broker_ends_its_threads() {
    let harness = Harness::new();
    let token = Token::from_bytes([1; TOKEN_BYTES]);
    let env = harness.broker.askpass_env(&token);
    assert!(env.iter().any(|(_, value)| value == ADDRESS));
    let Harness { broker, .. } = harness;
    let (done, ended) = mpsc::channel();
    thread::spawn(move || {
        drop(broker);
        done.send(()).ok();
    });
    assert_eq!(ended.recv_timeout(PATIENCE), Ok(()));
}
