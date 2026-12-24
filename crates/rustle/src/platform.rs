use std::path::PathBuf;

use rustle_core::dirs::{AppDirs, DATA_ROOT_VARIABLE};
use rustle_shell::ShellProfile;

pub use system::*;

#[cfg(target_os = "macos")]
mod login_env;

#[cfg(target_os = "macos")]
mod system {
    use std::io;
    use std::path::PathBuf;
    use std::sync::Arc;

    use rustle_core::dirs::AppDirs;
    use rustle_core::platform::Platform;
    use rustle_pty::PtyHandle;
    use rustle_remote::Members;
    use rustle_shell::ShellProfile;

    use super::login_env::{EnvSource, PRINT_ENV_FLAG, print_env};

    pub use rustle_macos::{
        AskpassEndpoint, BundleInstaller as Install, CodesignVerifier as Verify,
        CurlDownloader as Download, CurlFeed as Feed, INSTALL_COMMAND, MacBundleProbe as Probe,
        MacClickPlayer as ClickPlayer, MacKeychain as SecretVault, MacLocalTime as LocalClock,
        MacSystemPreferences as Preferences, Relaunch, TITLE_INSETS, choose_file, command_name,
        create_private_file, create_private_folder, family_installed, host_name,
        monospaced_families, process_started, random_bytes, runs_when_opened, system_name,
    };

    pub const PLATFORM: Platform = Platform::MacOs;

    /// Returns where Rustle keeps its files on this system.
    ///
    /// # Returns
    /// The user's folders.
    pub fn system_dirs() -> AppDirs {
        AppDirs::macos(&rustle_pty::home_dir())
    }

    /// Tells whether this copy runs with administrator rights, which macOS apps never do.
    ///
    /// # Returns
    /// False.
    pub fn is_elevated() -> bool {
        false
    }

    /// Lists the shells a session can run.
    ///
    /// # Returns
    /// The user's login shell.
    pub fn shells() -> Vec<ShellProfile> {
        vec![ShellProfile::login(rustle_pty::user_shell())]
    }

    /// Returns where jobs and connections take their environment from.
    ///
    /// # Returns
    /// The login shell, asked for the variables it sets.
    pub fn base_environment() -> EnvSource {
        EnvSource::current()
    }

    /// Tells the processes of a connection, which askpass helpers must be among.
    ///
    /// # Arguments
    /// * `ssh` - The connection's ssh.
    ///
    /// # Returns
    /// A check that accepts what descends from it.
    pub fn members_of(ssh: &PtyHandle) -> Members {
        let ssh = i32::try_from(ssh.pid()).ok();
        Arc::new(move |pid| {
            i32::try_from(pid)
                .ok()
                .zip(ssh)
                .is_some_and(|(pid, ssh)| rustle_macos::descends_from(pid, ssh))
        })
    }

    /// Returns the program ssh runs to ask for a password.
    ///
    /// # Returns
    /// This binary, which answers in `run_as_helper`.
    ///
    /// # Errors
    /// Returns the I/O error when the binary cannot be found.
    pub fn askpass_helper() -> io::Result<PathBuf> {
        std::env::current_exe()
    }

    /// Does the work of a helper process when this one was started as such.
    ///
    /// # Returns
    /// The exit status to end with, `None` when the app should start.
    pub fn run_as_helper() -> Option<i32> {
        rustle_macos::run_askpass_helper().or_else(|| {
            let asked = std::env::args().nth(1).as_deref() == Some(PRINT_ENV_FLAG);
            asked.then(print_env)
        })
    }
}

#[cfg(windows)]
mod system {
    use std::path::Path;
    use std::sync::Arc;

    use rustle_core::platform::Platform;
    use rustle_pty::PtyHandle;
    use rustle_remote::Members;

    pub use rustle_windows::{
        AskpassEndpoint, ClickPlayer, Download, Feed, INSTALL_COMMAND, Install, LocalClock,
        Preferences, Probe, Relaunch, SecretVault, TITLE_INSETS, Verify, app_dirs as system_dirs,
        askpass_helper, base_environment, choose_file, command_name, create_private_file,
        create_private_folder, family_installed, host_name, is_elevated, monospaced_families,
        process_started, random_bytes, run_as_helper, shells, system_name,
    };

    pub const PLATFORM: Platform = Platform::Windows;

    /// Tells the processes of a connection, which askpass helpers must be among.
    ///
    /// # Arguments
    /// * `ssh` - The connection's ssh.
    ///
    /// # Returns
    /// A check that accepts what belongs to its process tree.
    pub fn members_of(ssh: &PtyHandle) -> Members {
        let tree = ssh.tree().clone();
        Arc::new(move |pid| tree.contains(pid))
    }

    /// Tells whether opening a file runs it instead of showing it.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Returns
    /// True for what a command line would run by its name.
    pub fn runs_when_opened(path: &Path) -> bool {
        command_name(path).is_some()
    }
}

/// Returns where Rustle keeps its files, all under `RUSTLE_DATA_ROOT` when an isolated run sets it.
///
/// # Returns
/// The folders.
pub fn app_dirs() -> AppDirs {
    let dirs = system_dirs();
    match std::env::var_os(DATA_ROOT_VARIABLE).filter(|root| !root.is_empty()) {
        Some(root) => {
            let root = PathBuf::from(root);
            dirs.moved_to(&std::path::absolute(&root).unwrap_or(root))
        }
        None => dirs,
    }
}

/// Returns the user's home folder.
///
/// # Returns
/// The folder.
pub fn home_dir() -> PathBuf {
    app_dirs().home
}

/// Returns the shell new sessions run.
///
/// # Returns
/// The first shell found, or a nameless one that cannot start when there is none.
pub fn login_shell() -> ShellProfile {
    shells()
        .into_iter()
        .next()
        .unwrap_or_else(|| ShellProfile::login(PathBuf::new()))
}
