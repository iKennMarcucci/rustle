use rustle_core::settings::UpdateChannel;

use crate::version::Version;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Channel {
    Stable,
    Prerelease,
}

impl Channel {
    /// Picks the channel a build follows.
    ///
    /// # Arguments
    /// * `choice` - The user's setting.
    /// * `running` - The version that is running.
    ///
    /// # Returns
    /// The chosen channel; with no choice, pre-releases for a pre-release build and stable otherwise.
    pub fn resolve(choice: UpdateChannel, running: &Version) -> Self {
        match choice {
            UpdateChannel::Stable => Channel::Stable,
            UpdateChannel::Prerelease => Channel::Prerelease,
            UpdateChannel::Auto if running.is_prerelease() => Channel::Prerelease,
            UpdateChannel::Auto => Channel::Stable,
        }
    }

    /// Tells whether the channel offers a version.
    ///
    /// # Arguments
    /// * `version` - A published version.
    ///
    /// # Returns
    /// True for every version on the pre-release channel and for stable versions on the stable one.
    pub fn allows(self, version: &Version) -> bool {
        self == Channel::Prerelease || !version.is_prerelease()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("{text} should parse"))
    }

    #[test]
    fn with_no_choice_the_channel_follows_the_build() {
        let stable = version("0.5.0");
        let candidate = version("0.5.0-rc.1");
        assert_eq!(
            Channel::resolve(UpdateChannel::Auto, &stable),
            Channel::Stable
        );
        assert_eq!(
            Channel::resolve(UpdateChannel::Auto, &candidate),
            Channel::Prerelease
        );
        assert_eq!(
            Channel::resolve(UpdateChannel::Stable, &candidate),
            Channel::Stable
        );
        assert_eq!(
            Channel::resolve(UpdateChannel::Prerelease, &stable),
            Channel::Prerelease
        );
    }

    #[test]
    fn the_stable_channel_never_offers_a_pre_release() {
        assert!(Channel::Stable.allows(&version("0.5.1")));
        assert!(!Channel::Stable.allows(&version("0.5.1-rc.1")));
        assert!(Channel::Prerelease.allows(&version("0.5.1")));
        assert!(Channel::Prerelease.allows(&version("0.5.1-rc.1")));
    }
}
