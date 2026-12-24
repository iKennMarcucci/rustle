use std::path::{Path, PathBuf};

use super::startup::{BASH_FILE, POWERSHELL_FILE};
use super::{bash_aliases, powershell_aliases};
use crate::book::{AliasFs, Creation, FsError, FsErrorKind, SaveError, aliases_path};
use crate::file::AliasFile;
use crate::model::{Alias, Problem};
use crate::shells::AliasShell;

const SOURCE: &str = "aliases.toml";
const GENERATED: &str = "aliases";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Managed {
    pub aliases: Vec<Alias>,
    pub outdated: Option<FsError>,
}

pub trait AliasDocument {
    /// Reads the aliases of an `aliases.toml`.
    ///
    /// # Arguments
    /// * `text` - Its text.
    ///
    /// # Returns
    /// The aliases, each name once.
    ///
    /// # Errors
    /// Returns where and why the text cannot be read.
    fn read(&self, text: &str) -> Result<Vec<Alias>, String>;

    /// Writes one alias, a new one at the end, leaving everything else as it is.
    ///
    /// # Arguments
    /// * `text` - The current text, or `None` for a new file.
    /// * `previous` - The name being replaced, or `None` for a new alias.
    /// * `alias` - The alias.
    ///
    /// # Returns
    /// The new text.
    ///
    /// # Errors
    /// Returns where and why the text cannot be read.
    fn write(
        &self,
        text: Option<&str>,
        previous: Option<&str>,
        alias: &Alias,
    ) -> Result<String, String>;

    /// Removes an alias, leaving everything else as it is, the comments above it too.
    ///
    /// # Arguments
    /// * `text` - The current text.
    /// * `name` - The alias name.
    ///
    /// # Returns
    /// The new text.
    ///
    /// # Errors
    /// Returns where and why the text cannot be read.
    fn remove(&self, text: &str, name: &str) -> Result<String, String>;
}

pub struct WindowsAliases<'a> {
    fs: &'a dyn AliasFs,
    document: &'a dyn AliasDocument,
    home: PathBuf,
    state: PathBuf,
}

impl<'a> WindowsAliases<'a> {
    /// Opens the aliases of Windows; nothing is read yet.
    ///
    /// # Arguments
    /// * `fs` - The file system.
    /// * `document` - Reads and writes `aliases.toml`.
    /// * `home` - The folder that holds the settings folder.
    /// * `state` - The folder Rustle keeps its own files in.
    ///
    /// # Returns
    /// The aliases.
    pub fn new(
        fs: &'a dyn AliasFs,
        document: &'a dyn AliasDocument,
        home: &Path,
        state: &Path,
    ) -> Self {
        Self {
            fs,
            document,
            home: home.to_path_buf(),
            state: state.to_path_buf(),
        }
    }

    /// Reads the aliases and brings the generated files up to date.
    ///
    /// # Returns
    /// The aliases, those of a Mac's `aliases.sh` the first time.
    ///
    /// # Errors
    /// Returns why `aliases.toml` could not be read or made.
    pub fn load(&self) -> Result<Managed, FsError> {
        let aliases = match self.source()? {
            Some(text) => self.read(&text)?,
            None => Vec::new(),
        };
        Ok(self.generate(aliases))
    }

    /// Adds or replaces one alias in the file as it is now.
    ///
    /// # Arguments
    /// * `previous` - The name being edited, or `None` for a new alias.
    /// * `alias` - The alias.
    ///
    /// # Returns
    /// The aliases as written.
    ///
    /// # Errors
    /// Returns the problems with the alias, or why `aliases.toml` could not be read or written.
    pub fn save(&self, previous: Option<&str>, alias: &Alias) -> Result<Managed, SaveError> {
        let text = self.source().map_err(SaveError::Fs)?;
        let current = match &text {
            Some(text) => self.read(text).map_err(SaveError::Fs)?,
            None => Vec::new(),
        };
        let mut problems = alias.shell_problems();
        let taken = current
            .iter()
            .any(|other| Some(other.name.as_str()) != previous && other.clashes_with(alias));
        if taken {
            problems.push(Problem::Duplicate);
        }
        if !problems.is_empty() {
            return Err(SaveError::Invalid(problems));
        }
        let text = self
            .document
            .write(text.as_deref(), previous, alias)
            .map_err(|message| SaveError::Fs(self.unreadable(message)))?;
        self.store(&text).map_err(SaveError::Fs)
    }

    /// Removes one alias from the file as it is now.
    ///
    /// # Arguments
    /// * `name` - The alias name.
    ///
    /// # Returns
    /// The aliases as they are afterwards.
    ///
    /// # Errors
    /// Returns why `aliases.toml` could not be read or written.
    pub fn delete(&self, name: &str) -> Result<Managed, FsError> {
        let Some(text) = self.source()? else {
            return Ok(Managed::default());
        };
        let text = self
            .document
            .remove(&text, name)
            .map_err(|message| self.unreadable(message))?;
        self.store(&text)
    }

    /// Gives the file a PowerShell loads its aliases from.
    ///
    /// # Arguments
    /// * `state` - The folder Rustle keeps its own files in.
    ///
    /// # Returns
    /// The path.
    pub fn powershell_file(state: &Path) -> PathBuf {
        state.join(GENERATED).join(POWERSHELL_FILE)
    }

    /// Gives the file Git Bash loads its aliases from.
    ///
    /// # Arguments
    /// * `state` - The folder Rustle keeps its own files in.
    ///
    /// # Returns
    /// The path.
    pub fn bash_file(state: &Path) -> PathBuf {
        state.join(GENERATED).join(BASH_FILE)
    }

    /// Gives the path of `aliases.toml`, beside the `aliases.sh` of a Mac.
    ///
    /// # Returns
    /// The path.
    fn source_path(&self) -> PathBuf {
        aliases_path(&self.home).with_file_name(SOURCE)
    }

    /// Reads `aliases.toml`, made from the `aliases.sh` of a Mac when there is none yet.
    ///
    /// # Returns
    /// The text, or `None` when there is neither.
    ///
    /// # Errors
    /// Returns why a file could not be read or written.
    fn source(&self) -> Result<Option<String>, FsError> {
        if let Some(text) = self.fs.read(&self.source_path())? {
            return Ok(Some(text));
        }
        let Some(shared) = self.fs.read(&aliases_path(&self.home))? else {
            return Ok(None);
        };
        let file = AliasFile::parse(&shared.replace("\r\n", "\n"));
        let mut text = None;
        for alias in file.aliases() {
            let alias = alias.clone().in_shells(&[AliasShell::GitBash]);
            let next = self.document.write(text.as_deref(), None, &alias);
            text = Some(next.map_err(|message| self.unreadable(message))?);
        }
        if let Some(text) = &text {
            self.fs
                .write(&self.source_path(), text, Creation::Private)?;
        }
        Ok(text)
    }

    /// Writes `aliases.toml`, then what is made from it.
    ///
    /// # Arguments
    /// * `text` - The new text.
    ///
    /// # Returns
    /// The aliases it holds.
    ///
    /// # Errors
    /// Returns why `aliases.toml` could not be written.
    fn store(&self, text: &str) -> Result<Managed, FsError> {
        let aliases = self.read(text)?;
        self.fs
            .write(&self.source_path(), text, Creation::Private)?;
        Ok(self.generate(aliases))
    }

    /// Reads the text of `aliases.toml`.
    ///
    /// # Arguments
    /// * `text` - The text.
    ///
    /// # Returns
    /// The aliases.
    ///
    /// # Errors
    /// Returns where and why it cannot be read.
    fn read(&self, text: &str) -> Result<Vec<Alias>, FsError> {
        self.document
            .read(text)
            .map_err(|message| self.unreadable(message))
    }

    /// Writes the files of PowerShell and Git Bash when they would change; a file that nobody needed yet is not created.
    ///
    /// # Arguments
    /// * `aliases` - The aliases.
    ///
    /// # Returns
    /// The aliases, with why a shell still has the old ones when its file could not be written.
    fn generate(&self, aliases: Vec<Alias>) -> Managed {
        let files = [
            (
                Self::powershell_file(&self.state),
                powershell_aliases(&aliases),
            ),
            (Self::bash_file(&self.state), bash_aliases(&aliases)),
        ];
        let mut outdated = None;
        for (path, text) in files {
            let needed = match self.fs.read(&path) {
                Ok(Some(current)) => current != text,
                Ok(None) => !aliases.is_empty(),
                Err(_) => true,
            };
            if needed && let Err(error) = self.fs.write(&path, &text, Creation::Private) {
                outdated.get_or_insert(error);
            }
        }
        Managed { aliases, outdated }
    }

    /// Names `aliases.toml` in an error about its text.
    ///
    /// # Arguments
    /// * `message` - Where and why it cannot be read.
    ///
    /// # Returns
    /// The error.
    fn unreadable(&self, message: String) -> FsError {
        FsError {
            path: self.source_path(),
            kind: FsErrorKind::NotText,
            message,
        }
    }
}
