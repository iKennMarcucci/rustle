use crate::syntax::{Dialect, analyze};

const REMOTE_PROGRAMS: &[&str] = &["ssh", "sftp", "scp", "mosh", "telnet", "rlogin"];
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
];
const ALIAS_DEPTH: usize = 4;
const DIALECTS: [Dialect; 2] = [
    Dialect {
        zsh: true,
        comments: true,
    },
    Dialect {
        zsh: false,
        comments: true,
    },
];

/// Tells whether a command line starts a remote session whose output must not be stored.
///
/// # Arguments
/// * `text` - The command line.
/// * `alias` - Returns what a Rustle alias stands for, or `None` for other names.
///
/// # Returns
/// True when any command word, after prefixes, assignments and aliases, is ssh, sftp, scp, mosh, telnet or rlogin.
pub fn runs_remote(text: &str, alias: &dyn Fn(&str) -> Option<String>) -> bool {
    remote_within(text, alias, ALIAS_DEPTH)
}

/// Checks a command line, following aliases up to a depth.
///
/// # Arguments
/// * `text` - The command line.
/// * `alias` - Returns what a Rustle alias stands for.
/// * `depth` - How many more aliases may be followed.
///
/// # Returns
/// True when a command word is a remote program.
fn remote_within(text: &str, alias: &dyn Fn(&str) -> Option<String>, depth: usize) -> bool {
    DIALECTS.iter().any(|dialect| {
        analyze(text, *dialect).commands.iter().any(|command| {
            let Some(name) = command.name.as_deref() else {
                return false;
            };
            remote_name(name, alias, depth)
                || (is_prefix(name)
                    && after_prefixes(&text[command.range.end..])
                        .is_some_and(|next| remote_name(next, alias, depth)))
        })
    }) || after_prefixes(text).is_some_and(|first| remote_name(first, alias, depth))
}

/// Tells whether a command name is a remote program or an alias to one.
///
/// # Arguments
/// * `name` - The command word, possibly a path.
/// * `alias` - Returns what a Rustle alias stands for.
/// * `depth` - How many more aliases may be followed.
///
/// # Returns
/// True for a remote program.
fn remote_name(name: &str, alias: &dyn Fn(&str) -> Option<String>, depth: usize) -> bool {
    let program = name.rsplit('/').next().unwrap_or(name);
    REMOTE_PROGRAMS.contains(&program)
        || (depth > 0 && alias(name).is_some_and(|value| remote_within(&value, alias, depth - 1)))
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
