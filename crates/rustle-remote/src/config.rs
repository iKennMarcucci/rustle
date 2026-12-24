use std::path::{Path, PathBuf};

use rustle_core::path_style::is_absolute;
use rustle_core::platform::Platform;

use crate::ids::HostUid;
use crate::model::{
    Auth, Host, MAX_NAME_CHARS, Problem, address_problem, identity_problem, under_home,
};

pub const MAX_FILE_BYTES: usize = 1024 * 1024;
pub const MAX_FILES: usize = 64;
pub const MAX_HOSTS: usize = 500;
pub const MAX_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigRead {
    Text(String),
    Missing,
    TooLarge,
    Failed(String),
}

pub trait ConfigFs {
    /// Reads a config file, refusing one larger than a limit.
    ///
    /// # Arguments
    /// * `path` - The file.
    /// * `limit` - The largest size read, in bytes.
    ///
    /// # Returns
    /// Its text, or why it could not be read.
    fn read(&self, path: &Path, limit: usize) -> ConfigRead;

    /// Names the accounts that keep ssh from trusting a config file.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Returns
    /// Whoever else may change it, empty when ssh accepts it.
    fn writers(&self, path: &Path) -> Vec<String>;

    /// Lists the files of a folder.
    ///
    /// # Arguments
    /// * `dir` - The folder.
    ///
    /// # Returns
    /// The paths of its entries; empty when it cannot be read.
    fn list(&self, dir: &Path) -> Vec<PathBuf>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigHost {
    pub alias: String,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<String>,
    pub identity: Option<String>,
    pub jump: Option<String>,
    pub file: PathBuf,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadProblemKind {
    Unreadable(String),
    TooLarge,
    TooManyFiles,
    TooManyHosts,
    TooDeep,
    Exposed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadProblem {
    pub file: PathBuf,
    pub kind: ReadProblemKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigHosts {
    pub hosts: Vec<ConfigHost>,
    pub problems: Vec<ReadProblem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    HostName,
    User,
    Port,
    IdentityFile,
    ProxyJump,
}

#[derive(Debug, Clone)]
enum Scope {
    All,
    Patterns(Vec<String>),
    Never,
}

struct Reader<'a> {
    platform: Platform,
    fs: &'a dyn ConfigFs,
    home: &'a Path,
    scopes: Vec<Scope>,
    settings: Vec<(usize, Key, String)>,
    aliases: Vec<(String, PathBuf, usize)>,
    files: Vec<PathBuf>,
    problems: Vec<ReadProblem>,
    full: bool,
}

impl ConfigHost {
    /// Tells why the entry cannot be connected to from Rustle.
    ///
    /// # Returns
    /// The alias's address problem, or `None` when it can be played.
    pub fn problem(&self) -> Option<Problem> {
        address_problem(&self.alias)
    }

    /// Creates an editable Rustle host from the entry, keeping the alias as its address.
    ///
    /// # Arguments
    /// * `platform` - Whose paths the file holds.
    /// * `uid` - The new host's id.
    /// * `now_ms` - Creation time, Unix milliseconds.
    ///
    /// # Returns
    /// The host: a key host with the entry's first identity file when it is a plain path, else an agent host.
    pub fn to_host(&self, platform: Platform, uid: HostUid, now_ms: i64) -> Host {
        let name: String = self.alias.chars().take(MAX_NAME_CHARS).collect();
        let mut host = Host::new(uid, &name, &self.alias, now_ms);
        if let Some(identity) = self.identity.as_ref().filter(|identity| {
            identity_problem(platform, identity).is_none() && !identity.contains('%')
        }) {
            host.auth = Auth::Key;
            host.identity = identity.clone();
        }
        host
    }
}

/// Reads the hosts a user's ssh config file names, following its `Include`s.
///
/// # Arguments
/// * `platform` - Whose paths the files hold.
/// * `root` - The config file, usually `~/.ssh/config`.
/// * `home` - The home folder, for `~` and for includes relative to `~/.ssh`.
/// * `fs` - The file reader.
///
/// # Returns
/// Every listed alias with the settings ssh would use for it, and what could not be read.
pub fn read_config(platform: Platform, root: &Path, home: &Path, fs: &dyn ConfigFs) -> ConfigHosts {
    let mut reader = Reader {
        platform,
        fs,
        home,
        scopes: vec![Scope::All],
        settings: Vec::new(),
        aliases: Vec::new(),
        files: Vec::new(),
        problems: Vec::new(),
        full: false,
    };
    if !reader.read_file(root, 0, 0) {
        return ConfigHosts::default();
    }
    let hosts = reader
        .aliases
        .iter()
        .map(|(alias, file, line)| reader.describe(alias, file, *line))
        .collect();
    ConfigHosts {
        hosts,
        problems: reader.problems,
    }
}

impl Reader<'_> {
    /// Reads one file into the reader's scopes and settings.
    ///
    /// # Arguments
    /// * `path` - The file.
    /// * `depth` - How many includes led here.
    /// * `scope` - The scope its lines start in.
    ///
    /// # Returns
    /// False when the file does not exist.
    fn read_file(&mut self, path: &Path, depth: usize, scope: usize) -> bool {
        if self.files.iter().any(|seen| seen == path) {
            return true;
        }
        if self.files.len() >= MAX_FILES {
            self.problem(path, ReadProblemKind::TooManyFiles);
            return true;
        }
        self.files.push(path.to_path_buf());
        let text = match self.fs.read(path, MAX_FILE_BYTES) {
            ConfigRead::Text(text) => text,
            ConfigRead::Missing => return false,
            ConfigRead::TooLarge => {
                self.problem(path, ReadProblemKind::TooLarge);
                return true;
            }
            ConfigRead::Failed(reason) => {
                self.problem(path, ReadProblemKind::Unreadable(reason));
                return true;
            }
        };
        let writers = self.fs.writers(path);
        if !writers.is_empty() {
            self.problem(path, ReadProblemKind::Exposed(writers.join(", ")));
        }
        let mut current = scope;
        for (index, raw) in text.lines().enumerate() {
            let Some((keyword, args)) = split_line(raw) else {
                continue;
            };
            match keyword.to_ascii_lowercase().as_str() {
                "host" => {
                    current = self.open_host(&args, path, index + 1);
                }
                "match" => {
                    self.scopes.push(Scope::Never);
                    current = self.scopes.len() - 1;
                }
                "include" if !matches!(self.scopes[current], Scope::Never) => {
                    self.include(&args, path, depth, current);
                }
                other => {
                    if let (Some(key), Some(value)) = (setting_key(other), args.first()) {
                        self.settings.push((current, key, value.clone()));
                    }
                }
            }
        }
        true
    }

    /// Starts a `Host` block and lists its plain aliases.
    ///
    /// # Arguments
    /// * `patterns` - The block's patterns.
    /// * `path` - The file it is in.
    /// * `line` - Its line number, from 1.
    ///
    /// # Returns
    /// The new scope's index.
    fn open_host(&mut self, patterns: &[String], path: &Path, line: usize) -> usize {
        for pattern in patterns {
            let plain = !pattern.starts_with('!') && !pattern.contains(['*', '?']);
            if !plain || self.aliases.iter().any(|(alias, _, _)| alias == pattern) {
                continue;
            }
            if self.aliases.len() >= MAX_HOSTS {
                if !self.full {
                    self.full = true;
                    self.problem(path, ReadProblemKind::TooManyHosts);
                }
                continue;
            }
            self.aliases
                .push((pattern.clone(), path.to_path_buf(), line));
        }
        self.scopes.push(Scope::Patterns(patterns.to_vec()));
        self.scopes.len() - 1
    }

    /// Follows an `Include` line.
    ///
    /// # Arguments
    /// * `args` - The paths it names.
    /// * `path` - The file it is in.
    /// * `depth` - How many includes led to that file.
    /// * `scope` - The scope the included lines start in.
    fn include(&mut self, args: &[String], path: &Path, depth: usize, scope: usize) {
        if depth + 1 > MAX_DEPTH {
            self.problem(path, ReadProblemKind::TooDeep);
            return;
        }
        for arg in args {
            for file in self.expand_include(arg) {
                self.read_file(&file, depth + 1, scope);
            }
        }
    }

    /// Resolves an include path: `~`, relative to `~/.ssh`, and `*` / `?` in its last part.
    ///
    /// # Arguments
    /// * `arg` - The path as written.
    ///
    /// # Returns
    /// The files, sorted.
    fn expand_include(&self, arg: &str) -> Vec<PathBuf> {
        let path = if let Some(rest) = under_home(self.platform, arg) {
            self.home.join(rest)
        } else if is_absolute(self.platform, arg) {
            PathBuf::from(arg)
        } else {
            self.home.join(".ssh").join(arg)
        };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !name.contains(['*', '?']) {
            return vec![path];
        }
        let Some(dir) = path.parent() else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = self
            .fs
            .list(dir)
            .into_iter()
            .filter(|file| {
                file.file_name()
                    .is_some_and(|entry| glob(&name, &entry.to_string_lossy(), false))
            })
            .collect();
        files.sort();
        files
    }

    /// Records a read problem.
    ///
    /// # Arguments
    /// * `path` - The file concerned.
    /// * `kind` - What went wrong.
    fn problem(&mut self, path: &Path, kind: ReadProblemKind) {
        self.problems.push(ReadProblem {
            file: path.to_path_buf(),
            kind,
        });
    }

    /// Collects the settings ssh would use for an alias: the first value of each, in file order.
    ///
    /// # Arguments
    /// * `alias` - The alias.
    /// * `file` - The file it was found in.
    /// * `line` - Its line.
    ///
    /// # Returns
    /// The entry.
    fn describe(&self, alias: &str, file: &Path, line: usize) -> ConfigHost {
        let mut host = ConfigHost {
            alias: alias.to_string(),
            hostname: None,
            user: None,
            port: None,
            identity: None,
            jump: None,
            file: file.to_path_buf(),
            line,
        };
        for (scope, key, value) in &self.settings {
            if !scope_matches(&self.scopes[*scope], alias) {
                continue;
            }
            let slot = match key {
                Key::HostName => &mut host.hostname,
                Key::User => &mut host.user,
                Key::Port => &mut host.port,
                Key::IdentityFile => &mut host.identity,
                Key::ProxyJump => &mut host.jump,
            };
            if slot.is_none() {
                *slot = Some(value.clone());
            }
        }
        host.hostname = host.hostname.map(|name| hostname_tokens(&name, alias));
        host
    }
}

/// Splits a config line into its keyword and arguments.
///
/// # Arguments
/// * `line` - The line.
///
/// # Returns
/// The keyword and its unquoted arguments, or `None` for a blank or comment line.
fn split_line(line: &str) -> Option<(String, Vec<String>)> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let end = trimmed
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(trimmed.len());
    let keyword = trimmed[..end].to_string();
    let mut rest = trimmed[end..].trim_start();
    if let Some(after) = rest.strip_prefix('=') {
        rest = after.trim_start();
    }
    Some((keyword, split_args(rest)))
}

/// Splits arguments as ssh does: whitespace, double or single quotes, backslash escapes, `#` comments.
///
/// # Arguments
/// * `text` - The text after the keyword.
///
/// # Returns
/// The arguments.
fn split_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut chars = text.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        match chars.peek() {
            None | Some('#') => break,
            Some(_) => {}
        }
        let mut arg = String::new();
        let mut quote: Option<char> = None;
        while let Some(c) = chars.next() {
            match (c, quote) {
                ('\\', _)
                    if chars
                        .peek()
                        .is_some_and(|n| matches!(n, '\\' | '"' | '\'' | ' ')) =>
                {
                    arg.extend(chars.next());
                }
                (c, Some(q)) if c == q => quote = None,
                ('"' | '\'', None) => quote = Some(c),
                (c, None) if c.is_whitespace() => break,
                (c, _) => arg.push(c),
            }
        }
        args.push(arg);
    }
    args
}

/// Maps a keyword to the settings Rustle shows.
///
/// # Arguments
/// * `keyword` - The lowercase keyword.
///
/// # Returns
/// The setting, or `None` for any other keyword.
fn setting_key(keyword: &str) -> Option<Key> {
    match keyword {
        "hostname" => Some(Key::HostName),
        "user" => Some(Key::User),
        "port" => Some(Key::Port),
        "identityfile" => Some(Key::IdentityFile),
        "proxyjump" => Some(Key::ProxyJump),
        _ => None,
    }
}

/// Tells whether a block applies to an alias.
///
/// # Arguments
/// * `scope` - The block.
/// * `alias` - The alias.
///
/// # Returns
/// True for global lines, and for `Host` patterns that match with no negated pattern matching.
fn scope_matches(scope: &Scope, alias: &str) -> bool {
    match scope {
        Scope::All => true,
        Scope::Never => false,
        Scope::Patterns(patterns) => {
            let mut matched = false;
            for pattern in patterns {
                if let Some(negated) = pattern.strip_prefix('!') {
                    if glob(negated, alias, true) {
                        return false;
                    }
                } else if glob(pattern, alias, true) {
                    matched = true;
                }
            }
            matched
        }
    }
}

/// Matches text against a pattern with `*` and `?`.
///
/// # Arguments
/// * `pattern` - The pattern.
/// * `text` - The text.
/// * `fold_case` - True to ignore ASCII case.
///
/// # Returns
/// True when the whole text matches.
fn glob(pattern: &str, text: &str, fold_case: bool) -> bool {
    let fold = |c: char| if fold_case { c.to_ascii_lowercase() } else { c };
    let pattern: Vec<char> = pattern.chars().map(fold).collect();
    let text: Vec<char> = text.chars().map(fold).collect();
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

/// Expands `%h` and `%%` in a `HostName` value for display.
///
/// # Arguments
/// * `value` - The value.
/// * `alias` - The alias it applies to.
///
/// # Returns
/// The host name; other tokens are left as written.
fn hostname_tokens(value: &str, alias: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('%', Some('h')) => {
                chars.next();
                out.push_str(alias);
            }
            ('%', Some('%')) => {
                chars.next();
                out.push('%');
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::collections::BTreeMap;

    use super::*;

    #[derive(Default)]
    struct FakeFs {
        files: BTreeMap<PathBuf, ConfigRead>,
        writers: BTreeMap<PathBuf, Vec<String>>,
    }

    impl FakeFs {
        fn with(mut self, path: &str, text: &str) -> Self {
            self.files
                .insert(PathBuf::from(path), ConfigRead::Text(text.to_string()));
            self
        }

        fn failing(mut self, path: &str, read: ConfigRead) -> Self {
            self.files.insert(PathBuf::from(path), read);
            self
        }

        fn shared(mut self, path: &str, writers: &[&str]) -> Self {
            let writers = writers.iter().map(|name| name.to_string()).collect();
            self.writers.insert(PathBuf::from(path), writers);
            self
        }
    }

    impl ConfigFs for FakeFs {
        fn read(&self, path: &Path, limit: usize) -> ConfigRead {
            match self.files.get(path) {
                Some(ConfigRead::Text(text)) if text.len() > limit => ConfigRead::TooLarge,
                Some(read) => read.clone(),
                None => ConfigRead::Missing,
            }
        }

        fn writers(&self, path: &Path) -> Vec<String> {
            self.writers.get(path).cloned().unwrap_or_default()
        }

        fn list(&self, dir: &Path) -> Vec<PathBuf> {
            self.files
                .keys()
                .filter(|path| path.parent() == Some(dir))
                .cloned()
                .collect()
        }
    }

    const ROOT: &str = "/home/ana/.ssh/config";

    fn read(fs: &FakeFs) -> ConfigHosts {
        read_config(Platform::MacOs, Path::new(ROOT), Path::new("/home/ana"), fs)
    }

    fn aliases(hosts: &ConfigHosts) -> Vec<&str> {
        hosts.hosts.iter().map(|host| host.alias.as_str()).collect()
    }

    #[test]
    fn a_missing_file_lists_nothing_and_reports_nothing() {
        assert_eq!(read(&FakeFs::default()), ConfigHosts::default());
    }

    #[test]
    fn plain_aliases_are_listed_with_the_settings_ssh_would_use() {
        let fs = FakeFs::default().with(
            ROOT,
            "# comment\nUser global\n\nHost web web2 *.corp !bad\n  HostName %h.example.com\n  Port=2200\n  IdentityFile \"~/.ssh/my key\"\n  IdentityFile ~/.ssh/second\nhost db\n\tuser = dba\n\tProxyJump web\nHost *\n  User fallback\n  Port 22\n",
        );
        let hosts = read(&fs);
        assert_eq!(aliases(&hosts), vec!["web", "web2", "db"]);
        let web = &hosts.hosts[0];
        assert_eq!(web.hostname.as_deref(), Some("web.example.com"));
        assert_eq!(web.user.as_deref(), Some("global"));
        assert_eq!(web.port.as_deref(), Some("2200"));
        assert_eq!(web.identity.as_deref(), Some("~/.ssh/my key"));
        assert_eq!(web.line, 4);
        let db = &hosts.hosts[2];
        assert_eq!(db.user.as_deref(), Some("global"));
        assert_eq!(db.jump.as_deref(), Some("web"));
        assert_eq!(db.port.as_deref(), Some("22"));
        assert_eq!(db.hostname, None);
        assert!(hosts.problems.is_empty());
    }

    #[test]
    fn negated_and_wildcard_patterns_apply_like_ssh() {
        let fs = FakeFs::default().with(
            ROOT,
            "Host a b\nHost * !b\n  User star\nHost B\n  User upper\n",
        );
        let hosts = read(&fs);
        assert_eq!(hosts.hosts[0].user.as_deref(), Some("star"));
        assert_eq!(hosts.hosts[1].user.as_deref(), Some("upper"));
        assert_eq!(aliases(&hosts), vec!["a", "b", "B"]);
    }

    #[test]
    fn match_blocks_are_skipped_and_their_includes_not_followed() {
        let fs = FakeFs::default()
            .with(
                ROOT,
                "Match host x\n  User matched\n  Include /etc/never\nHost x\n  HostName real\n",
            )
            .with("/etc/never", "Host hidden\n");
        let hosts = read(&fs);
        assert_eq!(aliases(&hosts), vec!["x"]);
        assert_eq!(hosts.hosts[0].user, None);
        assert_eq!(hosts.hosts[0].hostname.as_deref(), Some("real"));
    }

    #[test]
    fn includes_follow_home_relative_absolute_and_glob_paths_once() {
        let fs = FakeFs::default()
            .with(
                ROOT,
                "Include config.d/*.conf ~/extra /etc/abs\nInclude config.d/a.conf\nHost root\n",
            )
            .with("/home/ana/.ssh/config.d/b.conf", "Host b\n")
            .with("/home/ana/.ssh/config.d/a.conf", "Host a\n")
            .with("/home/ana/.ssh/config.d/skip.txt", "Host skip\n")
            .with("/home/ana/extra", "Host extra\n")
            .with("/etc/abs", "Host abs\nInclude /etc/abs\n");
        let hosts = read(&fs);
        assert_eq!(aliases(&hosts), vec!["a", "b", "extra", "abs", "root"]);
        assert_eq!(
            hosts.hosts[0].file,
            PathBuf::from("/home/ana/.ssh/config.d/a.conf")
        );
        assert!(hosts.problems.is_empty());
    }

    #[test]
    fn every_file_that_others_can_change_is_reported_once_and_still_listed() {
        let fs = FakeFs::default()
            .with(
                ROOT,
                "Include /work /private /missing\nInclude /work\nHost root\n",
            )
            .with("/work", "Host work\nInclude /deeper\n")
            .with("/deeper", "Host deeper\n")
            .with("/private", "Host private\n")
            .shared("/work", &["Users", "Ana"])
            .shared("/deeper", &["Users"])
            .shared("/missing", &["Users"]);
        let hosts = read(&fs);
        assert_eq!(aliases(&hosts), vec!["work", "deeper", "private", "root"]);
        let exposed = |file: &str, accounts: &str| ReadProblem {
            file: PathBuf::from(file),
            kind: ReadProblemKind::Exposed(accounts.into()),
        };
        assert_eq!(
            hosts.problems,
            [exposed("/work", "Users, Ana"), exposed("/deeper", "Users")]
        );
        let root = read(&FakeFs::default().with(ROOT, "").shared(ROOT, &["Users"]));
        assert_eq!(root.problems, [exposed(ROOT, "Users")]);
    }

    #[test]
    fn included_lines_start_in_the_including_block_and_the_block_resumes_after() {
        let fs = FakeFs::default()
            .with(ROOT, "Host web\n  Include /inc\n  Port 2\n")
            .with("/inc", "User from_include\nHost other\n  User other_user\n");
        let hosts = read(&fs);
        let web = &hosts.hosts[0];
        assert_eq!(web.user.as_deref(), Some("from_include"));
        assert_eq!(web.port.as_deref(), Some("2"));
        assert_eq!(hosts.hosts[1].port, None);
    }

    #[test]
    fn limits_and_failures_are_reported() {
        let mut deep = FakeFs::default().with(ROOT, "Include /d1\n");
        for level in 1..=10 {
            deep = deep.with(
                &format!("/d{level}"),
                &format!("Include /d{}\nHost h{level}\n", level + 1),
            );
        }
        let hosts = read(&deep);
        assert_eq!(hosts.hosts.len(), MAX_DEPTH);
        assert!(
            hosts
                .problems
                .iter()
                .any(|p| p.kind == ReadProblemKind::TooDeep)
        );

        let many: String = (0..=MAX_HOSTS).map(|n| format!("Host h{n}\n")).collect();
        let hosts = read(&FakeFs::default().with(ROOT, &many));
        assert_eq!(hosts.hosts.len(), MAX_HOSTS);
        assert_eq!(
            hosts
                .problems
                .iter()
                .filter(|p| p.kind == ReadProblemKind::TooManyHosts)
                .count(),
            1
        );

        let fs = FakeFs::default()
            .with(ROOT, "Include /big /locked\nHost ok\n")
            .with("/big", &"#".repeat(MAX_FILE_BYTES + 1))
            .failing("/locked", ConfigRead::Failed("Permission denied".into()));
        let hosts = read(&fs);
        assert_eq!(aliases(&hosts), vec!["ok"]);
        let kinds: Vec<&ReadProblemKind> = hosts.problems.iter().map(|p| &p.kind).collect();
        assert_eq!(
            kinds,
            vec![
                &ReadProblemKind::TooLarge,
                &ReadProblemKind::Unreadable("Permission denied".into())
            ]
        );

        let mut wide = FakeFs::default();
        let mut root = String::new();
        for n in 0..70 {
            root.push_str(&format!("Include /f{n}\n"));
            wide = wide.with(&format!("/f{n}"), &format!("Host f{n}\n"));
        }
        let hosts = read(&wide.with(ROOT, &root));
        assert_eq!(hosts.hosts.len(), MAX_FILES - 1);
        assert!(
            hosts
                .problems
                .iter()
                .any(|p| p.kind == ReadProblemKind::TooManyFiles)
        );

        let unreadable =
            read(&FakeFs::default().failing(ROOT, ConfigRead::Failed("EACCES".into())));
        assert!(unreadable.hosts.is_empty());
        assert_eq!(unreadable.problems.len(), 1);
    }

    #[test]
    fn arguments_split_like_ssh() {
        assert_eq!(
            split_args("a \"b c\" 'd e' f\\ g # rest"),
            vec!["a", "b c", "d e", "f g"]
        );
        assert_eq!(split_args("x#y"), vec!["x#y"]);
        assert_eq!(
            split_line("  Port=22"),
            Some(("Port".into(), vec!["22".into()]))
        );
        assert_eq!(
            split_line("Port = 22"),
            Some(("Port".into(), vec!["22".into()]))
        );
        assert_eq!(split_line("   # c"), None);
        assert!(glob("*.conf", "a.conf", false));
        assert!(!glob("*.conf", "a.conf.bak", false));
        assert!(glob("h?st*", "HOST-1", true));
        assert!(!glob("h?st", "HOST-1", true));
        assert_eq!(hostname_tokens("%h.%%.%r", "web"), "web.%.%r");
    }

    #[test]
    fn entries_copy_into_editable_hosts() {
        let entry = ConfigHost {
            alias: "web".into(),
            hostname: Some("web.example.com".into()),
            user: Some("ana".into()),
            port: Some("2200".into()),
            identity: Some("~/.ssh/web".into()),
            jump: Some("bastion".into()),
            file: PathBuf::from(ROOT),
            line: 1,
        };
        let uid = HostUid::from_bytes([3; 16]);
        let host = entry.to_host(Platform::MacOs, uid, 42);
        assert_eq!(host.name, "web");
        assert_eq!(host.address, "web");
        assert_eq!(host.user, "");
        assert_eq!(host.port, None);
        assert_eq!(host.auth, Auth::Key);
        assert_eq!(host.identity, "~/.ssh/web");
        assert_eq!(host.jump, None);
        assert!(!host.save_output);
        assert_eq!(host.created_ms, 42);
        let tokens = ConfigHost {
            identity: Some("~/.ssh/id_%h".into()),
            ..entry.clone()
        };
        assert_eq!(tokens.to_host(Platform::MacOs, uid, 0).auth, Auth::Agent);
        let relative = ConfigHost {
            identity: Some("id_rsa".into()),
            ..entry.clone()
        };
        assert_eq!(relative.to_host(Platform::MacOs, uid, 0).auth, Auth::Agent);
        assert_eq!(entry.problem(), None);
        let bad = ConfigHost {
            alias: "-x".into(),
            ..entry
        };
        assert_eq!(bad.problem(), Some(Problem::AddressDash));
    }
}
