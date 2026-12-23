use crate::language::{Language, analyze};
use crate::syntax::Dialect;
use crate::{ShellKind, program_name};

const REMOTE_PROGRAMS: &[&str] = &[
    "ssh", "sftp", "scp", "mosh", "telnet", "rlogin", "plink", "psftp", "pscp", "winrs",
];
const PREFIXES: &[&str] = &[
    "sudo",
    "doas",
    "env",
    "command",
    "builtin",
    "exec",
    "nohup",
    "nice",
    "time",
    "noglob",
    "nocorrect",
    "winpty",
];
const LAUNCHERS: &[&str] = &[
    "cmd",
    "start",
    "start-process",
    "saps",
    "powershell",
    "pwsh",
    "bash",
    "wsl",
    "sudo",
];
const SESSION_CMDLETS: &[&str] = &[
    "enter-pssession",
    "etsn",
    "new-pssession",
    "nsn",
    "connect-pssession",
    "cnsn",
    "receive-pssession",
    "rcsn",
];
const INVOKE_CMDLETS: &[&str] = &["invoke-command", "icm"];
const REMOTE_PARAMETERS: &[&str] = &[
    "-computername",
    "-cn",
    "-session",
    "-hostname",
    "-vmname",
    "-vmid",
    "-containerid",
    "-connectionuri",
    "-sshconnection",
];
const ALIAS_DEPTH: usize = 4;
const POSIX: [Language; 2] = [
    Language::Posix(Dialect {
        zsh: true,
        comments: true,
    }),
    Language::Posix(Dialect {
        zsh: false,
        comments: true,
    }),
];

/// Tells whether a zsh or bash command line starts a remote session whose output must not be stored.
///
/// # Arguments
/// * `text` - The command line.
/// * `alias` - Returns what a Rustle alias stands for, or `None` for other names.
///
/// # Returns
/// True when any command word, after prefixes, assignments and aliases, is ssh, sftp, scp or a program like them.
pub fn runs_remote(text: &str, alias: &dyn Fn(&str) -> Option<String>) -> bool {
    runs_remote_in(ShellKind::Other, text, alias)
}

/// Tells whether a command line starts a remote session whose output must not be stored.
///
/// # Arguments
/// * `kind` - The shell that runs it.
/// * `text` - The command line.
/// * `alias` - Returns what a Rustle alias stands for, or `None` for other names.
///
/// # Returns
/// True for ssh and programs like it, also inside another shell's arguments on Windows, and for PowerShell remoting.
pub fn runs_remote_in(kind: ShellKind, text: &str, alias: &dyn Fn(&str) -> Option<String>) -> bool {
    remote_within(kind, text, alias, ALIAS_DEPTH)
}

/// Checks a command line, following aliases up to a depth.
///
/// # Arguments
/// * `kind` - The shell that runs it.
/// * `text` - The command line.
/// * `alias` - Returns what a Rustle alias stands for.
/// * `depth` - How many more aliases may be followed.
///
/// # Returns
/// True when a command word is a remote program.
fn remote_within(
    kind: ShellKind,
    text: &str,
    alias: &dyn Fn(&str) -> Option<String>,
    depth: usize,
) -> bool {
    let named = |name: &str| remote_name(kind, name, alias, depth);
    let windows = match kind {
        ShellKind::PowerShell => Language::PowerShell,
        ShellKind::Cmd => Language::Cmd,
        ShellKind::Zsh | ShellKind::Bash | ShellKind::Other => {
            return POSIX.iter().any(|language| {
                analyze(text, *language).commands.iter().any(|command| {
                    command.name.as_deref().is_some_and(|name| {
                        named(name)
                            || (is_prefix(name)
                                && after_prefixes(&text[command.range.end..]).is_some_and(named))
                    })
                })
            }) || after_prefixes(text).is_some_and(named);
        }
    };
    analyze(text, windows).commands.iter().any(|command| {
        let rest = &text[command.range.end..];
        command.name.as_deref().is_some_and(|name| {
            named(name) || remoting(name, rest) || (launches(name) && mentions_remote(rest))
        })
    })
}

/// Tells whether a command name is a remote program or an alias to one.
///
/// # Arguments
/// * `kind` - The shell that runs it.
/// * `name` - The command word, possibly a path.
/// * `alias` - Returns what a Rustle alias stands for.
/// * `depth` - How many more aliases may be followed.
///
/// # Returns
/// True for a remote program.
fn remote_name(
    kind: ShellKind,
    name: &str,
    alias: &dyn Fn(&str) -> Option<String>,
    depth: usize,
) -> bool {
    REMOTE_PROGRAMS.contains(&program_name(name).as_str())
        || (depth > 0
            && alias(name).is_some_and(|value| remote_within(kind, &value, alias, depth - 1)))
}

/// Tells whether a program runs the command line in its own arguments.
///
/// # Arguments
/// * `name` - The command word, possibly a path.
///
/// # Returns
/// True for other shells and for the programs that start one.
fn launches(name: &str) -> bool {
    LAUNCHERS.contains(&program_name(name).as_str())
}

/// Tells whether a remote program is named anywhere in the arguments of another shell.
///
/// # Arguments
/// * `rest` - The text after the command word.
///
/// # Returns
/// True for a word that is a remote program, whatever quotes surround it.
fn mentions_remote(rest: &str) -> bool {
    rest.split(|c: char| c.is_whitespace() || "\"'`(){}[];|&,".contains(c))
        .any(|word| REMOTE_PROGRAMS.contains(&program_name(word).as_str()))
}

/// Tells whether a cmdlet works on another computer.
///
/// # Arguments
/// * `name` - The command word.
/// * `rest` - The text after it.
///
/// # Returns
/// True for the session cmdlets, and for `Invoke-Command` unless it only names a script block.
fn remoting(name: &str, rest: &str) -> bool {
    let name = program_name(name);
    if SESSION_CMDLETS.contains(&name.as_str()) {
        return true;
    }
    if !INVOKE_CMDLETS.contains(&name.as_str()) {
        return false;
    }
    let parameter = rest.split_whitespace().any(|word| {
        let word = word.split(':').next().unwrap_or(word).to_ascii_lowercase();
        word.len() > 2
            && REMOTE_PARAMETERS
                .iter()
                .any(|known| known.starts_with(word.as_str()))
    });
    parameter || !rest.trim_start().starts_with(['{', '-'])
}

/// Tells whether a word only prefixes the real command.
///
/// # Arguments
/// * `word` - The word.
///
/// # Returns
/// True for a known prefix or a variable assignment.
fn is_prefix(word: &str) -> bool {
    PREFIXES.contains(&word) || assignment(word)
}

/// Tells whether a word assigns a variable.
///
/// # Arguments
/// * `word` - The word.
///
/// # Returns
/// True for `NAME=value`.
fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !name.starts_with(|c: char| c.is_ascii_digit())
    })
}

/// Finds the first word that is not a prefix, an option or an assignment.
///
/// # Arguments
/// * `rest` - The text after a command word.
///
/// # Returns
/// The word, or `None` when the line ends first.
fn after_prefixes(rest: &str) -> Option<&str> {
    rest.split_whitespace()
        .find(|word| !word.starts_with('-') && !is_prefix(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn remote_programs_are_found_after_prefixes_and_assignments() {
        for line in [
            "ssh prod",
            "/usr/bin/ssh -p 2222 prod",
            "sftp prod",
            "scp a prod:/tmp",
            "mosh prod",
            "telnet 10.0.0.1",
            "rlogin prod",
            "sudo ssh prod",
            "sudo -E ssh prod",
            "env TERM=xterm ssh prod",
            "TERM=xterm ssh prod",
            "command ssh prod",
            "exec ssh prod",
            "nohup ssh prod &",
            "time ssh prod",
            "cd /tmp && ssh prod",
            "ssh prod | tee log",
            "echo hi; ssh prod",
        ] {
            assert!(runs_remote(line, &none), "{line}");
        }
    }

    #[test]
    fn look_alikes_and_mentions_are_kept() {
        for line in [
            "sshfs prod:/ /mnt",
            "git push",
            "echo ssh prod",
            "grep ssh ~/.ssh/config",
            "ls ~/.ssh",
            "man ssh-keygen",
            "ssh-keygen -t ed25519",
            "ssh-add -l",
            "cat scp.txt",
            "",
        ] {
            assert!(!runs_remote(line, &none), "{line}");
        }
    }

    #[test]
    fn windows_programs_count_in_every_shell() {
        for line in [
            "ssh.exe prod",
            "SSH prod",
            "plink -ssh prod",
            "pscp.exe a prod:/tmp",
            "winrs -r:prod hostname",
            "cd sub && ssh prod",
            "echo hi | ssh prod",
        ] {
            for kind in [ShellKind::Bash, ShellKind::PowerShell, ShellKind::Cmd] {
                assert!(runs_remote_in(kind, line, &none), "{kind:?}: {line}");
            }
        }
        assert!(runs_remote("winpty ssh prod", &none));
        assert!(runs_remote(
            "'C:\\Windows\\System32\\OpenSSH\\ssh.exe' prod",
            &none
        ));
    }

    #[test]
    fn powershell_sessions_and_nested_shells_count() {
        for line in [
            r"C:\Windows\System32\OpenSSH\ssh.exe prod",
            r"& 'C:\Program Files\PuTTY\plink.exe' prod",
            "$log = ssh prod 'cat log'",
            "if ($x) { ssh prod }",
            "Enter-PSSession prod",
            "etsn prod",
            r"Microsoft.PowerShell.Core\Enter-PSSession -ComputerName prod",
            "$s = New-PSSession -HostName prod",
            "Invoke-Command -ComputerName prod -ScriptBlock { hostname }",
            "Invoke-Command -ScriptBlock { hostname } -Comp prod",
            "icm -Session:$s { hostname }",
            "icm prod { hostname }",
            "cmd /c ssh prod",
            "Start-Process ssh prod",
            "pwsh -Command \"ssh prod\"",
            "bash -c 'ssh prod'",
            "wsl ssh prod",
            "\"$(ssh prod hostname)\"",
        ] {
            assert!(runs_remote_in(ShellKind::PowerShell, line, &none), "{line}");
        }
        for line in [
            "Invoke-Command { hostname }",
            "Invoke-Command -ScriptBlock { hostname }",
            "icm -NoNewScope { hostname }",
            "Get-Content ~/.ssh/config",
            "echo ssh prod",
            "'ssh prod'",
            "# ssh prod",
            "Get-PSSession",
            "ssh-keygen -t ed25519",
            "cmd /c dir",
            "$ssh = 1",
        ] {
            assert!(
                !runs_remote_in(ShellKind::PowerShell, line, &none),
                "{line}"
            );
        }
    }

    #[test]
    fn cmd_command_lines_count() {
        for line in [
            r"C:\Windows\System32\OpenSSH\ssh prod",
            r#""C:\Program Files\PuTTY\plink.exe" prod"#,
            "@ssh prod",
            "s^sh prod",
            "if exist key ssh prod",
            "for %h in (a b) do ssh %h",
            "for /f %i in ('ssh prod hostname') do echo %i",
            "(ssh prod)",
            "call ssh prod",
            "start \"\" ssh prod",
            "cmd /c \"cd sub & ssh prod\"",
            "powershell -Command ssh prod",
        ] {
            assert!(runs_remote_in(ShellKind::Cmd, line, &none), "{line}");
        }
        for line in [
            "echo ssh prod",
            "rem ssh prod",
            "type %USERPROFILE%\\.ssh\\config",
            "dir \"a & ssh prod\"",
            "sshfs prod:/ x:",
            "set A=ssh",
        ] {
            assert!(!runs_remote_in(ShellKind::Cmd, line, &none), "{line}");
        }
        let aliases = |name: &str| (name == "prod").then(|| "ssh deploy@prod".to_string());
        assert!(runs_remote_in(ShellKind::Cmd, "prod & dir", &aliases));
        assert!(runs_remote_in(ShellKind::PowerShell, "prod; ls", &aliases));
    }

    #[test]
    fn rustle_aliases_to_remote_programs_count() {
        let aliases = |name: &str| match name {
            "prod" => Some("ssh deploy@prod".to_string()),
            "hop" => Some("prod -t".to_string()),
            "loop" => Some("loop".to_string()),
            "ll" => Some("ls -la".to_string()),
            _ => None,
        };
        assert!(runs_remote("prod", &aliases));
        assert!(runs_remote("hop", &aliases));
        assert!(runs_remote("sudo prod", &aliases));
        assert!(!runs_remote("ll", &aliases));
        assert!(!runs_remote("loop", &aliases));
    }
}
