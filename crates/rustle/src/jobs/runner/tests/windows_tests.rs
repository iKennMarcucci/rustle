#![allow(clippy::unwrap_used, clippy::expect_used)]

mod probe;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustle_alias::{Alias, AliasShell, bash_aliases, cmd_aliases, powershell_aliases};
use rustle_core::i18n::Language;
use rustle_core::platform::Platform;
use rustle_jobs::{
    Binding, EnvVar, Job, JobUid, Mode, Outcome, Policy, ResolvedStep, Schedule, State, Step,
    StepShell, StepState, Variable, render_command, resolve,
};
use rustle_pty::process_alive;
use rustle_term::GridSize;
use rustle_windows::fresh_environment;

use super::super::{DEFAULT_SIZE, RunNotice, RunSpec, Timings};
use super::watch::{PATIENCE, Watch, lines, palette, running, summary, wait_until};
use crate::jobs::environment::{LoginEnv, job_env};
use crate::test_git;

const SECRET: &str = "QZXSECRETQZX";
const INTERRUPTED: i32 = 0xC000_013A_u32.cast_signed();
const GRACE: Duration = Duration::from_millis(1_500);
const CONSOLE_CLOSES: Duration = Duration::from_secs(12);
const LAST_BREATH: Duration = Duration::from_secs(1);
const ANSWERS: usize = 12;
static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Lab(PathBuf);

impl Lab {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "rustle-runner-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        bring_console_host();
        let long = fs::canonicalize(&path).unwrap();
        Self(PathBuf::from(
            long.to_string_lossy().trim_start_matches(r"\\?\"),
        ))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.file(name)).unwrap_or_default()
    }

    fn pid(&self, name: &str) -> u32 {
        let started = Instant::now();
        loop {
            if let Some((pid, _)) = self.read(name).split_once(';') {
                return pid.parse().unwrap();
            }
            assert!(started.elapsed() < PATIENCE, "{name} never written");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn spec(&self, shell: StepShell, steps: &[(&str, Policy)]) -> RunSpec {
        let login = LoginEnv {
            vars: fresh_environment().unwrap(),
            captured: true,
        };
        let mut env = job_env(Platform::Windows, &login, "Prueba", &self.0, &[]);
        env.push(("HOME".to_string(), self.0.to_string_lossy().into_owned()));
        RunSpec {
            steps: steps
                .iter()
                .map(|(command, policy)| ResolvedStep {
                    command: (*command).to_string(),
                    policy: *policy,
                })
                .collect(),
            kind: Some(shell),
            shell: program(shell),
            cwd: self.0.clone(),
            env,
            aliases: self.file("aliases.sh"),
            first_words: Vec::new(),
            notice: None,
            size: DEFAULT_SIZE,
            palette: palette(),
            timings: Timings {
                grace: GRACE,
                retry: Duration::from_millis(50),
                drain: Duration::from_millis(300),
            },
        }
    }

    fn run(&self, shell: StepShell, command: &str) -> Watch {
        Watch::start(self.spec(shell, &[(command, Policy::Stop)]))
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn program(shell: StepShell) -> PathBuf {
    if shell == StepShell::GitBash {
        return test_git::folder().join(r"bin\bash.exe");
    }
    rustle_windows::shells()
        .into_iter()
        .find(|found| found.id == shell.id())
        .unwrap_or_else(|| panic!("{} is not installed", shell.name(Language::En)))
        .program
}

fn bring_console_host() {
    static HOST: Once = Once::new();
    HOST.call_once(|| {
        let tests = std::env::current_exe().unwrap();
        let host = tests
            .ancestors()
            .skip(2)
            .map(|folder| folder.join("conpty"))
            .find(|folder| folder.is_dir())
            .expect("run `cargo xtask fetch-conpty` first");
        for version in fs::read_dir(host).unwrap().flatten() {
            let place = tests.with_file_name("conpty").join(version.file_name());
            fs::create_dir_all(&place).unwrap();
            for file in fs::read_dir(version.path()).unwrap().flatten() {
                let copy = place.join(file.file_name());
                if !copy.is_file() {
                    fs::copy(file.path(), copy).unwrap();
                }
            }
        }
    });
}

fn joined(shell: StepShell, first: &str, second: &str) -> String {
    let separator = match shell {
        StepShell::WindowsPowerShell | StepShell::PowerShell => ";",
        StepShell::CommandPrompt | StepShell::GitBash => "&&",
    };
    format!("{first} {separator} {second}")
}

fn end(pid: u32) {
    let ended = Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .output()
        .unwrap();
    assert!(ended.status.success(), "{ended:?}");
}

fn exits(watch: &Watch) -> Vec<Option<i32>> {
    summary(watch).iter().map(|(_, _, exit, _)| *exit).collect()
}

fn screen(watch: &Watch) -> String {
    watch.handle.terminal().lock().live_lines().join("\n")
}

#[test]
fn steps_run_in_order_each_in_its_own_block() {
    for shell in StepShell::ALL {
        let lab = Lab::new();
        let second = joined(shell, "echo two", "echo and");
        let mut watch = Watch::start(lab.spec(
            shell,
            &[
                ("echo one", Policy::Stop),
                (&second, Policy::Stop),
                ("echo 'ñ € 日本'", Policy::Stop),
            ],
        ));
        assert_eq!(watch.outcome(), Outcome::Succeeded, "{shell:?}");
        let blocks = watch.blocks();
        let titles: Vec<&str> = blocks
            .iter()
            .map(|block| block.info.command.as_str())
            .collect();
        assert_eq!(
            titles,
            [
                "1/3 · echo one".to_string(),
                format!("2/3 · {second}"),
                "3/3 · echo 'ñ € 日本'".to_string()
            ]
        );
        assert_eq!(lines(&blocks[0]), ["one"], "{shell:?}");
        assert_eq!(
            lines(&blocks[1])
                .iter()
                .map(|line| line.trim_end())
                .collect::<Vec<_>>(),
            ["two", "and"],
            "{shell:?}"
        );
        let text = match shell {
            StepShell::CommandPrompt => "'ñ € 日本'",
            _ => "ñ € 日本",
        };
        assert_eq!(lines(&blocks[2]), [text], "{shell:?}");
        assert!(blocks.iter().all(|block| block.info.exit == Some(0)));
        assert!(
            watch
                .records()
                .iter()
                .all(|(record, _)| record.started_ms.is_some() && record.duration_ms.is_some())
        );
    }
}

#[test]
fn a_step_ends_with_the_code_of_its_command() {
    let mut cases = Vec::new();
    for shell in StepShell::ALL {
        cases.push((shell, probe::line(shell, "exit 3"), 3));
        cases.push((shell, probe::line(shell, "exit 0"), 0));
        cases.push((shell, "exit 5".to_string(), 5));
    }
    for shell in [
        StepShell::PowerShell,
        StepShell::WindowsPowerShell,
        StepShell::CommandPrompt,
    ] {
        let interrupted = probe::line(shell, &format!("exit {INTERRUPTED}"));
        cases.push((shell, interrupted, INTERRUPTED));
        cases.push((shell, "no-such-program-here".to_string(), 1));
    }
    for (command, code) in [
        ("no-such-program-here", 127),
        ("false || exit 4", 4),
        ("true | false", 1),
    ] {
        cases.push((StepShell::GitBash, command.to_string(), code));
    }
    for (command, code) in [("dir no-such-file-here", 1), ("ver", 0)] {
        cases.push((StepShell::CommandPrompt, command.to_string(), code));
    }
    for shell in [StepShell::PowerShell, StepShell::WindowsPowerShell] {
        let fails = probe::line(shell, "exit 3");
        for (command, code) in [
            ("Get-Item no-such-file-here".to_string(), 1),
            ("throw 'x'".to_string(), 1),
            ("Get-Item (".to_string(), 1),
            ("Write-Output a # a comment".to_string(), 0),
            ("Write-Output a `".to_string(), 0),
            ("return".to_string(), 0),
            (format!("if ($true) {{ return }}; {fails}"), 0),
            (format!("{fails}; return"), 3),
            (
                format!(
                    "if (-not (Get-Item no-such-file -ErrorAction SilentlyContinue)) {{ return }}; {fails}"
                ),
                0,
            ),
            ("Set-StrictMode -Version Latest; return".to_string(), 0),
            (format!("{fails}; Write-Output hi"), 0),
            (format!("Get-Item no-such-file-here; {fails}"), 1),
            (format!("Set-StrictMode -Version Latest; {fails}"), 3),
            (
                "Set-StrictMode -Version Latest; Get-Item no-such-file-here".to_string(),
                1,
            ),
            (
                "$ErrorActionPreference = 'Stop'; Get-Item no-such-file-here".to_string(),
                1,
            ),
        ] {
            cases.push((shell, command, code));
        }
    }
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(shell, command, code)| {
            let lab = Lab::new();
            let mut watch = lab.run(*shell, command);
            watch.outcome();
            let said: Vec<_> = watch.blocks().iter().map(lines).collect();
            let ended = exits(&watch);
            (ended != [Some(*code)])
                .then(|| format!("{shell:?}: {command}: {ended:?}, not {code}: {said:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn steps_use_the_aliases_of_their_shell_and_end_with_their_code() {
    let cases = [
        (StepShell::PowerShell, AliasShell::PowerShell),
        (StepShell::WindowsPowerShell, AliasShell::PowerShell),
        (StepShell::CommandPrompt, AliasShell::CommandPrompt),
        (StepShell::GitBash, AliasShell::GitBash),
    ];
    for (shell, marked) in cases {
        let lab = Lab::new();
        let fails = probe::line(shell, "exit 3");
        let list = [
            Alias::new("gp", "echo pushed", None).in_shells(&[marked]),
            Alias::new("fails", &fails, None).in_shells(&[marked]),
        ];
        let text = match marked {
            AliasShell::GitBash => bash_aliases(&list),
            _ => powershell_aliases(&list),
        };
        fs::write(lab.file("aliases.sh"), text).unwrap();
        let third = joined(shell, "fails", "echo end");
        let policy = Policy::Continue;
        let mut spec = lab.spec(
            shell,
            &[("gp now", policy), ("fails", policy), (&third, policy)],
        );
        spec.env
            .push(("PSExecutionPolicyPreference".into(), "Restricted".into()));
        spec.first_words = cmd_aliases(&list);
        let mut watch = Watch::start(spec);
        watch.outcome();
        let blocks = watch.blocks();
        assert_eq!(blocks[0].info.command, "1/3 · gp now");
        let said = lines(&blocks[0]).join(" ");
        assert_eq!(said, "pushed now", "{shell:?}");
        let last = match shell {
            StepShell::PowerShell | StepShell::WindowsPowerShell => Some(0),
            StepShell::CommandPrompt | StepShell::GitBash => Some(3),
        };
        assert_eq!(exits(&watch), [Some(0), Some(3), last], "{shell:?}");
    }
}

#[test]
fn a_step_sees_whether_an_alias_failed_before_it_goes_on() {
    for shell in [StepShell::PowerShell, StepShell::WindowsPowerShell] {
        let lab = Lab::new();
        let list =
            [Alias::new("fails", "cmd /c exit 3", None).in_shells(&[AliasShell::PowerShell])];
        fs::write(lab.file("aliases.sh"), powershell_aliases(&list)).unwrap();
        let mut cases = vec![
            ("fails; if ($?) { echo end }", "", 3),
            ("fails; if (-not $?) { echo seen }", "seen", 0),
        ];
        if shell == StepShell::PowerShell {
            cases.extend([
                ("fails && echo end", "", 3),
                ("fails || echo saved", "saved", 0),
                ("echo first && fails", "first", 3),
            ]);
        }
        let steps: Vec<_> = cases
            .iter()
            .map(|(command, _, _)| (*command, Policy::Continue))
            .collect();
        let mut watch = Watch::start(lab.spec(shell, &steps));
        watch.outcome();
        let said: Vec<String> = watch
            .blocks()
            .iter()
            .map(|block| lines(block).join(" "))
            .collect();
        let wanted: Vec<&str> = cases.iter().map(|(_, said, _)| *said).collect();
        assert_eq!(said, wanted, "{shell:?}");
        let codes: Vec<Option<i32>> = cases.iter().map(|(_, _, code)| Some(*code)).collect();
        assert_eq!(exits(&watch), codes, "{shell:?}");
    }
}

#[test]
fn exit_codes_follow_each_policy() {
    for shell in StepShell::ALL {
        let lab = Lab::new();
        let fails = probe::line(shell, "exit 3");
        let mut watch = Watch::start(lab.spec(
            shell,
            &[(&fails, Policy::Stop), ("echo never", Policy::Stop)],
        ));
        assert_eq!(watch.outcome(), Outcome::Failed { step: 0 }, "{shell:?}");
        assert_eq!(
            summary(&watch),
            [
                (0, 0, Some(3), StepState::Failed),
                (1, 0, None, StepState::NotRun)
            ]
        );
        let mut watch = Watch::start(lab.spec(
            shell,
            &[(&fails, Policy::Continue), ("echo after", Policy::Stop)],
        ));
        assert_eq!(watch.outcome(), Outcome::CompletedWithFailures);
        let counting = probe::line(shell, "count 3");
        let mut watch = Watch::start(lab.spec(shell, &[(&counting, Policy::Retry(2))]));
        assert_eq!(watch.outcome(), Outcome::Succeeded, "{shell:?}");
        assert_eq!(
            summary(&watch),
            [
                (0, 0, Some(1), StepState::Failed),
                (0, 1, Some(1), StepState::Failed),
                (0, 2, Some(0), StepState::Ok)
            ]
        );
    }
}

#[test]
fn the_environment_the_folder_and_secrets_reach_the_step_but_never_a_command_line() {
    for shell in StepShell::ALL {
        let lab = Lab::new();
        let work = lab.file("carpeta ñ de trabajo");
        fs::create_dir_all(&work).unwrap();
        let value = match shell {
            StepShell::CommandPrompt => format!("{SECRET} it's `a` $b;(c) ñ€"),
            StepShell::WindowsPowerShell => format!("{SECRET} it's `a` $b;(c) ñ€ &|<>^%!"),
            _ => format!("{SECRET} it's `a` $b;(c) ñ€ &|<>^%!\""),
        };
        let show = probe::line(
            shell,
            "show GREETING RUSTLE_JOB_STEP RUSTLE_JOB_COMMAND RUSTLE_JOB_ALIASES RUSTLE_JOB",
        );
        let given = |words: &str| format!("{} \"{{{{Token}}}}\"", probe::line(shell, words));
        let job = Job {
            uid: JobUid::from_bytes([1; 16]),
            name: "Prueba".to_string(),
            description: String::new(),
            shell: Some(shell),
            steps: vec![
                Step::new(&show),
                Step::new(&given("same RUSTLE_SECRET_token")),
                Step::new(&given("wait go")),
            ],
            variables: vec![Variable {
                secret: true,
                ..Variable::named("token")
            }],
            env: vec![EnvVar {
                name: "GREETING".to_string(),
                value: "hola {{token}}".to_string(),
            }],
            cwd: work.to_string_lossy().into_owned(),
            mode: Mode::Background,
            schedule: Schedule::Off,
            created_ms: 0,
            updated_ms: 0,
        };
        assert!(job.problems().is_empty(), "{:?}", job.problems());
        let values = [("token".to_string(), value.clone())];
        let resolved = resolve(&job, &values, &lab.0.to_string_lossy()).unwrap();
        let mut spec = lab.spec(shell, &[]);
        spec.steps = resolved.steps;
        spec.cwd = PathBuf::from(&resolved.cwd);
        spec.env.extend(resolved.env);
        let mut watch = Watch::start(spec);
        watch.wait_state(running(2));
        wait_until("the last step never started", || {
            work.join("waits").exists()
        });
        let listed = Command::new(program(StepShell::WindowsPowerShell))
            .args([
                "-NoProfile",
                "-Command",
                "Get-CimInstance Win32_Process | ForEach-Object CommandLine",
            ])
            .output()
            .unwrap();
        let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
        fs::write(work.join("go"), "").unwrap();
        assert_eq!(watch.outcome(), Outcome::Succeeded, "{shell:?}");
        let blocks = watch.blocks();
        assert_eq!(
            probe::said(&lines(&blocks[0])),
            [
                format!("GREETING=hola {value}"),
                "RUSTLE_JOB_STEP=1".to_string(),
                "RUSTLE_JOB_COMMAND unset".to_string(),
                "RUSTLE_JOB_ALIASES unset".to_string(),
                "RUSTLE_JOB=Prueba".to_string(),
                format!("in {}", work.display()),
            ],
            "{shell:?}"
        );
        assert_eq!(probe::said(&lines(&blocks[1])), ["same"], "{shell:?}");
        let own = std::env::current_exe().unwrap();
        let own = own.to_string_lossy().to_lowercase();
        let holders: Vec<String> = listed
            .lines()
            .filter(|line| line.contains(SECRET))
            .map(|line| {
                line.trim_start_matches('"')
                    .to_lowercase()
                    .replace('/', "\\")
            })
            .collect();
        assert!(
            !holders.is_empty() && holders.iter().all(|line| line.starts_with(&own)),
            "only the program the secret was given to may show it: {shell:?}: {holders:?}"
        );
        assert!(
            blocks
                .iter()
                .all(|block| !block.info.command.contains(SECRET))
        );
        let other = fresh_environment().unwrap();
        assert!(!other.iter().any(|(_, value)| value.contains(SECRET)));
    }
}

fn arguments(shell: StepShell, written: &str, secret: bool) -> Vec<String> {
    let lab = Lab::new();
    let bindings = [Binding {
        name: "value".to_string(),
        value: "V1".to_string(),
        secret,
    }];
    let command = format!("{} {written}", probe::line(shell, "args"));
    let command = render_command(&command, &bindings, Some(shell)).unwrap();
    let mut spec = lab.spec(shell, &[(&command, Policy::Stop)]);
    spec.env
        .push(("RUSTLE_SECRET_value".to_string(), "V1".to_string()));
    let mut watch = Watch::start(spec);
    watch.outcome();
    probe::said(&lines(&watch.blocks()[0]))
}

#[test]
fn a_secret_beside_quoted_parts_stays_in_their_argument() {
    let mut wrong = Vec::new();
    for shell in StepShell::ALL {
        let mut cases = vec![
            ("\"Bearer \"{{value}}", "Bearer V1"),
            ("{{value}}\"/x y\"", "V1/x y"),
            ("\"a \"{{value}}\" b\"/c", "a V1 b/c"),
        ];
        if shell != StepShell::CommandPrompt {
            cases.push(("'Bearer $5 '{{value}}", "Bearer $5 V1"));
            cases.push(("{{value}}'/x y'", "V1/x y"));
        }
        for (written, expected) in cases {
            let said = arguments(shell, written, true);
            if said != [expected] {
                wrong.push(format!("{shell:?}: {written}: {said:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_value_in_any_place_of_an_argument_is_filled_in() {
    let mut wrong = Vec::new();
    for shell in StepShell::ALL {
        for (written, expected) in [
            ("{{value}}", "V1"),
            ("--password={{value}}", "--password=V1"),
            ("-p{{value}}", "-pV1"),
            ("-p={{value}}", "-p=V1"),
            ("user:{{value}}@host", "user:V1@host"),
            ("{{value}}.txt", "V1.txt"),
            ("\"{{value}} and more\"", "V1 and more"),
        ] {
            for secret in [true, false] {
                let said = arguments(shell, written, secret);
                if said != [expected] {
                    wrong.push(format!("{shell:?}: {written}, secret {secret}: {said:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn git_bash_hands_on_a_secret_that_looks_like_a_path() {
    let lab = Lab::new();
    let show = probe::line(StepShell::GitBash, "show RUSTLE_SECRET_slash");
    let mut spec = lab.spec(StepShell::GitBash, &[(&show, Policy::Stop)]);
    spec.env
        .push(("RUSTLE_SECRET_slash".to_string(), "/usr/x:/y".to_string()));
    let mut watch = Watch::start(spec);
    assert_eq!(watch.outcome(), Outcome::Succeeded);
    let said = probe::said(&lines(&watch.blocks()[0]));
    assert_eq!(said[0], "RUSTLE_SECRET_slash=/usr/x:/y");
}

#[test]
fn a_waiting_step_takes_what_is_typed() {
    for shell in StepShell::ALL {
        let lab = Lab::new();
        let mut watch = lab.run(shell, &probe::line(shell, "ask"));
        wait_until("the question never came", || {
            screen(&watch).contains("name?")
        });
        watch.handle.write("Zoé ñ\r".as_bytes().to_vec());
        assert_eq!(watch.outcome(), Outcome::Succeeded, "{shell:?}");
        let said = lines(&watch.blocks()[0]);
        assert!(said.iter().any(|line| line == "hello Zoé ñ"), "{said:?}");
    }
}

#[test]
fn an_answer_is_not_lost_when_the_size_changes_right_after_it() {
    let lab = Lab::new();
    let steps =
        ["read -r -e -p 'Go on? ' x; echo \"<$x>\""; ANSWERS].map(|step| (step, Policy::Stop));
    let mut watch = Watch::start(lab.spec(StepShell::GitBash, &steps));
    for step in 0..ANSWERS {
        watch.wait_state(running(step));
        wait_until("the question never came", || {
            screen(&watch).contains("Go on?")
        });
        watch.handle.write(b"yes\r".to_vec());
        watch.handle.resize(GridSize {
            columns: 100 + step as u16,
            ..DEFAULT_SIZE
        });
    }
    assert_eq!(watch.outcome(), Outcome::Succeeded);
    for block in watch.blocks() {
        assert!(
            lines(&block).iter().any(|line| line == "<yes>"),
            "{block:?}"
        );
    }
}

#[test]
fn pause_freezes_every_program_of_the_step_and_resume_continues_them() {
    for shell in StepShell::ALL {
        let lab = Lab::new();
        let mut watch = lab.run(shell, &probe::line(shell, "tick"));
        wait_until("ticks never started", || watch.live_count("tick") >= 2);
        watch.handle.pause();
        watch.wait_state(|state| matches!(state, State::Paused { .. }));
        thread::sleep(Duration::from_millis(300));
        let frozen = watch.live_count("tick");
        thread::sleep(Duration::from_millis(700));
        assert_eq!(watch.live_count("tick"), frozen, "{shell:?}");
        watch.handle.resume();
        watch.wait_state(running(0));
        wait_until("ticks never resumed", || {
            watch.live_count("tick") > frozen + 2
        });
        watch.handle.stop();
        assert_eq!(watch.outcome(), Outcome::Stopped { step: 0 }, "{shell:?}");
    }
}

#[test]
fn stopping_leaves_no_process_even_one_with_its_own_window() {
    for shell in StepShell::ALL {
        let lab = Lab::new();
        let family = probe::line(shell, "family");
        let mut watch = Watch::start(lab.spec(
            shell,
            &[(&family, Policy::Stop), ("echo never", Policy::Stop)],
        ));
        let family = ["parent", "attached", "windowed"].map(|name| (name, lab.pid(name)));
        assert!(family.iter().all(|(_, pid)| process_alive(*pid)));
        watch.handle.stop();
        assert_eq!(watch.outcome(), Outcome::Stopped { step: 0 }, "{shell:?}");
        let stopped = Instant::now();
        for (name, pid) in family {
            while process_alive(pid) {
                assert!(
                    stopped.elapsed() < LAST_BREATH,
                    "{shell:?} left the {name} program"
                );
                thread::sleep(Duration::from_millis(1));
            }
        }
        let states = summary(&watch);
        assert_eq!(states[0].3, StepState::Stopped);
        assert_eq!(states[1], (1, 0, None, StepState::NotRun));
    }
}

#[test]
fn stopping_does_not_wait_when_nothing_is_left() {
    let lab = Lab::new();
    let mut spec = lab.spec(
        StepShell::PowerShell,
        &[(&probe::line(StepShell::PowerShell, "tick"), Policy::Stop)],
    );
    spec.timings.grace = Duration::from_secs(15);
    let mut watch = Watch::start(spec);
    wait_until("ticks never started", || watch.live_count("tick") >= 2);
    let started = Instant::now();
    watch.handle.stop();
    assert_eq!(watch.outcome(), Outcome::Stopped { step: 0 });
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(
        !watch
            .states()
            .iter()
            .any(|state| matches!(state, State::Stopping { forced: true, .. }))
    );
}

#[test]
fn a_step_that_ignores_the_close_is_ended_after_the_grace() {
    let lab = Lab::new();
    let mut watch = lab.run(
        StepShell::GitBash,
        "trap '' HUP TERM INT; echo \"$(cat /proc/$$/winpid);\" > stubborn; while :; do sleep 0.2; done",
    );
    let stubborn = lab.pid("stubborn");
    watch.wait_state(running(0));
    let started = Instant::now();
    watch.handle.stop();
    assert_eq!(watch.outcome(), Outcome::Stopped { step: 0 });
    assert!(started.elapsed() < GRACE + CONSOLE_CLOSES);
    wait_until("the stubborn step is still there", || {
        !process_alive(stubborn)
    });
}

#[test]
fn stopping_a_paused_run_ends_it() {
    for shell in StepShell::ALL {
        let lab = Lab::new();
        let mut watch = lab.run(shell, &probe::line(shell, "family"));
        let family = ["parent", "attached", "windowed"].map(|name| lab.pid(name));
        watch.wait_state(running(0));
        watch.handle.pause();
        watch.wait_state(|state| matches!(state, State::Paused { .. }));
        watch.handle.stop();
        assert_eq!(watch.outcome(), Outcome::Stopped { step: 0 }, "{shell:?}");
        assert!(family.iter().all(|pid| !process_alive(*pid)), "{shell:?}");
    }
}

#[test]
fn a_step_that_ends_leaves_windowed_programs_open_and_attached_ones_close() {
    for shell in StepShell::ALL {
        let lab = Lab::new();
        let started = Instant::now();
        let mut watch = lab.run(shell, &probe::line(shell, "leave"));
        assert_eq!(watch.outcome(), Outcome::Succeeded, "{shell:?}");
        assert!(started.elapsed() < PATIENCE, "{shell:?}");
        let (attached, windowed) = (lab.pid("attached"), lab.pid("windowed"));
        let ended = Instant::now();
        while process_alive(attached) {
            assert!(ended.elapsed() < CONSOLE_CLOSES, "{shell:?}");
            thread::sleep(Duration::from_millis(50));
        }
        thread::sleep(Duration::from_secs(1));
        let survives = process_alive(windowed);
        end(windowed);
        assert!(survives, "{shell:?} closed a program with its own window");
    }
}

#[test]
fn stop_ends_the_programs_of_the_running_step_and_not_those_an_earlier_one_left_open() {
    for shell in StepShell::ALL {
        let lab = Lab::new();
        let leave = probe::line(shell, "leave");
        let stay = probe::line(shell, "stay second");
        let mut watch =
            Watch::start(lab.spec(shell, &[(&leave, Policy::Stop), (&stay, Policy::Stop)]));
        let (second, windowed) = (lab.pid("second"), lab.pid("windowed"));
        watch.handle.stop();
        let outcome = watch.outcome();
        let left = [second, windowed].map(process_alive);
        end(windowed);
        assert_eq!(outcome, Outcome::Stopped { step: 1 }, "{shell:?}");
        assert_eq!(left, [false, true], "{shell:?}");
    }
}

#[test]
fn modes_a_step_leaves_on_do_not_reach_the_next_one() {
    for shell in StepShell::ALL {
        let lab = Lab::new();
        let mut watch = Watch::start(lab.spec(
            shell,
            &[
                (&probe::line(shell, "modes"), Policy::Stop),
                (&probe::line(shell, "wait go"), Policy::Stop),
            ],
        ));
        watch.wait_state(running(1));
        wait_until("the second step never started", || {
            lab.file("waits").exists()
        });
        let modes = watch.handle.terminal().lock().modes();
        fs::write(lab.file("go"), "").unwrap();
        assert!(!modes.alt_screen && !modes.bracketed_paste && !modes.app_cursor);
        assert_eq!(modes.mouse, Default::default());
        assert_eq!(watch.outcome(), Outcome::Succeeded);
        let kept = lines(&watch.blocks()[0]);
        assert!(
            kept.iter().any(|line| line == "kept"),
            "{shell:?}: {kept:?}"
        );
    }
}

#[test]
fn a_missing_folder_or_shell_fails_the_run_with_a_message() {
    let lab = Lab::new();
    let mut spec = lab.spec(
        StepShell::CommandPrompt,
        &[("echo x", Policy::Stop), ("echo y", Policy::Stop)],
    );
    spec.cwd = lab.file("gone");
    let mut watch = Watch::start(spec);
    let Outcome::CouldNotStart { step: 0, reason } = watch.outcome() else {
        panic!("{:?}", watch.notices.last());
    };
    assert!(reason.contains("gone"), "{reason}");
    assert_eq!(
        summary(&watch),
        [
            (0, 0, None, StepState::Failed),
            (1, 0, None, StepState::NotRun)
        ]
    );
    let missing = Path::new(r"C:\no-such-folder\pwsh.exe");
    let mut spec = lab.spec(StepShell::PowerShell, &[("echo x", Policy::Stop)]);
    spec.shell = missing.to_path_buf();
    let mut watch = Watch::start(spec);
    let Outcome::CouldNotStart { step: 0, reason } = watch.outcome() else {
        panic!("{:?}", watch.notices.last());
    };
    assert!(reason.starts_with(&*missing.to_string_lossy()), "{reason}");
}

#[test]
fn a_capture_notice_opens_the_first_block_only() {
    let lab = Lab::new();
    let mut spec = lab.spec(
        StepShell::CommandPrompt,
        &[("echo a", Policy::Stop), ("echo b", Policy::Stop)],
    );
    spec.notice = Some("Using Rustle's own environment".to_string());
    let mut watch = Watch::start(spec);
    assert_eq!(watch.outcome(), Outcome::Succeeded);
    let blocks = watch.blocks();
    assert_eq!(lines(&blocks[0]), ["Using Rustle's own environment", "a"]);
    assert_eq!(lines(&blocks[1]), ["b"]);
}

#[test]
fn output_is_reported_while_a_step_runs() {
    let lab = Lab::new();
    let mut watch = lab.run(
        StepShell::PowerShell,
        &probe::line(StepShell::PowerShell, "tick"),
    );
    watch.wait(|notice| matches!(notice, RunNotice::Output));
    wait_until("ticks never came", || watch.live_count("tick") >= 3);
    watch.handle.stop();
    watch.outcome();
}
