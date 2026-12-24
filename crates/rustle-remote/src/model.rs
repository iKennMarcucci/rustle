use std::cmp::Ordering;

use rustle_core::path_style::{is_absolute, is_separator, separator};
use rustle_core::platform::Platform;

use crate::ids::HostUid;

pub const MAX_NAME_CHARS: usize = 80;
pub const MAX_ADDRESS_BYTES: usize = 253;
pub const MAX_USER_BYTES: usize = 64;
pub const MAX_IDENTITY_BYTES: usize = 1024;
pub const MAX_HOPS: usize = 4;

const LINE_BREAKS: [char; 3] = ['\n', '\r', '\0'];
const USER_FORBIDDEN: &[char] = &['@', ':', '/', '\'', '"', '\\', '`', '$', '%', '{', '}'];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub uid: HostUid,
    pub name: String,
    pub address: String,
    pub user: String,
    pub port: Option<u16>,
    pub auth: Auth,
    pub identity: String,
    pub jump: Option<HostUid>,
    pub save_output: bool,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Auth {
    #[default]
    Agent,
    Key,
    Password,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    Password,
    Passphrase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Address,
    User,
    Port,
    Identity,
    Jump,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    NameEmpty,
    NameTooLong,
    NameMultiline,
    AddressEmpty,
    AddressTooLong,
    AddressInvalid,
    AddressDash,
    UserTooLong,
    UserInvalid,
    UserDash,
    PortInvalid,
    IdentityEmpty,
    IdentityTooLong,
    IdentityMultiline,
    IdentityRelative,
    IdentityVariable,
    JumpUnknown,
    JumpSelf,
    JumpCycle,
    JumpTooDeep,
}

impl Problem {
    /// Tells which input of the form the problem belongs under.
    ///
    /// # Returns
    /// The field.
    pub fn field(self) -> Field {
        match self {
            Problem::NameEmpty | Problem::NameTooLong | Problem::NameMultiline => Field::Name,
            Problem::AddressEmpty
            | Problem::AddressTooLong
            | Problem::AddressInvalid
            | Problem::AddressDash => Field::Address,
            Problem::UserTooLong | Problem::UserInvalid | Problem::UserDash => Field::User,
            Problem::PortInvalid => Field::Port,
            Problem::IdentityEmpty
            | Problem::IdentityTooLong
            | Problem::IdentityMultiline
            | Problem::IdentityRelative
            | Problem::IdentityVariable => Field::Identity,
            Problem::JumpUnknown
            | Problem::JumpSelf
            | Problem::JumpCycle
            | Problem::JumpTooDeep => Field::Jump,
        }
    }
}

impl Host {
    /// Creates a host that connects with the SSH agent and stores nothing.
    ///
    /// # Arguments
    /// * `uid` - Its id.
    /// * `name` - The name shown in the list.
    /// * `address` - Host name, IP address or `~/.ssh/config` alias.
    /// * `now_ms` - Creation time, Unix milliseconds.
    ///
    /// # Returns
    /// The host.
    pub fn new(uid: HostUid, name: &str, address: &str, now_ms: i64) -> Self {
        Self {
            uid,
            name: name.to_string(),
            address: address.to_string(),
            user: String::new(),
            port: None,
            auth: Auth::Agent,
            identity: String::new(),
            jump: None,
            save_output: false,
            created_ms: now_ms,
            updated_ms: now_ms,
        }
    }

    /// Tells which secret the host may keep in the Keychain.
    ///
    /// # Returns
    /// The password, the key's passphrase, or `None` for the agent.
    pub fn secret_kind(&self) -> Option<SecretKind> {
        match self.auth {
            Auth::Agent => None,
            Auth::Key => Some(SecretKind::Passphrase),
            Auth::Password => Some(SecretKind::Password),
        }
    }

    /// Tells whether a secret stored for the host as it was still belongs to it after an edit.
    ///
    /// # Arguments
    /// * `before` - The host as it was saved.
    ///
    /// # Returns
    /// True when the method is the same and, for a key, so is the identity file.
    pub fn keeps_secret_of(&self, before: &Host) -> bool {
        match (before.auth, self.auth) {
            (Auth::Password, Auth::Password) => true,
            (Auth::Key, Auth::Key) => before.identity == self.identity,
            _ => false,
        }
    }

    /// Expands a leading `~/` in the identity file against a home folder.
    ///
    /// # Arguments
    /// * `platform` - Whose paths they are.
    /// * `home` - The home folder.
    ///
    /// # Returns
    /// The absolute path of the key file.
    pub fn identity_path(&self, platform: Platform, home: &str) -> String {
        expand_home(platform, &self.identity, home)
    }

    /// Lists the problems of the host's own fields, its jump host aside.
    ///
    /// # Arguments
    /// * `platform` - Whose paths the identity file follows.
    ///
    /// # Returns
    /// Every problem, in the order of the form's fields.
    pub fn field_problems(&self, platform: Platform) -> Vec<Problem> {
        let mut problems = Vec::new();
        problems.extend(name_problem(&self.name));
        problems.extend(address_problem(&self.address));
        problems.extend(user_problem(&self.user));
        if self.port == Some(0) {
            problems.push(Problem::PortInvalid);
        }
        if self.auth == Auth::Key {
            problems.extend(identity_problem(platform, &self.identity));
        }
        problems
    }

    /// Lists what keeps the host from being saved.
    ///
    /// # Arguments
    /// * `platform` - Whose paths the identity file follows.
    /// * `all` - Every saved host, to follow the jump host.
    ///
    /// # Returns
    /// Every problem, in the order of the form's fields.
    pub fn problems(&self, platform: Platform, all: &[Host]) -> Vec<Problem> {
        let mut problems = self.field_problems(platform);
        if let Err(problem) = chain(self, all) {
            problems.push(problem);
        }
        problems
    }
}

/// Lists the hosts a connection goes through before reaching a host.
///
/// # Arguments
/// * `host` - The target, possibly not saved yet.
/// * `all` - Every saved host; a saved copy of the target is ignored.
///
/// # Returns
/// The hops, outermost first (the one reached first); empty without a jump host.
///
/// # Errors
/// `JumpSelf`, `JumpUnknown`, `JumpCycle` or `JumpTooDeep`.
pub fn chain<'a>(host: &'a Host, all: &'a [Host]) -> Result<Vec<&'a Host>, Problem> {
    let mut hops: Vec<&Host> = Vec::new();
    let mut current = host;
    while let Some(next) = current.jump {
        if next == host.uid {
            return Err(if hops.is_empty() {
                Problem::JumpSelf
            } else {
                Problem::JumpCycle
            });
        }
        let hop = all
            .iter()
            .find(|candidate| candidate.uid == next)
            .ok_or(Problem::JumpUnknown)?;
        if hops.iter().any(|seen| seen.uid == hop.uid) {
            return Err(Problem::JumpCycle);
        }
        hops.push(hop);
        if hops.len() > MAX_HOPS {
            return Err(Problem::JumpTooDeep);
        }
        current = hop;
    }
    hops.reverse();
    Ok(hops)
}

/// Lists the saved hosts a host may use as its jump host.
///
/// # Arguments
/// * `host` - The host being edited.
/// * `all` - Every saved host.
///
/// # Returns
/// The hosts that make no loop and no chain longer than the limit, in list order.
pub fn jump_choices<'a>(host: &Host, all: &'a [Host]) -> Vec<&'a Host> {
    let mut choices: Vec<&Host> = all
        .iter()
        .filter(|candidate| candidate.uid != host.uid)
        .filter(|candidate| {
            let mut probe = host.clone();
            probe.jump = Some(candidate.uid);
            chain(&probe, all).is_ok()
        })
        .collect();
    choices.sort_by(|a, b| list_order(a, b));
    choices
}

/// Orders hosts for the list: by name ignoring case, then by creation time.
///
/// # Arguments
/// * `a` - One host.
/// * `b` - The other host.
///
/// # Returns
/// Their order.
pub fn list_order(a: &Host, b: &Host) -> Ordering {
    a.name
        .to_lowercase()
        .cmp(&b.name.to_lowercase())
        .then(a.created_ms.cmp(&b.created_ms))
}

/// Checks a host's name.
///
/// # Arguments
/// * `name` - The name.
///
/// # Returns
/// The problem, if any.
pub fn name_problem(name: &str) -> Option<Problem> {
    if name.trim().is_empty() {
        Some(Problem::NameEmpty)
    } else if name.contains(LINE_BREAKS) {
        Some(Problem::NameMultiline)
    } else if name.chars().count() > MAX_NAME_CHARS {
        Some(Problem::NameTooLong)
    } else {
        None
    }
}

/// Checks an address: a host name, an IP address or a `~/.ssh/config` alias.
///
/// # Arguments
/// * `address` - The address.
///
/// # Returns
/// The problem, if any.
pub fn address_problem(address: &str) -> Option<Problem> {
    if address.is_empty() {
        Some(Problem::AddressEmpty)
    } else if address.starts_with('-') {
        Some(Problem::AddressDash)
    } else if address.len() > MAX_ADDRESS_BYTES {
        Some(Problem::AddressTooLong)
    } else if !address.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b':' | b'%')
    }) {
        Some(Problem::AddressInvalid)
    } else {
        None
    }
}

/// Checks a user name; empty means ssh decides.
///
/// # Arguments
/// * `user` - The user name.
///
/// # Returns
/// The problem, if any.
pub fn user_problem(user: &str) -> Option<Problem> {
    if user.starts_with('-') {
        Some(Problem::UserDash)
    } else if user.len() > MAX_USER_BYTES {
        Some(Problem::UserTooLong)
    } else if user.chars().any(|character| {
        character.is_whitespace() || character.is_control() || USER_FORBIDDEN.contains(&character)
    }) {
        Some(Problem::UserInvalid)
    } else {
        None
    }
}

/// Reads the port typed in the form; empty means ssh decides.
///
/// # Arguments
/// * `text` - The typed text.
///
/// # Returns
/// The port, or `None` when empty.
///
/// # Errors
/// `PortInvalid` for anything but a number from 1 to 65535.
pub fn parse_port(text: &str) -> Result<Option<u16>, Problem> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Problem::PortInvalid);
    }
    match text.parse::<u16>() {
        Ok(0) | Err(_) => Err(Problem::PortInvalid),
        Ok(port) => Ok(Some(port)),
    }
}

/// Checks the path of a key file.
///
/// # Arguments
/// * `platform` - Whose path it is.
/// * `identity` - The path.
///
/// # Returns
/// The problem, if any.
pub fn identity_problem(platform: Platform, identity: &str) -> Option<Problem> {
    if identity.is_empty() {
        Some(Problem::IdentityEmpty)
    } else if identity.contains(LINE_BREAKS) {
        Some(Problem::IdentityMultiline)
    } else if identity.len() > MAX_IDENTITY_BYTES {
        Some(Problem::IdentityTooLong)
    } else if !is_absolute(platform, identity) && under_home(platform, identity).is_none() {
        Some(Problem::IdentityRelative)
    } else if identity.contains("${") {
        Some(Problem::IdentityVariable)
    } else {
        None
    }
}

/// Expands a leading `~/`, or `~\` on Windows, against a home folder.
///
/// # Arguments
/// * `platform` - Whose path it is.
/// * `path` - The path.
/// * `home` - The home folder.
///
/// # Returns
/// The path with the home folder in place of `~`, or the path unchanged.
pub fn expand_home(platform: Platform, path: &str, home: &str) -> String {
    match under_home(platform, path) {
        Some(rest) => format!(
            "{}{}{rest}",
            home.trim_end_matches(|character| is_separator(platform, character)),
            separator(platform)
        ),
        None => path.to_string(),
    }
}

/// Reads a path that starts at the home folder.
///
/// # Arguments
/// * `platform` - Whose path it is.
/// * `path` - The path.
///
/// # Returns
/// What follows `~/`, or `None` for any other path.
pub fn under_home(platform: Platform, path: &str) -> Option<&str> {
    path.strip_prefix('~')?
        .strip_prefix(|character| is_separator(platform, character))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn uid(byte: u8) -> HostUid {
        HostUid::from_bytes([byte; 16])
    }

    fn host(byte: u8, jump: Option<u8>) -> Host {
        let mut host = Host::new(
            uid(byte),
            &format!("h{byte}"),
            "example.com",
            i64::from(byte),
        );
        host.jump = jump.map(uid);
        host
    }

    #[test]
    fn fields_are_checked_in_form_order() {
        let mut host = Host::new(uid(1), " ", "", 0);
        host.user = "-oProxyCommand=x".into();
        host.port = Some(0);
        host.auth = Auth::Key;
        assert_eq!(
            host.field_problems(Platform::MacOs),
            vec![
                Problem::NameEmpty,
                Problem::AddressEmpty,
                Problem::UserDash,
                Problem::PortInvalid,
                Problem::IdentityEmpty
            ]
        );
        let fields: Vec<Field> = host
            .field_problems(Platform::MacOs)
            .into_iter()
            .map(Problem::field)
            .collect();
        assert_eq!(
            fields,
            vec![
                Field::Name,
                Field::Address,
                Field::User,
                Field::Port,
                Field::Identity
            ]
        );
    }

    #[test]
    fn names_are_one_line_and_short() {
        assert_eq!(name_problem("web"), None);
        assert_eq!(name_problem("a\nb"), Some(Problem::NameMultiline));
        assert_eq!(name_problem(&"é".repeat(80)), None);
        assert_eq!(name_problem(&"é".repeat(81)), Some(Problem::NameTooLong));
    }

    #[test]
    fn addresses_accept_names_ips_and_aliases_only() {
        for good in [
            "example.com",
            "10.0.0.1",
            "fe80::1%en0",
            "::1",
            "my_alias",
            "web-1",
        ] {
            assert_eq!(address_problem(good), None, "{good}");
        }
        assert_eq!(
            address_problem("-oProxyCommand"),
            Some(Problem::AddressDash)
        );
        for bad in [
            "a b",
            "[::1]",
            "a;b",
            "a$b",
            "user@host",
            "a'b",
            "a/b",
            "é.com",
        ] {
            assert_eq!(address_problem(bad), Some(Problem::AddressInvalid), "{bad}");
        }
        assert_eq!(address_problem(&"a".repeat(253)), None);
        assert_eq!(
            address_problem(&"a".repeat(254)),
            Some(Problem::AddressTooLong)
        );
    }

    #[test]
    fn users_refuse_separators_quotes_and_expansions() {
        for good in ["", "deploy", "ana.maría", "svc_01", "j-doe"] {
            assert_eq!(user_problem(good), None, "{good}");
        }
        assert_eq!(user_problem("-l"), Some(Problem::UserDash));
        for bad in [
            "a b", "a@b", "a:b", "a/b", "a'b", "a\"b", "a\\b", "a`b", "${USER}", "%u", "a\tb",
        ] {
            assert_eq!(user_problem(bad), Some(Problem::UserInvalid), "{bad}");
        }
        assert_eq!(user_problem(&"u".repeat(65)), Some(Problem::UserTooLong));
    }

    #[test]
    fn ports_are_empty_or_one_to_65535() {
        assert_eq!(parse_port(""), Ok(None));
        assert_eq!(parse_port(" 22 "), Ok(Some(22)));
        assert_eq!(parse_port("65535"), Ok(Some(65535)));
        for bad in ["0", "65536", "-1", "+22", "2 2", "ssh", "99999999999"] {
            assert_eq!(parse_port(bad), Err(Problem::PortInvalid), "{bad}");
        }
    }

    #[test]
    fn identity_files_are_absolute_or_under_home_and_only_checked_for_keys() {
        assert_eq!(identity_problem(Platform::MacOs, "~/.ssh/id_ed25519"), None);
        assert_eq!(identity_problem(Platform::MacOs, "/Volumes/Key/id"), None);
        assert_eq!(
            identity_problem(Platform::MacOs, ".ssh/id"),
            Some(Problem::IdentityRelative)
        );
        assert_eq!(
            identity_problem(Platform::MacOs, "~id"),
            Some(Problem::IdentityRelative)
        );
        assert_eq!(
            identity_problem(Platform::MacOs, "/a\n"),
            Some(Problem::IdentityMultiline)
        );
        assert_eq!(
            identity_problem(Platform::MacOs, "/keys/${HOST}"),
            Some(Problem::IdentityVariable)
        );
        assert_eq!(
            identity_problem(Platform::MacOs, &format!("/{}", "k".repeat(1024))),
            Some(Problem::IdentityTooLong)
        );
        let mut agent = host(1, None);
        agent.identity = "relative".into();
        assert!(agent.field_problems(Platform::MacOs).is_empty());
        assert_eq!(
            expand_home(Platform::MacOs, "~/.ssh/id", "/Users/ana/"),
            "/Users/ana/.ssh/id"
        );
        assert_eq!(
            expand_home(Platform::MacOs, "/k/~/id", "/Users/ana"),
            "/k/~/id"
        );
    }

    #[test]
    fn windows_identity_files_name_a_drive_a_server_or_the_home_folder() {
        let problem = |path| identity_problem(Platform::Windows, path);
        for good in [
            "C:\\keys\\id",
            "c:/keys/id",
            "\\\\server\\share\\id",
            "~\\.ssh\\id",
            "~/.ssh/id",
        ] {
            assert_eq!(problem(good), None, "{good}");
        }
        for bad in ["/keys/id", "\\keys\\id", "C:id", ".ssh\\id", "~id"] {
            assert_eq!(problem(bad), Some(Problem::IdentityRelative), "{bad}");
        }
        assert_eq!(
            identity_problem(Platform::MacOs, "~\\.ssh\\id"),
            Some(Problem::IdentityRelative)
        );
        let home = "C:\\Users\\Ñandú";
        for path in ["~\\.ssh\\id", "~/.ssh\\id"] {
            assert_eq!(
                expand_home(Platform::Windows, path, home),
                "C:\\Users\\Ñandú\\.ssh\\id"
            );
        }
        assert_eq!(
            expand_home(Platform::Windows, "D:\\~\\id", home),
            "D:\\~\\id"
        );
    }

    #[test]
    fn chains_list_hops_outermost_first() {
        let all = vec![host(1, None), host(2, Some(1)), host(3, Some(2))];
        let target = host(4, Some(3));
        let hops: Vec<HostUid> = chain(&target, &all)
            .unwrap()
            .iter()
            .map(|h| h.uid)
            .collect();
        assert_eq!(hops, vec![uid(1), uid(2), uid(3)]);
        assert!(chain(&host(5, None), &all).unwrap().is_empty());
    }

    #[test]
    fn chains_refuse_self_loops_unknown_hosts_and_depth() {
        assert_eq!(chain(&host(1, Some(1)), &[]).err(), Some(Problem::JumpSelf));
        assert_eq!(
            chain(&host(1, Some(9)), &[]).err(),
            Some(Problem::JumpUnknown)
        );
        let all = vec![host(1, Some(2)), host(2, Some(1))];
        assert_eq!(
            chain(&host(1, Some(2)), &all).err(),
            Some(Problem::JumpCycle)
        );
        assert_eq!(
            chain(&host(3, Some(1)), &all).err(),
            Some(Problem::JumpCycle)
        );
        let deep = vec![
            host(1, None),
            host(2, Some(1)),
            host(3, Some(2)),
            host(4, Some(3)),
            host(5, Some(4)),
        ];
        assert_eq!(chain(&host(9, Some(4)), &deep).map(|h| h.len()), Ok(4));
        assert_eq!(
            chain(&host(9, Some(5)), &deep).err(),
            Some(Problem::JumpTooDeep)
        );
        assert_eq!(
            host(9, Some(5)).problems(Platform::MacOs, &deep).last(),
            Some(&Problem::JumpTooDeep)
        );
    }

    #[test]
    fn jump_choices_skip_the_host_and_anything_that_loops_back() {
        let all = vec![host(1, None), host(2, Some(1)), host(3, Some(2))];
        let editing = all[0].clone();
        let choices: Vec<HostUid> = jump_choices(&editing, &all).iter().map(|h| h.uid).collect();
        assert!(choices.is_empty());
        let fresh = host(7, None);
        let choices: Vec<HostUid> = jump_choices(&fresh, &all).iter().map(|h| h.uid).collect();
        assert_eq!(choices, vec![uid(1), uid(2), uid(3)]);
    }

    #[test]
    fn a_stored_secret_survives_only_the_same_method_and_key() {
        let mut before = host(1, None);
        before.auth = Auth::Key;
        before.identity = "~/.ssh/a".into();
        let mut after = before.clone();
        assert!(after.keeps_secret_of(&before));
        after.identity = "~/.ssh/b".into();
        assert!(!after.keeps_secret_of(&before));
        after.auth = Auth::Password;
        assert!(!after.keeps_secret_of(&before));
        before.auth = Auth::Password;
        assert!(after.keeps_secret_of(&before));
        after.auth = Auth::Agent;
        assert!(!after.keeps_secret_of(&before));
        assert_eq!(after.secret_kind(), None);
        assert_eq!(before.secret_kind(), Some(SecretKind::Password));
    }

    #[test]
    fn the_list_sorts_by_name_then_creation() {
        let mut hosts = [
            Host::new(uid(1), "web", "a", 3),
            Host::new(uid(2), "Api", "a", 5),
            Host::new(uid(3), "web", "a", 1),
        ];
        hosts.sort_by(list_order);
        let order: Vec<HostUid> = hosts.iter().map(|h| h.uid).collect();
        assert_eq!(order, vec![uid(2), uid(3), uid(1)]);
    }
}
