#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use rustle_core::platform::Platform;
use rustle_core::ports::SecretStore;
use rustle_core::secret::{MemorySecrets, Secret, SecretError, SecretId, Service};
use rustle_core::secret_worker::SecretWorker;
use rustle_core::shell::encode_hex;
use rustle_macos::{AskpassEndpoint, MacKeychain, descends_from, random_bytes};
use rustle_pty::{PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec};
use rustle_remote::{
    Action, AskNote, Auth, Broker, BrokerConfig, BrokerEvent, CommandOptions, ConnectionId, Dialog,
    DialogAnswer, Expected, Host, HostUid, Phase, QUIET_MS, Refusal, Registration, ReleaseFailure,
    SecretKind, Token, Wanted, effective_command, expected_for, parse_effective, ssh_command,
};

const HELPER: &str = env!("CARGO_BIN_EXE_rustle");
const SSH: &str = "/usr/bin/ssh";
const WAIT: Duration = Duration::from_secs(20);
const READY: &str = "RUSTLE-READY";
const SIZE: PtySize = PtySize {
    cols: 100,
    rows: 30,
    cell_width: 8,
    cell_height: 16,
};

const CONTAINER_VARIABLE: &str = "RUSTLE_TEST_SSHD";
const IMAGE: &str = "rustle-test-sshd";
const CONTAINER_USER: &str = "rustle";
const DOCKERFILE: &str = "FROM alpine:3\nRUN apk add --no-cache openssh-server openssh-server-pam linux-pam && ssh-keygen -A && adduser -D -s /bin/sh rustle\n";

static NEXT: AtomicU32 = AtomicU32::new(0);
static IMAGE_BUILT: OnceLock<bool> = OnceLock::new();

struct Scratch {
    dir: PathBuf,
    user: String,
}

struct Sshd {
    child: Child,
    port: u16,
}

struct Container {
    id: String,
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

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rustle-sshd-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let dir = dir.canonicalize().unwrap();
        let user = String::from_utf8(
            Command::new("/usr/bin/id")
                .arg("-un")
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();
        run(
            "/usr/bin/ssh-keygen",
            &["-q", "-t", "ed25519", "-N", "", "-C", "rustle-host", "-f"],
            &dir.join("hostkey"),
        );
        fs::write(dir.join("known_hosts"), "").unwrap();
        fs::write(dir.join("authorized_keys"), "").unwrap();
        let config = format!(
            "Host *\n  UserKnownHostsFile {known}\n  GlobalKnownHostsFile /dev/null\n  IdentityAgent none\n  IdentitiesOnly yes\n  StrictHostKeyChecking ask\n  UpdateHostKeys no\n  ControlMaster no\n  ControlPath none\n  ConnectTimeout 10\n  LogLevel ERROR\n  NumberOfPasswordPrompts 3\n  BatchMode no\n",
            known = dir.join("known_hosts").display()
        );
        fs::write(dir.join("ssh_config"), config).unwrap();
        Self { dir, user }
    }

    fn config(&self) -> String {
        self.dir.join("ssh_config").to_string_lossy().into_owned()
    }

    fn known_hosts(&self) -> String {
        fs::read_to_string(self.dir.join("known_hosts")).unwrap()
    }

    fn key(&self, name: &str, passphrase: &str) -> PathBuf {
        let path = self.dir.join(name);
        run(
            "/usr/bin/ssh-keygen",
            &[
                "-q",
                "-t",
                "ed25519",
                "-N",
                passphrase,
                "-C",
                "rustle-user",
                "-f",
            ],
            &path,
        );
        let public = fs::read_to_string(path.with_extension("pub")).unwrap();
        let mut keys = fs::OpenOptions::new()
            .append(true)
            .open(self.dir.join("authorized_keys"))
            .unwrap();
        keys.write_all(public.as_bytes()).unwrap();
        path
    }

    fn sshd(&self) -> Sshd {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let dir = self.dir.display();
        let config = format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {dir}/hostkey\nPidFile {dir}/sshd-{port}.pid\nAuthorizedKeysFile {dir}/authorized_keys\nUsePAM no\nStrictModes no\nPubkeyAuthentication yes\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin no\nAllowUsers {user}\nAllowTcpForwarding yes\nSetEnv ZDOTDIR={dir}\nForceCommand /bin/sh -c 'printf \"{READY}\\n\"; IFS= read -r line; printf \"RUSTLE-ECHO:%s\\n\" \"$line\"'\nLogLevel VERBOSE\n",
            user = self.user
        );
        let path = self.dir.join(format!("sshd-{port}.conf"));
        fs::write(&path, config).unwrap();
        let log = fs::File::create(self.dir.join(format!("sshd-{port}.log"))).unwrap();
        let child = Command::new("/usr/sbin/sshd")
            .arg("-f")
            .arg(&path)
            .args(["-D", "-e"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + WAIT;
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(
                Instant::now() < deadline,
                "sshd did not start: {}",
                self.sshd_log(port)
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        Sshd { child, port }
    }

    fn sshd_log(&self, port: u16) -> String {
        fs::read_to_string(self.dir.join(format!("sshd-{port}.log"))).unwrap_or_default()
    }

    fn trust(&self, sshd: &Sshd) {
        let public = fs::read_to_string(self.dir.join("hostkey.pub")).unwrap();
        let key: Vec<&str> = public.split_whitespace().take(2).collect();
        let mut known = fs::OpenOptions::new()
            .append(true)
            .open(self.dir.join("known_hosts"))
            .unwrap();
        writeln!(known, "[127.0.0.1]:{} {} {}", sshd.port, key[0], key[1]).unwrap();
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

    fn options(&self) -> (String, String) {
        (self.dir.to_string_lossy().into_owned(), self.config())
    }

    fn expected(&self, host: &Host, hops: &[&Host], stored: bool) -> Expected {
        let (home, config) = self.options();
        let options = CommandOptions {
            platform: Platform::MacOs,
            ssh: SSH,
            home: &home,
            config_file: Some(&config),
        };
        let command = effective_command(host, hops, &options).unwrap();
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
            Platform::MacOs,
            host,
            &effective,
            &home,
            &self.user,
            stored,
            false,
        )
    }

    fn trust_container(&self, container: &Container) {
        let public = docker_output(&[
            "exec",
            &container.id,
            "cat",
            "/etc/ssh/ssh_host_ed25519_key.pub",
        ]);
        let key: Vec<&str> = public.split_whitespace().take(2).collect();
        let mut known = fs::OpenOptions::new()
            .append(true)
            .open(self.dir.join("known_hosts"))
            .unwrap();
        writeln!(
            known,
            "[127.0.0.1]:{} {} {}",
            container.port, key[0], key[1]
        )
        .unwrap();
    }

    fn password_host(&self, byte: u8, container: &Container) -> Host {
        let mut host = Host::new(
            HostUid::from_bytes([byte; 16]),
            &format!("Container {byte}"),
            "127.0.0.1",
            0,
        );
        host.user = CONTAINER_USER.to_string();
        host.port = Some(container.port);
        host.auth = Auth::Password;
        host
    }

    fn files_contain(&self, needle: &[u8]) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut stack = vec![self.dir.clone()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if fs::read(&path).is_ok_and(|bytes| contains(&bytes, needle)) {
                    found.push(path);
                }
            }
        }
        found
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let keychain = self.dir.join("test.keychain-db");
        if keychain.exists() {
            let _ = Command::new("/usr/bin/security")
                .arg("delete-keychain")
                .arg(&keychain)
                .output();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Container {
    fn start(pam: bool, password: &str) -> Option<Self> {
        if std::env::var(CONTAINER_VARIABLE).as_deref() != Ok("1") {
            eprintln!("skipped: set {CONTAINER_VARIABLE}=1 with OrbStack running");
            return None;
        }
        assert!(
            *IMAGE_BUILT
                .get_or_init(|| docker_with_input(&["build", "-q", "-t", IMAGE, "-"], DOCKERFILE)),
            "docker build of {IMAGE} failed"
        );
        let id = docker_output(&[
            "run",
            "-d",
            "--rm",
            "-p",
            "127.0.0.1::22",
            IMAGE,
            "sleep",
            "600",
        ])
        .trim()
        .to_string();
        let mut container = Self { id, port: 0 };
        assert!(docker_with_input(
            &[
                "exec",
                "-i",
                &container.id,
                "sh",
                "-c",
                "cat > /etc/ssh/rustle.conf"
            ],
            &container_config(pam),
        ));
        assert!(docker_with_input(
            &["exec", "-i", &container.id, "chpasswd"],
            &format!("{CONTAINER_USER}:{password}\n"),
        ));
        docker_output(&[
            "exec",
            "-d",
            &container.id,
            "/usr/sbin/sshd",
            "-D",
            "-e",
            "-f",
            "/etc/ssh/rustle.conf",
        ]);
        let mapping = docker_output(&["port", &container.id, "22/tcp"]);
        container.port = mapping
            .lines()
            .next()
            .and_then(|line| line.rsplit(':').next())
            .and_then(|port| port.trim().parse().ok())
            .expect("no port mapping");
        container.wait_for_banner();
        Some(container)
    }

    fn wait_for_banner(&self) {
        let deadline = Instant::now() + WAIT;
        loop {
            let mut banner = [0u8; 4];
            let answered = TcpStream::connect(("127.0.0.1", self.port)).is_ok_and(|mut stream| {
                stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
                stream.read_exact(&mut banner).is_ok() && &banner == b"SSH-"
            });
            if answered {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "sshd in {} never answered",
                self.id
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["rm", "-f", &self.id])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn fresh_nonce() -> std::io::Result<String> {
    random_bytes::<8>().map(|bytes| encode_hex(&bytes))
}

fn fresh_token() -> std::io::Result<Token> {
    random_bytes().map(Token::from_bytes)
}

impl Harness {
    fn new(store: Arc<dyn SecretStore + Send + Sync>) -> Self {
        let worker = SecretWorker::start(Box::new(Shared(store.clone()))).unwrap();
        let (sender, events) = mpsc::channel();
        let sender = Mutex::new(sender);
        let now = Arc::new(AtomicI64::new(1_000_000));
        let clock = now.clone();
        let broker = Broker::start(
            BrokerConfig {
                helper: PathBuf::from(HELPER),
                clock: Arc::new(move || clock.load(Ordering::SeqCst)),
                on_event: Arc::new(move |event| {
                    let _ = sender.lock().unwrap().send(event);
                }),
            },
            Box::new(AskpassEndpoint::bind(&fresh_nonce().unwrap()).unwrap()),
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

    fn keychain(scratch: &Scratch) -> Self {
        Self::new(Arc::new(MacKeychain::throwaway(
            &scratch.dir.join("test.keychain-db"),
        )))
    }

    fn memory() -> Self {
        Self::new(Arc::new(MemorySecrets::new()))
    }

    fn save(&self, host: &Host, secret: &str) {
        self.store
            .set(
                &SecretId::host(&host.uid.to_string()),
                &Secret::from_text(secret).unwrap(),
                "Rustle — test",
            )
            .unwrap();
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
        let (home, config) = scratch.options();
        let command = ssh_command(
            target,
            hops,
            &CommandOptions {
                platform: Platform::MacOs,
                ssh: SSH,
                home: &home,
                config_file: Some(&config),
            },
        )
        .unwrap();
        self.spawn(
            scratch,
            PathBuf::from(&command.program),
            command.args,
            command.env,
            expected,
        )
    }

    fn spawn(
        &self,
        scratch: &Scratch,
        program: PathBuf,
        args: Vec<String>,
        extra: Vec<(String, String)>,
        expected: Vec<Expected>,
    ) -> Session {
        let token = fresh_token().unwrap();
        let id = self.broker.register(Registration {
            token,
            expected,
            labels: Vec::new(),
        });
        let mut env = vec![
            (
                "PATH".to_string(),
                "/usr/bin:/bin:/usr/sbin:/sbin".to_string(),
            ),
            (
                "HOME".to_string(),
                scratch.dir.to_string_lossy().into_owned(),
            ),
            ("TERM".to_string(), "xterm-256color".to_string()),
            ("LANG".to_string(), "en_US.UTF-8".to_string()),
        ];
        env.extend(extra);
        env.extend(self.broker.askpass_env(&token));
        let transcript = Arc::new(Mutex::new(Vec::new()));
        let output = transcript.clone();
        let (exited, exit) = mpsc::channel();
        let pty = PtyHandle::spawn(
            SpawnSpec {
                purpose: Purpose::Connection,
                program,
                argv0: None,
                args,
                cwd: scratch.dir.clone(),
                env,
                env_remove: Vec::new(),
                clear_env: true,
                size: SIZE,
            },
            PtyCallbacks {
                output: Box::new(move |bytes, _| output.lock().unwrap().extend_from_slice(bytes)),
                closed: Box::new(|| {}),
                exited: Box::new(move |code| {
                    let _ = exited.send(code);
                }),
            },
        )
        .unwrap();
        let ssh = i32::try_from(pty.pid()).unwrap();
        self.broker.attach(
            id,
            Arc::new(move |pid| descends_from(i32::try_from(pid).unwrap(), ssh)),
        );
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
        let code = session.exit.recv_timeout(WAIT).expect("ssh did not exit");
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
        let deadline = Instant::now() + WAIT;
        while !self.text().contains(needle) {
            assert!(
                Instant::now() < deadline,
                "never saw {needle:?} in {:?}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn type_line(&self, line: &str) {
        assert!(self.pty.write(format!("{line}\n").into_bytes()));
    }
}

fn run(program: &str, args: &[&str], last: &Path) {
    let status = Command::new(program).args(args).arg(last).status().unwrap();
    assert!(status.success(), "{program} failed");
}

fn docker_output(args: &[&str]) -> String {
    let output = Command::new("docker").args(args).output().unwrap();
    assert!(
        output.status.success(),
        "docker {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn docker_with_input(args: &[&str], input: &str) -> bool {
    let mut child = Command::new("docker")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait().unwrap().success()
}

fn container_config(pam: bool) -> String {
    let auth = if pam {
        "PasswordAuthentication no\nKbdInteractiveAuthentication yes\nUsePAM yes\nSshdSessionPath /usr/lib/ssh/sshd-session.pam\nSshdAuthPath /usr/lib/ssh/sshd-auth.pam\n"
    } else {
        "PasswordAuthentication yes\nKbdInteractiveAuthentication no\n"
    };
    format!(
        "Port 22\nHostKey /etc/ssh/ssh_host_ed25519_key\n{auth}PubkeyAuthentication no\nPermitRootLogin no\nAllowUsers {CONTAINER_USER}\nForceCommand /bin/sh -c 'printf \"{READY}\\n\"; IFS= read -r line; printf \"RUSTLE-ECHO:%s\\n\" \"$line\"'\nLogLevel VERBOSE\n"
    )
}

fn until_dialog(harness: &Harness) -> (Vec<BrokerEvent>, Dialog) {
    let mut before = Vec::new();
    loop {
        match harness.next() {
            BrokerEvent::Dialog(dialog) => return (before, dialog),
            other => before.push(other),
        }
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", fresh_nonce().unwrap())
}

fn secret(text: &str) -> Secret {
    Secret::from_text(text).unwrap()
}

fn kenns_known_hosts() -> Option<SystemTime> {
    let home = std::env::var_os("HOME")?;
    fs::metadata(Path::new(&home).join(".ssh/known_hosts"))
        .and_then(|meta| meta.modified())
        .ok()
}

fn processes(with_env: bool) -> String {
    let mut command = Command::new("/bin/ps");
    command.args(["-A", "-ww", "-o", "command="]);
    if with_env {
        command.arg("-E");
    }
    String::from_utf8_lossy(&command.output().unwrap().stdout).into_owned()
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
    let before = kenns_known_hosts();
    let scratch = Scratch::new("release");
    let passphrase = unique("pp-release");
    let key = scratch.key("id_release", &passphrase);
    let sshd = scratch.sshd();
    scratch.trust(&sshd);
    let harness = Harness::keychain(&scratch);
    let host = scratch.host(1, &sshd, &key);
    harness.save(&host, &passphrase);
    let session = harness.connect(
        &scratch,
        &host,
        &[],
        vec![scratch.expected(&host, &[], true)],
    );
    session.wait_for(READY);
    let listing = processes(false);
    let environments = processes(true);
    session.type_line("hello");
    session.wait_for("RUSTLE-ECHO:hello");
    assert_eq!(harness.finish(&session), 0);
    let events = harness.drain();
    assert_eq!(released(&events), vec![host.uid]);
    assert_eq!(dialogs(&events), 0);
    assert!(!listing.contains(&passphrase));
    assert!(!environments.contains(&passphrase));
    assert!(!session.text().contains(&passphrase));
    assert_eq!(
        scratch.files_contain(passphrase.as_bytes()),
        Vec::<PathBuf>::new()
    );
    assert_eq!(kenns_known_hosts(), before);
}

#[test]
fn a_wrong_stored_passphrase_is_released_once_then_asked() {
    let scratch = Scratch::new("wrong");
    let key = scratch.key("id_wrong", &unique("pp-right"));
    let sshd = scratch.sshd();
    scratch.trust(&sshd);
    let harness = Harness::memory();
    let host = scratch.host(2, &sshd, &key);
    harness.save(&host, "not-the-passphrase");
    let session = harness.connect(
        &scratch,
        &host,
        &[],
        vec![scratch.expected(&host, &[], true)],
    );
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
    let events = harness.drain();
    assert_eq!(dialogs(&events), 0);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BrokerEvent::Suspect { .. }))
    );
}

#[test]
fn a_typed_passphrase_is_saved_once_ssh_stays_quiet() {
    let scratch = Scratch::new("save");
    let passphrase = unique("pp-save");
    let key = scratch.key("id_save", &passphrase);
    let sshd = scratch.sshd();
    scratch.trust(&sshd);
    let harness = Harness::keychain(&scratch);
    let host = scratch.host(3, &sshd, &key);
    let session = harness.connect(
        &scratch,
        &host,
        &[],
        vec![scratch.expected(&host, &[], false)],
    );
    let dialog = harness.dialog();
    assert_eq!(
        dialog.action,
        Action::Ask {
            host: Some(host.uid),
            kind: SecretKind::Passphrase,
            note: AskNote::None
        }
    );
    assert_eq!(dialog.release, None);
    dialog.answer(DialogAnswer::Reply {
        secret: secret(&passphrase),
        save: true,
    });
    session.wait_for(READY);
    assert_eq!(harness.stored(&host), None);
    harness.commit();
    let mut saved = false;
    let deadline = Instant::now() + WAIT;
    while !saved && Instant::now() < deadline {
        if let BrokerEvent::Saved {
            host: uid, result, ..
        } = harness.next()
        {
            assert_eq!((uid, result), (host.uid, Ok(())));
            saved = true;
        }
    }
    assert!(saved);
    assert_eq!(harness.stored(&host), Some(secret(&passphrase)));
    session.type_line("bye");
    assert_eq!(harness.finish(&session), 0);
}

#[test]
fn a_typed_passphrase_ssh_rejects_is_never_saved() {
    let scratch = Scratch::new("discard");
    let key = scratch.key("id_discard", &unique("pp-real"));
    let sshd = scratch.sshd();
    scratch.trust(&sshd);
    let harness = Harness::memory();
    let host = scratch.host(4, &sshd, &key);
    let session = harness.connect(
        &scratch,
        &host,
        &[],
        vec![scratch.expected(&host, &[], false)],
    );
    harness.dialog().answer(DialogAnswer::Reply {
        secret: secret("typo"),
        save: true,
    });
    let again = harness.dialog();
    assert_eq!(
        again.action,
        Action::Ask {
            host: Some(host.uid),
            kind: SecretKind::Passphrase,
            note: AskNote::TryAgain
        }
    );
    again.answer(DialogAnswer::Cancel);
    assert_eq!(harness.finish(&session), 255);
    harness.commit();
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !harness
            .drain()
            .iter()
            .any(|event| matches!(event, BrokerEvent::Saved { .. }))
    );
    assert_eq!(harness.stored(&host), None);
}

#[test]
fn host_key_questions_go_to_the_user_and_a_changed_key_stops_ssh() {
    let scratch = Scratch::new("hostkey");
    let passphrase = unique("pp-hostkey");
    let key = scratch.key("id_hostkey", &passphrase);
    let sshd = scratch.sshd();
    let harness = Harness::memory();
    let host = scratch.host(5, &sshd, &key);
    harness.save(&host, &passphrase);
    let first = harness.connect(
        &scratch,
        &host,
        &[],
        vec![scratch.expected(&host, &[], true)],
    );
    let dialog = harness.dialog();
    let Action::ConfirmHostKey(text) = &dialog.action else {
        panic!("expected the host key question, got {:?}", dialog.action);
    };
    assert!(text.contains("(yes/no/[fingerprint])?"));
    assert!(text.contains(&sshd.port.to_string()));
    dialog.answer(DialogAnswer::Cancel);
    assert_eq!(harness.finish(&first), 255);
    assert_eq!(scratch.known_hosts(), "");
    let second = harness.connect(
        &scratch,
        &host,
        &[],
        vec![scratch.expected(&host, &[], true)],
    );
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
    run(
        "/usr/bin/ssh-keygen",
        &["-q", "-t", "ed25519", "-N", "", "-f"],
        &other,
    );
    let public = fs::read_to_string(other.with_extension("pub")).unwrap();
    let key: Vec<&str> = public.split_whitespace().take(2).collect();
    fs::write(
        scratch.dir.join("known_hosts"),
        format!("[127.0.0.1]:{} {} {}\n", sshd.port, key[0], key[1]),
    )
    .unwrap();
    let third = harness.connect(
        &scratch,
        &host,
        &[],
        vec![scratch.expected(&host, &[], true)],
    );
    assert_eq!(harness.finish(&third), 255);
    assert!(
        third.text().contains("IDENTIFICATION HAS CHANGED"),
        "{}",
        third.text()
    );
    assert_eq!(dialogs(&harness.drain()), 0);
}

#[test]
fn a_jump_host_releases_each_secret_to_its_own_prompt() {
    let scratch = Scratch::new("jump");
    let outer = unique("pp-jump");
    let inner = unique("pp-target");
    let jump_key = scratch.key("id_jump", &outer);
    let target_key = scratch.key("id_target", &inner);
    let jump_sshd = scratch.sshd();
    let target_sshd = scratch.sshd();
    scratch.trust(&jump_sshd);
    scratch.trust(&target_sshd);
    let harness = Harness::keychain(&scratch);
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
    assert!(
        scratch
            .sshd_log(jump_sshd.port)
            .contains("Accepted publickey")
    );
    assert!(
        scratch
            .sshd_log(target_sshd.port)
            .contains("Accepted publickey")
    );
}

#[test]
fn the_real_helper_is_refused_with_a_wrong_token_or_outside_ssh() {
    let scratch = Scratch::new("refuse");
    let key = scratch.key("id_refuse", &unique("pp-refuse"));
    let sshd = scratch.sshd();
    scratch.trust(&sshd);
    let harness = Harness::memory();
    let host = scratch.host(8, &sshd, &key);
    let session = harness.connect(
        &scratch,
        &host,
        &[],
        vec![scratch.expected(&host, &[], false)],
    );
    let dialog = harness.dialog();
    let socket = harness.broker.socket_path().to_path_buf();
    let helper = |token: String| {
        Command::new(HELPER)
            .arg("x@127.0.0.1's password: ")
            .env_clear()
            .env("RUSTLE_ASKPASS_SOCKET", &socket)
            .env("RUSTLE_ASKPASS_TOKEN", token)
            .output()
            .unwrap()
    };
    let wrong = helper(fresh_token().unwrap().to_hex());
    assert_eq!(wrong.status.code(), Some(1));
    assert!(wrong.stdout.is_empty());
    assert!(matches!(
        harness.next(),
        BrokerEvent::Refused(Refusal::UnknownToken)
    ));
    let outside = helper(session.token.to_hex());
    assert_eq!(outside.status.code(), Some(1));
    assert!(outside.stdout.is_empty());
    assert!(matches!(
        harness.next(),
        BrokerEvent::Refused(Refusal::NotDescendant(_))
    ));
    dialog.answer(DialogAnswer::Cancel);
    assert_eq!(harness.finish(&session), 255);
}

#[test]
fn killing_ssh_with_a_dialog_open_drops_the_request_and_the_helper() {
    let scratch = Scratch::new("kill");
    let key = scratch.key("id_kill", &unique("pp-kill"));
    let sshd = scratch.sshd();
    scratch.trust(&sshd);
    let harness = Harness::memory();
    let host = scratch.host(9, &sshd, &key);
    let session = harness.connect(
        &scratch,
        &host,
        &[],
        vec![scratch.expected(&host, &[], false)],
    );
    let dialog = harness.dialog();
    let marker = key.to_string_lossy().into_owned();
    assert!(
        processes(false)
            .lines()
            .any(|line| line.starts_with(HELPER) && line.contains(&marker))
    );
    let killed = Command::new("/bin/kill")
        .args(["-9", &session.pty.pid().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    harness.finish(&session);
    let mut closed = false;
    while let Ok(event) = harness.events.recv_timeout(Duration::from_secs(5)) {
        if matches!(event, BrokerEvent::DialogClosed { id, .. } if id == dialog.id) {
            closed = true;
            break;
        }
    }
    assert!(closed);
    let deadline = Instant::now() + WAIT;
    while processes(false)
        .lines()
        .any(|line| line.starts_with(HELPER) && line.contains(&marker))
    {
        assert!(Instant::now() < deadline, "the helper is still running");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!dialog.answer(DialogAnswer::Cancel));
}

#[test]
fn simulated_password_prompts_are_released_or_asked_by_principal() {
    let scratch = Scratch::new("password");
    let script = scratch.dir.join("fake-ssh");
    fs::write(
        &script,
        "#!/bin/sh\nfor attempt in 1 2; do\n  answer=$(\"$SSH_ASKPASS\" \"$1\") || exit 255\n  if [ \"$answer\" = \"$2\" ]; then printf 'LOGGED-IN\\n'; exit 0; fi\ndone\nexit 255\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let harness = Harness::memory();
    let mut host = Host::new(HostUid::from_bytes([10; 16]), "Db", "db.example", 0);
    host.auth = Auth::Password;
    host.user = "ana".to_string();
    harness.save(&host, "right");
    let expected = || {
        vec![Expected {
            platform: Platform::MacOs,
            host: host.uid,
            user: "ana".to_string(),
            hostname: "db.example".to_string(),
            wanted: Wanted::Password,
            stored: true,
            suspect: false,
        }]
    };
    let fake = |prompt: &str, answer: &str| {
        harness.spawn(
            &scratch,
            script.clone(),
            vec![prompt.to_string(), answer.to_string()],
            Vec::new(),
            expected(),
        )
    };
    let ok = fake("ana@db.example's password: ", "right");
    assert_eq!(harness.finish(&ok), 0);
    assert!(ok.text().contains("LOGGED-IN"));
    assert!(!ok.text().contains("right"));
    assert_eq!(released(&harness.drain()), vec![host.uid]);
    let stranger = fake("bob@db.example's password: ", "right");
    let dialog = harness.dialog();
    assert_eq!(
        dialog.action,
        Action::Ask {
            host: None,
            kind: SecretKind::Password,
            note: AskNote::None
        }
    );
    dialog.answer(DialogAnswer::Cancel);
    assert_eq!(harness.finish(&stranger), 255);
    let otp = fake("Password:", "123456");
    let dialog = harness.dialog();
    assert_eq!(dialog.action, Action::AskOther("Password:".to_string()));
    dialog.answer(DialogAnswer::Reply {
        secret: secret("123456"),
        save: true,
    });
    assert_eq!(harness.finish(&otp), 0);
    let changed = fake("ana@db.example's password: ", "new-password");
    let dialog = harness.dialog();
    assert_eq!(
        dialog.action,
        Action::Ask {
            host: Some(host.uid),
            kind: SecretKind::Password,
            note: AskNote::SavedRejected
        }
    );
    dialog.answer(DialogAnswer::Reply {
        secret: secret("new-password"),
        save: true,
    });
    assert_eq!(harness.finish(&changed), 0);
    let gone = Harness::new({
        let memory = MemorySecrets::new();
        memory.fail_with(Some(SecretError::Unavailable));
        Arc::new(memory)
    });
    let blocked = gone.spawn(
        &scratch,
        script.clone(),
        vec![
            "ana@db.example's password: ".to_string(),
            "right".to_string(),
        ],
        Vec::new(),
        expected(),
    );
    let dialog = gone.dialog();
    assert_eq!(
        dialog.release,
        Some(ReleaseFailure::Keychain(SecretError::Unavailable))
    );
    dialog.answer(DialogAnswer::Cancel);
    assert_eq!(gone.finish(&blocked), 255);
    assert!(matches!(
        gone.drain().last(),
        Some(BrokerEvent::Phase {
            phase: Phase::Ended(255),
            ..
        })
    ));
}

#[test]
fn a_stored_password_logs_in_to_a_real_sshd_and_leaks_nowhere() {
    let password = unique("pw-real");
    let Some(container) = Container::start(false, &password) else {
        return;
    };
    let before = kenns_known_hosts();
    let scratch = Scratch::new("container");
    scratch.trust_container(&container);
    let harness = Harness::keychain(&scratch);
    let host = scratch.password_host(11, &container);
    harness.save(&host, &password);
    let session = harness.connect(
        &scratch,
        &host,
        &[],
        vec![scratch.expected(&host, &[], true)],
    );
    session.wait_for(READY);
    let listing = processes(false);
    let environments = processes(true);
    session.type_line("hello");
    session.wait_for("RUSTLE-ECHO:hello");
    assert_eq!(harness.finish(&session), 0);
    let events = harness.drain();
    assert_eq!(released(&events), vec![host.uid]);
    assert_eq!(dialogs(&events), 0);
    assert!(!listing.contains(&password));
    assert!(!environments.contains(&password));
    assert!(!session.text().contains(&password));
    assert_eq!(
        scratch.files_contain(password.as_bytes()),
        Vec::<PathBuf>::new()
    );
    assert_eq!(kenns_known_hosts(), before);
}

#[test]
fn a_wrong_stored_password_is_released_once_then_asked_and_replaced() {
    let password = unique("pw-right");
    let Some(container) = Container::start(false, &password) else {
        return;
    };
    let scratch = Scratch::new("container-wrong");
    scratch.trust_container(&container);
    let harness = Harness::memory();
    let host = scratch.password_host(12, &container);
    harness.save(&host, "not-the-password");
    let session = harness.connect(
        &scratch,
        &host,
        &[],
        vec![scratch.expected(&host, &[], true)],
    );
    let (before, dialog) = until_dialog(&harness);
    assert_eq!(released(&before), vec![host.uid]);
    assert_eq!(
        dialog.action,
        Action::Ask {
            host: Some(host.uid),
            kind: SecretKind::Password,
            note: AskNote::SavedRejected
        }
    );
    dialog.answer(DialogAnswer::Reply {
        secret: secret(&password),
        save: true,
    });
    session.wait_for(READY);
    harness.commit();
    let deadline = Instant::now() + WAIT;
    let mut saved = false;
    while !saved && Instant::now() < deadline {
        if let BrokerEvent::Saved {
            host: uid, result, ..
        } = harness.next()
        {
            assert_eq!((uid, result), (host.uid, Ok(())));
            saved = true;
        }
    }
    assert!(saved);
    assert_eq!(harness.stored(&host), Some(secret(&password)));
    session.type_line("bye");
    session.wait_for("RUSTLE-ECHO:bye");
    assert_eq!(harness.finish(&session), 0);
    assert!(!released(&harness.drain()).contains(&host.uid));
}

#[test]
fn keyboard_interactive_prompts_from_real_pam_are_asked_not_answered() {
    let password = unique("pw-pam");
    let Some(container) = Container::start(true, &password) else {
        return;
    };
    let scratch = Scratch::new("container-pam");
    scratch.trust_container(&container);
    let harness = Harness::memory();
    let host = scratch.password_host(13, &container);
    harness.save(&host, &password);
    let session = harness.connect(
        &scratch,
        &host,
        &[],
        vec![scratch.expected(&host, &[], true)],
    );
    let (before, dialog) = until_dialog(&harness);
    assert_eq!(released(&before), Vec::<HostUid>::new());
    assert_eq!(
        dialog.action,
        Action::AskOther(format!("({CONTAINER_USER}@127.0.0.1) Password: "))
    );
    dialog.answer(DialogAnswer::Reply {
        secret: secret(&password),
        save: false,
    });
    session.wait_for(READY);
    session.type_line("otp");
    session.wait_for("RUSTLE-ECHO:otp");
    assert_eq!(harness.finish(&session), 0);
    assert_eq!(released(&harness.drain()), Vec::<HostUid>::new());
    assert!(!session.text().contains(&password));
}
