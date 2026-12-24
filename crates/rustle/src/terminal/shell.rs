use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use gpui::App;
use rustle_core::platform::Platform;
use rustle_core::shell::{NONCE_BYTES, encode_hex};
use rustle_shell::{INTEGRATION_FILES, ShellCatalog, ShellKind, ShellProfile, parse_history};

use crate::platform::{create_private_file, create_private_folder, random_bytes, shells};
use crate::settings::SettingsCenter;

const SHELL_DIR: &str = "shell";
const RUN_DIR: &str = "run";
const HISTORY_TAIL: u64 = 4 * 1024 * 1024;
const TITLE_SEPARATOR: &str = " - ";
const POWERSHELL_FOR_TESTS: [&str; 4] = [
    "-NoProfile",
    "-NoExit",
    "-Command",
    "Set-PSReadLineOption -HistorySaveStyle SaveNothing",
];

/// Finds the shells a session can run and the one the settings prefer.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// The shells installed now.
pub fn shell_catalog(cx: &App) -> ShellCatalog {
    let preferred = cx
        .try_global::<SettingsCenter>()
        .map(|center| center.settings().shell.default.clone())
        .unwrap_or_default();
    ShellCatalog::new(shells(), &preferred)
}

/// Lists what tells programs that they run inside Rustle.
///
/// # Arguments
/// * `platform` - The system.
/// * `folder` - The folder the shell starts in.
///
/// # Returns
/// Names and values.
pub fn terminal_variables(platform: Platform, folder: &Path) -> Vec<(String, String)> {
    let place = match platform {
        Platform::MacOs => ("PWD", folder.to_string_lossy().into_owned()),
        Platform::Windows => ("CHERE_INVOKING", "1".to_string()),
    };
    [
        ("TERM", "xterm-256color".to_string()),
        ("COLORTERM", "truecolor".to_string()),
        ("TERM_PROGRAM", "Rustle".to_string()),
        ("TERM_PROGRAM_VERSION", crate::version::VERSION.to_string()),
        place,
    ]
    .map(|(name, value)| (name.to_string(), value))
    .into()
}

/// Keeps a shell away from the user's own startup files and history, as tests on a real PC ask with `RUSTLE_TEST_SHELL=1`.
///
/// # Arguments
/// * `shell` - The shell, whose arguments change.
/// * `variables` - Its variables, which may get another home folder.
/// * `home` - A folder of the test for shells that keep their files there.
pub fn shield_user_files(
    shell: &mut ShellProfile,
    variables: &mut Vec<(String, String)>,
    home: &Path,
) {
    match shell.id.as_str() {
        "pwsh" | "powershell" => shell.args.extend(POWERSHELL_FOR_TESTS.map(str::to_string)),
        "cmd" => shell.args.push("/d".to_string()),
        _ => variables.push(("HOME".to_string(), home.to_string_lossy().into_owned())),
    }
}

/// Says a title the way people know the shell, since Windows shells use the path of their own program.
///
/// # Arguments
/// * `title` - The title a program set.
/// * `shell` - The pane's shell.
///
/// # Returns
/// The title, with the shell's name in place of such a path.
pub fn readable_title(title: &str, shell: &ShellProfile) -> String {
    let (program, rest) = match title.split_once(TITLE_SEPARATOR) {
        Some((program, rest)) => (program, Some(rest)),
        None => (title, None),
    };
    let own = shell.program.to_string_lossy();
    let own = own.rsplit('\\').next().unwrap_or_default();
    let is_own = program
        .rsplit_once('\\')
        .is_some_and(|(_, name)| name.eq_ignore_ascii_case(own));
    match rest {
        _ if !is_own => title.to_string(),
        Some(rest) => format!("{}{TITLE_SEPARATOR}{rest}", shell.name),
        None => shell.name.clone(),
    }
}

/// Writes the shell integration scripts under the state root, replacing only those that changed.
///
/// # Arguments
/// * `root` - The state root.
///
/// # Returns
/// The folder holding the scripts.
///
/// # Errors
/// Returns the I/O error when a folder or file cannot be written.
pub fn install_integration(root: &Path) -> io::Result<PathBuf> {
    let folder = root.join(SHELL_DIR);
    for file in INTEGRATION_FILES {
        let path = folder.join(file.path);
        if fs::read(&path).is_ok_and(|current| current == file.contents.as_bytes()) {
            continue;
        }
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("integration file has no folder"))?;
        fs::create_dir_all(parent)?;
        let mut temporary = path.clone().into_os_string();
        temporary.push(".tmp");
        fs::write(&temporary, file.contents)?;
        fs::rename(&temporary, &path)?;
    }
    Ok(folder)
}

/// Reads a fresh marker nonce from the system random source.
///
/// # Returns
/// 32 lowercase hex characters.
///
/// # Errors
/// Returns the I/O error when the source cannot be read.
pub fn nonce() -> io::Result<String> {
    random_bytes::<NONCE_BYTES>().map(|bytes| encode_hex(&bytes))
}

/// Saves a long submission where only the user can read it, for the shell to run and delete.
///
/// # Arguments
/// * `root` - The state root.
/// * `text` - The submitted text.
///
/// # Returns
/// The path of the new private file inside the private run folder.
///
/// # Errors
/// Returns the I/O error when the folder or the file cannot be written.
pub fn write_run_file(root: &Path, text: &str) -> io::Result<PathBuf> {
    let folder = root.join(RUN_DIR);
    create_private_folder(&folder)?;
    let path = folder.join(nonce()?);
    create_private_file(&path)?.write_all(text.as_bytes())?;
    Ok(path)
}

/// Reads the commands in the newest part of a shell's history file, never writing to it.
///
/// # Arguments
/// * `kind` - The shell that writes the file.
/// * `path` - The file named by the shell's `HISTFILE`.
///
/// # Returns
/// The commands, oldest first; empty when the file is missing, unreadable or not a regular file.
pub fn read_history(kind: ShellKind, path: &Path) -> Vec<String> {
    if !fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return Vec::new();
    }
    let Ok(mut file) = fs::File::open(path) else {
        return Vec::new();
    };
    let length = file.metadata().map_or(0, |metadata| metadata.len());
    let start = length.saturating_sub(HISTORY_TAIL);
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err()
        || file.take(HISTORY_TAIL).read_to_end(&mut bytes).is_err()
    {
        return Vec::new();
    }
    let tail = if start > 0 {
        entry_boundary(&bytes)
    } else {
        &bytes[..]
    };
    parse_history(kind, tail)
}

/// Skips to the first entry that starts inside a cut-off history tail.
///
/// # Arguments
/// * `bytes` - The tail, which may start in the middle of an entry.
///
/// # Returns
/// The bytes after the first line break that does not continue a line.
fn entry_boundary(bytes: &[u8]) -> &[u8] {
    bytes
        .windows(2)
        .position(|pair| pair[1] == b'\n' && pair[0] != b'\\')
        .map_or(&[], |index| &bytes[index + 2..])
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod unix_tests;

    use super::*;

    fn windows_shell(id: &str, name: &str, program: &str) -> ShellProfile {
        ShellProfile {
            id: id.to_string(),
            kind: ShellKind::Other,
            program: PathBuf::from(program),
            args: vec!["-NoLogo".to_string()],
            name: name.to_string(),
        }
    }

    #[test]
    fn a_shells_own_path_never_shows_as_a_title() {
        let cmd = windows_shell("cmd", "Command Prompt", r"C:\Windows\System32\cmd.exe");
        for (title, shown) in [
            (r"C:\WINDOWS\system32\CMD.EXE", "Command Prompt"),
            (
                r"C:\WINDOWS\system32\cmd.exe - ping localhost",
                "Command Prompt - ping localhost",
            ),
            (r"C:\tools\vim.exe", r"C:\tools\vim.exe"),
            ("cmd.exe", "cmd.exe"),
            ("my build - step 2", "my build - step 2"),
        ] {
            assert_eq!(readable_title(title, &cmd), shown);
        }
        let zsh = ShellProfile::login(PathBuf::from("/bin/zsh"));
        assert_eq!(readable_title("/bin/zsh - x", &zsh), "/bin/zsh - x");
    }

    #[test]
    fn each_system_tells_programs_where_they_start_in_its_own_way() {
        let named = |platform| -> Vec<String> {
            terminal_variables(platform, Path::new("/tmp"))
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        };
        assert!(named(Platform::MacOs).contains(&"PWD".to_string()));
        assert!(!named(Platform::Windows).contains(&"PWD".to_string()));
        assert!(named(Platform::Windows).contains(&"CHERE_INVOKING".to_string()));
    }

    #[test]
    fn tests_on_a_real_pc_leave_the_users_shell_files_alone() {
        let home = Path::new("isolated");
        let shielded = |id: &str| {
            let mut shell = windows_shell(id, id, "x");
            let mut variables = Vec::new();
            shield_user_files(&mut shell, &mut variables, home);
            (shell.args, variables)
        };
        for id in ["pwsh", "powershell"] {
            let (args, variables) = shielded(id);
            assert_eq!(args[..2], ["-NoLogo", "-NoProfile"]);
            assert!(args.last().unwrap().ends_with("SaveNothing"));
            assert!(variables.is_empty());
        }
        assert_eq!(shielded("cmd").0, ["-NoLogo", "/d"]);
        let (args, variables) = shielded("git-bash");
        assert_eq!(args, ["-NoLogo"]);
        assert_eq!(variables, [("HOME".to_string(), "isolated".to_string())]);
    }

    #[test]
    fn integration_files_are_written_once_and_nonces_differ() {
        let root = std::env::temp_dir().join(format!("rustle-install-{}", std::process::id()));
        let folder = install_integration(&root).unwrap();
        for file in INTEGRATION_FILES {
            assert_eq!(
                fs::read_to_string(folder.join(file.path)).unwrap(),
                file.contents
            );
        }
        let zshenv = folder.join(INTEGRATION_FILES[0].path);
        let written = fs::metadata(&zshenv).unwrap().modified().unwrap();
        install_integration(&root).unwrap();
        assert_eq!(fs::metadata(&zshenv).unwrap().modified().unwrap(), written);
        let first = nonce().unwrap();
        assert_eq!(first.len(), NONCE_BYTES * 2);
        assert_ne!(first, nonce().unwrap());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn history_tails_start_on_an_entry_and_odd_files_read_empty() {
        let root = std::env::temp_dir().join(format!("rustle-history-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let small = root.join("small");
        fs::write(&small, ": 1:0;ls\nfor a\\\ndone\n").unwrap();
        assert_eq!(
            read_history(ShellKind::Zsh, &small),
            vec!["ls", "for a\ndone"]
        );
        assert_eq!(
            entry_boundary(b"art of one\\\nstill one\nnext\n"),
            b"next\n"
        );
        assert_eq!(entry_boundary(b"no break"), b"");
        let large = root.join("large");
        let line = "echo 0123456789\n";
        let count = usize::try_from(HISTORY_TAIL).unwrap() / line.len() + 10;
        fs::write(&large, format!("first\n{}last\n", line.repeat(count))).unwrap();
        let entries = read_history(ShellKind::Bash, &large);
        assert_eq!(entries.last().map(String::as_str), Some("last"));
        assert!(!entries.iter().any(|entry| entry == "first"));
        assert!(
            entries
                .iter()
                .all(|entry| entry == "echo 0123456789" || entry == "last")
        );
        assert!(read_history(ShellKind::Bash, &root).is_empty());
        assert!(read_history(ShellKind::Bash, &root.join("missing")).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }
}
