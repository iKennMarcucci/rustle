use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use rustle_pty::own_environment;

use crate::util::{XResult, io_context, run};

const HOST: &str = "conpty";
pub const TOOL: &str = "say.exe";

pub struct Kit {
    root: PathBuf,
}

impl Kit {
    /// Puts a copy of this program in a folder of its own, beside a copy of Rustle's console host.
    ///
    /// # Arguments
    /// * `program` - The copy of Rustle that is measured.
    ///
    /// # Returns
    /// The folder, removed when dropped.
    ///
    /// # Errors
    /// Returns an error when a file cannot be copied.
    pub fn unpack(program: &Path) -> XResult<Self> {
        let root = std::env::temp_dir().join(format!("rustle-speed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).map_err(io_context("create the folder of the suite"))?;
        let kit = Self { root };
        let own = std::env::current_exe().map_err(io_context("find this program"))?;
        fs::copy(own, kit.file(TOOL)).map_err(io_context("copy this program"))?;
        copy_folder(&program.with_file_name(HOST), &kit.file(HOST))
            .map_err(io_context("copy the console host"))?;
        Ok(kit)
    }

    /// Returns the folder.
    ///
    /// # Returns
    /// Its path.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Names a file of the folder.
    ///
    /// # Arguments
    /// * `name` - The file's name.
    ///
    /// # Returns
    /// Its path.
    pub fn file(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// Prepares the copy of this program to run one of the suite's inner programs.
    ///
    /// # Arguments
    /// * `args` - The inner program and its arguments.
    ///
    /// # Returns
    /// The command, with the environment that Rustle would give.
    pub fn tool(&self, args: &[&str]) -> Command {
        let mut command = Command::new(self.file(TOOL));
        command.env_clear().envs(own_environment());
        command.args(["pc", "inside"]).args(args);
        command.current_dir(&self.root);
        command
    }
}

impl Kit {
    /// Runs something on Rustle's console host with nothing behind it.
    ///
    /// # Arguments
    /// * `size` - Columns and rows, such as `80x24`.
    /// * `notes` - The file for its times.
    /// * `program` - What to run, as `bare` takes it.
    ///
    /// # Errors
    /// Returns an error when it fails.
    pub fn on_bare_host(&self, size: &str, notes: &str, program: &[&str]) -> XResult<()> {
        let (columns, rows) = size.split_once('x').ok_or("a size without rows")?;
        let own = ["bare", notes, columns, rows];
        run(&mut self.tool(&[&own, program].concat()))
    }
}

impl Drop for Kit {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Copies a folder with everything in it.
///
/// # Arguments
/// * `from` - The folder.
/// * `to` - Where the copy goes.
///
/// # Errors
/// Returns the I/O error.
fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let place = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &place)?;
        } else {
            fs::copy(entry.path(), place)?;
        }
    }
    Ok(())
}
