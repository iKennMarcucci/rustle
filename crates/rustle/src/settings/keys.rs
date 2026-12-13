use rustle_core::config::{FileProblem, Loaded, Stamp, StoreError};
use rustle_core::keymap::Keymap;

pub struct KeyBook {
    keymap: Keymap,
    problems: Vec<FileProblem>,
    stamp: Stamp,
    writing: usize,
}

impl KeyBook {
    /// Keeps the keymap read from its file.
    ///
    /// # Arguments
    /// * `loaded` - The keymap and the skipped entries.
    /// * `stamp` - The file's stamp when it was read.
    ///
    /// # Returns
    /// The book.
    pub fn new(loaded: Loaded<Keymap>, stamp: Stamp) -> Self {
        Self {
            keymap: loaded.value,
            problems: loaded.problems,
            stamp,
            writing: 0,
        }
    }

    /// Gives the keymap in use.
    ///
    /// # Returns
    /// The keymap.
    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    /// Gives what was skipped the last time the file was read.
    ///
    /// # Returns
    /// The problems.
    pub fn problems(&self) -> &[FileProblem] {
        &self.problems
    }

    /// Uses a new keymap while it is written.
    ///
    /// # Arguments
    /// * `keymap` - The new keymap.
    ///
    /// # Returns
    /// The keymap it replaces, or `None` when nothing changes and nothing is to be written.
    pub fn begin(&mut self, keymap: Keymap) -> Option<Keymap> {
        if keymap == self.keymap {
            return None;
        }
        self.writing += 1;
        Some(std::mem::replace(&mut self.keymap, keymap))
    }

    /// Ends a write, going back to the previous keymap when it failed and nothing newer is in use.
    ///
    /// # Arguments
    /// * `written` - The keymap that was written.
    /// * `previous` - The keymap it replaced.
    /// * `outcome` - The file's new stamp, or why it could not be written.
    ///
    /// # Returns
    /// True when the keymap in use changed back.
    pub fn finish(
        &mut self,
        written: &Keymap,
        previous: Keymap,
        outcome: Result<Stamp, StoreError>,
    ) -> bool {
        self.writing = self.writing.saturating_sub(1);
        match outcome {
            Ok(stamp) => {
                self.stamp = stamp;
                false
            }
            Err(_) if self.keymap == *written => {
                self.keymap = previous;
                true
            }
            Err(_) => false,
        }
    }

    /// Tells whether the file changed since it was last read or written, when no write is under way.
    ///
    /// # Arguments
    /// * `stamp` - The file's stamp now.
    ///
    /// # Returns
    /// True when the file should be read again.
    pub fn is_stale(&self, stamp: &Stamp) -> bool {
        self.writing == 0 && *stamp != self.stamp
    }

    /// Tells whether a write is under way.
    ///
    /// # Returns
    /// True between `begin` and the matching `finish`.
    pub fn is_writing(&self) -> bool {
        self.writing > 0
    }

    /// Uses the keymap read again from the file.
    ///
    /// # Arguments
    /// * `loaded` - The keymap and the skipped entries.
    /// * `stamp` - The file's stamp when it was read.
    ///
    /// # Returns
    /// True when the keymap in use changed.
    pub fn refresh(&mut self, loaded: Loaded<Keymap>, stamp: Stamp) -> bool {
        self.stamp = stamp;
        self.problems = loaded.problems;
        let changed = loaded.value != self.keymap;
        self.keymap = loaded.value;
        changed
    }
}

#[cfg(test)]
mod tests {
    use rustle_core::keymap::Shortcut;

    use super::*;

    fn stamp(revision: u64) -> Stamp {
        Stamp(vec![("keymap.toml".into(), revision, 0)])
    }

    fn loaded(keymap: Keymap) -> Loaded<Keymap> {
        Loaded {
            value: keymap,
            problems: Vec::new(),
            writable: true,
        }
    }

    fn with_new_session(shortcut: &str) -> Keymap {
        let mut keymap = Keymap::default();
        keymap.set("session.new", vec![Shortcut::parse(shortcut).unwrap()]);
        keymap
    }

    #[test]
    fn a_new_keymap_is_used_at_once_and_its_stamp_kept_after_the_write() {
        let mut book = KeyBook::new(loaded(Keymap::default()), stamp(1));
        assert_eq!(book.begin(Keymap::default()), None);
        let changed = with_new_session("cmd-y");
        let previous = book.begin(changed.clone()).unwrap();
        assert_eq!(book.keymap(), &changed);
        assert!(book.is_writing());
        assert!(!book.is_stale(&stamp(9)));
        assert!(!book.finish(&changed, previous, Ok(stamp(2))));
        assert!(!book.is_stale(&stamp(2)));
        assert!(book.is_stale(&stamp(3)));
    }

    #[test]
    fn a_failed_write_goes_back_unless_a_newer_keymap_is_in_use() {
        let mut book = KeyBook::new(loaded(Keymap::default()), stamp(1));
        let first = with_new_session("cmd-y");
        let before_first = book.begin(first.clone()).unwrap();
        let second = with_new_session("cmd-u");
        let before_second = book.begin(second.clone()).unwrap();
        let failed = Err(StoreError::Io("disk full".into()));
        assert!(!book.finish(&first, before_first, failed.clone()));
        assert_eq!(book.keymap(), &second);
        assert!(book.finish(&second, before_second, failed));
        assert_eq!(book.keymap(), &first);
        assert!(!book.is_writing());
    }

    #[test]
    fn reading_again_reports_whether_the_keymap_changed() {
        let mut book = KeyBook::new(loaded(Keymap::default()), stamp(1));
        assert!(!book.refresh(loaded(Keymap::default()), stamp(2)));
        assert!(book.refresh(loaded(with_new_session("cmd-y")), stamp(3)));
        assert!(!book.is_stale(&stamp(3)));
    }
}
