use rustle_core::platform::Platform;

use crate::model::{Auth, Host, Problem, address_problem};

const PROXY_SHELL: &str = "/bin/sh";
const PROXY_TARGET: &str = "[%h]:%p";
pub const AGENT_VARIABLE: &str = "SSH_AUTH_SOCK";
const PIPES: &str = r"\\.\pipe\";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshCommand {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandOptions<'a> {
    pub platform: Platform,
    pub ssh: &'a str,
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
/// * `options` - The system, its ssh, the home folder and the optional config file every ssh must read.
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
        program: options.ssh.to_string(),
        args,
        env: proxy_env(options.platform, hops),
    })
}

/// Builds the `ssh -G` command that prints what ssh would use for a host, without connecting.
///
/// # Arguments
/// * `host` - The target.
/// * `hops` - Its jump hosts, outermost first.
/// * `options` - The system, its ssh, the home folder and the optional config file.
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
/// * `options` - The system's ssh and the optional config file.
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
        program: options.ssh.to_string(),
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
/// * `options` - The system, its ssh, the home folder and the optional config file.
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
    let mut words = vec![Word::Literal(options.ssh.to_string())];
    words.extend(config_args(options).into_iter().map(Word::Literal));
    words.extend(host_words(hop, rest, options)?);
    words.push(Word::Literal("-W".to_string()));
    words.push(Word::Tokens(PROXY_TARGET));
    words.push(Word::Literal("--".to_string()));
    words.push(Word::Literal(hop.address.clone()));
    Ok(words)
}

/// Joins proxy command words into the text ssh expands and runs, through a shell on macOS and without one on Windows.
///
/// # Arguments
/// * `platform` - Whose ssh runs it.
/// * `words` - The words.
///
/// # Returns
/// Each word quoted, with `%` doubled in literal words.
pub fn render(platform: Platform, words: &[Word]) -> String {
    words
        .iter()
        .map(|word| match word {
            Word::Literal(text) => double_percent(&quote(platform, text)),
            Word::Tokens(text) => quote(platform, text),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Quotes a word for a POSIX shell, or for the way Windows programs split their command line.
///
/// # Arguments
/// * `platform` - Which of the two.
/// * `text` - The word.
///
/// # Returns
/// The word in single quotes, or in double quotes on Windows.
pub fn quote(platform: Platform, text: &str) -> String {
    match platform {
        Platform::MacOs => format!("'{}'", text.replace('\'', "'\\''")),
        Platform::Windows => {
            let mut quoted = String::from('"');
            let mut backslashes = 0;
            for character in text.chars() {
                match character {
                    '\\' => backslashes += 1,
                    '"' => {
                        quoted.extend(std::iter::repeat_n('\\', backslashes + 1));
                        backslashes = 0;
                    }
                    _ => backslashes = 0,
                }
                quoted.push(character);
            }
            quoted.extend(std::iter::repeat_n('\\', backslashes));
            quoted + "\""
        }
    }
}

/// Reads an agent's address as the ssh of Windows does, which only talks to agents on a pipe of this PC.
///
/// # Arguments
/// * `address` - The value of `SSH_AUTH_SOCK`.
///
/// # Returns
/// The pipe's name with backslashes, or `None` for any other address, as the ones of Git Bash.
pub fn agent_pipe(address: &str) -> Option<String> {
    let pipe = address.replace('/', "\\");
    pipe.get(..PIPES.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(PIPES))
        .then_some(pipe)
}

/// Tells whether ssh should inherit a variable: on Windows an agent of Git Bash is of no use to it.
///
/// # Arguments
/// * `platform` - Whose ssh it is.
/// * `name` - The variable's name.
/// * `value` - Its value.
///
/// # Returns
/// False on Windows for an agent address that is not a pipe.
pub fn reaches_ssh(platform: Platform, name: &str, value: &str) -> bool {
    platform != Platform::Windows
        || !name.eq_ignore_ascii_case(AGENT_VARIABLE)
        || agent_pipe(value).is_some()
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
/// * `options` - The system, its ssh, the home folder and the optional config file.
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
    if let Some(problem) = host.field_problems(options.platform).into_iter().next() {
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
            double_percent(&host.identity_path(options.platform, options.home)),
            "-o".to_string(),
            "IdentitiesOnly=yes".to_string(),
        ]),
        Auth::Password => args.extend([
            "-o".to_string(),
            "PreferredAuthentications=password,keyboard-interactive".to_string(),
        ]),
    }
    if !hops.is_empty() {
        let proxy = render(options.platform, &proxy_words(hops, options)?);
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
/// * `platform` - Whose ssh it is.
/// * `hops` - The jump hosts.
///
/// # Returns
/// `SHELL=/bin/sh` when there is a proxy command, else nothing; Windows uses no shell.
fn proxy_env(platform: Platform, hops: &[&Host]) -> Vec<(String, String)> {
    if hops.is_empty() || platform == Platform::Windows {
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

    mod proxy;
    #[cfg(unix)]
    mod unix_tests;

    use super::*;
    use crate::ids::HostUid;
    use crate::model::chain;

    const HOME: &str = "/Users/ana";

    fn options() -> CommandOptions<'static> {
        CommandOptions {
            platform: Platform::MacOs,
            ssh: "/usr/bin/ssh",
            home: HOME,
            config_file: None,
        }
    }

    fn host(byte: u8, address: &str) -> Host {
        Host::new(HostUid::from_bytes([byte; 16]), "h", address, 0)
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
            config_file: Some("/tmp/t/config"),
            ..options()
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

    fn windows_options() -> CommandOptions<'static> {
        CommandOptions {
            platform: Platform::Windows,
            ssh: "C:\\Windows\\System32\\OpenSSH\\ssh.exe",
            home: "C:\\Users\\Ana",
            config_file: None,
        }
    }

    fn windows_split(line: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut word = String::new();
        let (mut quoted, mut backslashes) = (false, 0);
        for character in line.chars().chain([' ']) {
            if character == '\\' {
                backslashes += 1;
                continue;
            }
            let escaped = character == '"' && backslashes % 2 == 1;
            let kept = if character == '"' {
                backslashes / 2
            } else {
                backslashes
            };
            word.extend(std::iter::repeat_n('\\', kept));
            backslashes = 0;
            match character {
                '"' if !escaped => quoted = !quoted,
                ' ' | '\t' if !quoted => words.push(std::mem::take(&mut word)),
                character => word.push(character),
            }
        }
        assert!(!quoted && word.is_empty(), "{line}");
        words
    }

    #[test]
    fn windows_programs_split_proxy_commands_back_into_the_intended_words() {
        let options = CommandOptions {
            home: "C:\\Users\\Ana María",
            ..windows_options()
        };
        let roots = ["C:\\k k\\", "~\\"];
        proxy::check(&options, "C:\\a b\\%c'onfig", roots, windows_split);
    }

    #[test]
    fn windows_runs_the_proxy_command_without_a_shell() {
        let mut jump = host(2, "bastion");
        jump.auth = Auth::Key;
        jump.identity = r"~\.ssh\id 1".into();
        let mut target = host(1, "db");
        target.jump = Some(jump.uid);
        let command = ssh_command(&target, &[&jump], &windows_options()).unwrap();
        assert_eq!(command.program, windows_options().ssh);
        assert!(command.env.is_empty());
        assert_eq!(
            command.args[1],
            concat!(
                r#"ProxyCommand="C:\Windows\System32\OpenSSH\ssh.exe" "-i" "C:\Users\Ana\.ssh\id 1" "#,
                r#""-o" "IdentitiesOnly=yes" "-W" "[%h]:%p" "--" "bastion""#
            )
        );
    }

    #[test]
    fn only_an_agent_on_a_pipe_reaches_the_ssh_of_windows() {
        let reaches = |platform, value| reaches_ssh(platform, "SSH_AUTH_SOCK", value);
        for value in ["\\\\.\\pipe\\openssh-ssh-agent", "//./pipe/other"] {
            assert!(reaches(Platform::Windows, value), "{value}");
        }
        for value in ["/tmp/ssh-x/agent.1", ""] {
            assert!(!reaches(Platform::Windows, value), "{value}");
            assert!(reaches(Platform::MacOs, value), "{value}");
        }
        assert!(!reaches_ssh(Platform::Windows, "ssh_auth_sock", "/tmp/a"));
        assert!(reaches_ssh(Platform::Windows, "Path", "/tmp/a"));
    }

    #[test]
    fn the_pipe_of_an_agent_is_named_the_same_however_it_was_written() {
        for address in [r"\\.\pipe\other", "//./pipe/other", r"\\./pipe\other"] {
            assert_eq!(agent_pipe(address).as_deref(), Some(r"\\.\pipe\other"));
        }
        assert_eq!(
            agent_pipe(r"\\.\PIPE\other").as_deref(),
            Some(r"\\.\PIPE\other")
        );
        for address in [
            "",
            "/tmp/ssh-x/agent.1",
            r"\\far\pipe\other",
            r"C:\pipe",
            "ñ",
        ] {
            assert_eq!(agent_pipe(address), None, "{address}");
        }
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
}
