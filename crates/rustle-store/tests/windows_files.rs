#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use support::{Root, fill, uid};

use rustle_alias::{AliasFs, Creation, FsErrorKind};
use rustle_session::SessionStore;
use rustle_store::{FileAliasFs, SqliteStore, decode_frame, encode_frame, purge};

const SHARE_READ_WRITE: u32 = 0x3;

fn hold(path: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_WRITE)
        .open(path)
        .unwrap()
}

fn access(path: &Path) -> String {
    let output = Command::new("icacls").arg(path).output().unwrap();
    assert!(output.status.success());
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn deleting_waits_for_a_program_that_reads_the_files() {
    let root = Root::new();
    let mut store = SqliteStore::open(&root.0).unwrap();
    fill(&mut store, 1, 2);
    let folder = store.session_dir(&uid(1));
    let held = hold(&folder.join("panes").join("1").join("seg-000001.bin"));
    let scanner = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        drop(held);
    });
    assert_eq!(store.delete(&[uid(1)]).unwrap().sessions, 1);
    scanner.join().unwrap();
    assert!(!folder.exists());
    assert_eq!(store.freelist().unwrap(), 0);
    assert_eq!(store.wal_bytes(), 0);
}

#[test]
fn purge_reports_what_another_program_keeps_open() {
    let root = Root::new();
    fs::create_dir_all(&root.0).unwrap();
    fs::write(root.0.join("busy.txt"), "x").unwrap();
    let held = hold(&root.0.join("busy.txt"));
    let report = purge(std::slice::from_ref(&root.0));
    assert!(report.removed.is_empty());
    assert_eq!(report.failed.len(), 1);
    drop(held);
    assert_eq!(purge(std::slice::from_ref(&root.0)).removed.len(), 1);
}

#[test]
fn replacing_a_file_keeps_its_access_rights() {
    let root = Root::new();
    fs::create_dir_all(&root.0).unwrap();
    let file = root.0.join("profile.ps1");
    fs::write(&file, "old").unwrap();
    let user = std::env::var("USERNAME").unwrap();
    let status = Command::new("icacls")
        .arg(&file)
        .args(["/inheritance:r", "/grant:r"])
        .arg(format!("{user}:F"))
        .output()
        .unwrap()
        .status;
    assert!(status.success());
    let before = access(&file);
    FileAliasFs.write(&file, "new", Creation::Shared).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "new");
    assert_eq!(access(&file), before);
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
}

#[test]
fn replacing_a_file_waits_for_a_program_that_reads_it() {
    let root = Root::new();
    fs::create_dir_all(&root.0).unwrap();
    let file = root.0.join("profile.ps1");
    fs::write(&file, "old").unwrap();
    let held = hold(&file);
    let reader = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        drop(held);
    });
    FileAliasFs.write(&file, "new", Creation::Shared).unwrap();
    reader.join().unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "new");
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
}

#[test]
fn a_backup_that_cannot_be_deleted_does_not_fail_the_write() {
    let root = Root::new();
    fs::create_dir_all(&root.0).unwrap();
    let file = root.0.join("running.exe");
    let system = Path::new(&std::env::var("SystemRoot").unwrap()).join("System32");
    fs::copy(system.join("cmd.exe"), &file).unwrap();
    let mut running = Command::new(&file)
        .args(["/d", "/q"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    FileAliasFs.write(&file, "new", Creation::Shared).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "new");
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 2);
    assert!(running.try_wait().unwrap().is_none());
    running.kill().unwrap();
    running.wait().unwrap();
}

#[test]
fn a_file_that_cannot_be_replaced_stays_as_it_was() {
    let root = Root::new();
    fs::create_dir_all(&root.0).unwrap();
    let file = root.0.join("profile.ps1");
    fs::write(&file, "keep").unwrap();
    let held = hold(&file);
    let error = FileAliasFs
        .write(&file, "new", Creation::Shared)
        .unwrap_err();
    assert_eq!(error.path, file);
    drop(held);
    assert_eq!(fs::read_to_string(&file).unwrap(), "keep");
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
    let mut permissions = fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions.clone()).unwrap();
    let error = FileAliasFs
        .write(&file, "new", Creation::Shared)
        .unwrap_err();
    assert_eq!(error.kind, FsErrorKind::Denied);
    assert_eq!(fs::read_to_string(&file).unwrap(), "keep");
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&file, permissions).unwrap();
}

#[test]
fn new_segments_are_deflate_and_a_mac_segment_reads_as_damaged() {
    let large = "abc ".repeat(500).into_bytes();
    let mut frame = encode_frame(&large);
    assert_eq!(frame[8], 2);
    assert_eq!(decode_frame(&frame), Some(large));
    frame[8] = 1;
    let sum = rustle_store::crc32(&frame[8..]).to_le_bytes();
    frame[4..8].copy_from_slice(&sum);
    assert_eq!(decode_frame(&frame), None);
}
