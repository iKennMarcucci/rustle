use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

const EXTENSIONS_VARIABLE: &str = "PATHEXT";
const DEFAULT_EXTENSIONS: &str = ".COM;.EXE;.BAT;.CMD";
pub const HELPER: &str = "rustle-helper.exe";

/// Creates a folder with its parents; it inherits the access rights of the profile it is in.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Errors
/// Returns the I/O error.
pub fn create_private_folder(folder: &Path) -> io::Result<()> {
    fs::create_dir_all(folder)
}

/// Creates a new file, which inherits its folder's access rights.
///
/// # Arguments
/// * `path` - The file, which must not exist.
///
/// # Returns
/// The file, open for writing.
///
/// # Errors
/// Returns the I/O error.
pub fn create_private_file(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

/// Names the command a file of a search folder gives, by its extension alone.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// Its name without an extension that `PATHEXT` lists, else `None`.
pub fn command_name(path: &Path) -> Option<String> {
    let known = std::env::var(EXTENSIONS_VARIABLE).unwrap_or_default();
    let known = if known.is_empty() {
        DEFAULT_EXTENSIONS
    } else {
        &known
    };
    command_with(path, known)
}

/// Names the command of a file for a list of extensions.
///
/// # Arguments
/// * `path` - The file.
/// * `known` - Extensions that run, such as `.EXE;.CMD`.
///
/// # Returns
/// The file's name without its extension when that is in the list.
fn command_with(path: &Path, known: &str) -> Option<String> {
    let extension = path.extension()?.to_str()?;
    let runs = known
        .split(';')
        .filter_map(|entry| entry.trim().strip_prefix('.'))
        .any(|entry| entry.eq_ignore_ascii_case(extension));
    runs.then(|| path.file_stem()?.to_str().map(str::to_string))?
}

/// Returns the small program ssh runs to ask for a password.
///
/// # Returns
/// `rustle-helper.exe` beside this program.
///
/// # Errors
/// Returns `NotFound` when it is missing.
pub fn askpass_helper() -> io::Result<PathBuf> {
    let helper = std::env::current_exe()?.with_file_name(HELPER);
    if helper.is_file() {
        Ok(helper)
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{HELPER} is missing"),
        ))
    }
}

/// Tells whether this program was started to help another one; here that is a program of its own.
///
/// # Returns
/// Always `None`.
pub fn run_as_helper() -> Option<i32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_made_and_files_are_never_replaced() {
        let root = std::env::temp_dir().join(format!("rustle-files-{}", std::process::id()));
        let folder = root.join("a").join("b");
        create_private_folder(&folder).unwrap();
        create_private_folder(&folder).unwrap();
        let file = folder.join("secreto ñ");
        create_private_file(&file).unwrap();
        assert_eq!(
            create_private_file(&file).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn commands_are_named_without_the_extensions_that_run() {
        let known = ".COM;.EXE; .CMD;;.PY";
        for (file, expected) in [
            (r"C:\tools\git.exe", Some("git")),
            (r"C:\tools\NPM.CMD", Some("NPM")),
            (r"C:\tools\python3.12.exe", Some("python3.12")),
            (r"C:\tools\run.py", Some("run")),
            (r"C:\tools\readme.txt", None),
            (r"C:\tools\git", None),
            (r"C:\tools\.exe", None),
        ] {
            assert_eq!(
                command_with(Path::new(file), known).as_deref(),
                expected,
                "{file}"
            );
        }
        assert_eq!(
            command_name(Path::new(r"C:\Windows\System32\cmd.exe")).as_deref(),
            Some("cmd")
        );
    }

    #[test]
    fn a_missing_helper_is_said_and_this_program_never_helps() {
        assert_eq!(
            askpass_helper().unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(run_as_helper(), None);
    }
}
