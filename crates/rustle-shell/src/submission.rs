use crate::ShellKind;
use crate::powershell_launch;

pub const BASH_KEYS_LIMIT: usize = 4096;

const ZSH_SUBMIT: &[u8] = b"\x1b[5999~";
const PASTE_END: &[u8] = b"\x1b[201~";
const BASH_SYNC: &[u8] = b"\x18\x1d";
const BASH_KILL_LINE: &[u8] = b"\x1b[5998~";
const BASH_QUOTED_INSERT: &[u8] = b"\x1b[5997~";
const GIT_BASH_SYNC: &[u8] = b"\x1b[5996~";

pub const GIT_BASH_RUN: &[u8] = b"\x1b[5996~\x1b[5998~__rustle_run\r";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivery {
    Keys(Vec<u8>),
    File(String),
}

/// Drops the bytes a shell must never receive as typed input: control characters other than tab and newline.
///
/// # Arguments
/// * `text` - The editor text.
///
/// # Returns
/// The text without ESC, NUL, DEL, carriage returns and other control characters.
pub fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|character| matches!(character, '\t' | '\n') || !character.is_ascii_control())
        .collect()
}

/// Encodes a submission as the keys that make the shell's line editor run it.
///
/// # Arguments
/// * `text` - The editor text.
/// * `kind` - The shell family.
///
/// # Returns
/// The keys, or for PowerShell and long bash input the text to hand over through a file and `run_file`.
pub fn deliver(text: &str, kind: ShellKind) -> Delivery {
    let text = sanitize(text);
    match kind {
        ShellKind::Zsh => Delivery::Keys([ZSH_SUBMIT, text.as_bytes(), PASTE_END].concat()),
        ShellKind::Bash => {
            let body = bash_body(&text);
            if body.len() > BASH_KEYS_LIMIT {
                Delivery::File(text)
            } else {
                Delivery::Keys(bash_keys(&body))
            }
        }
        ShellKind::PowerShell => Delivery::File(text),
        ShellKind::Cmd | ShellKind::Other => Delivery::Keys(format!("{text}\r").into_bytes()),
    }
}

/// Encodes a submission for Git Bash, whose console host takes no control characters on some keyboard layouts.
///
/// # Arguments
/// * `text` - The editor text.
///
/// # Returns
/// The keys, or the text to save in the file that `GIT_BASH_RUN` runs when it is long or has a tab or a line break.
pub fn deliver_to_git_bash(text: &str) -> Delivery {
    let text = sanitize(text);
    let body = bash_body(&text);
    if body.len() > BASH_KEYS_LIMIT || body.contains(['\t', '\n']) {
        return Delivery::File(text);
    }
    Delivery::Keys([GIT_BASH_SYNC, BASH_KILL_LINE, body.as_bytes(), b"\r"].concat())
}

/// Encodes the keys that make a shell run a submission saved to a file, which it deletes.
///
/// # Arguments
/// * `path` - The file holding the text.
/// * `kind` - The shell family.
///
/// # Returns
/// For bash the keys for `__rustle_run '<path>'`; for PowerShell the one key of its integration, which knows the file.
pub fn run_file(path: &str, kind: ShellKind) -> Vec<u8> {
    if kind == ShellKind::PowerShell {
        return powershell_launch::SUBMIT.to_vec();
    }
    let quoted = path.replace('\'', "'\\''");
    bash_keys(&format!("__rustle_run '{quoted}'"))
}

/// Shapes text so bash runs it as one command: multi-line text becomes a `{ … }` group.
///
/// # Arguments
/// * `text` - The sanitized text.
///
/// # Returns
/// The text to type; empty when it holds nothing but blank lines and comments.
fn bash_body(text: &str) -> String {
    if !text.contains('\n') {
        return text.to_string();
    }
    let only_comments = text.lines().all(|line| {
        let line = line.trim();
        line.is_empty() || line.starts_with('#')
    });
    if only_comments {
        return String::new();
    }
    format!("{{ {text}\n}}")
}

/// Types text into readline: reloads aliases, clears the line, inserts control bytes literally, then accepts.
///
/// # Arguments
/// * `body` - The text to type.
///
/// # Returns
/// The keys.
fn bash_keys(body: &str) -> Vec<u8> {
    let mut keys = [BASH_SYNC, BASH_KILL_LINE].concat();
    for byte in body.bytes() {
        if byte.is_ascii_control() {
            keys.extend_from_slice(BASH_QUOTED_INSERT);
        }
        keys.push(byte);
    }
    keys.push(b'\n');
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(delivery: Delivery) -> String {
        match delivery {
            Delivery::Keys(keys) => String::from_utf8(keys).unwrap_or_default(),
            Delivery::File(text) => format!("FILE:{text}"),
        }
    }

    #[test]
    fn sanitizing_keeps_tabs_newlines_and_unicode() {
        assert_eq!(
            sanitize("a\tb\nc\r\x1b[201~\0\x7f\x03ñ😀"),
            "a\tb\nc[201~ñ😀"
        );
    }

    #[test]
    fn git_bash_gets_short_lines_as_keys_and_the_others_in_a_file() {
        assert_eq!(
            keys(deliver_to_git_bash("echo ñ\x03")),
            "\x1b[5996~\x1b[5998~echo ñ\r"
        );
        assert_eq!(
            keys(deliver_to_git_bash("# a\n\n  # b")),
            "\x1b[5996~\x1b[5998~\r"
        );
        for text in ["echo\ta", "echo 1\necho 2"] {
            assert_eq!(keys(deliver_to_git_bash(text)), format!("FILE:{text}"));
        }
        let full = "x".repeat(BASH_KEYS_LIMIT);
        assert!(matches!(deliver_to_git_bash(&full), Delivery::Keys(_)));
        let long = format!("{full}x");
        assert_eq!(deliver_to_git_bash(&long), Delivery::File(long));
    }

    #[test]
    fn zsh_wraps_text_in_the_private_key_and_paste_end() {
        assert_eq!(
            keys(deliver("echo \x1b[201~x\ny", ShellKind::Zsh)),
            "\x1b[5999~echo [201~x\ny\x1b[201~"
        );
        assert_eq!(keys(deliver("", ShellKind::Zsh)), "\x1b[5999~\x1b[201~");
    }

    #[test]
    fn bash_quotes_control_bytes_and_groups_lines() {
        assert_eq!(
            keys(deliver("echo\ta", ShellKind::Bash)),
            "\x18\x1d\x1b[5998~echo\x1b[5997~\ta\n"
        );
        assert_eq!(
            keys(deliver("echo 1\necho 2", ShellKind::Bash)),
            "\x18\x1d\x1b[5998~{ echo 1\x1b[5997~\necho 2\x1b[5997~\n}\n"
        );
        assert_eq!(
            keys(deliver("# a\n\n  # b", ShellKind::Bash)),
            "\x18\x1d\x1b[5998~\n"
        );
    }

    #[test]
    fn long_bash_text_goes_through_a_file() {
        let text = format!("echo {}", "x".repeat(BASH_KEYS_LIMIT));
        assert_eq!(
            keys(deliver(&text, ShellKind::Bash)),
            format!("FILE:{text}")
        );
        assert_eq!(
            String::from_utf8(run_file("/tmp/it's", ShellKind::Bash)).unwrap_or_default(),
            "\x18\x1d\x1b[5998~__rustle_run '/tmp/it'\\''s'\n"
        );
    }
}
