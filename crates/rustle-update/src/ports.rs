use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::eligibility::BundleFacts;
use crate::feed::Asset;
use crate::memory::UpdateMemory;
use crate::problem::Problem;
use crate::version::Version;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedReply {
    pub body: String,
    pub etag: Option<String>,
}

pub trait ReleaseFeed: Send + Sync {
    /// Reads the feed, reusing the stored copy when the server says it has not changed and stopping when asked to.
    ///
    /// # Arguments
    /// * `etag` - The tag of the last reply, if one is remembered.
    /// * `cancel` - Set to true to stop.
    ///
    /// # Returns
    /// The feed's text and the tag to remember.
    ///
    /// # Errors
    /// Returns `Offline`, `RateLimited` or `FeedUnreadable`, the last one also when it was stopped.
    fn fetch(&self, etag: Option<&str>, cancel: &AtomicBool) -> Result<FeedReply, Problem>;
}

pub trait Downloader: Send + Sync {
    /// Downloads a disk image to a file, stopping when asked to.
    ///
    /// # Arguments
    /// * `asset` - What to download.
    /// * `dest` - Where the finished file goes.
    /// * `cancel` - Set to true to stop.
    ///
    /// # Errors
    /// Returns `Offline`, `NoSpace` or `DownloadFailed`; nothing is left at `dest` then.
    fn download(&self, asset: &Asset, dest: &Path, cancel: &AtomicBool) -> Result<(), Problem>;

    /// Tells how much of a download has arrived.
    ///
    /// # Arguments
    /// * `dest` - The destination given to `download`.
    ///
    /// # Returns
    /// The bytes on disk so far.
    fn received(&self, dest: &Path) -> u64;
}

pub trait Verifier: Send + Sync {
    /// Checks a downloaded image: its size, its hash when one was announced, and its signature.
    ///
    /// # Arguments
    /// * `image` - The downloaded file.
    /// * `asset` - What the feed announced.
    ///
    /// # Errors
    /// Returns `SizeMismatch`, `ChecksumMismatch` or `BadSignature`.
    fn image(&self, image: &Path, asset: &Asset) -> Result<(), Problem>;

    /// Opens a verified image, checks the app inside and copies it to the staging path.
    ///
    /// # Arguments
    /// * `image` - The verified image.
    /// * `expected` - The version announced.
    /// * `running` - The version that is running.
    /// * `staging` - Where the copy waits.
    ///
    /// # Errors
    /// Returns `WrongApp`, `BadSignature`, `WrongVersion`, `NotNewer`, `NoSpace` or `StageFailed`; nothing is left at `staging` then.
    fn stage(
        &self,
        image: &Path,
        expected: &Version,
        running: &Version,
        staging: &Path,
    ) -> Result<(), Problem>;

    /// Checks a bundle left at the staging path by an earlier run.
    ///
    /// # Arguments
    /// * `staging` - The staging path.
    ///
    /// # Returns
    /// Its version when it is Rustle signed by the pinned certificate, else `None`.
    fn staged(&self, staging: &Path) -> Option<Version>;

    /// Closes the images an earlier run left open.
    fn sweep(&self);
}

pub trait Installer: Send + Sync {
    /// Puts the staged bundle in place of the installed one, which ends up at the staging path.
    ///
    /// # Arguments
    /// * `staging` - The staged bundle.
    /// * `installed` - The installed bundle.
    ///
    /// # Errors
    /// Returns `InstallFailed` or `FilesInUse`; the installed bundle is where it was then.
    fn swap(&self, staging: &Path, installed: &Path) -> Result<(), Problem>;

    /// Finishes or undoes a swap that was cut short and removes what earlier ones left; by default nothing can be.
    ///
    /// # Arguments
    /// * `staging` - Where updates wait.
    /// * `installed` - What is installed.
    ///
    /// # Returns
    /// Why the last swap was called off, once, when the user has not been told yet.
    fn settle(&self, _staging: &Path, _installed: &Path) -> Option<Problem> {
        None
    }

    /// Removes a bundle or a leftover folder; a missing path is fine.
    ///
    /// # Arguments
    /// * `path` - What to remove.
    fn discard(&self, path: &Path);

    /// Starts the bundle once this process has ended, after removing a leftover.
    ///
    /// # Arguments
    /// * `bundle` - The bundle to start.
    /// * `leftover` - The old bundle to remove first.
    ///
    /// # Errors
    /// Returns `InstallFailed` when the helper cannot start.
    fn relaunch(&self, bundle: &Path, leftover: &Path) -> Result<(), Problem>;
}

pub trait BundleProbe: Send + Sync {
    /// Looks at the bundle Rustle runs from.
    ///
    /// # Returns
    /// What decides whether it may replace itself.
    fn facts(&self) -> BundleFacts;
}

pub trait MemoryRepo: Send + Sync {
    /// Reads what the updater remembers between launches.
    ///
    /// # Returns
    /// The memory, cleaned of unusable values; empty when nothing is saved.
    fn load(&self) -> UpdateMemory;

    /// Saves what the updater remembers.
    ///
    /// # Arguments
    /// * `memory` - The memory.
    ///
    /// # Errors
    /// Returns the write error's text.
    fn save(&self, memory: &UpdateMemory) -> Result<(), String>;
}
