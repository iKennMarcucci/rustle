#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rustle_config::{ConfigFs, RealFs};

const SHARE_READ_WRITE: u32 = 0x3;

fn busy_file(tag: &str) -> (PathBuf, PathBuf, JoinHandle<()>) {
    let folder = std::env::temp_dir().join(format!("rustle-config-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("configuración.toml");
    fs::write(&path, "old = 1\r\n").unwrap();
    let held = OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_WRITE)
        .open(&path)
        .unwrap();
    let reader = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        drop(held);
    });
    (folder, path, reader)
}

#[test]
fn a_write_waits_for_a_program_that_reads_the_file() {
    let (folder, path, reader) = busy_file("write");
    RealFs.write(&path, "new = 1\n").unwrap();
    reader.join().unwrap();
    assert_eq!(RealFs.read(&path).unwrap().unwrap(), "new = 1\n");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_deletion_waits_for_a_program_that_reads_the_file() {
    let (folder, path, reader) = busy_file("remove");
    RealFs.remove(&path).unwrap();
    reader.join().unwrap();
    assert!(!path.exists());
    RealFs.remove(&path).unwrap();
    fs::remove_dir_all(&folder).unwrap();
}
