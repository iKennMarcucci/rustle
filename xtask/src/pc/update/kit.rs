use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use rustle_core::i18n::{Language, Text};
use rustle_store::tree_size;
use rustle_windows::{app_dirs, sha256, signature_of};

use super::player::Player;
use super::server::{Offer, Server};
use crate::conpty::system_tool;
use crate::pc::desktop::Desktop;
use crate::pc::install::EVERY_TASK;
use crate::pc::install::product::Product;
use crate::pc::install::snapshot::{Scope, Snapshot};
use crate::util::{XResult, io_context, output};

const ARCHIVE_START: &str = "Rustle-";
const ARCHIVE_END: &str = "-windows-x64.zip";
pub const OLDER: &str = "older.zip";
pub const STAGING: &str = ".update";
pub const PROGRAM: &str = "rustle.exe";
pub const DATA: &str = "data";
pub const UNINSTALLER: &str = "unins000";

pub type Listing = BTreeMap<String, String>;

pub struct Kit<'a> {
    pub folder: PathBuf,
    pub desktop: Desktop,
    pub language: Language,
    pub files: &'a Path,
    pub archive: PathBuf,
    pub version: String,
    pub pictures: PathBuf,
    pub root: PathBuf,
    pub clean: Snapshot,
}

pub struct Installed<'a> {
    pub kit: Kit<'a>,
    pub product: Product,
}

/// Lists the files under a folder with their digests.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Returns
/// Each digest by its file's name inside the folder.
///
/// # Errors
/// Returns an error when one cannot be read.
pub fn listing(folder: &Path) -> XResult<Listing> {
    let mut found = Listing::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(next) = folders.pop() {
        for entry in fs::read_dir(&next).map_err(io_context("list a folder"))? {
            let path = entry.map_err(io_context("list a folder"))?.path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let content =
                fs::read(&path).map_err(io_context(format!("read {}", path.display())))?;
            let name = path.strip_prefix(folder).unwrap_or(&path);
            found.insert(
                name.display().to_string(),
                sha256(&content).unwrap_or_default(),
            );
        }
    }
    Ok(found)
}

/// Finds the files under a folder, without reading them.
///
/// # Arguments
/// * `folder` - The folder; one that is missing holds nothing.
///
/// # Returns
/// Their paths.
fn files_below(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.path())
        .flat_map(|path| {
            if path.is_dir() {
                files_below(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}

/// Names the folder where a part keeps what it makes.
///
/// # Returns
/// A folder of this process, with a space and an accent.
pub fn own_folder() -> PathBuf {
    std::env::temp_dir().join(format!("rustle update ñ {}", std::process::id()))
}

/// Unpacks an archive as a user would.
///
/// # Arguments
/// * `archive` - The archive.
/// * `folder` - Where to, made when it is missing.
///
/// # Errors
/// Returns an error when `tar` fails.
pub fn unpack(archive: &Path, folder: &Path) -> XResult<()> {
    fs::create_dir_all(folder).map_err(io_context("create a folder"))?;
    output(
        Command::new(system_tool("tar.exe"))
            .args(["-x", "-f"])
            .arg(archive)
            .arg("-C")
            .arg(folder),
    )
    .map(|_| ())
}

/// Leaves out of a listing what is not part of a release.
///
/// # Arguments
/// * `all` - The listing.
///
/// # Returns
/// The program's files, without the uninstaller and a waiting update.
pub fn program_files(all: Listing) -> Listing {
    all.into_iter()
        .filter(|(name, _)| !name.starts_with(UNINSTALLER) && !name.starts_with(STAGING))
        .collect()
}

/// Names what differs between two listings.
///
/// # Arguments
/// * `one` - A listing.
/// * `other` - Another one.
///
/// # Returns
/// The files that are missing, new or changed.
pub fn differences(one: &Listing, other: &Listing) -> Vec<String> {
    one.keys()
        .chain(other.keys().filter(|name| !one.contains_key(*name)))
        .filter(|name| one.get(*name) != other.get(*name))
        .cloned()
        .collect()
}

/// Checks that a folder holds what it should.
///
/// # Arguments
/// * `when` - The moment, for the error.
/// * `expected` - What it should hold.
/// * `found` - What it holds.
///
/// # Errors
/// Returns an error naming the files that differ.
pub fn same(when: &str, expected: &Listing, found: &Listing) -> XResult<()> {
    match differences(expected, found).as_slice() {
        [] => Ok(()),
        differ => Err(format!(
            "{when} these files are not as they should: {differ:?}"
        )),
    }
}

impl<'a> Kit<'a> {
    /// Finds the newer version and prepares folders of its own.
    ///
    /// # Arguments
    /// * `folder` - The program folder to update.
    /// * `files` - The folder with the archives.
    /// * `pictures` - Where pictures go.
    /// * `language` - `en` or `es`.
    ///
    /// # Returns
    /// What a part needs.
    ///
    /// # Errors
    /// Returns an error when no archive is there, the language is unknown or a folder cannot be made.
    pub fn new(folder: PathBuf, files: &'a Path, pictures: &Path, language: &str) -> XResult<Self> {
        let (archive, version) = fs::read_dir(files)
            .map_err(io_context("read the folder with the archives"))?
            .flatten()
            .find_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let version = name
                    .strip_prefix(ARCHIVE_START)?
                    .strip_suffix(ARCHIVE_END)?;
                Some((entry.path(), version.to_string()))
            })
            .ok_or("there is no archive of a newer version")?;
        let root = own_folder();
        fs::create_dir_all(&root).map_err(io_context("create a folder"))?;
        Ok(Self {
            folder,
            desktop: Desktop::connect()?,
            language: match language {
                "en" => Language::En,
                "es" => Language::Es,
                _ => return Err(format!("{language} is not en or es")),
            },
            files,
            archive,
            version,
            pictures: pictures.to_path_buf(),
            root,
            clean: Snapshot::take(Scope::RustlePlaces)?,
        })
    }

    /// Unpacks the older version by hand.
    ///
    /// # Arguments
    /// * `folder` - Where to, which must not be there yet.
    /// * `files` - The folder with the archives.
    /// * `pictures` - Where pictures go.
    /// * `language` - `en` or `es`.
    ///
    /// # Returns
    /// What the part needs.
    ///
    /// # Errors
    /// Returns an error when the folder is there, something is missing or it cannot be unpacked.
    pub fn unzip(
        folder: PathBuf,
        files: &'a Path,
        pictures: &Path,
        language: &str,
    ) -> XResult<Self> {
        if folder.exists() {
            return Err(format!("{} is there already", folder.display()));
        }
        let kit = Self::new(folder, files, pictures, language)?;
        unpack(&files.join(OLDER), &kit.folder)?;
        Ok(kit)
    }

    /// Prints Rustle's log and the files it keeps with their sizes, for a part that failed.
    pub fn keep_traces(&self) {
        let dirs = app_dirs().moved_to(&self.root.join(DATA));
        println!("update: files left:");
        for place in dirs.written() {
            for file in files_below(place) {
                println!("  {} B {}", tree_size(&file), file.display());
            }
        }
        for name in ["rustle.old.log", "rustle.log"] {
            if let Ok(log) = fs::read_to_string(dirs.logs.join(name)) {
                println!("update: {name}:\n{log}");
            }
        }
    }

    /// Lists the program folder.
    ///
    /// # Returns
    /// Every file, a waiting update and the uninstaller too.
    ///
    /// # Errors
    /// Returns an error when a file cannot be read.
    pub fn installed(&self) -> XResult<Listing> {
        listing(&self.folder)
    }

    /// Lists the files of the newer version as its archive holds them.
    ///
    /// # Returns
    /// The listing.
    ///
    /// # Errors
    /// Returns an error when it cannot be unpacked.
    pub fn newer(&self) -> XResult<Listing> {
        let folder = self.unpacked()?;
        let found = listing(&folder);
        let _ = fs::remove_dir_all(&folder);
        found
    }

    /// Unpacks the newer version outside the program folder.
    ///
    /// # Returns
    /// The folder.
    ///
    /// # Errors
    /// Returns an error when `tar` fails.
    pub fn unpacked(&self) -> XResult<PathBuf> {
        let folder = self.root.with_extension("newer");
        let _ = fs::remove_dir_all(&folder);
        unpack(&self.archive, &folder)?;
        Ok(folder)
    }

    /// Offers one of the archives.
    ///
    /// # Arguments
    /// * `version` - The version announced.
    /// * `archive` - The archive.
    /// * `signature` - Its signature.
    ///
    /// # Returns
    /// An offer that says the truth about the file.
    ///
    /// # Errors
    /// Returns an error when one cannot be read.
    pub fn offer(&self, version: &str, archive: &Path, signature: &Path) -> XResult<Offer> {
        let read =
            |path: &Path| fs::read(path).map_err(io_context(format!("read {}", path.display())));
        Ok(Offer::new(version, read(archive)?, read(signature)?))
    }

    /// Offers the newer version as a real release does.
    ///
    /// # Returns
    /// The offer.
    ///
    /// # Errors
    /// Returns an error when it cannot be read.
    pub fn good(&self) -> XResult<Offer> {
        self.offer(&self.version, &self.archive, &signature_of(&self.archive))
    }

    /// Opens the older version.
    ///
    /// # Arguments
    /// * `server` - Where it looks for updates.
    ///
    /// # Returns
    /// The running program.
    ///
    /// # Errors
    /// Returns an error when no window opens.
    pub fn play(&self, server: &Server) -> XResult<Player<'_>> {
        Player::open(
            &self.folder.join(PROGRAM),
            &self.desktop,
            &self.root.join(DATA),
            &self.pictures,
            self.language,
            &server.address,
        )
    }

    /// Opens the older version and downloads the newer version.
    ///
    /// # Arguments
    /// * `server` - Where it looks for updates.
    ///
    /// # Returns
    /// The running program, whose update waits for the end.
    ///
    /// # Errors
    /// Returns an error when the update does not get that far.
    pub fn ready(&self, server: &Server) -> XResult<Player<'_>> {
        let player = self.play(server)?;
        player.press(Text::UpdateNow)?;
        player.wait_for(player.say(Text::RestartToUpdate))?;
        Ok(player)
    }
}

impl<'a> Installed<'a> {
    /// Installs the older version with everything the installer offers.
    ///
    /// # Arguments
    /// * `setup` - Its installer.
    /// * `files` - The folder with the archives.
    /// * `folder` - Where logs and pictures go.
    /// * `language` - `en` or `es`.
    ///
    /// # Returns
    /// The installed copy and what a part needs.
    ///
    /// # Errors
    /// Returns an error when something is missing, Rustle is installed already or the installer fails.
    pub fn open(setup: &Path, files: &'a Path, folder: &Path, language: &str) -> XResult<Self> {
        let product = Product::open(setup, folder, language)?;
        if product.is_test_copy() || !product.details()?.is_empty() || product.folder().exists() {
            return Err("this needs the installer of Rustle, not installed yet".to_string());
        }
        let kit = Kit::new(product.folder(), files, folder, language)?;
        match product.install(&[&format!("/TASKS={EVERY_TASK}")])? {
            0 => Ok(Self { kit, product }),
            code => Err(format!("the installer ended with {code}")),
        }
    }

    /// Checks that 'Installed apps' shows a version.
    ///
    /// # Arguments
    /// * `version` - The version.
    ///
    /// # Errors
    /// Returns an error when it shows another one.
    pub fn is_listed_as(&self, version: &str) -> XResult<()> {
        let details = self.product.details()?;
        match details.get("DisplayVersion") {
            Some(shown) if shown == version => {
                println!(
                    "update: 'Installed apps' shows {version}, major {:?} and minor {:?}",
                    details.get("VersionMajor"),
                    details.get("VersionMinor")
                );
                Ok(())
            }
            shown => Err(format!(
                "'Installed apps' shows {shown:?} instead of {version}"
            )),
        }
    }
}

/// Prints a listing.
///
/// # Arguments
/// * `what` - What it shows.
/// * `files` - The listing.
pub fn print_listing(what: &str, files: &Listing) {
    println!("update: {what}:");
    for (name, digest) in files {
        println!("  {digest} {name}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(entries: &[(&str, &str)]) -> Listing {
        entries
            .iter()
            .map(|(name, digest)| (name.to_string(), digest.to_string()))
            .collect()
    }

    #[test]
    fn a_missing_a_new_and_a_changed_file_all_count() {
        let one = files(&[("a", "1"), ("b", "2"), ("c", "3")]);
        let other = files(&[("a", "1"), ("b", "9"), ("d", "4")]);
        assert_eq!(differences(&one, &other), ["b", "c", "d"]);
        assert!(same("now", &one, &one).is_ok());
        assert!(same("now", &one, &other).is_err());
    }

    #[test]
    fn the_uninstaller_and_a_waiting_update_are_not_of_the_program() {
        let all = files(&[
            (r".update\contents", "1"),
            (r"conpty\1.2\conpty.dll", "2"),
            ("rustle.exe", "3"),
            ("unins000.dat", "4"),
        ]);
        let program = program_files(all);
        assert_eq!(program.len(), 2);
        assert!(program.contains_key("rustle.exe"));
    }
}
