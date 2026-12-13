use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use rustle_update::{Installer, Problem};

use super::sys::exchange;
use super::tools::{BINARY, OPEN, SHELL};

const HELPER_NAME: &str = "rustle-relaunch";
const ASIDE_SUFFIX: &str = ".previous";
const RELAUNCH_SCRIPT: &str = r#"while /bin/kill -0 "$1" 2>/dev/null; do /bin/sleep 0.1; done
if [ -n "$3" ]; then /bin/rm -rf "$3"; fi
if [ -n "$4" ]; then exec "$4" -n "$2"; fi
exec "$2/$5""#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relaunch {
    Open,
    Direct,
}

pub struct BundleInstaller {
    relaunch: Relaunch,
}

impl BundleInstaller {
    /// Makes an installer.
    ///
    /// # Arguments
    /// * `relaunch` - `Open` starts the new bundle through the system; `Direct` runs its binary with this process's environment, as live tests need.
    ///
    /// # Returns
    /// The installer.
    pub fn new(relaunch: Relaunch) -> Self {
        Self { relaunch }
    }
}

/// Tells whether a path is one of the hidden folders the updater creates.
///
/// # Arguments
/// * `path` - The path.
///
/// # Returns
/// True when its name starts with a dot.
pub fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with('.'))
}

/// Exchanges two bundles with two renames, for volumes that cannot do it in one step.
///
/// # Arguments
/// * `staging` - The new bundle.
/// * `installed` - The installed bundle.
///
/// # Errors
/// Returns the I/O error; the installed bundle is back in place then.
pub fn exchange_in_steps(staging: &Path, installed: &Path) -> io::Result<()> {
    let mut aside = staging.as_os_str().to_os_string();
    aside.push(ASIDE_SUFFIX);
    let aside = Path::new(&aside);
    fs::rename(installed, aside)?;
    if let Err(error) = fs::rename(staging, installed) {
        fs::rename(aside, installed)?;
        return Err(error);
    }
    fs::rename(aside, staging)
}

/// Builds the helper that starts a bundle once a process has ended.
///
/// # Arguments
/// * `pid` - The process to wait for.
/// * `bundle` - The bundle to start.
/// * `leftover` - A hidden folder to remove first; anything else is left alone.
/// * `relaunch` - How to start the bundle.
///
/// # Returns
/// The command, detached from this process's group and streams.
pub fn relaunch_command(pid: u32, bundle: &Path, leftover: &Path, relaunch: Relaunch) -> Command {
    let mut command = Command::new(SHELL);
    command
        .args(["-c", RELAUNCH_SCRIPT, HELPER_NAME])
        .arg(pid.to_string())
        .arg(bundle);
    if is_hidden(leftover) {
        command.arg(leftover);
    } else {
        command.arg("");
    }
    command
        .arg(match relaunch {
            Relaunch::Open => OPEN,
            Relaunch::Direct => "",
        })
        .arg(BINARY)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    command
}

impl Installer for BundleInstaller {
    fn swap(&self, staging: &Path, installed: &Path) -> Result<(), Problem> {
        let real = |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
        if !real(staging) || !real(installed) {
            return Err(Problem::InstallFailed);
        }
        match exchange(staging, installed) {
            Ok(()) => Ok(()),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
                ) =>
            {
                exchange_in_steps(staging, installed).map_err(|_| Problem::InstallFailed)
            }
            Err(_) => Err(Problem::InstallFailed),
        }
    }

    fn discard(&self, path: &Path) {
        if is_hidden(path) {
            let _ = fs::remove_dir_all(path);
        }
    }

    fn relaunch(&self, bundle: &Path, leftover: &Path) -> Result<(), Problem> {
        relaunch_command(std::process::id(), bundle, leftover, self.relaunch)
            .spawn()
            .map(|_| ())
            .map_err(|_| Problem::InstallFailed)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("rustle-install-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn bundle(path: &Path, mark: &str) {
        fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
        fs::write(path.join("mark"), mark).unwrap();
    }

    fn mark(path: &Path) -> String {
        fs::read_to_string(path.join("mark")).unwrap_or_default()
    }

    #[test]
    fn a_swap_puts_the_new_bundle_in_place_and_leaves_the_old_at_the_staging_path() {
        let root = scratch("swap");
        let (installed, staging) = (root.join("Rustle.app"), root.join(".Rustle.app.update"));
        bundle(&installed, "old");
        bundle(&staging, "new");
        let installer = BundleInstaller::new(Relaunch::Direct);
        assert_eq!(installer.swap(&staging, &installed), Ok(()));
        assert_eq!(mark(&installed), "new");
        assert_eq!(mark(&staging), "old");
        installer.discard(&staging);
        assert!(!staging.exists());
        installer.discard(&installed);
        assert!(installed.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_swap_that_cannot_happen_leaves_the_installed_bundle_alone() {
        let root = scratch("refused");
        let (installed, staging) = (root.join("Rustle.app"), root.join(".Rustle.app.update"));
        bundle(&installed, "old");
        let installer = BundleInstaller::new(Relaunch::Direct);
        assert_eq!(
            installer.swap(&staging, &installed),
            Err(Problem::InstallFailed)
        );
        fs::write(&staging, "a file, not a bundle").unwrap();
        assert_eq!(
            installer.swap(&staging, &installed),
            Err(Problem::InstallFailed)
        );
        fs::remove_file(&staging).unwrap();
        bundle(&staging, "new");
        assert_eq!(
            installer.swap(&staging, &root.join("Missing.app")),
            Err(Problem::InstallFailed)
        );
        assert_eq!(mark(&installed), "old");
        assert_eq!(mark(&staging), "new");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_two_step_exchange_matches_the_atomic_one_and_undoes_itself() {
        let root = scratch("steps");
        let (installed, staging) = (root.join("Rustle.app"), root.join(".Rustle.app.update"));
        bundle(&installed, "old");
        bundle(&staging, "new");
        exchange_in_steps(&staging, &installed).unwrap();
        assert_eq!(mark(&installed), "new");
        assert_eq!(mark(&staging), "old");
        assert!(!root.join(".Rustle.app.update.previous").exists());
        fs::remove_dir_all(&staging).unwrap();
        assert!(exchange_in_steps(&staging, &installed).is_err());
        assert_eq!(mark(&installed), "new");
        assert!(!root.join(".Rustle.app.update.previous").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_hidden_folders_count_as_the_updaters_own() {
        assert!(is_hidden(Path::new("/Applications/.Rustle.app.update")));
        assert!(!is_hidden(Path::new("/Applications/Rustle.app")));
        assert!(!is_hidden(Path::new("/")));
    }

    #[test]
    fn the_helper_waits_removes_the_leftover_and_starts_the_binary_with_the_same_environment() {
        let root = scratch("relaunch");
        let (installed, leftover) = (root.join("Rustle.app"), root.join(".Rustle.app.update"));
        bundle(&installed, "new");
        bundle(&leftover, "old");
        let started = root.join("started");
        let binary = installed.join(BINARY);
        fs::write(
            &binary,
            "#!/bin/sh\nprintf '%s' \"$RUSTLE_RELAUNCH_PROBE\" > \"$RUSTLE_RELAUNCH_OUT\"\n",
        )
        .unwrap();
        fs::set_permissions(&binary, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let mut waited = Command::new("/bin/sleep").arg("0.6").spawn().unwrap();
        let mut helper = relaunch_command(waited.id(), &installed, &leftover, Relaunch::Direct)
            .env("RUSTLE_RELAUNCH_PROBE", "kept")
            .env("RUSTLE_RELAUNCH_OUT", &started)
            .spawn()
            .unwrap();
        thread::sleep(Duration::from_millis(250));
        assert!(!started.exists());
        assert!(leftover.exists());
        waited.wait().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !started.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        helper.wait().unwrap();
        assert_eq!(fs::read_to_string(&started).unwrap(), "kept");
        assert!(!leftover.exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_helper_never_removes_a_visible_folder_and_opens_through_the_system_by_default() {
        let command = relaunch_command(
            7,
            Path::new("/Applications/Rustle.app"),
            Path::new("/Applications/Other.app"),
            Relaunch::Open,
        );
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(command.get_program(), SHELL);
        assert_eq!(
            args[2..],
            [
                "rustle-relaunch",
                "7",
                "/Applications/Rustle.app",
                "",
                "/usr/bin/open",
                "Contents/MacOS/rustle"
            ]
        );
        let direct = relaunch_command(
            7,
            Path::new("/Applications/Rustle.app"),
            Path::new("/Applications/.Rustle.app.update"),
            Relaunch::Direct,
        );
        let args: Vec<String> = direct
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[5..7], ["/Applications/.Rustle.app.update", ""]);
    }
}
