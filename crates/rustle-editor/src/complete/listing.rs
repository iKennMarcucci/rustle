use std::cmp::Reverse;
use std::ops::Deref;

use super::{FileEntry, MAX_ITEMS, continues};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    entries: Vec<FileEntry>,
    hidden: Vec<String>,
}

impl Deref for Listing {
    type Target = [FileEntry];

    /// Gives the entries in the order of their names.
    ///
    /// # Returns
    /// The entries.
    fn deref(&self) -> &[FileEntry] {
        &self.entries
    }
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

    /// Picks the entries worth suggesting for the start of a name.
    ///
    /// # Arguments
    /// * `prefix` - The start of the name.
    /// * `typed` - Whether anything was typed, which puts shorter names first.
    /// * `dots` - Whether the shell hides the names that start with a dot.
    /// * `wanted` - Tells which entries may be offered.
    ///
    /// # Returns
    /// The best ones, the best first; hidden ones only for a name that was started.
    pub(super) fn best(
        &self,
        prefix: &str,
        typed: bool,
        dots: bool,
        wanted: &dyn Fn(&FileEntry) -> bool,
    ) -> Vec<&FileEntry> {
        let lower = prefix.to_lowercase();
        let shown = |entry: &FileEntry| {
            (!dots || prefix.starts_with('.') || !entry.name.starts_with('.'))
                && (!prefix.is_empty() || self.hidden.binary_search(&entry.name).is_err())
        };
        let before = |entry: &FileEntry| {
            let letters = entry.name.chars().flat_map(char::to_lowercase);
            letters.lt(lower.chars())
        };
        let start = self.entries.partition_point(before);
        let length = self.entries[start..].partition_point(|entry| continues(&entry.name, &lower));
        let mut found = Vec::with_capacity(2 * MAX_ITEMS);
        let mut worst = None;
        for (place, entry) in self.entries.iter().enumerate().skip(start).take(length) {
            if !wanted(entry) || !shown(entry) {
                continue;
            }
            let same = entry.name.starts_with(prefix);
            let rank = (
                Reverse(same && entry.name.len() == prefix.len()),
                Reverse(same),
                Reverse(entry.folder),
                if typed { entry.name.len() } else { 0 },
                place,
            );
            if worst.is_some_and(|worst| rank > worst) {
                continue;
            }
            found.push(rank);
            if found.len() == 2 * MAX_ITEMS {
                found.select_nth_unstable(MAX_ITEMS - 1);
                found.truncate(MAX_ITEMS);
                worst = found.last().copied();
            }
        }
        found.sort_unstable();
        found.truncate(MAX_ITEMS);
        found
            .into_iter()
            .map(|(.., place)| &self.entries[place])
            .collect()
    }
}
