#![cfg(windows)]
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::ptr;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CommitTransaction, CreateTransaction, FileDispositionInfoEx, FileRenameInfoEx,
    MoveFileTransactedW, ReplaceFileW, SetFileInformationByHandle,
};

const CHILD: &str = "RUSTLE_PROBE_CHILD";
const DELETE: u32 = 0x0001_0000;
const SYNCHRONIZE: u32 = 0x0010_0000;

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

#[test]
fn child() {
    if std::env::var_os(CHILD).is_some() {
        let _ = std::io::stdin().read(&mut [0u8; 1]);
    }
}

struct Running {
    folder: PathBuf,
    program: PathBuf,
    fresh: PathBuf,
    child: Child,
}

impl Running {
    fn start(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("rustle probe {name}"));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let program = folder.join("app.exe");
        let fresh = folder.join("fresh.exe");
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        fs::copy(r"C:\Windows\System32\where.exe", &fresh).unwrap();
        let child = Command::new(&program)
            .args(["--exact", "child", "--nocapture"])
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        thread::sleep(Duration::from_millis(700));
        Self {
            folder,
            program,
            fresh,
            child,
        }
    }

    fn end(mut self, name: &str, outcome: &str) {
        let alive = self.child.try_wait().unwrap().is_none();
        let mut names: Vec<String> = fs::read_dir(&self.folder)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let size = entry.metadata().unwrap().len();
                format!("{}:{size}", entry.file_name().to_string_lossy())
            })
            .collect();
        names.sort();
        drop(self.child.stdin.take());
        let code = self.child.wait().unwrap();
        println!("PROBE {name}: {outcome}; alive={alive}; ended={code}; {names:?}");
        fs::remove_dir_all(&self.folder).unwrap();
    }
}

fn said(result: std::io::Result<()>) -> String {
    match result {
        Ok(()) => "ok".into(),
        Err(error) => format!("{error}"),
    }
}

fn checked(done: i32) -> std::io::Result<()> {
    if done == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn for_rename(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .access_mode(DELETE | SYNCHRONIZE)
        .share_mode(7)
        .open(path)
}

fn posix_rename(from: &Path, to: &Path, flags: u32) -> std::io::Result<()> {
    let file = for_rename(from)?;
    let name: Vec<u16> = to.as_os_str().encode_wide().collect();
    let mut buffer = vec![0u64; 3 + name.len().div_ceil(4) + 1];
    let bytes = buffer.as_mut_ptr().cast::<u8>();
    unsafe {
        bytes.cast::<u32>().write(flags);
        bytes.add(16).cast::<u32>().write((name.len() * 2) as u32);
        ptr::copy_nonoverlapping(name.as_ptr(), bytes.add(20).cast::<u16>(), name.len());
        checked(SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfoEx,
            bytes.cast::<c_void>(),
            (buffer.len() * 8) as u32,
        ))
    }
}

fn posix_delete(path: &Path, flags: u32) -> std::io::Result<()> {
    let file = for_rename(path)?;
    unsafe {
        checked(SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfoEx,
            ptr::from_ref(&flags).cast(),
            4,
        ))
    }
}

#[test]
fn ways_to_replace_a_running_program() {
    let one = Running::start("aside");
    let old = one.folder.join("app.exe.old");
    let first = said(fs::rename(&one.program, &old));
    let second = said(fs::rename(&one.fresh, &one.program));
    let removed = said(fs::remove_file(&old));
    one.end(
        "aside",
        &format!("aside {first}, new {second}, remove old {removed}"),
    );

    let one = Running::start("std");
    let done = said(fs::rename(&one.fresh, &one.program));
    one.end("std-rename-over", &done);

    for flags in [1u32, 3, 3 | 0x40] {
        let one = Running::start("posix");
        let done = said(posix_rename(&one.fresh, &one.program, flags));
        one.end(&format!("posix-rename-over flags {flags:#x}"), &done);
    }

    let one = Running::start("link");
    let old = one.folder.join("app.exe.old");
    let link = said(fs::hard_link(&one.program, &old));
    let over = said(fs::rename(&one.fresh, &one.program));
    let posix = said(posix_rename(&one.fresh, &one.program, 3));
    one.end(
        "hard-link",
        &format!("link {link}, std over {over}, posix over {posix}"),
    );

    let one = Running::start("delete");
    let plain = said(fs::remove_file(&one.program));
    let checked_first = said(posix_delete(&one.program, 1 | 2 | 4 | 16));
    let posix = said(posix_delete(&one.program, 1 | 2 | 16));
    one.end(
        "delete",
        &format!("std {plain}, posix with check {checked_first}, posix {posix}"),
    );

    let one = Running::start("replace");
    let old = one.folder.join("app.exe.old");
    let done = said(checked(unsafe {
        ReplaceFileW(
            wide(&one.program).as_ptr(),
            wide(&one.fresh).as_ptr(),
            wide(&old).as_ptr(),
            0,
            ptr::null(),
            ptr::null(),
        )
    }));
    one.end("ReplaceFileW", &done);

    let one = Running::start("transaction");
    let old = one.folder.join("app.exe.old");
    let transaction = unsafe {
        CreateTransaction(ptr::null_mut(), ptr::null_mut(), 0, 0, 0, 0, ptr::null())
    };
    let created = transaction != INVALID_HANDLE_VALUE;
    let moved = |from: &Path, to: &Path| {
        said(checked(unsafe {
            MoveFileTransactedW(
                wide(from).as_ptr(),
                wide(to).as_ptr(),
                None,
                ptr::null(),
                0,
                transaction,
            )
        }))
    };
    let first = moved(&one.program, &old);
    let second = moved(&one.fresh, &one.program);
    let committed = said(checked(unsafe { CommitTransaction(transaction) }));
    unsafe { CloseHandle(transaction) };
    one.end(
        "transaction",
        &format!("created {created}, aside {first}, new {second}, commit {committed}"),
    );
}
