use rustle_core::config::{FileProblem, Loaded, Stamp, StoreError};
use rustle_core::ports::SettingsRepo;
use rustle_core::settings::{LimitSettings, SettingChange, SettingKey, Settings};

#[derive(Debug, Default, PartialEq)]
pub struct Refresh {
    pub changes: Vec<SettingChange>,
    pub problems: Vec<FileProblem>,
}

#[derive(Debug)]
pub struct SettingsBook {
    settings: Settings,
    saved: Settings,
    problems: Vec<FileProblem>,
    unknown_limits: Vec<SettingKey>,
    usable: bool,
    stamp: Stamp,
    pending: usize,
}

/// Writes one change the way the settings thread does.
///
/// # Arguments
/// * `repo` - Where the settings live.
/// * `change` - The change the book accepted.
///
/// # Returns
/// The file's stamp after the write.
///
/// # Errors
/// What the store answered when the file could not be written.
pub fn write_change(repo: &dyn SettingsRepo, change: &SettingChange) -> Result<Stamp, StoreError> {
    repo.write(change).map(|()| repo.stamp())
}

impl SettingsBook {
    /// Starts from the settings read at launch.
    ///
    /// # Arguments
    /// * `loaded` - The settings and the problems found reading them.
    /// * `stamp` - The file's stamp when it was read.
    ///
    /// # Returns
    /// A book with nothing waiting to be written.
    pub fn new(loaded: Loaded<Settings>, stamp: Stamp) -> Self {
        Self {
            unknown_limits: loaded.unknown_limits(),
            usable: loaded.writable,
            settings: loaded.value.clone(),
            saved: loaded.value,
            problems: loaded.problems,
            stamp,
            pending: 0,
        }
    }

    /// Gives the settings in use.
    ///
    /// # Returns
    /// The settings, changes not yet written included.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Gives the limits to apply to what is stored.
    ///
    /// # Returns
    /// The limits in use; one whose chosen value the file does not tell is out of reach.
    pub fn limits(&self) -> LimitSettings {
        self.settings.limits.without(&self.unknown_limits)
    }

    /// Tells whether the file could be used the last time it was read.
    ///
    /// # Returns
    /// False when it could not be read or parsed.
    pub fn is_usable(&self) -> bool {
        self.usable
    }

    /// Gives the problems of the last read.
    ///
    /// # Returns
    /// The problems, in file and line order.
    pub fn problems(&self) -> &[FileProblem] {
        &self.problems
    }

    /// Takes a change into use before it is written.
    ///
    /// # Arguments
    /// * `change` - The new value of one setting.
    ///
    /// # Returns
    /// True when the value is valid and differs from the one in use, so it must be written.
    pub fn begin(&mut self, change: &SettingChange) -> bool {
        if change.problem().is_some() || self.settings.get(change.key()) == *change {
            return false;
        }
        self.settings.apply(change.clone());
        self.pending += 1;
        true
    }

    /// Ends a write, in the order writes were queued.
    ///
    /// # Arguments
    /// * `change` - The change that was written.
    /// * `outcome` - The file's new stamp, or why it could not be written.
    ///
    /// # Returns
    /// The value to use again: the saved one after a failed write not replaced since, or a limit known again.
    pub fn finish(
        &mut self,
        change: &SettingChange,
        outcome: Result<Stamp, StoreError>,
    ) -> Option<SettingChange> {
        self.pending = self.pending.saturating_sub(1);
        let key = change.key();
        if let Ok(stamp) = outcome {
            self.saved.apply(change.clone());
            self.stamp = stamp;
            let known_again = self.usable && self.unknown_limits.contains(&key);
            if known_again {
                self.unknown_limits.retain(|unknown| *unknown != key);
            }
            return known_again.then(|| self.settings.get(key));
        }
        if self.settings.get(key) != *change {
            return None;
        }
        let back = self.saved.get(key);
        self.settings.apply(back.clone());
        Some(back)
    }

    /// Tells whether a change is still being written.
    ///
    /// # Returns
    /// True while a write has not ended.
    pub fn is_writing(&self) -> bool {
        self.pending > 0
    }

    /// Tells whether the file must be read again.
    ///
    /// # Arguments
    /// * `stamp` - The file's stamp now.
    ///
    /// # Returns
    /// True when the file changed since it was last used, or could not be, and no write is under way.
    pub fn is_stale(&self, stamp: &Stamp) -> bool {
        !self.is_writing() && (*stamp != self.stamp || !self.usable)
    }

    /// Takes the settings read again after the file changed outside the app.
    ///
    /// # Arguments
    /// * `loaded` - The settings and problems read now; an unusable file keeps the values in use.
    /// * `stamp` - The file's stamp when it was read.
    ///
    /// # Returns
    /// The values to use without writing them, with the limits now known or unknown, and the new problems.
    pub fn refresh(&mut self, loaded: Loaded<Settings>, stamp: Stamp) -> Refresh {
        let problems = loaded
            .problems
            .iter()
            .filter(|problem| !self.problems.contains(problem))
            .cloned()
            .collect();
        let unknown = loaded.unknown_limits();
        let mut changed = Vec::new();
        if loaded.writable {
            changed = self.settings.differences(&loaded.value);
            self.settings = loaded.value.clone();
            self.saved = loaded.value;
        }
        let turned = |key: &SettingKey| unknown.contains(key) != self.unknown_limits.contains(key);
        let changes = SettingKey::ALL
            .into_iter()
            .filter(|key| changed.contains(key) || turned(key))
            .map(|key| self.settings.get(key))
            .collect();
        self.unknown_limits = unknown;
        self.usable = loaded.writable;
        self.problems = loaded.problems;
        self.stamp = stamp;
        Refresh { changes, problems }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustle_core::config::{ConfigFile, FileIssue, MemoryConfig};
    use rustle_core::i18n::{Language, LanguagePreference};
    use rustle_core::settings::SettingKey;
    use rustle_core::theme::ThemeMode;

    fn open(memory: &MemoryConfig) -> SettingsBook {
        SettingsBook::new(memory.load(), memory.stamp())
    }

    fn problem(line: usize) -> FileProblem {
        FileProblem {
            file: ConfigFile::Settings,
            line: Some(line),
            issue: FileIssue::Unparsable("expected `=`".into()),
        }
    }

    #[test]
    fn a_change_is_used_at_once_then_written_then_kept() {
        let memory = MemoryConfig::new();
        let mut book = open(&memory);
        let change = SettingChange::FontSize(15.0);
        assert!(book.begin(&change));
        assert_eq!(book.settings().font.size, 15.0);
        assert!(memory.writes().is_empty());
        let outcome = write_change(&memory, &change);
        assert_eq!(book.finish(&change, outcome), None);
        assert_eq!(memory.writes(), vec![change]);
        assert_eq!(book.settings().font.size, 15.0);
        assert!(!book.is_stale(&memory.stamp()));
    }

    #[test]
    fn invalid_or_unchanged_values_are_not_written() {
        let memory = MemoryConfig::new();
        let mut book = open(&memory);
        assert!(!book.begin(&SettingChange::FontSize(99.0)));
        assert!(!book.begin(&SettingChange::Mode(ThemeMode::System)));
        assert!(!book.begin(&SettingChange::FontFamily(String::new())));
        assert_eq!(book.settings(), &Settings::default());
        assert!(!book.is_stale(&memory.stamp()));
    }

    #[test]
    fn a_failed_write_puts_the_saved_value_back() {
        let memory = MemoryConfig::new();
        let mut book = open(&memory);
        memory.fail_with(Some(StoreError::Io("disk full".into())));
        let change = SettingChange::Language(LanguagePreference::Fixed(Language::Es));
        assert!(book.begin(&change));
        let outcome = write_change(&memory, &change);
        assert!(outcome.is_err());
        assert_eq!(
            book.finish(&change, outcome),
            Some(SettingChange::Language(LanguagePreference::System))
        );
        assert_eq!(book.settings().general.language, LanguagePreference::System);
    }

    #[test]
    fn a_failure_overtaken_by_a_newer_change_puts_nothing_back_until_that_one_fails() {
        let memory = MemoryConfig::new();
        let mut book = open(&memory);
        let first = SettingChange::FontSize(14.0);
        let second = SettingChange::FontSize(15.0);
        assert!(book.begin(&first));
        assert!(book.begin(&second));
        let refused = Err(StoreError::Broken(ConfigFile::Settings));
        assert_eq!(book.finish(&first, refused.clone()), None);
        assert_eq!(book.settings().font.size, 15.0);
        assert_eq!(
            book.finish(&second, refused),
            Some(SettingChange::FontSize(13.0))
        );
        assert_eq!(book.settings().font.size, 13.0);
    }

    #[test]
    fn a_failure_goes_back_to_the_last_value_written_not_the_one_before_it() {
        let memory = MemoryConfig::new();
        let mut book = open(&memory);
        let written = SettingChange::FontSize(14.0);
        assert!(book.begin(&written));
        let outcome = write_change(&memory, &written);
        book.finish(&written, outcome);
        let failed = SettingChange::FontSize(16.0);
        assert!(book.begin(&failed));
        assert_eq!(
            book.finish(&failed, Err(StoreError::Io("gone".into()))),
            Some(written)
        );
    }

    #[test]
    fn a_change_made_on_disk_is_used_without_being_written() {
        let memory = MemoryConfig::new();
        let mut book = open(&memory);
        memory.edit_outside(SettingChange::FontSize(20.0));
        memory.edit_outside(SettingChange::Mode(ThemeMode::Light));
        let stamp = memory.stamp();
        assert!(book.is_stale(&stamp));
        let refresh = book.refresh(memory.load(), stamp);
        assert_eq!(
            refresh.changes,
            vec![
                SettingChange::Mode(ThemeMode::Light),
                SettingChange::FontSize(20.0)
            ]
        );
        assert!(refresh.problems.is_empty());
        assert!(memory.writes().is_empty());
        assert!(!book.is_stale(&memory.stamp()));
        let failed = SettingChange::FontSize(22.0);
        assert!(book.begin(&failed));
        assert_eq!(
            book.finish(&failed, Err(StoreError::Io("gone".into()))),
            Some(SettingChange::FontSize(20.0))
        );
    }

    #[test]
    fn nothing_is_read_again_while_a_write_is_under_way() {
        let memory = MemoryConfig::new();
        let mut book = open(&memory);
        let change = SettingChange::CursorBlink(true);
        assert!(book.begin(&change));
        assert!(book.is_writing());
        memory.edit_outside(SettingChange::FontSize(20.0));
        assert!(!book.is_stale(&memory.stamp()));
        let outcome = write_change(&memory, &change);
        book.finish(&change, outcome);
        assert!(!book.is_stale(&memory.stamp()));
    }

    #[test]
    fn a_file_broken_while_running_keeps_the_values_in_use_and_reports_once() {
        let memory = MemoryConfig::new();
        let mut book = open(&memory);
        let change = SettingChange::FontSize(18.0);
        assert!(book.begin(&change));
        let outcome = write_change(&memory, &change);
        book.finish(&change, outcome);
        memory.break_files(vec![problem(3)]);
        memory.edit_outside(SettingChange::CursorBlink(true));
        let refresh = book.refresh(memory.load(), memory.stamp());
        assert!(refresh.changes.iter().all(|change| change.key().is_limit()));
        assert_eq!(refresh.problems, vec![problem(3)]);
        assert_eq!(book.settings().font.size, 18.0);
        assert_eq!(book.problems(), &[problem(3)]);
        memory.edit_outside(SettingChange::CursorBlink(false));
        let again = book.refresh(memory.load(), memory.stamp());
        assert_eq!(again, Refresh::default());
        let refused = SettingChange::FontSize(19.0);
        assert!(book.begin(&refused));
        let outcome = write_change(&memory, &refused);
        assert_eq!(outcome, Err(StoreError::Broken(ConfigFile::Settings)));
        assert_eq!(
            book.finish(&refused, outcome),
            Some(SettingChange::FontSize(18.0))
        );
    }

    #[test]
    fn every_key_of_a_disk_change_comes_back_as_its_new_value() {
        let memory = MemoryConfig::new();
        let mut book = open(&memory);
        let mut edited = Settings::default();
        for key in SettingKey::ALL {
            let change = match Settings::default().get(key) {
                SettingChange::FontSize(_) => SettingChange::FontSize(9.0),
                SettingChange::Redact(_) => SettingChange::Redact(vec!["sk-*".into()]),
                SettingChange::CompactBlocks(on) => SettingChange::CompactBlocks(!on),
                other => other,
            };
            edited.apply(change.clone());
            memory.edit_outside(change);
        }
        let refresh = book.refresh(memory.load(), memory.stamp());
        assert_eq!(refresh.changes.len(), 3);
        assert_eq!(book.settings(), &edited);
    }
}
