use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::i18n::Text;
use rustle_update::Problem;
use rustle_windows::signature_of;

use super::kit::{
    DATA, Installed, Kit, Listing, OLDER, PROGRAM, STAGING, differences, print_listing,
    program_files, same,
};
use super::server::{Offer, Pace};
use crate::conpty::system_tool;
use crate::pc::desktop::wait_for;
use crate::pc::live::all_gone;
use crate::util::{XResult, io_context, run};

const JOURNAL: &str = "swap";
const HELPER: &str = "rustle-helper.exe";
const OUTSIDE: &str = "outside.zip";
const EVERYONE: &str = "*S-1-1-0";
const GAVE_WAY: &str = "the installed version starts instead";
const LAST_SHARE: u32 = 1;
const QUIET: Duration = Duration::from_secs(14);
const LIMIT: Duration = Duration::from_secs(30);
const MOMENTS: [u64; 10] = [
    0, 500, 1_000, 2_000, 3_000, 5_000, 8_000, 12_000, 20_000, 40_000,
];

/// Offers downloads that are wrong in every way, one after the other, and uses the version that stays.
///
/// # Arguments
/// * `copy` - The installed copy.
///
/// # Errors
/// Returns an error when one is taken, gives another reason or changes a file.
pub fn refused(copy: &Installed<'_>) -> XResult<()> {
    let kit = &copy.kit;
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
            kit.offer(&kit.version, &named(OLDER), &beside(OLDER))?,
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
            kit.offer(&kit.version, &named(OUTSIDE), &beside(OUTSIDE))?,
            Problem::WrongApp,
        ),
    ];
    for (name, offer, problem) in cases {
        let _ = fs::remove_dir_all(kit.root.join(DATA));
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
    let _ = fs::remove_dir_all(kit.root.join(DATA));
    let older = kit.files.join(OLDER);
    let server = kit.offer("0.5.0", &older, &signature_of(&older))?.serve()?;
    let mut player = kit.play(&server)?;
    thread::sleep(QUIET);
    if !server.was_asked() || player.shows(player.say(Text::UpdateNow))? {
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
/// * `copy` - The installed copy.
///
/// # Errors
/// Returns the first thing that is not as it should be.
pub fn held(copy: &Installed<'_>) -> XResult<()> {
    let kit = &copy.kit;
    let before = program_files(kit.installed()?);
    let server = kit.good()?.serve()?;
    let mut player = kit.ready(&server)?;
    let file = hold(&kit.folder.join(HELPER))?;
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
    copy.is_listed_as(&copy.product.version)?;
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
    copy.is_listed_as(&kit.version)?;
    println!("update: once it is free the waiting update goes in without another download");
    player.close()
}

/// Ends Rustle at many moments of an update, as a power cut does, and starts it again after each.
///
/// # Arguments
/// * `copy` - The installed copy.
///
/// # Errors
/// Returns an error when a start does not leave one whole version.
pub fn halfway(copy: &Installed<'_>) -> XResult<()> {
    let kit = &copy.kit;
    let older = program_files(kit.installed()?);
    let newer = kit.newer()?;
    let server = kit.good()?.serve()?;
    let mut player = kit.ready(&server)?;
    let journal = kit.folder.join(STAGING).join(JOURNAL);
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
        all_gone(&family)?;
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
                Some(&copy.product.version)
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
        copy.is_listed_as(expected)?;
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

/// Quits to update and starts the old version again before the new one is in, as a user in a hurry does.
///
/// # Arguments
/// * `copy` - The installed copy.
///
/// # Errors
/// Returns an error when the old version stays or changes what was installed.
pub fn late(copy: &Installed<'_>) -> XResult<()> {
    let kit = &copy.kit;
    let server = kit.good()?.serve()?;
    let mut player = kit.ready(&server)?;
    let journal = kit.folder.join(STAGING).join(JOURNAL);
    player.close_and_start_late(&journal, hold(&kit.folder.join(HELPER))?)?;
    player.prove("powershell", "late")?;
    player.settings("late-start", Text::CheckNow)?;
    same(
        "after a copy that started late",
        &kit.newer()?,
        &program_files(kit.installed()?),
    )?;
    copy.is_listed_as(&kit.version)?;
    if !player.log()?.contains(GAVE_WAY) {
        return Err("the copy that started late did not say why it ended".to_string());
    }
    println!("update: an old copy started while the update went in left its place to the new one");
    player.close()
}

/// Opens an installed copy whose folder, or whose files, this user may not change.
///
/// # Arguments
/// * `copy` - The installed copy.
///
/// # Errors
/// Returns an error when it offers to update itself or changes a file.
pub fn read_only(copy: &Installed<'_>) -> XResult<()> {
    let kit = &copy.kit;
    let folder = kit.folder.as_path();
    let programs = folder.join("*.exe");
    let cases: [(&str, &[(&Path, &str)]); 2] = [
        ("read-only", &[(folder, "(WD,AD)")]),
        (
            "files-read-only",
            &[(folder, "(DC)"), (&programs, "(DE,WA)")],
        ),
    ];
    for (name, denied) in cases {
        for (place, right) in denied {
            change_rights(place, ["/deny", &format!("{EVERYONE}:{right}")])?;
        }
        let outcome = says_what_to_do(kit, name);
        for (place, _) in denied {
            change_rights(place, ["/remove:d", EVERYONE])?;
        }
        outcome?;
    }
    Ok(())
}

/// Changes who may do what with a file or a folder.
///
/// # Arguments
/// * `place` - The place, or a pattern for several.
/// * `change` - The change, as `icacls` takes it.
///
/// # Errors
/// Returns an error when `icacls` fails.
fn change_rights(place: &Path, change: [&str; 2]) -> XResult<()> {
    run(Command::new(system_tool("icacls.exe"))
        .arg(place)
        .args(change)
        .stdout(Stdio::null()))
}

/// Opens a copy that cannot update itself, which says how to update instead.
///
/// # Arguments
/// * `kit` - What it needs.
/// * `name` - Why it cannot, which names the picture.
///
/// # Errors
/// Returns an error when it offers to update itself or changes a file.
pub fn says_what_to_do(kit: &Kit<'_>, name: &str) -> XResult<()> {
    let before = kit.installed()?;
    let server = kit.good()?.serve()?;
    let mut player = kit.play(&server)?;
    thread::sleep(QUIET);
    if player.shows(player.say(Text::UpdateNow))? {
        return Err(format!(
            "{name}: an update was offered where it cannot go in"
        ));
    }
    player.settings(name, Text::UpdateManualTitle)?;
    player.prove("powershell", name)?;
    player.close()?;
    same(name, &before, &kit.installed()?)?;
    println!("update: {name}: Rustle offers no update, says what to do and changes no file");
    Ok(())
}
