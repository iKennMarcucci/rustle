use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

use rustle_update::{FeedReply, MAX_FEED_BYTES, Problem, ReleaseFeed, usable_etag};

use super::tools::{CURL, finish_unless, private_dir};

const CACHED: &str = "feed.json";
const FRESH: &str = "feed.json.part";
const HEADERS: &str = "feed.headers";
const TIMEOUT_SECS: &str = "20";
const ACCEPT: &str = "Accept: application/vnd.github+json";
const API_VERSION: &str = "X-GitHub-Api-Version: 2022-11-28";
const STATUS_FORMAT: &str = "%{http_code}";
const OFFLINE_EXITS: [i32; 8] = [5, 6, 7, 28, 35, 52, 55, 56];

pub struct CurlFeed {
    url: String,
    agent: String,
    cache: PathBuf,
    quiet_until: Mutex<u64>,
}

impl CurlFeed {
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
        fs::rename(&fresh, self.cache.join(CACHED)).map_err(|_| Problem::FeedUnreadable)?;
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

/// Finds a header in the headers `curl` wrote, taking the last response's.
///
/// # Arguments
/// * `headers` - The header dump.
/// * `name` - The header's name in lowercase.
///
/// # Returns
/// Its trimmed value, if present.
pub fn header(headers: &str, name: &str) -> Option<String> {
    headers.lines().rev().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim().eq_ignore_ascii_case(name)).then(|| value.trim().to_string())
    })
}

/// Names the one protocol `curl` may use for an address.
///
/// # Arguments
/// * `url` - The address.
///
/// # Returns
/// `=https`, `=http` or `=file`.
pub fn protocol(url: &str) -> &'static str {
    if url.starts_with("file://") {
        "=file"
    } else if url.starts_with("http://") {
        "=http"
    } else {
        "=https"
    }
}

impl ReleaseFeed for CurlFeed {
    fn fetch(&self, etag: Option<&str>, cancel: &AtomicBool) -> Result<FeedReply, Problem> {
        if self.quiet_until.lock().is_ok_and(|until| now() < *until) {
            return Err(Problem::RateLimited);
        }
        private_dir(&self.cache).map_err(|_| Problem::FeedUnreadable)?;
        let etag = etag.filter(|etag| usable_etag(etag) && self.cache.join(CACHED).is_file());
        let limit = MAX_FEED_BYTES.to_string();
        let mut command = Command::new(CURL);
        command
            .args(["-q", "--silent", "--show-error", "--location", "--tlsv1.2"])
            .args([
                "--proto",
                protocol(&self.url),
                "--proto-redir",
                protocol(&self.url),
            ])
            .args(["--max-time", TIMEOUT_SECS, "--max-filesize", &limit])
            .args(["-H", ACCEPT, "-H", API_VERSION, "-A", &self.agent])
            .arg("--dump-header")
            .arg(self.cache.join(HEADERS))
            .arg("--output")
            .arg(self.cache.join(FRESH))
            .args(["--write-out", STATUS_FORMAT]);
        if let Some(etag) = etag {
            command.args(["-H", &format!("If-None-Match: {etag}")]);
        }
        command.arg("--").arg(&self.url);
        let _ = fs::remove_file(self.cache.join(FRESH));
        let ended = finish_unless(&mut command, cancel).ok().flatten();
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
        let _ = fs::remove_file(self.cache.join(FRESH));
        let _ = fs::remove_file(self.cache.join(HEADERS));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_are_found_whatever_their_case_and_the_last_response_wins() {
        let dump = "HTTP/1.1 301 Moved\r\nETag: \"old\"\r\n\r\nHTTP/1.1 200 OK\r\ncontent-type: application/json\r\nEtag:  W/\"new\" \r\nX-RateLimit-Reset: 1800000000\r\n\r\n";
        assert_eq!(header(dump, "etag"), Some("W/\"new\"".into()));
        assert_eq!(header(dump, "x-ratelimit-reset"), Some("1800000000".into()));
        assert_eq!(header(dump, "retry-after"), None);
        assert_eq!(header("", "etag"), None);
    }

    #[test]
    fn curl_is_held_to_the_scheme_of_the_address() {
        assert_eq!(protocol("https://api.github.com/x"), "=https");
        assert_eq!(protocol("http://127.0.0.1:9/x"), "=http");
        assert_eq!(protocol("file:///tmp/feed.json"), "=file");
        assert_eq!(protocol("ftp://x"), "=https");
    }
}
