use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

const PRIVATE_FOLDER: u32 = 0o700;
const PRIVATE_FILE: u32 = 0o600;
const EXECUTABLE_BITS: u32 = 0o111;

/// Creates a folder only this user can enter, with its parents, and closes it to others when it already exists.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Errors
/// Returns the I/O error.
pub fn create_private_folder(folder: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(PRIVATE_FOLDER)
        .create(folder)?;
    fs::set_permissions(folder, Permissions::from_mode(PRIVATE_FOLDER))
}

/// Creates a new file only this user can read or write.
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
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(PRIVATE_FILE)
        .open(path)
}

/// Names the command a file of a `PATH` folder gives, following symbolic links.
///
/// # Arguments
/// * `path` - The file.
///
/// # Returns
/// Its file name when it has an execute bit, else `None`.
pub fn command_name(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    let runs = metadata.is_file() && metadata.permissions().mode() & EXECUTABLE_BITS != 0;
    runs.then(|| path.file_name()?.to_str().map(str::to_string))?
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn an_open_folder_is_closed_and_files_are_never_replaced() {
        let folder = std::env::temp_dir().join(format!("rustle-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        fs::set_permissions(&folder, Permissions::from_mode(0o755)).unwrap();
        create_private_folder(&folder).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&folder), PRIVATE_FOLDER);
        let file = folder.join("secret");
        create_private_file(&file).unwrap();
        assert_eq!(mode(&file), PRIVATE_FILE);
        let again = create_private_file(&file).unwrap_err();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(command_name(&file), None);
        assert_eq!(command_name(&folder), None);
        fs::set_permissions(&file, Permissions::from_mode(0o700)).unwrap();
        assert_eq!(command_name(&file).as_deref(), Some("secret"));
        assert_eq!(command_name(&folder.join("missing")), None);
        fs::remove_dir_all(&folder).unwrap();
    }
}
