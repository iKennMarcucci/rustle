#![allow(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::ptr;

use rustle_shell::{ShellKind, ShellProfile};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};

use crate::dirs::{Folder, known_folder};
use crate::environment::fresh_environment;
use crate::text::{from_wide, wide};

const PATH_VARIABLE: &str = "Path";
const STORE_APPS: &str = r"Microsoft\WindowsApps";
const STORE_POWERSHELL: &str = r"Microsoft\WindowsApps\Microsoft.PowerShell_8wekyb3d8bbwe";
const GIT_KEY: &str = r"Software\GitForWindows";
const GIT_VALUE: &str = "InstallPath";
const MAX_REGISTRY_TEXT: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Known {
    PowerShell,
    WindowsPowerShell,
    CommandPrompt,
    GitBash,
}

#[derive(Debug, Default)]
struct Places {
    programs: Option<PathBuf>,
    local: Option<PathBuf>,
    profile: Option<PathBuf>,
    system: Option<PathBuf>,
    path: Vec<PathBuf>,
    registered_git: Vec<PathBuf>,
}

impl Known {
    const ALL: [Known; 4] = [
        Known::PowerShell,
        Known::WindowsPowerShell,
        Known::CommandPrompt,
        Known::GitBash,
    ];

    /// Describes the shell once its program is known.
    ///
    /// # Arguments
    /// * `program` - The program.
    ///
    /// # Returns
    /// The shell, started as a person would and without block support.
    fn profile(self, program: PathBuf) -> ShellProfile {
        let (id, name, args): (&str, &str, &[&str]) = match self {
            Known::PowerShell => ("pwsh", "PowerShell", &["-NoLogo"]),
            Known::WindowsPowerShell => ("powershell", "Windows PowerShell", &["-NoLogo"]),
            Known::CommandPrompt => ("cmd", "Command Prompt", &[]),
            Known::GitBash => ("git-bash", "Git Bash", &["--login", "-i"]),
        };
        ShellProfile {
            id: id.to_string(),
            kind: ShellKind::Other,
            program,
            args: args.iter().map(|arg| (*arg).to_string()).collect(),
            name: name.to_string(),
        }
    }
}

/// Finds the shells of this PC, the preferred one first.
///
/// # Returns
/// PowerShell 7, Windows PowerShell, Command Prompt and Git Bash, each only when it is installed.
pub fn shells() -> Vec<ShellProfile> {
    let places = Places::current();
    Known::ALL
        .into_iter()
        .filter_map(|shell| Some(shell.profile(places.locate(shell)?)))
        .collect()
}

impl Places {
    /// Collects where this PC keeps programs, with the search path as it is now.
    ///
    /// # Returns
    /// The places.
    fn current() -> Self {
        let search = fresh_environment().ok().and_then(|variables| {
            variables
                .into_iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(PATH_VARIABLE))
                .map(|(_, value)| value)
        });
        Self {
            programs: known_folder(Folder::Programs),
            local: known_folder(Folder::LocalData),
            profile: known_folder(Folder::Profile),
            system: known_folder(Folder::System),
            path: std::env::split_paths(&search.unwrap_or_default())
                .filter(|folder| folder.is_absolute())
                .collect(),
            registered_git: [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER]
                .into_iter()
                .filter_map(|hive| registry_text(hive, GIT_KEY, GIT_VALUE))
                .map(PathBuf::from)
                .collect(),
        }
    }

    /// Finds one shell in its fixed places, then on the search path.
    ///
    /// # Arguments
    /// * `shell` - The shell.
    ///
    /// # Returns
    /// Its program, or `None` when it is not installed.
    fn locate(&self, shell: Known) -> Option<PathBuf> {
        let under = |folder: &Option<PathBuf>, rest: &str| {
            folder.as_deref().map(|folder| folder.join(rest))
        };
        let candidates: Vec<Option<PathBuf>> = match shell {
            Known::PowerShell => [
                under(&self.programs, r"PowerShell\7"),
                under(&self.local, STORE_POWERSHELL),
                under(&self.local, STORE_APPS),
            ]
            .into_iter()
            .chain(self.path.iter().cloned().map(Some))
            .map(|folder| folder.map(|folder| folder.join("pwsh.exe")))
            .collect(),
            Known::WindowsPowerShell => {
                vec![under(
                    &self.system,
                    r"WindowsPowerShell\v1.0\powershell.exe",
                )]
            }
            Known::CommandPrompt => vec![under(&self.system, "cmd.exe")],
            Known::GitBash => self
                .git_folders()
                .into_iter()
                .map(|folder| Some(folder.join(r"bin\bash.exe")))
                .collect(),
        };
        candidates
            .into_iter()
            .flatten()
            .find(|path| is_program(path))
    }

    /// Lists where Git for Windows may be; `bash` itself is never searched, because it may be the one of WSL.
    ///
    /// # Returns
    /// The candidate folders, the registered ones first.
    fn git_folders(&self) -> Vec<PathBuf> {
        let from_path = self
            .path
            .iter()
            .filter(|folder| is_program(&folder.join("git.exe")))
            .flat_map(|folder| folder.ancestors().skip(1).take(2))
            .map(Path::to_path_buf);
        let fixed = [
            (&self.programs, "Git"),
            (&self.local, r"Programs\Git"),
            (&self.profile, r"scoop\apps\git\current"),
        ]
        .into_iter()
        .filter_map(|(folder, rest)| folder.as_deref().map(|folder| folder.join(rest)));
        self.registered_git
            .iter()
            .cloned()
            .chain(fixed)
            .chain(from_path)
            .collect()
    }
}

/// Tells whether a path is a program, without following the aliases of Store apps.
///
/// # Arguments
/// * `path` - The path.
///
/// # Returns
/// True for a file or an alias.
fn is_program(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_dir())
}

/// Reads a text value of the registry.
///
/// # Arguments
/// * `hive` - The root key.
/// * `key` - The key's path.
/// * `value` - The value's name.
///
/// # Returns
/// The text, or `None` when it is missing or is not text.
fn registry_text(hive: HKEY, key: &str, value: &str) -> Option<String> {
    let mut text = [0u16; MAX_REGISTRY_TEXT];
    let mut size = u32::try_from(size_of_val(&text)).ok()?;
    let status = unsafe {
        RegGetValueW(
            hive,
            wide(key).as_ptr(),
            wide(value).as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        )
    };
    let found = unsafe { from_wide(text.as_ptr()) };
    (status == 0 && !found.is_empty()).then(|| found.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("rustle-shells-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn program(&self, path: &str) -> PathBuf {
            let file = self.0.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, "").unwrap();
            file
        }

        fn places(&self) -> Places {
            Places {
                programs: Some(self.0.join("programs")),
                local: Some(self.0.join("local")),
                profile: Some(self.0.join("profile")),
                system: Some(self.0.join("system")),
                path: vec![self.0.join("system"), self.0.join("tools")],
                registered_git: Vec::new(),
            }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn only_installed_shells_are_found() {
        let scratch = Scratch::new("none");
        let places = scratch.places();
        for shell in Known::ALL {
            assert_eq!(places.locate(shell), None, "{shell:?}");
        }
        assert_eq!(Places::default().locate(Known::CommandPrompt), None);
    }

    #[test]
    fn powershell_is_taken_from_its_folder_then_the_store_then_the_path() {
        let scratch = Scratch::new("pwsh");
        let places = scratch.places();
        let on_path = scratch.program(r"tools\pwsh.exe");
        assert_eq!(places.locate(Known::PowerShell), Some(on_path));
        let alias = scratch.program(r"local\Microsoft\WindowsApps\pwsh.exe");
        assert_eq!(places.locate(Known::PowerShell), Some(alias));
        let installed = scratch.program(r"programs\PowerShell\7\pwsh.exe");
        assert_eq!(places.locate(Known::PowerShell), Some(installed));
    }

    #[test]
    fn bash_on_the_path_is_never_git_bash() {
        let scratch = Scratch::new("bash");
        let mut places = scratch.places();
        scratch.program(r"system\bash.exe");
        scratch.program(r"tools\bash.exe");
        scratch.program(r"tools\git.exe");
        assert_eq!(places.locate(Known::GitBash), None);
        let portable = scratch.program(r"portable\bin\bash.exe");
        scratch.program(r"portable\cmd\git.exe");
        places.path.push(scratch.0.join(r"portable\cmd"));
        assert_eq!(places.locate(Known::GitBash), Some(portable));
        let installed = scratch.program(r"programs\Git\bin\bash.exe");
        assert_eq!(places.locate(Known::GitBash), Some(installed));
        let registered = scratch.program(r"elsewhere\bin\bash.exe");
        places.registered_git = vec![scratch.0.join("elsewhere")];
        assert_eq!(places.locate(Known::GitBash), Some(registered));
    }

    #[test]
    fn the_shells_of_this_pc_start() {
        let found = shells();
        let of = |id: &str| found.iter().find(|shell| shell.id == id);
        assert!(of("powershell").is_some());
        let cmd = of("cmd").unwrap();
        let output = Command::new(&cmd.program)
            .args(["/d", "/c", "echo hello"])
            .output()
            .unwrap();
        assert_eq!(output.stdout, b"hello\r\n");
        if let Some(bash) = of("git-bash") {
            let output = Command::new(&bash.program)
                .args(["-c", "uname -o"])
                .output()
                .unwrap();
            assert_eq!(output.stdout, b"Msys\n");
        }
        if std::env::var_os("GITHUB_ACTIONS").is_some() {
            let ids: Vec<&str> = found.iter().map(|shell| shell.id.as_str()).collect();
            assert_eq!(ids, ["pwsh", "powershell", "cmd", "git-bash"]);
        }
    }

    #[test]
    fn registry_values_that_are_missing_give_nothing() {
        assert_eq!(
            registry_text(HKEY_LOCAL_MACHINE, r"Software\NoSuchKey-Rustle", "x"),
            None
        );
        let build = registry_text(
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            "CurrentBuild",
        );
        assert!(build.unwrap().parse::<u32>().unwrap() >= 26_100);
    }
}
