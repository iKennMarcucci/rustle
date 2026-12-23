#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rustle_alias::{AliasFs, Creation, FsErrorKind, MAX_FILE_BYTES};
use rustle_store::FileAliasFs;

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "rustle-alias-files-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn reads_small_text_files_only() {
    let dir = Dir::new();
    let port = FileAliasFs;
    assert_eq!(port.read(&dir.0.join("missing")).unwrap(), None);
    fs::write(dir.0.join("ok"), "alias año='b'\r\n").unwrap();
    assert_eq!(
        port.read(&dir.0.join("ok")).unwrap().unwrap(),
        "alias año='b'\r\n"
    );
    fs::write(dir.0.join("big"), "a".repeat(MAX_FILE_BYTES + 1)).unwrap();
    assert_eq!(
        port.read(&dir.0.join("big")).unwrap_err().kind,
        FsErrorKind::TooLarge
    );
    fs::write(dir.0.join("binary"), [0x61, 0xff, 0xfe]).unwrap();
    assert_eq!(
        port.read(&dir.0.join("binary")).unwrap_err().kind,
        FsErrorKind::NotText
    );
}

#[test]
fn writes_create_folders_replace_files_and_leave_nothing_else() {
    let dir = Dir::new();
    let port = FileAliasFs;
    let file = dir.0.join("a").join("b").join("aliases");
    port.write(&file, "one\n", Creation::Private).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "one\n");
    port.write(&file, "two\n", Creation::Private).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "two\n");
    port.write(&file, "", Creation::Shared).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "");
    assert_eq!(names(file.parent().unwrap()), ["aliases"]);
    assert_eq!(port.resolve(&file), file);
}
