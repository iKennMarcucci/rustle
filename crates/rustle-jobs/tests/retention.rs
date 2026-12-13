#![allow(clippy::unwrap_used, clippy::expect_used)]

use rustle_core::settings::JobLimits;
use rustle_jobs::{
    Budget, JobUid, Outcome, RunCost, RunRetention, RunStatus, RunSummary, RunUid, SkipReason,
    Trigger, expired, expired_cost,
};

const NOW: i64 = 1_800_000_000_000;
const MAX_RUNS_PER_JOB: usize = 20;
const MAX_RUN_AGE_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const MAX_RUN_BYTES: u64 = 10 * 1024 * 1024;

fn limits() -> RunRetention {
    RunRetention::default()
}

fn run(job: u8, index: u8, started_ms: i64, status: RunStatus) -> RunSummary {
    let mut bytes = [0u8; 16];
    bytes[0] = job;
    bytes[1] = index;
    RunSummary {
        uid: RunUid::from_bytes(bytes),
        job: JobUid::from_bytes([job; 16]),
        trigger: Trigger::Manual,
        status,
        started_ms,
        finished_ms: None,
        bytes: 0,
    }
}

fn done() -> RunStatus {
    RunStatus::Finished(Outcome::Succeeded)
}

#[test]
fn each_job_keeps_its_newest_runs() {
    let mut runs: Vec<RunSummary> = (0..25u8)
        .map(|index| run(1, index, NOW - i64::from(index) * 1000, done()))
        .collect();
    runs.extend((0..5u8).map(|index| run(2, index, NOW - i64::from(index), done())));
    let mut expected: Vec<RunUid> = runs[MAX_RUNS_PER_JOB..25]
        .iter()
        .map(|run| run.uid)
        .collect();
    expected.sort();
    assert_eq!(expired(&runs, NOW, &limits()), expected);
}

#[test]
fn runs_older_than_thirty_days_go_and_skipped_entries_count() {
    let old = NOW - MAX_RUN_AGE_MS - 1;
    let runs = vec![
        run(1, 0, NOW, done()),
        run(1, 1, old, done()),
        run(
            1,
            2,
            old,
            RunStatus::Skipped {
                reason: SkipReason::Asleep,
                count: 3,
            },
        ),
        run(1, 3, NOW - MAX_RUN_AGE_MS, RunStatus::Interrupted),
    ];
    assert_eq!(
        expired(&runs, NOW, &limits()),
        vec![runs[1].uid, runs[2].uid]
    );
}

#[test]
fn a_live_run_is_never_deleted() {
    let runs: Vec<RunSummary> = (0..30u8)
        .map(|index| {
            run(
                1,
                index,
                NOW - MAX_RUN_AGE_MS - i64::from(index) - 1,
                RunStatus::Running,
            )
        })
        .collect();
    assert!(expired(&runs, NOW, &limits()).is_empty());
}

#[test]
fn the_budget_tracks_what_a_run_may_still_store() {
    let mut budget = Budget::default();
    assert_eq!(budget.allowance(), MAX_RUN_BYTES);
    budget.spend(MAX_RUN_BYTES - 10);
    assert_eq!(budget.allowance(), 10);
    assert!(!budget.is_spent());
    budget.spend(u64::MAX);
    assert_eq!(budget.allowance(), 0);
    assert!(budget.is_spent());
}

#[test]
fn default_run_limits_are_the_ones_shipped_before_settings() {
    assert_eq!(
        RunRetention::default(),
        RunRetention {
            runs_per_job: MAX_RUNS_PER_JOB,
            max_age_ms: MAX_RUN_AGE_MS,
            run_bytes: MAX_RUN_BYTES,
        }
    );
}

#[test]
fn lower_limits_keep_fewer_and_younger_runs() {
    let retention = RunRetention::from_limits(&JobLimits {
        runs_per_job: 2,
        days: 1,
        run_mb: 1,
    });
    assert_eq!(retention.run_bytes, 1024 * 1024);
    let day = 24 * 60 * 60 * 1000;
    let runs = vec![
        run(1, 0, NOW, done()),
        run(1, 1, NOW - 1, done()),
        run(1, 2, NOW - 2, done()),
        run(2, 0, NOW - day - 1, done()),
        run(2, 1, NOW - day, done()),
    ];
    let mut expected = vec![runs[2].uid, runs[3].uid];
    expected.sort();
    assert_eq!(expired(&runs, NOW, &retention), expected);
    assert_eq!(Budget::new(retention.run_bytes).allowance(), 1024 * 1024);
}

#[test]
fn the_cost_of_lower_limits_counts_the_runs_and_bytes_expired_picks() {
    let retention = RunRetention::from_limits(&JobLimits {
        runs_per_job: 1,
        days: 30,
        run_mb: 10,
    });
    let mut runs = vec![
        run(1, 0, NOW, done()),
        run(1, 1, NOW - 1, done()),
        run(1, 2, NOW - 2, RunStatus::Running),
        run(2, 0, NOW - 3, done()),
    ];
    runs[1].bytes = 300;
    runs[2].bytes = 900;
    runs[3].bytes = 50;
    assert_eq!(
        expired_cost(&runs, NOW, &retention),
        RunCost {
            runs: 1,
            bytes: 300,
        }
    );
    assert_eq!(expired_cost(&runs, NOW, &limits()), RunCost::default());
    let mut budget = Budget::new(1000);
    budget.spend(400);
    budget.restart(250);
    assert_eq!(budget.allowance(), 750);
}
