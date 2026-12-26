mod broken;
mod kit;
mod player;
mod reset;
mod server;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rustle_core::i18n::Text;
use rustle_term::Block;

use super::blocks::sessions;
use super::install::STANDARD_PARENTS;
use super::install::snapshot::{Scope, Snapshot};
use super::runner::only_on_a_runner;
use crate::util::{XResult, io_context};
use kit::{
    DATA, Installed, Kit, Listing, STAGING, UNINSTALLER, listing, own_folder, print_listing,
    program_files, same,
};
use player::{POWERSHELL, Player, answer};
use server::{Offer, PAUSE, Pace};

pub const USAGE: &str = "  update unzipped <files> <folder> <en|es>             updates a copy unpacked by hand, with sessions open
  update no-second-names <new folder on a FAT or exFAT disk> <files> <folder> <en|es>  opens a copy where a swap would not be safe
these update an installed Rustle, so they only run on a CI runner; <files> holds the archive of the newer version, `other.p7s` by another certificate, `older.zip` and `outside.zip`, signed:
  update whole <setup.exe> <files> <folder> <en|es>    updates with sessions open, then uninstalls
  update running <setup.exe> <files> <folder> <en|es>  replaces every file of a running copy and goes on using it
  update refused <setup.exe> <files> <folder> <en|es>  offers wrong and broken downloads
  update held <setup.exe> <files> <folder> <en|es>     updates while another program holds a file, then once it lets go
  update late <setup.exe> <files> <folder> <en|es>     starts the old version again while the update goes in
  update halfway <setup.exe> <files> <folder> <en|es>  stops Rustle at many moments of an update
  update reset <setup.exe> <files> <folder> <en|es>    deletes everything, and uninstalls, with an update waiting, downloading or being looked for
  update read-only <setup.exe> <files> <folder> <en|es>  opens a copy whose folder, and then whose files, cannot be changed";

/// Runs one part of the updater's suite.
///
/// # Arguments
/// * `args` - The part and its arguments.
///
/// # Errors
/// Returns an error for an unknown part, when it fails, or when it needs the installer and this is no CI runner.
pub fn run(args: &[&str]) -> XResult<()> {
    match args {
        ["unzipped", files, folder, language] => {
            let place = own_folder().join("Rustle by hand");
            return by_hand(place, [files, folder, language], unzipped);
        }
        ["no-second-names", place, files, folder, language] => {
            return by_hand(PathBuf::from(place), [files, folder, language], |kit| {
                broken::says_what_to_do(kit, "no-second-names")
            });
        }
        _ => {}
    }
    let [part, setup, files, folder, language] = args else {
        return Err(format!("usage:\n{USAGE}"));
    };
    let check = match *part {
        "whole" => whole,
        "running" => under_a_running_copy,
        "refused" => broken::refused,
        "held" => broken::held,
        "late" => broken::late,
        "halfway" => broken::halfway,
        "reset" => reset::check,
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
    let outcome = check(&copy).inspect_err(|_| copy.kit.keep_traces());
    let _ = fs::remove_dir_all(&copy.kit.root);
    outcome
}

/// Unpacks the older version by hand, checks something with it and removes it.
///
/// # Arguments
/// * `place` - Where to unpack it.
/// * `args` - The archives, the folder for the pictures and the language.
/// * `check` - The check.
///
/// # Errors
/// Returns an error when it cannot be unpacked or the check fails.
fn by_hand(
    place: PathBuf,
    [files, folder, language]: [&str; 3],
    check: impl Fn(&Kit<'_>) -> XResult<()>,
) -> XResult<()> {
    let pictures = Path::new(folder).join("by-hand");
    let kit = Kit::unzip(place, Path::new(files), &pictures, language)?;
    let outcome = check(&kit).inspect_err(|_| kit.keep_traces());
    let _ = fs::remove_dir_all(&kit.folder);
    let _ = fs::remove_dir_all(&kit.root);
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
    player.has_history()?;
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

/// Checks that each session has its block from before the update, with all it answered, and went on after it.
///
/// # Arguments
/// * `kit` - What was used, closed.
///
/// # Errors
/// Returns an error naming the session that lost something.
fn blocks_came_back(kit: &Kit<'_>) -> XResult<()> {
    let data = kit.root.join(DATA);
    let stored = sessions(&data)?;
    for shell in ["powershell", "cmd"] {
        let place = |blocks: &[Block], step: &str| {
            let said = answer(&data, shell, step)?;
            blocks.iter().position(|block| {
                block.info.command.contains(&format!("{step}-{shell}.txt"))
                    && block.lines.iter().any(|line| line.text().trim() == said)
            })
        };
        let found = stored.iter().find_map(|session| {
            let blocks = &session.blocks;
            let after = ["reopened-1", "reopened-2"]
                .iter()
                .find_map(|step| place(blocks, step))?;
            Some((place(blocks, "before")?, after, blocks.len()))
        });
        match found {
            Some((before, after, count)) if before < after => println!(
                "update: the {shell} session came back with its blocks, {after} from before the update and {} later",
                count - after
            ),
            _ => return Err(format!("the {shell} session lost its blocks")),
        }
    }
    Ok(())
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
    blocks_came_back(kit)?;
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
    blocks_came_back(kit)?;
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
