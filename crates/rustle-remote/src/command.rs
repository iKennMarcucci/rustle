use crate::model::{Auth, Host, Problem, address_problem};

pub const SSH_PROGRAM: &str = "/usr/bin/ssh";
const PROXY_SHELL: &str = "/bin/sh";
const PROXY_TARGET: &str = "[%h]:%p";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshCommand {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandOptions<'a> {
    pub home: &'a str,
    pub config_file: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Word {
    Literal(String),
    Tokens(&'static str),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effective {
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub host_key_alias: Option<String>,
}

impl Effective {
    /// Returns the host name ssh puts in its password prompt.
    ///
    /// # Returns
    /// The host key alias when set, else the resolved host name.
    pub fn prompt_host(&self) -> Option<&str> {
        self.host_key_alias.as_deref().or(self.hostname.as_deref())
    }
}

/// Builds the system ssh command line that connects to a saved host.
///
/// # Arguments
/// * `host` - The target.
/// * `hops` - Its jump hosts, outermost first, as `chain` returns them.
/// * `options` - Home folder and the optional config file every ssh must read.
///
/// # Returns
/// Program, arguments ending in `-- <address>`, and the environment ssh needs.
///
/// # Errors
/// The first problem of the target's or a hop's fields.
pub fn ssh_command(
    host: &Host,
    hops: &[&Host],
    options: &CommandOptions<'_>,
) -> Result<SshCommand, Problem> {
    let mut args = config_args(options);
    args.extend(literals(host_words(host, hops, options)?));
    args.push("--".to_string());
    args.push(host.address.clone());
    Ok(SshCommand {
        program: SSH_PROGRAM.to_string(),
        args,
        env: proxy_env(hops),
    })
}

/// Builds the `ssh -G` command that prints what ssh would use for a host, without connecting.
///
/// # Arguments
/// * `host` - The target.
/// * `hops` - Its jump hosts, outermost first.
/// * `options` - Home folder and the optional config file.
///
/// # Returns
/// The command.
///
/// # Errors
/// The first problem of the target's or a hop's fields.
pub fn effective_command(
    host: &Host,
    hops: &[&Host],
    options: &CommandOptions<'_>,
) -> Result<SshCommand, Problem> {
    let mut command = ssh_command(host, hops, options)?;
    command.args.insert(0, "-G".to_string());
    Ok(command)
}

/// Builds the command that connects to a `~/.ssh/config` entry by its alias.
///
/// # Arguments
/// * `alias` - The entry's alias.
/// * `options` - The optional config file.
///
/// # Returns
/// `ssh -- <alias>`, so the file supplies every setting.
///
/// # Errors
/// The alias's address problem.
pub fn config_command(alias: &str, options: &CommandOptions<'_>) -> Result<SshCommand, Problem> {
    if let Some(problem) = address_problem(alias) {
        return Err(problem);
    }
    let mut args = config_args(options);
    args.push("--".to_string());
    args.push(alias.to_string());
    Ok(SshCommand {
        program: SSH_PROGRAM.to_string(),
        args,
        env: Vec::new(),
    })
}

/// Reads the settings ssh reports with `-G`.
///
/// # Arguments
/// * `output` - Its standard output.
///
/// # Returns
/// The host name, user, port and host key alias it found.
pub fn parse_effective(output: &str) -> Effective {
    let mut effective = Effective::default();
    for line in output.lines() {
        let Some((key, value)) = line.trim().split_once(' ') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.to_ascii_lowercase().as_str() {
            "hostname" => effective.hostname = Some(value.to_string()),
            "user" => effective.user = Some(value.to_string()),
            "port" => effective.port = value.parse().ok(),
            "hostkeyalias" => effective.host_key_alias = Some(value.to_string()),
            _ => {}
        }
    }
    effective
}

/// Builds the words of a proxy command that reaches the last hop through the ones before it.
///
/// # Arguments
/// * `hops` - The hops, outermost first; must not be empty.
/// * `options` - Home folder and the optional config file.
///
/// # Returns
/// The words, `-W '[%h]:%p'` being the only tokens ssh expands.
///
/// # Errors
/// The first problem of a hop's fields.
pub fn proxy_words(hops: &[&Host], options: &CommandOptions<'_>) -> Result<Vec<Word>, Problem> {
    let Some((hop, rest)) = hops.split_last() else {
        return Ok(Vec::new());
    };
    let mut words = vec![Word::Literal(SSH_PROGRAM.to_string())];
    words.extend(config_args(options).into_iter().map(Word::Literal));
    words.extend(host_words(hop, rest, options)?);
    words.push(Word::Literal("-W".to_string()));
    words.push(Word::Tokens(PROXY_TARGET));
    words.push(Word::Literal("--".to_string()));
    words.push(Word::Literal(hop.address.clone()));
    Ok(words)
}

/// Joins proxy command words into the text ssh expands and hands to a shell.
///
/// # Arguments
/// * `words` - The words.
///
/// # Returns
/// Each word single-quoted, with `%` doubled in literal words.
pub fn render(words: &[Word]) -> String {
    words
        .iter()
        .map(|word| match word {
            Word::Literal(text) => double_percent(&quote(text)),
            Word::Tokens(text) => quote(text),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Quotes a word for a POSIX shell.
///
/// # Arguments
/// * `text` - The word.
///
/// # Returns
/// The word in single quotes, each inner quote written as `'\''`.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Escapes `%` so ssh's token expansion gives the text back.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// The text with every `%` doubled.
pub fn double_percent(text: &str) -> String {
    text.replace('%', "%%")
}

/// Builds the options that select a host's user, port, key or password and jump hosts.
///
/// # Arguments
/// * `host` - The host.
/// * `hops` - Its jump hosts, outermost first.
/// * `options` - Home folder and the optional config file.
///
/// # Returns
/// The option words, all literal.
///
/// # Errors
/// The first problem of the host's or a hop's fields.
fn host_words(
    host: &Host,
    hops: &[&Host],
    options: &CommandOptions<'_>,
) -> Result<Vec<Word>, Problem> {
    if let Some(problem) = host.field_problems().into_iter().next() {
        return Err(problem);
    }
    let mut args: Vec<String> = Vec::new();
    if !host.user.is_empty() {
        args.extend(["-l".to_string(), host.user.clone()]);
    }
    if let Some(port) = host.port {
        args.extend(["-p".to_string(), port.to_string()]);
    }
    match host.auth {
        Auth::Agent => {}
        Auth::Key => args.extend([
            "-i".to_string(),
            double_percent(&host.identity_path(options.home)),
            "-o".to_string(),
            "IdentitiesOnly=yes".to_string(),
        ]),
        Auth::Password => args.extend([
            "-o".to_string(),
            "PreferredAuthentications=password,keyboard-interactive".to_string(),
        ]),
    }
    if !hops.is_empty() {
        let proxy = render(&proxy_words(hops, options)?);
        args.extend(["-o".to_string(), format!("ProxyCommand={proxy}")]);
    }
    Ok(args.into_iter().map(Word::Literal).collect())
}

/// Returns the `-F` option when a config file is forced.
///
/// # Arguments
/// * `options` - The command options.
///
/// # Returns
/// `-F <path>`, or nothing.
fn config_args(options: &CommandOptions<'_>) -> Vec<String> {
    options
        .config_file
        .map(|path| vec!["-F".to_string(), path.to_string()])
        .unwrap_or_default()
}

/// Returns the environment that makes ssh run proxy commands with a POSIX shell.
///
/// # Arguments
/// * `hops` - The jump hosts.
///
/// # Returns
/// `SHELL=/bin/sh` when there is a proxy command, else nothing.
fn proxy_env(hops: &[&Host]) -> Vec<(String, String)> {
    if hops.is_empty() {
        Vec::new()
    } else {
        vec![("SHELL".to_string(), PROXY_SHELL.to_string())]
    }
}

/// Takes the text of words known to be literal.
///
/// # Arguments
/// * `words` - The words.
///
/// # Returns
/// Their texts.
fn literals(words: Vec<Word>) -> Vec<String> {
    words
        .into_iter()
        .map(|word| match word {
            Word::Literal(text) => text,
            Word::Tokens(text) => text.to_string(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::process::Command;

    use super::*;
    use crate::ids::HostUid;
    use crate::model::chain;

    const HOME: &str = "/Users/ana";

    fn options() -> CommandOptions<'static> {
        CommandOptions {
            home: HOME,
            config_file: None,
        }
    }

    fn host(byte: u8, address: &str) -> Host {
        Host::new(HostUid::from_bytes([byte; 16]), "h", address, 0)
    }

    fn percent_expand(text: &str, host: &str, port: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars();
        while let Some(character) = chars.next() {
            if character != '%' {
                out.push(character);
                continue;
            }
            match chars.next() {
                Some('%') => out.push('%'),
                Some('h') => out.push_str(host),
                Some('p') => out.push_str(port),
                other => panic!("unknown token %{other:?} in {text}"),
            }
        }
        out
    }

    fn shell_split(command: &str) -> Vec<String> {
        let output = Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("printf '%s\\0' {command}"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{command}");
        let text = String::from_utf8(output.stdout).unwrap();
        let mut words: Vec<String> = text.split('\0').map(str::to_string).collect();
        words.pop();
        words
    }

    fn resolved(words: &[Word], host: &str, port: &str) -> Vec<String> {
        words
            .iter()
            .map(|word| match word {
                Word::Literal(text) => text.clone(),
                Word::Tokens(text) => percent_expand(text, host, port),
            })
            .collect()
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, bound: usize) -> usize {
            (self.next() % bound as u64) as usize
        }
    }

    fn hostile_path(rng: &mut Rng) -> String {
        const ALPHABET: &[&str] = &[
            "a", "Z", "0", " ", "'", "\"", "$", "`", "\\", "%", "%h", "%%", ";", "&", "|", "*",
            "?", "!", "(", ")", "{", "}", "#", "~", "é", "<", ">", "\t", "=", "-", "/",
        ];
        loop {
            let length = 1 + rng.below(12);
            let tail: String = (0..length)
                .map(|_| ALPHABET[rng.below(ALPHABET.len())])
                .collect();
            let path = if rng.below(2) == 0 {
                format!("/k/{tail}")
            } else {
                format!("~/{tail}")
            };
            if crate::model::identity_problem(&path).is_none() {
                return path;
            }
        }
    }

    #[test]
    fn each_auth_method_selects_its_options_and_the_address_comes_after_dashes() {
        let mut target = host(1, "example.com");
        assert_eq!(
            ssh_command(&target, &[], &options()).unwrap().args,
            vec!["--", "example.com"]
        );
        target.user = "deploy".into();
        target.port = Some(2222);
        target.auth = Auth::Key;
        target.identity = "~/.ssh/id_%h".into();
        let command = ssh_command(&target, &[], &options()).unwrap();
        assert_eq!(command.program, "/usr/bin/ssh");
        assert_eq!(
            command.args,
            vec![
                "-l",
                "deploy",
                "-p",
                "2222",
                "-i",
                "/Users/ana/.ssh/id_%%h",
                "-o",
                "IdentitiesOnly=yes",
                "--",
                "example.com"
            ]
        );
        assert!(command.env.is_empty());
        target.auth = Auth::Password;
        let args = ssh_command(&target, &[], &options()).unwrap().args;
        assert!(
            args.contains(&"PreferredAuthentications=password,keyboard-interactive".to_string())
        );
        assert!(!args.iter().any(|arg| arg.contains("StrictHostKeyChecking")));
    }

    #[test]
    fn a_forced_config_file_goes_first_and_reaches_every_hop() {
        let jump = host(2, "bastion");
        let mut target = host(1, "db");
        target.jump = Some(jump.uid);
        let all = vec![jump.clone()];
        let hops = chain(&target, &all).unwrap();
        let options = CommandOptions {
            home: HOME,
            config_file: Some("/tmp/t/config"),
        };
        let command = ssh_command(&target, &hops, &options).unwrap();
        assert_eq!(&command.args[..2], ["-F", "/tmp/t/config"]);
        let proxy = command
            .args
            .iter()
            .find(|a| a.starts_with("ProxyCommand="))
            .unwrap();
        assert!(proxy.contains("'-F' '/tmp/t/config'"), "{proxy}");
        assert_eq!(
            command.env,
            vec![("SHELL".to_string(), "/bin/sh".to_string())]
        );
        let effective = effective_command(&target, &hops, &options).unwrap();
        assert_eq!(effective.args[0], "-G");
        assert_eq!(effective.args.last().map(String::as_str), Some("db"));
    }

    #[test]
    fn invalid_fields_never_reach_the_command_line() {
        let target = host(1, "-oProxyCommand=evil");
        assert_eq!(
            ssh_command(&target, &[], &options()),
            Err(Problem::AddressDash)
        );
        let mut user = host(1, "example.com");
        user.user = "-oops".into();
        assert_eq!(ssh_command(&user, &[], &options()), Err(Problem::UserDash));
        let mut hop = host(2, "bastion");
        hop.user = "a b".into();
        let mut target = host(1, "db");
        target.jump = Some(hop.uid);
        assert_eq!(
            ssh_command(&target, &[&hop], &options()),
            Err(Problem::UserInvalid)
        );
        assert_eq!(
            config_command("-F/etc", &options()),
            Err(Problem::AddressDash)
        );
        assert_eq!(
            config_command("web", &options()).unwrap().args,
            vec!["--", "web"]
        );
    }

    #[test]
    fn effective_settings_are_read_from_ssh_g_output() {
        let output =
            "user ana\nhostname 10.0.0.5\nport 2200\naddressfamily any\nhostkeyalias web\n";
        let effective = parse_effective(output);
        assert_eq!(effective.user.as_deref(), Some("ana"));
        assert_eq!(effective.hostname.as_deref(), Some("10.0.0.5"));
        assert_eq!(effective.port, Some(2200));
        assert_eq!(effective.prompt_host(), Some("web"));
        let bare = parse_effective("hostname db\nport x\nuser\n");
        assert_eq!(bare.prompt_host(), Some("db"));
        assert_eq!(bare.port, None);
        assert_eq!(bare.user, None);
        assert_eq!(parse_effective(""), Effective::default());
    }

    #[test]
    fn proxy_commands_split_back_into_the_intended_words_through_ssh_and_sh() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for case in 0..60 {
            let depth = 1 + rng.below(4);
            let mut hosts: Vec<Host> = Vec::new();
            for index in 0..=depth {
                let byte = u8::try_from(index + 1).unwrap();
                let address =
                    ["bastion.example", "10.1.2.3", "fe80::1%en0", "jump_01"][rng.below(4)];
                let mut item = host(byte, address);
                item.auth = Auth::Key;
                item.identity = hostile_path(&mut rng);
                if rng.below(2) == 0 {
                    item.user = ["ana", "svc.deploy", "j-doe"][rng.below(3)].into();
                }
                if rng.below(2) == 0 {
                    item.port = Some(u16::try_from(1 + rng.below(65534)).unwrap());
                }
                if index > 0 {
                    item.jump = Some(hosts[index - 1].uid);
                }
                hosts.push(item);
            }
            let target = hosts.pop().unwrap();
            let all = hosts.clone();
            let mut hops: Vec<&Host> = chain(&target, &all).unwrap();
            assert_eq!(hops.len(), depth);
            let config = if case % 3 == 0 {
                Some("/tmp/a b/%c'onfig")
            } else {
                None
            };
            let options = CommandOptions {
                home: "/Users/a'n a",
                config_file: config,
            };
            let mut reached = target.clone();
            while !hops.is_empty() {
                let words = proxy_words(&hops, &options).unwrap();
                let port = reached.port.unwrap_or(22).to_string();
                let expanded = percent_expand(&render(&words), &reached.address, &port);
                let split = shell_split(&expanded);
                assert_eq!(
                    split,
                    resolved(&words, &reached.address, &port),
                    "case {case}"
                );
                let hop = *hops.last().unwrap();
                let identity_at = split.iter().position(|word| word == "-i").unwrap();
                assert_eq!(
                    percent_expand(&split[identity_at + 1], "x", "1"),
                    hop.identity_path(options.home),
                    "case {case}"
                );
                assert_eq!(split.last(), Some(&hop.address));
                assert_eq!(split[split.len() - 2], "--");
                reached = hop.clone();
                hops.pop();
            }
        }
    }
}
