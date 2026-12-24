use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use rustle_editor::complete::{FileEntry, Listing};
use rustle_shell::PathScanner;

use super::paths::PathCache;
use crate::platform::{expect_empty_drives, folder_entry, is_remote};

const MAX_ENTRIES: usize = 200_000;
const MAX_KEPT: usize = 400_000;
const MAX_FOLDERS: usize = 64;
const MAX_READING: usize = 8;
const FRESH: Duration = Duration::from_secs(10);
const RECENT: Duration = Duration::from_millis(100);
const PATIENCE: Duration = Duration::from_millis(4);
const POLL: Duration = Duration::from_micros(500);
const QUICK: Duration = Duration::from_micros(500);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Ask {
    #[default]
    Typing,
    Tab,
    Arrival,
}

struct Kept {
    modified: SystemTime,
    read: Instant,
    checked: Instant,
    listing: Arc<Listing>,
}

#[derive(Default)]
struct Shelf {
    kept: Mutex<HashMap<PathBuf, Kept>>,
    reading: Mutex<HashSet<PathBuf>>,
}

pub struct FileCache {
    shelf: Arc<Shelf>,
    is_remote: fn(&Path) -> bool,
    arrivals: Option<UnboundedSender<bool>>,
    ask: Cell<Ask>,
    late: Cell<bool>,
}

impl Default for FileCache {
    /// Starts with no listing and reads each folder where it is asked for.
    ///
    /// # Returns
    /// The cache.
    fn default() -> Self {
        Self {
            shelf: Arc::default(),
            is_remote,
            arrivals: None,
            ask: Cell::default(),
            late: Cell::default(),
        }
    }
}

pub struct CurrentFolder<'a> {
    pub files: &'a FileCache,
    pub paths: &'a PathCache,
}

impl PathScanner for CurrentFolder<'_> {
    fn executables(&self, directory: &Path) -> Vec<String> {
        self.paths.executables(directory)
    }

    fn may_hold(&self, directory: &Path, wanted: &dyn Fn(&str) -> bool) -> bool {
        self.files
            .look(directory)
            .is_none_or(|listing| listing.iter().any(|entry| wanted(&entry.name)))
    }

    fn is_directory(&self, path: &Path) -> bool {
        self.paths.is_directory(path)
    }
}

/// Locks one of the shelf's maps, which stay usable after a panic elsewhere.
///
/// # Arguments
/// * `map` - The map.
///
/// # Returns
/// The guard.
fn locked<T>(map: &Mutex<T>) -> MutexGuard<'_, T> {
    map.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shelf {
    /// Returns the last listing of a folder, however old.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    ///
    /// # Returns
    /// The listing, or `None` when it was never read.
    fn known(&self, folder: &Path) -> Option<Arc<Listing>> {
        locked(&self.kept)
            .get(folder)
            .map(|kept| Arc::clone(&kept.listing))
    }

    /// Tells whether a folder was looked at so little ago that nobody could have changed it since.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    ///
    /// # Returns
    /// True for the questions that one key asks.
    fn is_recent(&self, folder: &Path) -> bool {
        locked(&self.kept)
            .get(folder)
            .is_some_and(|kept| kept.checked.elapsed() < RECENT)
    }

    /// Reads a folder again unless it is as it was a moment ago.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    ///
    /// # Returns
    /// True when its listing is another one than before; one that cannot be read has none.
    fn refresh(&self, folder: &Path) -> bool {
        let Ok(modified) = fs::metadata(folder).and_then(|metadata| metadata.modified()) else {
            return locked(&self.kept).remove(folder).is_some();
        };
        if let Some(kept) = locked(&self.kept).get_mut(folder)
            && kept.modified == modified
            && kept.read.elapsed() < FRESH
        {
            kept.checked = Instant::now();
            return false;
        }
        let listing = Arc::new(read_folder(folder));
        let mut kept = locked(&self.kept);
        let before = kept.remove(folder);
        let held: usize = kept.values().map(|kept| kept.listing.len()).sum();
        if kept.len() >= MAX_FOLDERS || held + listing.len() > MAX_KEPT {
            kept.clear();
        }
        let same = before.filter(|before| before.listing == listing);
        let changed = same.is_none();
        let now = Instant::now();
        kept.insert(
            folder.to_path_buf(),
            Kept {
                modified,
                read: now,
                checked: now,
                listing: same.map_or(listing, |before| before.listing),
            },
        );
        changed
    }

    /// Tells whether a folder is being read.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    ///
    /// # Returns
    /// True until its listing is there.
    fn is_reading(&self, folder: &Path) -> bool {
        locked(&self.reading).contains(folder)
    }

    /// Reads a folder on a thread of its own, unless one already does or too many wait for a server.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    /// * `arrivals` - Gets whether the listing changed.
    fn read_aside(self: &Arc<Self>, folder: &Path, arrivals: UnboundedSender<bool>) {
        let mut reading = locked(&self.reading);
        if reading.len() >= MAX_READING || !reading.insert(folder.to_path_buf()) {
            return;
        }
        drop(reading);
        let (shelf, place) = (Arc::clone(self), folder.to_path_buf());
        let started = thread::Builder::new()
            .name("folder".to_string())
            .spawn(move || {
                expect_empty_drives();
                let changed = shelf.refresh(&place);
                locked(&shelf.reading).remove(&place);
                arrivals.unbounded_send(changed).ok();
            });
        if started.is_err() {
            locked(&self.reading).remove(folder);
        }
    }
}

impl FileCache {
    /// Reads folders on other threads from now on, and says when one that took long is there.
    ///
    /// # Returns
    /// Gets a message after each reading, true when it brought something new.
    pub fn read_aside(&mut self) -> UnboundedReceiver<bool> {
        let (sender, receiver) = unbounded();
        self.arrivals = Some(sender);
        receiver
    }

    /// Prepares for the folders one question asks for.
    ///
    /// # Arguments
    /// * `ask` - What made the question; only Tab looks at folders of other machines.
    pub fn begin(&self, ask: Ask) {
        self.ask.set(ask);
        self.late.set(false);
    }

    /// Tells whether a folder of the last question is still being read.
    ///
    /// # Returns
    /// True when asking again later may find more.
    pub fn is_late(&self) -> bool {
        self.late.get()
    }

    /// Lists a folder, reusing the last listing while the folder is unchanged.
    ///
    /// # Arguments
    /// * `folder` - An absolute folder.
    ///
    /// # Returns
    /// Up to two hundred thousand entries; empty when the folder cannot be read or takes too long.
    pub fn list(&self, folder: &Path) -> Arc<Listing> {
        self.look(folder).unwrap_or_default()
    }

    /// Lists a folder, waiting no longer than a key press allows.
    ///
    /// # Arguments
    /// * `folder` - An absolute folder.
    ///
    /// # Returns
    /// The listing, or `None` when the folder cannot be read or nobody knows yet what it holds.
    pub fn look(&self, folder: &Path) -> Option<Arc<Listing>> {
        let Some(arrivals) = &self.arrivals else {
            self.shelf.refresh(folder);
            return self.shelf.known(folder);
        };
        let remote = (self.is_remote)(folder);
        let reads = match self.ask.get() {
            Ask::Typing => !remote,
            Ask::Tab => true,
            Ask::Arrival => false,
        };
        if reads && !self.shelf.is_reading(folder) && !self.shelf.is_recent(folder) {
            self.shelf.read_aside(folder, arrivals.clone());
            let asked = Instant::now();
            while !remote && self.shelf.is_reading(folder) && asked.elapsed() < PATIENCE {
                match asked.elapsed() < QUICK {
                    true => thread::yield_now(),
                    false => thread::sleep(POLL),
                }
            }
        }
        if self.shelf.is_reading(folder) {
            self.late.set(true);
        }
        self.shelf.known(folder)
    }
}

/// Reads a folder's entries.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Returns
/// Names with whether each is a folder, and the ones the system hides.
fn read_folder(folder: &Path) -> Listing {
    let mut hidden = Vec::new();
    let entries = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .take(MAX_ENTRIES)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let (folder, is_hidden) = folder_entry(&entry);
            if is_hidden {
                hidden.push(name.clone());
            }
            Some(FileEntry { name, folder })
        })
        .collect();
    Listing::new(entries, hidden)
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod unix_tests;
    #[cfg(windows)]
    mod windows_tests;

    use rustle_editor::complete::{Commands, Request, complete_in};
    use rustle_shell::ShellKind;

    use super::super::completion::AppSources;
    use super::super::generators::Outputs;
    use super::*;

    const RUNS: usize = 9;
    const SOON: Duration = Duration::from_millis(100);
    const FRAME: Duration = if cfg!(debug_assertions) {
        Duration::from_micros(6 * 4_167)
    } else {
        Duration::from_micros(4_167)
    };

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("rustle-{name}-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn arrives(arrivals: &mut UnboundedReceiver<bool>) -> bool {
        futures::executor::block_on(futures::StreamExt::next(arrivals)).unwrap()
    }

    fn names(listing: &Listing) -> Vec<&str> {
        listing.iter().map(|entry| entry.name.as_str()).collect()
    }

    #[test]
    fn a_folder_that_takes_long_holds_up_no_key_and_says_when_it_is_there() {
        let folder = folder("aside");
        fs::write(folder.join("b.txt"), "").unwrap();
        fs::write(folder.join("A.txt"), "").unwrap();
        let mut cache = FileCache::default();
        let mut arrivals = cache.read_aside();
        cache.shelf.reading.lock().unwrap().insert(folder.clone());
        cache.begin(Ask::Typing);
        let asked = Instant::now();
        assert!(cache.look(&folder).is_none());
        assert!(asked.elapsed() < SOON, "{:?}", asked.elapsed());
        assert!(cache.is_late());
        cache.shelf.reading.lock().unwrap().clear();
        cache.begin(Ask::Typing);
        cache.look(&folder);
        assert!(arrives(&mut arrivals));
        cache.begin(Ask::Arrival);
        assert_eq!(names(&cache.look(&folder).unwrap()), ["A.txt", "b.txt"]);
        assert!(!cache.is_late());
        fs::remove_dir_all(&folder).unwrap();
        thread::sleep(RECENT);
        cache.begin(Ask::Typing);
        cache.look(&folder);
        assert!(arrives(&mut arrivals), "a folder that is gone is forgotten");
        assert!(cache.look(&folder).is_none());
    }

    #[test]
    fn a_folder_of_another_machine_is_only_read_for_tab_and_never_waited_for() {
        let folder = folder("remote");
        fs::write(folder.join("report.txt"), "").unwrap();
        let mut cache = FileCache {
            is_remote: |_| true,
            ..FileCache::default()
        };
        let mut arrivals = cache.read_aside();
        cache.begin(Ask::Typing);
        assert!(cache.look(&folder).is_none());
        assert!(!cache.is_late());
        assert!(!cache.shelf.is_reading(&folder));
        cache.begin(Ask::Tab);
        for busy in 0..MAX_READING {
            let place = folder.join(busy.to_string());
            cache.shelf.reading.lock().unwrap().insert(place);
        }
        cache.look(&folder);
        assert!(!cache.shelf.is_reading(&folder), "too many wait already");
        cache.shelf.reading.lock().unwrap().clear();
        cache.look(&folder);
        assert!(arrives(&mut arrivals));
        thread::sleep(RECENT);
        cache.begin(Ask::Typing);
        assert_eq!(names(&cache.look(&folder).unwrap()), ["report.txt"]);
        assert!(
            !cache.shelf.is_reading(&folder),
            "typing goes on without it"
        );
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_server_that_does_not_answer_holds_up_no_key() {
        let mut cache = FileCache {
            is_remote: |_| true,
            ..FileCache::default()
        };
        let _arrivals = cache.read_aside();
        for ask in [Ask::Typing, Ask::Tab, Ask::Tab, Ask::Typing, Ask::Arrival] {
            cache.begin(ask);
            let asked = Instant::now();
            assert!(
                cache
                    .look(Path::new(r"\\rustle-no-such-server\share"))
                    .is_none()
            );
            assert!(asked.elapsed() < SOON, "{ask:?}: {:?}", asked.elapsed());
        }
    }

    #[test]
    fn a_hundred_thousand_files_are_searched_within_a_frame() {
        let entries = (0..100_000)
            .map(|index| FileEntry {
                name: format!("photo-{index:06}.jpg"),
                folder: false,
            })
            .collect();
        let folder = PathBuf::from("rustle-long");
        let mut cache = FileCache::default();
        let _arrivals = cache.read_aside();
        let now = Instant::now();
        cache.shelf.kept.lock().unwrap().insert(
            folder.clone(),
            Kept {
                modified: SystemTime::now(),
                read: now,
                checked: now,
                listing: Arc::new(Listing::new(entries, Vec::new())),
            },
        );
        cache.begin(Ask::Arrival);
        let commands = Commands::default();
        let outputs = Outputs::default();
        let sources = AppSources {
            commands: &commands,
            files: &cache,
            outputs: &outputs,
            cwd: &folder,
            git_root: None,
        };
        for (text, first) in [
            ("type ", "photo-000000.jpg"),
            ("type PHOTO-", "photo-000000.jpg"),
            ("type photo-09", "photo-090000.jpg"),
            ("type photo-099999.jpg", "photo-099999.jpg"),
            ("type nothing", ""),
        ] {
            let request = Request {
                text,
                cursor: text.len(),
                cwd: &folder,
                home: &folder,
                comments: true,
            };
            let mut runs: Vec<Duration> = (0..RUNS)
                .map(|_| {
                    let started = Instant::now();
                    let found = complete_in(ShellKind::Cmd, &request, &sources).unwrap();
                    let took = started.elapsed();
                    let label = found.items.first().map_or("", |item| item.label.as_str());
                    assert_eq!(label, first, "{text}");
                    took
                })
                .collect();
            runs.sort();
            println!("{text:?}: {:?}", runs[RUNS / 2]);
            assert!(
                runs[RUNS / 2] <= FRAME,
                "{text:?} took {:?}",
                runs[RUNS / 2]
            );
        }
    }
}
