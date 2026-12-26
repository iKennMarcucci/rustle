#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use support::{Root, fill, uid};

use rustle_jobs::{
    Job, JobStore, JobUid, Mode, NewRun, RunUid, Schedule, Step, StepRecord, StepResult, StepState,
    Trigger,
};
use rustle_store::{INDEX_FILE, SqliteStore, decode_frame, encode_frame, purge, purge_except};

const FRAME_FROM_0_5: [u8; 64] = [
    0x33, 0x00, 0x00, 0x00, 0x8e, 0xd2, 0x9a, 0x06, 0x01, 0xd0, 0x07, 0x00, 0x00, 0x62, 0x76, 0x78,
    0x6e, 0xd0, 0x07, 0x00, 0x00, 0x23, 0x00, 0x00, 0x00, 0xe4, 0x61, 0x62, 0x63, 0x20, 0x38, 0x04,
    0xf0, 0xff, 0xf0, 0xff, 0xf0, 0xff, 0xf0, 0xff, 0xf0, 0xff, 0xf0, 0xff, 0xf0, 0xff, 0xf0, 0x46,
    0xe3, 0x62, 0x63, 0x20, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x62, 0x76, 0x78, 0x24,
];

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn the_store_is_private() {
    let root = Root::new();
    let mut store = SqliteStore::open(&root.0).unwrap();
    fill(&mut store, 1, 3);
    assert_eq!(mode(&root.0), 0o700);
    assert_eq!(mode(&root.0.join(INDEX_FILE)), 0o600);
    let session = store.session_dir(&uid(1));
    assert_eq!(mode(&session), 0o700);
    let segment = session.join("panes/1/seg-000001.bin");
    assert_eq!(mode(&segment), 0o600);
}

#[test]
fn run_output_is_private() {
    let root = Root::new();
    let mut store = SqliteStore::open(&root.0).unwrap();
    let job = JobUid::from_bytes([1; 16]);
    store
        .save(&Job {
            uid: job,
            name: "Build".to_string(),
            description: String::new(),
            shell: None,
            steps: vec![Step::new("make")],
            cwd: "~".to_string(),
            variables: Vec::new(),
            env: Vec::new(),
            mode: Mode::Visible,
            schedule: Schedule::Off,
            created_ms: 1,
            updated_ms: 1,
        })
        .unwrap();
    let run = RunUid::from_bytes([2; 16]);
    store
        .start_run(&NewRun {
            uid: run,
            job,
            trigger: Trigger::Manual,
            started_ms: 2,
        })
        .unwrap();
    let record = StepRecord {
        result: StepResult {
            step: 0,
            attempt: 0,
            exit: Some(0),
            state: StepState::Ok,
        },
        command: "make".to_string(),
        started_ms: Some(2),
        duration_ms: Some(1),
    };
    store.record_step(&run, &record, Some(b"done")).unwrap();
    let folder = store.run_dir(&run);
    assert_eq!(
        fs::metadata(&folder).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let mut files = 0;
    for file in fs::read_dir(&folder).unwrap().flatten() {
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        files += 1;
    }
    assert_eq!(files, 1);
}

#[test]
fn new_segments_stay_lzfse_so_an_older_rustle_reads_them() {
    let large = "abc ".repeat(500).into_bytes();
    let frame = encode_frame(&large);
    assert_eq!(frame[8], 1);
    assert_eq!(decode_frame(&frame).as_deref(), Some(large.as_slice()));
    assert_eq!(decode_frame(&FRAME_FROM_0_5), Some(large));
}

#[test]
fn purge_removes_all_but_what_may_not_go() {
    let root = Root::new();
    let (state, kept) = (root.0.join("state"), root.0.join("kept"));
    let (closed, sessions) = (state.join("commands"), state.join("sessions"));
    for folder in [&closed, &sessions, &kept] {
        fs::create_dir_all(folder).unwrap();
    }
    for file in [&closed, &sessions, &kept] {
        fs::write(file.join("file"), "x").unwrap();
    }
    symlink(&kept, sessions.join("link")).unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o500)).unwrap();
    let report = purge(std::slice::from_ref(&state));
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(report.removed.is_empty());
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, closed.join("file"));
    assert_eq!(fs::read_dir(&state).unwrap().count(), 1);
    assert!(kept.join("file").exists());
    assert_eq!(purge(std::slice::from_ref(&state)).removed.len(), 1);
}

#[test]
fn purge_except_names_a_folder_that_may_not_go_and_follows_no_link_to_the_file() {
    let root = Root::new();
    let state = root.0.join("state");
    let lock = state.join("lock");
    fs::create_dir_all(&state).unwrap();
    for file in ["lock", "other"] {
        fs::write(state.join(file), "x").unwrap();
    }
    for (closed, mode, left) in [(&state, 0o300, 2), (&root.0, 0o500, 1)] {
        fs::set_permissions(closed, fs::Permissions::from_mode(mode)).unwrap();
        let report = purge_except(std::slice::from_ref(&state), &lock);
        fs::set_permissions(closed, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, state);
        assert_eq!(fs::read_dir(&state).unwrap().count(), left);
    }
    fs::write(state.join("other"), "x").unwrap();
    let link = root.0.join("link");
    symlink(&state, &link).unwrap();
    let report = purge_except(std::slice::from_ref(&link), &link.join("lock"));
    assert!(report.failed.is_empty(), "{report:?}");
    assert!(fs::symlink_metadata(&link).is_err());
    assert_eq!(fs::read_dir(&state).unwrap().count(), 2);
}
