#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
pub use windows::*;

pub mod sqlite {
    #![allow(unsafe_code)]

    use std::ffi::{c_char, c_int};

    #[repr(C)]
    pub struct RawDatabase {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub struct RawStatement {
        _private: [u8; 0],
    }

    #[cfg_attr(unix, link(name = "sqlite3"))]
    #[cfg_attr(windows, link(name = "winsqlite3", kind = "raw-dylib"))]
    unsafe extern "C" {
        pub fn sqlite3_open_v2(
            filename: *const c_char,
            database: *mut *mut RawDatabase,
            flags: c_int,
            vfs: *const c_char,
        ) -> c_int;
        pub fn sqlite3_close_v2(database: *mut RawDatabase) -> c_int;
        pub fn sqlite3_errmsg(database: *mut RawDatabase) -> *const c_char;
        pub fn sqlite3_extended_errcode(database: *mut RawDatabase) -> c_int;
        pub fn sqlite3_system_errno(database: *mut RawDatabase) -> c_int;
        pub fn sqlite3_busy_timeout(database: *mut RawDatabase, milliseconds: c_int) -> c_int;
        pub fn sqlite3_changes(database: *mut RawDatabase) -> c_int;
        pub fn sqlite3_prepare_v2(
            database: *mut RawDatabase,
            sql: *const c_char,
            bytes: c_int,
            statement: *mut *mut RawStatement,
            tail: *mut *const c_char,
        ) -> c_int;
        pub fn sqlite3_step(statement: *mut RawStatement) -> c_int;
        pub fn sqlite3_finalize(statement: *mut RawStatement) -> c_int;
        pub fn sqlite3_bind_int64(statement: *mut RawStatement, index: c_int, value: i64) -> c_int;
        pub fn sqlite3_bind_text(
            statement: *mut RawStatement,
            index: c_int,
            text: *const c_char,
            bytes: c_int,
            destructor: isize,
        ) -> c_int;
        pub fn sqlite3_bind_null(statement: *mut RawStatement, index: c_int) -> c_int;
        pub fn sqlite3_column_type(statement: *mut RawStatement, column: c_int) -> c_int;
        pub fn sqlite3_column_int64(statement: *mut RawStatement, column: c_int) -> i64;
        pub fn sqlite3_column_text(statement: *mut RawStatement, column: c_int) -> *const u8;
        pub fn sqlite3_column_bytes(statement: *mut RawStatement, column: c_int) -> c_int;
    }
}
