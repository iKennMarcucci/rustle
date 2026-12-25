use std::fs;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustle_update::{
    Asset, Downloader, FeedReply, MAX_FEED_BYTES, Problem, ReleaseFeed, usable_etag,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use super::{patiently, signature_of};
use crate::dirs::{Folder, known_folder};
use crate::files::create_private_folder;
use crate::signature::SIGNATURE_SUFFIX;

const CURL: &str = "curl.exe";
const CACHED: &str = "feed.json";
const FRESH: &str = "feed.json.part";
const HEADERS: &str = "feed.headers";
const PART_SUFFIX: &str = ".part";
const FEED_SECS: &str = "20";
const DOWNLOAD_SECS: &str = "900";
const MAX_SIGNATURE_BYTES: u64 = 64 * 1024;
const POLL: Duration = Duration::from_millis(100);
const ACCEPT: &str = "Accept: application/vnd.github+json";
const API_VERSION: &str = "X-GitHub-Api-Version: 2022-11-28";
const STATUS_FORMAT: &str = "%{http_code}";
const OFFLINE_EXITS: [i32; 8] = [5, 6, 7, 28, 35, 52, 55, 56];
const WRITE_EXIT: i32 = 23;

pub struct Feed {
    url: String,
    agent: String,
    cache: PathBuf,
    quiet_until: Mutex<u64>,
}

pub struct Download;

/// Prepares a tool that comes with Windows, taken from its own folder and never from the search path.
///
/// # Arguments
/// * `name` - The program's file name.
///
/// # Returns
/// The command, without input or a window.
///
/// # Errors
/// Returns `NotFound` when Windows does not say where its programs are.
pub fn system_tool(name: &str) -> io::Result<Command> {
    let folder = known_folder(Folder::System).ok_or(io::ErrorKind::NotFound)?;
    let mut command = Command::new(folder.join(name));
    command
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    Ok(command)
}

/// Prepares `curl` for one address, held to that address's protocol.
///
/// # Arguments
/// * `url` - The address.
/// * `seconds` - How long it may take.
/// * `limit` - The most bytes it may bring.
/// * `output` - Where they go.
///
/// # Returns
/// The command, to which the address is still to be added.
///
/// # Errors
/// Returns `NotFound` when Windows does not say where its programs are.
fn curl(url: &str, seconds: &str, limit: u64, output: &Path) -> io::Result<Command> {
    let mut command = system_tool(CURL)?;
    command
        .args(["-q", "--silent", "--show-error", "--location", "--tlsv1.2"])
        .args(["--proto", protocol(url), "--proto-redir", protocol(url)])
        .args(["--max-time", seconds, "--max-filesize", &limit.to_string()])
        .arg("--output")
        .arg(output);
    Ok(command)
}

/// Runs `curl` to its end or until it is told to stop.
///
/// # Arguments
/// * `command` - The whole command, which prints little.
/// * `cancel` - Set to true to stop it.
///
/// # Returns
/// What it printed and how it ended, or `None` when it was stopped.
///
/// # Errors
/// Returns the I/O error when it cannot start.
fn finish_unless(command: &mut Command, cancel: &AtomicBool) -> io::Result<Option<Output>> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        if child.try_wait()?.is_some() {
            return child.wait_with_output().map(Some);
        }
        thread::sleep(POLL);
    }
}

/// Names the one protocol `curl` may use for an address.
///
/// # Arguments
/// * `url` - The address.
///
/// # Returns
/// `=https`, `=http` or `=file`.
fn protocol(url: &str) -> &'static str {
    if url.starts_with("file://") {
        "=file"
    } else if url.starts_with("http://") {
        "=http"
    } else {
        "=https"
    }
}

/// Finds a header in the headers `curl` wrote, taking the last response's.
///
/// # Arguments
/// * `headers` - The header dump.
/// * `name` - The header's name in lowercase.
///
/// # Returns
/// Its trimmed value, if present.
fn header(headers: &str, name: &str) -> Option<String> {
    headers.lines().rev().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim().eq_ignore_ascii_case(name)).then(|| value.trim().to_string())
    })
}

/// Reads the current time.
///
/// # Returns
/// Seconds since the Unix epoch.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
}

impl Feed {
    /// Makes a feed reader.
    ///
    /// # Arguments
    /// * `url` - The feed's address.
    /// * `version` - The running version, sent as the user agent.
    /// * `cache` - The folder that keeps the last reply.
    ///
    /// # Returns
    /// The reader.
    pub fn new(url: &str, version: &str, cache: &Path) -> Self {
        Self {
            url: url.to_string(),
            agent: format!("Rustle/{version}"),
            cache: cache.to_path_buf(),
            quiet_until: Mutex::new(0),
        }
    }

    /// Asks for the feed.
    ///
    /// # Arguments
    /// * `etag` - The tag of the stored copy, if there is one.
    /// * `cancel` - Set to true to stop.
    ///
    /// # Returns
    /// What `curl` printed and how it ended, or `None` when it was stopped.
    ///
    /// # Errors
    /// Returns the I/O error when `curl` cannot start.
    fn ask(&self, etag: Option<&str>, cancel: &AtomicBool) -> io::Result<Option<Output>> {
        let fresh = self.cache.join(FRESH);
        let mut command = curl(&self.url, FEED_SECS, MAX_FEED_BYTES, &fresh)?;
        command
            .args(["-H", ACCEPT, "-H", API_VERSION, "-A", &self.agent])
            .arg("--dump-header")
            .arg(self.cache.join(HEADERS))
            .args(["--write-out", STATUS_FORMAT]);
        if let Some(etag) = etag {
            command.args(["-H", &format!("If-None-Match: {etag}")]);
        }
        finish_unless(command.arg("--").arg(&self.url), cancel)
    }

    /// Reads the reply the server said is still current.
    ///
    /// # Arguments
    /// * `etag` - The tag that was sent.
    ///
    /// # Errors
    /// Returns `FeedUnreadable` when the stored copy is gone.
    fn stored(&self, etag: Option<&str>) -> Result<FeedReply, Problem> {
        let body =
            fs::read_to_string(self.cache.join(CACHED)).map_err(|_| Problem::FeedUnreadable)?;
        Ok(FeedReply {
            body,
            etag: etag.map(str::to_string),
        })
    }

    /// Keeps a new reply as the stored copy.
    ///
    /// # Returns
    /// The reply with the tag its headers carry.
    ///
    /// # Errors
    /// Returns `FeedUnreadable` when the reply is too large, not text or cannot be kept.
    fn keep(&self) -> Result<FeedReply, Problem> {
        let fresh = self.cache.join(FRESH);
        let small = fs::metadata(&fresh).is_ok_and(|meta| meta.len() <= MAX_FEED_BYTES);
        let body = small
            .then(|| fs::read_to_string(&fresh).ok())
            .flatten()
            .ok_or(Problem::FeedUnreadable)?;
        patiently(|| fs::rename(&fresh, self.cache.join(CACHED)))
            .map_err(|_| Problem::FeedUnreadable)?;
        let headers = fs::read_to_string(self.cache.join(HEADERS)).unwrap_or_default();
        Ok(FeedReply {
            body,
            etag: header(&headers, "etag").filter(|etag| usable_etag(etag)),
        })
    }

    /// Remembers until when the server asked not to be called again.
    fn rest(&self) {
        let headers = fs::read_to_string(self.cache.join(HEADERS)).unwrap_or_default();
        let reset = header(&headers, "x-ratelimit-reset").and_then(|reset| reset.parse().ok());
        if let (Some(reset), Ok(mut until)) = (reset, self.quiet_until.lock()) {
            *until = reset;
        }
    }
}

impl ReleaseFeed for Feed {
    fn fetch(&self, etag: Option<&str>, cancel: &AtomicBool) -> Result<FeedReply, Problem> {
        if self.quiet_until.lock().is_ok_and(|until| now() < *until) {
            return Err(Problem::RateLimited);
        }
        create_private_folder(&self.cache).map_err(|_| Problem::FeedUnreadable)?;
        let etag = etag.filter(|etag| usable_etag(etag) && self.cache.join(CACHED).is_file());
        let _ = fs::remove_file(self.cache.join(FRESH));
        let ended = self.ask(etag, cancel).ok().flatten();
        let (code, status) = ended.map_or((None, String::new()), |output| {
            let status = String::from_utf8_lossy(&output.stdout);
            (output.status.code(), status.trim().to_string())
        });
        let result = match (code, status.as_str()) {
            (Some(0), "200" | "000") => self.keep(),
            (Some(0), "304") => self.stored(etag),
            (Some(0), "403" | "429") => {
                self.rest();
                Err(Problem::RateLimited)
            }
            (Some(code), _) if OFFLINE_EXITS.contains(&code) => Err(Problem::Offline),
            _ => Err(Problem::FeedUnreadable),
        };
        for left in [FRESH, HEADERS] {
            let _ = patiently(|| fs::remove_file(self.cache.join(left)));
        }
        result
    }
}

/// Names the file a download grows in before it is complete.
///
/// # Arguments
/// * `dest` - The finished file's path.
///
/// # Returns
/// The same path with `.part` added.
fn part_of(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_owned();
    name.push(PART_SUFFIX);
    PathBuf::from(name)
}

/// Brings one file, which appears under its name only when it is complete.
///
/// # Arguments
/// * `url` - Where it is.
/// * `limit` - The most bytes it may have.
/// * `dest` - Where it goes.
/// * `cancel` - Set to true to stop.
///
/// # Errors
/// Returns `Offline`, `NoSpace` or `DownloadFailed`; nothing is left then.
fn bring(url: &str, limit: u64, dest: &Path, cancel: &AtomicBool) -> Result<(), Problem> {
    let part = part_of(dest);
    let _ = fs::remove_file(&part);
    let _ = fs::remove_file(dest);
    let ended = curl(url, DOWNLOAD_SECS, limit, &part)
        .and_then(|mut command| finish_unless(command.args(["--fail", "--", url]), cancel))
        .ok()
        .flatten();
    let outcome = match ended.and_then(|output| output.status.code()) {
        Some(0) => patiently(|| fs::rename(&part, dest)).map_err(|_| Problem::DownloadFailed),
        Some(code) if OFFLINE_EXITS.contains(&code) => Err(Problem::Offline),
        Some(WRITE_EXIT) => Err(Problem::NoSpace),
        _ => Err(Problem::DownloadFailed),
    };
    if outcome.is_err() {
        let _ = patiently(|| fs::remove_file(&part));
    }
    outcome
}

impl Downloader for Download {
    fn download(&self, asset: &Asset, dest: &Path, cancel: &AtomicBool) -> Result<(), Problem> {
        if let Some(folder) = dest.parent() {
            create_private_folder(folder).map_err(|_| Problem::DownloadFailed)?;
        }
        let signature = signature_of(dest);
        let address = format!("{}{SIGNATURE_SUFFIX}", asset.url);
        let _ = fs::remove_file(dest);
        bring(&address, MAX_SIGNATURE_BYTES, &signature, cancel)?;
        bring(&asset.url, asset.size, dest, cancel).inspect_err(|_| {
            let _ = fs::remove_file(&signature);
        })
    }

    fn received(&self, dest: &Path) -> u64 {
        fs::metadata(part_of(dest))
            .or_else(|_| fs::metadata(dest))
            .map(|meta| meta.len())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::time::Instant;

    use super::super::tests::Scratch;
    use super::*;

    #[test]
    fn a_feed_and_a_download_on_this_disk_are_brought_too() {
        let root = std::env::temp_dir().join(format!("rustle-feed-{}", std::process::id()));
        let scratch = Scratch(root);
        let address =
            |name: &str| format!("file:///{}", scratch.0.join(name).display()).replace('\\', "/");
        scratch.write("feed/list.json", "[]");
        scratch.write("feed/file.zip", "archive");
        scratch.write("feed/file.zip.p7s", "signature");
        let cache = scratch.0.join("cache");
        let feed = Feed::new(&address("feed/list.json"), "0.6.0", &cache);
        let cancel = AtomicBool::new(false);
        assert_eq!(feed.fetch(None, &cancel).unwrap().body, "[]");
        let asset = Asset {
            name: "file.zip".into(),
            url: address("feed/file.zip"),
            size: 7,
            sha256: None,
        };
        let dest = cache.join("file.zip");
        Download.download(&asset, &dest, &cancel).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"archive");
        assert_eq!(fs::read(signature_of(&dest)).unwrap(), b"signature");
        let kept = ["feed.json", "file.zip", "file.zip.p7s"];
        assert_eq!(scratch.list("cache"), kept);
    }

    #[test]
    fn a_check_that_nobody_answers_stops_when_asked_and_leaves_nothing() {
        let root = std::env::temp_dir().join(format!("rustle-silent-{}", std::process::id()));
        let scratch = Scratch(root);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/list.json", listener.local_addr().unwrap());
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancel);
        let server = thread::spawn(move || {
            let connection = listener.accept().unwrap();
            stop.store(true, Ordering::Relaxed);
            connection
        });
        let started = Instant::now();
        let feed = Feed::new(&address, "0.6.0", &scratch.0.join("cache"));
        assert_eq!(feed.fetch(None, &cancel), Err(Problem::FeedUnreadable));
        assert!(started.elapsed() < Duration::from_secs(10));
        drop(server.join().unwrap());
        assert!(scratch.list("cache").is_empty());
    }

    #[test]
    fn headers_are_found_whatever_their_case_and_the_last_response_wins() {
        let dump = "HTTP/1.1 301 Moved\r\nETag: \"old\"\r\n\r\nHTTP/1.1 200 OK\r\nEtag:  W/\"new\" \r\nX-RateLimit-Reset: 1800000000\r\n\r\n";
        assert_eq!(header(dump, "etag"), Some("W/\"new\"".into()));
        assert_eq!(header(dump, "x-ratelimit-reset"), Some("1800000000".into()));
        assert_eq!(header(dump, "retry-after"), None);
        assert_eq!(header("", "etag"), None);
    }

    #[test]
    fn curl_is_held_to_the_scheme_of_the_address() {
        assert_eq!(protocol("https://api.github.com/x"), "=https");
        assert_eq!(protocol("http://127.0.0.1:9/x"), "=http");
        assert_eq!(protocol("file:///C:/feed.json"), "=file");
        assert_eq!(protocol("ftp://x"), "=https");
    }

    #[test]
    fn tools_come_from_the_folder_of_windows() {
        for name in [CURL, "tar.exe"] {
            let command = system_tool(name).unwrap();
            let program = Path::new(command.get_program());
            assert!(program.is_absolute() && program.is_file(), "{program:?}");
        }
    }
}
