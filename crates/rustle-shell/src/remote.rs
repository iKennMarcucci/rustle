use std::cell::Cell;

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
    "sh",
    "wsl",
    "sudo",
    "winpty",
    "invoke-expression",
    "iex",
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
const LOCAL_PARAMETERS: &[&str] = &[
    "-scriptblock",
    "-argumentlist",
    "-args",
    "-inputobject",
    "-strictmode",
    "-erroraction",
    "-ea",
    "-errorvariable",
    "-ev",
    "-outvariable",
    "-ov",
    "-warningaction",
    "-wa",
];
const LOCAL_SWITCHES: &[&str] = &["-nonewscope", "-verbose", "-debug"];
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
/// True for ssh and programs like it, in PowerShell and cmd for PowerShell remoting, and in both and bash for either inside another shell's arguments.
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
    let languages = match kind {
        ShellKind::PowerShell => &[Language::PowerShell][..],
        ShellKind::Cmd => &[Language::Cmd],
        ShellKind::Zsh | ShellKind::Bash | ShellKind::Other => &POSIX,
    };
    let posix = languages == POSIX;
    let searched = Cell::new(0);
    let starts_remote = |name: &str, rest: &str| {
        let longest = searched.get().max(rest.len());
        launches(name) && searched.replace(longest) < rest.len() && mentions_remote(rest)
    };
    let runs = |name: &str, rest: &str| {
        remote_name(kind, name, alias, depth)
            || match kind {
                ShellKind::Zsh | ShellKind::Other => false,
                ShellKind::Bash => !is_prefix(name) && starts_remote(name, rest),
                ShellKind::PowerShell | ShellKind::Cmd => {
                    remoting(name, rest) || starts_remote(name, rest)
                }
            }
    };
    let prefixed = |rest: &str| after_prefixes(rest).is_some_and(|(name, rest)| runs(name, rest));
    languages.iter().any(|language| {
        analyze(text, *language).commands.iter().any(|command| {
            let rest = &text[command.range.end..];
            command.name.as_deref().is_some_and(|name| {
                runs(name, rest) || (posix && is_prefix(name) && prefixed(rest))
            })
        })
    }) || (posix && prefixed(text))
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

/// Tells whether the arguments of another shell name a remote program or a cmdlet that works on another computer.
///
/// # Arguments
/// * `rest` - The text after the command word.
///
/// # Returns
/// True for such a word anywhere, whatever quotes surround it.
fn mentions_remote(rest: &str) -> bool {
    let apart = |c: char| c.is_whitespace() || "\"'`(){}[];|&,".contains(c);
    let rest = rest.trim_end_matches(|c: char| c.is_whitespace() || c == '"' || c == '\'');
    let mut end = 0;
    rest.split_inclusive(apart).any(|piece| {
        let word = piece.trim_end_matches(apart);
        let after = &rest[end + word.len()..];
        end += piece.len();
        REMOTE_PROGRAMS.contains(&program_name(word).as_str()) || remoting(word, after)
    })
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
    SESSION_CMDLETS.contains(&name.as_str())
        || (INVOKE_CMDLETS.contains(&name.as_str()) && !invokes_here(rest))
}

/// Tells whether `Invoke-Command` runs on this computer.
///
/// # Arguments
/// * `rest` - The text after it.
///
/// # Returns
/// True when a script block and parameters that name no computer are all it gets.
fn invokes_here(rest: &str) -> bool {
    let mut value = false;
    arguments(rest).into_iter().all(|word| {
        let given = std::mem::replace(&mut value, word.ends_with(','));
        if (given && !word.starts_with('-')) || is_block(word) {
            return true;
        }
        let (name, attached) = word.split_once(':').unwrap_or((word, ""));
        let name = name.to_ascii_lowercase();
        let among = |known: &[&str]| {
            name.len() > 1 && known.iter().any(|known| known.starts_with(name.as_str()))
        };
        value = attached.is_empty() && among(LOCAL_PARAMETERS);
        among(LOCAL_PARAMETERS) || among(LOCAL_SWITCHES)
    })
}

/// Tells whether an argument is a script block.
///
/// # Arguments
/// * `word` - The argument.
///
/// # Returns
/// True for `{ … }` with nothing attached.
fn is_block(word: &str) -> bool {
    word.starts_with('{') && word.ends_with('}')
}

/// Splits the arguments of a PowerShell command, keeping quoted and bracketed text in one piece.
///
/// # Arguments
/// * `rest` - The text after the command word.
///
/// # Returns
/// The arguments up to the end of the command.
fn arguments(rest: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut start = None;
    let mut quote = None;
    let mut depth = 0usize;
    let mut escaped = false;
    let mut characters = rest.char_indices().peekable();
    while let Some((at, character)) = characters.next() {
        let protected = std::mem::take(&mut escaped);
        let bare = quote.is_none() && !protected;
        let ends = "\n;|&)}".contains(character);
        let joins = character == '`' && characters.peek().is_some_and(|(_, next)| *next == '\n');
        if bare && depth == 0 && (ends || joins || character.is_whitespace()) {
            found.extend(start.take().map(|from| &rest[from..at]));
            if ends {
                return found;
            }
            characters.next_if(|_| joins);
            continue;
        }
        start.get_or_insert(at);
        match character {
            '`' if quote != Some('\'') => escaped = !protected,
            '"' | '\'' if bare => quote = Some(character),
            '{' | '(' | '[' if bare => depth += 1,
            '}' | ')' | ']' if bare => depth = depth.saturating_sub(1),
            _ if quote == Some(character) && !protected => quote = None,
            _ => {}
        }
    }
    found.extend(start.map(|from| &rest[from..]));
    found
}

/// Tells whether a word only prefixes the real command.
///
/// # Arguments
/// * `word` - The word.
///
/// # Returns
/// True for a known prefix or a variable assignment.
fn is_prefix(word: &str) -> bool {
    PREFIXES.contains(&program_name(word).as_str()) || assignment(word)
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
/// The word and the text after it, or `None` when the line ends first.
fn after_prefixes(rest: &str) -> Option<(&str, &str)> {
    let mut rest = rest.trim_start();
    while !rest.is_empty() {
        let quoted = ['"', '\'']
            .iter()
            .find_map(|quote| rest.strip_prefix(*quote)?.split_once(*quote));
        let (word, after) = quoted
            .unwrap_or_else(|| rest.split_at(rest.find(char::is_whitespace).unwrap_or(rest.len())));
        if !word.starts_with('-') && !is_prefix(word) {
            return Some((word, after));
        }
        rest = after.trim_start();
    }
    None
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
            "winpty ssh prod",
            "iex 'ssh prod'",
            "Invoke-Command -Credential $c prod { hostname }",
            "Invoke-Command -ScriptBlock { hostname } prod",
            "Invoke-Command -ScriptBlock { echo '{' } prod",
            "icm -ArgumentList 1, 2 { hostname } prod",
            "icm @target { hostname }",
            "icm `\n -Cn prod `\n { hostname }",
            "icm -FilePath run.ps1 prod",
            "ls | % { icm $_ { hostname } }",
            "pwsh -c \"Invoke-Command -ComputerName prod { gc secret }\"",
            "pwsh { Enter-PSSession prod }",
        ] {
            assert!(runs_remote_in(ShellKind::PowerShell, line, &none), "{line}");
        }
        for line in [
            "Invoke-Command { hostname }",
            "Invoke-Command -ScriptBlock { hostname }",
            "icm -NoNewScope { hostname }",
            "icm -Script:{ ls } -Verbose",
            "icm -ScriptBlock $work -ArgumentList 'a b', (Get-Date -Format o), 3",
            "icm -ErrorAction Stop `\n { if ($x) { echo \"}\" } }; echo prod",
            "1, 2 | icm { $input } | sort",
            "(icm { hostname })",
            "pwsh -c \"Invoke-Command { hostname }\"",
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
            "powershell Enter-PSSession prod",
            "powershell -NoExit -Command \"Enter-PSSession -ComputerName prod\"",
            "powershell -c \"icm{ hostname } prod\"",
            "winpty ssh prod",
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
            "powershell -Command \"icm { hostname }\"",
        ] {
            assert!(!runs_remote_in(ShellKind::Cmd, line, &none), "{line}");
        }
        let aliases = |name: &str| (name == "prod").then(|| "ssh deploy@prod".to_string());
        assert!(runs_remote_in(ShellKind::Cmd, "prod & dir", &aliases));
        assert!(runs_remote_in(ShellKind::PowerShell, "prod; ls", &aliases));
    }

    #[test]
    fn git_bash_looks_into_the_shells_it_starts() {
        for line in [
            "cmd //c ssh prod",
            "/c/Windows/System32/cmd.exe //c 'cd sub & ssh prod'",
            "powershell -c 'ssh prod'",
            "winpty powershell -NoExit -Command 'Enter-PSSession prod'",
            "time cmd //c ssh prod",
            "TERM=xterm winpty pwsh -c 'icm prod { hostname }'",
            "ls && wsl ssh prod",
            "bash -lc \"ssh prod\"",
            "start ssh prod",
            "winpty 'C:\\Program Files\\PuTTY\\plink.exe' prod",
            "winpty.exe \"powershell\" -c 'ssh prod'",
        ] {
            assert!(runs_remote_in(ShellKind::Bash, line, &none), "{line}");
        }
        for line in [
            "sudo grep ssh /etc/services",
            "winpty python",
            "cmd //c dir",
            "powershell -c 'icm { hostname }'",
            "echo cmd //c ssh prod",
        ] {
            assert!(!runs_remote_in(ShellKind::Bash, line, &none), "{line}");
        }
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
