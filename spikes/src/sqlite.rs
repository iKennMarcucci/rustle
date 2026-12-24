#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_char, c_int};
use std::io::ErrorKind;
use std::path::Path;
use std::ptr;

use crate::log;
use crate::report::Report;

const STORE: &str = include_str!("../../crates/rustle-store/src/store.rs");
const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const OPEN_FLAGS: c_int = 0x0000_0002 | 0x0000_0004 | 0x0000_8000;
const TRANSIENT: isize = -1;
const BUSY_TIMEOUT_MS: c_int = 2_000;
const SECRET: &str = "s3cret-marker-that-must-vanish";
const SESSIONS: i64 = 3;
const COMMANDS: i64 = 400;

#[repr(C)]
struct RawDatabase {
    _private: [u8; 0],
}

#[repr(C)]
struct RawStatement {
    _private: [u8; 0],
}

#[cfg_attr(windows, link(name = "winsqlite3"))]
#[cfg_attr(not(windows), link(name = "sqlite3"))]
unsafe extern "C" {
    fn sqlite3_open_v2(
        filename: *const c_char,
        database: *mut *mut RawDatabase,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_close_v2(database: *mut RawDatabase) -> c_int;
    fn sqlite3_errmsg(database: *mut RawDatabase) -> *const c_char;
    fn sqlite3_busy_timeout(database: *mut RawDatabase, milliseconds: c_int) -> c_int;
    fn sqlite3_changes(database: *mut RawDatabase) -> c_int;
    fn sqlite3_prepare_v2(
        database: *mut RawDatabase,
        sql: *const c_char,
        bytes: c_int,
        statement: *mut *mut RawStatement,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_step(statement: *mut RawStatement) -> c_int;
    fn sqlite3_finalize(statement: *mut RawStatement) -> c_int;
    fn sqlite3_bind_int64(statement: *mut RawStatement, index: c_int, value: i64) -> c_int;
    fn sqlite3_bind_text(
        statement: *mut RawStatement,
        index: c_int,
        text: *const c_char,
        bytes: c_int,
        destructor: isize,
    ) -> c_int;
    fn sqlite3_bind_null(statement: *mut RawStatement, index: c_int) -> c_int;
    fn sqlite3_column_type(statement: *mut RawStatement, column: c_int) -> c_int;
    fn sqlite3_column_int64(statement: *mut RawStatement, column: c_int) -> i64;
    fn sqlite3_column_text(statement: *mut RawStatement, column: c_int) -> *const u8;
    fn sqlite3_column_bytes(statement: *mut RawStatement, column: c_int) -> c_int;
}

struct Database(*mut RawDatabase);

impl Database {
    /// Opens or creates a database file with the store's flags.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Returns
    /// The connection.
    ///
    /// # Errors
    /// Returns SQLite's message.
    fn open(path: &Path) -> Result<Self, String> {
        let name = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let mut database = ptr::null_mut();
        let code =
            unsafe { sqlite3_open_v2(name.as_ptr(), &mut database, OPEN_FLAGS, ptr::null()) };
        let database = Self(database);
        if code != SQLITE_OK {
            return Err(database.error());
        }
        unsafe { sqlite3_busy_timeout(database.0, BUSY_TIMEOUT_MS) };
        Ok(database)
    }

    /// Runs one or more statements with the same parameters, collecting the first column of every row.
    ///
    /// # Arguments
    /// * `sql` - The statements.
    /// * `values` - Values for `?1`, `?2` and so on.
    ///
    /// # Returns
    /// The first column of each row, as text.
    ///
    /// # Errors
    /// Returns SQLite's message.
    fn run(&self, sql: &str, values: &[&str]) -> Result<Vec<String>, String> {
        let text = CString::new(sql).map_err(|error| error.to_string())?;
        let mut cursor = text.as_ptr();
        let mut rows = Vec::new();
        loop {
            let mut statement = ptr::null_mut();
            let mut tail = ptr::null();
            let code = unsafe { sqlite3_prepare_v2(self.0, cursor, -1, &mut statement, &mut tail) };
            if code != SQLITE_OK {
                return Err(self.error());
            }
            if statement.is_null() {
                return Ok(rows);
            }
            let result = self.step(statement, values, &mut rows);
            unsafe { sqlite3_finalize(statement) };
            result?;
            cursor = tail;
        }
    }

    /// Binds a statement and steps it to the end.
    ///
    /// # Arguments
    /// * `statement` - The statement.
    /// * `values` - The parameters; a number is bound as one.
    /// * `rows` - Receives the rows.
    ///
    /// # Errors
    /// Returns SQLite's message.
    fn step(
        &self,
        statement: *mut RawStatement,
        values: &[&str],
        rows: &mut Vec<String>,
    ) -> Result<(), String> {
        for (index, value) in (1..).zip(values) {
            let length = c_int::try_from(value.len()).unwrap_or(0);
            let code = match value.parse() {
                Ok(number) => unsafe { sqlite3_bind_int64(statement, index, number) },
                Err(_) if value.is_empty() => unsafe { sqlite3_bind_null(statement, index) },
                Err(_) => unsafe {
                    sqlite3_bind_text(statement, index, value.as_ptr().cast(), length, TRANSIENT)
                },
            };
            if code != SQLITE_OK {
                return Err(self.error());
            }
        }
        loop {
            match unsafe { sqlite3_step(statement) } {
                SQLITE_ROW => rows.push(row(statement)),
                SQLITE_DONE => return Ok(()),
                _ => return Err(self.error()),
            }
        }
    }

    /// Reads SQLite's last message.
    ///
    /// # Returns
    /// The message.
    fn error(&self) -> String {
        if self.0.is_null() {
            return "out of memory".to_string();
        }
        unsafe { CStr::from_ptr(sqlite3_errmsg(self.0)) }
            .to_string_lossy()
            .into_owned()
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        unsafe { sqlite3_close_v2(self.0) };
    }
}

/// Reads the first column of the current row as text.
///
/// # Arguments
/// * `statement` - The statement.
///
/// # Returns
/// The text, or a description of a NULL.
fn row(statement: *mut RawStatement) -> String {
    let pointer = unsafe { sqlite3_column_text(statement, 0) };
    if pointer.is_null() {
        let kind = unsafe { sqlite3_column_type(statement, 0) };
        let number = unsafe { sqlite3_column_int64(statement, 0) };
        return format!("null, type {kind}, number {number}");
    }
    let length = usize::try_from(unsafe { sqlite3_column_bytes(statement, 0) }).unwrap_or(0);
    let bytes = unsafe { std::slice::from_raw_parts(pointer, length) };
    String::from_utf8_lossy(bytes).into_owned()
}

/// Takes a text constant out of the store's source, so the check runs its exact statements.
///
/// # Arguments
/// * `name` - The constant.
///
/// # Returns
/// Its text, empty when it is not there.
fn constant(name: &str) -> &'static str {
    STORE
        .split_once(&format!("const {name}: &str = \""))
        .and_then(|(_, rest)| rest.split_once("\";"))
        .map_or("", |(text, _)| text)
}

/// C1: runs the store's settings, schema and deletion check on the system's SQLite.
///
/// # Returns
/// The process exit code.
pub fn run() -> i32 {
    let mut report = Report::new("C1 system SQLite");
    let folder = std::env::temp_dir().join(format!("rustle-check-sqlite-{}", std::process::id()));
    let result = std::fs::create_dir_all(&folder)
        .map_err(|error| error.to_string())
        .and_then(|()| check(&mut report, &folder.join("index ñ.sqlite")));
    if let Err(error) = result {
        report.check("SQLite calls", false, &error);
    }
    if let Err(error) = std::fs::remove_dir_all(&folder) {
        log::line(&format!("the test folder stays: {error}"));
    }
    report.finish()
}

/// Does the work of `run` on one database file.
///
/// # Arguments
/// * `report` - Where results go.
/// * `path` - The file.
///
/// # Errors
/// Returns SQLite's message.
fn check(report: &mut Report, path: &Path) -> Result<(), String> {
    let database = Database::open(path)?;
    let one = |sql: &str| {
        database
            .run(sql, &[])
            .map(|rows| rows.first().cloned().unwrap_or_default())
    };
    report.note("version", &one("SELECT sqlite_version()")?);
    report.note(
        "compile options",
        &database.run("PRAGMA compile_options", &[])?.join(" "),
    );
    let settings = constant("CONNECTION_PRAGMAS");
    let layout = constant("LAYOUT_PRAGMAS");
    let schema = [
        constant("SCHEMA"),
        constant("MIGRATE_V3"),
        constant("MIGRATE_V4"),
    ];
    report.check(
        "the store's own statements were found",
        !settings.is_empty() && !layout.is_empty() && schema.iter().all(|text| !text.is_empty()),
        &format!("{settings} {layout}"),
    );
    database.run(settings, &[])?;
    database.run(layout, &[])?;
    let journal = one("PRAGMA journal_mode=WAL")?;
    database.run(&format!("BEGIN IMMEDIATE; {} COMMIT", schema.concat()), &[])?;
    for (name, wanted) in [
        ("foreign_keys", "1"),
        ("secure_delete", "1"),
        ("journal_size_limit", "1048576"),
        ("synchronous", "1"),
        ("page_size", "4096"),
        ("auto_vacuum", "2"),
        ("journal_mode", "wal"),
        ("user_version", "4"),
    ] {
        let value = one(&format!("PRAGMA {name}"))?;
        report.check(&format!("PRAGMA {name}"), value == wanted, &value);
    }
    report.check("write-ahead log", journal == "wal", &journal);
    fill(&database)?;
    one("PRAGMA wal_checkpoint(TRUNCATE)")?;
    let written = residue(path)?;
    report.check(
        "the secret is on disk before deleting",
        copies(&written) > 0,
        &described(&written),
    );
    let before = size(path, "");
    database.run(
        "BEGIN IMMEDIATE; UPDATE sessions SET state = 'deleting'; COMMIT",
        &[],
    )?;
    database.run("BEGIN IMMEDIATE; DELETE FROM sessions; COMMIT", &[])?;
    let changed = unsafe { sqlite3_changes(database.0) };
    let rows = one("SELECT (SELECT COUNT(*) FROM panes) + (SELECT COUNT(*) FROM commands)")?;
    report.check(
        "deleting a session deletes its rows",
        rows == "0",
        &format!("{changed} sessions deleted, {rows} rows left"),
    );
    database.run("PRAGMA incremental_vacuum", &[])?;
    let busy = one("PRAGMA wal_checkpoint(TRUNCATE)")?;
    let free = one("PRAGMA freelist_count")?;
    let after = size(path, "");
    report.check(
        "no free page, no log byte, smaller file",
        busy == "0" && free == "0" && size(path, "-wal") == 0 && after < before,
        &format!(
            "busy {busy}, {free} free pages, log {} bytes, file {before} to {after} bytes",
            size(path, "-wal")
        ),
    );
    let open = residue(path)?;
    let integrity = one("PRAGMA integrity_check")?;
    drop(database);
    let closed = residue(path)?;
    let looked = [&open, &closed].iter().all(|files| {
        files
            .iter()
            .any(|file| file.name.is_empty() && file.bytes > 0)
    });
    report.check(
        "no trace of the secret in any file",
        looked && copies(&open) + copies(&closed) == 0 && integrity == "ok",
        &format!(
            "open: {}; closed: {}; integrity {integrity}",
            described(&open),
            described(&closed)
        ),
    );
    Ok(())
}

/// Stores sessions whose commands hold the secret.
///
/// # Arguments
/// * `database` - The database.
///
/// # Errors
/// Returns SQLite's message.
fn fill(database: &Database) -> Result<(), String> {
    database.run("BEGIN IMMEDIATE", &[])?;
    for session in 1..=SESSIONS {
        let id = session.to_string();
        database.run(
            "INSERT INTO sessions (id, uid, title, created, last_active, state, layout) VALUES (?1, 'uid-' || ?1, ?2, 1, 1, 'open', 'x')",
            &[&id, SECRET],
        )?;
        database.run(
            "INSERT INTO panes (session_id, key, cwd, shell) VALUES (?1, 1, ?2, 'cmd')",
            &[&id, SECRET],
        )?;
        for command in 0..COMMANDS {
            let text = format!("echo {SECRET} {command} {}", "x".repeat(200));
            database.run(
                "INSERT INTO commands (session_id, pane, kind, text, cwd, branch, started, segment, offset, length) VALUES (?1, 1, 0, ?2, ?3, ?4, 1, 1, 0, 1)",
                &[&id, &text, SECRET, ""],
            )?;
        }
    }
    database.run("COMMIT", &[])?;
    Ok(())
}

struct Residue {
    name: &'static str,
    bytes: usize,
    copies: usize,
}

/// Counts how often the secret appears in the database's files.
///
/// # Arguments
/// * `path` - The database file.
///
/// # Returns
/// What each file that exists holds.
///
/// # Errors
/// Returns the reason when a file is there and cannot be read.
fn residue(path: &Path) -> Result<Vec<Residue>, String> {
    let mut found = Vec::new();
    for name in ["", "-wal", "-shm", "-journal"] {
        let bytes = match std::fs::read(beside(path, name)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("file {name:?} could not be read: {error}")),
        };
        found.push(Residue {
            name,
            bytes: bytes.len(),
            copies: bytes
                .windows(SECRET.len())
                .filter(|part| *part == SECRET.as_bytes())
                .count(),
        });
    }
    Ok(found)
}

/// Adds up the copies of the secret.
///
/// # Arguments
/// * `files` - The files.
///
/// # Returns
/// The total.
fn copies(files: &[Residue]) -> usize {
    files.iter().map(|file| file.copies).sum()
}

/// Puts what was read into words.
///
/// # Arguments
/// * `files` - The files.
///
/// # Returns
/// The copies and the bytes read of each file.
fn described(files: &[Residue]) -> String {
    files
        .iter()
        .map(|file| {
            format!(
                "database{} {} copies in {} bytes",
                file.name, file.copies, file.bytes
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Reads the size of one of the database's files.
///
/// # Arguments
/// * `path` - The database file.
/// * `suffix` - Empty, `-wal` or `-shm`.
///
/// # Returns
/// Bytes, 0 when it does not exist.
fn size(path: &Path, suffix: &str) -> u64 {
    std::fs::metadata(beside(path, suffix)).map_or(0, |meta| meta.len())
}

/// Names a file beside the database.
///
/// # Arguments
/// * `path` - The database file.
/// * `suffix` - What follows its name.
///
/// # Returns
/// The path.
fn beside(path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}
