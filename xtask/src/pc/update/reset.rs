use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use rustle_core::dirs::DATA_ROOT_VARIABLE;
use rustle_core::i18n::Text;
use rustle_windows::app_dirs;

use super::kit::{DATA, Installed, Kit, Listing, PROGRAM, STAGING, program_files, same};
use super::player::Player;
use super::remove;
use super::server::{Offer, Pace};
use crate::pc::desktop::wait_for;
use crate::pc::live::all_gone;
use crate::pc::processes::running;
use crate::util::{XResult, io_context};

const HELPER: &str = "rustle-helper.exe";
const LIMIT: Duration = Duration::from_secs(30);

/// Deletes everything from the app while an update waits, is downloading or is being looked for, then uninstalls while one waits.
///
/// # Arguments
/// * `copy` - The installed copy.
///
/// # Errors
/// Returns an error when an update goes in or something comes back.
pub fn check(copy: &Installed<'_>) -> XResult<()> {
    let kit = &copy.kit;
    let before = program_files(kit.installed()?);
    let server = kit.good()?.serve()?;
    let slow = Offer {
        pace: Pace::Slow,
        ..kit.good()?
    }
    .serve()?;
    let silent = Offer {
        pace: Pace::Silent,
        ..kit.good()?
    }
    .serve()?;
    let mut player = kit.ready(&server)?;
    player.prove("powershell", "waiting")?;
    leaves_nothing(kit, &mut player, "waiting", &before)?;
    let mut player = kit.play(&slow)?;
    player.press(Text::UpdateNow)?;
    leaves_nothing(kit, &mut player, "downloading", &before)?;
    let mut player = kit.play(&silent)?;
    wait_for("looking for an update", LIMIT, || {
        silent.was_asked().then_some(())
    })?;
    leaves_nothing(kit, &mut player, "being looked for", &before)?;
    let mut player = kit.ready(&server)?;
    let family = player.family()?;
    player.kill();
    all_gone(&family)?;
    let purge = Command::new(kit.folder.join(HELPER))
        .arg("--purge-all-data")
        .env(DATA_ROOT_VARIABLE, kit.root.join(DATA))
        .output()
        .map_err(io_context("start the helper"))?;
    let kept = kept(kit);
    if !purge.status.success() || !kept.is_empty() {
        return Err(format!("the helper of the uninstaller left {kept:?}"));
    }
    if !kit.folder.join(STAGING).exists() {
        return Err("no update waited for the uninstaller".to_string());
    }
    remove(copy)
}

/// Finds which of the folders Rustle keeps its data in are there.
///
/// # Arguments
/// * `kit` - What was used.
///
/// # Returns
/// The folders.
fn kept(kit: &Kit<'_>) -> Vec<PathBuf> {
    let dirs = app_dirs().moved_to(&kit.root.join(DATA));
    let places = dirs.written().into_iter();
    places
        .filter(|place| place.exists())
        .map(PathBuf::from)
        .collect()
}

/// Deletes everything from the app and checks that no update went in and nothing of Rustle is back.
///
/// # Arguments
/// * `kit` - What it needs.
/// * `player` - The running copy.
/// * `what` - What the update is doing.
/// * `before` - The program files that must stay.
///
/// # Errors
/// Returns an error naming what is back or has changed.
fn leaves_nothing(
    kit: &Kit<'_>,
    player: &mut Player<'_>,
    what: &str,
    before: &Listing,
) -> XResult<()> {
    player.delete_everything()?;
    let again = running()?
        .into_values()
        .any(|(_, name)| name.eq_ignore_ascii_case(PROGRAM));
    let (kept, waits) = (kept(kit), kit.folder.join(STAGING).exists());
    if again || waits || !kept.is_empty() {
        return Err(format!(
            "after deleting everything with an update {what}, Rustle runs again: {again}, the update still waits: {waits}, these folders are back: {kept:?}"
        ));
    }
    same(
        &format!("after deleting everything with an update {what}"),
        before,
        &program_files(kit.installed()?),
    )?;
    println!(
        "update: deleting everything with an update {what} installed nothing and left nothing"
    );
    Ok(())
}
