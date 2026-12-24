use rustle_core::shell::{CMD_EXIT_CODE_LINE, MARKER_CODE, NONCE_BYTES};

use crate::language::{Language, analyze};
use crate::submission::sanitize;

pub const CMD_LINE_LIMIT: usize = 8191;
pub const CLINK_VARIABLE: &str = "CLINK_NOAUTORUN";

const EMPTY_LINE: &str =
    "\x1b[27;1;27;1;0;1_\x1b[27;1;27;0;0;1_\x1b[8;14;8;1;0;1_\x1b[8;14;8;0;0;1_";
const STAY: &str = "/k";
const RUN: &str = "/c";
const LIST_MACROS: &str = "chcp 65001>nul&doskey /macros";
const READY: &str = "%RUSTLE_R%";
const START: &str = "%RUSTLE_C%";
const START_VARIABLE: &str = "RUSTLE_C";
const CLEAR: &str = "\x1b[H\x1b[2J\x1b[3J";
const RESET: &str = "\x1b[?1049l\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l\x1b[?1l\x1b[?66l\x1b[?25h\x1b[m\x1b[r";
const CLEAR_COMMAND: &str = "cls";
const KEEPS_CODE: &[&str] = &[
    "assoc", "break", "cls", "echo", "endlocal", "ftype", "path", "pause", "popd", "rd", "rem",
    "rmdir", "set", "setlocal", "shift", "start", "title",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmdSubmission {
    pub text: String,
    pub keys: Vec<u8>,
    pub clears_blocks: bool,
    pub keeps_code: bool,
}

/// Builds the arguments that make cmd announce itself after the user's `AutoRun` and stay open.
///
/// # Arguments
/// * `own` - The shell's own arguments.
///
/// # Returns
/// The arguments.
pub(crate) fn arguments(own: &[String]) -> Vec<String> {
    own.iter()
        .cloned()
        .chain([STAY.to_string(), READY.to_string()])
        .collect()
}

/// Fills in the variables cmd's markers come from; cmd expands them before it reads a line.
///
/// # Arguments
/// * `nonce` - The session nonce.
///
/// # Returns
/// Names and values; the last one keeps an installed Clink out of this pane.
pub(crate) fn variables(nonce: &str) -> Vec<(String, String)> {
    let marker = format!("\x1b]{MARKER_CODE};{nonce};");
    let prompt = format!("{marker}p;$P\x07$P$G{marker}b;\x07");
    [
        (
            "RUSTLE_R",
            format!("echo on&prompt {prompt}&echo {marker}R;\x07{CLEAR}"),
        ),
        (
            START_VARIABLE,
            format!("echo {marker}C;\x07{RESET}{CLEAR}&"),
        ),
        ("RUSTLE_D", format!("{marker}d;")),
        ("RUSTLE_E", format!("\x07{RESET}{CLEAR}")),
        (CLINK_VARIABLE, "1".to_string()),
    ]
    .map(|(name, value)| (name.to_string(), value))
    .to_vec()
}

/// Splits text into the lines cmd reads one by one, each with the keys that run it.
///
/// # Arguments
/// * `text` - The editor text.
/// * `expand` - Replaces an alias or macro at the start of a command, which doskey cannot do behind Rustle's prefix.
///
/// # Returns
/// One submission per command, a `( … )` group being one; `None` when a line is longer than cmd accepts.
pub fn cmd_submissions(text: &str, expand: impl Fn(&str) -> String) -> Option<Vec<CmdSubmission>> {
    let text = sanitize(text).replace('\t', " ");
    let mut commands: Vec<String> = Vec::new();
    let mut open = false;
    for line in text.split('\n') {
        match commands.last_mut() {
            Some(command) if open => {
                command.push('\n');
                command.push_str(line);
            }
            _ if line.trim().is_empty() => continue,
            _ => commands.push(line.to_string()),
        }
        let command = commands.last().map(String::as_str).unwrap_or_default();
        open = !analyze(command, Language::Cmd).complete;
    }
    commands
        .into_iter()
        .map(|command| submission(command, &expand))
        .collect()
}

/// Builds the keys that run one command.
///
/// # Arguments
/// * `text` - The command, on several lines only when cmd asks for more after each.
/// * `expand` - Replaces an alias or macro at its start.
///
/// # Returns
/// The submission, or `None` when a line is too long.
fn submission(text: String, expand: impl Fn(&str) -> String) -> Option<CmdSubmission> {
    let run = expand(&text);
    let mut room = CMD_LINE_LIMIT - start_length();
    for line in run.split('\n') {
        if line.encode_utf16().count() > room {
            return None;
        }
        room = CMD_LINE_LIMIT;
    }
    let commands = analyze(&run, Language::Cmd).commands;
    let keeps_code = commands.iter().all(|command| {
        command
            .name
            .as_ref()
            .is_some_and(|name| KEEPS_CODE.contains(&name.to_ascii_lowercase().as_str()))
    });
    Some(CmdSubmission {
        keys: typed(&format!("{START}{run}")),
        clears_blocks: run.trim().eq_ignore_ascii_case(CLEAR_COMMAND),
        keeps_code,
        text,
    })
}

/// Counts the characters the start marker takes from a line once cmd has expanded it.
///
/// # Returns
/// The length of the text behind `%RUSTLE_C%`.
fn start_length() -> usize {
    variables(&"0".repeat(2 * NONCE_BYTES))
        .iter()
        .find(|(name, _)| name == START_VARIABLE)
        .map_or(0, |(_, value)| value.len())
}

/// Builds the hidden line that asks cmd for the last exit code.
///
/// # Returns
/// The keys.
pub fn ask_exit_code() -> Vec<u8> {
    typed(CMD_EXIT_CODE_LINE)
}

/// Builds the keys that empty cmd's line and enter another, also when a killed program left keys turned into text.
///
/// # Arguments
/// * `line` - The new line.
///
/// # Returns
/// The keys: Escape empties the line, Backspace removes an Escape that was taken as text.
fn typed(line: &str) -> Vec<u8> {
    format!("{EMPTY_LINE}{}\r", line.replace('\n', "\r")).into_bytes()
}

/// Builds the arguments that make a hidden cmd list the macros the user's `AutoRun` defines, as UTF-8.
///
/// # Arguments
/// * `own` - The shell's own arguments.
///
/// # Returns
/// The arguments.
pub fn list_macros(own: &[String]) -> Vec<String> {
    own.iter()
        .cloned()
        .chain([RUN.to_string(), LIST_MACROS.to_string()])
        .collect()
}

/// Reads the macros that `doskey /macros` lists.
///
/// # Arguments
/// * `listing` - Its output, one `name=body` per line.
///
/// # Returns
/// Names and bodies.
pub fn parse_macros(listing: &str) -> Vec<(String, String)> {
    listing
        .lines()
        .filter_map(|line| line.trim_end().split_once('='))
        .filter(|(name, body)| !name.is_empty() && !body.is_empty())
        .map(|(name, body)| (name.to_string(), body.to_string()))
        .collect()
}

/// Replaces the first word of a cmd line by what an alias of that name stands for, the way doskey does.
///
/// # Arguments
/// * `line` - The line; one that starts with a blank is left alone.
/// * `macros` - Names, compared in any case, and bodies with `$1` to `$9`, `$*`, `$T`, `$G`, `$L` and `$B`.
///
/// # Returns
/// The line to run.
pub fn expand_first_word(line: &str, macros: &[(String, String)]) -> String {
    let (first, rest) = line.split_at(line.find([' ', '\n']).unwrap_or(line.len()));
    let found = macros
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(first));
    let Some((_, body)) = found else {
        return line.to_string();
    };
    let (arguments, more) = rest.split_at(rest.find('\n').unwrap_or(rest.len()));
    let arguments = arguments.trim_start_matches(' ');
    let mut places = arguments.split(' ').filter(|argument| !argument.is_empty());
    let places: [&str; 9] = std::array::from_fn(|_| places.next().unwrap_or_default());
    let mut text = String::new();
    let mut letters = body.chars();
    while let Some(letter) = letters.next() {
        if letter != '$' {
            text.push(letter);
            continue;
        }
        match letters.next() {
            Some('*') => text.push_str(arguments),
            Some('t' | 'T') => text.push('&'),
            Some('g' | 'G') => text.push('>'),
            Some('l' | 'L') => text.push('<'),
            Some('b' | 'B') => text.push('|'),
            Some(digit @ '1'..='9') => text.push_str(places[usize::from(digit as u8 - b'1')]),
            other => text.extend(std::iter::once('$').chain(other)),
        }
    }
    text + more
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONCE: &str = "0123456789abcdef0123456789abcdef";

    fn macros() -> Vec<(String, String)> {
        parse_macros(
            "ll=dir /b $*\r\nclear=cls\r\nmk=md $1$Tcd $1\r\ncost=echo $$5 $q $gout.txt\r\npair=echo $2-$1 $\r\n\r\n=x\r\nempty=\r\n",
        )
    }

    fn submitted(text: &str) -> Vec<(String, String)> {
        cmd_submissions(text, |line| expand_first_word(line, &macros()))
            .unwrap()
            .into_iter()
            .map(|submission| {
                let keys = String::from_utf8(submission.keys).unwrap();
                let keys = keys.strip_prefix(EMPTY_LINE).unwrap().to_string();
                (submission.text, keys)
            })
            .collect()
    }

    fn pair(text: &str, keys: &str) -> (String, String) {
        (text.to_string(), keys.to_string())
    }

    #[test]
    fn variables_hold_nothing_cmd_would_read_as_part_of_the_line() {
        for (name, value) in variables(NONCE) {
            let value = match name.as_str() {
                START_VARIABLE => value.strip_suffix('&').unwrap(),
                "RUSTLE_R" => {
                    assert_eq!(value.matches('&').count(), 2);
                    &value.replace('&', "")
                }
                _ => &value,
            };
            let special = ['&', '|', '<', '>', '^', '"', '%', '(', ')'];
            assert!(!value.contains(special), "{name}");
        }
    }

    #[test]
    fn cmd_stays_open_after_its_own_arguments() {
        let own = ["/d".to_string()];
        assert_eq!(arguments(&own), ["/d", "/k", "%RUSTLE_R%"]);
        assert_eq!(list_macros(&own), ["/d", "/c", LIST_MACROS]);
    }

    #[test]
    fn every_command_of_several_lines_is_its_own_submission() {
        assert_eq!(
            submitted("echo a\n\n  \nif 1==1 (\n\techo b\n\n)\r\ndir\n"),
            [
                pair("echo a", "%RUSTLE_C%echo a\r"),
                pair(
                    "if 1==1 (\n echo b\n\n)",
                    "%RUSTLE_C%if 1==1 (\r echo b\r\r)\r"
                ),
                pair("dir", "%RUSTLE_C%dir\r"),
            ]
        );
        assert_eq!(submitted(" \n"), []);
    }

    #[test]
    fn keys_hold_no_tab_and_no_escape_of_the_users() {
        assert_eq!(
            submitted("echo\ta\u{1b}[31m"),
            [pair("echo a[31m", "%RUSTLE_C%echo a[31m\r")]
        );
    }

    #[test]
    fn a_line_over_the_limit_is_refused_with_the_prefix_counted() {
        let room = CMD_LINE_LIMIT - start_length();
        assert!((7_900..8_100).contains(&room));
        let longest = format!("echo {}", "ñ".repeat(room - 5));
        assert!(cmd_submissions(&longest, str::to_string).is_some());
        assert!(cmd_submissions(&format!("{longest}x"), str::to_string).is_none());
        assert!(cmd_submissions(&format!("dir\n{longest}x"), str::to_string).is_none());
        let group = format!("(\necho {}\n)", "x".repeat(CMD_LINE_LIMIT - 5));
        assert!(cmd_submissions(&group, str::to_string).is_some());
        let macros = [("long".to_string(), longest + "$*")];
        assert!(cmd_submissions("long", |line| expand_first_word(line, &macros)).is_some());
        assert!(cmd_submissions("long x", |line| expand_first_word(line, &macros)).is_none());
    }

    #[test]
    fn a_line_cmd_refuses_is_sent_as_it_is() {
        for text in ["if", "| dir", "for %i in", "echo a & & echo b", ")"] {
            assert!(analyze(text, Language::Cmd).complete, "{text}");
            assert_eq!(submitted(text), [pair(text, &format!("{START}{text}\r"))]);
        }
    }

    #[test]
    fn effects_come_from_the_line_that_runs() {
        for (text, clears, keeps) in [
            ("cls", true, true),
            (" CLS ", true, true),
            ("clear", true, true),
            ("cls & dir", false, false),
            ("echo a & set B=c", false, true),
            ("dir", false, false),
            ("if 1==1 echo a", false, true),
            ("echo a && dir", false, false),
            ("ECHO a", false, true),
        ] {
            let submission = cmd_submissions(text, |line| expand_first_word(line, &macros()))
                .unwrap()
                .remove(0);
            assert_eq!(submission.clears_blocks, clears, "{text}");
            assert_eq!(submission.keeps_code, keeps, "{text}");
        }
    }

    #[test]
    fn the_first_word_expands_the_way_doskey_does() {
        for (line, wanted) in [
            ("ll", "dir /b "),
            ("LL  a  b", "dir /b a  b"),
            ("pair  a   b c", "echo b-a $"),
            (" ll a", " ll a"),
            ("lla", "lla"),
            ("echo ll", "echo ll"),
            ("mk one two", "md one&cd one"),
            ("mk", "md &cd "),
            ("cost", "echo $$5 $q >out.txt"),
            ("ll a\nll b", "dir /b a\nll b"),
            ("empty", "empty"),
            ("", ""),
        ] {
            assert_eq!(expand_first_word(line, &macros()), wanted, "{line}");
        }
    }

    #[test]
    fn a_block_keeps_the_text_the_user_typed() {
        assert_eq!(submitted("mk a"), [pair("mk a", "%RUSTLE_C%md a&cd a\r")]);
    }

    #[test]
    fn the_hidden_line_empties_what_is_typed_first() {
        let keys = String::from_utf8(ask_exit_code()).unwrap();
        assert_eq!(keys, format!("{EMPTY_LINE}{CMD_EXIT_CODE_LINE}\r"));
    }
}
