use futures::channel::oneshot;
use gpui::App;
use rustle_core::settings::{LimitSettings, SettingChange, Settings};
use rustle_jobs::{JobStore, RunCost, RunRetention, expired_cost};
use rustle_session::{Redactor, Retention, RetentionCost};

use crate::jobs::center::JobCenter;
use crate::recorder::{Recorder, now_ms};
use crate::settings::SettingsCenter;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    Sessions(RetentionCost),
    Runs(RunCost),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StoreUse {
    pub sessions: usize,
    pub session_bytes: u64,
    pub runs: usize,
    pub run_bytes: u64,
}

impl Removal {
    /// Tells whether nothing would be removed.
    ///
    /// # Returns
    /// True when no session or run would go.
    pub fn is_empty(&self) -> bool {
        match self {
            Removal::Sessions(cost) => cost.is_empty(),
            Removal::Runs(cost) => cost.runs == 0,
        }
    }
}

/// Turns the limits to apply into those of the session store.
///
/// # Arguments
/// * `limits` - The limits to apply.
///
/// # Returns
/// The store limits.
pub fn session_retention(limits: &LimitSettings) -> Retention {
    Retention::from_limits(&limits.sessions)
}

/// Gives the job run limits the settings ask for.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// The limits.
pub fn run_retention(cx: &App) -> RunRetention {
    RunRetention::from_limits(&cx.global::<SettingsCenter>().limits().jobs)
}

/// Builds the redactor for what is stored: the built-in rules and the user's entries.
///
/// # Arguments
/// * `settings` - The settings.
///
/// # Returns
/// The redactor.
pub fn redactor(settings: &Settings) -> Redactor {
    Redactor::from_entries(&settings.privacy.redact)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StorageChange {
    pub sessions: bool,
    pub runs: bool,
    pub hidden: bool,
}

/// Sorts changes by the stored data they touch.
///
/// # Arguments
/// * `changes` - The changes.
///
/// # Returns
/// Which of session limits, run limits and redaction entries changed.
pub fn storage_change(changes: &[SettingChange]) -> StorageChange {
    let mut touched = StorageChange::default();
    for change in changes {
        match change {
            SettingChange::SessionDays(_)
            | SettingChange::SessionCount(_)
            | SettingChange::SessionMegabytes(_)
            | SettingChange::TotalMegabytes(_) => touched.sessions = true,
            SettingChange::JobRuns(_) | SettingChange::JobDays(_) => touched.runs = true,
            SettingChange::Redact(_) => touched.hidden = true,
            _ => {}
        }
    }
    touched
}

/// Hands the changed limits or redaction entries to the store, applying only the limits that changed.
///
/// # Arguments
/// * `cx` - Application context.
/// * `touched` - What changed.
pub fn apply(cx: &mut App, touched: StorageChange) {
    let center = cx.global::<SettingsCenter>();
    let retention = session_retention(&center.limits());
    let hidden = redactor(center.settings());
    if (touched.sessions || touched.hidden)
        && let Some(recorder) = cx.try_global::<Recorder>()
    {
        recorder.write(move |library| {
            library.set_redactor(hidden);
            if !touched.sessions {
                return Ok(());
            }
            library.set_retention(retention);
            library.enforce(now_ms()).map(|_| ())
        });
    }
    if touched.runs {
        JobCenter::trim(cx);
    }
}

/// Measures what a lower limit would remove, without removing anything.
///
/// # Arguments
/// * `cx` - Application context.
/// * `change` - The new limit.
///
/// # Returns
/// The reply, or `None` when the change removes nothing stored (a raise, a limit on new output, an unusable file).
pub fn preview(cx: &App, change: &SettingChange) -> Option<oneshot::Receiver<Option<Removal>>> {
    let center = cx.global::<SettingsCenter>();
    let limits = center.limits();
    if !center.is_usable() || !lowers(&limits, change) {
        return None;
    }
    let mut tried = Settings {
        limits,
        ..center.settings().clone()
    };
    tried.apply(change.clone());
    let recorder = cx.try_global::<Recorder>()?;
    let sessions = !matches!(
        change,
        SettingChange::JobRuns(_) | SettingChange::JobDays(_)
    );
    let retention = session_retention(&tried.limits);
    let runs = RunRetention::from_limits(&tried.limits.jobs);
    Some(recorder.query(move |library| {
        let now = now_ms();
        if sessions {
            library.preview(&retention, now).ok().map(Removal::Sessions)
        } else {
            library
                .store()
                .all_runs()
                .ok()
                .map(|all| Removal::Runs(expired_cost(&all, now, &runs)))
        }
    }))
}

/// Reads how many sessions and runs are stored and their size.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// The reply, or `None` when the store is not running.
pub fn store_use(cx: &App) -> Option<oneshot::Receiver<StoreUse>> {
    let recorder = cx.try_global::<Recorder>()?;
    Some(recorder.query(|library| {
        let sessions = library.usage().unwrap_or_default();
        let runs = library.store().all_runs().unwrap_or_default();
        StoreUse {
            sessions: sessions.sessions,
            session_bytes: sessions.total_bytes,
            runs: runs.len(),
            run_bytes: runs.iter().map(|run| run.bytes).sum(),
        }
    }))
}

/// Tells whether a change lowers a limit that applies to what is already stored.
///
/// # Arguments
/// * `limits` - The limits now.
/// * `change` - The change.
///
/// # Returns
/// True for a lower day, count or size limit on sessions, or a lower run count or day limit on jobs.
fn lowers(limits: &LimitSettings, change: &SettingChange) -> bool {
    let sessions = &limits.sessions;
    let jobs = &limits.jobs;
    match *change {
        SettingChange::SessionDays(days) => days < sessions.days,
        SettingChange::SessionCount(count) => count < sessions.count,
        SettingChange::SessionMegabytes(size) => size < sessions.session_mb,
        SettingChange::TotalMegabytes(size) => size < sessions.total_mb,
        SettingChange::JobRuns(runs) => runs < jobs.runs_per_job,
        SettingChange::JobDays(days) => days < jobs.days,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use rustle_core::settings::SettingKey;

    use super::*;

    #[test]
    fn only_lower_limits_on_stored_data_ask_first() {
        let limits = Settings::default().limits;
        assert!(lowers(&limits, &SettingChange::SessionDays(7)));
        assert!(lowers(&limits, &SettingChange::SessionCount(10)));
        assert!(lowers(&limits, &SettingChange::SessionMegabytes(1)));
        assert!(lowers(&limits, &SettingChange::TotalMegabytes(64)));
        assert!(lowers(&limits, &SettingChange::JobRuns(5)));
        assert!(lowers(&limits, &SettingChange::JobDays(1)));
        assert!(!lowers(&limits, &SettingChange::RunMegabytes(1)));
        assert!(!lowers(&limits, &SettingChange::SessionDays(60)));
        assert!(!lowers(&limits, &SettingChange::SessionCount(200)));
        assert!(!lowers(
            &limits,
            &SettingChange::Redact(vec!["sk_*".into()])
        ));
        let unknown = limits.without(&[SettingKey::SessionDays]);
        assert!(lowers(&unknown, &SettingChange::SessionDays(365)));
        assert!(!lowers(&unknown, &SettingChange::SessionCount(200)));
    }

    #[test]
    fn each_change_applies_only_to_the_data_it_limits() {
        assert_eq!(
            storage_change(&[SettingChange::TotalMegabytes(64)]),
            StorageChange {
                sessions: true,
                ..StorageChange::default()
            }
        );
        assert_eq!(
            storage_change(&[SettingChange::JobRuns(1)]),
            StorageChange {
                runs: true,
                ..StorageChange::default()
            }
        );
        assert_eq!(
            storage_change(&[SettingChange::Redact(Vec::new())]),
            StorageChange {
                hidden: true,
                ..StorageChange::default()
            }
        );
        assert_eq!(
            storage_change(&[
                SettingChange::RunMegabytes(5),
                SettingChange::FontSize(14.0)
            ]),
            StorageChange::default()
        );
    }

    #[test]
    fn the_settings_become_store_limits_and_a_redactor() {
        let mut settings = Settings::default();
        settings.apply(SettingChange::TotalMegabytes(64));
        settings.apply(SettingChange::Redact(vec!["sk_live_*".into()]));
        assert_eq!(
            session_retention(&settings.limits).max_total_bytes,
            64 * 1024 * 1024
        );
        assert_eq!(
            redactor(&settings).ranges("key sk_live_abc123 end"),
            vec![4..18]
        );
        assert!(Removal::Runs(RunCost::default()).is_empty());
        assert!(
            !Removal::Sessions(RetentionCost {
                deleted: 1,
                ..RetentionCost::default()
            })
            .is_empty()
        );
    }
}
