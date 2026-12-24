use std::backtrace::Backtrace;
use std::fmt::{Display, Write as _};
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::panic::{self, PanicHookInfo};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use rustle_core::format;
use rustle_core::i18n::LanguagePreference;
use rustle_core::ports::SystemPreferences;
use rustle_jobs::civil_utc;
use rustle_session::Redactor;

use crate::platform::{Preferences, alert, create_private_folder, on_native_crash, system_name};
use crate::version::VERSION;

const LOG_FILE: &str = "rustle.log";
const OLD_FILE: &str = "rustle.old.log";
const MAX_BYTES: u64 = 1024 * 1024;
const NO_MESSAGE: &str = "no message";

static FOLDER: Mutex<Option<PathBuf>> = Mutex::new(None);
static STARTING: AtomicBool = AtomicBool::new(false);

struct Crash {
    thread: String,
    place: String,
    message: String,
    addresses: String,
}

/// Starts the log and makes every panic leave a crash file beside it.
///
/// # Arguments
/// * `folder` - The logs folder, created when missing; without it nothing is written.
pub fn start(folder: &Path) {
    if create_private_folder(folder).is_err() {
        return;
    }
    *FOLDER.lock().unwrap_or_else(PoisonError::into_inner) = Some(folder.to_path_buf());
    note(format_args!(
        "Rustle {VERSION} started on {}",
        system_line()
    ));
    let crashes = folder.to_path_buf();
    on_native_crash(move |place, message| report_crash(&crashes, &Crash::here(place, message)));
    let crashes = folder.to_path_buf();
    let previous = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        report_crash(&crashes, &Crash::from_panic(info));
        previous(info);
    }));
}

/// Leaves the crash file, and tells the user when no window has opened yet.
///
/// # Arguments
/// * `folder` - The logs folder.
/// * `crash` - The crash.
fn report_crash(folder: &Path, crash: &Crash) {
    write_crash(folder, crash, SystemTime::now()).ok();
    if STARTING.load(Ordering::SeqCst) {
        explain_failed_start(&crash.message, folder);
    }
}

/// Says whether the app is still starting, when a crash would otherwise look as if nothing had happened.
///
/// # Arguments
/// * `starting` - True until the main window opens.
pub fn starting(starting: bool) {
    STARTING.store(starting, Ordering::SeqCst);
}

/// Tells the user that Rustle could not start, without drawing a window of its own.
///
/// # Arguments
/// * `reason` - What failed.
/// * `folder` - The logs folder.
pub fn explain_failed_start(reason: &str, folder: &Path) {
    let language = LanguagePreference::System.resolve(&Preferences.preferred_languages());
    alert(&format::start_failed(language, reason, folder));
}

/// Adds a line to the log; callers never pass commands, output or secrets.
///
/// # Arguments
/// * `text` - What happened.
pub fn note(text: impl Display) {
    let folder = FOLDER.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(folder) = folder.as_deref() {
        append(folder, &text.to_string(), SystemTime::now(), MAX_BYTES).ok();
    }
}

/// Names the system and processor for the log and the crash files.
///
/// # Returns
/// Text such as `macOS 14.5, aarch64`.
fn system_line() -> String {
    format!("{}, {}", system_name(), std::env::consts::ARCH)
}

/// Adds a line to the log file, keeping one older file once it is full.
///
/// # Arguments
/// * `folder` - The logs folder; a missing one is not created again.
/// * `text` - The line.
/// * `now` - The current time.
/// * `limit` - The size at which the file becomes the older one.
///
/// # Errors
/// Returns the I/O error.
fn append(folder: &Path, text: &str, now: SystemTime, limit: u64) -> io::Result<()> {
    let path = folder.join(LOG_FILE);
    if fs::metadata(&path).is_ok_and(|metadata| metadata.len() >= limit) {
        fs::rename(&path, folder.join(OLD_FILE))?;
    }
    let mut file = OpenOptions::new().append(true).create(true).open(path)?;
    let line = text.replace('\n', " ");
    file.write_all(format!("{} {line}\n", stamp(now)).as_bytes())
}

/// Writes a moment in UTC.
///
/// # Arguments
/// * `now` - The moment.
///
/// # Returns
/// Text such as `2026-12-23T18:05:09Z`.
fn stamp(now: SystemTime) -> String {
    let unix = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let civil = civil_utc(i64::try_from(unix).unwrap_or_default());
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        civil.year,
        civil.month,
        civil.day,
        civil.hour,
        civil.minute,
        unix % 60
    )
}

impl Crash {
    /// Describes a panic from inside the hook.
    ///
    /// # Arguments
    /// * `info` - What the hook received.
    ///
    /// # Returns
    /// The thread, the place, the message without secrets and the addresses of the stack.
    fn from_panic(info: &PanicHookInfo<'_>) -> Self {
        let place = info.location().map(ToString::to_string).unwrap_or_default();
        let message = Redactor::default().text(info.payload_as_str().unwrap_or(NO_MESSAGE));
        Self::here(&place, &message)
    }

    /// Describes a crash of the current thread.
    ///
    /// # Arguments
    /// * `place` - Where it happened.
    /// * `message` - What happened.
    ///
    /// # Returns
    /// Both with the thread and the addresses of its stack.
    fn here(place: &str, message: &str) -> Self {
        Self {
            thread: thread::current().name().unwrap_or("unnamed").to_string(),
            place: place.to_string(),
            message: message.to_string(),
            addresses: format!("{:#}", Backtrace::force_capture()),
        }
    }

    /// Writes the crash as text, with the address of a known function so the others can be found in the symbols.
    ///
    /// # Arguments
    /// * `now` - When it happened.
    ///
    /// # Returns
    /// The file's contents.
    fn report(&self, now: SystemTime) -> String {
        let mut text = format!(
            "Rustle {VERSION}\nSystem: {}\nTime: {}\nThread: {}\nPlace: {}\nMessage: {}\n",
            system_line(),
            stamp(now),
            self.thread,
            self.place,
            self.message
        );
        let anchor = start as fn(&Path);
        write!(
            text,
            "Anchor: {anchor:p} logs::start\n\n{}\n",
            self.addresses
        )
        .ok();
        text
    }
}

/// Saves a crash in a file of its own and mentions it in the log.
///
/// # Arguments
/// * `folder` - The logs folder.
/// * `crash` - The crash.
/// * `now` - When it happened.
///
/// # Returns
/// The file; two crashes in the same second share it.
///
/// # Errors
/// Returns the I/O error.
fn write_crash(folder: &Path, crash: &Crash, now: SystemTime) -> io::Result<PathBuf> {
    create_private_folder(folder)?;
    let name = format!("crash-{}.txt", stamp(now).replace([':', '-'], ""));
    let path = folder.join(&name);
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(&path)?
        .write_all(crash.report(now).as_bytes())?;
    append(folder, &format!("crashed, see {name}"), now, MAX_BYTES)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::Duration;

    use super::*;

    const CRASH_VARIABLE: &str = "RUSTLE_TEST_CRASH";

    fn fresh_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("rustle-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    fn moment(unix: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(unix)
    }

    #[test]
    fn lines_carry_the_time_and_the_file_rotates_once_full() {
        let folder = fresh_folder("logs");
        let missing = append(&folder, "x", moment(0), 100);
        assert!(missing.is_err(), "a purged folder does not come back");
        fs::create_dir_all(&folder).unwrap();
        append(&folder, "one\ntwo", moment(1_766_513_109), 40).unwrap();
        let log = || fs::read_to_string(folder.join(LOG_FILE)).unwrap();
        assert_eq!(log(), "2025-12-23T18:05:09Z one two\n");
        append(&folder, "second line", moment(60), 40).unwrap();
        append(&folder, "third", moment(61), 40).unwrap();
        assert_eq!(log(), "1970-01-01T00:01:01Z third\n");
        let old = fs::read_to_string(folder.join(OLD_FILE)).unwrap();
        assert_eq!(old.lines().count(), 2);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_panic_leaves_a_crash_file_without_secrets() {
        if let Some(folder) = std::env::var_os(CRASH_VARIABLE) {
            start(Path::new(&folder));
            note("still here");
            panic!("export API_TOKEN=abcdef1234567890 failed");
        }
        let folder = fresh_folder("crash");
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "logs::tests::a_panic_leaves_a_crash_file_without_secrets",
            ])
            .env(CRASH_VARIABLE, &folder)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let log = fs::read_to_string(folder.join(LOG_FILE)).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 3, "{log}");
        assert!(lines[0].contains(&format!("Rustle {VERSION} started on ")));
        assert!(lines[1].ends_with("still here"));
        let name = lines[2].rsplit_once(' ').unwrap().1;
        let report = fs::read_to_string(folder.join(name)).unwrap();
        for part in [
            &format!("Rustle {VERSION}\n"),
            "\nSystem: ",
            "\nThread: logs::tests::a_panic",
            &format!("\nPlace: {}:", file!()),
            "\nMessage: export API_TOKEN=",
            "\nAnchor: 0x",
        ] {
            assert!(report.contains(part), "{part:?} in {report}");
        }
        assert!(!report.contains("abcdef1234567890"), "{report}");
        let addresses = report.matches(" 0x").count();
        assert!(addresses > 5, "{report}");
        fs::remove_dir_all(&folder).unwrap();
    }
}
