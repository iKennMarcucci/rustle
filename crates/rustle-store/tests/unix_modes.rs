#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use support::{Root, fill, uid};

use rustle_jobs::{
    Job, JobStore, JobUid, Mode, NewRun, RunUid, Schedule, Step, StepRecord, StepResult, StepState,
    Trigger,
};
use rustle_store::{
    INDEX_FILE, SqliteStore, decode_frame, encode_frame, lzfse_decode, lzfse_encode,
};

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
    let packed = lzfse_encode(&large).unwrap();
    assert_eq!(lzfse_decode(&packed, large.len()), Some(large));
}
