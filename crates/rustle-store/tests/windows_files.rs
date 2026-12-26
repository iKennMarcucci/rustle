#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, unsafe_code)]

mod support;

use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::windows::fs::{OpenOptionsExt, symlink_dir, symlink_file};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::process::{Command, Stdio};
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

use support::{Root, fill, uid};

use rustle_alias::{
    AliasFs, Creation, FsErrorKind, RcShell, RcTarget, Refusal, StartupError, StartupFs,
    loader_line, set_startup,
};
use rustle_session::{SessionStore, StoreError};
use rustle_store::{FileAliasFs, INDEX_FILE, SqliteStore, decode_frame, encode_frame, purge};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
};

const SHARE_READ_WRITE: u32 = 0x3;
const SILENT_PROFILE: &str =
    r"\\192.0.2.1\home\Documents\PowerShell\Microsoft.PowerShell_profile.ps1";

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
fn an_index_that_an_ending_program_still_maps_is_not_free_yet() {
    let root = Root::new();
    let mut store = SqliteStore::open(&root.0).unwrap();
    fill(&mut store, 1, 2);
    drop(store);
    let shared = root.0.join(format!("{INDEX_FILE}-shm"));
    fs::write(&shared, [0; 32 * 1024]).unwrap();
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&shared)
        .unwrap();
    let mapping = unsafe {
        CreateFileMappingW(
            file.as_raw_handle(),
            ptr::null(),
            PAGE_READWRITE,
            0,
            0,
            ptr::null(),
        )
    };
    let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0) };
    assert!(!view.Value.is_null());
    drop((file, unsafe { OwnedHandle::from_raw_handle(mapping) }));
    let Err(StoreError::Unavailable(reason)) = SqliteStore::open(&root.0) else {
        panic!("the index opened, or failed for good");
    };
    assert!(reason.contains("code 1546, system 1224"), "{reason}");
    assert_ne!(unsafe { UnmapViewOfFile(view) }, 0);
    let store = SqliteStore::open(&root.0).unwrap();
    assert_eq!(store.sessions().unwrap().len(), 1);
}

#[test]
fn purge_removes_all_but_what_another_program_keeps_open() {
    let root = Root::new();
    let (state, kept) = (root.0.join("state"), root.0.join("kept"));
    let (busy, sessions) = (state.join("commands"), state.join("sessions"));
    for folder in [&busy, &sessions, &kept] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(kept.join("mine.txt"), "x").unwrap();
    symlink_dir(&kept, sessions.join("link")).unwrap();
    fs::write(sessions.join("seg-000001.bin"), "x").unwrap();
    let mut running = Command::new("ping")
        .args(["-n", "60", "127.0.0.1"])
        .current_dir(&busy)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = running.stdout.take().unwrap();
    said.read_exact(&mut [0]).unwrap();
    let report = purge(std::slice::from_ref(&state));
    running.kill().unwrap();
    running.wait().unwrap();
    assert!(report.removed.is_empty());
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, busy);
    assert_eq!(fs::read_dir(&state).unwrap().count(), 1);
    assert!(kept.join("mine.txt").exists());
    fs::write(busy.join("busy.txt"), "x").unwrap();
    fs::write(busy.join("other.txt"), "x").unwrap();
    let held = hold(&busy.join("busy.txt"));
    let report = purge(std::slice::from_ref(&state));
    assert_eq!(report.failed[0].0, busy.join("busy.txt"));
    assert_eq!(fs::read_dir(&busy).unwrap().count(), 1);
    drop(held);
    assert_eq!(purge(std::slice::from_ref(&state)).removed.len(), 1);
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

#[test]
fn a_profile_gets_back_its_bytes_and_its_access_rights() {
    let root = Root::new();
    fs::create_dir_all(&root.0).unwrap();
    let inherits = Command::new("icacls").arg(&root.0).arg("/reset").output();
    assert!(inherits.unwrap().status.success());
    let text = "function prompt { 'é> ' }\r\nSet-Alias g git";
    let wide = text.encode_utf16().flat_map(u16::to_le_bytes);
    let narrow = text
        .chars()
        .map(|letter| u8::try_from(u32::from(letter)).unwrap());
    for (index, bytes) in [
        text.as_bytes().to_vec(),
        [b"\xef\xbb\xbf", text.as_bytes()].concat(),
        [0xff, 0xfe].into_iter().chain(wide).collect(),
        narrow.collect(),
    ]
    .into_iter()
    .enumerate()
    {
        for (shell, end) in [
            (RcShell::PowerShell, ""),
            (RcShell::WindowsPowerShell, "\n"),
            (RcShell::GitBash, "\r\n"),
        ] {
            let bytes = match index {
                2 => [
                    bytes.clone(),
                    end.encode_utf16().flat_map(u16::to_le_bytes).collect(),
                ],
                _ => [bytes.clone(), end.as_bytes().to_vec()],
            }
            .concat();
            let path = root.0.join("profile.ps1");
            fs::write(&path, &bytes).unwrap();
            let rights = access(&path);
            let target = RcTarget { shell, path };
            let line = loader_line(shell, None);
            set_startup(&FileAliasFs, &target, Some(&line)).unwrap();
            assert!(fs::read(&target.path).unwrap().len() > bytes.len());
            set_startup(&FileAliasFs, &target, None).unwrap();
            assert_eq!(fs::read(&target.path).unwrap(), bytes);
            assert_eq!(access(&target.path), rights);
            assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
        }
    }
}

#[test]
fn a_linked_profile_and_one_on_a_silent_server_are_left_alone() {
    let root = Root::new();
    fs::create_dir_all(&root.0).unwrap();
    fs::write(root.0.join("dotfiles.ps1"), "# mine\r\n").unwrap();
    let link = root.0.join("profile.ps1");
    symlink_file(root.0.join("dotfiles.ps1"), &link).unwrap();
    let refused = |refusal| Err(StartupError::Refused(refusal));
    assert_eq!(FileAliasFs.read_bytes(&link), refused(Refusal::Link));
    let begun = Instant::now();
    assert_eq!(
        FileAliasFs.read_bytes(Path::new(SILENT_PROFILE)),
        refused(Refusal::Unanswered)
    );
    assert!(begun.elapsed() < Duration::from_secs(6));
}
