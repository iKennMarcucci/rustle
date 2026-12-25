mod probe;
mod server;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::dirs::{CONFIG_DIR, DATA_ROOT_VARIABLE};
use rustle_core::format;
use rustle_core::i18n::{Language, Text, text};
use rustle_core::platform::Platform;
use rustle_core::ports::SecretStore;
use rustle_core::secret::{KEYCHAIN_VARIABLE, Service};
use rustle_windows::SecretVault;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Accessibility::{
    UIA_CONTROLTYPE_ID, UIA_ComboBoxControlTypeId, UIA_EditControlTypeId,
    UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId, UIA_RadioButtonControlTypeId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_CONTROL, VK_RETURN};

use super::desktop::{Control, Desktop, Shown, capture, click, point_at, strike, wait_for};
use super::hands::{wheel, write};
use super::live::{readable, says};
use super::png;
use super::processes::{Process, family, left};
use crate::util::{XResult, io_context};
use probe::{crash, files_with, told_to};
use server::Server;

const RUNNER_VARIABLE: &str = "GITHUB_ACTIONS";
const SSH_CONFIG_VARIABLE: &str = "RUSTLE_SSH_CONFIG";
const SECRETS: &str = "rustle-ssh-suite";
const AREA: [i32; 4] = [0, 0, 1000, 726];
const START: Duration = Duration::from_secs(30);
const REPLY: Duration = Duration::from_secs(15);
const LOGIN: Duration = Duration::from_secs(90);
const ATTEMPT: Duration = Duration::from_secs(6);
const SETTLED: Duration = Duration::from_secs(12);
const GONE: Duration = Duration::from_secs(12);
const UNREACHABLE: Duration = Duration::from_secs(5);
const LIVELY: Duration = Duration::from_secs(2);
const GATE: &str = "Gate";
const INSIDE: &str = "Inside";
const CHANGED_KEY: &str = "REMOTE HOST IDENTIFICATION HAS CHANGED";
const CRASH_CODE: &str = "0xC0000005";
const EVERY_USER: &str = "Users";
const PROOFS: [&str; 5] = [
    "gate.txt",
    "saved.txt",
    "inside.txt",
    "quit.txt",
    "crash.txt",
];
const OURS: [&str; 2] = ["ssh.exe", "rustle-helper.exe"];

struct Rustle {
    child: Child,
    root: PathBuf,
}

struct Visit<'a> {
    rustle: Rustle,
    window: Shown,
    server: &'a Server,
    desktop: &'a Desktop,
    folder: &'a Path,
    language: Language,
}

impl Drop for Rustle {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for service in Service::ALL {
            let _ = SecretVault::throwaway(SECRETS).delete_all(service);
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Uses the Control tab against an ssh server made for this run, and looks for its secrets everywhere.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
/// * `language` - `en` or `es`.
///
/// # Errors
/// Returns the first thing that did not work, after a picture of the window.
pub fn check(program: &Path, folder: &Path, language: &str) -> XResult<()> {
    if std::env::var_os(RUNNER_VARIABLE).is_none() {
        return Err("this suite makes a user of Windows, so it only runs on a CI runner".into());
    }
    let language = match language {
        "en" => Language::En,
        "es" => Language::Es,
        other => return Err(format!("no language {other}")),
    };
    fs::create_dir_all(folder).map_err(io_context("create the picture folder"))?;
    let desktop = Desktop::connect()?;
    let server = Server::start()?;
    let mut visit = Visit::start(program, &server, &desktop, folder, language)?;
    let done = visit.run().and_then(|()| visit.quit_while_connected());
    let done = done.and_then(|()| visit.crash(program));
    if done.is_err() && visit.window.is_open() {
        visit.picture("failed")?;
    }
    done?;
    visit.logins()
}

/// Starts Rustle with folders, secrets and ssh settings of its own.
///
/// # Arguments
/// * `program` - The program.
/// * `root` - Its folders.
/// * `server` - The server whose settings ssh reads.
///
/// # Returns
/// The process and its window, at a known place.
///
/// # Errors
/// Returns an error when the program does not start.
fn open(program: &Path, root: &Path, server: &Server) -> XResult<(Child, Shown)> {
    let child = Command::new(program)
        .env(DATA_ROOT_VARIABLE, root)
        .env(KEYCHAIN_VARIABLE, SECRETS)
        .env(SSH_CONFIG_VARIABLE, server.client_config())
        .spawn()
        .map_err(io_context("start Rustle"))?;
    let window = wait_for("the main window", START, || {
        Shown::find(child.id(), "Rustle")
    })?;
    window.place(AREA)?;
    Ok((child, window))
}

impl<'a> Visit<'a> {
    /// Starts Rustle on folders of its own, with the server's settings for ssh.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `server` - The server.
    /// * `desktop` - The connection to UI Automation.
    /// * `folder` - Where the pictures go.
    /// * `language` - The language of its texts.
    ///
    /// # Returns
    /// The visit, with the window open.
    ///
    /// # Errors
    /// Returns an error when the folders or the program fail.
    fn start(
        program: &Path,
        server: &'a Server,
        desktop: &'a Desktop,
        folder: &'a Path,
        language: Language,
    ) -> XResult<Self> {
        let root = std::env::temp_dir().join(format!("rustle-ssh-{}", std::process::id()));
        let settings = root.join(CONFIG_DIR);
        fs::create_dir_all(&settings).map_err(io_context("create the settings folder"))?;
        let name = code(language);
        fs::write(
            settings.join("config.toml"),
            format!("[general]\nlanguage = \"{name}\"\n"),
        )
        .map_err(io_context("write the settings"))?;
        let (child, window) = open(program, &root, server)?;
        Ok(Self {
            rustle: Rustle { child, root },
            window,
            server,
            desktop,
            folder,
            language,
        })
    }

    /// Does what a user would do, from the first host to a server that changed.
    ///
    /// # Errors
    /// Returns the first thing that did not work.
    fn run(&self) -> XResult<()> {
        self.press(self.say(Text::TabControl))?;
        self.picture("list-from-the-config")?;
        self.add_gate()?;
        self.password()?;
        self.saved_password()?;
        self.add_inside()?;
        self.jump()?;
        self.close_while_connected()?;
        self.changed_host_key()?;
        self.exposed_key()?;
        self.far_key()?;
        self.missing_client()
    }

    /// Saves a host that asks for a password, without giving it.
    ///
    /// # Errors
    /// Returns an error when the form does not take it.
    fn add_gate(&self) -> XResult<()> {
        self.press(self.say(Text::NewHost))?;
        self.fill(Text::Name, GATE)?;
        self.fill(Text::HostAddress, "127.0.0.1")?;
        self.shows(self.say(Text::AgentOff), REPLY)?;
        self.picture("form-agent-off")?;
        self.fill(Text::HostUser, &self.server.user)?;
        self.fill(Text::HostPort, &self.server.ports[0].to_string())?;
        self.pick(UIA_RadioButtonControlTypeId, self.say(Text::AuthPassword))?;
        self.press(self.say(Text::SaveOutput))?;
        self.picture("form-password")?;
        self.press(self.say(Text::Save))?;
        self.row(GATE).map(|_| ())
    }

    /// Trusts the server, mistypes the password, types it and saves it.
    ///
    /// # Errors
    /// Returns an error when a question is missing or the login fails.
    fn password(&self) -> XResult<()> {
        self.connect(GATE)?;
        self.trust("question-host-key")?;
        let question = format::secret_title(self.language, false, GATE);
        self.shows(&question, REPLY)?;
        self.picture("question-password")?;
        self.answer("a wrong password", &question)?;
        self.shows(&question, REPLY)?;
        self.picture("question-password-again")?;
        self.keeps_quiet()?;
        self.answer(&self.server.password, &question)?;
        self.prove_first_login("echo %USERNAME%", "gate.txt", &self.server.user)?;
        self.keeps_quiet()?;
        thread::sleep(SETTLED);
        self.picture("connected")?;
        self.disconnect()
    }

    /// Connects again with the saved password, which asks nothing.
    ///
    /// # Errors
    /// Returns an error when it does not log in by itself.
    fn saved_password(&self) -> XResult<()> {
        self.connect(GATE)?;
        self.prove("echo %USERNAME%", "saved.txt", &self.server.user)?;
        self.keeps_quiet()?;
        self.disconnect()
    }

    /// Saves a host with a key behind the first one.
    ///
    /// # Errors
    /// Returns an error when the form does not take it.
    fn add_inside(&self) -> XResult<()> {
        self.press(self.say(Text::NewHost))?;
        self.fill(Text::Name, INSIDE)?;
        self.fill(Text::HostAddress, "127.0.0.1")?;
        self.fill(Text::HostPort, &self.server.ports[1].to_string())?;
        self.pick(UIA_RadioButtonControlTypeId, self.say(Text::AuthKey))?;
        self.fill(Text::IdentityFile, &self.server.key().to_string_lossy())?;
        self.picture("form-key")?;
        wheel(-10)?;
        self.pick(UIA_ComboBoxControlTypeId, self.say(Text::JumpHost))?;
        self.pick(UIA_MenuItemControlTypeId, GATE)?;
        self.picture("form-jump")?;
        self.press(self.say(Text::Save))?;
        self.row(INSIDE).map(|_| ())
    }

    /// Logs in through the first host with its saved password and a passphrase typed now.
    ///
    /// # Errors
    /// Returns an error when a question is missing or the login fails.
    fn jump(&self) -> XResult<()> {
        self.connect(INSIDE)?;
        self.trust("question-host-key-inside")?;
        let question = format::secret_title(self.language, true, INSIDE);
        self.shows(&question, REPLY)?;
        self.picture("question-passphrase")?;
        self.answer(&self.server.passphrase, &question)?;
        let own = Command::new("whoami.exe")
            .output()
            .map_err(io_context("ask for this user's name"))?;
        self.prove("whoami", "inside.txt", readable(&own.stdout).trim())?;
        let clients = self.ours()?;
        let through = clients
            .iter()
            .filter_map(|process| told_to(process.id).ok())
            .any(|told| told.contains("-W"));
        if clients.len() < 2 || !through {
            return Err("the second login did not go through the first host".to_string());
        }
        self.picture("connected-through-a-jump-host")?;
        self.keeps_quiet()
    }

    /// Closes the session of a live connection and waits until its programs are gone.
    ///
    /// # Errors
    /// Returns an error when one stays.
    fn close_while_connected(&self) -> XResult<()> {
        let clients = self.ours()?;
        self.press(self.say(Text::TabSessions))?;
        let row = self.row(INSIDE)?;
        self.press_in(&row, Text::CloseSession)?;
        self.shows(self.say(Text::DisconnectTitle), REPLY)?;
        self.picture("question-close")?;
        self.press(self.say(Text::DisconnectAndClose))?;
        self.gone(&clients)?;
        println!("ssh: closing the tab ended {} programs", clients.len());
        self.press(self.say(Text::TabControl))
    }

    /// Connects to a server whose key is not the remembered one, which ssh refuses.
    ///
    /// # Errors
    /// Returns an error when it asks or connects.
    fn changed_host_key(&self) -> XResult<()> {
        self.server.change_host_key()?;
        self.fails(GATE, "changed-host-key")
    }

    /// Opens the form of a host whose key other users of the PC can read.
    ///
    /// # Errors
    /// Returns an error when the form does not say who.
    fn exposed_key(&self) -> XResult<()> {
        self.server.expose_key()?;
        let row = self.row(INSIDE)?;
        self.press_in(&row, Text::EditHost)?;
        self.shows(&format::key_exposed(self.language, EVERY_USER), REPLY)?;
        self.picture("form-key-exposed")?;
        self.press(self.say(Text::Cancel))
    }

    /// Names a key on a computer that does not answer and checks that the window goes on meanwhile.
    ///
    /// # Errors
    /// Returns an error when the window waits too, or when that computer answers and nothing is proved.
    fn far_key(&self) -> XResult<()> {
        let key = self.server.far_key()?;
        self.press(self.say(Text::NewHost))?;
        self.pick(UIA_RadioButtonControlTypeId, self.say(Text::AuthKey))?;
        self.fill(Text::IdentityFile, &key.to_string_lossy())?;
        let look = thread::spawn(move || {
            let start = Instant::now();
            (key.exists(), start.elapsed())
        });
        self.fill(Text::Name, INSIDE)?;
        self.picture("form-far-key")?;
        let mut slowest = Duration::ZERO;
        while !look.is_finished() {
            let start = Instant::now();
            self.desktop.controls(self.window)?;
            slowest = slowest.max(start.elapsed());
        }
        let (found, wait) = look.join().map_err(|_| "the look at a far key broke")?;
        if found || wait < UNREACHABLE {
            return Err(format!(
                "a far key answered in {wait:?}, which proves nothing"
            ));
        }
        if slowest > LIVELY {
            return Err(format!("the window stopped {slowest:?} for a far key"));
        }
        println!("ssh: a far key took {wait:?}, the window at most {slowest:?}");
        self.shows(self.say(Text::IdentityMissing), REPLY)?;
        self.press(self.say(Text::Cancel))?;
        self.press(self.say(Text::Discard))
    }

    /// Connects on a PC without the ssh client of Windows.
    ///
    /// # Errors
    /// Returns an error when it does not end at once.
    fn missing_client(&self) -> XResult<()> {
        let _hidden = self.server.hide_client()?;
        self.fails(GATE, "missing-ssh")
    }

    /// Closes Rustle while a connection is live and looks for the secrets in everything it saved.
    ///
    /// # Errors
    /// Returns an error when it does not ask, a program stays, a secret was written or the output was not saved.
    fn quit_while_connected(&mut self) -> XResult<()> {
        self.server.forget_host_keys()?;
        self.connect(GATE)?;
        self.trust("question-host-key-before-quitting")?;
        self.prove("echo %USERNAME%", "quit.txt", &self.server.user)?;
        let clients = self.ours()?.len();
        if clients == 0 {
            return Err("no ssh was live when closing Rustle".to_string());
        }
        let started = family(self.rustle.child.id())?;
        let close = self.first(self.say(Text::Close))?;
        aim(close.area)?;
        click()?;
        self.shows(self.say(Text::QuitBusyTitle), REPLY)?;
        self.picture("question-quit")?;
        self.press(self.say(Text::StopAndQuit))?;
        wait_for("ending Rustle", GONE, || {
            self.rustle.child.try_wait().ok().flatten()
        })?;
        self.gone(&started)?;
        println!("ssh: closing Rustle ended {clients} programs of a live connection");
        let missing = self.say(Text::SshMissing);
        let missing = missing.split('.').next().unwrap_or(missing);
        let markers = ["gate.txt", "quit.txt"].map(|name| self.marker(name));
        self.saved(&[&markers[0], &markers[1], CHANGED_KEY, missing])?;
        println!("ssh: no secret in what Rustle saved and logged");
        Ok(())
    }

    /// Opens Rustle again, logs in with the saved password and breaks it while the connection is live.
    ///
    /// # Arguments
    /// * `program` - The program.
    ///
    /// # Errors
    /// Returns an error when ssh outlives Rustle, or when it left no crash file or one with a secret.
    fn crash(&mut self, program: &Path) -> XResult<()> {
        (self.rustle.child, self.window) = open(program, &self.rustle.root, self.server)?;
        self.server.forget_host_keys()?;
        self.press(self.say(Text::TabControl))?;
        self.connect(GATE)?;
        self.trust("question-host-key-again")?;
        self.prove("echo %USERNAME%", "crash.txt", &self.server.user)?;
        let clients = self.ours()?;
        crash(self.rustle.child.id())?;
        wait_for("ending Rustle by a crash", GONE, || {
            self.rustle.child.try_wait().ok().flatten()
        })?;
        self.gone(&clients)?;
        self.saved(&[CRASH_CODE])?;
        println!(
            "ssh: a crash ended {} programs and left no secret",
            clients.len()
        );
        Ok(())
    }

    /// Looks through everything Rustle saved for what must be there and for the secrets.
    ///
    /// # Arguments
    /// * `expected` - The texts that must be there.
    ///
    /// # Errors
    /// Returns an error when one is missing or a secret was written.
    fn saved(&self, expected: &[&str]) -> XResult<()> {
        let texts = [&self.secrets()[..], expected].concat();
        let found = files_with(&self.rustle.root, &texts)?;
        let (secret, expected_in) = found.split_at(texts.len() - expected.len());
        if let Some(files) = secret.iter().find(|files| !files.is_empty()) {
            return Err(format!("a secret was written to {files:?}"));
        }
        match expected_in.iter().position(Vec::is_empty) {
            Some(missing) => Err(format!(
                "nothing Rustle saved holds \"{}\"",
                expected[missing]
            )),
            None => Ok(()),
        }
    }

    /// Stops the server and checks that it saw every kind of login.
    ///
    /// # Errors
    /// Returns an error when one is missing.
    fn logins(&self) -> XResult<()> {
        let log = self.server.log()?;
        let user = &self.server.user;
        for login in [
            format!("Failed password for {user}"),
            format!("Accepted password for {user}"),
            "Accepted publickey for".to_string(),
        ] {
            let count = log.matches(&login).count();
            if count == 0 {
                return Err(format!("the server never logged \"{login}\""));
            }
            println!(
                "ssh: the server logged \"{}\" {count} times",
                login.replace(user, "…")
            );
        }
        Ok(())
    }

    fn say(&self, key: Text) -> &'static str {
        text(Platform::Windows, self.language, key)
    }

    fn secrets(&self) -> [&str; 2] {
        [&self.server.password, &self.server.passphrase]
    }

    fn marker(&self, name: &str) -> String {
        format!("RUSTLE-{name}-{}", self.server.ports[0])
    }

    /// Finds the visible controls that fit, from the top.
    ///
    /// # Arguments
    /// * `what` - What is looked for, for the error.
    /// * `limit` - How long to wait for the first.
    /// * `fits` - Tells whether a control is wanted.
    ///
    /// # Returns
    /// The controls.
    ///
    /// # Errors
    /// Returns an error when none appears.
    fn all(
        &self,
        what: &str,
        limit: Duration,
        fits: impl Fn(&Control) -> bool,
    ) -> XResult<Vec<Control>> {
        wait_for(&format!("showing \"{what}\""), limit, || {
            let mut found: Vec<Control> = self
                .desktop
                .controls(self.window)
                .ok()?
                .into_iter()
                .filter(|control| control.area.right > control.area.left && fits(control))
                .collect();
            found.sort_by_key(|control| control.area.top);
            (!found.is_empty()).then_some(found)
        })
    }

    fn shows(&self, name: &str, limit: Duration) -> XResult<()> {
        self.all(name, limit, |control| control.name == name)
            .map(|_| ())
    }

    fn first(&self, name: &str) -> XResult<Control> {
        self.all(name, REPLY, |control| control.name == name)
            .map(|mut found| found.remove(0))
    }

    fn row(&self, name: &str) -> XResult<Control> {
        self.last(UIA_ListItemControlTypeId, name)
    }

    fn last(&self, kind: UIA_CONTROLTYPE_ID, name: &str) -> XResult<Control> {
        let mut found = self.all(name, REPLY, |control| {
            control.kind == kind && control.name == name
        })?;
        found.pop().ok_or_else(|| format!("no {name}"))
    }

    fn press(&self, name: &str) -> XResult<()> {
        let mut found = self.all(name, REPLY, |control| control.name == name)?;
        let area = found.pop().map(|control| control.area).unwrap_or_default();
        aim(area)?;
        click()
    }

    fn pick(&self, kind: UIA_CONTROLTYPE_ID, name: &str) -> XResult<()> {
        aim(self.last(kind, name)?.area)?;
        click()
    }

    fn press_in(&self, row: &Control, name: Text) -> XResult<()> {
        let name = self.say(name);
        let found = self.all(name, REPLY, |control| {
            let middle = (control.area.top + control.area.bottom) / 2;
            control.name == name && middle > row.area.top && middle < row.area.bottom
        })?;
        aim(found[0].area)?;
        click()
    }

    fn fill(&self, field: Text, value: &str) -> XResult<()> {
        self.pick(UIA_EditControlTypeId, self.say(field))?;
        strike(&[VK_CONTROL, VIRTUAL_KEY(u16::from(b'A'))])?;
        write(value)
    }

    fn connect(&self, host: &str) -> XResult<()> {
        self.press_in(&self.row(host)?, Text::Connect)
    }

    fn trust(&self, picture: &str) -> XResult<()> {
        let title = self.say(Text::HostKeyTitle);
        self.shows(title, REPLY)?;
        self.picture(picture)?;
        self.press(self.say(Text::TrustAndConnect))?;
        wait_for("closing the question about a key", REPLY, || {
            let shown = self.desktop.controls(self.window).ok()?;
            (!shown.iter().any(|control| control.name == title)).then_some(())
        })
    }

    /// Types the answer to a question and waits until it is gone or asked again, which changes its size.
    ///
    /// # Arguments
    /// * `secret` - The answer.
    /// * `question` - The dialog's title.
    ///
    /// # Errors
    /// Returns an error when the question stays.
    fn answer(&self, secret: &str, question: &str) -> XResult<()> {
        let asked = self.first(question)?.area;
        write(secret)?;
        strike(&[VK_RETURN])?;
        wait_for("taking an answer", REPLY, || {
            let shown = self.desktop.controls(self.window).ok()?;
            let same = |control: &Control| control.name == question && control.area == asked;
            (!shown.iter().any(same)).then_some(())
        })
    }

    /// Types a command on the server once and compares the whole answer.
    ///
    /// # Arguments
    /// * `command` - The command.
    /// * `name` - The file its answer goes to.
    /// * `wanted` - All that it must print.
    ///
    /// # Errors
    /// Returns an error when nothing answers or a letter is wrong.
    fn prove(&self, command: &str, name: &str, wanted: &str) -> XResult<()> {
        self.try_once(command, name, wanted, LOGIN)
    }

    /// Types a command at the first login of a user, again while nothing answers, because Windows makes the user's folders meanwhile.
    ///
    /// # Arguments
    /// * `command` - The command.
    /// * `name` - The file its answer goes to.
    /// * `wanted` - All that it must print.
    ///
    /// # Errors
    /// Returns an error when nothing ever answers or a letter is wrong.
    fn prove_first_login(&self, command: &str, name: &str, wanted: &str) -> XResult<()> {
        let start = Instant::now();
        loop {
            match self.try_once(command, name, wanted, ATTEMPT) {
                Err(error) if self.server.proofs()?.is_empty() && start.elapsed() < LOGIN => {
                    println!("ssh: typed again at the first login: {error}");
                }
                answer => return answer,
            }
        }
    }

    fn try_once(&self, command: &str, name: &str, wanted: &str, limit: Duration) -> XResult<()> {
        let proof = self.server.proof(name);
        let line = format!(
            "echo {} & {command}>\"{}\"",
            self.marker(name),
            proof.display()
        );
        write(&line)?;
        strike(&[VK_RETURN])?;
        let answer = says(&proof, wanted, limit);
        let mut strange = self.server.proofs()?;
        strange.retain(|left| !PROOFS.contains(&left.as_str()));
        if !strange.is_empty() {
            return Err(format!("`{line}` left {strange:?}"));
        }
        answer.map_err(|error| format!("`{line}` {error}"))
    }

    /// Hangs up with the button and waits until ssh is gone.
    ///
    /// # Errors
    /// Returns an error when it stays.
    fn disconnect(&self) -> XResult<()> {
        let clients = self.ours()?;
        self.press(self.say(Text::Disconnect))?;
        self.shows(self.say(Text::Reconnect), REPLY)?;
        self.gone(&clients)
    }

    /// Lists the ssh clients and helpers Rustle has running.
    ///
    /// # Returns
    /// The processes.
    ///
    /// # Errors
    /// Returns an error when Windows does not list the processes.
    fn ours(&self) -> XResult<Vec<Process>> {
        let mut found = family(self.rustle.child.id())?;
        found.retain(|process| OURS.contains(&process.name.to_lowercase().as_str()));
        Ok(found)
    }

    fn gone(&self, processes: &[Process]) -> XResult<()> {
        wait_for("ending every program of a connection", GONE, || {
            left(processes).ok()?.is_empty().then_some(())
        })
    }

    /// Connects to a host that cannot be reached and waits for the end.
    ///
    /// # Arguments
    /// * `host` - The host.
    /// * `picture` - The name of the picture of what it says.
    ///
    /// # Errors
    /// Returns an error when it goes on or leaves ssh running.
    fn fails(&self, host: &str, picture: &str) -> XResult<()> {
        self.connect(host)?;
        thread::sleep(ATTEMPT);
        self.shows(self.say(Text::Reconnect), REPLY)?;
        self.picture(picture)?;
        match self.ours()?.len() {
            0 => Ok(()),
            count => Err(format!("{count} programs stayed after a failed connection")),
        }
    }

    /// Looks for the secrets in the command line and the variables of Rustle and everything it started.
    ///
    /// # Errors
    /// Returns an error naming the program that shows one, or when ssh could not be looked at.
    fn keeps_quiet(&self) -> XResult<()> {
        let mut clients = 0;
        for process in family(self.rustle.child.id())? {
            let Ok(told) = told_to(process.id) else {
                continue;
            };
            if self.secrets().iter().any(|secret| told.contains(secret)) {
                return Err(format!("{} was told a secret", process.name));
            }
            if told.contains("SSH_ASKPASS_REQUIRE=force") {
                clients += 1;
            }
        }
        match clients {
            0 => Err("no ssh could be looked at".to_string()),
            _ => Ok(()),
        }
    }

    fn picture(&self, name: &str) -> XResult<()> {
        thread::sleep(Duration::from_millis(600));
        let (width, pixels) = capture(self.window.area()?)?;
        let file = format!("ssh-{}-{name}.png", code(self.language));
        fs::write(self.folder.join(file), png::encode(width, &pixels))
            .map_err(io_context("write a picture"))
    }
}

fn code(language: Language) -> &'static str {
    match language {
        Language::En => "en",
        Language::Es => "es",
    }
}

fn aim(area: RECT) -> XResult<()> {
    point_at((area.left + area.right) / 2, (area.top + area.bottom) / 2)
}
