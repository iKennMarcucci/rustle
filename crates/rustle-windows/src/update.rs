use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use rustle_update::{
    Asset, BundleFacts, BundleProbe, Downloader, FeedReply, Installer, Problem, ReleaseFeed,
    Verifier, Version,
};

use crate::edition::OFFICIAL_BUILD;
use crate::signature::{SIGNATURE_SUFFIX, SIGNING_CERTIFICATE, sha1, sha256, signed_by};

pub const INSTALL_COMMAND: &str = if OFFICIAL_BUILD {
    concat!(
        "irm https://raw.githubusercontent.com/iKennMarcucci/rustle/v",
        env!("CARGO_PKG_VERSION"),
        "/packaging/windows/install.ps1 | iex"
    )
} else {
    "start https://github.com/iKennMarcucci/rustle/releases"
};

pub enum Relaunch {
    Open,
    Direct,
}

pub struct Feed;

pub struct Download;

pub struct Verify {
    certificate: &'static [u8],
}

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
    /// Prepares the check of downloads against the certificate in this program.
    ///
    /// # Arguments
    /// * `pin` - The SHA-1 of the certificate official builds are signed with.
    /// * `_folder` - Where macOS opens downloads.
    ///
    /// # Returns
    /// The verifier, or `None` when the pin names another certificate.
    pub fn new(pin: &str, _folder: &Path) -> Option<Self> {
        (sha1(SIGNING_CERTIFICATE)? == pin).then_some(Self {
            certificate: SIGNING_CERTIFICATE,
        })
    }
}

/// Names the detached signature that travels beside a file.
///
/// # Arguments
/// * `file` - The file.
///
/// # Returns
/// Its path with `.p7s` added.
pub fn signature_of(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(SIGNATURE_SUFFIX);
    PathBuf::from(name)
}

impl Verifier for Verify {
    fn image(&self, image: &Path, asset: &Asset) -> Result<(), Problem> {
        let content = fs::read(image).map_err(|_| Problem::SizeMismatch)?;
        if u64::try_from(content.len()).ok() != Some(asset.size) {
            return Err(Problem::SizeMismatch);
        }
        if let Some(expected) = &asset.sha256
            && sha256(&content).as_ref() != Some(expected)
        {
            return Err(Problem::ChecksumMismatch);
        }
        fs::read(signature_of(image))
            .is_ok_and(|signature| signed_by(&content, &signature, self.certificate))
            .then_some(())
            .ok_or(Problem::BadSignature)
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
            official: OFFICIAL_BUILD,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustle_update::{Install as Decision, Reason, decide};

    const PIN: &str = include_str!("../../../packaging/signing-certificate.sha1").trim_ascii();
    const TEST_CERTIFICATE: &[u8] = include_bytes!("../tests/signature/certificate.der");
    const FILE: &[u8] = include_bytes!("../tests/signature/file.txt");
    const SIGNATURE: &[u8] = include_bytes!("../tests/signature/trusted.p7s");

    #[test]
    fn a_download_needs_its_size_its_digest_and_its_signature() {
        let folder = std::env::temp_dir().join(format!("rustle-verify-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let image = folder.join("Rustle ñ.zip");
        fs::write(&image, FILE).unwrap();
        let asset = |size: usize, sha256: Option<String>| Asset {
            name: String::new(),
            url: String::new(),
            size: size as u64,
            sha256,
        };
        let verify = Verify {
            certificate: TEST_CERTIFICATE,
        };
        let right = asset(FILE.len(), sha256(FILE));
        assert_eq!(verify.image(&image, &right), Err(Problem::BadSignature));
        fs::write(signature_of(&image), SIGNATURE).unwrap();
        assert_eq!(verify.image(&image, &right), Ok(()));
        assert_eq!(verify.image(&image, &asset(FILE.len(), None)), Ok(()));
        assert_eq!(
            verify.image(&image, &asset(FILE.len() + 1, None)),
            Err(Problem::SizeMismatch)
        );
        assert_eq!(
            verify.image(&image, &asset(FILE.len(), sha256(b"other"))),
            Err(Problem::ChecksumMismatch)
        );
        let real = Verify::new(PIN, &folder).unwrap();
        assert_eq!(real.image(&image, &right), Err(Problem::BadSignature));
        fs::remove_dir_all(&folder).unwrap();
    }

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
        let verify = Verify::new(PIN, place).unwrap();
        assert_eq!(
            verify.stage(place, &version, &version, place),
            Err(Problem::BadSignature)
        );
        assert_eq!(verify.staged(place), None);
        let install = Install::new(Relaunch::Open);
        assert_eq!(install.swap(place, place), Err(Problem::InstallFailed));
        assert_eq!(install.relaunch(place, place), Err(Problem::InstallFailed));
    }

    #[test]
    fn the_install_command_opens_the_releases_page() {
        assert!(INSTALL_COMMAND.ends_with("https://github.com/iKennMarcucci/rustle/releases"));
    }
}
