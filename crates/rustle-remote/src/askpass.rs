use rustle_core::path_style::is_separator;
use rustle_core::platform::Platform;

use crate::command::Effective;
use crate::ids::HostUid;
use crate::model::{Auth, Host, SecretKind};

pub const QUIET_MS: i64 = 10_000;
const PASSWORD_SUFFIX: &str = "'s password: ";
const PASSPHRASE_PREFIX: &str = "Enter passphrase for key '";
const PASSPHRASE_SUFFIX: &str = "': ";
const PROMPT_PATH_LIMIT: usize = 100;
const HOST_KEY_PREFIX: &str = "The authenticity of host ";
const HOST_KEY_QUESTION: &str = "(yes/no/[fingerprint])? ";
const HOST_KEY_RETRY: &str = "Please type 'yes', 'no' or the fingerprint: ";
const KIND_CONFIRM: &str = "confirm";
const KIND_NONE: &str = "none";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    Answer,
    Confirm,
    Notice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prompt {
    Password { user: String, host: String },
    Passphrase { key: String },
    HostKey { text: String },
    Confirm { text: String },
    Notice { text: String },
    Other { text: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    Password,
    Passphrase(String),
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expected {
    pub platform: Platform,
    pub host: HostUid,
    pub user: String,
    pub hostname: String,
    pub wanted: Wanted,
    pub stored: bool,
    pub suspect: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskNote {
    None,
    SavedRejected,
    TryAgain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Release(HostUid),
    Ask {
        host: Option<HostUid>,
        kind: SecretKind,
        note: AskNote,
    },
    ConfirmHostKey(String),
    Confirm(String),
    Show(String),
    AskOther(String),
    Refuse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Store(HostUid),
    Suspect(HostUid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Authenticating,
    Connected,
    Ended(i32),
}

#[derive(Debug, Clone)]
pub struct Connection {
    expected: Vec<Expected>,
    phase: Phase,
    released: Vec<HostUid>,
    rejected: Vec<HostUid>,
    typed: Vec<HostUid>,
    pending: Vec<HostUid>,
    waiting: bool,
    last_answer_ms: Option<i64>,
}

impl PromptKind {
    /// Reads ssh's `SSH_ASKPASS_PROMPT` value.
    ///
    /// # Arguments
    /// * `value` - The variable's value, when set.
    ///
    /// # Returns
    /// `Confirm` for `confirm`, `Notice` for `none`, else `Answer`.
    pub fn from_env(value: Option<&str>) -> Self {
        match value {
            Some(KIND_CONFIRM) => PromptKind::Confirm,
            Some(KIND_NONE) => PromptKind::Notice,
            _ => PromptKind::Answer,
        }
    }
}

/// Recognizes what ssh is asking for.
///
/// # Arguments
/// * `kind` - The prompt kind ssh announced.
/// * `text` - The prompt text ssh passed to the helper.
///
/// # Returns
/// The prompt; unknown text is `Other`, which is never answered by Rustle.
pub fn classify(kind: PromptKind, text: &str) -> Prompt {
    let owned = || text.to_string();
    match kind {
        PromptKind::Notice => return Prompt::Notice { text: owned() },
        PromptKind::Confirm => return Prompt::Confirm { text: owned() },
        PromptKind::Answer => {}
    }
    if let Some((user, host)) = password_principal(text) {
        return Prompt::Password { user, host };
    }
    if let Some(key) = text
        .strip_prefix(PASSPHRASE_PREFIX)
        .and_then(|rest| rest.strip_suffix(PASSPHRASE_SUFFIX))
        .filter(|key| !key.is_empty() && !key.contains('\n'))
    {
        return Prompt::Passphrase {
            key: key.to_string(),
        };
    }
    if (text.starts_with(HOST_KEY_PREFIX) && text.ends_with(HOST_KEY_QUESTION))
        || text == HOST_KEY_RETRY
    {
        return Prompt::HostKey { text: owned() };
    }
    Prompt::Other { text: owned() }
}

/// Builds what the decisions expect from one host of the chain.
///
/// # Arguments
/// * `platform` - Whose paths they are.
/// * `host` - The saved host.
/// * `effective` - What `ssh -G` resolved for it, empty when that failed.
/// * `home` - The home folder, for `~/` identities.
/// * `local_user` - The user ssh falls back to when nothing names one.
/// * `stored` - Whether its secret is in the Keychain.
/// * `suspect` - Whether that secret was refused before.
///
/// # Returns
/// The principal ssh will name in its prompt and the secret it may ask for.
pub fn expected_for(
    platform: Platform,
    host: &Host,
    effective: &Effective,
    home: &str,
    local_user: &str,
    stored: bool,
    suspect: bool,
) -> Expected {
    let user = effective
        .user
        .clone()
        .or_else(|| (!host.user.is_empty()).then(|| host.user.clone()))
        .unwrap_or_else(|| local_user.to_string());
    let hostname = effective
        .prompt_host()
        .map_or_else(|| host.address.clone(), str::to_string);
    let wanted = match host.auth {
        Auth::Agent => Wanted::Nothing,
        Auth::Key => Wanted::Passphrase(host.identity_path(platform, home)),
        Auth::Password => Wanted::Password,
    };
    Expected {
        platform,
        host: host.uid,
        user,
        hostname,
        wanted,
        stored,
        suspect,
    }
}

/// Reads `<user>@<host>'s password: `.
///
/// # Arguments
/// * `text` - The prompt.
///
/// # Returns
/// The user and host, or `None` for any other text.
fn password_principal(text: &str) -> Option<(String, String)> {
    let principal = text.strip_suffix(PASSWORD_SUFFIX)?;
    if principal.contains(char::is_whitespace) || principal.starts_with('(') {
        return None;
    }
    let (user, host) = principal.rsplit_once('@')?;
    if user.is_empty() || host.is_empty() {
        return None;
    }
    Some((user.to_string(), host.to_string()))
}

/// Tells whether a key path in a prompt names an expected key file.
///
/// # Arguments
/// * `platform` - Whose paths they are; Windows reads both slashes and ignores case.
/// * `expected` - The full path of the expected key.
/// * `shown` - The path ssh printed, cut at 100 bytes.
///
/// # Returns
/// True when they are equal, or when the shown path is cut and the expected one starts with it.
fn same_key(platform: Platform, expected: &str, shown: &str) -> bool {
    let folded = |path: &str| match platform {
        Platform::MacOs => path.to_string(),
        Platform::Windows => path
            .replace(|character| is_separator(platform, character), "\\")
            .to_lowercase(),
    };
    let whole = folded(expected);
    let cut = folded(shown);
    whole == cut || (shown.len() == PROMPT_PATH_LIMIT && whole.starts_with(&cut))
}

impl Connection {
    /// Starts deciding the prompts of one ssh process.
    ///
    /// # Arguments
    /// * `expected` - One entry per host of the chain: target and hops.
    ///
    /// # Returns
    /// The connection, authenticating.
    pub fn new(expected: Vec<Expected>) -> Self {
        Self {
            expected,
            phase: Phase::Authenticating,
            released: Vec::new(),
            rejected: Vec::new(),
            typed: Vec::new(),
            pending: Vec::new(),
            waiting: false,
            last_answer_ms: None,
        }
    }

    /// Returns where the connection is.
    ///
    /// # Returns
    /// The phase.
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Tells whether a prompt waits for the user.
    ///
    /// # Returns
    /// True while a dialog must stay open.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// Decides what to do with a prompt.
    ///
    /// # Arguments
    /// * `prompt` - The classified prompt.
    /// * `now_ms` - The current time, milliseconds.
    ///
    /// # Returns
    /// Release a stored secret, ask the user, or refuse once ssh has ended.
    pub fn decide(&mut self, prompt: &Prompt, now_ms: i64) -> Action {
        if matches!(self.phase, Phase::Ended(_)) {
            return Action::Refuse;
        }
        let action = match prompt {
            Prompt::Password { user, host } => {
                let index = self.expected.iter().position(|entry| {
                    entry.wanted == Wanted::Password
                        && entry.user == *user
                        && entry.hostname.eq_ignore_ascii_case(host)
                });
                self.secret_action(index, SecretKind::Password, now_ms)
            }
            Prompt::Passphrase { key } => {
                let index = self.expected.iter().position(|entry| {
                    matches!(&entry.wanted, Wanted::Passphrase(path) if same_key(entry.platform, path, key))
                });
                self.secret_action(index, SecretKind::Passphrase, now_ms)
            }
            Prompt::HostKey { text } => Action::ConfirmHostKey(text.clone()),
            Prompt::Confirm { text } => Action::Confirm(text.clone()),
            Prompt::Notice { text } => Action::Show(text.clone()),
            Prompt::Other { text } => Action::AskOther(text.clone()),
        };
        if !matches!(action, Action::Release(_) | Action::Show(_)) {
            self.waiting = true;
        }
        action
    }

    /// Records the user's answer to the prompt that was waiting.
    ///
    /// # Arguments
    /// * `host` - The host whose secret was typed, when the prompt matched one.
    /// * `save` - True when the user asked to keep it in the Keychain.
    /// * `now_ms` - The current time, milliseconds.
    pub fn answered(&mut self, host: Option<HostUid>, save: bool, now_ms: i64) {
        self.waiting = false;
        self.last_answer_ms = Some(now_ms);
        if let Some(host) = host {
            push_once(&mut self.typed, host);
            if save {
                push_once(&mut self.pending, host);
            }
        }
    }

    /// Takes back a release the Keychain could not serve, so the same prompt is asked instead.
    ///
    /// # Arguments
    /// * `host` - The host whose secret could not be read.
    pub fn release_failed(&mut self, host: HostUid) {
        self.released.retain(|released| *released != host);
        if let Some(entry) = self.expected.iter_mut().find(|entry| entry.host == host) {
            entry.stored = false;
        }
        self.waiting = true;
    }

    /// Records that the user cancelled the prompt that was waiting.
    pub fn cancelled(&mut self) {
        self.waiting = false;
    }

    /// Advances the clock: once ssh stays quiet long enough after the last answer, it is in.
    ///
    /// # Arguments
    /// * `now_ms` - The current time, milliseconds.
    ///
    /// # Returns
    /// A `Store` for each secret the user asked to save, once.
    pub fn tick(&mut self, now_ms: i64) -> Vec<Effect> {
        if self.phase != Phase::Authenticating || self.waiting {
            return Vec::new();
        }
        let Some(last) = self.last_answer_ms else {
            return Vec::new();
        };
        if now_ms - last < QUIET_MS {
            return Vec::new();
        }
        self.phase = Phase::Connected;
        self.pending.drain(..).map(Effect::Store).collect()
    }

    /// Records that ssh exited.
    ///
    /// # Arguments
    /// * `code` - Its exit status.
    ///
    /// # Returns
    /// A `Suspect` for a released secret that the server seems to have refused.
    pub fn ended(&mut self, code: i32) -> Vec<Effect> {
        let was = self.phase;
        self.phase = Phase::Ended(code);
        self.waiting = false;
        self.pending.clear();
        if was != Phase::Authenticating || code != 255 {
            return Vec::new();
        }
        self.released
            .iter()
            .filter(|host| !self.rejected.contains(host))
            .map(|host| Effect::Suspect(*host))
            .collect()
    }

    /// Decides a password or passphrase prompt.
    ///
    /// # Arguments
    /// * `index` - The expected entry it matched, if any.
    /// * `kind` - Password or passphrase.
    /// * `now_ms` - The current time, milliseconds.
    ///
    /// # Returns
    /// The action.
    fn secret_action(&mut self, index: Option<usize>, kind: SecretKind, now_ms: i64) -> Action {
        let Some(entry) = index.and_then(|index| self.expected.get(index)) else {
            return Action::Ask {
                host: None,
                kind,
                note: AskNote::None,
            };
        };
        let host = entry.host;
        let ask = |note| Action::Ask {
            host: Some(host),
            kind,
            note,
        };
        if self.released.contains(&host) {
            push_once(&mut self.rejected, host);
            return ask(AskNote::SavedRejected);
        }
        if self.typed.contains(&host) {
            self.pending.retain(|pending| *pending != host);
            return ask(AskNote::TryAgain);
        }
        if entry.stored && !entry.suspect && !self.rejected.contains(&host) {
            self.released.push(host);
            self.last_answer_ms = Some(now_ms);
            return Action::Release(host);
        }
        ask(if entry.stored {
            AskNote::SavedRejected
        } else {
            AskNote::None
        })
    }
}

/// Adds a host to a list unless it is there.
///
/// # Arguments
/// * `list` - The list.
/// * `host` - The host.
fn push_once(list: &mut Vec<HostUid>, host: HostUid) {
    if !list.contains(&host) {
        list.push(host);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    const HOST_KEY: &str = "The authenticity of host 'db.example (10.0.0.5)' can't be established.\nED25519 key fingerprint is SHA256:abc.\nThis key is not known by any other names.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ";

    fn uid(byte: u8) -> HostUid {
        HostUid::from_bytes([byte; 16])
    }

    fn password(byte: u8, stored: bool) -> Expected {
        Expected {
            platform: Platform::MacOs,
            host: uid(byte),
            user: "ana".into(),
            hostname: format!("h{byte}.example"),
            wanted: Wanted::Password,
            stored,
            suspect: false,
        }
    }

    fn passphrase(byte: u8, path: &str, stored: bool) -> Expected {
        Expected {
            platform: Platform::MacOs,
            host: uid(byte),
            user: "ana".into(),
            hostname: format!("h{byte}.example"),
            wanted: Wanted::Passphrase(path.into()),
            stored,
            suspect: false,
        }
    }

    #[test]
    fn a_release_the_keychain_cannot_serve_becomes_a_plain_question() {
        let mut machine = Connection::new(vec![password(1, true)]);
        let prompt = password_prompt("ana", "h1.example");
        assert_eq!(machine.decide(&prompt, 0), Action::Release(uid(1)));
        machine.release_failed(uid(1));
        assert!(machine.waiting());
        machine.answered(Some(uid(1)), true, 10);
        assert!(!machine.waiting());
        assert_eq!(machine.tick(10 + QUIET_MS), vec![Effect::Store(uid(1))]);
        assert_eq!(machine.ended(255), Vec::new());
        let mut again = Connection::new(vec![password(1, true)]);
        assert_eq!(again.decide(&prompt, 0), Action::Release(uid(1)));
        again.release_failed(uid(1));
        again.cancelled();
        assert_eq!(
            again.decide(&prompt, 1),
            Action::Ask {
                host: Some(uid(1)),
                kind: SecretKind::Password,
                note: AskNote::None
            }
        );
    }

    #[test]
    fn expected_entries_follow_ssh_resolution_then_the_form() {
        let mut host = Host::new(uid(4), "Web", "web.example", 0);
        let resolved = Effective {
            hostname: Some("10.0.0.4".into()),
            user: Some("deploy".into()),
            port: Some(22),
            host_key_alias: None,
        };
        let entry = expected_for(
            Platform::MacOs,
            &host,
            &resolved,
            "/Users/ana",
            "ana",
            false,
            false,
        );
        assert_eq!(entry.user, "deploy");
        assert_eq!(entry.hostname, "10.0.0.4");
        assert_eq!(entry.wanted, Wanted::Nothing);
        let aliased = Effective {
            host_key_alias: Some("web-alias".into()),
            ..resolved.clone()
        };
        assert_eq!(
            expected_for(
                Platform::MacOs,
                &host,
                &aliased,
                "/Users/ana",
                "ana",
                true,
                false
            )
            .hostname,
            "web-alias"
        );
        host.auth = Auth::Key;
        host.identity = "~/.ssh/id_web".into();
        host.user = "root".into();
        let empty = Effective::default();
        let entry = expected_for(
            Platform::MacOs,
            &host,
            &empty,
            "/Users/ana",
            "ana",
            true,
            true,
        );
        assert_eq!(entry.user, "root");
        assert_eq!(entry.hostname, "web.example");
        assert_eq!(
            entry.wanted,
            Wanted::Passphrase("/Users/ana/.ssh/id_web".into())
        );
        assert!(entry.stored && entry.suspect);
        host.auth = Auth::Password;
        host.user.clear();
        let entry = expected_for(
            Platform::MacOs,
            &host,
            &empty,
            "/Users/ana",
            "ana",
            false,
            false,
        );
        assert_eq!(entry.user, "ana");
        assert_eq!(entry.wanted, Wanted::Password);
    }

    fn password_prompt(user: &str, host: &str) -> Prompt {
        classify(PromptKind::Answer, &format!("{user}@{host}'s password: "))
    }

    #[test]
    fn prompts_are_classified_from_ssh_texts() {
        assert_eq!(
            classify(PromptKind::Answer, "ana@h1.example's password: "),
            Prompt::Password {
                user: "ana".into(),
                host: "h1.example".into()
            }
        );
        assert_eq!(
            classify(PromptKind::Answer, "a@b@10.0.0.1's password: "),
            Prompt::Password {
                user: "a@b".into(),
                host: "10.0.0.1".into()
            }
        );
        assert_eq!(
            classify(
                PromptKind::Answer,
                "Enter passphrase for key '/Users/ana/.ssh/id': "
            ),
            Prompt::Passphrase {
                key: "/Users/ana/.ssh/id".into()
            }
        );
        assert!(matches!(
            classify(PromptKind::Answer, HOST_KEY),
            Prompt::HostKey { .. }
        ));
        assert!(matches!(
            classify(
                PromptKind::Answer,
                "Please type 'yes', 'no' or the fingerprint: "
            ),
            Prompt::HostKey { .. }
        ));
        assert!(matches!(
            classify(PromptKind::Confirm, "Allow use of key?"),
            Prompt::Confirm { .. }
        ));
        assert!(matches!(
            classify(
                PromptKind::Notice,
                "Confirm user presence for key ED25519-SK"
            ),
            Prompt::Notice { .. }
        ));
        assert_eq!(PromptKind::from_env(Some("confirm")), PromptKind::Confirm);
        assert_eq!(PromptKind::from_env(Some("none")), PromptKind::Notice);
        assert_eq!(PromptKind::from_env(Some("")), PromptKind::Answer);
        assert_eq!(PromptKind::from_env(None), PromptKind::Answer);
    }

    #[test]
    fn look_alikes_are_never_taken_for_a_password_or_passphrase() {
        for text in [
            "(ana@h1.example) Password: ",
            "Password: ",
            "ana@h1.example's password:",
            "ana@h1.example's password: extra",
            "Enter ana@h1.example's old password: ",
            "@h1.example's password: ",
            "ana@'s password: ",
            "Verification code: ",
            "Enter passphrase for key '': ",
            "Enter passphrase for key '/k'",
            "Enter PIN for ED25519-SK key /k: ",
            "The authenticity of host 'x' can't be established.",
        ] {
            assert!(
                matches!(classify(PromptKind::Answer, text), Prompt::Other { .. }),
                "{text:?}"
            );
        }
        assert!(matches!(
            classify(PromptKind::Confirm, "ana@h1.example's password: "),
            Prompt::Confirm { .. }
        ));
    }

    #[test]
    fn a_stored_secret_is_released_once_to_its_own_principal() {
        let mut connection = Connection::new(vec![password(1, true)]);
        assert_eq!(
            connection.decide(&password_prompt("ana", "H1.EXAMPLE"), 0),
            Action::Release(uid(1))
        );
        assert!(!connection.waiting());
        assert_eq!(
            connection.decide(&password_prompt("ana", "h1.example"), 1),
            Action::Ask {
                host: Some(uid(1)),
                kind: SecretKind::Password,
                note: AskNote::SavedRejected
            }
        );
        assert!(connection.waiting());
        connection.cancelled();
        assert_eq!(
            connection.decide(&password_prompt("ana", "h1.example"), 2),
            Action::Ask {
                host: Some(uid(1)),
                kind: SecretKind::Password,
                note: AskNote::SavedRejected
            }
        );
    }

    #[test]
    fn another_user_host_or_key_never_gets_a_stored_secret() {
        let mut connection = Connection::new(vec![
            password(1, true),
            passphrase(2, "/Users/ana/.ssh/id", true),
        ]);
        let unknown = |kind| Action::Ask {
            host: None,
            kind,
            note: AskNote::None,
        };
        assert_eq!(
            connection.decide(&password_prompt("root", "h1.example"), 0),
            unknown(SecretKind::Password)
        );
        assert_eq!(
            connection.decide(&password_prompt("ana", "h2.example"), 0),
            unknown(SecretKind::Password)
        );
        assert_eq!(
            connection.decide(
                &classify(
                    PromptKind::Answer,
                    "Enter passphrase for key '/Users/ana/.ssh/other': "
                ),
                0
            ),
            unknown(SecretKind::Passphrase)
        );
        assert_eq!(
            connection.decide(
                &classify(
                    PromptKind::Answer,
                    "Enter passphrase for key '/Users/ana/.ssh/id': "
                ),
                0
            ),
            Action::Release(uid(2))
        );
    }

    #[test]
    fn a_passphrase_prompt_cut_at_100_bytes_matches_its_full_path() {
        let long = format!("/Volumes/Keys/{}", "k".repeat(120));
        let shown = &long[..100];
        let mut connection = Connection::new(vec![passphrase(1, &long, true)]);
        let prompt = classify(
            PromptKind::Answer,
            &format!("Enter passphrase for key '{shown}': "),
        );
        assert_eq!(connection.decide(&prompt, 0), Action::Release(uid(1)));
        assert!(!same_key(Platform::MacOs, &long, &long[..99]));
    }

    #[test]
    fn a_key_is_the_same_file_in_every_way_windows_writes_its_path() {
        let key = "C:\\Users\\Ana\\.ssh\\id_web";
        for shown in [
            key,
            "C:\\Users\\Ana/.ssh/id_web",
            "c:/users/ana/.SSH/id_web",
        ] {
            assert!(same_key(Platform::Windows, key, shown), "{shown}");
            assert_eq!(same_key(Platform::MacOs, key, shown), shown == key);
        }
        assert!(!same_key(
            Platform::Windows,
            key,
            "C:\\Users\\Ana\\.ssh\\id"
        ));
        let mut host = Host::new(uid(1), "Web", "web.example", 0);
        host.auth = Auth::Key;
        host.identity = "~/.ssh/id_web".into();
        let entry = expected_for(
            Platform::Windows,
            &host,
            &Effective::default(),
            "C:\\Users\\Ana",
            "ana",
            true,
            false,
        );
        let mut connection = Connection::new(vec![entry]);
        let prompt = classify(
            PromptKind::Answer,
            &format!("Enter passphrase for key '{key}': "),
        );
        assert_eq!(connection.decide(&prompt, 0), Action::Release(uid(1)));
    }

    #[test]
    fn nothing_stored_asks_and_a_saved_answer_commits_after_the_quiet_period() {
        let mut connection = Connection::new(vec![password(1, false)]);
        assert_eq!(
            connection.decide(&password_prompt("ana", "h1.example"), 0),
            Action::Ask {
                host: Some(uid(1)),
                kind: SecretKind::Password,
                note: AskNote::None
            }
        );
        assert!(connection.tick(QUIET_MS * 2).is_empty());
        connection.answered(Some(uid(1)), true, 1_000);
        assert!(connection.tick(1_000 + QUIET_MS - 1).is_empty());
        assert_eq!(
            connection.tick(1_000 + QUIET_MS),
            vec![Effect::Store(uid(1))]
        );
        assert_eq!(connection.phase(), Phase::Connected);
        assert!(connection.tick(1_000 + QUIET_MS * 3).is_empty());
        assert!(connection.ended(0).is_empty());
    }

    #[test]
    fn a_wrong_typed_answer_is_discarded_and_asked_again() {
        let mut connection = Connection::new(vec![password(1, false)]);
        connection.decide(&password_prompt("ana", "h1.example"), 0);
        connection.answered(Some(uid(1)), true, 10);
        assert_eq!(
            connection.decide(&password_prompt("ana", "h1.example"), 20),
            Action::Ask {
                host: Some(uid(1)),
                kind: SecretKind::Password,
                note: AskNote::TryAgain
            }
        );
        connection.answered(Some(uid(1)), false, 30);
        assert!(connection.tick(30 + QUIET_MS).is_empty());
        assert_eq!(connection.phase(), Phase::Connected);
    }

    #[test]
    fn ssh_ending_before_the_quiet_period_discards_the_pending_save() {
        let mut connection = Connection::new(vec![password(1, false)]);
        connection.decide(&password_prompt("ana", "h1.example"), 0);
        connection.answered(Some(uid(1)), true, 10);
        assert!(connection.ended(255).is_empty());
        assert!(connection.tick(10 + QUIET_MS).is_empty());
        assert_eq!(
            connection.decide(&password_prompt("ana", "h1.example"), 20),
            Action::Refuse
        );
    }

    #[test]
    fn a_released_secret_followed_by_a_failed_exit_is_marked_suspect() {
        let mut connection = Connection::new(vec![password(1, true)]);
        connection.decide(&password_prompt("ana", "h1.example"), 0);
        assert_eq!(connection.ended(255), vec![Effect::Suspect(uid(1))]);
        let mut connected = Connection::new(vec![password(1, true)]);
        connected.decide(&password_prompt("ana", "h1.example"), 0);
        connected.tick(QUIET_MS);
        assert!(connected.ended(255).is_empty());
        let mut other_failure = Connection::new(vec![password(1, true)]);
        other_failure.decide(&password_prompt("ana", "h1.example"), 0);
        assert!(other_failure.ended(1).is_empty());
        let mut suspect = password(1, true);
        suspect.suspect = true;
        let mut next = Connection::new(vec![suspect]);
        assert_eq!(
            next.decide(&password_prompt("ana", "h1.example"), 0),
            Action::Ask {
                host: Some(uid(1)),
                kind: SecretKind::Password,
                note: AskNote::SavedRejected
            }
        );
    }

    #[test]
    fn other_prompts_always_wait_for_the_user() {
        let mut connection = Connection::new(vec![password(1, true)]);
        assert_eq!(
            connection.decide(&classify(PromptKind::Answer, HOST_KEY), 0),
            Action::ConfirmHostKey(HOST_KEY.into())
        );
        assert!(connection.waiting());
        connection.answered(None, false, 1);
        assert!(matches!(
            connection.decide(&classify(PromptKind::Answer, "Verification code: "), 2),
            Action::AskOther(_)
        ));
        connection.answered(None, false, 3);
        assert!(matches!(
            connection.decide(&classify(PromptKind::Notice, "Touch your key"), 4),
            Action::Show(_)
        ));
        assert!(!connection.waiting());
        assert!(matches!(
            connection.decide(&classify(PromptKind::Confirm, "Allow?"), 5),
            Action::Confirm(_)
        ));
        assert!(connection.waiting());
    }

    #[test]
    fn hops_each_get_their_own_secret() {
        let mut connection = Connection::new(vec![
            passphrase(1, "/k/bastion", true),
            passphrase(2, "/k/db", true),
        ]);
        let ask = |path: &str| {
            classify(
                PromptKind::Answer,
                &format!("Enter passphrase for key '{path}': "),
            )
        };
        assert_eq!(
            connection.decide(&ask("/k/bastion"), 0),
            Action::Release(uid(1))
        );
        assert_eq!(connection.decide(&ask("/k/db"), 1), Action::Release(uid(2)));
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    #[test]
    fn random_walks_never_release_twice_or_to_a_stranger() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let prompts = [
            password_prompt("ana", "h1.example"),
            password_prompt("root", "h1.example"),
            password_prompt("ana", "h3.example"),
            classify(PromptKind::Answer, "Enter passphrase for key '/k/two': "),
            classify(PromptKind::Answer, "Enter passphrase for key '/k/evil': "),
            classify(PromptKind::Answer, HOST_KEY),
            classify(PromptKind::Answer, "Verification code: "),
            classify(PromptKind::Notice, "Touch"),
        ];
        for _ in 0..3000 {
            let mut connection = Connection::new(vec![
                password(1, rng.next().is_multiple_of(2)),
                passphrase(2, "/k/two", rng.next().is_multiple_of(2)),
            ]);
            let mut released: Vec<HostUid> = Vec::new();
            let mut now = 0;
            for _ in 0..20 {
                now += i64::try_from(rng.next() % 6_000).unwrap();
                match rng.next() % 6 {
                    0 => connection.answered(Some(uid(1 + (rng.next() % 2) as u8)), true, now),
                    1 => connection.cancelled(),
                    2 => {
                        connection.tick(now);
                    }
                    3 if rng.next().is_multiple_of(4) => {
                        connection.ended(255);
                    }
                    _ => {
                        let prompt = &prompts[(rng.next() % prompts.len() as u64) as usize];
                        if let Action::Release(host) = connection.decide(prompt, now) {
                            assert!(!released.contains(&host));
                            match prompt {
                                Prompt::Password { user, host: name } => {
                                    assert_eq!(
                                        (user.as_str(), name.as_str()),
                                        ("ana", "h1.example")
                                    );
                                    assert_eq!(host, uid(1));
                                }
                                Prompt::Passphrase { key } => {
                                    assert_eq!(key, "/k/two");
                                    assert_eq!(host, uid(2));
                                }
                                other => panic!("released for {other:?}"),
                            }
                            released.push(host);
                        }
                    }
                }
                if matches!(connection.phase(), Phase::Ended(_)) {
                    assert_eq!(connection.decide(&prompts[0], now), Action::Refuse);
                }
            }
        }
    }
}
