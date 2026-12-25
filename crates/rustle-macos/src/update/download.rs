use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

use rustle_update::{Asset, Downloader, Problem};

use super::feed::protocol;
use super::tools::{CURL, finish_unless, private_dir};

const TIMEOUT_SECS: &str = "900";
const PART_SUFFIX: &str = ".part";
const OFFLINE_EXITS: [i32; 8] = [5, 6, 7, 28, 35, 52, 55, 56];
const WRITE_EXIT: i32 = 23;

#[derive(Default)]
pub struct CurlDownloader;

/// Names the file a download grows in before it is complete.
///
/// # Arguments
/// * `dest` - The finished file's path.
///
/// # Returns
/// The same path with `.part` added.
fn part_of(dest: &Path) -> PathBuf {
    let mut name = OsString::from(dest.as_os_str());
    name.push(PART_SUFFIX);
    PathBuf::from(name)
}

impl Downloader for CurlDownloader {
    fn download(&self, asset: &Asset, dest: &Path, cancel: &AtomicBool) -> Result<(), Problem> {
        let part = part_of(dest);
        if let Some(folder) = dest.parent() {
            private_dir(folder).map_err(|_| Problem::DownloadFailed)?;
        }
        let _ = fs::remove_file(&part);
        let _ = fs::remove_file(dest);
        let limit = asset.size.to_string();
        let mut command = Command::new(CURL);
        command
            .args([
                "-q",
                "--silent",
                "--show-error",
                "--fail",
                "--location",
                "--tlsv1.2",
            ])
            .args([
                "--proto",
                protocol(&asset.url),
                "--proto-redir",
                protocol(&asset.url),
            ])
            .args(["--max-time", TIMEOUT_SECS, "--max-filesize", &limit])
            .arg("--output")
            .arg(&part)
            .arg("--")
            .arg(&asset.url);
        let ended = finish_unless(&mut command, cancel).ok().flatten();
        let outcome = match ended.and_then(|output| output.status.code()) {
            Some(0) => fs::rename(&part, dest).map_err(|_| Problem::DownloadFailed),
            Some(code) if OFFLINE_EXITS.contains(&code) => Err(Problem::Offline),
            Some(WRITE_EXIT) => Err(Problem::NoSpace),
            _ => Err(Problem::DownloadFailed),
        };
        if outcome.is_err() {
            let _ = fs::remove_file(&part);
        }
        outcome
    }

    fn received(&self, dest: &Path) -> u64 {
        fs::metadata(part_of(dest))
            .or_else(|_| fs::metadata(dest))
            .map(|meta| meta.len())
            .unwrap_or_default()
    }
}
