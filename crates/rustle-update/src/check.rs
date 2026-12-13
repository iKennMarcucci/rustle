use crate::channel::Channel;
use crate::feed::{Origin, Release, parse, select};
use crate::memory::{UpdateMemory, usable_etag};
use crate::ports::ReleaseFeed;
use crate::problem::Problem;
use crate::version::Version;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub release: Option<Release>,
    pub etag: Option<String>,
}

/// Asks the feed for releases and picks the one to offer.
///
/// # Arguments
/// * `feed` - The feed.
/// * `origin` - Where the feed lives.
/// * `memory` - The remembered tag and skipped version.
/// * `running` - The version that is running.
/// * `channel` - The channel followed.
/// * `manual` - Whether the user asked for this check.
///
/// # Returns
/// The release to offer, if any, and the tag to remember.
///
/// # Errors
/// Returns the feed's problem, or `FeedUnreadable` when its text is not a list of releases.
pub fn check(
    feed: &dyn ReleaseFeed,
    origin: &Origin,
    memory: &UpdateMemory,
    running: &Version,
    channel: Channel,
    manual: bool,
) -> Result<Checked, Problem> {
    let reply = feed.fetch(memory.etag.as_deref())?;
    let releases = parse(&reply.body, origin)?;
    Ok(Checked {
        release: select(&releases, running, channel, memory.skipped.as_ref(), manual),
        etag: reply.etag.filter(|etag| usable_etag(etag)),
    })
}

/// Checks the version found inside a verified bundle against what was promised.
///
/// # Arguments
/// * `found` - The version in the bundle.
/// * `expected` - The version the feed announced.
/// * `running` - The version that is running.
///
/// # Errors
/// Returns `WrongVersion` when the bundle is not the announced version, `NotNewer` when it would not be an upgrade.
pub fn gate(found: &Version, expected: &Version, running: &Version) -> Result<(), Problem> {
    if found != expected {
        Err(Problem::WrongVersion)
    } else if found <= running {
        Err(Problem::NotNewer)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakes::FakeFeed;
    use crate::ports::FeedReply;

    const BODY: &str = "[{\"tag_name\":\"v0.5.1\",\"draft\":false,\"assets\":[{\"name\":\"Rustle-0.5.1-arm64.dmg\",\"size\":10}]}]";

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("{text} should parse"))
    }

    #[test]
    fn a_check_sends_the_remembered_tag_and_keeps_the_new_one() {
        let feed = FakeFeed::new(Ok(FeedReply {
            body: BODY.into(),
            etag: Some("\"next\"".into()),
        }));
        let memory = UpdateMemory {
            etag: Some("\"before\"".into()),
            ..UpdateMemory::default()
        };
        let checked = check(
            &feed,
            &Origin::github(),
            &memory,
            &version("0.5.0"),
            Channel::Stable,
            false,
        )
        .unwrap();
        assert_eq!(feed.asked(), vec![Some("\"before\"".to_string())]);
        assert_eq!(checked.etag, Some("\"next\"".into()));
        assert_eq!(
            checked.release.map(|release| release.version),
            Some(version("0.5.1"))
        );
    }

    #[test]
    fn a_skipped_version_is_hidden_until_the_user_asks() {
        let memory = UpdateMemory {
            skipped: Some(version("0.5.1")),
            ..UpdateMemory::default()
        };
        let run = |manual| {
            let feed = FakeFeed::new(Ok(FeedReply {
                body: BODY.into(),
                etag: Some("bad\ntag".into()),
            }));
            check(
                &feed,
                &Origin::github(),
                &memory,
                &version("0.5.0"),
                Channel::Stable,
                manual,
            )
            .unwrap()
        };
        assert_eq!(
            run(false),
            Checked {
                release: None,
                etag: None
            }
        );
        assert!(run(true).release.is_some());
    }

    #[test]
    fn feed_problems_pass_through_and_a_bad_body_is_unreadable() {
        let origin = Origin::github();
        let memory = UpdateMemory::default();
        let running = version("0.5.0");
        for problem in [Problem::Offline, Problem::RateLimited] {
            let feed = FakeFeed::new(Err(problem));
            assert_eq!(
                check(&feed, &origin, &memory, &running, Channel::Stable, true),
                Err(problem)
            );
        }
        let feed = FakeFeed::new(Ok(FeedReply {
            body: "{\"message\":\"Not Found\"}".into(),
            etag: None,
        }));
        assert_eq!(
            check(&feed, &origin, &memory, &running, Channel::Stable, true),
            Err(Problem::FeedUnreadable)
        );
    }

    #[test]
    fn a_bundle_must_be_the_announced_version_and_an_upgrade() {
        let running = version("0.5.0");
        assert_eq!(gate(&version("0.5.1"), &version("0.5.1"), &running), Ok(()));
        assert_eq!(
            gate(&version("0.5.2"), &version("0.5.1"), &running),
            Err(Problem::WrongVersion)
        );
        assert_eq!(
            gate(&version("0.4.0"), &version("0.5.1"), &running),
            Err(Problem::WrongVersion)
        );
        assert_eq!(
            gate(&version("0.5.0"), &version("0.5.0"), &running),
            Err(Problem::NotNewer)
        );
        assert_eq!(
            gate(&version("0.4.0"), &version("0.4.0"), &running),
            Err(Problem::NotNewer)
        );
        assert_eq!(
            gate(&version("0.5.0"), &version("0.5.0"), &version("0.5.0-rc.2")),
            Ok(())
        );
    }
}
