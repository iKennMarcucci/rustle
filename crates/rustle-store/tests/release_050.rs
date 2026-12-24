#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rustle_jobs::{
    EnvVar, Every, Job, JobStore, JobUid, Mode, Outcome, Policy, RunStatus, RunUid, Schedule,
    SkipReason, Step, StepShell, StepState, Unit, Variable,
};
use rustle_remote::{Auth, Host, HostStore, HostUid};
use rustle_session::{SessionState, SessionStore, SessionUid};
use rustle_store::SqliteStore;
use rustle_term::decode_block;

const STORE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/release-0.5.0");

static NEXT_ROOT: AtomicUsize = AtomicUsize::new(0);

struct Root(PathBuf);

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn jobs() -> [Job; 2] {
    [
        Job {
            uid: JobUid::from_bytes([1; 16]),
            name: "Despliegue ✓".to_string(),
            description: "Builds and ships".to_string(),
            shell: None,
            steps: vec![
                Step::new("make build"),
                Step {
                    command: "deploy {{target}} --token \"{{token}}\" \\{{literal}}".to_string(),
                    policy: Policy::Retry(3),
                },
                Step {
                    command: "notify".to_string(),
                    policy: Policy::Continue,
                },
            ],
            variables: vec![
                Variable {
                    name: "target".to_string(),
                    default: Some("prod".to_string()),
                    secret: false,
                    stored: false,
                    last: Some("staging".to_string()),
                },
                Variable {
                    name: "token".to_string(),
                    default: None,
                    secret: true,
                    stored: true,
                    last: None,
                },
            ],
            env: vec![
                EnvVar {
                    name: "RUST_LOG".to_string(),
                    value: "debug".to_string(),
                },
                EnvVar {
                    name: "AUTH".to_string(),
                    value: "Bearer {{token}}".to_string(),
                },
            ],
            cwd: "~/code/{{target}}".to_string(),
            mode: Mode::Background,
            schedule: Schedule::Every(Every {
                amount: 15,
                unit: Unit::Minutes,
                anchor_ms: 1234,
            }),
            created_ms: 10,
            updated_ms: 20,
        },
        Job {
            uid: JobUid::from_bytes([2; 16]),
            name: "Night".to_string(),
            description: String::new(),
            shell: None,
            steps: vec![Step::new("date")],
            variables: Vec::new(),
            env: Vec::new(),
            cwd: "/srv".to_string(),
            mode: Mode::Visible,
            schedule: Schedule::Cron("30 2 * * 1-5".to_string()),
            created_ms: 30,
            updated_ms: 30,
        },
    ]
}

fn hosts() -> [Host; 2] {
    let bastion = HostUid::from_bytes([3; 16]);
    [
        Host {
            uid: bastion,
            name: "Bastion".to_string(),
            address: "bastion.example".to_string(),
            user: String::new(),
            port: None,
            auth: Auth::Agent,
            identity: String::new(),
            jump: None,
            save_output: false,
            created_ms: 1,
            updated_ms: 2,
        },
        Host {
            uid: HostUid::from_bytes([4; 16]),
            name: "Producción".to_string(),
            address: "10.0.0.4".to_string(),
            user: "deploy".to_string(),
            port: Some(2222),
            auth: Auth::Password,
            identity: "~/.ssh/work".to_string(),
            jump: Some(bastion),
            save_output: true,
            created_ms: 3,
            updated_ms: 4,
        },
    ]
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn opened() -> (Root, SqliteStore) {
    let root = Root(std::env::temp_dir().join(format!(
        "rustle-store-050-{}-{}",
        std::process::id(),
        NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
    )));
    let _ = fs::remove_dir_all(&root.0);
    copy(Path::new(STORE), &root.0);
    let store = SqliteStore::open(&root.0).unwrap();
    (root, store)
}

fn assert_sessions(store: &SqliteStore) {
    let sessions = store.sessions().unwrap();
    assert_eq!(sessions.len(), 2);
    let work = store
        .load(&SessionUid::from_bytes([5; 16]))
        .unwrap()
        .unwrap();
    assert_eq!(work.summary.title, "QZXMARKERQZX title 5");
    assert_eq!(work.summary.custom_title.as_deref(), Some("Trabajo ñ"));
    assert!(work.summary.pinned);
    assert_eq!(work.summary.state, SessionState::Open);
    assert_eq!(work.panes.len(), 1);
    assert_eq!(work.panes[0].cwd, "/tmp/QZXMARKERQZX");
    assert_eq!(work.panes[0].shell, "zsh");
    for (index, (record, output)) in work.commands.iter().enumerate() {
        assert_eq!(record.text, format!("echo QZXMARKERQZX {index}"));
        assert_eq!(record.cwd, "/tmp/QZXMARKERQZX");
        assert_eq!(record.exit, Some(0));
        let block = decode_block(output).unwrap();
        assert_eq!(block.info.command, record.text);
        let lines: Vec<&str> = block.lines.iter().map(|line| line.text()).collect();
        assert_eq!(lines, [format!("QZXMARKERQZX output {index}")]);
    }
    assert_eq!(work.commands.len(), 3);
    let old = store
        .load(&SessionUid::from_bytes([6; 16]))
        .unwrap()
        .unwrap();
    assert_eq!(old.summary.state, SessionState::Closed);
    assert_eq!(old.commands.len(), 1);
}

fn assert_runs(store: &SqliteStore) {
    let runs = store.runs(&JobUid::from_bytes([1; 16])).unwrap();
    let states: Vec<RunStatus> = runs.iter().map(|run| run.status.clone()).collect();
    assert_eq!(
        states,
        [
            RunStatus::Skipped {
                reason: SkipReason::Asleep,
                count: 4,
            },
            RunStatus::Finished(Outcome::Failed { step: 1 }),
        ]
    );
    let run = store.run(&RunUid::from_bytes([7; 16])).unwrap().unwrap();
    assert_eq!(run.steps.len(), 2);
    assert_eq!(run.steps[0].0.result.state, StepState::Ok);
    assert_eq!(run.steps[0].1, b"output of make");
    assert_eq!(run.steps[1].0.result.exit, Some(2));
    assert_eq!(run.steps[1].1, b"output of deploy");
}

#[test]
fn a_store_of_050_opens_with_everything_it_had() {
    let (_root, store) = opened();
    assert_eq!(store.jobs().unwrap(), jobs());
    assert_eq!(store.hosts().unwrap(), hosts());
    assert_sessions(&store);
    assert_runs(&store);
}

#[test]
fn choosing_a_shell_in_a_store_of_050_changes_nothing_else() {
    let (root, mut store) = opened();
    let [mut first, second] = jobs();
    first.shell = Some(StepShell::GitBash);
    store.save(&first).unwrap();
    drop(store);
    let mut store = SqliteStore::open(&root.0).unwrap();
    assert_eq!(store.jobs().unwrap(), [first.clone(), second.clone()]);
    assert_eq!(store.hosts().unwrap(), hosts());
    assert_sessions(&store);
    assert_runs(&store);
    first.shell = None;
    store.save(&first).unwrap();
    assert_eq!(store.jobs().unwrap(), [first.clone(), second.clone()]);
    first.shell = Some(StepShell::PowerShell);
    store.save(&first).unwrap();
    JobStore::delete(&mut store, &first.uid).unwrap();
    assert_eq!(store.jobs().unwrap(), [second]);
}
