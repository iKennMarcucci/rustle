#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use rustle_core::platform::Platform;
use rustle_core::ports::SecretStore;
use rustle_core::secret::{MemorySecrets, Secret, SecretError, SecretId, Service};
use rustle_core::secret_worker::SecretWorker;
use rustle_core::shell::encode_hex;
use rustle_pty::{PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec};
use rustle_remote::{
    ASKPASS_VARIABLE, Action, AskNote, Auth, Broker, BrokerConfig, BrokerEvent, CommandOptions,
    ConnectionId, Dialog, DialogAnswer, Expected, Host, HostUid, QUIET_MS, Refusal, Registration,
    SecretKind, Token, effective_command, expected_for, parse_effective, ssh_command,
};
use rustle_windows::{AskpassEndpoint, SecretVault, random_bytes, ssh_program};

const HELPER: &str = env!("CARGO_BIN_EXE_rustle-helper");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const WAIT: Duration = Duration::from_secs(40);
const READY: &str = "RUSTLE-READY";
const GREETING: &str = "echo RUSTLE-READY& set /p line=& call echo RUSTLE-ECHO:%line%";
const KEPT: [&str; 7] = [
    "SystemRoot",
    "SystemDrive",
    "ProgramData",
    "USERPROFILE",
    "USERNAME",
    "PATH",
    "TEMP",
];
const SIZE: PtySize = PtySize {
    cols: 100,
    rows: 30,
    cell_width: 8,
    cell_height: 16,
};

static NEXT: AtomicU32 = AtomicU32::new(0);

struct Scratch {
    dir: PathBuf,
    user: String,
}

struct Sshd {
    child: Child,
    port: u16,
}

struct Harness {
    broker: Broker,
    events: Receiver<BrokerEvent>,
    now: Arc<AtomicI64>,
    store: Arc<dyn SecretStore + Send + Sync>,
}

struct Session {
    id: ConnectionId,
    token: Token,
    pty: PtyHandle,
    transcript: Arc<Mutex<Vec<u8>>>,
    exit: Receiver<i32>,
}

struct Shared(Arc<dyn SecretStore + Send + Sync>);

struct Vault(SecretVault);

impl SecretStore for Shared {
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
    fn delete_all(&self, service: Service) -> Result<usize, SecretError> {
        self.0.delete_all(service)
    }
}

impl SecretStore for Vault {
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
    fn delete_all(&self, service: Service) -> Result<usize, SecretError> {
        self.0.delete_all(service)
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        for service in Service::ALL {
            let _ = self.0.delete_all(service);
        }
    }
}

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rustle ssh & {name} {}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        make_key(&dir.join("hostkey"), "");
        fs::write(dir.join("known_hosts"), "").unwrap();
        fs::write(dir.join("authorized_keys"), "").unwrap();
        let config = format!(
            "Host *\n  UserKnownHostsFile \"{folder}/known_hosts\"\n  GlobalKnownHostsFile \"{folder}/none\"\n  IdentityAgent none\n  IdentitiesOnly yes\n  StrictHostKeyChecking ask\n  UpdateHostKeys no\n  ConnectTimeout 10\n  LogLevel ERROR\n  NumberOfPasswordPrompts 3\n  BatchMode no\n",
            folder = slashes(&dir)
        );
        fs::write(dir.join("ssh_config"), config).unwrap();
        Self {
            dir,
            user: std::env::var("USERNAME").unwrap().to_lowercase(),
        }
    }

    fn known_hosts(&self) -> String {
        fs::read_to_string(self.dir.join("known_hosts")).unwrap()
    }

    fn key(&self, name: &str, passphrase: &str) -> PathBuf {
        let path = self.dir.join(name);
        make_key(&path, passphrase);
        append(&self.dir.join("authorized_keys"), &public_key(&path));
        path
    }

    fn sshd(&self) -> Sshd {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let config = format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey \"{folder}/hostkey\"\nPidFile \"{folder}/sshd-{port}.pid\"\nAuthorizedKeysFile \"{folder}/authorized_keys\"\nStrictModes no\nPubkeyAuthentication yes\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nAllowTcpForwarding yes\nForceCommand {GREETING}\nLogLevel VERBOSE\n",
            folder = slashes(&self.dir)
        );
        let path = self.dir.join(format!("sshd-{port}.conf"));
        fs::write(&path, config).unwrap();
        let log = fs::File::create(self.log_path(port)).unwrap();
        let child = Command::new(open_ssh("sshd.exe"))
            .args(["-D", "-e", "-f"])
            .arg(&path)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        let sshd = Sshd { child, port };
        let deadline = Instant::now() + WAIT;
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(
                Instant::now() < deadline,
                "sshd did not start: {}",
                self.sshd_log(&sshd)
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        sshd
    }

    fn log_path(&self, port: u16) -> PathBuf {
        self.dir.join(format!("sshd-{port}.log"))
    }

    fn sshd_log(&self, sshd: &Sshd) -> String {
        let bytes = fs::read(self.log_path(sshd.port)).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn trust(&self, sshd: &Sshd) {
        self.know(sshd, &self.dir.join("hostkey"));
    }

    fn know(&self, sshd: &Sshd, key: &Path) {
        let public = public_key(key);
        let words: Vec<&str> = public.split_whitespace().take(2).collect();
        append(
            &self.dir.join("known_hosts"),
            &format!("[127.0.0.1]:{} {} {}\n", sshd.port, words[0], words[1]),
        );
    }

    fn host(&self, byte: u8, sshd: &Sshd, key: &Path) -> Host {
        let mut host = Host::new(
            HostUid::from_bytes([byte; 16]),
            &format!("Test {byte}"),
            "127.0.0.1",
            0,
        );
        host.user = self.user.clone();
        host.port = Some(sshd.port);
        host.auth = Auth::Key;
        host.identity = key.to_string_lossy().into_owned();
        host
    }

    fn with_options<T>(&self, work: impl FnOnce(&CommandOptions<'_>) -> T) -> T {
        work(&CommandOptions {
            platform: Platform::Windows,
            ssh: &open_ssh("ssh.exe").to_string_lossy(),
            home: &self.dir.to_string_lossy(),
            config_file: Some(&self.dir.join("ssh_config").to_string_lossy()),
        })
    }

    fn expected(&self, host: &Host, hops: &[&Host], stored: bool) -> Expected {
        let command = self
            .with_options(|options| effective_command(host, hops, options))
            .unwrap();
        let output = Command::new(&command.program)
            .args(&command.args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "ssh -G failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let effective = parse_effective(&String::from_utf8_lossy(&output.stdout));
        assert_eq!(effective.port, host.port);
        expected_for(
            Platform::Windows,
            host,
            &effective,
            &self.dir.to_string_lossy(),
            &self.user,
            stored,
            false,
        )
    }

    fn files_contain(&self, needle: &str) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.dir).unwrap().flatten() {
            let bytes = fs::read(entry.path()).unwrap();
            let wide: Vec<u8> = needle.encode_utf16().flat_map(u16::to_le_bytes).collect();
            if contains(&bytes, needle.as_bytes()) || contains(&bytes, &wide) {
                found.push(entry.path());
            }
        }
        found
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = Command::new("taskkill.exe")
            .args(["/T", "/F", "/PID", &self.child.id().to_string()])
            .output();
        let _ = self.child.wait();
    }
}

impl Harness {
    fn new(store: Arc<dyn SecretStore + Send + Sync>) -> Self {
        let worker = SecretWorker::start(Box::new(Shared(store.clone()))).unwrap();
        let (sender, events) = mpsc::channel();
        let sender = Mutex::new(sender);
        let now = Arc::new(AtomicI64::new(1_000_000));
        let clock = now.clone();
        let endpoint = AskpassEndpoint::for_helper(&fresh_nonce(), Path::new(HELPER)).unwrap();
        let broker = Broker::start(
            BrokerConfig {
                helper: PathBuf::from(HELPER),
                clock: Arc::new(move || clock.load(Ordering::SeqCst)),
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
            store,
        }
    }

    fn memory() -> Self {
        Self::new(Arc::new(MemorySecrets::new()))
    }

    fn vault() -> Self {
        let prefix = format!("RustleTest-ssh-{}:", fresh_nonce());
        Self::new(Arc::new(Vault(SecretVault::throwaway(&prefix))))
    }

    fn save(&self, host: &Host, secret: &str) {
        let id = SecretId::host(&host.uid.to_string());
        let secret = Secret::from_text(secret).unwrap();
        self.store.set(&id, &secret, "Rustle test").unwrap();
    }

    fn stored(&self, host: &Host) -> Option<Secret> {
        self.store
            .get(&SecretId::host(&host.uid.to_string()))
            .unwrap()
    }

    fn connect(
        &self,
        scratch: &Scratch,
        target: &Host,
        hops: &[&Host],
        expected: Vec<Expected>,
    ) -> Session {
        self.connect_asking(scratch, target, hops, expected, Path::new(HELPER))
    }

    fn connect_asking(
        &self,
        scratch: &Scratch,
        target: &Host,
        hops: &[&Host],
        expected: Vec<Expected>,
        helper: &Path,
    ) -> Session {
        let command = scratch
            .with_options(|options| ssh_command(target, hops, options))
            .unwrap();
        let token = Token::from_bytes(random_bytes().unwrap());
        let id = self.broker.register(Registration {
            token,
            expected,
            labels: Vec::new(),
        });
        let mut env: Vec<(String, String)> = KEPT
            .iter()
            .filter_map(|name| Some((name.to_string(), std::env::var(name).ok()?)))
            .collect();
        env.push(("TERM".to_string(), "xterm-256color".to_string()));
        env.extend(command.env);
        env.extend(self.broker.askpass_env(&token));
        for (name, value) in &mut env {
            if name == ASKPASS_VARIABLE {
                *value = helper.to_string_lossy().into_owned();
            }
        }
        let transcript = Arc::new(Mutex::new(Vec::new()));
        let output = transcript.clone();
        let (exited, exit) = mpsc::channel();
        let pty = PtyHandle::spawn(
            SpawnSpec {
                purpose: Purpose::Connection,
                program: PathBuf::from(&command.program),
                argv0: None,
                args: command.args,
                cwd: scratch.dir.clone(),
                env,
                env_remove: Vec::new(),
                clear_env: true,
                size: SIZE,
            },
            PtyCallbacks {
                output: Box::new(move |bytes, console| {
                    if contains(bytes, b"\x1b[c") {
                        console.write(b"\x1b[?62c".to_vec());
                    }
                    output.lock().unwrap().extend_from_slice(bytes);
                }),
                closed: Box::new(|| {}),
                exited: Box::new(move |code| {
                    let _ = exited.send(code);
                }),
            },
        )
        .unwrap();
        let tree = pty.tree().clone();
        self.broker
            .attach(id, Arc::new(move |pid| tree.contains(pid)));
        Session {
            id,
            token,
            pty,
            transcript,
            exit,
        }
    }

    fn next(&self) -> BrokerEvent {
        self.events.recv_timeout(WAIT).expect("no broker event")
    }

    fn dialog(&self) -> Dialog {
        loop {
            match self.next() {
                BrokerEvent::Dialog(dialog) => return dialog,
                BrokerEvent::Released { .. } | BrokerEvent::Phase { .. } => {}
                other => panic!("expected a dialog, got {other:?}"),
            }
        }
    }

    fn drain(&self) -> Vec<BrokerEvent> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }

    fn finish(&self, session: &Session) -> i32 {
        let code = session
            .exit
            .recv_timeout(WAIT)
            .unwrap_or_else(|_| panic!("ssh did not exit: {:?}", session.text()));
        self.broker.ended(session.id, code);
        code
    }

    fn commit(&self) {
        self.now.fetch_add(QUIET_MS, Ordering::SeqCst);
        self.broker.tick();
    }
}

impl Session {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.transcript.lock().unwrap()).into_owned()
    }

    fn wait_for(&self, needle: &str) {
        until(
            || self.text().contains(needle),
            || format!("never saw {needle:?} in {:?}", self.text()),
        );
    }

    fn type_line(&self, line: &str) {
        assert!(self.pty.write(format!("{line}\r").into_bytes()));
    }
}

fn until(mut done: impl FnMut() -> bool, state: impl Fn() -> String) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "{}", state());
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn open_ssh(program: &str) -> PathBuf {
    ssh_program().unwrap().with_file_name(program)
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn make_key(path: &Path, passphrase: &str) {
    let status = Command::new(open_ssh("ssh-keygen.exe"))
        .args([
            "-q",
            "-t",
            "ed25519",
            "-N",
            passphrase,
            "-C",
            "rustle-test",
            "-f",
        ])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

fn public_key(key: &Path) -> String {
    fs::read_to_string(key.with_extension("pub")).unwrap()
}

fn append(path: &Path, text: &str) {
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn fresh_nonce() -> String {
    encode_hex(&random_bytes::<8>().unwrap())
}

fn unique(prefix: &str) -> String {
    format!("{prefix} {}", fresh_nonce())
}

fn secret(text: &str) -> Secret {
    Secret::from_text(text).unwrap()
}

fn known_hosts_of_the_user() -> Option<SystemTime> {
    let home = std::env::var_os("USERPROFILE")?;
    fs::metadata(Path::new(&home).join(".ssh").join("known_hosts"))
        .and_then(|meta| meta.modified())
        .ok()
}

fn command_lines() -> String {
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Get-CimInstance Win32_Process | ForEach-Object { $_.CommandLine }",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn released(events: &[BrokerEvent]) -> Vec<HostUid> {
    events
        .iter()
        .filter_map(|event| match event {
            BrokerEvent::Released { host, .. } => Some(*host),
            _ => None,
        })
        .collect()
}

fn dialogs(events: &[BrokerEvent]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, BrokerEvent::Dialog(_)))
        .count()
}

#[test]
fn a_stored_passphrase_logs_in_with_no_dialog_and_leaks_nowhere() {
    let before = known_hosts_of_the_user();
    let scratch = Scratch::new("release");
    let passphrase = unique("pp release");
    let key = scratch.key("id_release", &passphrase);
    let sshd = scratch.sshd();
    scratch.trust(&sshd);
    let harness = Harness::vault();
    let host = scratch.host(1, &sshd, &key);
    harness.save(&host, &passphrase);
    let expected = vec![scratch.expected(&host, &[], true)];
    let session = harness.connect(&scratch, &host, &[], expected);
    session.wait_for(READY);
    let listing = command_lines();
    session.type_line("hello");
    session.wait_for("RUSTLE-ECHO:hello");
    assert_eq!(harness.finish(&session), 0);
    let events = harness.drain();
    assert_eq!(released(&events), vec![host.uid]);
    assert_eq!(dialogs(&events), 0);
    assert!(listing.contains("id_release"), "{listing}");
    assert!(!listing.contains(&passphrase));
    assert!(!listing.contains(&session.token.to_hex()));
    assert!(!session.text().contains(&passphrase));
    assert_eq!(scratch.files_contain(&passphrase), Vec::<PathBuf>::new());
    assert_eq!(known_hosts_of_the_user(), before);
}

#[test]
fn a_wrong_stored_passphrase_is_released_once_then_asked() {
    let scratch = Scratch::new("wrong");
    let key = scratch.key("id_wrong", &unique("pp right"));
    let sshd = scratch.sshd();
    scratch.trust(&sshd);
    let harness = Harness::memory();
    let host = scratch.host(2, &sshd, &key);
    harness.save(&host, "not-the-passphrase");
    let expected = vec![scratch.expected(&host, &[], true)];
    let session = harness.connect(&scratch, &host, &[], expected);
    let dialog = harness.dialog();
    assert_eq!(
        dialog.action,
        Action::Ask {
            host: Some(host.uid),
            kind: SecretKind::Passphrase,
            note: AskNote::SavedRejected
        }
    );
    assert!(dialog.answer(DialogAnswer::Cancel));
    assert_eq!(harness.finish(&session), 255);
    assert_eq!(dialogs(&harness.drain()), 0);
}

#[test]
fn a_typed_passphrase_is_saved_once_ssh_stays_quiet() {
    let scratch = Scratch::new("save");
    let passphrase = unique("pp save ñ€");
    let key = scratch.key("id_save", &passphrase);
    let sshd = scratch.sshd();
    scratch.trust(&sshd);
    let harness = Harness::vault();
    let host = scratch.host(3, &sshd, &key);
    let expected = vec![scratch.expected(&host, &[], false)];
    let session = harness.connect(&scratch, &host, &[], expected);
    let dialog = harness.dialog();
    assert_eq!(
        dialog.action,
        Action::Ask {
            host: Some(host.uid),
            kind: SecretKind::Passphrase,
            note: AskNote::None
        }
    );
    dialog.answer(DialogAnswer::Reply {
        secret: secret(&passphrase),
        save: true,
    });
    session.wait_for(READY);
    assert_eq!(harness.stored(&host), None);
    harness.commit();
    loop {
        if let BrokerEvent::Saved {
            host: uid, result, ..
        } = harness.next()
        {
            assert_eq!((uid, result), (host.uid, Ok(())));
            break;
        }
    }
    assert_eq!(harness.stored(&host), Some(secret(&passphrase)));
    session.type_line("bye");
    assert_eq!(harness.finish(&session), 0);
}

#[test]
fn host_key_questions_go_to_the_user_and_a_changed_key_stops_ssh() {
    let scratch = Scratch::new("hostkey");
    let passphrase = unique("pp hostkey");
    let key = scratch.key("id_hostkey", &passphrase);
    let sshd = scratch.sshd();
    let harness = Harness::memory();
    let host = scratch.host(5, &sshd, &key);
    harness.save(&host, &passphrase);
    let expected = || vec![scratch.expected(&host, &[], true)];
    let first = harness.connect(&scratch, &host, &[], expected());
    let dialog = harness.dialog();
    let Action::ConfirmHostKey(text) = &dialog.action else {
        panic!("expected the host key question, got {:?}", dialog.action);
    };
    assert!(text.contains("(yes/no/[fingerprint])?"));
    assert!(text.contains(&sshd.port.to_string()));
    dialog.answer(DialogAnswer::Cancel);
    assert_eq!(harness.finish(&first), 255);
    assert_eq!(scratch.known_hosts(), "");
    let second = harness.connect(&scratch, &host, &[], expected());
    harness.dialog().answer(DialogAnswer::Reply {
        secret: secret("yes"),
        save: false,
    });
    second.wait_for(READY);
    second.type_line("x");
    assert_eq!(harness.finish(&second), 0);
    assert_eq!(scratch.known_hosts().lines().count(), 1);
    assert_eq!(released(&harness.drain()), vec![host.uid]);
    let other = scratch.dir.join("otherkey");
    make_key(&other, "");
    fs::write(scratch.dir.join("known_hosts"), "").unwrap();
    scratch.know(&sshd, &other);
    let third = harness.connect(&scratch, &host, &[], expected());
    assert_eq!(harness.finish(&third), 255);
    third.wait_for("IDENTIFICATION HAS CHANGED");
    assert_eq!(dialogs(&harness.drain()), 0);
}

#[test]
fn a_jump_host_releases_each_secret_to_its_own_prompt() {
    let scratch = Scratch::new("jump");
    let outer = unique("pp jump");
    let inner = unique("pp target");
    let jump_key = scratch.key("id_jump", &outer);
    let target_key = scratch.key("id_target", &inner);
    let jump_sshd = scratch.sshd();
    let target_sshd = scratch.sshd();
    scratch.trust(&jump_sshd);
    scratch.trust(&target_sshd);
    let harness = Harness::vault();
    let jump = scratch.host(6, &jump_sshd, &jump_key);
    let mut target = scratch.host(7, &target_sshd, &target_key);
    target.jump = Some(jump.uid);
    harness.save(&jump, &outer);
    harness.save(&target, &inner);
    let expected = vec![
        scratch.expected(&target, &[&jump], true),
        scratch.expected(&jump, &[], true),
    ];
    let session = harness.connect(&scratch, &target, &[&jump], expected);
    session.wait_for(READY);
    session.type_line("through");
    session.wait_for("RUSTLE-ECHO:through");
    assert_eq!(harness.finish(&session), 0);
    let events = harness.drain();
    assert_eq!(released(&events), vec![jump.uid, target.uid]);
    assert_eq!(dialogs(&events), 0);
    for sshd in [&jump_sshd, &target_sshd] {
        let log = scratch.sshd_log(sshd);
        assert!(log.contains("Accepted publickey"), "{log}");
    }
}

#[test]
fn a_program_that_is_not_our_helper_gets_nothing_even_inside_ssh_with_the_token() {
    let scratch = Scratch::new("foreign");
    let passphrase = unique("pp foreign");
    let key = scratch.key("id_foreign", &passphrase);
    let sshd = scratch.sshd();
    scratch.trust(&sshd);
    let harness = Harness::memory();
    let host = scratch.host(8, &sshd, &key);
    harness.save(&host, &passphrase);
    let copy = scratch.dir.join("rustle-helper.exe");
    fs::copy(HELPER, &copy).unwrap();
    let expected = vec![scratch.expected(&host, &[], true)];
    let session = harness.connect_asking(&scratch, &host, &[], expected, &copy);
    assert!(matches!(
        harness.next(),
        BrokerEvent::Refused(Refusal::PeerUnknown)
    ));
    assert_eq!(harness.finish(&session), 255);
    assert_eq!(released(&harness.drain()), Vec::<HostUid>::new());
}

#[test]
fn the_real_helper_is_refused_with_a_wrong_token_or_outside_ssh() {
    let scratch = Scratch::new("refuse");
    let key = scratch.key("id_refuse", &unique("pp refuse"));
    let sshd = scratch.sshd();
    scratch.trust(&sshd);
    let harness = Harness::memory();
    let host = scratch.host(9, &sshd, &key);
    let expected = vec![scratch.expected(&host, &[], false)];
    let session = harness.connect(&scratch, &host, &[], expected);
    let dialog = harness.dialog();
    let helper = |token: Token| {
        Command::new(HELPER)
            .arg("x@127.0.0.1's password: ")
            .envs(harness.broker.askpass_env(&token))
            .output()
            .unwrap()
    };
    let wrong = helper(Token::from_bytes(random_bytes().unwrap()));
    assert_eq!((wrong.status.code(), wrong.stdout.len()), (Some(1), 0));
    assert!(matches!(
        harness.next(),
        BrokerEvent::Refused(Refusal::UnknownToken)
    ));
    let outside = helper(session.token);
    assert_eq!((outside.status.code(), outside.stdout.len()), (Some(1), 0));
    assert!(matches!(
        harness.next(),
        BrokerEvent::Refused(Refusal::NotDescendant(_))
    ));
    dialog.answer(DialogAnswer::Cancel);
    assert_eq!(harness.finish(&session), 255);
}

#[test]
fn closing_a_connection_leaves_no_ssh_and_no_helper() {
    let scratch = Scratch::new("close");
    let outer = unique("pp outer");
    let jump_key = scratch.key("id_outer", &outer);
    let target_key = scratch.key("id_inner", &unique("pp inner"));
    let jump_sshd = scratch.sshd();
    let target_sshd = scratch.sshd();
    scratch.trust(&jump_sshd);
    scratch.trust(&target_sshd);
    let harness = Harness::memory();
    let jump = scratch.host(10, &jump_sshd, &jump_key);
    let mut target = scratch.host(11, &target_sshd, &target_key);
    target.jump = Some(jump.uid);
    harness.save(&jump, &outer);
    let expected = vec![
        scratch.expected(&target, &[&jump], false),
        scratch.expected(&jump, &[], true),
    ];
    let session = harness.connect(&scratch, &target, &[&jump], expected);
    let dialog = harness.dialog();
    let port = jump_sshd.port.to_string();
    let mine = || {
        command_lines()
            .lines()
            .filter(|line| line.contains("id_inner") || line.contains(&port))
            .filter(|line| !line.contains("sshd"))
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    assert!(mine().len() >= 3, "{:?}", mine());
    session.pty.tree().hang_up().unwrap();
    until(
        || !session.pty.tree().alive(),
        || format!("still running: {:?}", mine()),
    );
    harness.finish(&session);
    assert_eq!(mine(), Vec::<String>::new());
    assert!(
        std::iter::from_fn(|| harness.events.recv_timeout(Duration::from_secs(5)).ok())
            .any(|event| matches!(event, BrokerEvent::DialogClosed { id, .. } if id == dialog.id))
    );
    assert!(!dialog.answer(DialogAnswer::Cancel));
}
