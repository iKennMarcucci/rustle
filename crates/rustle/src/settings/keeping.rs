use std::fs;
use std::path::PathBuf;

use futures::executor::block_on;
use rustle_core::config::ConfigFile;
use rustle_core::settings::SettingKey;
use rustle_jobs::{
    Job, JobStore, JobUid, Mode, NewRun, Outcome, RunRetention, RunUid, Schedule, Step, Trigger,
};
use rustle_session::{
    Library, NewSession, Redactor, Retention, SessionChange, SessionState, SessionUid,
};
use rustle_store::SqliteStore;

use super::*;
use crate::recorder::{Recorder, now_ms};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const AGES: [u8; 3] = [60, 45, 10];
const JOB: [u8; 16] = [1; 16];
const SYNTAX_ERROR: &str = "[limits.sessions]\ndays = 365\n[font\nsize = 14\n";

struct Home {
    root: PathBuf,
    dirs: AppDirs,
}

struct Running {
    center: SettingsCenter,
    recorder: Recorder,
}

impl Home {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("rustle-keeping-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dirs = AppDirs::macos(&root);
        fs::create_dir_all(&dirs.config).unwrap();
        let store = SqliteStore::open(&dirs.state).unwrap();
        let mut library = Library::new(store, Redactor::default(), Retention::default());
        library.store_mut().save(&job()).unwrap();
        for age in AGES {
            add(&mut library, age);
        }
        Self { root, dirs }
    }

    fn file(&self) -> PathBuf {
        disk_config(&self.dirs).path(&ConfigFile::Settings)
    }

    fn write(&self, text: &str) {
        fs::write(self.file(), text).unwrap();
    }

    fn start(&self) -> Running {
        let center = SettingsCenter::load(&self.dirs);
        let (recorder, opened) = Recorder::start(
            self.dirs.state.clone(),
            limits::redactor(center.settings()),
            limits::session_retention(&center.limits()),
        );
        assert_eq!(block_on(opened), Ok(Ok(())));
        let running = Running { center, recorder };
        running.end_job();
        running
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Running {
    fn end_job(&self) {
        let retention = RunRetention::from_limits(&self.center.limits().jobs);
        self.recorder.write(move |library| {
            library.store_mut().trim_runs(now_ms(), &retention).unwrap();
            Ok(())
        });
    }

    fn grow(&self) {
        self.recorder
            .write(|library| library.enforce(now_ms()).map(|_| ()));
    }

    fn apply(&self, changes: &[SettingChange]) {
        let touched = limits::storage_change(changes);
        if touched.sessions {
            let retention = limits::session_retention(&self.center.limits());
            self.recorder.write(move |library| {
                library.set_retention(retention);
                Ok(())
            });
            self.grow();
        }
        if touched.runs {
            self.end_job();
        }
    }

    fn reread(&mut self) {
        let stamp = self.center.repo.stamp();
        assert!(self.center.book.is_stale(&stamp));
        let refresh = self.center.book.refresh(self.center.repo.load(), stamp);
        self.apply(&refresh.changes);
    }

    fn choose(&mut self, change: SettingChange) -> Result<Stamp, StoreError> {
        assert!(self.center.book.begin(&change));
        self.apply(std::slice::from_ref(&change));
        let outcome = write_change(self.center.repo.as_ref(), &change);
        if let Some(again) = self.center.book.finish(&change, outcome.clone()) {
            self.apply(&[again]);
        }
        outcome
    }

    fn kept(&self) -> (Vec<u8>, Vec<u8>) {
        block_on(self.recorder.query(|library| {
            let mut sessions: Vec<u8> = library
                .list()
                .unwrap()
                .iter()
                .map(|session| session.display_title().parse().unwrap())
                .collect();
            sessions.sort_by_key(|age| std::cmp::Reverse(*age));
            let runs = library.store().runs(&JobUid::from_bytes(JOB)).unwrap();
            let is_kept = |age: &u8| runs.iter().any(|run| run.uid == run_uid(*age));
            (sessions, AGES.into_iter().filter(is_kept).collect())
        }))
        .unwrap()
    }

    fn keeps(&self, sessions: &[u8], runs: &[u8]) {
        self.grow();
        self.end_job();
        assert_eq!(self.kept(), (sessions.to_vec(), runs.to_vec()));
    }

    fn stop(self) {
        block_on(self.recorder.stop()).unwrap();
    }
}

fn run_uid(age: u8) -> RunUid {
    RunUid::from_bytes([age; 16])
}

fn job() -> Job {
    Job {
        uid: JobUid::from_bytes(JOB),
        name: "build".into(),
        description: String::new(),
        shell: None,
        steps: vec![Step::new("make")],
        variables: Vec::new(),
        env: Vec::new(),
        cwd: "~".into(),
        mode: Mode::Background,
        schedule: Schedule::Off,
        created_ms: 0,
        updated_ms: 0,
    }
}

fn add(library: &mut Library<SqliteStore>, age: u8) {
    let then = now_ms() - i64::from(age) * DAY_MS;
    let uid = SessionUid::from_bytes([age; 16]);
    let session = NewSession {
        uid,
        title: "zsh".into(),
        layout: "1".into(),
        created_ms: then,
        host: None,
    };
    library.open(session).unwrap();
    library.rename(&uid, Some(&age.to_string())).unwrap();
    library.set_state(&uid, SessionState::Closed, then).unwrap();
    library
        .update(&uid, SessionChange::LastActive(then))
        .unwrap();
    let run = NewRun {
        uid: run_uid(age),
        job: JobUid::from_bytes(JOB),
        trigger: Trigger::Manual,
        started_ms: then,
    };
    let store = library.store_mut();
    store.start_run(&run).unwrap();
    store
        .finish_run(&run.uid, &Outcome::Succeeded, then + 1)
        .unwrap();
}

fn days(sessions: u32, jobs: u32) -> String {
    format!("[limits.sessions]\ndays = {sessions}\n[limits.jobs]\ndays = {jobs}\n")
}

fn nothing_goes_until_the_file_is_right(home: &Home, repair: impl Fn(&str)) {
    let mut running = home.start();
    assert!(!running.center.is_usable());
    running.keeps(&AGES, &AGES);
    repair(&days(365, 50));
    running.reread();
    running.keeps(&AGES, &[45, 10]);
    home.write(&days(50, 365));
    running.reread();
    running.keeps(&[45, 10], &[45, 10]);
    running.stop();
}

#[test]
fn a_file_with_a_syntax_error_deletes_nothing_until_it_is_right() {
    let home = Home::new("syntax");
    home.write(SYNTAX_ERROR);
    nothing_goes_until_the_file_is_right(&home, |text| home.write(text));
}

#[test]
fn a_file_that_cannot_be_read_deletes_nothing_until_it_is_right() {
    let home = Home::new("unreadable");
    fs::create_dir(home.file()).unwrap();
    nothing_goes_until_the_file_is_right(&home, |text| {
        fs::remove_dir(home.file()).unwrap();
        home.write(text);
    });
}

#[test]
fn a_refused_limit_deletes_nothing_while_the_good_ones_beside_it_do() {
    let home = Home::new("refused");
    home.write(
        "[limits.sessions]\ndays = 400\ncount = 2\n[limits.jobs]\ndays = \"365\"\nruns_per_job = 2\n",
    );
    let mut running = home.start();
    assert!(running.center.is_usable());
    running.keeps(&[45, 10], &[45, 10]);
    home.write(&days(365, 30));
    running.reread();
    running.keeps(&[45, 10], &[10]);
    home.write(&days(30, 30));
    running.reread();
    running.keeps(&[10], &[10]);
    running.stop();
}

#[test]
fn a_table_of_limits_that_is_refused_deletes_nothing_of_its_kind() {
    let home = Home::new("table");
    home.write("[[limits.sessions]]\ndays = 365\n");
    let running = home.start();
    running.keeps(&AGES, &[10]);
    running.stop();
}

#[test]
fn an_unknown_key_beside_the_limits_leaves_them_acting() {
    let home = Home::new("beside");
    home.write(&format!("{}keep = 1\n", days(365, 30)));
    let mut running = home.start();
    running.keeps(&AGES, &[10]);
    assert!(running.choose(SettingChange::SessionDays(30)).is_ok());
    running.keeps(&[10], &[10]);
    running.stop();
    let running = home.start();
    assert_eq!(running.center.limits(), running.center.settings().limits);
    running.stop();
}

#[test]
fn the_defaults_act_again_once_a_repaired_file_names_no_limit() {
    let home = Home::new("defaults");
    home.write(SYNTAX_ERROR);
    let mut running = home.start();
    running.keeps(&AGES, &AGES);
    home.write("[font]\nsize = 14\n");
    running.reread();
    assert_eq!(running.kept(), (vec![10], vec![10]));
    running.stop();
}

#[test]
fn a_valid_file_and_no_file_delete_at_the_start_as_before() {
    let home = Home::new("valid");
    home.write(&days(50, 50));
    let running = home.start();
    assert_eq!(running.kept(), (vec![45, 10], vec![45, 10]));
    running.stop();
    fs::remove_file(home.file()).unwrap();
    let running = home.start();
    assert_eq!(running.kept(), (vec![10], vec![10]));
    running.stop();
}

#[test]
fn a_file_broken_while_running_deletes_nothing_and_keeps_the_values_in_use() {
    let home = Home::new("running");
    home.write(&days(50, 50));
    let mut running = home.start();
    running.keeps(&[45, 10], &[45, 10]);
    home.write(SYNTAX_ERROR);
    running.reread();
    assert_eq!(running.center.settings().limits.sessions.days, 50);
    running.recorder.write(|library| {
        add(library, 60);
        Ok(())
    });
    running.keeps(&AGES, &AGES);
    home.write(&days(50, 50));
    running.reread();
    assert_eq!(running.kept(), (vec![45, 10], vec![45, 10]));
    running.stop();
}

#[test]
fn a_limit_chosen_in_settings_acts_only_once_it_is_in_the_file() {
    let home = Home::new("chosen");
    home.write(SYNTAX_ERROR);
    let mut running = home.start();
    let week = SettingChange::SessionDays(7);
    let refused = Err(StoreError::Broken(ConfigFile::Settings));
    assert_eq!(running.choose(week), refused);
    running.keeps(&AGES, &AGES);
    home.write(&days(400, 400));
    running.reread();
    running.keeps(&AGES, &AGES);
    assert!(running.choose(SettingChange::SessionDays(50)).is_ok());
    running.keeps(&[45, 10], &AGES);
    assert_eq!(fs::read_to_string(home.file()).unwrap(), days(50, 400));
    running.stop();
}

#[test]
fn a_file_held_by_another_program_is_read_again_though_it_did_not_change() {
    let files = Arc::new(rustle_config::MemoryFs::new());
    let folder = PathBuf::from("config");
    let disk = DiskConfig::new(PLATFORM, files.clone(), folder.clone(), folder.clone());
    files.put(&folder.join("config.toml"), &days(365, 365));
    files.fail_with(Some(std::io::ErrorKind::PermissionDenied));
    let mut book = SettingsBook::new(SettingsRepo::load(&disk), SettingsRepo::stamp(&disk));
    assert_eq!(book.limits().sessions.days, u32::MAX);
    files.fail_with(None);
    let stamp = SettingsRepo::stamp(&disk);
    assert!(book.is_stale(&stamp));
    let refresh = book.refresh(SettingsRepo::load(&disk), stamp.clone());
    assert_eq!(refresh.changes.len(), 7);
    assert!(refresh.changes.iter().all(|change| {
        SettingKey::is_limit(change.key()) && *change == book.settings().get(change.key())
    }));
    assert_eq!(book.limits(), book.settings().limits);
    assert_eq!(book.limits().sessions.days, 365);
    assert!(!book.is_stale(&stamp));
}
