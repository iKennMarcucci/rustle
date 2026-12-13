use rustle_update::{UpdateMemory, Version};
use toml_edit::{DocumentMut, Item, value};

use crate::doc::parse;

const LAST_CHECK: &str = "last_check";
const ETAG: &str = "etag";
const SKIPPED: &str = "skipped";
const STAGED: &str = "staged";

/// Reads what the updater remembers from the text of `update.toml`, ignoring whatever is unusable.
///
/// # Arguments
/// * `text` - The file's text.
///
/// # Returns
/// The memory, cleaned; empty when the text does not parse.
pub fn read_update_memory(text: &str) -> UpdateMemory {
    let Ok(document) = parse(text) else {
        return UpdateMemory::default();
    };
    let root = document.as_table();
    let text_of = |key: &str| root.get(key).and_then(Item::as_str);
    UpdateMemory {
        last_check: root
            .get(LAST_CHECK)
            .and_then(Item::as_integer)
            .and_then(|seconds| u64::try_from(seconds).ok()),
        etag: text_of(ETAG).map(str::to_string),
        skipped: text_of(SKIPPED).and_then(Version::parse),
        staged: text_of(STAGED).and_then(Version::parse),
    }
    .cleaned()
}

/// Writes what the updater remembers as the text of `update.toml`.
///
/// # Arguments
/// * `memory` - The memory.
///
/// # Returns
/// The file's text.
pub fn write_update_memory(memory: &UpdateMemory) -> String {
    let mut document = DocumentMut::new();
    if let Some(seconds) = memory
        .last_check
        .and_then(|seconds| i64::try_from(seconds).ok())
    {
        document[LAST_CHECK] = value(seconds);
    }
    if let Some(etag) = &memory.etag {
        document[ETAG] = value(etag.as_str());
    }
    if let Some(version) = &memory.skipped {
        document[SKIPPED] = value(version.to_string());
    }
    if let Some(version) = &memory.staged {
        document[STAGED] = value(version.to_string());
    }
    document.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> UpdateMemory {
        UpdateMemory {
            last_check: Some(1_800_000_000),
            etag: Some("W/\"5d8c72a5:0\"".into()),
            skipped: Version::parse("0.5.1"),
            staged: Version::parse("0.6.0-rc.2"),
        }
    }

    #[test]
    fn a_written_memory_reads_back_the_same() {
        assert_eq!(
            read_update_memory(&write_update_memory(&memory())),
            memory()
        );
        assert_eq!(write_update_memory(&UpdateMemory::default()), "");
        assert_eq!(read_update_memory(""), UpdateMemory::default());
    }

    #[test]
    fn unusable_values_are_dropped_one_by_one() {
        let text = "last_check = -5\netag = \"a\\nb\"\nskipped = \"latest\"\nstaged = \"0.5.2\"\n";
        assert_eq!(
            read_update_memory(text),
            UpdateMemory {
                staged: Version::parse("0.5.2"),
                ..UpdateMemory::default()
            }
        );
        let typed = "last_check = \"soon\"\netag = 7\nskipped = true\nstaged = 1.5\n";
        assert_eq!(read_update_memory(typed), UpdateMemory::default());
        assert_eq!(
            read_update_memory("last_check = \n"),
            UpdateMemory::default()
        );
    }
}
