use std::fs::File;
use std::process::Command;

use super::*;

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
fn a_folder_with_a_ban_offers_what_the_system_lets_anyone_see_and_holds_up_no_key() {
    let folder = folder("denied");
    fs::write(folder.join("secret.txt"), "").unwrap();
    let user = std::env::var("USERNAME").unwrap();
    let place = folder.display();
    run(&format!("icacls {place} /deny {user}:(RD)"));
    let mut cache = FileCache::default();
    let _arrivals = cache.read_aside();
    let worst = slowest(&mut cache, &folder, 10);
    let found = cache.look(&folder).map_or(0, |listing| listing.len());
    let allowed = fs::read_dir(&folder).map_or(0, Iterator::count);
    run(&format!("icacls {place} /remove:d {user}"));
    assert_eq!(found, allowed);
    assert!(worst < FRAME, "{worst:?}");
    fs::remove_dir_all(&folder).unwrap();
}
