#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use rustle_session::{Retention, RetentionCost, SessionState, SessionSummary, cost, plan};
use support::uid;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const NOW: i64 = 1_000 * DAY_MS;

fn session(seed: u8, age_days: i64, bytes: u64) -> SessionSummary {
    SessionSummary {
        uid: uid(seed),
        title: format!("s{seed}"),
        custom_title: None,
        created_ms: NOW - age_days * DAY_MS,
        last_active_ms: NOW - age_days * DAY_MS,
        pinned: false,
        state: SessionState::Closed,
        bytes,
        commands: 1,
        host: None,
    }
}

fn limits() -> Retention {
    Retention {
        max_age: Duration::from_secs(30 * 24 * 60 * 60),
        max_sessions: 3,
        max_session_bytes: 100,
        max_total_bytes: 250,
    }
}

#[test]
fn defaults_follow_the_plan() {
    let defaults = Retention::default();
    assert_eq!(defaults.max_sessions, 200);
    assert_eq!(defaults.max_session_bytes, 10 * 1024 * 1024);
    assert_eq!(defaults.max_total_bytes, 512 * 1024 * 1024);
    assert_eq!(defaults.max_age, Duration::from_secs(30 * 24 * 60 * 60));
    assert!(plan(&[], &defaults, NOW).is_empty());
}

#[test]
fn old_sessions_go_unless_pinned_or_open() {
    let mut pinned = session(2, 40, 10);
    pinned.pinned = true;
    let mut open = session(3, 40, 10);
    open.state = SessionState::Open;
    let sessions = vec![session(1, 31, 10), pinned, open, session(4, 29, 10)];
    let decision = plan(&sessions, &limits(), NOW);
    assert_eq!(decision.delete, vec![uid(1)]);
    assert!(decision.trim.is_empty());
}

#[test]
fn the_least_recently_used_go_first_when_over_count_or_size() {
    let sessions = vec![
        session(1, 1, 50),
        session(2, 5, 50),
        session(3, 3, 50),
        session(4, 2, 50),
        session(5, 4, 50),
    ];
    let decision = plan(&sessions, &limits(), NOW);
    assert_eq!(decision.delete, vec![uid(2), uid(5)]);
    let heavy = vec![session(1, 1, 100), session(2, 2, 100), session(3, 3, 100)];
    let decision = plan(&heavy, &limits(), NOW);
    assert_eq!(decision.delete, vec![uid(3)]);
}

#[test]
fn oversized_sessions_are_trimmed_and_count_at_the_cap() {
    let mut open = session(1, 0, 900);
    open.state = SessionState::Open;
    let sessions = vec![open, session(2, 1, 120), session(3, 2, 40)];
    let decision = plan(&sessions, &limits(), NOW);
    assert!(decision.delete.is_empty());
    assert_eq!(decision.trim, vec![uid(1), uid(2)]);
    let mut pinned = session(4, 0, 100);
    pinned.pinned = true;
    let crowded = vec![pinned, session(5, 1, 500), session(6, 2, 100)];
    let decision = plan(&crowded, &limits(), NOW);
    assert_eq!(decision.delete, vec![uid(6)]);
    assert_eq!(decision.trim, vec![uid(5)]);
}

#[test]
fn session_limits_turn_into_store_limits() {
    let day = std::time::Duration::from_secs(24 * 60 * 60);
    assert_eq!(
        Retention::default(),
        Retention {
            max_age: day * 30,
            max_sessions: 200,
            max_session_bytes: 10 * 1024 * 1024,
            max_total_bytes: 512 * 1024 * 1024,
        }
    );
    let lower = Retention::from_limits(&rustle_core::settings::SessionLimits {
        days: 1,
        count: 3,
        session_mb: 1,
        total_mb: 16,
    });
    assert_eq!(lower.max_age, day);
    assert_eq!(lower.max_sessions, 3);
    assert_eq!(lower.max_total_bytes, 16 * 1024 * 1024);
}

#[test]
fn the_cost_counts_deleted_and_shortened_sessions_and_the_bytes_freed() {
    let sessions = vec![
        session(1, 40, 70),
        session(2, 1, 180),
        session(3, 2, 60),
        session(4, 3, 50),
        session(5, 4, 40),
    ];
    let decision = plan(&sessions, &limits(), NOW);
    assert_eq!(decision.delete, vec![uid(1), uid(5)]);
    assert_eq!(decision.trim, vec![uid(2)]);
    assert_eq!(
        cost(&sessions, &decision, &limits()),
        RetentionCost {
            deleted: 2,
            trimmed: 1,
            bytes: 70 + 40 + 80,
        }
    );
    let roomy = Retention {
        max_sessions: 10,
        max_session_bytes: 1000,
        max_total_bytes: 10_000,
        ..limits()
    };
    let none = cost(&sessions[1..], &plan(&sessions[1..], &roomy, NOW), &roomy);
    assert!(none.is_empty());
}
