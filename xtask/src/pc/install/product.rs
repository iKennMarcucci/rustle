use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;

use rustle_core::dirs::CONFIG_DIR;
use rustle_windows::{Folder, TEST_COPY_NAME, known_folder};

use super::snapshot::registry;
use crate::conpty::system_tool;
use crate::pc::desktop::wait_for;
use crate::util::{XResult, io_context, output};

const NAME: &str = "Rustle";
const ID: &str = "io.github.ikennmarcucci.Rustle";
const SUFFIX: &str = "-windows-x64-setup.exe";
const UNINSTALL: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALLER: &str = "unins000.exe";
const SILENT: [&str; 3] = ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"];
const REMOVED: Duration = Duration::from_secs(20);

pub struct Product {
    setup: PathBuf,
    logs: PathBuf,
    language: String,
    runs: Cell<usize>,
    pub name: &'static str,
    pub version: String,
}

impl Product {
    /// Reads from an installer's name which program it installs.
    ///
    /// # Arguments
    /// * `setup` - The installer.
    /// * `folder` - Where its logs go.
    /// * `language` - `en` or `es`.
    ///
    /// # Returns
    /// The product.
    ///
    /// # Errors
    /// Returns an error for a name that is not of Rustle's installers, another language or a folder that cannot be made.
    pub fn open(setup: &Path, folder: &Path, language: &str) -> XResult<Self> {
        let file = setup.file_name().unwrap_or_default().to_string_lossy();
        let middle = file
            .strip_suffix(SUFFIX)
            .and_then(|start| start.strip_prefix("Rustle-"))
            .ok_or_else(|| format!("{file} is not an installer of Rustle"))?;
        let (name, version) = match middle.strip_prefix("Test-") {
            Some(version) => (TEST_COPY_NAME, version),
            None => (NAME, middle),
        };
        let language = match language {
            "en" => "english",
            "es" => "spanish",
            _ => return Err(format!("{language} is not en or es")),
        };
        fs::create_dir_all(folder).map_err(io_context("create the folder for the logs"))?;
        Ok(Self {
            setup: setup.to_path_buf(),
            logs: folder.to_path_buf(),
            language: language.to_string(),
            runs: Cell::new(0),
            name,
            version: version.to_string(),
        })
    }

    /// Tells whether this is the copy that shares nothing with the user's own.
    ///
    /// # Returns
    /// True for "Rustle Test".
    pub fn is_test_copy(&self) -> bool {
        self.name == TEST_COPY_NAME
    }

    /// Tells whether the installer speaks Spanish in this suite.
    ///
    /// # Returns
    /// False for English.
    pub fn in_spanish(&self) -> bool {
        self.language == "spanish"
    }

    /// Names the folder it is installed in.
    ///
    /// # Returns
    /// The folder of this user.
    pub fn folder(&self) -> PathBuf {
        local().join("Programs").join(self.name)
    }

    /// Names the installed program.
    ///
    /// # Returns
    /// Its path.
    pub fn program(&self) -> PathBuf {
        self.folder().join("rustle.exe")
    }

    /// Names the folders where the program keeps its data.
    ///
    /// # Returns
    /// The state folder, or the test copy's only folder, and the settings folder.
    pub fn data(&self) -> [PathBuf; 2] {
        let own = local().join(self.name);
        let settings = if self.is_test_copy() {
            own.clone()
        } else {
            known_folder(Folder::Profile).unwrap_or_default()
        };
        [own, settings.join(CONFIG_DIR).components().collect()]
    }

    /// Names its icons.
    ///
    /// # Returns
    /// The one on the desktop and the one in the Start menu, wherever Windows keeps those folders.
    pub fn icons(&self) -> [PathBuf; 2] {
        [Folder::Desktop, Folder::StartMenu].map(|folder| {
            known_folder(folder)
                .unwrap_or_default()
                .join(format!("{}.lnk", self.name))
        })
    }

    /// Names its entry in the list of installed apps.
    ///
    /// # Returns
    /// The registry key.
    pub fn entry(&self) -> String {
        let id = if self.is_test_copy() { ".Test" } else { "" };
        format!(r"{UNINSTALL}\{ID}{id}_is1")
    }

    /// Reads its entry in the list of installed apps.
    ///
    /// # Returns
    /// Each value by its name; empty when it is not installed.
    ///
    /// # Errors
    /// Returns an error when the registry cannot be read.
    pub fn details(&self) -> XResult<BTreeMap<String, String>> {
        Ok(registry(&self.entry())?
            .into_iter()
            .filter_map(|(place, data)| {
                let name = place.rsplit('\\').next().filter(|name| !name.is_empty())?;
                Some((name.to_string(), data.trim_matches('"').to_string()))
            })
            .collect())
    }

    /// Runs the installer without questions.
    ///
    /// # Arguments
    /// * `extra` - More of its arguments.
    ///
    /// # Returns
    /// Its exit code.
    ///
    /// # Errors
    /// Returns an error when it cannot start.
    pub fn install(&self, extra: &[&str]) -> XResult<i32> {
        code_of(self.setup_command().args(SILENT).args(extra))
    }

    /// Opens the installer as a double click does.
    ///
    /// # Returns
    /// The running installer.
    ///
    /// # Errors
    /// Returns an error when it cannot start.
    pub fn open_installer(&self) -> XResult<Child> {
        self.setup_command()
            .spawn()
            .map_err(io_context("start the installer"))
    }

    /// Prepares the installer with its language and a log of its own.
    ///
    /// # Returns
    /// The command.
    fn setup_command(&self) -> Command {
        let run = self.runs.get() + 1;
        self.runs.set(run);
        let log = self.logs.join(format!("setup-{}-{run}.log", self.language));
        let mut command = Command::new(&self.setup);
        command
            .arg(format!("/LANG={}", self.language))
            .arg(format!("/LOG={}", log.display()));
        command
    }

    /// Runs the uninstaller without questions.
    ///
    /// # Returns
    /// Its exit code.
    ///
    /// # Errors
    /// Returns an error when it cannot start, or says that it worked and leaves the program.
    pub fn uninstall(&self) -> XResult<i32> {
        let code = code_of(Command::new(self.folder().join(UNINSTALLER)).args(SILENT))?;
        if code == 0 {
            self.wait_until_removed()?;
        }
        Ok(code)
    }

    /// Opens the uninstaller as "Installed apps" does.
    ///
    /// # Returns
    /// The running uninstaller.
    ///
    /// # Errors
    /// Returns an error when it cannot start.
    pub fn open_uninstaller(&self) -> XResult<Child> {
        Command::new(self.folder().join(UNINSTALLER))
            .spawn()
            .map_err(io_context("start the uninstaller"))
    }

    /// Waits until the program folder is gone, which happens a moment after the uninstaller ends.
    ///
    /// # Errors
    /// Returns an error when it stays.
    pub fn wait_until_removed(&self) -> XResult<()> {
        let folder = self.folder();
        wait_for("removing the program folder", REMOVED, || {
            (!folder.exists()).then_some(())
        })
    }

    /// Sets the version Windows has noted for the installed program.
    ///
    /// # Arguments
    /// * `version` - The version.
    ///
    /// # Errors
    /// Returns an error when the registry refuses.
    pub fn pretend(&self, version: &str) -> XResult<()> {
        output(Command::new(system_tool("reg.exe")).args([
            "add",
            &self.entry(),
            "/v",
            "DisplayVersion",
            "/d",
            version,
            "/f",
        ]))
        .map(|_| ())
    }
}

impl Drop for Product {
    fn drop(&mut self) {
        if self.runs.get() > 0 && self.folder().exists() {
            let _ = self.uninstall();
        }
    }
}

/// Finds this user's application data that stays on this PC.
///
/// # Returns
/// The folder.
fn local() -> PathBuf {
    known_folder(Folder::LocalData).unwrap_or_default()
}

/// Runs a program and waits for its end.
///
/// # Arguments
/// * `command` - The program.
///
/// # Returns
/// Its exit code.
///
/// # Errors
/// Returns an error when it cannot start.
fn code_of(command: &mut Command) -> XResult<i32> {
    let status = command
        .status()
        .map_err(io_context(format!("start {command:?}")))?;
    Ok(status.code().unwrap_or(-1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installers_name_tells_what_it_installs() {
        let folder = std::env::temp_dir();
        let open = |name: &str| Product::open(Path::new(name), &folder, "es");
        let real = open(r"C:\x\Rustle-0.6.0-rc.1-windows-x64-setup.exe").unwrap();
        assert_eq!((real.name, real.version.as_str()), ("Rustle", "0.6.0-rc.1"));
        let test = open("Rustle-Test-0.6.0-windows-x64-setup.exe").unwrap();
        assert_eq!((test.name, test.version.as_str()), ("Rustle Test", "0.6.0"));
        assert!(test.is_test_copy() && test.in_spanish() && !real.is_test_copy());
        assert_ne!(real.folder(), test.folder());
        assert_ne!(real.entry(), test.entry());
        assert!(real.data().iter().all(|place| !test.data().contains(place)));
        assert!(open("rustle.exe").is_err());
        assert!(Product::open(Path::new("x"), &folder, "fr").is_err());
    }
}
