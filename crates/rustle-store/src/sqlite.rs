#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_int};
use std::fmt;
use std::marker::PhantomData;
use std::path::Path;
use std::ptr;

use rustle_session::StoreError;

use crate::platform::sqlite::{
    RawDatabase, RawStatement, sqlite3_bind_int64, sqlite3_bind_null, sqlite3_bind_text,
    sqlite3_busy_timeout, sqlite3_changes, sqlite3_close_v2, sqlite3_column_bytes,
    sqlite3_column_int64, sqlite3_column_text, sqlite3_column_type, sqlite3_errmsg,
    sqlite3_extended_errcode, sqlite3_finalize, sqlite3_open_v2, sqlite3_prepare_v2, sqlite3_step,
    sqlite3_system_errno,
};
use crate::platform::sqlite_path;

const SQLITE_OK: c_int = 0;
const SQLITE_BUSY: c_int = 5;
const SQLITE_IOERR: c_int = 10;
const SQLITE_CANTOPEN: c_int = 14;
const SQLITE_PROTOCOL: c_int = 15;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_NULL: c_int = 5;
const PRIMARY_CODE: c_int = 0xff;
const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;
const SQLITE_OPEN_NOMUTEX: c_int = 0x0000_8000;
const SQLITE_TRANSIENT: isize = -1;
const BUSY_TIMEOUT_MS: c_int = 2_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlError {
    pub message: String,
    pub may_pass: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value<'a> {
    Int(i64),
    Text(&'a str),
    Null,
}

pub struct Connection {
    database: *mut RawDatabase,
}

struct Statement<'c> {
    raw: *mut RawStatement,
    connection: &'c Connection,
}

pub struct Row<'s> {
    raw: *mut RawStatement,
    _statement: PhantomData<&'s ()>,
}

impl fmt::Display for SqlError {
    /// Shows SQLite's message.
    ///
    /// # Arguments
    /// * `f` - The formatter.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SqlError {}

impl From<&str> for SqlError {
    fn from(message: &str) -> Self {
        Self {
            message: message.to_string(),
            may_pass: false,
        }
    }
}

impl From<SqlError> for StoreError {
    fn from(error: SqlError) -> Self {
        if error.may_pass {
            StoreError::Unavailable(error.message)
        } else {
            StoreError::Database(error.message)
        }
    }
}

impl From<i64> for Value<'_> {
    fn from(value: i64) -> Self {
        Value::Int(value)
    }
}

impl<'a> From<&'a str> for Value<'a> {
    fn from(value: &'a str) -> Self {
        Value::Text(value)
    }
}

impl<'a> From<Option<&'a str>> for Value<'a> {
    fn from(value: Option<&'a str>) -> Self {
        value.map_or(Value::Null, Value::Text)
    }
}

impl From<Option<i64>> for Value<'_> {
    fn from(value: Option<i64>) -> Self {
        value.map_or(Value::Null, Value::Int)
    }
}

impl Connection {
    /// Opens or creates a database file.
    ///
    /// # Arguments
    /// * `path` - The database file.
    ///
    /// # Returns
    /// The connection, with a busy timeout.
    ///
    /// # Errors
    /// Returns SQLite's message when the file cannot be opened.
    pub fn open(path: &Path) -> Result<Self, SqlError> {
        let name =
            sqlite_path(path).ok_or_else(|| SqlError::from("SQLite cannot open this path"))?;
        let mut database = ptr::null_mut();
        let flags = SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_NOMUTEX;
        let code = unsafe { sqlite3_open_v2(name.as_ptr(), &mut database, flags, ptr::null()) };
        let connection = Self { database };
        if code != SQLITE_OK {
            return Err(connection.error());
        }
        unsafe { sqlite3_busy_timeout(database, BUSY_TIMEOUT_MS) };
        Ok(connection)
    }

    /// Runs one statement to completion, ignoring rows.
    ///
    /// # Arguments
    /// * `sql` - The statement.
    /// * `params` - Values for `?1`, `?2`, ...
    ///
    /// # Returns
    /// The number of rows changed.
    ///
    /// # Errors
    /// Returns SQLite's message.
    pub fn execute(&self, sql: &str, params: &[Value<'_>]) -> Result<usize, SqlError> {
        let statement = self.prepare(sql, params)?;
        while statement.step()? {}
        Ok(usize::try_from(unsafe { sqlite3_changes(self.database) }).unwrap_or(0))
    }

    /// Runs a query and maps every row.
    ///
    /// # Arguments
    /// * `sql` - The query.
    /// * `params` - Values for `?1`, `?2`, ...
    /// * `map` - Turns a row into a value.
    ///
    /// # Returns
    /// The mapped rows in order.
    ///
    /// # Errors
    /// Returns SQLite's message.
    pub fn query<T>(
        &self,
        sql: &str,
        params: &[Value<'_>],
        mut map: impl FnMut(&Row<'_>) -> T,
    ) -> Result<Vec<T>, SqlError> {
        let statement = self.prepare(sql, params)?;
        let mut rows = Vec::new();
        while statement.step()? {
            rows.push(map(&Row {
                raw: statement.raw,
                _statement: PhantomData,
            }));
        }
        Ok(rows)
    }

    /// Runs a query that yields one integer.
    ///
    /// # Arguments
    /// * `sql` - The query.
    /// * `params` - Values for `?1`, `?2`, ...
    ///
    /// # Returns
    /// The first column of the first row, or `None` without rows.
    ///
    /// # Errors
    /// Returns SQLite's message.
    pub fn query_int(&self, sql: &str, params: &[Value<'_>]) -> Result<Option<i64>, SqlError> {
        Ok(self
            .query(sql, params, |row| row.int(0))?
            .into_iter()
            .next())
    }

    /// Runs several statements separated by semicolons.
    ///
    /// # Arguments
    /// * `sql` - The statements.
    ///
    /// # Errors
    /// Returns SQLite's message from the first failing statement.
    pub fn batch(&self, sql: &str) -> Result<(), SqlError> {
        let text = CString::new(sql).map_err(|_| SqlError::from("SQL contains a NUL byte"))?;
        let mut cursor = text.as_ptr();
        loop {
            let mut raw = ptr::null_mut();
            let mut tail = ptr::null();
            let code =
                unsafe { sqlite3_prepare_v2(self.database, cursor, -1, &mut raw, &mut tail) };
            if code != SQLITE_OK {
                return Err(self.error());
            }
            if raw.is_null() {
                return Ok(());
            }
            let statement = Statement {
                raw,
                connection: self,
            };
            while statement.step()? {}
            drop(statement);
            if tail.is_null() || unsafe { *tail } == 0 {
                return Ok(());
            }
            cursor = tail;
        }
    }

    /// Runs a closure inside an immediate transaction, rolling back when it fails.
    ///
    /// # Arguments
    /// * `body` - The work to do.
    ///
    /// # Returns
    /// The closure's value once committed.
    ///
    /// # Errors
    /// Returns the closure's error or SQLite's message.
    pub fn transaction<T, E: From<SqlError>>(
        &self,
        body: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        self.batch("BEGIN IMMEDIATE")?;
        match body() {
            Ok(value) => {
                self.batch("COMMIT")?;
                Ok(value)
            }
            Err(error) => {
                let _ = self.batch("ROLLBACK");
                Err(error)
            }
        }
    }

    /// Compiles a statement and binds its parameters.
    ///
    /// # Arguments
    /// * `sql` - One statement.
    /// * `params` - Values for `?1`, `?2`, ...
    ///
    /// # Returns
    /// The statement, ready to step.
    ///
    /// # Errors
    /// Returns SQLite's message.
    fn prepare(&self, sql: &str, params: &[Value<'_>]) -> Result<Statement<'_>, SqlError> {
        let text = CString::new(sql).map_err(|_| SqlError::from("SQL contains a NUL byte"))?;
        let mut raw = ptr::null_mut();
        let code = unsafe {
            sqlite3_prepare_v2(self.database, text.as_ptr(), -1, &mut raw, ptr::null_mut())
        };
        if code != SQLITE_OK || raw.is_null() {
            return Err(self.error());
        }
        let statement = Statement {
            raw,
            connection: self,
        };
        for (index, value) in params.iter().enumerate() {
            statement.bind(index + 1, *value)?;
        }
        Ok(statement)
    }

    /// Reads SQLite's last error.
    ///
    /// # Returns
    /// The message with SQLite's own code and the last one the system gave it, and whether a program that is ending can be the cause.
    fn error(&self) -> SqlError {
        if self.database.is_null() {
            return SqlError::from("out of memory");
        }
        let message = unsafe { CStr::from_ptr(sqlite3_errmsg(self.database)) };
        let code = unsafe { sqlite3_extended_errcode(self.database) };
        let system = unsafe { sqlite3_system_errno(self.database) };
        SqlError {
            message: format!(
                "{} (code {code}, system {system})",
                message.to_string_lossy()
            ),
            may_pass: matches!(
                code & PRIMARY_CODE,
                SQLITE_BUSY | SQLITE_IOERR | SQLITE_CANTOPEN | SQLITE_PROTOCOL
            ),
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        unsafe { sqlite3_close_v2(self.database) };
    }
}

impl Statement<'_> {
    /// Binds one parameter.
    ///
    /// # Arguments
    /// * `index` - The 1-based parameter index.
    /// * `value` - The value; text is copied by SQLite.
    ///
    /// # Errors
    /// Returns SQLite's message.
    fn bind(&self, index: usize, value: Value<'_>) -> Result<(), SqlError> {
        let index = c_int::try_from(index).map_err(|_| SqlError::from("too many parameters"))?;
        let code = match value {
            Value::Int(number) => unsafe { sqlite3_bind_int64(self.raw, index, number) },
            Value::Null => unsafe { sqlite3_bind_null(self.raw, index) },
            Value::Text(text) => {
                let length =
                    c_int::try_from(text.len()).map_err(|_| SqlError::from("text too long"))?;
                unsafe {
                    sqlite3_bind_text(
                        self.raw,
                        index,
                        text.as_ptr().cast(),
                        length,
                        SQLITE_TRANSIENT,
                    )
                }
            }
        };
        if code == SQLITE_OK {
            Ok(())
        } else {
            Err(self.connection.error())
        }
    }

    /// Advances to the next row.
    ///
    /// # Returns
    /// True when a row is available, false when the statement is done.
    ///
    /// # Errors
    /// Returns SQLite's message.
    fn step(&self) -> Result<bool, SqlError> {
        match unsafe { sqlite3_step(self.raw) } {
            SQLITE_ROW => Ok(true),
            SQLITE_DONE => Ok(false),
            _ => Err(self.connection.error()),
        }
    }
}

impl Drop for Statement<'_> {
    fn drop(&mut self) {
        unsafe { sqlite3_finalize(self.raw) };
    }
}

impl Row<'_> {
    /// Reads an integer column.
    ///
    /// # Arguments
    /// * `column` - The 0-based column.
    ///
    /// # Returns
    /// The value; NULL reads as 0.
    pub fn int(&self, column: usize) -> i64 {
        let column = c_int::try_from(column).unwrap_or(c_int::MAX);
        unsafe { sqlite3_column_int64(self.raw, column) }
    }

    /// Reads an integer column that may be NULL.
    ///
    /// # Arguments
    /// * `column` - The 0-based column.
    ///
    /// # Returns
    /// The value, or `None` for NULL.
    pub fn opt_int(&self, column: usize) -> Option<i64> {
        (!self.is_null(column)).then(|| self.int(column))
    }

    /// Reads a text column.
    ///
    /// # Arguments
    /// * `column` - The 0-based column.
    ///
    /// # Returns
    /// The text; NULL reads as empty, invalid UTF-8 is replaced.
    pub fn text(&self, column: usize) -> String {
        let column = c_int::try_from(column).unwrap_or(c_int::MAX);
        let pointer = unsafe { sqlite3_column_text(self.raw, column) };
        if pointer.is_null() {
            return String::new();
        }
        let length =
            usize::try_from(unsafe { sqlite3_column_bytes(self.raw, column) }).unwrap_or(0);
        let bytes = unsafe { std::slice::from_raw_parts(pointer, length) };
        String::from_utf8_lossy(bytes).into_owned()
    }

    /// Reads a text column that may be NULL.
    ///
    /// # Arguments
    /// * `column` - The 0-based column.
    ///
    /// # Returns
    /// The text, or `None` for NULL.
    pub fn opt_text(&self, column: usize) -> Option<String> {
        (!self.is_null(column)).then(|| self.text(column))
    }

    /// Tells whether a column is NULL.
    ///
    /// # Arguments
    /// * `column` - The 0-based column.
    ///
    /// # Returns
    /// True for NULL.
    fn is_null(&self, column: usize) -> bool {
        let column = c_int::try_from(column).unwrap_or(c_int::MAX);
        unsafe { sqlite3_column_type(self.raw, column) == SQLITE_NULL }
    }
}
