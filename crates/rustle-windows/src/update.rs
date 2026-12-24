use std::path::Path;
use std::sync::atomic::AtomicBool;

use rustle_update::{
    Asset, BundleFacts, BundleProbe, Downloader, FeedReply, Installer, Problem, ReleaseFeed,
    Verifier, Version,
};

pub const INSTALL_COMMAND: &str = "start https://github.com/iKennMarcucci/rustle/releases";

pub enum Relaunch {
    Open,
    Direct,
}

pub struct Feed;

pub struct Download;

pub struct Verify;

pub struct Install;

pub struct Probe;

impl Feed {
    /// Makes a feed that this copy, which does not update itself, never reads.
    ///
    /// # Arguments
    /// * `_url` - The feed's address.
    /// * `_version` - The running version.
    /// * `_cache` - Where replies would be kept.
    ///
    /// # Returns
    /// The feed.
    pub fn new(_url: &str, _version: &str, _cache: &Path) -> Self {
        Self
    }
}

impl ReleaseFeed for Feed {
    fn fetch(&self, _etag: Option<&str>) -> Result<FeedReply, Problem> {
        Err(Problem::FeedUnreadable)
    }
}

impl Downloader for Download {
    fn download(&self, _asset: &Asset, _dest: &Path, _cancel: &AtomicBool) -> Result<(), Problem> {
        Err(Problem::DownloadFailed)
    }

    fn received(&self, _dest: &Path) -> u64 {
        0
    }
}

impl Verify {
    /// Would check downloads against a certificate, which this version cannot.
    ///
    /// # Arguments
    /// * `_pin` - The certificate official builds are signed with.
    /// * `_folder` - Where downloads are opened.
    ///
    /// # Returns
    /// Always `None`.
    pub fn new(_pin: &str, _folder: &Path) -> Option<Self> {
        None
    }
}

impl Verifier for Verify {
    fn image(&self, _image: &Path, _asset: &Asset) -> Result<(), Problem> {
        Err(Problem::BadSignature)
    }

    fn stage(
        &self,
        _image: &Path,
        _expected: &Version,
        _running: &Version,
        _staging: &Path,
    ) -> Result<(), Problem> {
        Err(Problem::BadSignature)
    }

    fn staged(&self, _staging: &Path) -> Option<Version> {
        None
    }

    fn sweep(&self) {}
}

impl Install {
    /// Makes an installer that refuses, because this copy does not update itself.
    ///
    /// # Arguments
    /// * `_relaunch` - How the new copy would start.
    ///
    /// # Returns
    /// The installer.
    pub fn new(_relaunch: Relaunch) -> Self {
        Self
    }
}

impl Installer for Install {
    fn swap(&self, _staging: &Path, _installed: &Path) -> Result<(), Problem> {
        Err(Problem::InstallFailed)
    }

    fn discard(&self, _path: &Path) {}

    fn relaunch(&self, _bundle: &Path, _leftover: &Path) -> Result<(), Problem> {
        Err(Problem::InstallFailed)
    }
}

impl Probe {
    /// Makes a probe of the running copy.
    ///
    /// # Arguments
    /// * `_pin` - The certificate official builds are signed with.
    ///
    /// # Returns
    /// The probe.
    pub fn current(_pin: &str) -> Self {
        Self
    }
}

impl BundleProbe for Probe {
    fn facts(&self) -> BundleFacts {
        BundleFacts {
            bundle: None,
            read_only_volume: false,
            folder_writable: false,
            official: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustle_update::{Install as Decision, Reason, decide};

    #[test]
    fn this_copy_says_that_it_does_not_update_itself() {
        let facts = Probe::current("").facts();
        assert_eq!(decide(&facts), Decision::Refused(Reason::NotBundled));
    }

    #[test]
    fn every_step_of_an_update_is_refused() {
        let place = Path::new("x");
        let version = Version::parse("0.6.0").unwrap();
        assert_eq!(
            Feed::new("", "", place).fetch(None).err(),
            Some(Problem::FeedUnreadable)
        );
        let asset = Asset {
            name: String::new(),
            url: String::new(),
            size: 0,
            sha256: None,
        };
        assert_eq!(
            Download.download(&asset, place, &AtomicBool::new(false)),
            Err(Problem::DownloadFailed)
        );
        assert_eq!(Download.received(place), 0);
        assert!(Verify::new("", place).is_none());
        assert_eq!(Verify.image(place, &asset), Err(Problem::BadSignature));
        assert_eq!(
            Verify.stage(place, &version, &version, place),
            Err(Problem::BadSignature)
        );
        assert_eq!(Verify.staged(place), None);
        let install = Install::new(Relaunch::Open);
        assert_eq!(install.swap(place, place), Err(Problem::InstallFailed));
        assert_eq!(install.relaunch(place, place), Err(Problem::InstallFailed));
    }

    #[test]
    fn the_install_command_opens_the_releases_page() {
        assert!(INSTALL_COMMAND.ends_with("https://github.com/iKennMarcucci/rustle/releases"));
    }
}
