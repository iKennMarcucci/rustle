use std::fs::File;
use std::process::Command;

use super::*;

#[allow(unsafe_code)]
mod privileges {
    use std::ffi::c_void;

    const ADJUST: u32 = 0x20;
    const BACKUP: u32 = 17;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
        fn AdjustTokenPrivileges(
            token: *mut c_void,
            all: i32,
            wanted: *const u32,
            length: u32,
            before: *mut c_void,
            needed: *mut u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    /// Gives up the right to read any folder, which programs started from Git Bash as an administrator have.
    pub fn read_like_anyone() {
        let none = std::ptr::null_mut();
        let mut token = none;
        let backup_off = [1, BACKUP, 0, 0];
        unsafe {
            assert_ne!(OpenProcessToken(GetCurrentProcess(), ADJUST, &mut token), 0);
            let changed =
                AdjustTokenPrivileges(token, 0, backup_off.as_ptr(), 0, none, none.cast());
            CloseHandle(token);
            assert_ne!(changed, 0);
        }
    }
}

const FILES: usize = 100_000;
const HANDS: usize = 8;
const FRAME: Duration = Duration::from_micros(16_667);

fn run(line: &str) {
    let mut words = line.split(' ');
    let status = Command::new(words.next().unwrap()).args(words).status();
    assert!(status.unwrap().success(), "{line}");
}

fn slowest(cache: &mut FileCache, folder: &Path, asks: usize) -> Duration {
    let mut worst = Duration::ZERO;
    for _ in 0..asks {
        let asked = Instant::now();
        cache.begin(Ask::Typing);
        cache.look(folder);
        worst = worst.max(asked.elapsed());
        thread::sleep(Duration::from_millis(20));
    }
    worst
}

#[test]
fn a_folder_of_a_hundred_thousand_files_does_not_hold_up_a_key() {
    let folder = folder("many");
    thread::scope(|scope| {
        for hand in 0..HANDS {
            let folder = &folder;
            scope.spawn(move || {
                for index in (hand..FILES).step_by(HANDS) {
                    File::create(folder.join(format!("photo-{index:06}.jpg"))).unwrap();
                }
            });
        }
    });
    let mut cache = FileCache::default();
    let mut arrivals = cache.read_aside();
    let worst = slowest(&mut cache, &folder, 200);
    assert!(arrives(&mut arrivals));
    assert_eq!(cache.look(&folder).unwrap().len(), FILES);
    println!("slowest question about a long folder: {worst:?}");
    assert!(worst < FRAME, "{worst:?}");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_shared_folder_is_only_listed_for_tab() {
    if std::env::var_os("GITHUB_ACTIONS").is_none() {
        return;
    }
    let folder = folder("shared");
    fs::write(folder.join("report.txt"), "").unwrap();
    let place = folder.to_str().unwrap().replacen(':', "$", 1);
    let shared = PathBuf::from(format!(r"\\localhost\{place}"));
    let mut cache = FileCache::default();
    let mut arrivals = cache.read_aside();
    cache.begin(Ask::Typing);
    assert!(cache.look(&shared).is_none());
    assert!(!cache.shelf.is_reading(&shared));
    cache.begin(Ask::Tab);
    assert!(cache.look(&shared).is_none());
    assert!(cache.is_late());
    assert!(arrives(&mut arrivals));
    cache.begin(Ask::Arrival);
    assert_eq!(names(&cache.look(&shared).unwrap()), ["report.txt"]);
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_folder_nobody_may_read_offers_nothing_and_holds_up_no_key() {
    privileges::read_like_anyone();
    let folder = folder("denied");
    fs::write(folder.join("secret.txt"), "").unwrap();
    let user = std::env::var("USERNAME").unwrap();
    let place = folder.display();
    run(&format!("icacls {place} /deny {user}:(RD)"));
    let refused = fs::read_dir(&folder).map(Iterator::count);
    let mut cache = FileCache::default();
    let _arrivals = cache.read_aside();
    let worst = slowest(&mut cache, &folder, 10);
    let found = cache.list(&folder).len();
    run(&format!("icacls {place} /remove:d {user}"));
    let refused = refused.unwrap_err().kind();
    assert_eq!(refused, std::io::ErrorKind::PermissionDenied);
    assert_eq!(found, 0);
    let mut cache = FileCache::default();
    let _arrivals = cache.read_aside();
    slowest(&mut cache, &folder, 10);
    assert_eq!(names(&cache.list(&folder)), ["secret.txt"]);
    assert!(worst < FRAME, "{worst:?}");
    fs::remove_dir_all(&folder).unwrap();
}
