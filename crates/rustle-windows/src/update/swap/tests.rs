use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::process::{Child, Command};
use std::thread;
use std::time::Duration;

use rustle_update::Verifier;

use super::super::program::tests::stamp;
use super::super::tests::{FILES, Scratch};
use super::super::{HELPER, Verify};
use super::*;

const STOP: &str = "RUSTLE_SWAP_STOP";
const LATE: &str = "RUSTLE_SWAP_LATE";
const STOPPED: &str = "stopped here";
const NEVER: usize = usize::MAX;
const SHARE_READ: u32 = 1;
const OLD_CONSOLE: &str = "1.25.7";
const NEW_CONSOLE: &str = "1.26.1";
const FROM: &str = "0.6.0";
const TO: &str = "0.6.1";

type Listing = BTreeMap<String, String>;

struct Copy {
    scratch: Scratch,
    installed: PathBuf,
    staging: PathBuf,
}

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn installer(running: &str) -> Install {
    Install {
        running: version(running),
        console: Some(if running == TO {
            NEW_CONSOLE
        } else {
            OLD_CONSOLE
        }),
        environment: Vec::new,
    }
}

impl Copy {
    fn new(name: &str) -> Self {
        let scratch = Scratch::new(name);
        let installed = scratch.0.join("installed");
        for file in FILES {
            let file = file.replace(NEW_CONSOLE, OLD_CONSOLE);
            scratch.write(&format!("installed/{file}"), format!("{FROM} {file}"));
        }
        let program = std::env::current_exe().unwrap();
        fs::copy(program, installed.join(PROGRAM)).unwrap();
        let staging = installed.join(".update");
        scratch.release(&staging, TO);
        Self {
            scratch,
            installed,
            staging,
        }
    }

    fn listing(&self) -> Listing {
        let mut found = self.scratch.digests("installed");
        found.retain(|name, _| !name.starts_with(".update/"));
        found
    }

    fn updated(&self, before: &Listing) -> Listing {
        let mut expected = before.clone();
        let new = self.scratch.digests("installed/.update/new");
        assert_eq!(new.len(), FILES.len());
        expected.extend(new);
        expected
    }

    fn swap(&self, running: &str) -> Result<(), Problem> {
        installer(running).swap(&self.staging, &self.installed)
    }

    fn settle(&self, running: &str) -> Option<Problem> {
        installer(running).settle(&self.staging, &self.installed)
    }

    fn waiting(&self) -> Option<Version> {
        let pin = include_str!("../../../../../packaging/signing-certificate.sha1").trim_ascii();
        Verify::new(pin, Path::new(""))
            .unwrap()
            .staged(&self.staging)
    }

    fn run_until(&self, forward: usize, backward: usize) -> Child {
        let mut child = Command::new(self.installed.join(PROGRAM))
            .args(["--exact", "--nocapture"])
            .arg("update::swap::tests::a_copy_that_stops_half_way")
            .env(STOP, format!("{forward} {backward}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let said = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
            .any(|line| line.contains(STOPPED));
        assert!(said, "{forward} {backward}");
        child
    }

    fn stop_after(&self, forward: usize, backward: usize) {
        let mut child = self.run_until(forward, backward);
        child.kill().unwrap();
        child.wait().unwrap();
    }

    fn starts_as(&self) -> &'static str {
        if fs::read(self.installed.join(PROGRAM)).unwrap() == format!("{TO} {PROGRAM}").as_bytes() {
            TO
        } else {
            FROM
        }
    }

    fn hold(&self, name: &str) -> File {
        OpenOptions::new()
            .read(true)
            .share_mode(SHARE_READ)
            .open(self.installed.join(name))
            .unwrap()
    }

    fn steps(&self) -> usize {
        let files = FILES
            .iter()
            .map(|name| (is_console(name), name.to_string()))
            .collect();
        let journal = Journal {
            from: version(FROM),
            to: version(TO),
            files,
        };
        let place = Place {
            staging: &self.staging,
            installed: &self.installed,
        };
        place.forward(&journal).len()
    }
}

#[test]
fn a_copy_that_stops_half_way() {
    let Ok(plan) = std::env::var(STOP) else {
        return;
    };
    let (forward, backward) = plan.split_once(' ').unwrap();
    let program = std::env::current_exe().unwrap();
    let installed = program.parent().unwrap();
    let place = Place {
        staging: &installed.join(".update"),
        installed,
    };
    let journal = place.begin(&version(FROM)).unwrap();
    let forward: usize = forward.parse().unwrap();
    for step in place.forward(&journal).iter().take(forward) {
        step.run().unwrap();
    }
    let backward: usize = backward.parse().unwrap();
    if backward != NEVER {
        for step in place.backward(&journal).iter().flatten().take(backward) {
            step.run().unwrap();
        }
    }
    println!("{STOPPED}");
    loop {
        thread::park();
    }
}

#[test]
fn a_running_program_is_swapped_and_its_leftovers_go_at_the_next_start() {
    let copy = Copy::new("running");
    let before = copy.listing();
    let expected = copy.updated(&before);
    let mut running = copy.run_until(0, NEVER);
    fs::remove_file(copy.staging.join(JOURNAL)).unwrap();
    assert_eq!(copy.swap(FROM), Ok(()));
    assert_eq!(copy.listing(), expected);
    assert!(running.try_wait().unwrap().is_none());
    installer(FROM).discard(&copy.staging);
    assert_eq!(
        copy.scratch.list("installed/.update"),
        ["old/rustle.exe"],
        "only what runs is left"
    );
    assert_eq!(copy.settle(TO), None);
    assert!(copy.staging.join("old").join(PROGRAM).exists());
    running.kill().unwrap();
    running.wait().unwrap();
    assert_eq!(copy.settle(TO), None);
    installer(TO).discard(&copy.staging);
    assert!(!copy.staging.exists());
    let mut clean = expected;
    clean.retain(|name, _| !name.contains(OLD_CONSOLE));
    assert_eq!(copy.listing(), clean);
    assert_eq!(clean.len(), FILES.len());
}

#[test]
fn a_swap_stopped_after_any_step_is_whole_again_at_the_next_start() {
    let steps = Copy::new("count").steps();
    assert_eq!(steps, 7 * 3 + 2 * 2);
    let mut finished = 0;
    for stop in 0..=steps {
        let copy = Copy::new("stopped");
        let before = copy.listing();
        let mut expected = copy.updated(&before);
        copy.stop_after(stop, NEVER);
        let running = copy.starts_as();
        assert_eq!(copy.settle(running), None, "{stop}");
        if running == TO {
            finished += 1;
            expected.retain(|name, _| !name.contains(OLD_CONSOLE));
            assert_eq!(copy.listing(), expected, "{stop}");
        } else {
            assert_eq!(copy.listing(), before, "{stop}");
            assert_eq!(copy.waiting(), Some(version(TO)), "{stop}");
            assert_eq!(copy.swap(FROM), Ok(()), "{stop}");
            assert_eq!(copy.listing(), expected, "{stop}");
        }
        assert!(!copy.staging.join(JOURNAL).exists());
    }
    assert_eq!(finished, 1);
}

#[test]
fn an_undo_that_is_stopped_too_goes_on_at_the_next_start() {
    let steps = Copy::new("count").steps();
    for forward in [1, steps / 2, steps - 1] {
        for backward in 0..=2 * FILES.len() {
            let copy = Copy::new("undo");
            let before = copy.listing();
            copy.stop_after(forward, backward);
            assert_eq!(copy.settle(FROM), None, "{forward} {backward}");
            assert_eq!(copy.listing(), before, "{forward} {backward}");
            assert_eq!(copy.waiting(), Some(version(TO)));
        }
    }
}

#[test]
fn a_file_held_by_another_program_calls_the_swap_off_and_is_told_once() {
    let copy = Copy::new("held");
    let before = copy.listing();
    let expected = copy.updated(&before);
    for name in [FILES[0], FILES[4], HELPER, PROGRAM] {
        let held = copy.hold(name);
        let started = Instant::now();
        assert_eq!(copy.swap(FROM), Err(Problem::FilesInUse), "{name}");
        assert!(started.elapsed() < 3 * PATIENCE, "{name}");
        assert_eq!(copy.listing(), before, "{name}");
        assert_eq!(copy.settle(FROM), Some(Problem::FilesInUse), "{name}");
        assert_eq!(copy.settle(FROM), None, "{name}");
        assert_eq!(copy.waiting(), Some(version(TO)), "{name}");
        drop(held);
    }
    let held = copy.hold(HELPER);
    let letting_go = thread::spawn(move || {
        thread::sleep(Duration::from_millis(500));
        drop(held);
    });
    assert_eq!(copy.swap(FROM), Ok(()));
    letting_go.join().unwrap();
    assert_eq!(copy.listing(), expected);
}

#[test]
fn a_file_held_while_the_old_ones_come_back_is_put_back_once_it_is_free() {
    let copy = Copy::new("late");
    let before = copy.listing();
    copy.stop_after(copy.steps() - 1, NEVER);
    let held = copy.hold(HELPER);
    assert_eq!(copy.settle(FROM), Some(Problem::FilesInUse));
    let mut others = copy.listing();
    assert_ne!(others.insert(HELPER.into(), before[HELPER].clone()), None);
    assert_ne!(copy.listing(), before);
    assert_eq!(others, before);
    drop(held);
    assert_eq!(copy.settle(FROM), None);
    assert_eq!(copy.listing(), before);
    assert_eq!(copy.waiting(), Some(version(TO)));
}

#[test]
fn a_file_nobody_else_may_open_is_told_once_too() {
    let copy = Copy::new("closed");
    let before = copy.listing();
    let held = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(copy.installed.join(HELPER))
        .unwrap();
    assert_eq!(copy.swap(FROM), Err(Problem::FilesInUse));
    assert_eq!(copy.settle(FROM), Some(Problem::FilesInUse));
    drop(held);
    assert_eq!(copy.settle(FROM), None);
    assert_eq!(copy.listing(), before);
    assert_eq!(copy.waiting(), Some(version(TO)));
}

#[test]
fn an_undo_that_fails_too_is_told_by_the_next_start_alone() {
    let copy = Copy::new("told");
    let before = copy.listing();
    copy.stop_after(copy.steps() - 1, NEVER);
    let held = copy.hold(HELPER);
    assert_eq!(copy.swap(FROM), Err(Problem::FilesInUse));
    assert!(copy.staging.join(JOURNAL).exists());
    assert_eq!(copy.settle(FROM), Some(Problem::FilesInUse));
    drop(held);
    assert_eq!(copy.settle(FROM), None);
    assert_eq!(copy.listing(), before);
}

#[test]
fn a_copy_loaded_before_the_swap_touches_nothing_and_gives_way_to_the_new_version() {
    let copy = Copy::new("loaded");
    let (old, new) = (
        copy.installed.join(PROGRAM),
        new_folder(&copy.staging).join(PROGRAM),
    );
    fs::copy(&old, &new).unwrap();
    stamp(&old, FROM);
    stamp(&new, TO);
    Release::record(&copy.staging, version(TO), &FILES.map(str::to_string)).unwrap();
    let mut late = Command::new(&old)
        .args(["--exact", "--nocapture"])
        .arg("update::swap::tests::a_copy_that_starts_late")
        .env(LATE, "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut orders = late.stdin.take().unwrap();
    let mut said = BufReader::new(late.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok);
    assert!(said.any(|line| line.contains(STOPPED)));
    assert_eq!(copy.swap(FROM), Ok(()));
    let after = copy.scratch.digests("installed");
    assert!(after.contains_key(&format!("{CONSOLE_FOLDER}/{NEW_CONSOLE}/conpty.dll")));
    writeln!(orders).unwrap();
    assert!(said.any(|line| line.contains(STOPPED)));
    assert_eq!(copy.scratch.digests("installed"), after);
    writeln!(orders).unwrap();
    assert!(late.wait().unwrap().success());
    let proof = copy.scratch.0.join(TO);
    let deadline = Instant::now() + 20 * PATIENCE;
    while !proof.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(proof.exists(), "the new version did not start");
    assert_eq!(copy.settle(TO), None);
    assert!(
        !copy
            .listing()
            .contains_key(&format!("{CONSOLE_FOLDER}/{OLD_CONSOLE}/conpty.dll"))
    );
}

#[test]
fn a_copy_that_starts_late() {
    if std::env::var_os(LATE).is_none() {
        return;
    }
    let program = std::env::current_exe().unwrap();
    let installed = program.parent().unwrap();
    let staging = installed.join(".update");
    let running = version_of(&program).unwrap().to_string();
    let copy = Install {
        environment: || std::env::vars().collect(),
        ..installer(&running)
    };
    if running == TO {
        assert!(!copy.gives_way(|| panic!("this is the installed version")));
        fs::write(installed.with_file_name(TO), "").unwrap();
        return;
    }
    let wait = || {
        println!("{STOPPED}");
        std::io::stdin().read_line(&mut String::new()).unwrap();
    };
    wait();
    assert_eq!(copy.settle(&staging, installed), None);
    assert_eq!(copy.swap(&staging, installed), Err(Problem::InstallFailed));
    wait();
    let mut has_left = false;
    assert!(copy.gives_way(|| has_left = true));
    assert!(has_left);
}

#[test]
fn a_new_swap_waits_for_the_old_files_of_an_unfinished_one() {
    let copy = Copy::new("unfinished");
    let before = copy.listing();
    let updated = copy.updated(&before);
    copy.stop_after(copy.steps() - 1, NEVER);
    let held = copy.hold(HELPER);
    assert_eq!(copy.swap(FROM), Err(Problem::FilesInUse));
    drop(held);
    assert_eq!(copy.settle(FROM), Some(Problem::FilesInUse));
    assert_eq!(copy.listing(), before);
    assert_eq!(copy.swap(FROM), Ok(()));
    assert_eq!(copy.listing(), updated);
}

#[test]
fn a_discarded_update_leaves_the_old_files_of_an_unfinished_swap() {
    let copy = Copy::new("discarded");
    let before = copy.listing();
    copy.stop_after(copy.steps() - 1, NEVER);
    installer(FROM).discard(&copy.staging);
    assert_eq!(copy.waiting(), None);
    assert_ne!(copy.listing(), before);
    assert_eq!(copy.settle(FROM), None);
    assert_eq!(copy.listing(), before);
    installer(FROM).discard(&copy.staging);
    assert!(!copy.staging.exists());
}

#[test]
fn everything_where_updates_wait_may_go_once_the_old_files_are_back() {
    let copy = Copy::new("whole");
    let before = copy.listing();
    let make_whole = || installer(FROM).make_whole(&copy.staging, &copy.installed);
    assert!(make_whole().is_ok());
    assert_eq!(copy.waiting(), Some(version(TO)));
    copy.stop_after(copy.steps() - 1, NEVER);
    assert_ne!(copy.listing(), before);
    let held = copy.hold(HELPER);
    assert!(make_whole().is_err());
    assert!(copy.staging.join(JOURNAL).exists());
    assert!(copy.staging.join(OLD).join(HELPER).exists());
    assert_eq!(copy.waiting(), None);
    drop(held);
    assert!(make_whole().is_ok());
    clear(&copy.staging);
    assert!(!copy.staging.exists());
    assert_eq!(copy.listing(), before);
}

#[test]
fn a_release_that_changed_while_it_waited_is_not_installed() {
    let copy = Copy::new("changed");
    let before = copy.listing();
    let helper = new_folder(&copy.staging).join(HELPER);
    fs::write(&helper, "other").unwrap();
    assert_eq!(copy.swap(FROM), Err(Problem::InstallFailed));
    fs::remove_file(&helper).unwrap();
    assert_eq!(copy.swap(FROM), Err(Problem::InstallFailed));
    assert_eq!(copy.listing(), before);
    assert_eq!(copy.settle(FROM), Some(Problem::InstallFailed));
    installer(FROM).discard(&copy.staging);
    assert_eq!(copy.swap(FROM), Err(Problem::InstallFailed));
    assert_eq!(copy.listing(), before);
}

#[test]
fn a_journal_of_another_version_or_a_damaged_one_changes_nothing() {
    let copy = Copy::new("journal");
    let before = copy.listing();
    copy.stop_after(0, NEVER);
    let old = copy.staging.join(OLD).join(HELPER);
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    for text in [
        "0.5.0\n0.5.1\n=rustle-helper.exe\n",
        "0.6.0\n",
        "",
        "0.6.0\nnext\n",
    ] {
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        fs::write(&old, "older").unwrap();
        fs::write(copy.staging.join(JOURNAL), text).unwrap();
        assert_eq!(copy.settle(FROM), None);
        assert_eq!(copy.listing(), before, "{text:?}");
        assert!(!copy.staging.join(JOURNAL).exists());
        assert!(!old.exists());
    }
}

#[test]
fn a_console_host_in_use_stays_until_it_ends() {
    let copy = Copy::new("console");
    let name = format!("{CONSOLE_FOLDER}/{NEW_CONSOLE}/OpenConsole.exe");
    let host = copy.scratch.write(&format!("installed/{name}"), "");
    fs::copy(std::env::current_exe().unwrap(), &host).unwrap();
    let staging = &copy.staging;
    let mut running = Command::new(&host)
        .args(["--exact", "--nocapture"])
        .arg("update::swap::tests::a_console_that_runs")
        .env(STOP, "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let said = BufReader::new(running.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
        .any(|line| line.contains(STOPPED));
    assert!(said);
    let before = copy.listing();
    assert_eq!(copy.settle(FROM), None);
    assert_eq!(copy.listing(), before);
    running.kill().unwrap();
    running.wait().unwrap();
    assert_eq!(copy.settle(FROM), None);
    assert!(!host.exists() && !host.parent().unwrap().exists());
    assert!(!staging.join(OLD).exists());
    assert_eq!(copy.listing().len(), FILES.len());
}

#[test]
fn a_console_that_runs() {
    if std::env::var_os(STOP).is_some() {
        println!("{STOPPED}");
        loop {
            thread::park();
        }
    }
}

#[test]
fn the_console_host_this_program_uses_is_the_one_kept() {
    let version = console_version().unwrap();
    assert!(version.split('.').count() == 3, "{version}");
}
