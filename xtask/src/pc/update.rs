mod player;
mod server;

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::i18n::{Language, Text};
use rustle_update::Problem;
use rustle_windows::{sha256, signature_of};

use super::desktop::{Desktop, wait_for};
use super::install::product::Product;
use super::install::snapshot::{Scope, Snapshot};
use super::install::{EVERY_TASK, STANDARD_PARENTS};
use super::runner::only_on_a_runner;
use crate::conpty::system_tool;
use crate::util::{XResult, io_context, output};
use player::Player;
use server::{Offer, Pace, Server};

pub const USAGE: &str = "these update the real program, so they only run on a CI runner; <files> holds the archive of the newer version, `other.p7s` by another certificate, `older.zip` and `outside.zip`, signed:
  update whole <setup.exe> <files> <folder> <en|es>    updates with sessions open, then uninstalls
  update running <setup.exe> <files> <folder> <en|es>  replaces every file of a running copy and goes on using it
  update refused <setup.exe> <files> <folder> <en|es>  offers wrong and broken downloads
  update held <setup.exe> <files> <folder> <en|es>     updates while another program holds a file, then once it lets go
  update halfway <setup.exe> <files> <folder> <en|es>  stops Rustle at many moments of an update
  update read-only <setup.exe> <files> <folder> <en|es>  opens a copy whose folder cannot be written";
const ARCHIVE_START: &str = "Rustle-";
const ARCHIVE_END: &str = "-windows-x64.zip";
const STAGING: &str = ".update";
const JOURNAL: &str = "swap";
const PROGRAM: &str = "rustle.exe";
const HELPER: &str = "rustle-helper.exe";
const UNINSTALLER: &str = "unins000";
const EVERYONE: &str = "*S-1-1-0";
const LAST_SHARE: u32 = 1;
const QUIET: Duration = Duration::from_secs(14);
const LIMIT: Duration = Duration::from_secs(30);
const MOMENTS: [u64; 10] = [
    0, 500, 1_000, 2_000, 3_000, 5_000, 8_000, 12_000, 20_000, 40_000,
];

type Listing = BTreeMap<String, String>;

struct Kit<'a> {
    product: Product,
    desktop: Desktop,
    language: Language,
    files: &'a Path,
    archive: PathBuf,
    version: String,
    pictures: PathBuf,
    root: PathBuf,
    clean: Snapshot,
}

/// Runs one part of the updater's suite.
///
/// # Arguments
/// * `args` - The part and its arguments.
///
/// # Errors
/// Returns an error outside a CI runner, for an unknown part or when it fails.
pub fn run(args: &[&str]) -> XResult<()> {
    let [part, setup, files, folder, language] = args else {
        return Err(format!("usage:\n{USAGE}"));
    };
    let check = match *part {
        "whole" => whole,
        "running" => under_a_running_copy,
        "refused" => refused,
        "held" => held,
        "halfway" => halfway,
        "read-only" => read_only,
        _ => return Err(format!("usage:\n{USAGE}")),
    };
    only_on_a_runner()?;
    let kit = Kit::open(
        Path::new(setup),
        Path::new(files),
        &Path::new(folder).join(part),
        language,
    )?;
    let outcome = check(&kit);
    let _ = fs::remove_dir_all(&kit.root);
    outcome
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
fn listing(folder: &Path) -> XResult<Listing> {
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

/// Leaves out of a listing what is not part of a release.
///
/// # Arguments
/// * `all` - The listing.
///
/// # Returns
/// The program's files, without the uninstaller and a waiting update.
fn program_files(all: Listing) -> Listing {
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
fn differences(one: &Listing, other: &Listing) -> Vec<String> {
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
fn same(when: &str, expected: &Listing, found: &Listing) -> XResult<()> {
    match differences(expected, found).as_slice() {
        [] => Ok(()),
        differ => Err(format!(
            "{when} these files are not as they should: {differ:?}"
        )),
    }
}

impl<'a> Kit<'a> {
    /// Installs the older version and finds the newer one.
    ///
    /// # Arguments
    /// * `setup` - The older version's installer.
    /// * `files` - The folder with the archives.
    /// * `folder` - Where logs and pictures go.
    /// * `language` - `en` or `es`.
    ///
    /// # Returns
    /// What a part needs.
    ///
    /// # Errors
    /// Returns an error when something is missing, Rustle is installed already or the installer fails.
    fn open(setup: &Path, files: &'a Path, folder: &Path, language: &str) -> XResult<Self> {
        let product = Product::open(setup, folder, language)?;
        if product.is_test_copy() || !product.details()?.is_empty() || product.folder().exists() {
            return Err("this needs the installer of Rustle, not installed yet".to_string());
        }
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
        let root = std::env::temp_dir().join(format!("rustle update ñ {}", std::process::id()));
        let kit = Self {
            language: if product.in_spanish() {
                Language::Es
            } else {
                Language::En
            },
            desktop: Desktop::connect()?,
            product,
            files,
            archive,
            version,
            pictures: folder.to_path_buf(),
            root,
            clean: Snapshot::take(Scope::RustlePlaces)?,
        };
        match kit.product.install(&[&format!("/TASKS={EVERY_TASK}")])? {
            0 => Ok(kit),
            code => Err(format!("the installer ended with {code}")),
        }
    }

    /// Lists what is installed.
    ///
    /// # Returns
    /// Every file, a waiting update and the uninstaller too.
    ///
    /// # Errors
    /// Returns an error when a file cannot be read.
    fn installed(&self) -> XResult<Listing> {
        listing(&self.product.folder())
    }

    /// Lists the files of the newer version as its archive holds them.
    ///
    /// # Returns
    /// The listing.
    ///
    /// # Errors
    /// Returns an error when it cannot be unpacked.
    fn newer(&self) -> XResult<Listing> {
        let folder = self.unpacked()?;
        let found = listing(&folder);
        let _ = fs::remove_dir_all(&folder);
        found
    }

    /// Unpacks the newer version outside the installed folder.
    ///
    /// # Returns
    /// The folder.
    ///
    /// # Errors
    /// Returns an error when `tar` fails.
    fn unpacked(&self) -> XResult<PathBuf> {
        let folder = self.root.with_extension("newer");
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).map_err(io_context("create a folder"))?;
        output(
            Command::new(system_tool("tar.exe"))
                .args(["-x", "-f"])
                .arg(&self.archive)
                .arg("-C")
                .arg(&folder),
        )?;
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
    fn offer(&self, version: &str, archive: &Path, signature: &Path) -> XResult<Offer> {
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
    fn good(&self) -> XResult<Offer> {
        self.offer(&self.version, &self.archive, &signature_of(&self.archive))
    }

    /// Opens the installed Rustle.
    ///
    /// # Arguments
    /// * `server` - Where it looks for updates.
    ///
    /// # Returns
    /// The running program.
    ///
    /// # Errors
    /// Returns an error when no window opens.
    fn play(&self, server: &Server) -> XResult<Player<'_>> {
        Player::open(
            &self.product,
            &self.desktop,
            &self.root,
            &self.pictures,
            self.language,
            &server.address,
        )
    }

    /// Opens the installed Rustle and downloads the newer version.
    ///
    /// # Arguments
    /// * `server` - Where it looks for updates.
    ///
    /// # Returns
    /// The running program, whose update waits for the end.
    ///
    /// # Errors
    /// Returns an error when the update does not get that far.
    fn ready(&self, server: &Server) -> XResult<Player<'_>> {
        let player = self.play(server)?;
        player.press(Text::UpdateNow)?;
        player.wait_for(player.say(Text::RestartToUpdate))?;
        Ok(player)
    }

    /// Checks that 'Installed apps' shows a version.
    ///
    /// # Arguments
    /// * `version` - The version.
    ///
    /// # Errors
    /// Returns an error when it shows another one.
    fn is_listed_as(&self, version: &str) -> XResult<()> {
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

/// Updates with PowerShell and Command Prompt open, looks at every step, and uninstalls.
///
/// # Arguments
/// * `kit` - What it needs.
///
/// # Errors
/// Returns the first thing that is not as it should be.
fn whole(kit: &Kit<'_>) -> XResult<()> {
    let started = kit.installed()?;
    let server = Offer {
        pace: Pace::Slow,
        ..kit.good()?
    }
    .serve()?;
    let mut player = kit.play(&server)?;
    player.prove("powershell", "before")?;
    player.open_session("Command Prompt")?;
    player.prove("cmd", "before")?;
    player.wait_for(player.say(Text::UpdateNow))?;
    player.picture("1-available")?;
    player.settings("2-settings-available", Text::WhatsNew)?;
    let asked = Instant::now();
    player.press(Text::UpdateNow)?;
    player.picture("3-downloading")?;
    player.wait_for(player.say(Text::RestartToUpdate))?;
    let ready = asked.elapsed();
    player.picture("4-ready")?;
    player.settings("5-settings-ready", Text::RestartToUpdate)?;
    player.prove("cmd", "ready")?;
    let asked = Instant::now();
    player.restart_to_update()?;
    let restarted = asked.elapsed();
    println!(
        "update: {} to {}: ready {} ms after the click, 4,000 of them the feed's own wait; the new window {} ms after 'Restart to Update'",
        kit.product.version,
        kit.version,
        ready.as_millis(),
        restarted.as_millis()
    );
    player.picture("6-updated")?;
    player.prove("powershell", "updated")?;
    let reopened = player.reopen()?;
    if reopened != ["cmd", "powershell"] {
        return Err(format!("the sessions that came back are {reopened:?}"));
    }
    player.picture("7-sessions-back")?;
    player.settings("8-settings-updated", Text::CheckNow)?;
    let now = kit.installed()?;
    same(
        "after the update",
        &kit.newer()?,
        &program_files(now.clone()),
    )?;
    let uninstaller = |all: &Listing| -> Listing {
        all.iter()
            .filter(|(name, _)| name.starts_with(UNINSTALLER))
            .map(|(name, digest)| (name.clone(), digest.clone()))
            .collect()
    };
    same(
        "after the update",
        &uninstaller(&started),
        &uninstaller(&now),
    )?;
    kit.is_listed_as(&kit.version)?;
    player.close()?;
    print_listing("installed after the update", &kit.installed()?);
    remove(kit)
}

/// Prints a listing.
///
/// # Arguments
/// * `what` - What it shows.
/// * `files` - The listing.
fn print_listing(what: &str, files: &Listing) {
    println!("update: {what}:");
    for (name, digest) in files {
        println!("  {digest} {name}");
    }
}

/// Uninstalls an updated copy and checks that everything the installer had added is gone.
///
/// # Arguments
/// * `kit` - What it needs.
///
/// # Errors
/// Returns an error naming what stays.
fn remove(kit: &Kit<'_>) -> XResult<()> {
    match kit.product.uninstall()? {
        0 => {}
        code => return Err(format!("the uninstaller ended with {code}")),
    }
    let left: Vec<String> = kit
        .clean
        .changes(&Snapshot::take(Scope::RustlePlaces)?)
        .into_iter()
        .filter(|place| !STANDARD_PARENTS.contains(&place.as_str()))
        .collect();
    if !left.is_empty() {
        return Err(format!("the uninstaller of the updated copy left {left:?}"));
    }
    println!("update: the uninstaller removed the updated copy and left nothing of it");
    Ok(())
}

/// Replaces every file of a copy that runs with sessions open, as an update does, and goes on using it.
///
/// # Arguments
/// * `kit` - What it needs.
///
/// # Errors
/// Returns the first thing that did not work.
fn under_a_running_copy(kit: &Kit<'_>) -> XResult<()> {
    let server = kit.good()?.serve()?;
    let mut player = kit.play(&server)?;
    player.prove("powershell", "before")?;
    player.open_session("Command Prompt")?;
    player.prove("cmd", "before")?;
    let newer = kit.unpacked()?;
    let folder = kit.product.folder();
    let aside = folder.join(STAGING).join("aside");
    let before = program_files(kit.installed()?);
    for name in before.keys() {
        let (place, kept) = (folder.join(name), aside.join(name));
        let next = folder.join(STAGING).join("next");
        fs::create_dir_all(kept.parent().unwrap_or(&aside))
            .and_then(|()| fs::hard_link(&place, &kept))
            .and_then(|()| fs::copy(newer.join(name), &next))
            .and_then(|_| fs::rename(&next, &place))
            .map_err(io_context(format!("replace {name} under a running copy")))?;
    }
    let _ = fs::remove_dir_all(&newer);
    same(
        "with every file replaced",
        &kit.newer()?,
        &program_files(kit.installed()?),
    )?;
    same("kept aside,", &before, &listing(&aside)?)?;
    println!(
        "update: {} files of a running copy replaced, its program, helper and console host among them",
        before.len()
    );
    player.prove("cmd", "replaced")?;
    player.open_session("Windows PowerShell")?;
    player.prove("powershell", "replaced")?;
    player.picture("still-the-old-one")?;
    player.close()?;
    player.open_again()?;
    player.prove("powershell", "newer")?;
    player.settings("the-new-one", Text::CheckNow)?;
    player.close()?;
    same(
        "after the first start,",
        &kit.newer()?,
        &program_files(kit.installed()?),
    )?;
    if folder.join(STAGING).exists() {
        return Err("the replaced files stayed after the next start".to_string());
    }
    println!("update: the old copy went on to its end; the new one started and removed the rest");
    Ok(())
}

/// Offers downloads that are wrong in every way, one after the other, and uses the version that stays.
///
/// # Arguments
/// * `kit` - What it needs.
///
/// # Errors
/// Returns an error when one is taken, gives another reason or changes a file.
fn refused(kit: &Kit<'_>) -> XResult<()> {
    let before = kit.installed()?;
    print_listing("installed", &before);
    let good = kit.good()?;
    let mut changed = good.archive.to_vec();
    let middle = changed.len() / 2;
    changed[middle] ^= 1;
    let tampered = Offer {
        archive: changed.clone().into(),
        ..good.clone()
    };
    let signature = good.signature.to_vec();
    let named = |name: &str| kit.files.join(name);
    let beside = |name: &str| signature_of(&named(name));
    let cases = [
        ("tampered", tampered, Problem::ChecksumMismatch),
        (
            "tampered-with-its-digest",
            Offer::new(&kit.version, changed, signature),
            Problem::BadSignature,
        ),
        (
            "other-certificate",
            kit.offer(&kit.version, &kit.archive, &named("other.p7s"))?,
            Problem::BadSignature,
        ),
        (
            "wrong-version",
            kit.offer("9.0.0", &kit.archive, &signature_of(&kit.archive))?,
            Problem::WrongVersion,
        ),
        (
            "older-under-a-newer-number",
            kit.offer(&kit.version, &named("older.zip"), &beside("older.zip"))?,
            Problem::WrongVersion,
        ),
        (
            "cut-short",
            Offer {
                pace: Pace::Cut,
                ..good.clone()
            },
            Problem::DownloadFailed,
        ),
        (
            "file-outside",
            kit.offer(&kit.version, &named("outside.zip"), &beside("outside.zip"))?,
            Problem::WrongApp,
        ),
    ];
    for (name, offer, problem) in cases {
        let _ = fs::remove_dir_all(&kit.root);
        let mut player = kit.play(&offer.serve()?)?;
        player.press(Text::UpdateNow)?;
        player.told(problem)?;
        player.picture(name)?;
        if name == "tampered" {
            player.settings("settings-failed", Text::Retry)?;
        }
        player.prove("powershell", name)?;
        player.close()?;
        same(&format!("after {name}"), &before, &kit.installed()?)?;
        println!(
            "update: {name}: {problem:?}, and the same {} files",
            before.len()
        );
    }
    not_offered(kit, &before)
}

/// Offers an older version, which must not even be mentioned.
///
/// # Arguments
/// * `kit` - What it needs.
/// * `before` - What is installed.
///
/// # Errors
/// Returns an error when it is offered or a file changes.
fn not_offered(kit: &Kit<'_>, before: &Listing) -> XResult<()> {
    let _ = fs::remove_dir_all(&kit.root);
    let older = kit.files.join("older.zip");
    let server = kit.offer("0.5.0", &older, &signature_of(&older))?.serve()?;
    let mut player = kit.play(&server)?;
    thread::sleep(QUIET);
    if !server.was_asked() || player.shows(player.say(Text::UpdateNow)) {
        return Err("an older version was offered, or nobody looked for one".to_string());
    }
    player.settings("older-release", Text::CheckNow)?;
    player.prove("powershell", "older-release")?;
    player.close()?;
    same("after an older release", before, &kit.installed()?)?;
    println!("update: an older release is not offered, and the same files");
    Ok(())
}

/// Opens a file as a program that shares it with nobody who wants to replace it.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// The open file.
///
/// # Errors
/// Returns an error when it cannot be opened.
fn hold(path: &Path) -> XResult<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(LAST_SHARE)
        .open(path)
        .map_err(io_context("hold a file"))
}

/// Updates while another program holds a file, which calls it off, and again once the file is free.
///
/// # Arguments
/// * `kit` - What it needs.
///
/// # Errors
/// Returns the first thing that is not as it should be.
fn held(kit: &Kit<'_>) -> XResult<()> {
    let before = program_files(kit.installed()?);
    let server = kit.good()?.serve()?;
    let mut player = kit.ready(&server)?;
    let file = hold(&kit.product.folder().join(HELPER))?;
    let asked = Instant::now();
    player.restart_to_update()?;
    let restarted = asked.elapsed();
    player.told(Problem::FilesInUse)?;
    player.picture("called-off")?;
    same(
        "after an update that was called off",
        &before,
        &program_files(kit.installed()?),
    )?;
    kit.is_listed_as(&kit.product.version)?;
    player.prove("powershell", "called-off")?;
    println!(
        "update: with {HELPER} held the same {} files stay, the old version is back after {} ms and says why",
        before.len(),
        restarted.as_millis()
    );
    drop(file);
    player.wait_for(player.say(Text::RestartToUpdate))?;
    player.restart_to_update()?;
    player.prove("powershell", "let-go")?;
    player.picture("let-go")?;
    same(
        "once the file was free",
        &kit.newer()?,
        &program_files(kit.installed()?),
    )?;
    kit.is_listed_as(&kit.version)?;
    println!("update: once it is free the waiting update goes in without another download");
    player.close()
}

/// Ends Rustle at many moments of an update, as a power cut does, and starts it again after each.
///
/// # Arguments
/// * `kit` - What it needs.
///
/// # Errors
/// Returns an error when a start does not leave one whole version.
fn halfway(kit: &Kit<'_>) -> XResult<()> {
    let older = program_files(kit.installed()?);
    let newer = kit.newer()?;
    let server = kit.good()?.serve()?;
    let mut player = kit.ready(&server)?;
    let journal = kit.product.folder().join(STAGING).join(JOURNAL);
    let mut cut = 0;
    for moment in MOMENTS {
        let family = player.family()?;
        player.ask_to_close();
        let asked = Instant::now();
        while !journal.exists() && asked.elapsed() < LIMIT {
            std::hint::spin_loop();
        }
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_micros(moment) {
            std::hint::spin_loop();
        }
        player.kill();
        super::live::all_gone(&family)?;
        let open = journal.exists();
        cut += usize::from(open);
        let found = program_files(kit.installed()?);
        if !found.contains_key(PROGRAM) {
            return Err(format!("stopped after {moment} µs there is no {PROGRAM}"));
        }
        let (from_old, from_new) = (
            differences(&older, &found).len(),
            differences(&newer, &found).len(),
        );
        player.open_again()?;
        let expected = wait_for("one whole version", LIMIT, || {
            let found = program_files(kit.installed().ok()?);
            if journal.exists() {
                None
            } else if differences(&older, &found).is_empty() {
                Some(&kit.product.version)
            } else if differences(&newer, &found).is_empty() {
                Some(&kit.version)
            } else {
                None
            }
        })?;
        player.prove("powershell", &format!("stopped-{moment}"))?;
        println!(
            "update: stopped {moment} µs after it began, {}: {from_old} files unlike the old version, {from_new} unlike the new; the next start is {expected}, whole",
            if open { "half-way" } else { "at its end" }
        );
        kit.is_listed_as(expected)?;
        if *expected == kit.version {
            break;
        }
        player.wait_for(player.say(Text::RestartToUpdate))?;
    }
    player.close()?;
    if cut == 0 {
        return Err("no stop came in the middle of an update".to_string());
    }
    println!("update: {cut} stops came half-way and each start ended with one whole version");
    Ok(())
}

/// Opens a copy whose folder this user may not write to, which says how to update instead.
///
/// # Arguments
/// * `kit` - What it needs.
///
/// # Errors
/// Returns an error when it offers to update itself or changes a file.
fn read_only(kit: &Kit<'_>) -> XResult<()> {
    let before = kit.installed()?;
    let server = kit.good()?.serve()?;
    let folder = kit.product.folder();
    let may = |change: &[&str]| {
        output(
            Command::new(system_tool("icacls.exe"))
                .arg(&folder)
                .args(change),
        )
        .map(|_| ())
    };
    may(&["/deny", &format!("{EVERYONE}:(WD,AD)")])?;
    let outcome = (|| {
        let mut player = kit.play(&server)?;
        thread::sleep(QUIET);
        if player.shows(player.say(Text::UpdateNow)) {
            return Err("an update was offered where it cannot go in".to_string());
        }
        player.settings("read-only", Text::UpdateManualTitle)?;
        player.prove("powershell", "read-only")?;
        player.close()?;
        same("of a folder only to read", &before, &kit.installed()?)
    })();
    may(&["/remove:d", EVERYONE])?;
    outcome?;
    println!("update: in a folder it cannot write Rustle offers no update and says what to do");
    Ok(())
}
