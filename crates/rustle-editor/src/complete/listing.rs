use std::cmp::Reverse;

use super::{FileEntry, MAX_ITEMS, continues};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    entries: Vec<FileEntry>,
    hidden: Vec<String>,
}

impl Listing {
    /// Sorts what a folder holds, so that searching it later compares no names.
    ///
    /// # Arguments
    /// * `entries` - Its files and folders.
    /// * `hidden` - The names the system hides, dots aside.
    ///
    /// # Returns
    /// The listing.
    pub fn new(mut entries: Vec<FileEntry>, mut hidden: Vec<String>) -> Self {
        entries.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.name.clone()));
        hidden.sort_unstable();
        Self { entries, hidden }
    }

    /// Returns every entry in the order of their names.
    ///
    /// # Returns
    /// The entries.
    pub fn entries(&self) -> &[FileEntry] {
        &self.entries
    }

    /// Picks the entries worth suggesting for the start of a name.
    ///
    /// # Arguments
    /// * `prefix` - The start of the name.
    /// * `typed` - Whether anything was typed, which puts shorter names first.
    /// * `dots` - Whether the shell hides the names that start with a dot.
    /// * `folders_only` - Whether files are left out.
    ///
    /// # Returns
    /// The best ones in no order; hidden ones only for a name that was started.
    pub(super) fn best(
        &self,
        prefix: &str,
        typed: bool,
        dots: bool,
        folders_only: bool,
    ) -> Vec<&FileEntry> {
        let lower = prefix.to_lowercase();
        let shown = |entry: &FileEntry| {
            (!dots || prefix.starts_with('.') || !entry.name.starts_with('.'))
                && (!prefix.is_empty() || self.hidden.binary_search(&entry.name).is_err())
        };
        let mut found: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.folder || !folders_only)
            .filter(|(_, entry)| continues(&entry.name, &lower) && shown(entry))
            .map(|(place, entry)| {
                (
                    Reverse(entry.name == prefix),
                    Reverse(entry.name.starts_with(prefix)),
                    Reverse(entry.folder),
                    if typed { entry.name.len() } else { 0 },
                    place,
                )
            })
            .collect();
        if found.len() > MAX_ITEMS {
            found.select_nth_unstable(MAX_ITEMS);
            found.truncate(MAX_ITEMS);
        }
        found
            .into_iter()
            .map(|(.., place)| &self.entries[place])
            .collect()
    }
}
