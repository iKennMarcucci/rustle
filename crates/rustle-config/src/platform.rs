#[cfg(unix)]
mod system {
    use std::fs::{self, DirBuilder, OpenOptions};
    use std::io;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::path::Path;

    const FOLDER_MODE: u32 = 0o755;
    const FILE_MODE: u32 = 0o644;

    /// Creates a folder and its missing parents, readable by everyone.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    ///
    /// # Errors
    /// Returns the I/O error.
    pub fn create_folder(folder: &Path) -> io::Result<()> {
        DirBuilder::new()
            .recursive(true)
            .mode(FOLDER_MODE)
            .create(folder)
    }

    /// Makes files created with some options readable by everyone.
    ///
    /// # Arguments
    /// * `options` - The options to change.
    ///
    /// # Returns
    /// The same options.
    pub fn public_file(options: &mut OpenOptions) -> &mut OpenOptions {
        options.mode(FILE_MODE)
    }

    /// Renames a file over another one.
    ///
    /// # Arguments
    /// * `from` - The new file.
    /// * `to` - The file to replace.
    ///
    /// # Errors
    /// Returns the I/O error.
    pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }

    /// Deletes a file.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Errors
    /// Returns the I/O error.
    pub fn remove(path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }
}

#[cfg(windows)]
mod system {
    use std::fs::{self, OpenOptions};
    use std::io;
    use std::path::Path;
    use std::thread;
    use std::time::Duration;

    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ATTEMPTS: u32 = 10;
    const FIRST_PAUSE: Duration = Duration::from_millis(25);

    /// Creates a folder and its missing parents, with the access rights of the profile it is in.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    ///
    /// # Errors
    /// Returns the I/O error.
    pub fn create_folder(folder: &Path) -> io::Result<()> {
        fs::create_dir_all(folder)
    }

    /// Leaves the options as they are, because a file inherits its folder's access rights.
    ///
    /// # Arguments
    /// * `options` - The options.
    ///
    /// # Returns
    /// The same options.
    pub fn public_file(options: &mut OpenOptions) -> &mut OpenOptions {
        options
    }

    /// Renames a file over another one, again with growing pauses while a program holds either.
    ///
    /// # Arguments
    /// * `from` - The new file.
    /// * `to` - The file to replace.
    ///
    /// # Errors
    /// Returns the last I/O error.
    pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
        retry(|| fs::rename(from, to))
    }

    /// Deletes a file, again with growing pauses while a program holds it.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Errors
    /// Returns the last I/O error.
    pub fn remove(path: &Path) -> io::Result<()> {
        retry(|| fs::remove_file(path))
    }

    /// Runs an operation again, with growing pauses, while another program holds the file.
    ///
    /// # Arguments
    /// * `operation` - The operation.
    ///
    /// # Errors
    /// Returns the last I/O error.
    fn retry(operation: impl Fn() -> io::Result<()>) -> io::Result<()> {
        for attempt in 1..ATTEMPTS {
            match operation() {
                Err(error)
                    if matches!(
                        error.raw_os_error(),
                        Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
                    ) =>
                {
                    thread::sleep(FIRST_PAUSE * attempt);
                }
                result => return result,
            }
        }
        operation()
    }
}

pub use system::{create_folder, public_file, remove, rename};
