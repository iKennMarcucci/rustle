use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use rustle_update::{Asset, Problem, Verifier, Version, gate};

use super::tools::{
    APP_NAME, BUNDLE_ID, CODESIGN, DITTO, HDIUTIL, PLUTIL, SHASUM, bundle_requirement, finish,
    image_requirement, private_dir, succeeds,
};

const INFO_PLIST: &str = "Contents/Info.plist";
const VERSION_KEY: &str = "CFBundleShortVersionString";
const IDENTIFIER_KEY: &str = "CFBundleIdentifier";
const MOUNT_PREFIX: &str = "mount-";

pub struct CodesignVerifier {
    pin: String,
    mounts: PathBuf,
}

struct Mounted(PathBuf);

impl Drop for Mounted {
    fn drop(&mut self) {
        let detach = |force: bool| {
            let mut command = Command::new(HDIUTIL);
            command.args(["detach", "-quiet"]);
            if force {
                command.arg("-force");
            }
            succeeds(command.arg(&self.0))
        };
        if !detach(false) {
            detach(true);
        }
        let _ = fs::remove_dir(&self.0);
    }
}

impl CodesignVerifier {
    /// Makes a verifier bound to one certificate.
    ///
    /// # Arguments
    /// * `pin` - The certificate's SHA-1, 40 lowercase hexadecimal digits.
    /// * `mounts` - The folder images are opened under.
    ///
    /// # Returns
    /// The verifier, or `None` when the pin is not a certificate hash.
    pub fn new(pin: &str, mounts: &Path) -> Option<Self> {
        super::tools::is_pin(pin).then(|| Self {
            pin: pin.to_string(),
            mounts: mounts.to_path_buf(),
        })
    }

    /// Detaches and removes every image an earlier run left open under the mounts folder.
    pub fn sweep(&self) {
        let Ok(entries) = fs::read_dir(&self.mounts) else {
            return;
        };
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(MOUNT_PREFIX)
            {
                drop(Mounted(entry.path()));
            }
        }
    }

    /// Tells whether a bundle is Rustle signed by the pinned certificate.
    ///
    /// # Arguments
    /// * `app` - The bundle.
    ///
    /// # Returns
    /// True when it is a real folder and `codesign` accepts it against the requirement.
    fn trusted(&self, app: &Path) -> bool {
        is_folder(app)
            && succeeds(
                Command::new(CODESIGN)
                    .args(["--verify", "--deep", "--strict"])
                    .arg(bundle_requirement(&self.pin))
                    .arg(app),
            )
    }

    /// Opens an image read-only under the mounts folder, hidden from Finder.
    ///
    /// # Arguments
    /// * `image` - The image.
    ///
    /// # Errors
    /// Returns `StageFailed` when the folder or the mount fails.
    fn mount(&self, image: &Path) -> Result<Mounted, Problem> {
        private_dir(&self.mounts).map_err(|_| Problem::StageFailed)?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.subsec_nanos())
            .unwrap_or_default();
        let point = self
            .mounts
            .join(format!("{MOUNT_PREFIX}{}-{nanos}", std::process::id()));
        fs::create_dir(&point).map_err(|_| Problem::StageFailed)?;
        let attached = succeeds(
            Command::new(HDIUTIL)
                .args(["attach", "-quiet", "-readonly", "-nobrowse", "-noautoopen"])
                .arg("-mountpoint")
                .arg(&point)
                .arg(image),
        );
        if attached {
            Ok(Mounted(point))
        } else {
            let _ = fs::remove_dir(&point);
            Err(Problem::StageFailed)
        }
    }
}

/// Tells whether a path is a real folder, not a link to one.
///
/// # Arguments
/// * `path` - The path.
///
/// # Returns
/// True for a directory that is not a symbolic link.
fn is_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// Reads one text value from a bundle's `Info.plist`.
///
/// # Arguments
/// * `app` - The bundle.
/// * `key` - The key.
///
/// # Returns
/// The value, or `None` when the file or the key is missing.
fn plist_value(app: &Path, key: &str) -> Option<String> {
    let output = finish(
        Command::new(PLUTIL)
            .args(["-extract", key, "raw", "-o", "-"])
            .arg(app.join(INFO_PLIST)),
    )
    .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Reads the version a bundle declares, when the bundle is Rustle.
///
/// # Arguments
/// * `app` - The bundle.
///
/// # Returns
/// The version, or `None` for another identifier or a version that does not parse.
pub fn declared_version(app: &Path) -> Option<Version> {
    (plist_value(app, IDENTIFIER_KEY)? == BUNDLE_ID)
        .then(|| plist_value(app, VERSION_KEY))
        .flatten()
        .and_then(|version| Version::parse(&version))
}

/// Computes a file's SHA-256.
///
/// # Arguments
/// * `file` - The file.
///
/// # Returns
/// The hash in lowercase hex, or `None` when it cannot be read.
pub fn sha256(file: &Path) -> Option<String> {
    let output = finish(Command::new(SHASUM).args(["-a", "256"]).arg(file)).ok()?;
    output.status.success().then_some(())?;
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .map(str::to_string)
}

impl Verifier for CodesignVerifier {
    fn image(&self, image: &Path, asset: &Asset) -> Result<(), Problem> {
        let size = fs::metadata(image)
            .map(|meta| meta.len())
            .unwrap_or_default();
        if size != asset.size {
            return Err(Problem::SizeMismatch);
        }
        if let Some(expected) = &asset.sha256
            && sha256(image).as_deref() != Some(expected.as_str())
        {
            return Err(Problem::ChecksumMismatch);
        }
        let signed = succeeds(
            Command::new(CODESIGN)
                .args(["--verify", "--strict"])
                .arg(image_requirement(&self.pin))
                .arg(image),
        );
        if signed {
            Ok(())
        } else {
            Err(Problem::BadSignature)
        }
    }

    fn stage(
        &self,
        image: &Path,
        expected: &Version,
        running: &Version,
        staging: &Path,
    ) -> Result<(), Problem> {
        let mounted = self.mount(image)?;
        let app = mounted.0.join(APP_NAME);
        if !is_folder(&app) {
            return Err(Problem::WrongApp);
        }
        if !self.trusted(&app) {
            return Err(Problem::BadSignature);
        }
        let found = declared_version(&app).ok_or(Problem::WrongApp)?;
        gate(&found, expected, running)?;
        let _ = fs::remove_dir_all(staging);
        let copied = succeeds(Command::new(DITTO).arg(&app).arg(staging));
        if copied && self.trusted(staging) {
            Ok(())
        } else {
            let _ = fs::remove_dir_all(staging);
            Err(Problem::StageFailed)
        }
    }

    fn staged(&self, staging: &Path) -> Option<Version> {
        self.trusted(staging)
            .then(|| declared_version(staging))
            .flatten()
    }
}
