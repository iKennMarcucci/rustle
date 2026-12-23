#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;

use rustle_editor::complete::{
    CommandEntry, Commands, Completion, FileEntry, Kind, Quote, Request, Sources, complete_in,
    quote,
};
use rustle_editor::specs::{Arg, Opt, Spec, Templates};
use rustle_shell::ShellKind;

struct Fake {
    commands: Commands,
}

impl Sources for Fake {
    fn commands(&self) -> &Commands {
        &self.commands
    }

    fn spec(&self, key: &str) -> Option<Arc<Spec>> {
        let sub = |name: &str, options: &[&str]| Spec {
            names: vec![name.to_string()],
            options: options
                .iter()
                .map(|name| Opt {
                    names: vec![name.to_string()],
                    ..Opt::default()
                })
                .collect(),
            args: vec![Arg {
                variadic: true,
                templates: Templates {
                    files: true,
                    folders: true,
                    ..Templates::default()
                },
                ..Arg::default()
            }],
            ..Spec::default()
        };
        (key == "git").then(|| {
            Arc::new(Spec {
                names: vec!["git".to_string()],
                subcommands: vec![
                    sub("status", &["--short"]),
                    sub("commit", &["--amend", "--all"]),
                ],
                ..Spec::default()
            })
        })
    }

    fn files(&self, folder: &Path) -> Vec<FileEntry> {
        let names: &[(&str, bool)] = match folder.to_str().unwrap().replace('\\', "/").as_str() {
            "/work" => &[
                ("my file.txt", false),
                ("it's.txt", false),
                ("a&b.txt", false),
                ("plain.txt", false),
                ("$cash.txt", false),
                ("Big Tools", true),
            ],
            "/work/Big Tools" => &[("run me.cmd", false)],
            _ => &[],
        };
        names
            .iter()
            .map(|(name, folder)| FileEntry {
                name: name.to_string(),
                folder: *folder,
            })
            .collect()
    }
}

fn run(kind: ShellKind, text: &str) -> Option<Completion> {
    let commands = ["git", "gitk", "Get-Item"].map(|name| CommandEntry {
        name: name.to_string(),
        kind: Kind::Command,
        detail: None,
    });
    complete_in(
        kind,
        &Request {
            text,
            cursor: text.len(),
            cwd: Path::new("/work"),
            home: Path::new("/home"),
            comments: true,
        },
        &Fake {
            commands: Commands::from_entries(commands.to_vec()),
        },
    )
}

fn applied(kind: ShellKind, text: &str) -> Vec<String> {
    let Some(completion) = run(kind, text) else {
        return Vec::new();
    };
    completion
        .items
        .iter()
        .map(|item| format!("{}{}", &text[..completion.range.start], item.insert))
        .collect()
}

#[test]
fn powershell_words_follow_the_command_being_typed() {
    for before in [
        "",
        "ls; ",
        "ls | ",
        "ls && ",
        "$x = ",
        "if ($a) { ",
        "ls | foreach { ",
        "(",
        "echo \"$(",
        "@{ a = ",
        "return ",
        "& ",
        "ls `\n | ",
    ] {
        for (typed, done) in [
            ("git st", "git status "),
            ("git commit --am", "git commit --amend "),
            ("git commit -m 'a; b' --al", "git commit -m 'a; b' --all "),
            ("git \"commit\" `\n --al", "git \"commit\" `\n --all "),
            ("git status pl", "git status plain.txt "),
        ] {
            let text = format!("{before}{typed}");
            assert_eq!(
                applied(ShellKind::PowerShell, &text),
                [format!("{before}{done}")],
                "{text}"
            );
        }
    }
    let names = run(ShellKind::PowerShell, "ls; g").unwrap();
    assert_eq!(names.range, 4..5);
    assert_eq!(names.items.len(), 3);
}

#[test]
fn cmd_words_follow_the_command_being_typed() {
    for before in [
        "",
        "@",
        "dir & ",
        "dir | ",
        "(dir) && ",
        "(",
        "if exist a.txt ",
        "if \"%a%\"==\"b c\" (dir) else ",
        "for %i in (a b) do ",
        "call ",
        ">out.txt ",
        "dir &^\n",
    ] {
        for (typed, done) in [
            ("git st", "git status "),
            ("git commit --am", "git commit --amend "),
            (
                "git commit -m \"a & b\" --al",
                "git commit -m \"a & b\" --all ",
            ),
            ("git status pl", "git status plain.txt "),
        ] {
            let text = format!("{before}{typed}");
            assert_eq!(
                applied(ShellKind::Cmd, &text),
                [format!("{before}{done}")],
                "{text}"
            );
        }
    }
}

#[test]
fn nothing_is_offered_in_comments_strings_and_expressions() {
    for text in [
        "ls # gi", "# gi", "'gi", "$x = 'gi", "$gi", "@'\ngi", "<# gi",
    ] {
        let offered = run(ShellKind::PowerShell, text).map_or(0, |done| done.items.len());
        assert_eq!(offered, 0, "{text}");
    }
    for text in ["rem gi", ":: gi", "dir & rem gi", ") gi"] {
        assert!(run(ShellKind::Cmd, text).is_none(), "{text}");
    }
}

#[test]
fn files_are_offered_after_redirections_and_file_tests() {
    assert_eq!(
        applied(ShellKind::PowerShell, "git status > pl"),
        ["git status > plain.txt "]
    );
    assert_eq!(
        applied(ShellKind::Cmd, "git status >pl"),
        ["git status >plain.txt "]
    );
    assert_eq!(
        applied(ShellKind::Cmd, "if exist pl"),
        ["if exist plain.txt "]
    );
    assert_eq!(applied(ShellKind::Cmd, "dir 2>pl"), ["dir 2>plain.txt "]);
}

#[test]
fn names_with_special_characters_are_quoted_as_each_shell_needs() {
    for (typed, powershell, cmd) in [
        (
            "git status my",
            "git status 'my file.txt' ",
            "git status \"my file.txt\" ",
        ),
        (
            "git status it",
            "git status 'it''s.txt' ",
            "git status it's.txt ",
        ),
        (
            "git status a",
            "git status 'a&b.txt' ",
            "git status \"a&b.txt\" ",
        ),
        (
            "git status \"my",
            "git status \"my file.txt\" ",
            "git status \"my file.txt\" ",
        ),
        (
            "git status \"it",
            "git status \"it's.txt\" ",
            "git status \"it's.txt\" ",
        ),
    ] {
        assert_eq!(
            applied(ShellKind::PowerShell, typed),
            [powershell],
            "{typed}"
        );
        assert_eq!(applied(ShellKind::Cmd, typed), [cmd], "{typed}");
    }
    assert_eq!(
        applied(ShellKind::PowerShell, "git status '$c"),
        ["git status '$cash.txt' "]
    );
    assert_eq!(
        applied(ShellKind::PowerShell, "git status \"`$c"),
        ["git status \"`$cash.txt\" "]
    );
    assert_eq!(
        applied(ShellKind::Cmd, "git status B"),
        ["git status \"Big Tools/"]
    );
}

#[test]
fn a_quoted_powershell_command_gets_the_call_operator_once() {
    assert_eq!(applied(ShellKind::PowerShell, "./Big"), ["& './Big Tools/"]);
    for before in ["& ", ". ", "ls; & "] {
        let text = format!("{before}'./Big Tools/r");
        assert_eq!(
            applied(ShellKind::PowerShell, &text),
            [format!("{before}'./Big Tools/run me.cmd' ")]
        );
    }
    assert_eq!(
        applied(ShellKind::PowerShell, "ls && ./pl"),
        ["ls && ./plain.txt "]
    );
    assert_eq!(
        applied(ShellKind::PowerShell, "ls && ./it"),
        ["ls && & './it''s.txt' "]
    );
    assert_eq!(applied(ShellKind::Cmd, "\"./it"), ["\"./it's.txt\" "]);
}

#[test]
fn quoting_keeps_the_home_folder_and_odd_characters() {
    let powershell = |value: &str, style| quote(ShellKind::PowerShell, value, style, true);
    assert_eq!(powershell("~/my docs", None), "~/'my docs'");
    assert_eq!(powershell("~\\docs", None), "~\\docs");
    assert_eq!(powershell("John’s", None), "'John’’s'");
    assert_eq!(
        powershell("a \"b\" `c", Some(Quote::Double)),
        "\"a `\"b`\" ``c\""
    );
    assert_eq!(powershell("@x", None), "'@x'");
    assert_eq!(powershell("a@b#c", None), "a@b#c");
    assert_eq!(quote(ShellKind::PowerShell, "a b", None, false), "'a b");
    let cmd = |value: &str| quote(ShellKind::Cmd, value, None, true);
    assert_eq!(cmd("C:\\my dir\\"), "\"C:\\my dir\\\\\"");
    assert_eq!(cmd("say \"hi\""), "\"say \"\"hi\"\"\"");
    assert_eq!(cmd("a,b"), "\"a,b\"");
    assert_eq!(cmd("100%"), "100%");
    assert_eq!(quote(ShellKind::Bash, "a b", None, true), "a\\ b");
}
