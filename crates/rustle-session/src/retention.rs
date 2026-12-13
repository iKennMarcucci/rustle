use std::time::Duration;

use rustle_core::settings::{SessionLimits, Settings};

use crate::record::{SessionState, SessionSummary, SessionUid, duration_millis};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const MEGABYTE: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retention {
    pub max_age: Duration,
    pub max_sessions: usize,
    pub max_session_bytes: u64,
    pub max_total_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RetentionPlan {
    pub delete: Vec<SessionUid>,
    pub trim: Vec<SessionUid>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetentionCost {
    pub deleted: usize,
    pub trimmed: usize,
    pub bytes: u64,
}

impl Default for Retention {
    fn default() -> Self {
        Self::from_limits(&Settings::default().limits.sessions)
    }
}

impl Retention {
    /// Builds the store limits from the session limits in the settings.
    ///
    /// # Arguments
    /// * `limits` - Days kept, session count and megabytes per session and in all.
    ///
    /// # Returns
    /// The limits as a duration, a count and bytes.
    pub fn from_limits(limits: &SessionLimits) -> Self {
        Self {
            max_age: DAY * limits.days,
            max_sessions: limits.count as usize,
            max_session_bytes: u64::from(limits.session_mb) * MEGABYTE,
            max_total_bytes: u64::from(limits.total_mb) * MEGABYTE,
        }
    }
}

impl RetentionCost {
    /// Tells whether nothing would be removed.
    ///
    /// # Returns
    /// True when no session is deleted or shortened.
    pub fn is_empty(&self) -> bool {
        self.deleted == 0 && self.trimmed == 0
    }
}

impl RetentionPlan {
    /// Tells whether the plan changes nothing.
    ///
    /// # Returns
    /// True when there is nothing to delete or trim.
    pub fn is_empty(&self) -> bool {
        self.delete.is_empty() && self.trim.is_empty()
    }
}

/// Decides which sessions to delete or trim so the store keeps within its limits.
///
/// # Arguments
/// * `sessions` - Every stored session.
/// * `retention` - The limits.
/// * `now_ms` - The current time in Unix milliseconds.
///
/// # Returns
/// Old or least recently used closed, unpinned sessions to delete, and oversized sessions to trim.
pub fn plan(sessions: &[SessionSummary], retention: &Retention, now_ms: i64) -> RetentionPlan {
    let evictable =
        |session: &SessionSummary| !session.pinned && session.state == SessionState::Closed;
    let oldest_allowed = now_ms.saturating_sub(duration_millis(retention.max_age));
    let mut plan = RetentionPlan::default();
    let mut kept: Vec<&SessionSummary> = Vec::new();
    for session in sessions {
        if evictable(session) && session.last_active_ms < oldest_allowed {
            plan.delete.push(session.uid);
        } else {
            kept.push(session);
        }
    }
    let effective = |session: &SessionSummary| session.bytes.min(retention.max_session_bytes);
    let mut count = kept.len();
    let mut total: u64 = kept.iter().map(|session| effective(session)).sum();
    let mut candidates: Vec<&SessionSummary> = kept
        .iter()
        .copied()
        .filter(|session| evictable(session))
        .collect();
    candidates.sort_by_key(|session| (session.last_active_ms, session.uid));
    for session in candidates {
        if count <= retention.max_sessions && total <= retention.max_total_bytes {
            break;
        }
        plan.delete.push(session.uid);
        count -= 1;
        total -= effective(session);
    }
    plan.trim = kept
        .iter()
        .filter(|session| session.bytes > retention.max_session_bytes)
        .map(|session| session.uid)
        .filter(|uid| !plan.delete.contains(uid))
        .collect();
    plan
}

/// Measures what a plan removes: whole sessions, shortened ones and the bytes freed.
///
/// # Arguments
/// * `sessions` - Every stored session the plan was made from.
/// * `plan` - The plan.
/// * `retention` - The limits the plan follows.
///
/// # Returns
/// The counts and the bytes freed.
pub fn cost(
    sessions: &[SessionSummary],
    plan: &RetentionPlan,
    retention: &Retention,
) -> RetentionCost {
    let bytes_of = |uid: &SessionUid| {
        sessions
            .iter()
            .find(|session| session.uid == *uid)
            .map_or(0, |session| session.bytes)
    };
    let deleted: u64 = plan.delete.iter().map(bytes_of).sum();
    let trimmed: u64 = plan
        .trim
        .iter()
        .map(|uid| bytes_of(uid).saturating_sub(retention.max_session_bytes))
        .sum();
    RetentionCost {
        deleted: plan.delete.len(),
        trimmed: plan.trim.len(),
        bytes: deleted + trimmed,
    }
}
