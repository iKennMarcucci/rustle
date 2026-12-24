use std::collections::HashSet;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::format::keychain_label;
use rustle_core::platform::Platform;
use rustle_remote::{
    CommandOptions, ConfigHost, Effective, Expected, Host, HostUid, Problem, SshCommand, chain,
    config_command, effective_command, expected_for, parse_effective, reaches_ssh, ssh_command,
};

use crate::jobs::environment::{LoginEnv, set_var, terminal_env};
use crate::platform::hide_window;

pub const EFFECTIVE_TIMEOUT: Duration = Duration::from_secs(2);
const EFFECTIVE_POLL: Duration = Duration::from_millis(20);

#[derive(Debug, Clone)]
pub struct Plan {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    pub title: String,
    pub expected: Vec<Expected>,
    pub labels: Vec<(HostUid, String)>,
}

pub struct Inputs<'a> {
    pub platform: Platform,
    pub ssh: &'a str,
    pub host: &'a Host,
    pub all: &'a [Host],
    pub home: &'a str,
    pub config_file: Option<&'a str>,
    pub local_user: &'a str,
    pub stored: &'a HashSet<HostUid>,
    pub suspects: &'a HashSet<HostUid>,
    pub login: &'a LoginEnv,
}

/// Returns the user ssh logs in as when nothing names another.
///
/// # Arguments
/// * `platform` - The system.
///
/// # Returns
/// The name the system gave this session, in lower case on Windows as its ssh writes it.
pub fn local_user(platform: Platform) -> String {
    let user = |variable| std::env::var(variable).unwrap_or_default();
    match platform {
        Platform::MacOs => user("USER"),
        Platform::Windows => user("USERNAME").to_lowercase(),
    }
}

/// Builds the environment ssh starts from.
///
/// # Arguments
/// * `platform` - The system.
/// * `login` - The login environment.
/// * `home` - The home folder.
///
/// # Returns
/// The variables, without an agent this system's ssh cannot use.
fn ssh_env(platform: Platform, login: &LoginEnv, home: &str) -> Vec<(String, String)> {
    let mut env = terminal_env(login);
    env.retain(|(name, value)| reaches_ssh(platform, name, value));
    set_var(&mut env, "PWD", home);
    env
}

/// Names the user and address a connection's block shows.
///
/// # Arguments
/// * `host` - The target.
/// * `local_user` - The user ssh falls back to.
///
/// # Returns
/// `<name> · <user>@<address>`.
pub fn connection_title(host: &Host, local_user: &str) -> String {
    let user = if host.user.is_empty() {
        local_user
    } else {
        host.user.as_str()
    };
    format!("{} · {user}@{}", host.name, host.address)
}

pub struct ConfigInputs<'a> {
    pub platform: Platform,
    pub ssh: &'a str,
    pub entry: &'a ConfigHost,
    pub home: &'a str,
    pub config_file: Option<&'a str>,
    pub local_user: &'a str,
    pub login: &'a LoginEnv,
}

/// Names the user and host name a config entry's block shows.
///
/// # Arguments
/// * `entry` - The entry.
/// * `local_user` - The user ssh falls back to.
///
/// # Returns
/// `<alias> · <user>@<hostname>`, with the alias standing in for a host name the file does not set.
pub fn config_title(entry: &ConfigHost, local_user: &str) -> String {
    let user = entry.user.as_deref().unwrap_or(local_user);
    let hostname = entry.hostname.as_deref().unwrap_or(&entry.alias);
    format!("{} · {user}@{hostname}", entry.alias)
}

/// Works out the plain `ssh <alias>` for a config entry: no askpass, ssh asks in the terminal.
///
/// # Arguments
/// * `inputs` - The entry, the folders and the login environment.
///
/// # Returns
/// The program, arguments, environment and block title, with nothing expected.
///
/// # Errors
/// The alias's problem.
pub fn plan_config(inputs: &ConfigInputs<'_>) -> Result<Plan, Problem> {
    let options = CommandOptions {
        platform: inputs.platform,
        ssh: inputs.ssh,
        home: inputs.home,
        config_file: inputs.config_file,
    };
    let command = config_command(&inputs.entry.alias, &options)?;
    let mut env = ssh_env(inputs.platform, inputs.login, inputs.home);
    for (name, value) in &command.env {
        set_var(&mut env, name, value);
    }
    Ok(Plan {
        program: PathBuf::from(&command.program),
        args: command.args,
        env,
        cwd: PathBuf::from(inputs.home),
        title: config_title(inputs.entry, inputs.local_user),
        expected: Vec::new(),
        labels: Vec::new(),
    })
}

/// Works out everything needed to start ssh for a saved host, except the askpass variables.
///
/// # Arguments
/// * `inputs` - The host, the saved hosts, the folders, the Keychain state and the login environment.
/// * `resolve` - Runs an `ssh -G` command with an environment and reads what it prints.
///
/// # Returns
/// The program, arguments, environment, block title and the principal each host of the chain expects.
///
/// # Errors
/// The chain's or a field's problem.
pub fn plan(
    inputs: &Inputs<'_>,
    resolve: impl Fn(&SshCommand, &[(String, String)]) -> Effective,
) -> Result<Plan, Problem> {
    let hops = chain(inputs.host, inputs.all)?;
    let options = CommandOptions {
        platform: inputs.platform,
        ssh: inputs.ssh,
        home: inputs.home,
        config_file: inputs.config_file,
    };
    let command = ssh_command(inputs.host, &hops, &options)?;
    let base = ssh_env(inputs.platform, inputs.login, inputs.home);
    let principal = |host: &Host, before: &[&Host]| -> Result<Expected, Problem> {
        let probe = effective_command(host, before, &options)?;
        let mut env = base.clone();
        for (name, value) in &probe.env {
            set_var(&mut env, name, value);
        }
        let effective = resolve(&probe, &env);
        Ok(expected_for(
            inputs.platform,
            host,
            &effective,
            inputs.home,
            inputs.local_user,
            inputs.stored.contains(&host.uid),
            inputs.suspects.contains(&host.uid),
        ))
    };
    let mut expected = Vec::with_capacity(hops.len() + 1);
    for (index, hop) in hops.iter().enumerate() {
        expected.push(principal(hop, &hops[..index])?);
    }
    expected.push(principal(inputs.host, &hops)?);
    let labels = hops
        .iter()
        .copied()
        .chain(std::iter::once(inputs.host))
        .map(|host| (host.uid, keychain_label(&host.name)))
        .collect();
    let mut env = base;
    for (name, value) in &command.env {
        set_var(&mut env, name, value);
    }
    Ok(Plan {
        program: PathBuf::from(&command.program),
        args: command.args,
        env,
        cwd: PathBuf::from(inputs.home),
        title: connection_title(inputs.host, inputs.local_user),
        expected,
        labels,
    })
}

/// Runs `ssh -G` with a deadline and reads the settings it prints.
///
/// # Arguments
/// * `command` - The `ssh -G` command.
/// * `env` - Its whole environment.
///
/// # Returns
/// What ssh resolved, or nothing when it failed or took longer than the deadline.
pub fn resolve_effective(command: &SshCommand, env: &[(String, String)]) -> Effective {
    let mut probe = Command::new(&command.program);
    probe
        .args(&command.args)
        .env_clear()
        .envs(env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    hide_window(&mut probe);
    let Ok(mut child) = probe.spawn() else {
        return Effective::default();
    };
    let reader = child.stdout.take().map(|mut stdout| {
        thread::spawn(move || {
            let mut output = String::new();
            stdout.read_to_string(&mut output).ok();
            output
        })
    });
    let deadline = Instant::now() + EFFECTIVE_TIMEOUT;
    let succeeded = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => thread::sleep(EFFECTIVE_POLL),
            Ok(None) | Err(_) => {
                child.kill().ok();
                child.wait().ok();
                break false;
            }
        }
    };
    let output = reader
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    if succeeded {
        parse_effective(&output)
    } else {
        Effective::default()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    #[cfg(unix)]
    mod unix_tests;

    use std::sync::Mutex;

    use rustle_remote::{Auth, Wanted};

    use super::*;

    fn host(byte: u8, name: &str, address: &str) -> Host {
        Host::new(HostUid::from_bytes([byte; 16]), name, address, 0)
    }

    fn login() -> LoginEnv {
        LoginEnv {
            vars: vec![
                ("PATH".to_string(), "/usr/bin:/bin".to_string()),
                ("SSH_AUTH_SOCK".to_string(), "/tmp/agent".to_string()),
                ("RUSTLE_SSH_CONFIG".to_string(), "/x".to_string()),
                ("TERM_SESSION_ID".to_string(), "parent".to_string()),
                ("LANG".to_string(), "es_ES.UTF-8".to_string()),
            ],
            captured: true,
        }
    }

    fn entry(alias: &str) -> ConfigHost {
        ConfigHost {
            alias: alias.to_string(),
            hostname: None,
            user: None,
            port: None,
            identity: None,
            jump: None,
            file: PathBuf::from("/Users/someone/.ssh/config"),
            line: 1,
        }
    }

    #[test]
    fn a_config_plan_is_plain_ssh_to_the_alias_with_the_login_environment() {
        let prod = entry("prod");
        let login = login();
        let inputs = |entry| ConfigInputs {
            platform: Platform::MacOs,
            ssh: "/usr/bin/ssh",
            entry,
            home: "/Users/someone",
            config_file: Some("/scratch/ssh_config"),
            local_user: "someone",
            login: &login,
        };
        let plan = plan_config(&inputs(&prod)).unwrap();
        assert_eq!(plan.program, PathBuf::from("/usr/bin/ssh"));
        assert_eq!(plan.args, ["-F", "/scratch/ssh_config", "--", "prod"]);
        assert!(plan.expected.is_empty() && plan.labels.is_empty());
        assert_eq!(plan.title, "prod · someone@prod");
        let names: Vec<&str> = plan.env.iter().map(|(name, _)| name.as_str()).collect();
        assert!(names.contains(&"SSH_AUTH_SOCK"));
        assert!(!names.iter().any(|name| name.starts_with("RUSTLE_")));
        assert!(!names.iter().any(|name| name.starts_with("SSH_ASKPASS")));
        assert_eq!(plan.cwd, PathBuf::from("/Users/someone"));
        let mut deploy = prod.clone();
        deploy.user = Some("deploy".to_string());
        deploy.hostname = Some("10.0.0.5".to_string());
        assert_eq!(
            plan_config(&inputs(&deploy)).unwrap().title,
            "prod · deploy@10.0.0.5"
        );
        assert!(plan_config(&inputs(&entry("-oProxyCommand=x"))).is_err());
    }

    #[test]
    fn a_plan_carries_the_login_agent_and_the_principal_of_every_hop() {
        let mut gate = host(1, "Gate", "gate.example.com");
        gate.auth = Auth::Password;
        gate.user = "ops".to_string();
        let mut web = host(2, "Web", "10.0.0.5");
        web.auth = Auth::Key;
        web.identity = "~/.ssh/id_web".to_string();
        web.jump = Some(gate.uid);
        let all = vec![gate.clone(), web.clone()];
        let stored: HashSet<HostUid> = [web.uid].into();
        let suspects: HashSet<HostUid> = [gate.uid].into();
        let login = login();
        let seen = Mutex::new(Vec::new());
        let plan = plan(
            &Inputs {
                platform: Platform::MacOs,
                ssh: "/usr/bin/ssh",
                host: &web,
                all: &all,
                home: "/Users/someone",
                config_file: Some("/scratch/ssh_config"),
                local_user: "someone",
                stored: &stored,
                suspects: &suspects,
                login: &login,
            },
            |command, env| {
                assert_eq!(command.args.first().map(String::as_str), Some("-G"));
                assert!(env.iter().all(|(name, _)| !name.starts_with("RUSTLE_")));
                seen.lock()
                    .unwrap()
                    .push(command.args.last().cloned().unwrap());
                if command.args.last().map(String::as_str) == Some("gate.example.com") {
                    Effective {
                        hostname: Some("203.0.113.9".to_string()),
                        ..Effective::default()
                    }
                } else {
                    Effective::default()
                }
            },
        )
        .unwrap();
        assert_eq!(*seen.lock().unwrap(), ["gate.example.com", "10.0.0.5"]);
        assert_eq!(plan.program, PathBuf::from("/usr/bin/ssh"));
        assert_eq!(plan.args.iter().filter(|arg| *arg == "-F").count(), 1);
        assert_eq!(plan.args.last().map(String::as_str), Some("10.0.0.5"));
        let value = |name: &str| {
            plan.env
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(value("SSH_AUTH_SOCK"), Some("/tmp/agent"));
        assert_eq!(value("RUSTLE_SSH_CONFIG"), None);
        assert_eq!(value("TERM_SESSION_ID"), None);
        assert_eq!(value("TERM"), Some("xterm-256color"));
        assert_eq!(value("LANG"), Some("es_ES.UTF-8"));
        assert_eq!(value("PWD"), Some("/Users/someone"));
        assert_eq!(value("SHELL"), Some("/bin/sh"));
        assert_eq!(plan.cwd, PathBuf::from("/Users/someone"));
        assert_eq!(plan.title, "Web · someone@10.0.0.5");
        assert_eq!(plan.expected.len(), 2);
        let (hop, target) = (&plan.expected[0], &plan.expected[1]);
        assert_eq!(
            (hop.user.as_str(), hop.hostname.as_str()),
            ("ops", "203.0.113.9")
        );
        assert_eq!(hop.wanted, Wanted::Password);
        assert!(!hop.stored && hop.suspect);
        assert_eq!(
            target.wanted,
            Wanted::Passphrase("/Users/someone/.ssh/id_web".to_string())
        );
        assert!(target.stored && !target.suspect);
        assert_eq!(
            plan.labels,
            [
                (gate.uid, "Rustle — Gate".to_string()),
                (web.uid, "Rustle — Web".to_string())
            ]
        );
    }

    #[test]
    fn windows_dials_the_ssh_it_found_without_an_agent_that_ssh_cannot_reach() {
        let ssh = r"C:\Windows\System32\OpenSSH\ssh.exe";
        let web = host(1, "Web", "10.0.0.5");
        let all = vec![web.clone()];
        let empty = HashSet::new();
        let login = login();
        let plan = plan(
            &Inputs {
                platform: Platform::Windows,
                ssh,
                host: &web,
                all: &all,
                home: r"C:\Users\Ana López",
                config_file: None,
                local_user: "ana lópez",
                stored: &empty,
                suspects: &empty,
                login: &login,
            },
            |command, env| {
                assert_eq!(command.program, ssh);
                assert!(env.iter().all(|(name, _)| name != "SSH_AUTH_SOCK"));
                Effective::default()
            },
        )
        .unwrap();
        assert_eq!(plan.program, PathBuf::from(ssh));
        assert!(plan.env.iter().all(|(name, _)| name != "SSH_AUTH_SOCK"));
        assert_eq!(plan.title, "Web · ana lópez@10.0.0.5");
    }

    #[test]
    fn a_broken_chain_plans_nothing() {
        let mut web = host(2, "Web", "10.0.0.5");
        web.jump = Some(HostUid::from_bytes([9; 16]));
        let all = vec![web.clone()];
        let empty = HashSet::new();
        let login = login();
        let result = plan(
            &Inputs {
                platform: Platform::MacOs,
                ssh: "/usr/bin/ssh",
                host: &web,
                all: &all,
                home: "/Users/someone",
                config_file: None,
                local_user: "someone",
                stored: &empty,
                suspects: &empty,
                login: &login,
            },
            |_, _| panic!("ssh -G must not run"),
        );
        assert_eq!(result.unwrap_err(), Problem::JumpUnknown);
    }
}
