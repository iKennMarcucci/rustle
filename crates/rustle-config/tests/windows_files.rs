#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::thread;
use std::time::Duration;

use rustle_config::{ConfigFs, RealFs};

const SHARE_READ_WRITE: u32 = 0x3;

#[test]
fn a_write_waits_for_a_program_that_reads_the_file() {
    let folder = std::env::temp_dir().join(format!("rustle-config-busy-{}", std::process::id()));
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
    RealFs.write(&path, "new = 1\n").unwrap();
    reader.join().unwrap();
    assert_eq!(RealFs.read(&path).unwrap().unwrap(), "new = 1\n");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    fs::remove_dir_all(&folder).unwrap();
}
