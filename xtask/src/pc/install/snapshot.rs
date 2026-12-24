#![allow(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

use rustle_windows::{Folder, known_folder};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW,
};
use windows::core::HSTRING;

use crate::conpty::system_tool;
use crate::util::{XResult, io_context, output};

const MACHINE_KEYS: [&str; 12] = [
    r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
    r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
    r"HKLM\SOFTWARE\Microsoft\PowerShell",
    r"HKLM\SOFTWARE\Microsoft\Windows Defender\Features",
    r"HKLM\SOFTWARE\Microsoft\Windows Defender\Real-Time Protection",
    r"HKLM\SOFTWARE\Microsoft\Windows Defender\Spynet",
    r"HKLM\SOFTWARE\Microsoft\Windows Defender\Windows Defender Exploit Guard",
    r"HKLM\SOFTWARE\Policies",
    r"HKLM\SOFTWARE\Classes\Directory",
    r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
    r"HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy",
];
const OWN_KEYS: [&str; 3] = [
    r"HKCU\Environment",
    r"HKCU\Software\Classes\Directory",
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall",
];
const NOISE: [&str; 24] = [
    r"file ~\NTUSER.DAT",
    r"file ~\ntuser.",
    r"file ~\AppData\Local\Microsoft\",
    r"folder ~\AppData\Local\Microsoft\",
    r"file ~\AppData\Local\D3DSCache\",
    r"folder ~\AppData\Local\D3DSCache",
    r"file ~\AppData\Local\Temp\is-",
    r"folder ~\AppData\Local\Temp\is-",
    r"folder ~\AppData\Local\VirtualStore",
    r"file ~\AppData\LocalLow\Microsoft\CryptnetUrlCache\",
    r"folder ~\AppData\LocalLow\Microsoft",
    r"file ~\AppData\Roaming\Microsoft\Protect\",
    r"folder ~\AppData\Roaming\Microsoft\Protect",
    r"folder ~\AppData\Roaming\Microsoft\Credentials",
    r"file ~\AppData\Roaming\Microsoft\Windows\Recent\",
    r"folder ~\AppData\Roaming\Microsoft\Windows\Recent\",
    r"registry HKEY_CURRENT_USER\System\GameConfigStore\",
    r"registry HKEY_CURRENT_USER\Volatile Environment\",
    r"registry HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Explorer\",
    r"registry HKEY_CURRENT_USER\Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\",
    r"registry HKEY_CURRENT_USER\Software\Classes\Local Settings\",
    r"registry HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Internet Settings\ZoneMap\",
    r"registry HKEY_CURRENT_USER\Software\Microsoft\SystemCertificates\TrustedPublisher\",
    r"registry HKEY_CURRENT_USER\Software\Microsoft\RestartManager",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    WholeUser,
    RustlePlaces,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot(BTreeMap<String, String>);

impl Snapshot {
    /// Lists files, registry values, menu entries, scheduled tasks and firewall rules with what tells whether they change.
    ///
    /// # Arguments
    /// * `scope` - Everything of this user, or only the places an installer of Rustle may touch.
    ///
    /// # Returns
    /// The list.
    ///
    /// # Errors
    /// Returns an error when the registry or the tasks cannot be read.
    pub fn take(scope: Scope) -> XResult<Self> {
        let folder = |folder| known_folder(folder).ok_or("a folder of this user is unknown");
        let home = folder(Folder::Profile)?;
        let mut found = BTreeMap::new();
        let roots = match scope {
            Scope::WholeUser => vec![
                home.clone(),
                PathBuf::from(r"C:\ProgramData\Microsoft\Windows\Start Menu"),
                PathBuf::from(r"C:\Users\Public\Desktop"),
            ],
            Scope::RustlePlaces => vec![
                folder(Folder::LocalData)?.join("Programs"),
                folder(Folder::StartMenu)?,
                folder(Folder::Desktop)?,
            ],
        };
        for root in &roots {
            list(root, &home, &mut found);
        }
        let keys: Vec<&str> = match scope {
            Scope::WholeUser => ["HKCU"].into_iter().chain(MACHINE_KEYS).collect(),
            Scope::RustlePlaces => OWN_KEYS.to_vec(),
        };
        let mut counts = Vec::new();
        for key in keys {
            let values = registry(key)?;
            counts.push(format!("{} in {key}", values.len()));
            for (place, value) in values {
                found.insert(format!("registry {place}"), value);
            }
        }
        println!("registry entries read: {}", counts.join(", "));
        if scope == Scope::WholeUser {
            let tasks = output(
                Command::new(system_tool("schtasks.exe")).args(["/Query", "/FO", "CSV", "/NH"]),
            )?;
            for task in tasks.lines().filter_map(|line| line.split(',').next()) {
                found.insert(format!("task {task}"), String::new());
            }
        }
        Ok(Self(found))
    }

    /// Reads one thing on the list.
    ///
    /// # Arguments
    /// * `place` - Its name on the list.
    ///
    /// # Returns
    /// What was noted of it, or `None` when it was not there.
    pub fn get(&self, place: &str) -> Option<&str> {
        self.0.get(place).map(String::as_str)
    }

    /// Names what is different in a later list, without what Windows changes by itself.
    ///
    /// # Arguments
    /// * `later` - The later list.
    ///
    /// # Returns
    /// What was added, removed or changed.
    pub fn changes(&self, later: &Self) -> BTreeSet<String> {
        self.0
            .keys()
            .chain(later.0.keys())
            .filter(|place| self.0.get(*place) != later.0.get(*place))
            .filter(|place| !NOISE.iter().any(|noise| place.starts_with(noise)))
            .cloned()
            .collect()
    }
}

/// Adds every file and folder under a folder, without following links.
///
/// # Arguments
/// * `folder` - The folder; one that cannot be read counts as empty.
/// * `home` - The user's folder, written as `~`.
/// * `found` - The list to extend.
fn list(folder: &Path, home: &Path, found: &mut BTreeMap<String, String>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        let shown = shown(&path, home);
        if metadata.is_dir() {
            found.insert(format!("folder {shown}"), String::new());
            list(&path, home, found);
        } else {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|date| date.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_nanos());
            found.insert(
                format!("file {shown}"),
                format!("{} bytes, {modified}", metadata.len()),
            );
        }
    }
}

/// Writes a path as the list does.
///
/// # Arguments
/// * `path` - The path.
/// * `home` - The user's folder.
///
/// # Returns
/// The path with the user's folder as `~`, or whole when it is outside.
pub fn shown(path: &Path, home: &Path) -> String {
    path.strip_prefix(home).map_or_else(
        |_| path.display().to_string(),
        |inside| format!(r"~\{}", inside.display()),
    )
}

/// Reads a registry key and everything under it.
///
/// # Arguments
/// * `key` - The key.
///
/// # Returns
/// Every key, ending in `\`, and value by its full name, with its type and data as `reg export` writes them; nothing for a missing key.
///
/// # Errors
/// Returns an error when the key is there and cannot be read whole.
pub fn registry(key: &str) -> XResult<BTreeMap<String, String>> {
    if is_missing(key) {
        return Ok(BTreeMap::new());
    }
    let file = std::env::temp_dir().join(format!("rustle-registry-{}.reg", std::process::id()));
    let exported = Command::new(system_tool("reg.exe"))
        .args(["export", key])
        .arg(&file)
        .arg("/y")
        .output()
        .map_err(io_context("start reg.exe"))?;
    if !exported.status.success() || !exported.stderr.is_empty() {
        let said = String::from_utf8_lossy(&exported.stderr);
        return Err(format!("could not read {key}: {}", said.trim()));
    }
    let bytes = fs::read(&file).map_err(io_context("read the registry export"))?;
    let _ = fs::remove_file(&file);
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    Ok(parse(&String::from_utf16_lossy(&units)))
}

/// Tells whether a registry key does not exist, which is not the same as being refused.
///
/// # Arguments
/// * `key` - The key, starting with `HKCU` or `HKLM`.
///
/// # Returns
/// True only when Windows says that there is none.
fn is_missing(key: &str) -> bool {
    let (hive, path) = key.split_once('\\').unwrap_or((key, ""));
    let hive = if hive == "HKLM" {
        HKEY_LOCAL_MACHINE
    } else {
        HKEY_CURRENT_USER
    };
    let mut opened = HKEY::default();
    let status = unsafe { RegOpenKeyExW(hive, &HSTRING::from(path), None, KEY_READ, &mut opened) };
    if status.is_ok() {
        let _ = unsafe { RegCloseKey(opened) };
    }
    status == ERROR_FILE_NOT_FOUND
}

/// Reads the text of a registry export.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// Every key, ending in `\`, and value by its full name.
fn parse(text: &str) -> BTreeMap<String, String> {
    let joined = text.replace("\\\r\n  ", "");
    let mut found = BTreeMap::new();
    let mut key = String::new();
    let mut last = None;
    for line in joined.lines().skip(1) {
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
            .filter(|_| line.starts_with("[HKEY_"))
        {
            let name = name.replacen(
                r"HKEY_CURRENT_USER\SOFTWARE",
                r"HKEY_CURRENT_USER\Software",
                1,
            );
            key = format!(r"{name}\");
            found.insert(key.clone(), String::new());
            last = None;
        } else if let Some((name, data)) = value(line) {
            let place = format!("{key}{name}");
            found.insert(place.clone(), data.to_string());
            last = Some(place);
        } else if let Some(data) = last.as_ref().and_then(|place| found.get_mut(place)) {
            data.push('\n');
            data.push_str(line);
        }
    }
    for data in found.values_mut() {
        data.truncate(data.trim_end_matches('\n').len());
    }
    found
}

/// Splits a line of a registry export into a value's name and data.
///
/// # Arguments
/// * `line` - The line.
///
/// # Returns
/// The name, `@` for the default value, and the data, or `None` for any other line.
fn value(line: &str) -> Option<(String, &str)> {
    if let Some(data) = line.strip_prefix("@=") {
        return Some(("@".to_string(), data));
    }
    let rest = line.strip_prefix('"')?;
    let mut name = String::new();
    let mut letters = rest.char_indices();
    while let Some((at, letter)) = letters.next() {
        match letter {
            '"' => return rest[at + 1..].strip_prefix('=').map(|data| (name, data)),
            '\\' => name.extend(letters.next().map(|(_, letter)| letter)),
            _ => name.push(letter),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_registry_export_becomes_keys_and_values() {
        let text = "\u{feff}Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Environment]\r\n\"Path\"=hex(2):41,00,\\\r\n  3b,00,00,00\r\n\"a \\\"b\\\"=\\\\\"=\"x=y\"\r\n\"two\"=\"one\r\nmore\"\r\n\r\n[HKEY_CURRENT_USER\\Empty]\r\n@=\"\"\r\n\r\n";
        let found = parse(text);
        let get = |name: &str| found.get(&format!(r"HKEY_CURRENT_USER\{name}"));
        assert_eq!(
            get(r"Environment\Path").unwrap(),
            "hex(2):41,00,3b,00,00,00"
        );
        assert_eq!(get(r#"Environment\a "b"=\"#).unwrap(), "\"x=y\"");
        assert_eq!(get(r"Environment\two").unwrap(), "\"one\nmore\"");
        assert_eq!(get(r"Empty\").unwrap(), "");
        assert_eq!(get(r"Empty\@").unwrap(), "\"\"");
        assert_eq!(found.len(), 6);
    }

    #[test]
    fn a_missing_key_is_empty_and_a_refused_one_is_an_error() {
        assert!(
            registry(r"HKCU\Software\NoSuchKey-Rustle")
                .unwrap()
                .is_empty()
        );
        assert!(!registry(r"HKCU\Environment").unwrap().is_empty());
        let refused = registry(r"HKLM\SECURITY").unwrap_err();
        assert!(refused.contains(r"HKLM\SECURITY"), "{refused}");
    }

    #[test]
    fn a_new_changed_or_removed_file_is_named_and_noise_is_not() {
        let home = std::env::temp_dir().join(format!("rustle-list-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(home.join(r"AppData\Local\Microsoft")).unwrap();
        for name in ["kept.txt", "changed.txt", "removed.txt"] {
            fs::write(home.join(name), "x").unwrap();
        }
        let take = || {
            let mut found = BTreeMap::new();
            list(&home, &home, &mut found);
            Snapshot(found)
        };
        let before = take();
        assert!(before.changes(&take()).is_empty());
        fs::write(home.join("changed.txt"), "longer").unwrap();
        fs::remove_file(home.join("removed.txt")).unwrap();
        fs::create_dir_all(home.join("añadida")).unwrap();
        fs::write(home.join(r"AppData\Local\Microsoft\noise"), "x").unwrap();
        let changes: Vec<String> = before.changes(&take()).into_iter().collect();
        assert_eq!(
            changes,
            [
                r"file ~\changed.txt",
                r"file ~\removed.txt",
                r"folder ~\añadida"
            ]
        );
        fs::remove_dir_all(&home).unwrap();
    }
}
