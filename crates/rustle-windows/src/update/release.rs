use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use rustle_update::Version;

use crate::files::HELPER;
use crate::signature::sha256;

pub const PROGRAM: &str = "rustle.exe";
pub const CONSOLE_FOLDER: &str = "conpty";
const CONSOLE_FILES: [&str; 2] = ["conpty.dll", "OpenConsole.exe"];
const LICENSES: [&str; 5] = [
    "licenses/ConPTY-MIT.txt",
    "licenses/JetBrainsMono-OFL.txt",
    "licenses/LICENSE-APACHE.txt",
    "licenses/LICENSE-MIT.txt",
    "licenses/NOTICE.txt",
];
const NEW: &str = "new";
const CONTENTS: &str = "contents";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    files: Vec<(String, String)>,
}

/// Puts the files of a release in the order they are swapped, the program last; copies already out refuse a release with any other file.
///
/// # Arguments
/// * `listed` - The names in an archive, folders ending in a slash.
///
/// # Returns
/// The files, or `None` when one is missing, repeated or not among those a release holds.
pub fn in_order(listed: &[&str]) -> Option<Vec<String>> {
    let (folders, mut files): (Vec<&str>, Vec<&str>) =
        listed.iter().partition(|name| name.ends_with('/'));
    let console = files.iter().find_map(|name| {
        let (version, _) = name
            .strip_prefix(CONSOLE_FOLDER)?
            .strip_prefix('/')?
            .split_once('/')?;
        is_console_version(version).then(|| format!("{CONSOLE_FOLDER}/{version}"))
    })?;
    let expected: Vec<String> = LICENSES
        .map(str::to_string)
        .into_iter()
        .chain(CONSOLE_FILES.map(|file| format!("{console}/{file}")))
        .chain([HELPER, PROGRAM].map(str::to_string))
        .collect();
    let mut wanted: Vec<&str> = expected.iter().map(String::as_str).collect();
    wanted.sort_unstable();
    files.sort_unstable();
    let known = |folder: &&str| expected.iter().any(|name| name.starts_with(folder));
    (files == wanted && folders.iter().all(known)).then_some(expected)
}

/// Lists the files an update puts in the place of older ones.
///
/// # Returns
/// Every file but those of the console host.
pub fn replaced() -> impl Iterator<Item = &'static str> {
    LICENSES.into_iter().chain([HELPER, PROGRAM])
}

/// Tells whether a text is the version of a console host, which names its folder.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// True for numbers with dots between them.
fn is_console_version(text: &str) -> bool {
    text.split('.')
        .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Tells whether a file of a release belongs to its console host.
///
/// # Arguments
/// * `name` - The file.
///
/// # Returns
/// True inside `conpty/`.
pub fn is_console(name: &str) -> bool {
    name.starts_with(CONSOLE_FOLDER)
}

/// Names the folder an unpacked release waits in.
///
/// # Arguments
/// * `staging` - Where updates wait.
///
/// # Returns
/// Its path.
pub fn new_folder(staging: &Path) -> PathBuf {
    staging.join(NEW)
}

/// Writes a small text so that a power cut leaves all of it or nothing.
///
/// # Arguments
/// * `path` - The file.
/// * `text` - What it holds.
///
/// # Errors
/// Returns the I/O error.
pub fn write_whole(path: &Path, text: &str) -> io::Result<()> {
    let part = path.with_extension("part");
    let mut file = File::create(&part)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    super::patiently(|| fs::rename(&part, path))
}

impl Release {
    /// Records an unpacked release once all of it is on the disk.
    ///
    /// # Arguments
    /// * `staging` - Where updates wait.
    /// * `version` - The release's version.
    /// * `names` - Its files, in order.
    ///
    /// # Errors
    /// Returns the I/O error.
    pub fn record(staging: &Path, version: Version, names: &[String]) -> io::Result<()> {
        let folder = new_folder(staging);
        let mut text = format!("{version}\n");
        for name in names {
            let path = folder.join(name);
            super::patiently(|| OpenOptions::new().write(true).open(&path)?.sync_all())?;
            let digest = sha256(&fs::read(&path)?).ok_or(io::ErrorKind::Other)?;
            text.push_str(&format!("{digest} {name}\n"));
        }
        write_whole(&staging.join(CONTENTS), &text)
    }

    /// Reads the release that waits.
    ///
    /// # Arguments
    /// * `staging` - Where updates wait.
    ///
    /// # Returns
    /// The release, or `None` when none was recorded whole.
    pub fn waiting(staging: &Path) -> Option<Self> {
        let text = fs::read_to_string(staging.join(CONTENTS)).ok()?;
        let mut lines = text.lines();
        let version = Version::parse(lines.next()?)?;
        let files = lines
            .map(|line| {
                let (digest, name) = line.split_once(' ')?;
                Some((name.to_string(), digest.to_string()))
            })
            .collect::<Option<Vec<_>>>()?;
        let release = Self { version, files };
        (in_order(&release.names())? == release.names()).then_some(release)
    }

    /// Lists the files in the order they are swapped.
    ///
    /// # Returns
    /// Their names, with slashes.
    pub fn names(&self) -> Vec<&str> {
        self.files.iter().map(|(name, _)| name.as_str()).collect()
    }

    /// Tells whether every file is still the one that was recorded.
    ///
    /// # Arguments
    /// * `staging` - Where updates wait.
    ///
    /// # Returns
    /// False when one is missing or has changed.
    pub fn is_whole(&self, staging: &Path) -> bool {
        let folder = new_folder(staging);
        self.files.iter().all(|(name, digest)| {
            fs::read(folder.join(name))
                .is_ok_and(|content| sha256(&content).as_ref() == Some(digest))
        })
    }

    /// Forgets the release that waits.
    ///
    /// # Arguments
    /// * `staging` - Where updates wait.
    pub fn forget(staging: &Path) {
        let _ = super::patiently(|| fs::remove_file(staging.join(CONTENTS)));
        super::clear(&new_folder(staging));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELD: [&str; 13] = [
        "rustle.exe",
        "conpty/",
        "conpty/1.25.261221001/",
        "conpty/1.25.261221001/OpenConsole.exe",
        "conpty/1.25.261221001/conpty.dll",
        "licenses/",
        "licenses/ConPTY-MIT.txt",
        "licenses/JetBrainsMono-OFL.txt",
        "licenses/LICENSE-APACHE.txt",
        "licenses/LICENSE-MIT.txt",
        "licenses/NOTICE.txt",
        "rustle-helper.exe",
        "licenses/",
    ];

    #[test]
    fn a_release_is_swapped_with_its_program_last() {
        let names = in_order(&HELD).unwrap();
        assert_eq!(names.len(), 9);
        assert_eq!(names[7..], ["rustle-helper.exe", "rustle.exe"]);
        assert_eq!(names.iter().filter(|name| is_console(name)).count(), 2);
    }

    #[test]
    fn a_name_that_no_release_holds_is_refused() {
        for extra in [
            "../rustle.exe",
            "conpty/../../evil.dll",
            "/evil.exe",
            "C:/evil.exe",
            r"C:\evil.exe",
            r"..\evil.exe",
            r"licenses\NOTICE.txt",
            "rustle.exe:stream",
            "licenses/NUL.txt",
            "NUL",
            "RUSTLE.EXE",
            "rustle.exe ",
            "rustle.exe.",
            "rustle.exe",
            "version.dll",
            "conpty/1.25.261221001/other.dll",
            "conpty/1.26.0/conpty.dll",
            "other/",
            "../",
            "",
        ] {
            let mut listed = HELD.to_vec();
            listed.push(extra);
            assert_eq!(in_order(&listed), None, "{extra:?}");
        }
    }

    #[test]
    fn a_missing_file_or_an_odd_console_folder_is_refused() {
        for at in (0..HELD.len()).filter(|at| !HELD[*at].ends_with('/')) {
            let mut listed = HELD.to_vec();
            listed.remove(at);
            assert_eq!(in_order(&listed), None, "without {}", HELD[at]);
        }
        for version in ["..", "", "1..2", "NUL", "1.2 ", "1.2:x"] {
            let named: Vec<String> = HELD
                .iter()
                .map(|name| name.replace("1.25.261221001", version))
                .collect();
            let listed: Vec<&str> = named.iter().map(String::as_str).collect();
            assert_eq!(in_order(&listed), None, "{version:?}");
        }
        assert_eq!(in_order(&[]), None);
    }
}
