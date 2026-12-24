#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/console_host.rs"]
mod console_host;
#[path = "support/pane.rs"]
#[allow(dead_code)]
mod pane;

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use pane::{Edition, LIMIT, Pane, Start};
use rustle_alias::{Alias, AliasShell, powershell_aliases};
use rustle_shell::ShellMetadata;

const SHOW: &str = "function show { $args -join '|' }";
const MANY: usize = 60;

struct List(PathBuf);

impl List {
    fn new(tag: &str, edition: Edition) -> Self {
        let name = format!("rustle-pane-{tag}-{edition:?}-{}.ps1", std::process::id());
        Self(std::env::temp_dir().join(name))
    }

    fn set(&self, pairs: &[(&str, &str)]) {
        let list: Vec<Alias> = pairs
            .iter()
            .map(|(name, value)| Alias::new(name, value, None).in_shells(&[AliasShell::PowerShell]))
            .collect();
        fs::write(&self.0, powershell_aliases(&list)).unwrap();
    }

    fn pane(&self, edition: Edition, policy: &str) -> Pane {
        let mut start = Start::before(edition, SHOW);
        start.aliases = Some(self.0.clone());
        let env = [("PSExecutionPolicyPreference", policy)];
        start.env = &env;
        start.open()
    }
}

impl Drop for List {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn both(check: impl Fn(Edition) + Sync) {
    thread::scope(|scope| {
        for edition in Edition::BOTH {
            let check = &check;
            scope.spawn(move || check(edition));
        }
    });
}

fn names(pane: &Pane, wanted: impl Fn(&ShellMetadata) -> bool) -> ShellMetadata {
    let begun = Instant::now();
    loop {
        let markers = pane.terminal.lock().take_markers();
        let found = markers
            .iter()
            .filter(|marker| marker.kind.code() == b'M')
            .map(|marker| ShellMetadata::parse(&marker.payload))
            .find(|names| wanted(names));
        if let Some(found) = found {
            return found;
        }
        assert!(begun.elapsed() < LIMIT, "no names came: {}", pane.shown());
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn an_edit_reaches_an_open_pane_at_its_next_command_and_is_undone() {
    both(|edition| {
        let list = List::new("edit", edition);
        list.set(&[("gp", "show push"), ("cd", "show go"), ("ls", "show list")]);
        let pane = list.pane(edition, "Restricted");
        pane.gives("gp a 'b c' -x", &["push|a|b c|-x"], 0);
        pane.gives("cd ..", &["go|.."], 0);
        pane.gives("ls", &["list"], 0);
        list.set(&[("gp", "show pull"), ("new", "show new")]);
        pane.gives("gp", &["pull"], 0);
        pane.gives("new 1", &["new|1"], 0);
        pane.gives("(Get-Alias cd).Definition", &["Set-Location"], 0);
        pane.gives("(Get-Alias ls).Definition", &["Get-ChildItem"], 0);
        list.set(&[]);
        pane.gives("(Get-Alias gp).Definition", &["Get-ItemProperty"], 0);
        assert_eq!(pane.run("new 1")[0].info.exit, Some(1));
        pane.gives("cd $env:SystemRoot; $PWD.Path", &["C:\\Windows"], 0);
        pane.gives("$env:RUSTLE_ALIASES; $Error.Count", &["1"], 0);
    });
}

#[test]
fn an_alias_gives_the_block_the_code_of_its_command() {
    both(|edition| {
        let list = List::new("code", edition);
        list.set(&[
            ("fail", "cmd /c exit"),
            ("miss", "Get-Item nofile -ErrorAction Ignore"),
            ("ls", "ls -Name"),
        ]);
        let pane = list.pane(edition, "RemoteSigned");
        let codes: Vec<Option<i32>> = [
            "fail 3",
            "fail 0",
            "miss",
            "fail 4; 'then fine'",
            "'then fails'; fail 5",
            "ls -Path $env:SystemRoot",
            "nosuchcommand",
        ]
        .iter()
        .map(|line| pane.run(line)[0].info.exit)
        .collect();
        assert_eq!(
            codes,
            [3, 0, 1, 0, 5, 0, 1].map(Some),
            "{edition:?} {}",
            pane.shown()
        );
    });
}

#[test]
fn what_is_typed_after_an_alias_runs_only_when_it_should() {
    both(|edition| {
        let list = List::new("chain", edition);
        list.set(&[("fail", "cmd /c exit"), ("again", "fail 6")]);
        let pane = list.pane(edition, "Restricted");
        assert_eq!(pane.run("again")[0].info.exit, Some(6));
        pane.gives("fail 3; if ($?) { 'ran' }", &[], 3);
        pane.gives("fail 0; if ($?) { 'ran' }", &["ran"], 0);
        pane.gives("again; if (-not $?) { 'seen' }", &["seen"], 0);
        if edition == Edition::Seven {
            pane.gives("fail 3 && 'ran'", &[], 3);
            pane.gives("fail 3 || 'saved'", &["saved"], 0);
            pane.gives("fail 0 && 'ran'", &["ran"], 0);
            pane.gives("'first' && fail 5", &["first"], 5);
            pane.gives("again && 'ran'", &[], 6);
        }
        pane.gives("$Error.Count", &["0"], 0);
    });
}

#[test]
fn the_names_of_a_pane_leave_out_what_rustle_added() {
    both(|edition| {
        let list = List::new("names", edition);
        list.set(&[("gp", "show push")]);
        let pane = list.pane(edition, "Restricted");
        let given = |names: &ShellMetadata| {
            let mut aliases = names.aliases.iter();
            aliases
                .find(|(alias, _)| alias == "gp")
                .map(|(_, value)| value.clone())
        };
        let first = names(&pane, |_| true);
        assert_eq!(given(&first), None);
        assert!(!format!("{first:?}").contains("__Rustle"));
        list.set(&[]);
        pane.gives("1", &["1"], 0);
        let later = names(&pane, |_| true);
        assert_eq!(given(&later).as_deref(), Some("Get-ItemProperty"));
    });
}

#[test]
fn many_aliases_do_not_hold_the_prompt_back() {
    for edition in Edition::BOTH {
        let list = List::new("many", edition);
        let names: Vec<String> = (0..MANY).map(|number| format!("many{number}")).collect();
        let pairs: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "show")).collect();
        let time = |aliases: &[(&str, &str)]| {
            list.set(aliases);
            let mut times: Vec<[Duration; 2]> = (0..5)
                .map(|_| {
                    let begun = Instant::now();
                    let pane = list.pane(edition, "RemoteSigned");
                    let prompt = begun.elapsed();
                    pane.gives("1", &["1"], 0);
                    [prompt, begun.elapsed()]
                })
                .collect();
            times.sort_unstable();
            times[2]
        };
        let (none, many) = (time(&[]), time(&pairs));
        println!("{edition:?}: prompt and first command {none:?} without, {many:?} with {MANY}");
        assert!(many[0] < none[0] + Duration::from_millis(100));
        assert!(many[1] < none[1] + Duration::from_millis(1_000));
    }
}
