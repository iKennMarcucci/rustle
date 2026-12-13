use crate::feed::Release;
use crate::problem::{Problem, Stage};
use crate::version::Version;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking {
        manual: bool,
    },
    UpToDate {
        at: u64,
    },
    Available(Release),
    Downloading {
        release: Release,
        received: u64,
    },
    Verifying(Release),
    Ready {
        version: Version,
    },
    Failed {
        stage: Stage,
        problem: Problem,
        release: Option<Release>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Check { manual: bool },
    Found { release: Option<Release>, at: u64 },
    CheckFailed(Problem),
    Start,
    Progress(u64),
    Downloaded,
    Staged,
    Failed { stage: Stage, problem: Problem },
    Cancel,
    Skip,
    Restored(Version),
    Dropped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Available(Version),
    Ready(Version),
    UpToDate,
    Problem(Stage, Problem),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Fetch { manual: bool },
    Download(Release),
    Verify(Release),
    Abort,
    Clean,
    DiscardStaged,
    Checked(u64),
    Skipped(Version),
    StagedVersion(Option<Version>),
    Announce(Notice),
}

impl UpdateState {
    /// Names the version waiting to be installed.
    ///
    /// # Returns
    /// The version when an update is ready, else `None`.
    pub fn ready_version(&self) -> Option<&Version> {
        match self {
            UpdateState::Ready { version } => Some(version),
            _ => None,
        }
    }

    /// Tells whether a check, a download or a verification is running.
    ///
    /// # Returns
    /// True while one is.
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            UpdateState::Checking { .. }
                | UpdateState::Downloading { .. }
                | UpdateState::Verifying(_)
        )
    }
}

/// Moves the updater one step.
///
/// # Arguments
/// * `state` - The state before the event.
/// * `event` - What the user asked for or what an operation reported.
///
/// # Returns
/// The next state and what has to be done; an event that does not apply leaves the state as it was and asks for nothing.
pub fn step(state: UpdateState, event: Event) -> (UpdateState, Vec<Effect>) {
    match (state, event) {
        (UpdateState::Ready { version }, Event::Check { manual }) => (
            UpdateState::Ready { version },
            vec![Effect::Fetch { manual }],
        ),
        (state, Event::Check { manual }) if !state.is_busy() => (
            UpdateState::Checking { manual },
            vec![Effect::Fetch { manual }],
        ),
        (UpdateState::Checking { manual }, Event::Found { release, at }) => match release {
            Some(release) => {
                let mut effects = vec![Effect::Checked(at)];
                if !manual {
                    effects.push(Effect::Announce(Notice::Available(release.version.clone())));
                }
                (UpdateState::Available(release), effects)
            }
            None => {
                let mut effects = vec![Effect::Checked(at)];
                if manual {
                    effects.push(Effect::Announce(Notice::UpToDate));
                }
                (UpdateState::UpToDate { at }, effects)
            }
        },
        (UpdateState::Ready { version }, Event::Found { release, at }) => match release {
            Some(release) if release.version > version => (
                UpdateState::Available(release.clone()),
                vec![
                    Effect::Checked(at),
                    Effect::DiscardStaged,
                    Effect::StagedVersion(None),
                    Effect::Announce(Notice::Available(release.version)),
                ],
            ),
            _ => (UpdateState::Ready { version }, vec![Effect::Checked(at)]),
        },
        (UpdateState::Checking { manual }, Event::CheckFailed(problem)) => {
            let effects = if manual {
                vec![Effect::Announce(Notice::Problem(Stage::Check, problem))]
            } else {
                Vec::new()
            };
            (
                UpdateState::Failed {
                    stage: Stage::Check,
                    problem,
                    release: None,
                },
                effects,
            )
        }
        (UpdateState::Available(release), Event::Start)
        | (
            UpdateState::Failed {
                release: Some(release),
                ..
            },
            Event::Start,
        ) => (
            UpdateState::Downloading {
                release: release.clone(),
                received: 0,
            },
            vec![Effect::Download(release)],
        ),
        (UpdateState::Downloading { release, .. }, Event::Progress(received)) => {
            (UpdateState::Downloading { release, received }, Vec::new())
        }
        (UpdateState::Downloading { release, .. }, Event::Downloaded) => (
            UpdateState::Verifying(release.clone()),
            vec![Effect::Verify(release)],
        ),
        (UpdateState::Verifying(release), Event::Staged) => (
            UpdateState::Ready {
                version: release.version.clone(),
            },
            vec![
                Effect::Clean,
                Effect::StagedVersion(Some(release.version.clone())),
                Effect::Announce(Notice::Ready(release.version)),
            ],
        ),
        (UpdateState::Downloading { release, .. }, Event::Failed { stage, problem })
        | (UpdateState::Verifying(release), Event::Failed { stage, problem }) => (
            UpdateState::Failed {
                stage,
                problem,
                release: Some(release),
            },
            vec![
                Effect::Clean,
                Effect::Announce(Notice::Problem(stage, problem)),
            ],
        ),
        (UpdateState::Downloading { release, .. }, Event::Cancel)
        | (UpdateState::Verifying(release), Event::Cancel) => (
            UpdateState::Available(release),
            vec![Effect::Abort, Effect::Clean],
        ),
        (UpdateState::Available(release), Event::Skip) => {
            (UpdateState::Idle, vec![Effect::Skipped(release.version)])
        }
        (UpdateState::Idle, Event::Restored(version)) => {
            (UpdateState::Ready { version }, Vec::new())
        }
        (UpdateState::Ready { .. }, Event::Dropped) => (
            UpdateState::Idle,
            vec![Effect::DiscardStaged, Effect::StagedVersion(None)],
        ),
        (state, _) => (state, Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::Asset;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("{text} should parse"))
    }

    fn release(text: &str) -> Release {
        Release {
            version: version(text),
            page_url: format!("https://example.org/{text}"),
            asset: Asset {
                name: format!("Rustle-{text}-arm64.dmg"),
                url: format!("https://example.org/{text}.dmg"),
                size: 10,
                sha256: None,
            },
        }
    }

    fn run(state: UpdateState, events: Vec<Event>) -> (UpdateState, Vec<Effect>) {
        events
            .into_iter()
            .fold((state, Vec::new()), |(state, mut all), event| {
                let (next, effects) = step(state, event);
                all.extend(effects);
                (next, all)
            })
    }

    #[test]
    fn an_automatic_check_that_finds_a_version_announces_it() {
        let found = release("0.5.1");
        let (state, effects) = run(
            UpdateState::Idle,
            vec![
                Event::Check { manual: false },
                Event::Found {
                    release: Some(found.clone()),
                    at: 50,
                },
            ],
        );
        assert_eq!(state, UpdateState::Available(found));
        assert_eq!(
            effects,
            vec![
                Effect::Fetch { manual: false },
                Effect::Checked(50),
                Effect::Announce(Notice::Available(version("0.5.1"))),
            ]
        );
    }

    #[test]
    fn a_manual_check_says_up_to_date_and_an_automatic_one_stays_quiet() {
        let none = |manual| {
            run(
                UpdateState::Idle,
                vec![
                    Event::Check { manual },
                    Event::Found {
                        release: None,
                        at: 7,
                    },
                ],
            )
        };
        let (state, effects) = none(true);
        assert_eq!(state, UpdateState::UpToDate { at: 7 });
        assert_eq!(
            effects,
            vec![
                Effect::Fetch { manual: true },
                Effect::Checked(7),
                Effect::Announce(Notice::UpToDate)
            ]
        );
        assert_eq!(
            none(false).1,
            vec![Effect::Fetch { manual: false }, Effect::Checked(7)]
        );
        let (_, found) = run(
            UpdateState::Idle,
            vec![
                Event::Check { manual: true },
                Event::Found {
                    release: Some(release("0.5.1")),
                    at: 7,
                },
            ],
        );
        assert_eq!(
            found,
            vec![Effect::Fetch { manual: true }, Effect::Checked(7)]
        );
    }

    #[test]
    fn a_failed_check_is_reported_only_when_the_user_asked() {
        let failed = |manual| {
            run(
                UpdateState::UpToDate { at: 1 },
                vec![
                    Event::Check { manual },
                    Event::CheckFailed(Problem::Offline),
                ],
            )
        };
        let (state, effects) = failed(false);
        assert_eq!(
            state,
            UpdateState::Failed {
                stage: Stage::Check,
                problem: Problem::Offline,
                release: None
            }
        );
        assert_eq!(effects, vec![Effect::Fetch { manual: false }]);
        assert_eq!(
            failed(true).1,
            vec![
                Effect::Fetch { manual: true },
                Effect::Announce(Notice::Problem(Stage::Check, Problem::Offline))
            ]
        );
        let (again, _) = step(failed(false).0, Event::Check { manual: true });
        assert_eq!(again, UpdateState::Checking { manual: true });
    }

    #[test]
    fn an_update_goes_from_available_to_ready() {
        let found = release("0.5.1");
        let (state, effects) = run(
            UpdateState::Available(found.clone()),
            vec![
                Event::Start,
                Event::Progress(4),
                Event::Progress(10),
                Event::Downloaded,
                Event::Staged,
            ],
        );
        assert_eq!(
            state,
            UpdateState::Ready {
                version: version("0.5.1")
            }
        );
        assert_eq!(
            effects,
            vec![
                Effect::Download(found.clone()),
                Effect::Verify(found),
                Effect::Clean,
                Effect::StagedVersion(Some(version("0.5.1"))),
                Effect::Announce(Notice::Ready(version("0.5.1"))),
            ]
        );
        assert_eq!(state.ready_version(), Some(&version("0.5.1")));
    }

    #[test]
    fn progress_is_kept_while_downloading() {
        let found = release("0.5.1");
        let (state, _) = run(
            UpdateState::Available(found.clone()),
            vec![Event::Start, Event::Progress(6)],
        );
        assert_eq!(
            state,
            UpdateState::Downloading {
                release: found,
                received: 6
            }
        );
        assert!(state.is_busy());
    }

    #[test]
    fn a_failure_keeps_the_release_so_the_user_can_try_again() {
        let found = release("0.5.1");
        for (events, stage, problem) in [
            (
                vec![
                    Event::Start,
                    Event::Failed {
                        stage: Stage::Download,
                        problem: Problem::NoSpace,
                    },
                ],
                Stage::Download,
                Problem::NoSpace,
            ),
            (
                vec![
                    Event::Start,
                    Event::Downloaded,
                    Event::Failed {
                        stage: Stage::Verify,
                        problem: Problem::BadSignature,
                    },
                ],
                Stage::Verify,
                Problem::BadSignature,
            ),
        ] {
            let (state, effects) = run(UpdateState::Available(found.clone()), events);
            assert_eq!(
                state,
                UpdateState::Failed {
                    stage,
                    problem,
                    release: Some(found.clone())
                }
            );
            assert_eq!(
                effects[effects.len() - 2..],
                [
                    Effect::Clean,
                    Effect::Announce(Notice::Problem(stage, problem))
                ]
            );
            let (retry, again) = step(state, Event::Start);
            assert_eq!(
                retry,
                UpdateState::Downloading {
                    release: found.clone(),
                    received: 0
                }
            );
            assert_eq!(again, vec![Effect::Download(found.clone())]);
        }
    }

    #[test]
    fn cancel_goes_back_to_available_from_either_step() {
        let found = release("0.5.1");
        for events in [
            vec![Event::Start, Event::Cancel],
            vec![Event::Start, Event::Downloaded, Event::Cancel],
        ] {
            let (state, effects) = run(UpdateState::Available(found.clone()), events);
            assert_eq!(state, UpdateState::Available(found.clone()));
            assert_eq!(effects[effects.len() - 2..], [Effect::Abort, Effect::Clean]);
        }
    }

    #[test]
    fn skip_remembers_the_version() {
        let (state, effects) = step(UpdateState::Available(release("0.5.1")), Event::Skip);
        assert_eq!(state, UpdateState::Idle);
        assert_eq!(effects, vec![Effect::Skipped(version("0.5.1"))]);
    }

    #[test]
    fn a_ready_update_survives_a_check_unless_something_newer_exists() {
        let ready = || UpdateState::Ready {
            version: version("0.5.1"),
        };
        let (state, effects) = step(ready(), Event::Check { manual: true });
        assert_eq!(state, ready());
        assert_eq!(effects, vec![Effect::Fetch { manual: true }]);
        for same in [None, Some(release("0.5.1")), Some(release("0.5.0"))] {
            let (state, effects) = step(
                ready(),
                Event::Found {
                    release: same,
                    at: 9,
                },
            );
            assert_eq!(state, ready());
            assert_eq!(effects, vec![Effect::Checked(9)]);
        }
        let newer = release("0.5.2");
        let (state, effects) = step(
            ready(),
            Event::Found {
                release: Some(newer.clone()),
                at: 9,
            },
        );
        assert_eq!(state, UpdateState::Available(newer));
        assert_eq!(
            effects,
            vec![
                Effect::Checked(9),
                Effect::DiscardStaged,
                Effect::StagedVersion(None),
                Effect::Announce(Notice::Available(version("0.5.2"))),
            ]
        );
        assert_eq!(
            step(ready(), Event::CheckFailed(Problem::Offline)).0,
            ready()
        );
    }

    #[test]
    fn a_staged_update_is_restored_at_launch_and_can_be_dropped() {
        let (state, effects) = step(UpdateState::Idle, Event::Restored(version("0.5.1")));
        assert_eq!(
            state,
            UpdateState::Ready {
                version: version("0.5.1")
            }
        );
        assert!(effects.is_empty());
        let (state, effects) = step(state, Event::Dropped);
        assert_eq!(state, UpdateState::Idle);
        assert_eq!(
            effects,
            vec![Effect::DiscardStaged, Effect::StagedVersion(None)]
        );
    }

    #[test]
    fn events_that_do_not_apply_change_nothing() {
        let found = release("0.5.1");
        let busy = [
            UpdateState::Checking { manual: false },
            UpdateState::Downloading {
                release: found.clone(),
                received: 3,
            },
            UpdateState::Verifying(found.clone()),
        ];
        for state in busy {
            for event in [Event::Check { manual: true }, Event::Skip, Event::Dropped] {
                assert_eq!(step(state.clone(), event), (state.clone(), Vec::new()));
            }
        }
        for (state, event) in [
            (UpdateState::Idle, Event::Start),
            (UpdateState::Idle, Event::Cancel),
            (UpdateState::Idle, Event::Staged),
            (UpdateState::Idle, Event::Downloaded),
            (UpdateState::Idle, Event::Progress(5)),
            (UpdateState::Idle, Event::Skip),
            (
                UpdateState::Idle,
                Event::Found {
                    release: Some(found.clone()),
                    at: 1,
                },
            ),
            (UpdateState::UpToDate { at: 1 }, Event::Start),
            (
                UpdateState::Available(found.clone()),
                Event::Restored(version("0.5.1")),
            ),
            (UpdateState::Available(found.clone()), Event::Downloaded),
            (
                UpdateState::Failed {
                    stage: Stage::Check,
                    problem: Problem::Offline,
                    release: None,
                },
                Event::Start,
            ),
            (UpdateState::Verifying(found.clone()), Event::Progress(4)),
            (UpdateState::Verifying(found), Event::Start),
        ] {
            assert_eq!(step(state.clone(), event), (state, Vec::new()));
        }
    }
}
