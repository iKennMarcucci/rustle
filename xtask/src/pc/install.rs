pub mod account;
mod product;
mod script;
mod snapshot;
mod user_path;
mod wizard;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::{Child, Command};
use std::thread;
use std::time::Duration;

use rustle_core::dirs::CONFIG_DIR;
use rustle_core::i18n::Text;
use rustle_core::ports::SecretStore;
use rustle_core::secret::{KEYCHAIN_VARIABLE, Secret, SecretId};
use rustle_windows::{Folder, SecretVault, TEST_COPY_NAME, known_folder};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_OEM_COMMA};

use super::desktop::{Desktop, Shown, capture, wait_for};
use super::hands::ask_to_close;
use super::keyboard::stroke;
use super::live::{App, Session, all_gone, folders, label, variables};
use super::open_folder::{self, Verb};
use super::png;
use super::processes::{Process, family, left};
use super::runner::only_on_a_runner;
use crate::conpty::system_tool;
use crate::util::{XResult, io_context, output};
use product::Product;
use snapshot::{Scope, Snapshot, registry};
use user_path::Kind;

pub const USAGE: &str = "  install cycle <setup.exe> <folder> <en|es>   installs, opens, updates and removes it silently and compares this PC before and after
these parts of `install` only run on a CI runner, like every use of the real installer:
  install everything <setup.exe> <folder> <en|es>  removes it with its data, saved passwords included
  install move-desktop                             keeps this user's desktop in another folder from now on, as OneDrive does
  install path <setup.exe> <folder>                adds itself to many kinds of PATH and leaves them as they were
  install versions <setup.exe> <folder>            refuses to replace a newer version
  install pages <setup.exe> <folder> <en|es>       walks through every page and question with pictures
  install beside <setup.exe> <test setup.exe> <folder>  keeps Rustle and \"Rustle Test\" apart
  install open-folder <setup.exe> <folder> <en|es> <shells|quick|odd>  opens folders with the lines it wrote for Explorer
  install reset <test setup.exe> <folder>          deletes everything of \"Rustle Test\" from its Settings
  install script <setup.exe> <install.ps1> <certificate.der> <folder> <powershell|pwsh>  runs the install command
  ordinary-user <folder> <suite...>                runs a suite as a user without administrator rights";
const START: Duration = Duration::from_secs(30);
const SETTLE: Duration = Duration::from_secs(3);
const GONE: Duration = Duration::from_secs(12);
const AREA: [i32; 4] = [40, 40, 900, 560];
const EVERY_TASK: &str = "desktopicon,path,openin";
const TEST_TASKS: &str = "desktopicon";
const PROGRAM_FILES: [&str; 11] = [
    r"conpty\*\OpenConsole.exe",
    r"conpty\*\conpty.dll",
    r"licenses\ConPTY-MIT.txt",
    r"licenses\JetBrainsMono-OFL.txt",
    r"licenses\LICENSE-APACHE.txt",
    r"licenses\LICENSE-MIT.txt",
    r"licenses\NOTICE.txt",
    "rustle-helper.exe",
    "rustle.exe",
    "unins000.dat",
    "unins000.exe",
];
const SIGNED_UNINSTALLER_TEXTS: &str = "unins000.msg";
const STANDARD_PARENTS: [&str; 2] = [
    r"registry HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Uninstall\",
    r"folder ~\.config",
];
const MOVED_DESKTOP: &str = r"OneDrive - Compañía\Escritorio";
const FOLDERS_KEY: &str =
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders";
const VERB_PLACE: &str = r"registry HKEY_CURRENT_USER\Software\Classes\Directory\";
const VERBS: [&str; 2] = [
    r"HKCU\Software\Classes\Directory\shell",
    r"HKCU\Software\Classes\Directory\Background\shell",
];
const PATH_PLACE: &str = r"registry HKEY_CURRENT_USER\Environment\Path";

struct Tree(u32);

struct Open {
    child: Child,
    window: Shown,
}

/// Runs one part of the installer's suite.
///
/// # Arguments
/// * `args` - The part and its arguments.
///
/// # Errors
/// Returns an error for an unknown part or when it fails.
pub fn run(args: &[&str]) -> XResult<()> {
    match args {
        ["cycle", setup, folder, language] => cycle(Path::new(setup), Path::new(folder), language),
        ["everything", setup, folder, language] => {
            everything(Path::new(setup), Path::new(folder), language)
        }
        ["move-desktop"] => move_desktop(),
        ["path", setup, folder] => paths(Path::new(setup), Path::new(folder)),
        ["versions", setup, folder] => versions(Path::new(setup), Path::new(folder)),
        ["pages", setup, folder, language] => pages(Path::new(setup), Path::new(folder), language),
        ["beside", setup, test, folder] => {
            beside(Path::new(setup), Path::new(test), Path::new(folder))
        }
        ["open-folder", setup, folder, language, part] => {
            open_folders(Path::new(setup), Path::new(folder), language, part)
        }
        ["reset", setup, folder] => reset(Path::new(setup), Path::new(folder)),
        ["script", setup, file, certificate, folder, shell] => script::check(
            Path::new(setup),
            Path::new(file),
            Path::new(certificate),
            Path::new(folder),
            shell,
        ),
        _ => Err(format!("usage:\n{USAGE}")),
    }
}

impl Open {
    /// Starts an installed program and waits for its window and its shell.
    ///
    /// # Arguments
    /// * `product` - The product.
    ///
    /// # Returns
    /// The running program.
    ///
    /// # Errors
    /// Returns an error when no window opens or no shell starts.
    fn start(product: &Product) -> XResult<Self> {
        let child = Command::new(product.program())
            .spawn()
            .map_err(io_context("start the installed program"))?;
        let id = child.id();
        let window = wait_for("opening the window", START, || Shown::find(id, "Rustle"))?;
        window.place(AREA)?;
        wait_for("starting the shell", START, || {
            (family(id).ok()?.len() > 1).then_some(())
        })?;
        thread::sleep(SETTLE);
        Ok(Self { child, window })
    }

    /// Keeps a picture of the window.
    ///
    /// # Arguments
    /// * `folder` - Where it goes.
    /// * `name` - Its name.
    ///
    /// # Errors
    /// Returns an error when it cannot be taken or written.
    fn picture(&self, folder: &Path, name: &str) -> XResult<()> {
        let (width, pixels) = capture(self.window.area()?)?;
        fs::write(
            folder.join(format!("{name}.png")),
            png::encode(width, &pixels),
        )
        .map_err(io_context("write a picture"))
    }

    /// Checks that the program still runs with its window.
    ///
    /// # Errors
    /// Returns an error when it was closed.
    fn still_open(&mut self) -> XResult<()> {
        let running = matches!(self.child.try_wait(), Ok(None));
        if running && self.window.is_open() {
            Ok(())
        } else {
            Err("the open program was closed".to_string())
        }
    }

    /// Closes the window and waits until nothing the program started is left.
    ///
    /// # Errors
    /// Returns an error when something stays.
    fn close(mut self) -> XResult<()> {
        let started = family(self.child.id())?;
        ask_to_close(self.window);
        wait_for("ending the program", GONE, || {
            self.child.try_wait().ok().flatten()
        })?;
        all_gone(&started)
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let id = self.0.to_string();
        let _ = Command::new(system_tool("taskkill.exe"))
            .args(["/F", "/T", "/PID", &id])
            .output();
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Lists a program and what it started, once nothing of that comes or goes for a moment.
///
/// # Arguments
/// * `id` - The program's process.
///
/// # Returns
/// The processes.
///
/// # Errors
/// Returns an error when they go on changing.
fn settled(id: u32) -> XResult<Vec<Process>> {
    let mut found = family(id)?;
    wait_for("settling what the program started", START, || {
        thread::sleep(SETTLE);
        let later = family(id).ok()?;
        let kept = left(&found).ok()?.len();
        let same = kept == found.len() && kept == later.len();
        found = later;
        same.then_some(())
    })?;
    Ok(found)
}

/// Opens an installer for a suite, only when its program is not installed yet.
///
/// # Arguments
/// * `setup` - The installer.
/// * `folder` - Where logs and pictures go.
/// * `language` - `en` or `es`.
///
/// # Returns
/// The product.
///
/// # Errors
/// Returns an error for the real program outside a CI runner, or when it is installed.
fn product(setup: &Path, folder: &Path, language: &str) -> XResult<Product> {
    let product = Product::open(setup, folder, language)?;
    if !product.is_test_copy() {
        only_on_a_runner()?;
    }
    if !product.details()?.is_empty() || product.folder().exists() {
        return Err(format!("{} is already installed", product.name));
    }
    Ok(product)
}

/// Checks the exit code of a step that had to work.
///
/// # Arguments
/// * `step` - What was done.
/// * `code` - The code.
///
/// # Errors
/// Returns an error for any code but 0.
fn worked(step: &str, code: i32) -> XResult<()> {
    match code {
        0 => Ok(()),
        _ => Err(format!("{step} ended with {code}")),
    }
}

/// Checks the exit code of a step that had to be refused.
///
/// # Arguments
/// * `step` - What was tried.
/// * `code` - The code.
///
/// # Errors
/// Returns an error for 0.
fn was_refused(step: &str, code: i32) -> XResult<()> {
    match code {
        0 => Err(format!("{step} was not refused")),
        _ => Ok(()),
    }
}

/// Installs, opens, updates and removes a program without questions, comparing what the user has before and after each step.
///
/// # Arguments
/// * `setup` - The installer.
/// * `folder` - Where logs and pictures go.
/// * `language` - `en` or `es`.
///
/// # Errors
/// Returns the first thing that is not as it should be.
fn cycle(setup: &Path, folder: &Path, language: &str) -> XResult<()> {
    let product = product(setup, folder, language)?;
    let (scope, _desktop) = (scope(), Desktop::connect()?);
    let had_data = product.data().iter().any(|place| place.exists());
    let before = Snapshot::take(scope)?;
    let tasks = tasks_of(&product);
    worked(
        "the installation",
        product.install(&[&format!("/TASKS={tasks}")])?,
    )?;
    let installed = Snapshot::take(scope)?;
    check_installed(&product, &before, &installed, &[])?;
    println!(
        "install: {} {} in {} added {} things of the user's and nothing else",
        product.name,
        product.version,
        product.folder().display(),
        before.changes(&installed).len()
    );
    let mut open = Open::start(&product)?;
    open.picture(folder, &format!("installed-{language}"))?;
    was_refused("an update while it is open", product.install(&[])?)?;
    was_refused("a removal while it is open", product.uninstall()?)?;
    open.still_open()?;
    open.close()?;
    let used = Snapshot::take(scope)?;
    let touched = outside(&product, &installed.changes(&used), &data_places(&product));
    if !touched.is_empty() {
        return Err(format!(
            "after its refusals and one run this changed: {touched:?}"
        ));
    }
    println!("install: with the program open an update and a removal stop and it stays open");
    worked("the update", product.install(&[])?)?;
    let updated = Snapshot::take(scope)?;
    let touched = outside(&product, &used.changes(&updated), &own_places(&product));
    let chosen = product.details()?.remove("Inno Setup: Selected Tasks");
    if !touched.is_empty() || chosen.as_deref() != Some(tasks) {
        return Err(format!(
            "the update changed {touched:?} and kept the choices {chosen:?}"
        ));
    }
    if let Some(gone) = product.icons().iter().find(|icon| !icon.exists()) {
        return Err(format!("the update removed {}", gone.display()));
    }
    check_files(&product)?;
    check_shortcut(&product)?;
    println!("install: an update over itself keeps the choices ({tasks}), the PATH and the data");
    worked("the removal", product.uninstall()?)?;
    let removed = Snapshot::take(scope)?;
    let kept = used.changes(&removed);
    if data_places(&product)
        .iter()
        .any(|data| kept.iter().any(|place| place.starts_with(data)))
    {
        return Err(format!("the removal touched the data: {kept:?}"));
    }
    let extra = outside(&product, &before.changes(&removed), &data_places(&product));
    if !extra.is_empty() {
        return Err(format!("the removal left {extra:?}"));
    }
    if !had_data && !product.data()[0].exists() {
        return Err("the removal deleted the data".to_string());
    }
    println!("install: the removal left only the data of the program");
    Ok(())
}

/// Moves this user's desktop to another folder, as OneDrive and company policies do.
///
/// # Errors
/// Returns an error outside a CI runner, or when Windows does not take the new place.
fn move_desktop() -> XResult<()> {
    only_on_a_runner()?;
    let place = known_folder(Folder::Profile)
        .ok_or("the user's folder is unknown")?
        .join(MOVED_DESKTOP);
    fs::create_dir_all(&place).map_err(io_context("create the new desktop"))?;
    let value = format!(r"%USERPROFILE%\{MOVED_DESKTOP}");
    let kind = ["/v", "Desktop", "/t", "REG_EXPAND_SZ", "/d", &value, "/f"];
    output(
        Command::new(system_tool("reg.exe"))
            .args(["add", FOLDERS_KEY])
            .args(kind),
    )?;
    match known_folder(Folder::Desktop) {
        Some(desktop) if desktop == place => {
            println!(
                "install: the desktop of this user is now {}",
                desktop.display()
            );
            Ok(())
        }
        desktop => Err(format!("the desktop is still {desktop:?}")),
    }
}

/// Tells how much of the user a suite compares.
///
/// # Returns
/// Everything on a CI runner, else only Rustle's places.
fn scope() -> Scope {
    if only_on_a_runner().is_ok() {
        Scope::WholeUser
    } else {
        Scope::RustlePlaces
    }
}

/// Names every choice an installer offers.
///
/// # Arguments
/// * `product` - The product.
///
/// # Returns
/// The names, as the installer takes them.
fn tasks_of(product: &Product) -> &'static str {
    if product.is_test_copy() {
        TEST_TASKS
    } else {
        EVERY_TASK
    }
}

/// Lists where a program's own data shows in a list of changes.
///
/// # Arguments
/// * `product` - The product.
///
/// # Returns
/// The starts of the names.
fn data_places(product: &Product) -> Vec<String> {
    let mut places = vec![format!(r"~\AppData\Local\{}", product.name)];
    if !product.is_test_copy() {
        places.push(r"~\.config\rustle".to_string());
    }
    places
        .iter()
        .flat_map(|place| [format!("folder {place}"), format!(r"file {place}\")])
        .collect()
}

/// Picks the changes that are neither in some places nor an empty folder or key that belongs to Windows.
///
/// # Arguments
/// * `product` - The product.
/// * `changes` - The changes.
/// * `places` - The starts of the names that are expected.
///
/// # Returns
/// The others.
fn outside(product: &Product, changes: &BTreeSet<String>, places: &[String]) -> Vec<String> {
    changes
        .iter()
        .filter(|change| !places.iter().any(|place| change.starts_with(place)))
        .filter(|change| product.is_test_copy() || !STANDARD_PARENTS.contains(&change.as_str()))
        .cloned()
        .collect()
}

/// Lists what every installation and update writes, whatever the user chose about the PATH and the menu of folders.
///
/// # Arguments
/// * `product` - The product.
///
/// # Returns
/// The starts of the names, the folder that is not always new first.
fn own_places(product: &Product) -> Vec<String> {
    let name = product.name;
    let key = product
        .entry()
        .replacen("HKCU", "registry HKEY_CURRENT_USER", 1);
    let home = known_folder(Folder::Profile).unwrap_or_default();
    let [desktop, menu] = product
        .icons()
        .map(|icon| format!("file {}", snapshot::shown(&icon, &home)));
    vec![
        r"folder ~\AppData\Local\Programs".to_string(),
        format!(r"file ~\AppData\Local\Programs\{name}\"),
        menu,
        desktop,
        format!(r"{key}\"),
    ]
}

/// Checks that an installation added what it should and nothing else.
///
/// # Arguments
/// * `product` - The product.
/// * `before` - The list from before.
/// * `after` - The list from after.
/// * `others` - The starts of the names another open program may change meanwhile.
///
/// # Errors
/// Returns an error naming what is missing or too much.
fn check_installed(
    product: &Product,
    before: &Snapshot,
    after: &Snapshot,
    others: &[String],
) -> XResult<()> {
    let mut places = own_places(product);
    if !product.is_test_copy() {
        places.push(PATH_PLACE.to_string());
        places.push(VERB_PLACE.to_string());
    }
    let changes = before.changes(after);
    let extra = outside(product, &changes, &[places.as_slice(), others].concat());
    if !extra.is_empty() {
        return Err(format!("the installation also changed {extra:?}"));
    }
    if let Some(missing) = places
        .iter()
        .skip(1)
        .find(|place| !changes.iter().any(|change| change.starts_with(*place)))
    {
        return Err(format!("the installation did not add {missing}"));
    }
    check_files(product)?;
    check_shortcut(product)?;
    let name = product.name;
    let details = product.details()?;
    if details.get("DisplayVersion") != Some(&product.version)
        || details.get("DisplayName").map(String::as_str) != Some(name)
    {
        return Err(format!("the entry of the installed app says {details:?}"));
    }
    if product.is_test_copy() {
        return Ok(());
    }
    let caption = if product.in_spanish() {
        "\"Abrir en Rustle\""
    } else {
        "\"Open in Rustle\""
    };
    for verb in ["shell", r"Background\shell"] {
        let place = format!(r"{VERB_PLACE}{verb}\Rustle\@");
        if after.get(&place) != Some(caption) {
            return Err(format!("{place} is {:?}", after.get(&place)));
        }
    }
    let folder = product.folder().display().to_string();
    match user_path::read()? {
        Some((_, path)) if path.split(';').any(|entry| entry == folder) => Ok(()),
        path => Err(format!("the PATH has no {folder}: {path:?}")),
    }
}

/// Checks that the program folder holds the program's files and no other.
///
/// # Arguments
/// * `product` - The product.
///
/// # Errors
/// Returns an error with the files found.
fn check_files(product: &Product) -> XResult<()> {
    let root = product.folder();
    let mut found = Vec::new();
    let mut folders = vec![root.clone()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder)
            .map_err(io_context("read the program folder"))?
            .flatten()
        {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if let Ok(inside) = path.strip_prefix(&root) {
                found.push(inside.display().to_string());
            }
        }
    }
    let host = found
        .iter()
        .find_map(|file| file.strip_prefix(r"conpty\")?.strip_suffix(r"\conpty.dll"))
        .unwrap_or_default();
    let texts = SIGNED_UNINSTALLER_TEXTS.to_string();
    let expected: BTreeSet<String> = PROGRAM_FILES
        .iter()
        .map(|file| file.replace('*', host))
        .chain(found.contains(&texts).then_some(texts))
        .collect();
    if found.iter().cloned().collect::<BTreeSet<_>>() == expected {
        Ok(())
    } else {
        Err(format!("the program folder holds {found:?}"))
    }
}

/// Checks that the Start menu entry starts the installed program.
///
/// # Arguments
/// * `product` - The product.
///
/// # Errors
/// Returns an error when it starts something else.
fn check_shortcut(product: &Product) -> XResult<()> {
    let question = format!(
        "[Console]::OutputEncoding = [Text.Encoding]::UTF8; (New-Object -ComObject WScript.Shell).CreateShortcut([Environment]::GetFolderPath('Programs') + '\\{}.lnk').TargetPath",
        product.name
    );
    let target =
        output(Command::new("powershell.exe").args(["-NoProfile", "-Command", &question]))?;
    let program = product.program().display().to_string();
    if target.trim().eq_ignore_ascii_case(&program) {
        Ok(())
    } else {
        Err(format!("the Start menu entry starts {}", target.trim()))
    }
}

/// Installs, uses and removes a program with the answer that its data goes too.
///
/// # Arguments
/// * `setup` - The installer.
/// * `folder` - Where logs and pictures go.
/// * `language` - `en` or `es`.
///
/// # Errors
/// Returns an error when something of the program stays or something else goes.
fn everything(setup: &Path, folder: &Path, language: &str) -> XResult<()> {
    only_on_a_runner()?;
    let product = product(setup, folder, language)?;
    let desktop = Desktop::connect()?;
    if let Some(data) = product.data().iter().find(|place| place.exists()) {
        return Err(format!("{} exists already", data.display()));
    }
    let before = Snapshot::take(Scope::WholeUser)?;
    let tasks = format!("/TASKS={}", tasks_of(&product));
    worked("the installation", product.install(&[&tasks])?)?;
    Open::start(&product)?.close()?;
    let secret = Saved::create(&product)?;
    if !product.data()[0].exists() {
        return Err("the program kept no data, so this proves nothing".to_string());
    }
    wizard::uninstall(&product, true, &desktop, folder)?;
    let after = Snapshot::take(Scope::WholeUser)?;
    let left = outside(&product, &before.changes(&after), &[]);
    if !left.is_empty() || secret.exists()? {
        return Err(format!("the removal of everything left {left:?}"));
    }
    println!("install: {} went with its data and passwords", product.name);
    Ok(())
}

/// Opens folders with the command lines that the installer wrote for Explorer.
///
/// # Arguments
/// * `setup` - The installer.
/// * `folder` - Where logs and pictures go.
/// * `language` - `en` or `es`.
/// * `part` - The part of the suite `open-folder`.
///
/// # Errors
/// Returns the first thing that did not work.
fn open_folders(setup: &Path, folder: &Path, language: &str, part: &str) -> XResult<()> {
    only_on_a_runner()?;
    let product = product(setup, folder, language)?;
    worked("the installation", product.install(&["/TASKS=openin"])?)?;
    let lines = VERBS
        .iter()
        .map(|verb| {
            let written = registry(&format!(r"{verb}\Rustle\command"))?;
            let line = written
                .iter()
                .find_map(|(place, data)| place.ends_with(r"\@").then(|| unquoted(data)));
            line.ok_or_else(|| format!("{verb} has no command"))
        })
        .collect::<XResult<Vec<String>>>()?;
    println!("install: Explorer runs {} for a folder", lines[0]);
    if lines[0] != lines[1] {
        return Err(format!("and {} for its background", lines[1]));
    }
    let verb = Verb::read(&lines[0])?.named("Rustle");
    open_folder::check(&verb, folder, language, part)?;
    worked("the removal", product.uninstall()?)
}

/// Reads a text of a registry export.
///
/// # Arguments
/// * `data` - The text between quotes.
///
/// # Returns
/// The text as it is in the registry.
fn unquoted(data: &str) -> String {
    let data = data
        .strip_prefix('"')
        .and_then(|data| data.strip_suffix('"'))
        .unwrap_or(data);
    let mut text = String::new();
    let mut letters = data.chars();
    while let Some(letter) = letters.next() {
        text.extend(if letter == '\\' {
            letters.next()
        } else {
            Some(letter)
        });
    }
    text
}

/// Deletes everything of the test copy from its own Settings and checks that its password went and that of Rustle did not.
///
/// # Arguments
/// * `setup` - The installer of the test copy.
/// * `folder` - Where logs and pictures go.
///
/// # Errors
/// Returns an error when something of it stays.
fn reset(setup: &Path, folder: &Path) -> XResult<()> {
    only_on_a_runner()?;
    let product = product(setup, folder, "en")?;
    if !product.is_test_copy() {
        return Err("this part deletes everything of the test copy only".to_string());
    }
    let desktop = Desktop::connect()?;
    worked("the installation", product.install(&[])?)?;
    let own = Saved::create(&product)?;
    let other = Saved::beside(&format!("RustleTest-reset-{}/", std::process::id()))?;
    let root = folders("cmd")?;
    let child = Command::new(product.program())
        .envs(variables(&root))
        .env_remove(KEYCHAIN_VARIABLE)
        .spawn()
        .map_err(io_context("start the test copy"))?;
    let mut session = Session::of(App::of(child, root), &desktop, folder)?;
    let main = session.window;
    stroke(&[VK_CONTROL, VK_OEM_COMMA])?;
    session.window = session
        .app
        .window_titled(label(Text::SettingsWindowTitle))?;
    session.window.place(AREA)?;
    session.press(label(Text::SectionData))?;
    session.picture("reset-settings")?;
    session.press(label(Text::ResetButton))?;
    session.window = main;
    session.named(label(Text::ResetConfirm))?;
    session.picture("reset-question")?;
    session.press(label(Text::ResetConfirm))?;
    session.app.ended()?;
    if own.exists()? || !other.exists()? {
        return Err("the reset left the password of the test copy or took another one".to_string());
    }
    if session.app.root().join(CONFIG_DIR).exists() {
        return Err("the reset left the settings of the test copy".to_string());
    }
    println!("install: the reset of Rustle Test took its password and settings and no other");
    worked("the removal", product.uninstall()?)
}

struct Saved {
    vault: SecretVault,
    id: SecretId,
}

impl Saved {
    /// Saves a password as a program would.
    ///
    /// # Arguments
    /// * `product` - The program.
    ///
    /// # Returns
    /// The saved password, removed when dropped.
    ///
    /// # Errors
    /// Returns an error when Credential Manager refuses.
    fn create(product: &Product) -> XResult<Self> {
        if product.is_test_copy() {
            Self::beside(&format!("{TEST_COPY_NAME}/"))
        } else {
            Self::in_vault(SecretVault::from_env())
        }
    }

    /// Saves a password under a prefix of its own.
    ///
    /// # Arguments
    /// * `prefix` - What its name starts with.
    ///
    /// # Returns
    /// The saved password, removed when dropped.
    ///
    /// # Errors
    /// Returns an error when Credential Manager refuses.
    fn beside(prefix: &str) -> XResult<Self> {
        Self::in_vault(SecretVault::throwaway(prefix))
    }

    /// Saves a password.
    ///
    /// # Arguments
    /// * `vault` - Where.
    ///
    /// # Returns
    /// The saved password, removed when dropped.
    ///
    /// # Errors
    /// Returns an error when Credential Manager refuses.
    fn in_vault(vault: SecretVault) -> XResult<Self> {
        let id = SecretId::host("installer-suite");
        let secret = Secret::from_text("not a password").map_err(|error| format!("{error:?}"))?;
        vault
            .set(&id, &secret, "Installer suite")
            .map_err(|error| format!("could not save a password: {error:?}"))?;
        Ok(Self { vault, id })
    }

    /// Tells whether the password is still saved.
    ///
    /// # Returns
    /// True while it is.
    ///
    /// # Errors
    /// Returns an error when Credential Manager refuses.
    fn exists(&self) -> XResult<bool> {
        self.vault
            .exists(&self.id)
            .map_err(|error| format!("could not look for a password: {error:?}"))
    }
}

impl Drop for Saved {
    fn drop(&mut self) {
        let _ = self.vault.delete(&self.id);
    }
}

/// Installs and removes the program with many kinds of PATH and checks that each comes back as it was.
///
/// # Arguments
/// * `setup` - The installer.
/// * `folder` - Where logs go.
///
/// # Errors
/// Returns an error naming the PATH that changed.
fn paths(setup: &Path, folder: &Path) -> XResult<()> {
    only_on_a_runner()?;
    let product = product(setup, folder, "en")?;
    let own = product.folder().display().to_string();
    let long: String = (0..400)
        .map(|number| format!(r"C:\a folder with a long name, number {number}\bin;"))
        .collect();
    let original = user_path::read()?;
    let plain = |text: &str| Some((Kind::Plain, text.to_string()));
    let expanded = |text: &str| Some((Kind::Expanded, text.to_string()));
    let kinds = [
        None,
        plain(""),
        expanded(""),
        plain(r"C:\one"),
        expanded(r"%USERPROFILE%\bin;C:\ñandú\ü;C:\Two"),
        expanded(r"%USERPROFILE%\bin;"),
        plain(r";;C:\one;;"),
        expanded(";"),
        expanded(&long),
        plain(long.trim_end_matches(';')),
        plain(&format!(r"C:\one;{own};C:\two")),
        expanded(&format!(r"C:\one;{}\", own.to_uppercase())),
    ];
    for path in &kinds {
        user_path::write(path)?;
        worked("the installation", product.install(&["/TASKS=path"])?)?;
        let with = user_path::read()?;
        let there = with.as_ref().is_some_and(|(_, text)| {
            text.split(';')
                .any(|entry| entry.trim_end_matches('\\').eq_ignore_ascii_case(&own))
        });
        let kept = match (path, &with) {
            (Some((kind, text)), Some((now, longer))) => kind == now && longer.starts_with(text),
            (None, Some((now, text))) => *now == Kind::Expanded && *text == own,
            _ => false,
        };
        if !there || !kept {
            return Err(format!("from {path:?} the PATH became {with:?}"));
        }
        worked("the removal", product.uninstall()?)?;
        let after = user_path::read()?;
        if after != *path {
            return Err(format!("the PATH was {path:?} and came back as {after:?}"));
        }
    }
    user_path::write(&plain(r"C:\one"))?;
    worked("the installation", product.install(&["/TASKS=path"])?)?;
    user_path::write(&plain(&format!(r"C:\zero;C:\one;{own};C:\later;")))?;
    worked("the update", product.install(&[])?)?;
    worked("the removal", product.uninstall()?)?;
    if user_path::read()? != plain(r"C:\zero;C:\one;C:\later;") {
        return Err("entries added later were touched".to_string());
    }
    user_path::write(&plain(r"C:\one"))?;
    worked(
        "the installation",
        product.install(&["/TASKS=path,openin"])?,
    )?;
    worked("the second", product.install(&["/TASKS="])?)?;
    if user_path::read()? != plain(r"C:\one") {
        return Err("the entry stayed after the choice was taken back".to_string());
    }
    let verbs = snapshot::registry(r"HKCU\Software\Classes\Directory")?;
    if !verbs.is_empty() {
        return Err(format!("the menu entry stayed: {verbs:?}"));
    }
    worked("the removal", product.uninstall()?)?;
    user_path::write(&original)?;
    println!(
        "install: {} kinds of PATH came back exactly, with their type, order and trailing separators",
        kinds.len()
    );
    Ok(())
}

/// Checks which installed versions the installer goes over without a question and which it refuses.
///
/// # Arguments
/// * `setup` - The installer.
/// * `folder` - Where logs go.
///
/// # Errors
/// Returns an error naming the version treated wrongly.
fn versions(setup: &Path, folder: &Path) -> XResult<()> {
    only_on_a_runner()?;
    let product = product(setup, folder, "en")?;
    worked("the installation", product.install(&[])?)?;
    let (numbers, label) = product
        .version
        .split_once('-')
        .ok_or("this part needs an installer of a pre-release")?;
    let (kind, last) = label
        .split_once('.')
        .ok_or("the pre-release has no number")?;
    let number: u64 = last.parse().map_err(|_| "the pre-release has no number")?;
    let older = [
        product.version.clone(),
        format!("{numbers}-{kind}.{}", number - 1),
        format!("{numbers}-{kind}"),
        format!("{numbers}-0.9"),
        "0.0.1".to_string(),
    ];
    let newer = [
        numbers.to_string(),
        format!("{numbers}-{kind}.{}", number + 1),
        format!("{numbers}-{kind}.{number}.1"),
        format!("{numbers}-zeta.1"),
        "0.100.0".to_string(),
        "10.0.0-alpha.1".to_string(),
    ];
    for version in &older {
        product.pretend(version)?;
        worked(&format!("going over {version}"), product.install(&[])?)?;
        if product.details()?.get("DisplayVersion") != Some(&product.version) {
            return Err(format!("the entry still says {version}"));
        }
    }
    for version in &newer {
        product.pretend(version)?;
        was_refused(&format!("going over {version}"), product.install(&[])?)?;
        if product.details()?.get("DisplayVersion") != Some(version) {
            return Err(format!("the refusal over {version} changed the entry"));
        }
    }
    worked("the removal", product.uninstall()?)?;
    println!(
        "install: {} goes over {older:?} and refuses {newer:?}",
        product.version
    );
    Ok(())
}

/// Walks through the installer and the uninstaller as a person does, with a picture of every page.
///
/// # Arguments
/// * `setup` - The installer.
/// * `folder` - Where logs and pictures go.
/// * `language` - `en` or `es`.
///
/// # Errors
/// Returns an error when a page or a question does not appear or does not do what it says.
fn pages(setup: &Path, folder: &Path, language: &str) -> XResult<()> {
    only_on_a_runner()?;
    let product = product(setup, folder, language)?;
    let desktop = Desktop::connect()?;
    let choices: &[&str] = match (product.is_test_copy(), product.in_spanish()) {
        (true, _) => &[],
        (false, false) => &[
            "Add Rustle to the PATH, to start it from any terminal",
            "Add \"Open in Rustle\" to the menu of folders, under \"Show more options\"",
        ],
        (false, true) => &[
            "Añadir Rustle al PATH, para abrirlo desde cualquier terminal",
            "Añadir \"Abrir en Rustle\" al menú de las carpetas, en \"Mostrar más opciones\"",
        ],
    };
    wizard::install(&product, choices, &desktop, folder)?;
    let (id, window) = wait_for("opening Rustle from the last page", START, || {
        running("rustle.exe")
            .into_iter()
            .find_map(|id| Some((id, Shown::find(id, "Rustle")?)))
    })?;
    let opened = Tree(id);
    let started = settled(id)?;
    let installer = product.open_installer()?;
    wizard::cancel_while_open(&product, installer, false, &desktop, folder)?;
    let uninstaller = product.open_uninstaller()?;
    wizard::cancel_while_open(&product, uninstaller, true, &desktop, folder)?;
    let stayed = left(&started)?;
    if stayed.len() != started.len() || !window.is_open() {
        let names = |found: &[Process]| {
            let names: Vec<&str> = found.iter().map(|one| one.name.as_str()).collect();
            names.join(", ")
        };
        return Err(format!(
            "the open program was closed: of {} there is {}",
            names(&started),
            names(&stayed)
        ));
    }
    ask_to_close(window);
    all_gone(&started)?;
    drop(opened);
    product.pretend("99.0.0")?;
    wizard::decline_downgrade(&product, &desktop, folder)?;
    product.pretend(&product.version)?;
    wizard::uninstall(&product, false, &desktop, folder)?;
    if !product.data()[0].exists() {
        return Err("the answer No deleted the data".to_string());
    }
    println!(
        "install: every page and question of {} in {language}",
        product.name
    );
    Ok(())
}

/// Lists the processes of a program.
///
/// # Arguments
/// * `name` - Its file name.
///
/// # Returns
/// Their ids.
fn running(name: &str) -> Vec<u32> {
    let filter = format!("IMAGENAME eq {name}");
    output(Command::new("tasklist.exe").args(["/FI", &filter, "/FO", "CSV", "/NH"]))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split("\",\"").nth(1)?.parse().ok())
        .collect()
}

/// Installs Rustle and "Rustle Test" together, opens both and removes the test copy with its data.
///
/// # Arguments
/// * `setup` - The installer of Rustle.
/// * `test` - The installer of the test copy.
/// * `folder` - Where logs and pictures go.
///
/// # Errors
/// Returns an error when they share something.
fn beside(setup: &Path, test: &Path, folder: &Path) -> XResult<()> {
    only_on_a_runner()?;
    let real = product(setup, &folder.join("real"), "en")?;
    let test = product(test, &folder.join("test"), "en")?;
    if real.is_test_copy() || !test.is_test_copy() {
        return Err("this part needs both installers, the real one first".to_string());
    }
    let desktop = Desktop::connect()?;
    let tasks = format!("/TASKS={EVERY_TASK}");
    worked("the installation of Rustle", real.install(&[&tasks])?)?;
    let mut open = Open::start(&real)?;
    let saved = Saved::create(&real)?;
    let before = Snapshot::take(Scope::WholeUser)?;
    worked(
        "the installation of the test copy with Rustle open",
        test.install(&[&format!("/TASKS={TEST_TASKS}")])?,
    )?;
    let both = Snapshot::take(Scope::WholeUser)?;
    check_installed(&test, &before, &both, &data_places(&real))?;
    let mut other = Open::start(&test)?;
    other.picture(folder, "test-copy")?;
    open.still_open()?;
    other.still_open()?;
    was_refused("an update of the open test copy", test.install(&[])?)?;
    other.close()?;
    let own = Saved::create(&test)?;
    wizard::uninstall(&test, true, &desktop, &folder.join("test"))?;
    open.still_open()?;
    if own.exists()? || !saved.exists()? {
        return Err("the passwords of the two programs are not apart".to_string());
    }
    let after = Snapshot::take(Scope::WholeUser)?;
    let data = [data_places(&real), data_places(&test)].concat();
    let touched = outside(&test, &before.changes(&after), &data);
    if !touched.is_empty() || test.data()[0].exists() {
        return Err(format!(
            "the test copy left its data or changed {touched:?}"
        ));
    }
    open.close()?;
    worked("the removal of Rustle", real.uninstall()?)?;
    println!("install: Rustle Test lived beside Rustle and left nothing");
    Ok(())
}
