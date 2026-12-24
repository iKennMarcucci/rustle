#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;

use support::TRICKY_VALUES;

use rustle_alias::{
    Alias, AliasShell, RcShell, ScriptPolicy, StartupText, alias_line, bash_aliases, cmd_aliases,
    expand_alias, loader_line, name_problem_in, policy_question, powershell_aliases,
};
use rustle_shell::powershell_string;

const PROGRAMS: [&str; 2] = ["pwsh", "powershell"];
const POLICY: &str = "PSExecutionPolicyPreference";
const SHOW: &str = "function show { $args -join '|' }; ";
static FOLDERS: AtomicU32 = AtomicU32::new(0);

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let number = FOLDERS.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("rustle alias ñ-{}-{number}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn alias(name: &str, value: &str) -> Alias {
    Alias::new(name, value, None).in_shells(&AliasShell::ALL)
}

fn aliases(pairs: &[(&str, &str)]) -> Vec<Alias> {
    pairs
        .iter()
        .map(|(name, value)| alias(name, value))
        .collect()
}

fn powershell(program: &str, policy: &str, script: &str) -> Output {
    let script = format!("[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false); {script}");
    Command::new(program)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
        .arg(script)
        .env(POLICY, policy)
        .env_remove("PSModulePath")
        .output()
        .unwrap()
}

fn lines(output: &Output) -> Vec<String> {
    let text = String::from_utf8(output.stdout.clone()).unwrap();
    text.lines().map(str::to_string).collect()
}

fn both(check: impl Fn(&str) + Sync) {
    thread::scope(|scope| {
        for program in PROGRAMS {
            let check = &check;
            scope.spawn(move || check(program));
        }
    });
}

fn load(path: &Path) -> String {
    format!(
        ". ([scriptblock]::Create([IO.File]::ReadAllText('{}'))); ",
        path.display()
    )
}

fn git_bash() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramFiles").unwrap()).join(r"Git\bin\bash.exe")
}

#[test]
fn aliases_win_over_the_ones_of_powershell_and_are_undone_with_scripts_blocked() {
    let list = aliases(&[
        ("gp", "show push"),
        ("cd", "show go"),
        ("ls", "show list \"it’s é\""),
        ("mine", "show mine"),
    ]);
    let folder = Folder::new();
    let on = folder.write("on.ps1", powershell_aliases(&list).as_bytes());
    let off = folder.write("off.ps1", powershell_aliases(&[]).as_bytes());
    let state = "foreach ($n in 'gp', 'cd', 'ls') { $a = Get-Alias $n; \"$n $($a.Definition) $($a.Options)\" }; \
                 \"mine $([bool](Get-Command mine -ErrorAction Ignore))\"; ";
    let script = format!(
        "{SHOW}{state}{on}gp a 'b c' -Force -x:1; cd ..; ls; mine; $Error.Count; {on}gp 2; {off}{state}\
         @(Get-Command __Rustle-Alias-* -ErrorAction Ignore).Count; $Error.Count",
        on = load(&on),
        off = load(&off),
    );
    both(|program| {
        for policy in ["Restricted", "AllSigned", "RemoteSigned"] {
            let output = powershell(program, policy, &script);
            let lines = lines(&output);
            assert_eq!(lines.len(), 16, "{program} {policy} {output:?}");
            assert!(lines[0].starts_with("gp Get-ItemProperty "), "{lines:?}");
            assert!(lines[1].starts_with("cd Set-Location "), "{lines:?}");
            assert_eq!(lines[3], "mine False");
            assert_eq!(
                lines[4..10],
                [
                    "push|a|b c|-Force|-x:|1",
                    "go|..",
                    "list|it’s é",
                    "mine",
                    "0",
                    "push|2"
                ],
                "{program} {policy}"
            );
            assert_eq!(lines[10..14], lines[..4], "{program} {policy}");
            assert_eq!(lines[14..], ["0", "0"], "{program} {policy}");
            assert!(output.stderr.is_empty(), "{output:?}");
        }
    });
}

#[test]
fn a_script_file_is_blocked_where_its_text_still_works() {
    let folder = Folder::new();
    let file = folder.write(
        "on.ps1",
        powershell_aliases(&aliases(&[("gp", "show 1")])).as_bytes(),
    );
    both(|program| {
        let sourced = format!("{SHOW}. '{}'; gp 2", file.display());
        let output = powershell(program, "Restricted", &sourced);
        assert!(!lines(&output).contains(&"1|2".to_string()), "{output:?}");
        assert!(!output.stderr.is_empty());
        let output = powershell(program, "RemoteSigned", &sourced);
        assert_eq!(lines(&output), ["1|2"], "{output:?}");
        let evaluated = format!("{SHOW}{}gp 2", load(&file));
        let output = powershell(program, "Restricted", &evaluated);
        assert_eq!(lines(&output), ["1|2"], "{output:?}");
    });
}

#[test]
fn every_kind_of_command_works_as_an_alias() {
    let list = aliases(&[
        ("sort", "sort -Descending"),
        ("ls", "ls -Name"),
        ("git", "git -c alias.hi='!echo own' "),
        ("root", "$env:SystemRoot"),
        ("two", "show a; show b"),
        ("note", "show n # a note"),
        ("bad", "1 +* 2"),
        ("open", "show 'it’s é'"),
        ("cond", "if ($true) { show yes }"),
        (
            "pick",
            "Where-Object { $_ -gt 1 } | ForEach-Object { $_ * 2 }",
        ),
        ("fail", "cmd /c exit 7"),
        ("fine", "cmd /c exit 0"),
        ("miss", "Get-Item nofile -ErrorAction Ignore"),
        ("gm", "git --version"),
    ]);
    let folder = Folder::new();
    folder.write("one.txt", b"");
    let file = folder.write("on.ps1", powershell_aliases(&list).as_bytes());
    let script = format!(
        "{SHOW}Set-Location '{}'; {}1, 3, 2 | sort; ls *.txt; git hi; root; two c; note; cond; 1, 2, 3 | pick; \
         bad 2>&1 | ForEach-Object {{ $_.FullyQualifiedErrorId }}; \
         open 2>&1 | ForEach-Object {{ $_.FullyQualifiedErrorId }}; \
         foreach ($line in 'fail', 'fine', 'miss', 'fail; 1', '1; fail') {{ \
           $__RustleFailed = $false; $null = Invoke-Expression $line; __Rustle-AliasFailed $line }}; \
         $LASTEXITCODE; (gm).Substring(0, 11)",
        folder.0.display(),
        load(&file)
    );
    both(|program| {
        let output = powershell(program, "Restricted", &script);
        let root = std::env::var("SystemRoot").unwrap();
        assert_eq!(
            lines(&output),
            [
                "3",
                "2",
                "1",
                "one.txt",
                "own",
                root.as_str(),
                "a",
                "b|c",
                "n",
                "yes",
                "4",
                "6",
                "ExpectedValueExpression,Microsoft.PowerShell.Commands.InvokeExpressionCommand",
                "TerminatorExpectedAtEndOfString,Microsoft.PowerShell.Commands.InvokeExpressionCommand",
                "True",
                "False",
                "True",
                "False",
                "True",
                "7",
                "git version"
            ],
            "{program} {output:?}"
        );
    });
}

#[test]
fn what_follows_an_alias_sees_whether_its_command_failed() {
    let list = aliases(&[
        ("gt", "cmd /c exit 7"),
        ("ok", "cmd /c exit 0"),
        ("nest", "gt"),
        ("then", "gt; ok"),
        ("miss", "Get-Item nofile -ErrorAction Ignore"),
        ("join", "ok && gt && 'inside'"),
    ]);
    let every = [
        ("gt; if ($?) { 'ran' } else { 'stopped' }", "stopped"),
        ("ok; if ($?) { 'ran' } else { 'stopped' }", "ran"),
        ("GT; $?", "False"),
        ("nest; $?", "False"),
        ("then; $?", "True"),
        ("miss; $?", "False"),
        ("$x = gt; $?", "False"),
        ("gt # why\n$?", "False"),
        ("if ($true) { gt }; $?", "False"),
        ("gt | Sort-Object; $?", "False"),
        ("gt; 'next'; $?", "next|True"),
    ];
    let seven = [
        ("gt && 'ran'", ""),
        ("gt || 'saved'", "saved"),
        ("ok && 'ran'", "ran"),
        ("ok || 'saved'", ""),
        ("'first' && gt; $?", "first|False"),
        ("nest && 'ran'", ""),
        ("then && 'ran'", "ran"),
        ("join || 'saved'", "saved"),
        ("gt > $null && 'ran'", ""),
        ("gt || 'a' || gt && 'b'", "a|b"),
        ("ok && gt && 'ran' || 'saved'", "saved"),
        ("$x = ok && gt || 'saved'; $x", "saved"),
        ("1, 2 | ForEach-Object { gt || $_ }", "1|2"),
    ];
    let folder = Folder::new();
    let file = folder.write("on.ps1", powershell_aliases(&list).as_bytes());
    both(|program| {
        let cases: Vec<(&str, &str)> = match program {
            "pwsh" => every.into_iter().chain(seven).collect(),
            _ => every.to_vec(),
        };
        let asked: Vec<String> = cases
            .iter()
            .map(|(line, _)| powershell_string(line))
            .collect();
        let script = format!(
            "{}foreach ($line in {}) {{ \
               $said = Invoke-Expression (__Rustle-Checked $line); \"$($said -join '|')\" }}; $Error.Count",
            load(&file),
            asked.join(", ")
        );
        let output = powershell(program, "Restricted", &script);
        let said = lines(&output);
        assert_eq!(said.len(), cases.len() + 1, "{program} {output:?}");
        for ((line, wanted), said) in cases.iter().zip(&said) {
            assert_eq!(said, wanted, "{program} {line}");
        }
        assert_eq!(said.last().unwrap(), "0", "{program}");
        assert!(output.stderr.is_empty(), "{program} {output:?}");
    });
}

#[test]
fn a_line_changes_only_where_the_failure_of_an_alias_matters() {
    let list = aliases(&[("gt", "cmd /c exit 7")]);
    let folder = Folder::new();
    let file = folder.write("on.ps1", powershell_aliases(&list).as_bytes());
    let same = [
        "gt",
        "gt; 'next'",
        "git status; $?",
        "'gt'; $?",
        "gt '",
        "cmd /c gt; $?",
    ];
    let asked: Vec<String> = same.iter().map(|line| powershell_string(line)).collect();
    let script = format!(
        "{}foreach ($line in {}) {{ (__Rustle-Checked $line) -ceq $line }}; \
         __Rustle-Checked 'gt a; $?'",
        load(&file),
        asked.join(", ")
    );
    both(|program| {
        let output = powershell(program, "Restricted", &script);
        let mut wanted = vec!["True"; same.len()];
        wanted.push("gt a; __Rustle-Passed -ErrorAction Ignore; $?");
        assert_eq!(lines(&output), wanted, "{program} {output:?}");
    });
}

#[test]
fn a_name_rustle_accepts_runs_and_one_it_refuses_does_not() {
    let names = [
        "gp", "ls", "cd", "g++", "a.b", "g-s", "_x", "7z", "select", "a@b", "a:b", "a%b", "..",
        "...", ".x", "7", "1e3", "10kb", "0x1f", "if", "foreach", "return", "a,b", "x+", "@x",
        "::", "class", "end", "time", "12a", "1.5", "true", "in", "data",
    ];
    let accepted = |name: &str| name_problem_in(name, &[AliasShell::PowerShell]).is_none();
    let folder = Folder::new();
    both(|program| {
        let mut wrong = Vec::new();
        for name in names {
            let made = format!(
                "{SHOW}{}Invoke-Expression '{name}'",
                load(
                    &folder.write(
                        &format!("{program}.ps1"),
                        powershell_aliases(&aliases(&[("zz", "show alias-ran")]))
                            .replace("@('zz'", &format!("@('{name}'"))
                            .as_bytes()
                    )
                )
            );
            let runs = lines(&powershell(program, "Restricted", &made)) == ["alias-ran"];
            if runs != accepted(name) {
                wrong.push(format!("{name}: runs {runs}"));
            }
        }
        assert!(wrong.is_empty(), "{program} {wrong:#?}");
    });
}

#[test]
fn the_line_in_a_profile_brings_the_aliases_and_the_policy_is_only_asked() {
    let folder = Folder::new();
    folder.write(
        "aliases.ps1",
        powershell_aliases(&aliases(&[("gp", "show ñ")])).as_bytes(),
    );
    let line = loader_line(RcShell::PowerShell, Some(&folder.0));
    let profile = StartupText::new(b"function show { $args }\r\n")
        .unwrap()
        .with_line(&line, RcShell::PowerShell);
    let profile = [b"\xef\xbb\xbf".to_vec(), profile].concat();
    let profile = folder.write("profile.ps1", &profile);
    both(|program| {
        let run = format!(". '{}'; gp", profile.display());
        let output = powershell(program, "RemoteSigned", &run);
        assert_eq!(lines(&output), ["ñ"], "{output:?}");
        for (policy, answer) in [
            ("Restricted", ScriptPolicy::Blocked),
            ("AllSigned", ScriptPolicy::Blocked),
            ("RemoteSigned", ScriptPolicy::Allowed),
        ] {
            let output = Command::new(program)
                .args(policy_question())
                .env(POLICY, policy)
                .env_remove("PSModulePath")
                .output()
                .unwrap();
            let text = String::from_utf8(output.stdout.clone()).unwrap();
            assert_eq!(ScriptPolicy::parse(&text), Some(answer), "{output:?}");
        }
    });
}

#[test]
fn git_bash_reads_back_every_value_and_loads_them_from_its_startup_file() {
    let folder = Folder::new();
    let list: Vec<Alias> = TRICKY_VALUES
        .iter()
        .enumerate()
        .map(|(index, value)| alias(&format!("t{index:02}"), value))
        .chain([
            alias("cd", "echo went"),
            alias("ls", "echo listed"),
            alias("gp", "echo push"),
        ])
        .collect();
    folder.write("aliases.bash", bash_aliases(&list).as_bytes());
    let line = loader_line(RcShell::GitBash, Some(&folder.0));
    let bashrc = StartupText::new(b"export KEEP=1\n")
        .unwrap()
        .with_line(&line, RcShell::GitBash);
    folder.write(".bashrc", &bashrc);
    folder.write(".bash_profile", b". ~/.bashrc\n");
    let bash = |script: &str| {
        Command::new(git_bash())
            .args(["--login", "-i", "-c", script])
            .env("HOME", &folder.0)
            .env("MSYS", "winsymlinks")
            .output()
            .unwrap()
    };
    let names: Vec<&str> = list.iter().map(|alias| alias.name.as_str()).collect();
    let output = bash(&format!("alias {}", names.join(" ")));
    let expected: Vec<String> = list
        .iter()
        .map(|alias| alias_line(&alias.name, &alias.value))
        .collect();
    assert_eq!(lines(&output), expected, "{output:?}");
    let output = bash("eval 'cd x; ls y; gp z; echo $KEEP'; unalias cd ls gp; eval 'cd /; pwd'");
    assert_eq!(
        lines(&output),
        ["went x", "listed y", "push z", "1", "/"],
        "{output:?}"
    );
}

#[test]
fn command_prompt_runs_the_expanded_line() {
    let list = cmd_aliases(&aliases(&[
        ("gp", "echo push"),
        ("cd", "cd /d"),
        ("ls", "echo listed"),
    ]));
    for (typed, printed) in [
        ("gp \"a b\"", vec!["push \"a b\""]),
        ("LS&echo x", vec!["listed", "x"]),
        ("cd %SystemRoot%&cd", vec!["C:\\Windows"]),
    ] {
        let line = expand_alias(typed, &list).unwrap();
        let output = {
            use std::os::windows::process::CommandExt;
            Command::new("cmd")
                .raw_arg(format!("/d /s /c \"{line}\""))
                .output()
                .unwrap()
        };
        let lines = lines(&output);
        let lines: Vec<&str> = lines.iter().map(|line| line.trim_end()).collect();
        assert!(
            lines
                .iter()
                .zip(&printed)
                .all(|(line, wanted)| line.eq_ignore_ascii_case(wanted)),
            "{typed} {output:?}"
        );
        assert_eq!(lines.len(), printed.len());
    }
}
