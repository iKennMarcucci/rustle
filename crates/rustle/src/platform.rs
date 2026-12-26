use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rustle_core::dirs::{AppDirs, DATA_ROOT_VARIABLE};
use rustle_shell::ShellProfile;

pub use system::*;

#[cfg(target_os = "macos")]
mod login_env;
#[cfg(windows)]
mod shell_env;

#[cfg(target_os = "macos")]
mod system {
    use std::fs::DirEntry;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::mpsc::Sender;

    use rustle_core::dirs::AppDirs;
    use rustle_core::opening::Opening;
    use rustle_core::platform::Platform;
    use rustle_jobs::BaseEnvironment;
    use rustle_macos::{BundleInstaller, Relaunch};
    use rustle_pty::PtyHandle;
    use rustle_remote::Members;
    use rustle_shell::{ShellKind, ShellProfile};
    use rustle_term::ScreenOwner;
    use rustle_update::{Version, bundle_of};

    use super::MissingShell;
    use super::login_env::{EnvSource, PRINT_ENV_FLAG, print_env};

    pub use rustle_macos::{
        AskpassEndpoint, CodesignVerifier as Verify, CurlDownloader as Download, CurlFeed as Feed,
        INSTALL_COMMAND, MacBundleProbe as Probe, MacClickPlayer as ClickPlayer,
        MacKeychain as SecretVault, MacLocalTime as LocalClock,
        MacSystemPreferences as Preferences, TITLE_INSETS, choose_file,
        command_name as listed_name, create_private_file, create_private_folder, family_installed,
        host_name, monospaced_families, process_started, random_bytes, runs_when_opened,
        system_name,
    };

    pub const PLATFORM: Platform = Platform::MacOs;
    pub const SCREEN_OWNER: ScreenOwner = ScreenOwner::Rustle;

    pub struct Instance;

    impl Instance {
        /// Does nothing: macOS never sends a later copy here.
        pub fn leave(&self) {}
    }

    /// Lets the app start: macOS already keeps one copy of an app running.
    ///
    /// # Arguments
    /// * `_state` - The state folder.
    /// * `_opening` - What this copy opens itself.
    /// * `_later` - Never called.
    ///
    /// # Returns
    /// A place nobody disputes.
    pub fn sole_instance(
        _state: &Path,
        _opening: &Opening,
        _later: impl Fn(Opening, Sender<()>) + Send + 'static,
    ) -> Option<Instance> {
        Some(Instance)
    }

    /// Lets a purge go on: on macOS it has never looked whether Rustle is open.
    ///
    /// # Arguments
    /// * `_state` - The state folder.
    ///
    /// # Returns
    /// Nothing to hold.
    ///
    /// # Errors
    /// Never.
    pub fn keep_closed(_state: &Path) -> io::Result<Option<()>> {
        Ok(Some(()))
    }

    /// Does nothing: programs started from a terminal already print to it.
    pub fn attach_console() {}

    /// Does nothing: macOS writes its own report of a crash that is not a panic.
    ///
    /// # Arguments
    /// * `_report` - Never called.
    pub fn on_native_crash(_report: impl Fn(&str, &str) + Send + Sync + 'static) {}

    /// Does nothing: macOS tells the user when an app could not start.
    ///
    /// # Arguments
    /// * `_text` - What happened.
    pub fn alert(_text: &str) {}

    /// Returns where Rustle keeps its files on this system.
    ///
    /// # Returns
    /// The user's folders.
    pub fn system_dirs() -> AppDirs {
        AppDirs::macos(&rustle_pty::home_dir())
    }

    /// Tells whether a shell runs on the terminal device Rustle expects.
    ///
    /// # Arguments
    /// * `_shell` - The shell.
    ///
    /// # Returns
    /// True: macOS has one kind.
    pub fn has_own_console(_shell: &PtyHandle) -> bool {
        true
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
        vec![login_profile(rustle_pty::user_shell())]
    }

    /// Describes the login shell, a plain terminal unless it is zsh or bash.
    ///
    /// # Arguments
    /// * `program` - The shell's program.
    ///
    /// # Returns
    /// The shell, of kind `Other` even for one that has an integration on Windows.
    fn login_profile(program: PathBuf) -> ShellProfile {
        let shell = ShellProfile::login(program);
        let kind = match shell.kind {
            ShellKind::Zsh | ShellKind::Bash => shell.kind,
            _ => ShellKind::Other,
        };
        ShellProfile { kind, ..shell }
    }

    /// Finds the folders with the startup files of the shells of Windows.
    ///
    /// # Returns
    /// `None`: on macOS they are in the home folder.
    pub fn system_startup_folders() -> Option<(PathBuf, PathBuf)> {
        None
    }

    /// Tells what the user could install to have one more shell.
    ///
    /// # Arguments
    /// * `_found` - The shells found.
    ///
    /// # Returns
    /// Nothing: macOS offers the login shell alone.
    pub fn missing_shell(_found: &[ShellProfile]) -> Option<MissingShell> {
        None
    }

    /// Returns the variables a new session starts from.
    ///
    /// # Returns
    /// `None`: sessions inherit Rustle's own, and the login shell adds the rest.
    pub fn session_environment() -> Option<Vec<(String, String)>> {
        None
    }

    /// Reads the variables Rustle itself was started with.
    ///
    /// # Returns
    /// Names and values.
    pub fn own_environment() -> Vec<(String, String)> {
        std::env::vars().collect()
    }

    /// Makes what installs an update.
    ///
    /// # Arguments
    /// * `_running` - The version that is running.
    /// * `background` - Whether the new copy starts with this one's variables, as live tests need.
    ///
    /// # Returns
    /// The installer.
    pub fn installer(_running: &Version, background: bool) -> BundleInstaller {
        BundleInstaller::new(if background {
            Relaunch::Direct
        } else {
            Relaunch::Open
        })
    }

    /// Finds what an update replaces.
    ///
    /// # Returns
    /// The bundle this copy runs from, or `None` for a program outside of one.
    pub fn installed() -> Option<PathBuf> {
        bundle_of(&std::env::current_exe().ok()?)
    }

    /// Does nothing: on macOS an update goes in whole, in one step.
    ///
    /// # Arguments
    /// * `_running` - The version that is running.
    /// * `_staging` - Where updates wait.
    /// * `_installed` - The installed bundle.
    ///
    /// # Errors
    /// Never.
    pub fn end_unfinished_update(
        _running: &Version,
        _staging: &Path,
        _installed: &Path,
    ) -> io::Result<()> {
        Ok(())
    }

    /// Lets the app start: on macOS no copy waits for another one to end.
    ///
    /// # Arguments
    /// * `_running` - The version that is running.
    /// * `_leave` - Never called.
    ///
    /// # Returns
    /// False.
    pub fn gives_way(_running: &Version, _leave: impl FnOnce()) -> bool {
        false
    }

    /// Returns where jobs and connections take their environment from.
    ///
    /// # Returns
    /// The login shell, asked for the variables it sets.
    pub fn base_environment() -> EnvSource {
        EnvSource::current()
    }

    /// Returns where the steps of a job take their environment from.
    ///
    /// # Arguments
    /// * `_shell` - The job's shell.
    ///
    /// # Returns
    /// The login shell, whatever the job runs in.
    pub fn step_environment(_shell: &ShellProfile) -> Box<dyn BaseEnvironment> {
        Box::new(base_environment())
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

    /// Finds the ssh that comes with the system.
    ///
    /// # Returns
    /// Its path; macOS always has it.
    pub fn ssh_program() -> Option<PathBuf> {
        Some(PathBuf::from("/usr/bin/ssh"))
    }

    /// Tells whether an ssh agent answers.
    ///
    /// # Returns
    /// True: macOS starts one when it is needed.
    pub fn agent_is_running() -> bool {
        true
    }

    /// Names the accounts that keep ssh from trusting a key file.
    ///
    /// # Arguments
    /// * `_key` - The file.
    ///
    /// # Returns
    /// Nothing: ssh says it itself, with the command that fixes it.
    pub fn key_readers(_key: &Path) -> Vec<String> {
        Vec::new()
    }

    /// Names the accounts that keep ssh from trusting its settings.
    ///
    /// # Arguments
    /// * `_config` - The file.
    ///
    /// # Returns
    /// Nothing, as for keys.
    pub fn config_writers(_config: &Path) -> Vec<String> {
        Vec::new()
    }

    /// Does nothing: programs open no window of their own.
    ///
    /// # Arguments
    /// * `_command` - The program about to start.
    pub fn hide_window(_command: &mut Command) {}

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

    /// Tells whether a path leads to another machine.
    ///
    /// # Arguments
    /// * `_path` - An absolute path.
    ///
    /// # Returns
    /// False: on macOS a server is a folder like any other.
    pub fn is_remote(_path: &Path) -> bool {
        false
    }

    /// Does nothing: macOS has no drives that wait for a disk.
    pub fn expect_empty_drives() {}

    /// Tells what an entry of a folder is, following symbolic links.
    ///
    /// # Arguments
    /// * `entry` - The entry.
    ///
    /// # Returns
    /// Whether it is a folder, and false because only a dot hides a name here.
    pub fn folder_entry(entry: &DirEntry) -> (bool, bool) {
        let folder = match entry.file_type() {
            Ok(kind) if kind.is_symlink() => entry.path().is_dir(),
            Ok(kind) => kind.is_dir(),
            Err(_) => false,
        };
        (folder, false)
    }

    /// Finds the bash that comes with Git.
    ///
    /// # Returns
    /// Nothing: the bash of the search path is the one to use.
    pub fn git_bash() -> Option<PathBuf> {
        None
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

    #[cfg(test)]
    mod tests {
        use rustle_pty::login_argv0;

        use super::*;

        #[test]
        fn a_login_shell_that_is_neither_zsh_nor_bash_starts_as_a_plain_terminal() {
            for name in ["fish", "nu", "pwsh", "powershell", "cmd", "sh"] {
                let program = PathBuf::from("/opt/homebrew/bin").join(name);
                let shell = login_profile(program.clone());
                assert_eq!(shell.kind, ShellKind::Other, "{name}");
                assert!(!shell.kind.integrated());
                assert_eq!((shell.id.as_str(), shell.name.as_str()), (name, name));
                assert_eq!(login_argv0(&shell.program), format!("-{name}"));
                assert_eq!((shell.program, shell.args), (program, Vec::new()));
            }
        }

        #[test]
        fn zsh_and_bash_keep_their_integration_as_login_shells() {
            for (program, kind) in [
                ("/bin/zsh", ShellKind::Zsh),
                ("/bin/bash", ShellKind::Bash),
                ("/opt/homebrew/bin/bash", ShellKind::Bash),
            ] {
                let shell = login_profile(PathBuf::from(program));
                assert_eq!(shell.kind, kind, "{program}");
                assert_eq!(shell, ShellProfile::login(PathBuf::from(program)));
            }
        }
    }
}

#[cfg(windows)]
mod system {
    use std::fs::File;
    use std::io;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::mpsc::Sender;

    use rustle_core::format;
    use rustle_core::i18n::{LanguagePreference, Text, text};
    use rustle_core::opening::Opening;
    use rustle_core::platform::Platform;
    use rustle_core::ports::SystemPreferences;
    use rustle_jobs::{BaseEnvironment, StepShell};
    use rustle_pty::{ConsoleHost, PtyHandle};
    use rustle_remote::Members;
    use rustle_shell::ShellProfile;
    use rustle_term::ScreenOwner;
    use rustle_update::Version;
    use rustle_windows::{
        Access, Folder, Install, Instance, Launch, bash_home, distrusted, known_folder,
    };

    use super::MissingShell;
    use super::shell_env::ShellEnvironment;
    use crate::TEST_SHELL_VARIABLE;

    pub use rustle_pty::own_environment;
    pub use rustle_windows::{
        AskpassEndpoint, ClickPlayer, Download, Feed, INSTALL_COMMAND, LocalClock, Preferences,
        Probe, SecretVault, TITLE_INSETS, Verify, agent_is_running, app_dirs as system_dirs,
        askpass_helper, base_environment, choose_file, command_name, create_private_file,
        create_private_folder, decode_environment, expect_empty_drives, family_installed,
        folder_entry, host_name, is_elevated, is_remote, monospaced_families, on_native_crash,
        process_started, random_bytes, run_as_helper, shell_stamps, shells, ssh_program,
        system_name,
    };

    pub const PLATFORM: Platform = Platform::Windows;
    pub const SCREEN_OWNER: ScreenOwner = ScreenOwner::Host;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const GIT_BASH: MissingShell = MissingShell {
        id: "git-bash",
        name: "Git Bash",
        url: "https://git-scm.com/downloads/win",
    };

    /// Tells whether a shell runs on the console host that comes with Rustle.
    ///
    /// # Arguments
    /// * `shell` - The shell.
    ///
    /// # Returns
    /// False when that host was missing or blocked and Windows used its own.
    pub fn has_own_console(shell: &PtyHandle) -> bool {
        shell.console_host() == ConsoleHost::Bundled
    }

    /// Finds the folders with the startup files of the shells of Windows.
    ///
    /// # Returns
    /// The documents folder, for both PowerShells, and the one Git Bash takes as home.
    pub fn system_startup_folders() -> Option<(PathBuf, PathBuf)> {
        Some((known_folder(Folder::Documents)?, bash_home()?))
    }

    /// Tells what the user could install to have one more shell.
    ///
    /// # Arguments
    /// * `found` - The shells found.
    ///
    /// # Returns
    /// Git Bash when it is not there.
    pub fn missing_shell(found: &[ShellProfile]) -> Option<MissingShell> {
        (!found.iter().any(|shell| shell.id == GIT_BASH.id)).then_some(GIT_BASH)
    }

    /// Finds the bash that comes with Git, never one of the search path, which may start Linux.
    ///
    /// # Returns
    /// The program, or `None` without Git Bash.
    pub fn git_bash() -> Option<PathBuf> {
        shells()
            .into_iter()
            .find(|shell| shell.id == GIT_BASH.id)
            .map(|shell| shell.program)
    }

    /// Makes what installs an update.
    ///
    /// # Arguments
    /// * `running` - The version that is running.
    /// * `_background` - Whether the new copy starts behind the others, which its variables already say.
    ///
    /// # Returns
    /// The installer.
    pub fn installer(running: &Version, _background: bool) -> Install {
        Install::new(running.clone(), own_environment)
    }

    /// Finds what an update replaces.
    ///
    /// # Returns
    /// The program folder, or `None` for a program without the files that go with it.
    pub fn installed() -> Option<PathBuf> {
        Probe::current("").installed()
    }

    /// Puts back what an update that was cut short had replaced.
    ///
    /// # Arguments
    /// * `running` - The version that is running.
    /// * `staging` - Where updates wait.
    /// * `installed` - The program folder.
    ///
    /// # Errors
    /// Returns the I/O error while an old file cannot go back, which then has to stay where updates wait.
    pub fn end_unfinished_update(
        running: &Version,
        staging: &Path,
        installed: &Path,
    ) -> io::Result<()> {
        installer(running, false).make_whole(staging, installed)
    }

    /// Starts the version an update installed while this copy waited for the older one to end.
    ///
    /// # Arguments
    /// * `running` - The version that is running.
    /// * `leave` - Stops answering later copies, called before the other one starts.
    ///
    /// # Returns
    /// True when it did and this copy must end.
    pub fn gives_way(running: &Version, leave: impl FnOnce()) -> bool {
        installer(running, false).gives_way(leave)
    }

    /// Returns the variables a new session starts from.
    ///
    /// # Returns
    /// The user's variables as they are now, or `None` to inherit Rustle's own when Windows does not give them.
    pub fn session_environment() -> Option<Vec<(String, String)>> {
        base_environment().read()
    }

    /// Returns where the steps of a job take their environment from.
    ///
    /// # Arguments
    /// * `shell` - The job's shell.
    ///
    /// # Returns
    /// What the shell leaves after the user's own files, or the user's variables alone for Command Prompt and in tests, which must not run those files.
    pub fn step_environment(shell: &ShellProfile) -> Box<dyn BaseEnvironment> {
        let asked = StepShell::from_id(&shell.id)
            .filter(|_| std::env::var_os(TEST_SHELL_VARIABLE).is_none());
        match (asked, askpass_helper(), base_environment().read()) {
            (Some(kind), Ok(helper), Some(variables)) if kind != StepShell::CommandPrompt => {
                Box::new(ShellEnvironment {
                    shell: kind,
                    program: shell.program.clone(),
                    helper,
                    home: super::home_dir(),
                    variables,
                })
            }
            _ => Box::new(base_environment()),
        }
    }

    /// Makes this process the only Rustle using a state folder.
    ///
    /// # Arguments
    /// * `state` - The state folder.
    /// * `opening` - What this copy was started to open.
    /// * `later` - Called on a thread of its own with what each later copy should open; it answers once that is done.
    ///
    /// # Returns
    /// What to keep while the app runs, or `None` when this copy must end: another one did what it asked or the user was told why.
    pub fn sole_instance(
        state: &Path,
        opening: &Opening,
        later: impl Fn(Opening, Sender<()>) + Send + 'static,
    ) -> Option<Instance> {
        let language = LanguagePreference::System.resolve(&Preferences.preferred_languages());
        match rustle_windows::claim(state, opening, later) {
            Ok(Launch::First(instance)) => return Some(instance),
            Ok(Launch::Activated) => {}
            Ok(Launch::Unreachable) => alert(text(PLATFORM, language, Text::OtherCopyUnreachable)),
            Err(error) => alert(&format::start_failed(language, &error.to_string(), state)),
        }
        None
    }

    /// Keeps every Rustle from starting while its files are removed.
    ///
    /// # Arguments
    /// * `state` - The state folder.
    ///
    /// # Returns
    /// The lock to hold meanwhile, not needed without the folder, or `None` while Rustle is open.
    ///
    /// # Errors
    /// Returns the I/O error when the lock cannot be read.
    pub fn keep_closed(state: &Path) -> io::Result<Option<Option<File>>> {
        if !state.exists() {
            return Ok(Some(None));
        }
        Ok(rustle_windows::keep_out(state)?.map(Some))
    }

    /// Lets a command-line mode print to the console Rustle was started from.
    pub fn attach_console() {
        rustle_windows::attach_parent_console();
    }

    /// Tells the user something in a message box, for when no window can be drawn.
    ///
    /// # Arguments
    /// * `text` - What happened.
    pub fn alert(text: &str) {
        rustle_windows::alert("Rustle", text);
    }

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

    /// Names the accounts that keep ssh from trusting a key file.
    ///
    /// # Arguments
    /// * `key` - The file.
    ///
    /// # Returns
    /// Whoever else may open it, empty when ssh accepts it.
    pub fn key_readers(key: &Path) -> Vec<String> {
        distrusted(key, Access::Any)
    }

    /// Names the accounts that keep ssh from trusting its settings.
    ///
    /// # Arguments
    /// * `config` - The file.
    ///
    /// # Returns
    /// Whoever else may change it, empty when ssh accepts it.
    pub fn config_writers(config: &Path) -> Vec<String> {
        distrusted(config, Access::Writing)
    }

    /// Keeps a program from opening a console window while it runs.
    ///
    /// # Arguments
    /// * `command` - The program about to start.
    pub fn hide_window(command: &mut Command) {
        command.creation_flags(CREATE_NO_WINDOW);
    }

    /// Names a file of a `PATH` folder for the shells, which know themselves which endings run.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Returns
    /// Its whole name.
    pub fn listed_name(path: &Path) -> Option<String> {
        path.file_name()?.to_str().map(str::to_string)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MissingShell {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
}

/// Returns where Rustle keeps its files, all under `RUSTLE_DATA_ROOT` when an isolated run sets it.
///
/// # Returns
/// The folders.
pub fn app_dirs() -> AppDirs {
    let dirs = system_dirs();
    match data_root() {
        Some(root) => dirs.moved_to(root),
        None => dirs,
    }
}

/// Reads `RUSTLE_DATA_ROOT` once, so that a relative one stays in the folder Rustle was started from.
///
/// # Returns
/// Its full path, `None` when it is not set.
fn data_root() -> Option<&'static Path> {
    static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::var_os(DATA_ROOT_VARIABLE).filter(|root| !root.is_empty())?;
        let root = PathBuf::from(root);
        Some(std::path::absolute(&root).unwrap_or(root))
    })
    .as_deref()
}

/// Returns the folders with the startup files of the shells of Windows, both inside the data root of an isolated run.
///
/// # Returns
/// The documents folder and the one Git Bash takes as home, `None` on macOS.
pub fn startup_folders() -> Option<(PathBuf, PathBuf)> {
    let folders = system_startup_folders()?;
    let dirs = app_dirs();
    Some(if dirs.is_default() {
        folders
    } else {
        (dirs.settings_home.join("Documents"), dirs.settings_home)
    })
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
