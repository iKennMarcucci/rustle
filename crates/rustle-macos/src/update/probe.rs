use std::path::{Path, PathBuf};
use std::process::Command;

use rustle_update::{BundleFacts, BundleProbe, bundle_of};

use super::sys::{on_read_only_volume, writable};
use super::tools::{CODESIGN, bundle_requirement, is_pin, succeeds};

pub struct MacBundleProbe {
    executable: Option<PathBuf>,
    pin: String,
}

impl MacBundleProbe {
    /// Makes a probe for the running process.
    ///
    /// # Arguments
    /// * `pin` - The certificate hash official builds are signed with.
    ///
    /// # Returns
    /// The probe.
    pub fn current(pin: &str) -> Self {
        Self::at(std::env::current_exe().ok(), pin)
    }

    /// Makes a probe for a given binary.
    ///
    /// # Arguments
    /// * `executable` - The binary's path, when known.
    /// * `pin` - The certificate hash official builds are signed with.
    ///
    /// # Returns
    /// The probe.
    pub fn at(executable: Option<PathBuf>, pin: &str) -> Self {
        Self {
            executable,
            pin: pin.to_string(),
        }
    }

    /// Tells whether a bundle is signed by the pinned certificate.
    ///
    /// # Arguments
    /// * `bundle` - The bundle.
    ///
    /// # Returns
    /// True when the pin is a certificate hash and `codesign` accepts the bundle against it.
    fn official(&self, bundle: &Path) -> bool {
        is_pin(&self.pin)
            && succeeds(
                Command::new(CODESIGN)
                    .args(["--verify", "--strict"])
                    .arg(bundle_requirement(&self.pin))
                    .arg(bundle),
            )
    }
}

impl BundleProbe for MacBundleProbe {
    fn facts(&self) -> BundleFacts {
        let bundle = self.executable.as_deref().and_then(bundle_of);
        let folder = bundle.as_deref().and_then(Path::parent);
        BundleFacts {
            read_only_volume: folder.is_some_and(on_read_only_volume),
            folder_writable: folder.is_some_and(writable),
            official: bundle
                .as_deref()
                .is_some_and(|bundle| self.official(bundle)),
            bundle,
        }
    }
}
