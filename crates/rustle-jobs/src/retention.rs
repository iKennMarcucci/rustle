use std::collections::HashMap;

use crate::ids::RunUid;
use crate::record::RunSummary;
use rustle_core::settings::{JobLimits, Settings};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const MEGABYTE: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunRetention {
    pub runs_per_job: usize,
    pub max_age_ms: i64,
    pub run_bytes: u64,
}

impl Default for RunRetention {
    fn default() -> Self {
        Self::from_limits(&Settings::default().limits.jobs)
    }
}

impl RunRetention {
    /// Builds the run limits from the job limits in the settings.
    ///
    /// # Arguments
    /// * `limits` - Runs kept per job, days kept and megabytes stored per run.
    ///
    /// # Returns
    /// The limits in runs, milliseconds and bytes.
    pub fn from_limits(limits: &JobLimits) -> Self {
        Self {
            runs_per_job: limits.runs_per_job as usize,
            max_age_ms: i64::from(limits.days) * DAY_MS,
            run_bytes: u64::from(limits.run_mb) * MEGABYTE,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunCost {
    pub runs: usize,
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    used: u64,
    limit: u64,
}

impl Default for Budget {
    fn default() -> Self {
        Self::new(RunRetention::default().run_bytes)
    }
}

/// Picks the runs to delete so each job keeps only its newest runs inside the age limit.
///
/// # Arguments
/// * `runs` - Every stored run of every job.
/// * `now_ms` - The current time in Unix milliseconds.
/// * `retention` - How many runs each job keeps and for how long.
///
/// # Returns
/// The runs to delete; a run still marked running is never picked.
pub fn expired(runs: &[RunSummary], now_ms: i64, retention: &RunRetention) -> Vec<RunUid> {
    let oldest_allowed = now_ms.saturating_sub(retention.max_age_ms);
    let mut by_job: HashMap<_, Vec<&RunSummary>> = HashMap::new();
    for run in runs {
        by_job.entry(run.job).or_default().push(run);
    }
    let mut delete = Vec::new();
    for mut job_runs in by_job.into_values() {
        job_runs.sort_by_key(|run| std::cmp::Reverse((run.started_ms, run.uid)));
        for (index, run) in job_runs.into_iter().enumerate() {
            let too_many = index >= retention.runs_per_job;
            let too_old = run.started_ms < oldest_allowed;
            if !run.is_live() && (too_many || too_old) {
                delete.push(run.uid);
            }
        }
    }
    delete.sort();
    delete
}

/// Measures what the run limits would remove, with the same choice `expired` makes.
///
/// # Arguments
/// * `runs` - Every stored run of every job.
/// * `now_ms` - The current time in Unix milliseconds.
/// * `retention` - The limits to try.
///
/// # Returns
/// The runs deleted and their stored bytes.
pub fn expired_cost(runs: &[RunSummary], now_ms: i64, retention: &RunRetention) -> RunCost {
    let doomed = expired(runs, now_ms, retention);
    let bytes = runs
        .iter()
        .filter(|run| doomed.binary_search(&run.uid).is_ok())
        .map(|run| run.bytes)
        .sum();
    RunCost {
        runs: doomed.len(),
        bytes,
    }
}

impl Budget {
    /// Starts a run's budget.
    ///
    /// # Arguments
    /// * `limit` - The bytes the run may store.
    ///
    /// # Returns
    /// An unspent budget.
    pub fn new(limit: u64) -> Self {
        Self { used: 0, limit }
    }

    /// Tells how much more output the run may store.
    ///
    /// # Returns
    /// Bytes left under the per-run limit.
    pub fn allowance(&self) -> u64 {
        self.limit.saturating_sub(self.used)
    }

    /// Counts the run's stored bytes again from the total the store reports.
    ///
    /// # Arguments
    /// * `total` - The bytes the run has stored so far.
    pub fn restart(&mut self, total: u64) {
        self.used = total;
    }

    /// Counts output the run stored.
    ///
    /// # Arguments
    /// * `bytes` - The size stored.
    pub fn spend(&mut self, bytes: u64) {
        self.used = self.used.saturating_add(bytes);
    }

    /// Tells whether the run may store no more output.
    ///
    /// # Returns
    /// True once the limit is reached.
    pub fn is_spent(&self) -> bool {
        self.allowance() == 0
    }
}
