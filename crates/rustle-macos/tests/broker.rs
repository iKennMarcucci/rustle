#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use rustle_core::platform::Platform;
use rustle_core::ports::SecretStore;
use rustle_core::secret::{MemorySecrets, Secret, SecretError, SecretId};
use rustle_core::secret_worker::SecretWorker;
use rustle_core::shell::encode_hex;
use rustle_macos::{AskpassEndpoint, descends_from, parent_of, random_bytes};
use rustle_remote::{
    ASKPASS_VARIABLE, Action, AskNote, Broker, BrokerConfig, BrokerEvent, ConnectionId,
    DialogAnswer, Expected, HostUid, Members, Phase, PromptKind, QUIET_MS, REQUIRE_VARIABLE,
    Refusal, Registration, ReleaseFailure, Reply, Request, SecretKind, TOKEN_BYTES, TOKEN_VARIABLE,
    Token, Wanted, ask,
};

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
        let endpoint = AskpassEndpoint::bind(&encode_hex(&random_bytes::<8>().unwrap())).unwrap();
        let broker = Broker::start(
            BrokerConfig {
                helper: PathBuf::from("/bin/false"),
                clock: Arc::new(move || clock_now.load(Ordering::SeqCst)),
                on_event: Arc::new(move |event| {
                    let _ = sender.lock().unwrap().send(event);
                }),
            },
            Box::new(endpoint),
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
        self.broker.attach(id, below(parent_of(me).unwrap()));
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
        thread::spawn(move || ask(&mut UnixStream::connect(&socket)?, &request))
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

fn below(ancestor: i32) -> Members {
    Arc::new(move |pid| descends_from(i32::try_from(pid).unwrap(), ancestor))
}

fn fresh_token() -> io::Result<Token> {
    random_bytes().map(Token::from_bytes)
}

fn uid(byte: u8) -> HostUid {
    HostUid::from_bytes([byte; 16])
}

fn secret(text: &str) -> Secret {
    Secret::from_text(text).unwrap()
}

fn passphrase(stored: bool) -> Expected {
    Expected {
        platform: Platform::MacOs,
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
    assert!(matches!(harness.next(), BrokerEvent::Notice { text, .. } if text == "Touch your key"));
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
    harness.broker.attach(id, below(sleeper.id() as i32));
    let reply = harness
        .ask(token, PromptKind::Answer, &passphrase_prompt())
        .join()
        .unwrap();
    assert!(reply.is_err());
    assert!(
        matches!(harness.next(), BrokerEvent::Refused(Refusal::NotDescendant(pid)) if pid == std::process::id())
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
