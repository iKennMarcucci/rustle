use std::fs;
use std::path::Path;
use std::process::{Child, Command};
use std::time::Duration;

use super::product::Product;
use crate::conpty::system_tool;
use crate::pc::desktop::{Control, Desktop, Shown, capture, click_in, point_at, wait_for};
use crate::pc::png;
use crate::pc::processes::family;
use crate::util::{XResult, io_context};

const PAGE: Duration = Duration::from_secs(30);
const YES: [&str; 2] = ["Yes", "Sí"];
const NO: [&str; 2] = ["No", "&No"];
const OK: [&str; 2] = ["OK", "Aceptar"];
const CANCEL: [&str; 2] = ["Cancel", "Cancelar"];
const NEXT: [&str; 2] = ["Next", "Siguiente"];
const INSTALL: [&str; 2] = ["Install", "Instalar"];
const FINISH: [&str; 2] = ["Finish", "Finalizar"];
const RUNNING: [&str; 2] = ["currently running", "ejecutándose"];
const OLDER: [&str; 2] = ["older version", "más antigua"];
const COMPONENTS: [&str; 2] = ["components", "componentes"];
const HISTORY: [&str; 2] = ["history", "historial"];
const REMOVED: [&str; 2] = ["successfully removed", "se desinstaló"];

struct Wizard<'a> {
    child: Child,
    desktop: &'a Desktop,
    folder: &'a Path,
    language: &'static str,
}

impl<'a> Wizard<'a> {
    /// Follows an installer or an uninstaller that has just been opened.
    ///
    /// # Arguments
    /// * `child` - The program.
    /// * `product` - What it installs or removes.
    /// * `desktop` - The connection to UI Automation.
    /// * `folder` - Where the pictures go.
    ///
    /// # Returns
    /// The wizard.
    fn follow(child: Child, product: &Product, desktop: &'a Desktop, folder: &'a Path) -> Self {
        Self {
            child,
            desktop,
            folder,
            language: if product.in_spanish() { "es" } else { "en" },
        }
    }

    /// Lists what every window of the program shows.
    ///
    /// # Returns
    /// Each window with its controls.
    fn shown(&self) -> Vec<(Shown, Vec<Control>)> {
        family(self.child.id())
            .unwrap_or_default()
            .into_iter()
            .flat_map(|process| Shown::all(process.id))
            .filter_map(|window| Some((window, self.desktop.controls(window).ok()?)))
            .collect()
    }

    /// Waits for the window that shows one of some texts.
    ///
    /// # Arguments
    /// * `texts` - Parts of the text, one per language.
    ///
    /// # Returns
    /// The window and its controls.
    ///
    /// # Errors
    /// Returns an error naming what is shown instead.
    fn page(&self, texts: &[&str]) -> XResult<(Shown, Vec<Control>)> {
        wait_for(&format!("showing \"{}\"", texts[0]), PAGE, || {
            self.shown().into_iter().find(|(_, controls)| {
                controls
                    .iter()
                    .any(|control| texts.iter().any(|text| control.name.contains(text)))
            })
        })
        .map_err(|error| {
            let names: Vec<String> = self
                .shown()
                .into_iter()
                .flat_map(|(_, controls)| controls)
                .map(|control| control.name)
                .filter(|name| !name.is_empty())
                .collect();
            format!("{error}; shown instead: {}", names.join(" | "))
        })
    }

    /// Keeps a picture of the window that shows one of some texts.
    ///
    /// # Arguments
    /// * `texts` - Parts of the text, one per language.
    /// * `name` - The picture's name.
    ///
    /// # Errors
    /// Returns an error when the window does not appear or the picture cannot be written.
    fn picture(&self, texts: &[&str], name: &str) -> XResult<()> {
        let (window, _) = self.page(texts)?;
        point_at(1, 1)?;
        let (width, pixels) = capture(window.area()?)?;
        let file = self.folder.join(format!("{name}-{}.png", self.language));
        fs::write(file, png::encode(width, &pixels)).map_err(io_context("write a picture"))
    }

    /// Clicks a control of the window that shows one of some texts.
    ///
    /// # Arguments
    /// * `texts` - Parts of the text, one per language.
    /// * `names` - The control's names, one per language.
    ///
    /// # Errors
    /// Returns an error when either does not appear.
    fn press(&self, texts: &[&str], names: &[&str]) -> XResult<()> {
        let (window, controls) = self.page(texts)?;
        let area = controls
            .iter()
            .find(|control| names.contains(&control.name.as_str()))
            .map(|control| control.area)
            .ok_or_else(|| format!("there is no \"{}\"", names[0]))?;
        point_at((area.left + area.right) / 2, (area.top + area.bottom) / 2)?;
        click_in(window)
    }

    /// Waits for the end of the program.
    ///
    /// # Returns
    /// Its exit code.
    ///
    /// # Errors
    /// Returns an error when it stays open.
    fn ended(mut self) -> XResult<i32> {
        let status = wait_for("ending the wizard", PAGE, || {
            self.child.try_wait().ok().flatten()
        })?;
        Ok(status.code().unwrap_or(-1))
    }
}

impl Drop for Wizard<'_> {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = Command::new(system_tool("taskkill.exe"))
                .args(["/F", "/T", "/PID", &self.child.id().to_string()])
                .output();
        }
    }
}

/// Installs with some choices ticked, page by page, and lets the last page open Rustle.
///
/// # Arguments
/// * `product` - What to install.
/// * `choices` - The names of the choices, in the installer's language.
/// * `desktop` - The connection to UI Automation.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns an error when a page does not appear or the installer fails.
pub fn install(
    product: &Product,
    choices: &[&str],
    desktop: &Desktop,
    folder: &Path,
) -> XResult<()> {
    let wizard = Wizard::follow(product.open_installer()?, product, desktop, folder);
    wizard.picture(&NEXT, "1-tasks")?;
    for choice in choices {
        wizard.press(&[choice], &[choice])?;
    }
    wizard.picture(&NEXT, "2-tasks-chosen")?;
    wizard.press(&NEXT, &NEXT)?;
    wizard.picture(&INSTALL, "3-ready")?;
    wizard.press(&INSTALL, &INSTALL)?;
    wizard.picture(&FINISH, "4-finished")?;
    wizard.press(&FINISH, &FINISH)?;
    succeeded(wizard.ended()?)
}

/// Opens the installer or the uninstaller while Rustle runs and cancels when it asks to close it.
///
/// # Arguments
/// * `product` - What is running.
/// * `child` - The installer or the uninstaller.
/// * `removing` - Whether it is the uninstaller, which asks whether to go on first.
/// * `desktop` - The connection to UI Automation.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns an error when it does not ask or goes on.
pub fn cancel_while_open(
    product: &Product,
    child: Child,
    removing: bool,
    desktop: &Desktop,
    folder: &Path,
) -> XResult<()> {
    let wizard = Wizard::follow(child, product, desktop, folder);
    if removing {
        wizard.press(&COMPONENTS, &YES)?;
        wizard.picture(&RUNNING, "5-app-open-uninstall")?;
    } else {
        wizard.picture(&RUNNING, "5-app-open")?;
    }
    wizard.press(&RUNNING, &CANCEL)?;
    refused(wizard.ended()?)
}

/// Opens an installer older than what is installed and answers that it must not go on.
///
/// # Arguments
/// * `product` - What is installed.
/// * `desktop` - The connection to UI Automation.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns an error when it does not ask or goes on.
pub fn decline_downgrade(product: &Product, desktop: &Desktop, folder: &Path) -> XResult<()> {
    let wizard = Wizard::follow(product.open_installer()?, product, desktop, folder);
    wizard.picture(&OLDER, "6-downgrade")?;
    wizard.press(&OLDER, &NO)?;
    refused(wizard.ended()?)
}

/// Uninstalls as "Installed apps" does and answers whether the data goes too.
///
/// # Arguments
/// * `product` - What to remove.
/// * `everything` - Whether to delete the history and the settings.
/// * `desktop` - The connection to UI Automation.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns an error when a question does not appear or something stays.
pub fn uninstall(
    product: &Product,
    everything: bool,
    desktop: &Desktop,
    folder: &Path,
) -> XResult<()> {
    let wizard = Wizard::follow(product.open_uninstaller()?, product, desktop, folder);
    wizard.picture(&COMPONENTS, "7-uninstall")?;
    wizard.press(&COMPONENTS, &YES)?;
    wizard.picture(&HISTORY, "8-delete-data")?;
    wizard.press(&HISTORY, if everything { &YES } else { &NO })?;
    wizard.picture(&REMOVED, "9-removed")?;
    wizard.press(&REMOVED, &OK)?;
    succeeded(wizard.ended()?)?;
    product.wait_until_removed()
}

/// Checks the exit code of a wizard that had to finish its work.
///
/// # Arguments
/// * `code` - The code.
///
/// # Errors
/// Returns an error for any code but 0.
fn succeeded(code: i32) -> XResult<()> {
    match code {
        0 => Ok(()),
        _ => Err(format!("the wizard ended with {code}")),
    }
}

/// Checks the exit code of a wizard that had to stop.
///
/// # Arguments
/// * `code` - The code.
///
/// # Errors
/// Returns an error for 0.
fn refused(code: i32) -> XResult<()> {
    match code {
        0 => Err("the wizard went on".to_string()),
        _ => Ok(()),
    }
}
