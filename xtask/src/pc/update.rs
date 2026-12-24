mod broken;
mod kit;
mod player;
mod server;

use std::fs;
use std::path::Path;
use std::time::Instant;

use rustle_core::i18n::Text;

use super::install::STANDARD_PARENTS;
use super::install::snapshot::{Scope, Snapshot};
use super::runner::only_on_a_runner;
use crate::util::{XResult, io_context};
use kit::{
    Installed, Kit, Listing, STAGING, UNINSTALLER, listing, print_listing, program_files, same,
};
use player::{POWERSHELL, Player};
use server::{Offer, PAUSE, Pace};

pub const USAGE: &str = "  update unzipped <files> <folder> <en|es>             updates a copy unpacked by hand, with sessions open
these update an installed Rustle, so they only run on a CI runner; <files> holds the archive of the newer version, `other.p7s` by another certificate, `older.zip` and `outside.zip`, signed:
  update whole <setup.exe> <files> <folder> <en|es>    updates with sessions open, then uninstalls
  update running <setup.exe> <files> <folder> <en|es>  replaces every file of a running copy and goes on using it
  update refused <setup.exe> <files> <folder> <en|es>  offers wrong and broken downloads
  update held <setup.exe> <files> <folder> <en|es>     updates while another program holds a file, then once it lets go
  update halfway <setup.exe> <files> <folder> <en|es>  stops Rustle at many moments of an update
  update read-only <setup.exe> <files> <folder> <en|es>  opens a copy whose folder cannot be written";

/// Runs one part of the updater's suite.
///
/// # Arguments
/// * `args` - The part and its arguments.
///
/// # Errors
/// Returns an error for an unknown part, when it fails, or when it needs the installer and this is no CI runner.
pub fn run(args: &[&str]) -> XResult<()> {
    if let ["unzipped", files, folder, language] = args {
        let kit = Kit::unzip(
            Path::new(files),
            &Path::new(folder).join("unzipped"),
            language,
        )?;
        let outcome = unzipped(&kit);
        let _ = fs::remove_dir_all(&kit.root);
        return outcome;
    }
    let [part, setup, files, folder, language] = args else {
        return Err(format!("usage:\n{USAGE}"));
    };
    let check = match *part {
        "whole" => whole,
        "running" => under_a_running_copy,
        "refused" => broken::refused,
        "held" => broken::held,
        "halfway" => broken::halfway,
        "read-only" => broken::read_only,
        _ => return Err(format!("usage:\n{USAGE}")),
    };
    only_on_a_runner()?;
    let copy = Installed::open(
        Path::new(setup),
        Path::new(files),
        &Path::new(folder).join(part),
        language,
    )?;
    let outcome = check(&copy);
    let _ = fs::remove_dir_all(&copy.kit.root);
    outcome
}

/// Updates with PowerShell and Command Prompt open and looks at every step.
///
/// # Arguments
/// * `kit` - What it needs.
///
/// # Returns
/// The new version, still open.
///
/// # Errors
/// Returns the first thing that is not as it should be.
fn update_with_sessions<'a>(kit: &'a Kit<'_>) -> XResult<Player<'a>> {
    let server = Offer {
        pace: Pace::Slow,
        ..kit.good()?
    }
    .serve()?;
    let mut player = kit.play(&server)?;
    player.prove("powershell", "before")?;
    player.wait_for(player.say(Text::UpdateNow))?;
    player.picture("1-available")?;
    player.open_session(player.say(Text::CommandPrompt))?;
    player.prove("cmd", "before")?;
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
    println!(
        "update: to {}: ready {} ms after the click, {} of them a wait of the feed; the new window {} ms after 'Restart to Update'",
        kit.version,
        ready.as_millis(),
        PAUSE.as_millis(),
        asked.elapsed().as_millis()
    );
    player.picture("6-updated")?;
    player.prove("powershell", "updated")?;
    let reopened = player.reopen(2)?;
    if reopened != ["cmd", "powershell"] {
        return Err(format!("the sessions that came back are {reopened:?}"));
    }
    player.picture("7-sessions-back")?;
    player.settings("8-settings-updated", Text::CheckNow)?;
    same(
        "after the update",
        &kit.newer()?,
        &program_files(kit.installed()?),
    )?;
    Ok(player)
}

/// Updates an installed copy, then uninstalls it.
///
/// # Arguments
/// * `copy` - The installed copy.
///
/// # Errors
/// Returns the first thing that is not as it should be.
fn whole(copy: &Installed<'_>) -> XResult<()> {
    let kit = &copy.kit;
    let uninstaller = || -> XResult<Listing> {
        let mut all = kit.installed()?;
        all.retain(|name, _| name.starts_with(UNINSTALLER));
        Ok(all)
    };
    let before = uninstaller()?;
    let mut player = update_with_sessions(kit)?;
    same("after the update", &before, &uninstaller()?)?;
    copy.is_listed_as(&kit.version)?;
    player.close()?;
    print_listing("installed after the update", &kit.installed()?);
    remove(copy)
}

/// Updates a copy that was unpacked by hand, which touches nothing outside its folder.
///
/// # Arguments
/// * `kit` - What it needs.
///
/// # Errors
/// Returns the first thing that is not as it should be.
fn unzipped(kit: &Kit<'_>) -> XResult<()> {
    let mut player = update_with_sessions(kit)?;
    player.close()?;
    let changed = kit.clean.changes(&Snapshot::take(Scope::RustlePlaces)?);
    if !changed.is_empty() {
        return Err(format!("it also changed {changed:?}"));
    }
    println!("update: a copy unpacked by hand updated itself and nothing outside its folder");
    Ok(())
}

/// Uninstalls an updated copy and checks that everything the installer had added is gone.
///
/// # Arguments
/// * `copy` - The installed copy.
///
/// # Errors
/// Returns an error naming what stays.
fn remove(copy: &Installed<'_>) -> XResult<()> {
    let kit = &copy.kit;
    match copy.product.uninstall()? {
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
/// * `copy` - The installed copy.
///
/// # Errors
/// Returns the first thing that did not work.
fn under_a_running_copy(copy: &Installed<'_>) -> XResult<()> {
    let kit = &copy.kit;
    let server = kit.good()?.serve()?;
    let mut player = kit.play(&server)?;
    player.prove("powershell", "before")?;
    player.open_session(player.say(Text::CommandPrompt))?;
    player.prove("cmd", "before")?;
    let newer = kit.unpacked()?;
    let folder = &kit.folder;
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
    player.open_session(POWERSHELL)?;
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
