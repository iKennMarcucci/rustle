use std::collections::BTreeMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

use rustle_windows::{Folder, app_dirs, is_running, known_folder};

use crate::util::{XResult, io_context};

const PROFILE_FILES: [&str; 4] = [".bashrc", ".bash_profile", ".profile", ".gitconfig"];
const POWERSHELL_FOLDERS: [&str; 2] = ["PowerShell", "WindowsPowerShell"];
const POWERSHELL_FILES: [&str; 2] = ["profile.ps1", "Microsoft.PowerShell_profile.ps1"];
const SSH_FOLDER: &str = ".ssh";
const REGISTRY: [(&str, &[&str]); 6] = [
    ("the user's PATH", &[r"HKCU\Environment", "/v", "Path"]),
    (
        "Command Prompt's AutoRun",
        &[
            r"HKCU\Software\Microsoft\Command Processor",
            "/v",
            "AutoRun",
        ],
    ),
    (
        "Command Prompt's AutoRun for everyone",
        &[
            r"HKLM\Software\Microsoft\Command Processor",
            "/v",
            "AutoRun",
        ],
    ),
    (
        "the user's list of installed apps",
        &[r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall"],
    ),
    (
        "the list of installed apps",
        &[r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall"],
    ),
    (
        "the list of installed 32-bit apps",
        &[r"HKLM\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"],
    ),
];
const ABSENT: &str = "absent";
const RUNNING: &str = "in use";

type Fingerprints = BTreeMap<String, String>;

/// Records the state of every place a test must leave alone, as fingerprints that show nothing of their contents.
///
/// # Arguments
/// * `file` - Where the record goes.
///
/// # Errors
/// Returns an error when the record cannot be written.
pub fn record(file: &Path) -> XResult<()> {
    let found = fingerprints();
    let lines: String = found
        .iter()
        .map(|(place, print)| format!("{print}\t{place}\n"))
        .collect();
    fs::write(file, lines).map_err(io_context("write the record"))?;
    println!("guard: {} places recorded", found.len());
    Ok(())
}

/// Checks that every guarded place is as it was recorded.
///
/// # Arguments
/// * `file` - The record.
///
/// # Errors
/// Returns an error naming the places that changed, or when the record cannot be read.
pub fn compare(file: &Path) -> XResult<()> {
    let text = fs::read_to_string(file).map_err(io_context("read the record"))?;
    let before: Fingerprints = text
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(print, place)| (place.to_string(), print.to_string()))
        .collect();
    let changed = changes(&before, &fingerprints());
    if changed.is_empty() {
        println!("guard: {} places untouched", before.len());
        return Ok(());
    }
    Err(format!("guard: changed: {}", changed.join(", ")))
}

/// Lists the places whose fingerprints differ, leaving out folders a running Rustle was using.
///
/// # Arguments
/// * `before` - The recorded state.
/// * `after` - The state now.
///
/// # Returns
/// The places.
fn changes(before: &Fingerprints, after: &Fingerprints) -> Vec<String> {
    before
        .keys()
        .chain(after.keys().filter(|place| !before.contains_key(*place)))
        .filter(|place| {
            let (old, new) = (before.get(*place), after.get(*place));
            let in_use = [old, new]
                .into_iter()
                .flatten()
                .any(|print| print == RUNNING);
            !in_use && old != new
        })
        .cloned()
        .collect()
}

/// Takes the fingerprint of every guarded place.
///
/// # Returns
/// Each place with its fingerprint.
fn fingerprints() -> Fingerprints {
    let dirs = app_dirs();
    let documents = known_folder(Folder::Documents).unwrap_or_default();
    let profiles = PROFILE_FILES.map(|name| dirs.home.join(name)).into_iter();
    let powershell = POWERSHELL_FOLDERS.into_iter().flat_map(|folder| {
        let folder = documents.join(folder);
        POWERSHELL_FILES.map(|name| folder.join(name))
    });
    let mut found: Fingerprints = profiles
        .chain(powershell)
        .map(|file| (file.display().to_string(), contents_of(&file)))
        .collect();
    let ssh = dirs.home.join(SSH_FOLDER);
    found.insert(ssh.display().to_string(), listing_of(&ssh));
    let in_use = is_running(&dirs.state);
    for folder in dirs.written() {
        let print = if in_use {
            RUNNING.to_string()
        } else {
            listing_of(folder)
        };
        found.insert(folder.display().to_string(), print);
    }
    for (place, query) in REGISTRY {
        found.insert(place.to_string(), registry_of(query));
    }
    found
}

/// Takes the fingerprint of a file's bytes.
///
/// # Arguments
/// * `file` - The file.
///
/// # Returns
/// The fingerprint, or `absent`.
fn contents_of(file: &Path) -> String {
    fs::read(file).map_or(ABSENT.to_string(), |bytes| fingerprint(&bytes))
}

/// Takes the fingerprint of the names, sizes and dates under a folder, without reading any file.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Returns
/// The fingerprint, or `absent`.
fn listing_of(folder: &Path) -> String {
    if !folder.is_dir() {
        return ABSENT.to_string();
    }
    let mut entries = Vec::new();
    collect(folder, &mut entries);
    entries.sort();
    fingerprint(&entries)
}

/// Adds every file under a folder with its size and date.
///
/// # Arguments
/// * `folder` - The folder.
/// * `entries` - The list to extend.
fn collect(folder: &Path, entries: &mut Vec<(PathBuf, u64, u128)>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            collect(&path, entries);
            continue;
        }
        let modified = metadata
            .modified()
            .ok()
            .and_then(|date| date.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos());
        entries.push((path, metadata.len(), modified));
    }
}

/// Takes the fingerprint of what `reg query` prints for a key or a value.
///
/// # Arguments
/// * `query` - The key and, for one value, `/v` and its name.
///
/// # Returns
/// The fingerprint, or `absent`.
fn registry_of(query: &[&str]) -> String {
    match Command::new("reg.exe").arg("query").args(query).output() {
        Ok(output) if output.status.success() => fingerprint(&output.stdout),
        _ => ABSENT.to_string(),
    }
}

/// Turns a value into a short text that changes when the value does.
///
/// # Arguments
/// * `value` - The value.
///
/// # Returns
/// 16 hexadecimal digits.
fn fingerprint(value: &impl Hash) -> String {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prints(entries: &[(&str, &str)]) -> Fingerprints {
        entries
            .iter()
            .map(|(place, print)| ((*place).to_string(), (*print).to_string()))
            .collect()
    }

    #[test]
    fn only_real_changes_are_named() {
        let before = prints(&[("a", "1"), ("b", "2"), ("c", RUNNING), ("d", ABSENT)]);
        assert!(changes(&before, &before).is_empty());
        let after = prints(&[("a", "1"), ("b", "9"), ("c", "3"), ("d", "4"), ("e", "5")]);
        assert_eq!(changes(&before, &after), ["b", "d", "e"]);
    }

    #[test]
    fn files_and_folders_change_their_fingerprint() {
        let folder = std::env::temp_dir().join(format!("rustle-guard-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        assert_eq!(listing_of(&folder), ABSENT);
        assert_eq!(contents_of(&folder.join("x")), ABSENT);
        fs::create_dir_all(folder.join("deep")).unwrap();
        fs::write(folder.join("deep").join("x"), "one").unwrap();
        let (listing, contents) = (
            listing_of(&folder),
            contents_of(&folder.join("deep").join("x")),
        );
        assert_eq!(listing_of(&folder), listing);
        fs::write(folder.join("deep").join("x"), "three").unwrap();
        assert_ne!(listing_of(&folder), listing);
        assert_ne!(contents_of(&folder.join("deep").join("x")), contents);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_record_of_this_pc_compares_equal_and_shows_only_places() {
        let file = std::env::temp_dir().join(format!("rustle-guard-{}.txt", std::process::id()));
        record(&file).unwrap();
        compare(&file).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        for line in text.lines() {
            let (print, _) = line.split_once('\t').unwrap();
            assert!(
                print.len() == 16 || print == ABSENT || print == RUNNING,
                "{line}"
            );
        }
        assert!(text.contains("the user's PATH") && text.contains(".ssh"));
        fs::write(&file, text.replace("the user's PATH", "gone")).unwrap();
        let error = compare(&file).unwrap_err();
        assert!(error.contains("the user's PATH"), "{error}");
        fs::remove_file(&file).unwrap();
    }
}
