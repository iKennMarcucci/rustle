#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rustle_macos::{CodesignVerifier, CurlDownloader, CurlFeed, MacBundleProbe};
use rustle_update::{
    Asset, BundleProbe, Downloader, FeedReply, Problem, ReleaseFeed, Verifier, Version,
};

const PIN: &str = "4db9561d5bacf98a5196ca05518f4ac2055dd312";
const IDENTITY_VARIABLE: &str = "RUSTLE_TEST_SIGN_IDENTITY";
const KEYCHAIN_VARIABLE: &str = "RUSTLE_TEST_SIGN_KEYCHAIN";
const OTHER_PIN_VARIABLE: &str = "RUSTLE_TEST_OTHER_PIN";
static GO_ON: AtomicBool = AtomicBool::new(false);

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!("rustle-update-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn url(&self, name: &str) -> String {
        format!("file://{}", self.join(name).display())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Reply {
    status: &'static str,
    headers: Vec<String>,
    body: Vec<u8>,
    delay: Duration,
}

impl Reply {
    fn new(status: &'static str, body: &str) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.as_bytes().to_vec(),
            delay: Duration::ZERO,
        }
    }

    fn header(mut self, line: &str) -> Self {
        self.headers.push(line.to_string());
        self
    }

    fn slow(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

struct Server {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = seen.clone();
        thread::spawn(move || {
            for reply in replies {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut head = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    head.push_str(&line);
                }
                record.lock().unwrap().push(head);
                let mut text = format!(
                    "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    reply.status,
                    reply.body.len()
                );
                for line in &reply.headers {
                    text.push_str(line);
                    text.push_str("\r\n");
                }
                text.push_str("\r\n");
                let _ = stream.write_all(text.as_bytes());
                let _ = stream.flush();
                let half = reply.body.len() / 2;
                let _ = stream.write_all(&reply.body[..half]);
                let _ = stream.flush();
                thread::sleep(reply.delay);
                let _ = stream.write_all(&reply.body[half..]);
            }
        });
        Self { port, seen }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}/{path}", self.port)
    }

    fn requests(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

fn asset(url: String, size: u64, sha256: Option<&str>) -> Asset {
    Asset {
        name: "Rustle-0.5.1-arm64.dmg".into(),
        url,
        size,
        sha256: sha256.map(str::to_string),
    }
}

#[test]
fn a_feed_file_is_read_and_kept_for_later() {
    let scratch = Scratch::new("feed-file");
    fs::write(scratch.join("releases.json"), "[]").unwrap();
    let cache = scratch.join("cache");
    let feed = CurlFeed::new(&scratch.url("releases.json"), "0.5.0", &cache);
    assert_eq!(
        feed.fetch(None, &GO_ON),
        Ok(FeedReply {
            body: "[]".into(),
            etag: None
        })
    );
    assert_eq!(fs::read_to_string(cache.join("feed.json")).unwrap(), "[]");
    assert_eq!(
        fs::metadata(&cache).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let names: Vec<String> = fs::read_dir(&cache)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["feed.json"]);
    let missing = CurlFeed::new(&scratch.url("nothing.json"), "0.5.0", &cache);
    assert_eq!(missing.fetch(None, &GO_ON), Err(Problem::FeedUnreadable));
    fs::write(scratch.join("big.json"), vec![b' '; 1024 * 1024 + 1]).unwrap();
    let big = CurlFeed::new(&scratch.url("big.json"), "0.5.0", &cache);
    assert_eq!(big.fetch(None, &GO_ON), Err(Problem::FeedUnreadable));
    assert_eq!(fs::read_to_string(cache.join("feed.json")).unwrap(), "[]");
}

#[test]
fn an_unchanged_feed_is_answered_from_the_stored_copy() {
    let scratch = Scratch::new("feed-etag");
    let server = Server::start(vec![
        Reply::new("200 OK", "[1]").header("ETag: W/\"one\""),
        Reply::new("304 Not Modified", ""),
        Reply::new("200 OK", "[2]").header("etag: \"two\""),
    ]);
    let feed = CurlFeed::new(
        &server.url("releases?per_page=20"),
        "0.5.0-rc.1",
        &scratch.join("cache"),
    );
    let first = feed.fetch(Some("\"stale\""), &GO_ON).unwrap();
    assert_eq!(first.body, "[1]");
    assert_eq!(first.etag.as_deref(), Some("W/\"one\""));
    let second = feed.fetch(first.etag.as_deref(), &GO_ON).unwrap();
    assert_eq!(second.body, "[1]");
    assert_eq!(second.etag.as_deref(), Some("W/\"one\""));
    let third = feed.fetch(Some("bad\ntag"), &GO_ON).unwrap();
    assert_eq!(third.body, "[2]");
    assert_eq!(third.etag.as_deref(), Some("\"two\""));
    let requests = server.requests();
    assert!(requests[0].starts_with("GET /releases?per_page=20 HTTP/1.1"));
    assert!(requests[0].contains("User-Agent: Rustle/0.5.0-rc.1\r\n"));
    assert!(requests[0].contains("Accept: application/vnd.github+json\r\n"));
    assert!(!requests[0].contains("If-None-Match"), "{}", requests[0]);
    assert!(requests[1].contains("If-None-Match: W/\"one\"\r\n"));
    assert!(!requests[2].contains("If-None-Match"));
    for request in &requests {
        assert!(!request.to_lowercase().contains("authorization"));
        assert!(!request.to_lowercase().contains("cookie"));
    }
}

#[test]
fn a_rate_limit_is_respected_without_asking_again() {
    let scratch = Scratch::new("feed-limit");
    let server = Server::start(vec![
        Reply::new("403 Forbidden", "{\"message\":\"API rate limit exceeded\"}")
            .header("x-ratelimit-remaining: 0")
            .header("x-ratelimit-reset: 4102444800"),
        Reply::new("200 OK", "[]"),
    ]);
    let feed = CurlFeed::new(&server.url("releases"), "0.5.0", &scratch.join("cache"));
    assert_eq!(feed.fetch(None, &GO_ON), Err(Problem::RateLimited));
    assert_eq!(feed.fetch(None, &GO_ON), Err(Problem::RateLimited));
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn a_check_that_nobody_answers_stops_when_asked_and_keeps_the_stored_copy() {
    let scratch = Scratch::new("feed-cancel");
    let server = Server::start(vec![
        Reply::new("200 OK", "[1]"),
        Reply::new("200 OK", "[2]").slow(Duration::from_secs(20)),
    ]);
    let cache = scratch.join("cache");
    let feed = CurlFeed::new(&server.url("releases"), "0.5.0", &cache);
    assert_eq!(feed.fetch(None, &GO_ON).unwrap().body, "[1]");
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let outcome = thread::scope(|scope| {
        scope.spawn(|| {
            while server.requests().len() < 2 && started.elapsed() < Duration::from_secs(10) {
                thread::sleep(Duration::from_millis(20));
            }
            cancel.store(true, Ordering::Relaxed);
        });
        feed.fetch(None, &cancel)
    });
    assert_eq!(outcome, Err(Problem::FeedUnreadable));
    assert!(started.elapsed() < Duration::from_secs(10));
    let kept: Vec<_> = fs::read_dir(&cache)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(kept, ["feed.json"]);
    assert_eq!(fs::read_to_string(cache.join("feed.json")).unwrap(), "[1]");
}

#[test]
fn server_errors_and_a_dead_address_are_told_apart() {
    let scratch = Scratch::new("feed-errors");
    let server = Server::start(vec![
        Reply::new("500 Internal Server Error", "oops"),
        Reply::new("404 Not Found", "{\"message\":\"Not Found\"}"),
    ]);
    let cache = scratch.join("cache");
    let feed = CurlFeed::new(&server.url("releases"), "0.5.0", &cache);
    assert_eq!(feed.fetch(None, &GO_ON), Err(Problem::FeedUnreadable));
    assert_eq!(feed.fetch(None, &GO_ON), Err(Problem::FeedUnreadable));
    let closed = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let dead = CurlFeed::new(
        &format!("http://127.0.0.1:{closed}/releases"),
        "0.5.0",
        &cache,
    );
    assert_eq!(dead.fetch(None, &GO_ON), Err(Problem::Offline));
    assert!(!cache.join("feed.json").exists());
}

#[test]
fn a_download_lands_complete_or_not_at_all() {
    let scratch = Scratch::new("download");
    fs::write(scratch.join("image.dmg"), vec![7u8; 4096]).unwrap();
    let dest = scratch.join("cache").join("Rustle-0.5.1-arm64.dmg");
    let downloader = CurlDownloader;
    let cancel = AtomicBool::new(false);
    assert_eq!(downloader.received(&dest), 0);
    assert_eq!(
        downloader.download(&asset(scratch.url("image.dmg"), 4096, None), &dest, &cancel),
        Ok(())
    );
    assert_eq!(fs::read(&dest).unwrap(), vec![7u8; 4096]);
    assert_eq!(downloader.received(&dest), 4096);
    assert_eq!(
        downloader.download(
            &asset(scratch.url("missing.dmg"), 4096, None),
            &dest,
            &cancel
        ),
        Err(Problem::DownloadFailed)
    );
    assert!(!dest.exists());
    assert_eq!(
        downloader.download(&asset(scratch.url("image.dmg"), 100, None), &dest, &cancel),
        Err(Problem::DownloadFailed)
    );
    let left: Vec<_> = fs::read_dir(scratch.join("cache")).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_download_stops_when_asked_and_reports_what_arrived() {
    let scratch = Scratch::new("cancel");
    let body = "x".repeat(20_000);
    let server = Server::start(vec![
        Reply::new("200 OK", &body).slow(Duration::from_secs(20)),
    ]);
    let dest = scratch.join("Rustle-0.5.1-arm64.dmg");
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let watched = dest.clone();
    let watcher = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut seen = 0;
        while Instant::now() < deadline {
            seen = CurlDownloader.received(&watched);
            if seen > 0 {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        stop.store(true, Ordering::Relaxed);
        seen
    });
    let started = Instant::now();
    let outcome = CurlDownloader.download(
        &asset(server.url("image.dmg"), 20_000, None),
        &dest,
        &cancel,
    );
    assert_eq!(outcome, Err(Problem::DownloadFailed));
    assert!(started.elapsed() < Duration::from_secs(10));
    let arrived = watcher.join().unwrap();
    assert!((1..=10_000).contains(&arrived), "{arrived}");
    assert!(!dest.exists());
    assert_eq!(CurlDownloader.received(&dest), 0);
}

#[test]
fn an_image_is_refused_for_its_size_its_hash_or_its_signature() {
    let scratch = Scratch::new("image");
    assert!(CodesignVerifier::new("not a pin", &scratch.join("mounts")).is_none());
    let verifier = CodesignVerifier::new(PIN, &scratch.join("mounts")).unwrap();
    let image = scratch.join("image.dmg");
    fs::write(&image, b"not a disk image").unwrap();
    let other_hash = "f3a9d7d9e6a2c0ec07a4c5e3cb8b9d2f8b4b0a6f7f0c6d5e4c3b2a1908172635";
    assert_eq!(
        verifier.image(&image, &asset(String::new(), 15, None)),
        Err(Problem::SizeMismatch)
    );
    assert_eq!(
        verifier.image(
            &scratch.join("missing.dmg"),
            &asset(String::new(), 16, None)
        ),
        Err(Problem::SizeMismatch)
    );
    assert_eq!(
        verifier.image(&image, &asset(String::new(), 16, Some(other_hash))),
        Err(Problem::ChecksumMismatch)
    );
    assert_eq!(
        verifier.image(&image, &asset(String::new(), 16, None)),
        Err(Problem::BadSignature)
    );
    assert_eq!(verifier.staged(&scratch.join("nothing.app")), None);
    assert_eq!(
        verifier.stage(
            &image,
            &Version::parse("0.5.1").unwrap(),
            &Version::parse("0.5.0").unwrap(),
            &scratch.join(".Rustle.app.update")
        ),
        Err(Problem::StageFailed)
    );
    assert!(!scratch.join(".Rustle.app.update").exists());
    let mounts: Vec<_> = fs::read_dir(scratch.join("mounts")).unwrap().collect();
    assert!(mounts.is_empty(), "{mounts:?}");
}

#[test]
fn the_probe_reports_where_a_bundle_lives_and_that_a_loose_copy_is_not_official() {
    let scratch = Scratch::new("probe");
    let binary = scratch.join("Rustle.app/Contents/MacOS/rustle");
    fs::create_dir_all(binary.parent().unwrap()).unwrap();
    fs::write(&binary, "").unwrap();
    let facts = MacBundleProbe::at(Some(binary.clone()), PIN).facts();
    assert_eq!(facts.bundle, Some(scratch.join("Rustle.app")));
    assert!(facts.folder_writable);
    assert!(!facts.read_only_volume);
    assert!(!facts.official);
    fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o555)).unwrap();
    let locked = MacBundleProbe::at(Some(binary), PIN).facts();
    fs::set_permissions(&scratch.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!locked.folder_writable);
    let loose = MacBundleProbe::at(Some(scratch.join("target/release/rustle")), PIN).facts();
    assert_eq!(loose.bundle, None);
    assert!(!loose.folder_writable);
    assert_eq!(MacBundleProbe::at(None, PIN).facts().bundle, None);
    let current = MacBundleProbe::current("not a pin").facts();
    assert!(!current.official);
}

fn run(command: &mut Command) {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn signed_bundle(root: &Path, version: &str, identifier: &str, identity: &str, keychain: &str) {
    let app = root.join("stage").join("Rustle.app");
    let _ = fs::remove_dir_all(root.join("stage"));
    fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    fs::copy(
        std::env::current_exe().unwrap(),
        app.join("Contents/MacOS/rustle"),
    )
    .unwrap();
    fs::write(
        app.join("Contents/Info.plist"),
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{identifier}</string><key>CFBundleExecutable</key><string>rustle</string><key>CFBundleShortVersionString</key><string>{version}</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>\n"
        ),
    )
    .unwrap();
    run(Command::new("/usr/bin/codesign")
        .args([
            "--force",
            "--timestamp=none",
            "--keychain",
            keychain,
            "--sign",
            identity,
        ])
        .arg(&app));
}

fn signed_image(root: &Path, name: &str, identity: &str, keychain: &str) -> PathBuf {
    let image = root.join(name);
    run(Command::new("/usr/bin/hdiutil")
        .args([
            "create", "-quiet", "-volname", "Rustle", "-fs", "HFS+", "-format", "ULMO", "-ov",
        ])
        .arg("-srcfolder")
        .arg(root.join("stage"))
        .arg(&image));
    run(Command::new("/usr/bin/codesign")
        .args([
            "--force",
            "--timestamp=none",
            "--keychain",
            keychain,
            "--sign",
            identity,
        ])
        .arg(&image));
    image
}

#[test]
#[ignore = "needs a throwaway signing identity: RUSTLE_TEST_SIGN_IDENTITY, RUSTLE_TEST_SIGN_KEYCHAIN, RUSTLE_TEST_OTHER_PIN"]
fn a_signed_image_is_verified_staged_and_recognised_again() {
    let identity = std::env::var(IDENTITY_VARIABLE).unwrap();
    let keychain = std::env::var(KEYCHAIN_VARIABLE).unwrap();
    let other_pin = std::env::var(OTHER_PIN_VARIABLE).unwrap();
    let scratch = Scratch::new("signed");
    let verifier = CodesignVerifier::new(&identity, &scratch.join("mounts")).unwrap();
    let stranger = CodesignVerifier::new(&other_pin, &scratch.join("mounts")).unwrap();
    let version = |text: &str| Version::parse(text).unwrap();
    let staging = scratch.join(".Rustle.app.update");
    let sized = |image: &Path| asset(String::new(), fs::metadata(image).unwrap().len(), None);
    let rustle = "io.github.ikennmarcucci.Rustle";

    signed_bundle(&scratch.0, "0.5.1", rustle, &identity, &keychain);
    let image = signed_image(&scratch.0, "good.dmg", &identity, &keychain);
    assert_eq!(verifier.image(&image, &sized(&image)), Ok(()));
    assert_eq!(
        stranger.image(&image, &sized(&image)),
        Err(Problem::BadSignature)
    );
    let mut tampered = fs::read(&image).unwrap();
    let middle = tampered.len() / 3;
    tampered[middle] ^= 1;
    fs::write(scratch.join("tampered.dmg"), &tampered).unwrap();
    assert_eq!(
        verifier.image(&scratch.join("tampered.dmg"), &sized(&image)),
        Err(Problem::BadSignature)
    );

    assert_eq!(
        verifier.stage(&image, &version("0.5.2"), &version("0.5.0"), &staging),
        Err(Problem::WrongVersion)
    );
    assert_eq!(
        verifier.stage(&image, &version("0.5.1"), &version("0.5.1"), &staging),
        Err(Problem::NotNewer)
    );
    assert_eq!(
        verifier.stage(&image, &version("0.5.1"), &version("0.6.0"), &staging),
        Err(Problem::NotNewer)
    );
    assert_eq!(
        stranger.stage(&image, &version("0.5.1"), &version("0.5.0"), &staging),
        Err(Problem::BadSignature)
    );
    assert!(!staging.exists());
    fs::create_dir_all(staging.join("stale")).unwrap();
    assert_eq!(
        verifier.stage(&image, &version("0.5.1"), &version("0.5.0"), &staging),
        Ok(())
    );
    assert!(!staging.join("stale").exists());
    assert_eq!(verifier.staged(&staging), Some(version("0.5.1")));
    assert_eq!(stranger.staged(&staging), None);
    fs::write(
        staging.join("Contents/MacOS/rustle"),
        b"changed after staging",
    )
    .unwrap();
    assert_eq!(verifier.staged(&staging), None);
    fs::remove_dir_all(&staging).unwrap();

    signed_bundle(
        &scratch.0,
        "0.5.1",
        "org.example.Other",
        &identity,
        &keychain,
    );
    let other_app = signed_image(&scratch.0, "other.dmg", &identity, &keychain);
    assert_eq!(
        verifier.stage(&other_app, &version("0.5.1"), &version("0.5.0"), &staging),
        Err(Problem::BadSignature)
    );
    fs::remove_dir_all(scratch.join("stage")).unwrap();
    fs::create_dir_all(scratch.join("stage/Elsewhere.app")).unwrap();
    std::os::unix::fs::symlink("Elsewhere.app", scratch.join("stage/Rustle.app")).unwrap();
    let linked = signed_image(&scratch.0, "linked.dmg", &identity, &keychain);
    assert_eq!(
        verifier.stage(&linked, &version("0.5.1"), &version("0.5.0"), &staging),
        Err(Problem::WrongApp)
    );
    assert!(!staging.exists());
    let mounts: Vec<_> = fs::read_dir(scratch.join("mounts")).unwrap().collect();
    assert!(mounts.is_empty(), "{mounts:?}");
    let left_open = scratch.join("mounts/mount-1-2");
    fs::create_dir(&left_open).unwrap();
    run(Command::new("/usr/bin/hdiutil")
        .args([
            "attach",
            "-quiet",
            "-readonly",
            "-nobrowse",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&left_open)
        .arg(&image));
    fs::create_dir(scratch.join("mounts/other")).unwrap();
    verifier.sweep();
    assert!(!left_open.exists());
    assert!(scratch.join("mounts/other").exists());
}
