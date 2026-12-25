use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;

use crate::ShellKind;
use crate::cmd::CMD_BUILTINS;
use crate::metadata::ShellMetadata;
use crate::pathext::PathExt;
use crate::syntax::CommandWord;

pub trait PathScanner {
    /// Lists the executable file names in one `PATH` directory.
    ///
    /// # Arguments
    /// * `directory` - An absolute directory.
    ///
    /// # Returns
    /// File names, empty when the directory cannot be read.
    fn executables(&self, directory: &Path) -> Vec<String>;

    /// Looks for a file in the shell's own directory.
    ///
    /// # Arguments
    /// * `directory` - An absolute directory.
    /// * `wanted` - Tells whether a file name is the one.
    ///
    /// # Returns
    /// True when it is there, and while nobody knows what the directory holds.
    fn may_hold(&self, directory: &Path, wanted: &dyn Fn(&str) -> bool) -> bool {
        self.executables(directory).iter().any(|file| wanted(file))
    }

    /// Tells whether a path names a directory.
    ///
    /// # Arguments
    /// * `path` - The path.
    ///
    /// # Returns
    /// True for an existing directory.
    fn is_directory(&self, path: &Path) -> bool;
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandIndex {
    defined: HashSet<String>,
    executables: HashSet<String>,
    suffixes: HashSet<String>,
    auto_cd: bool,
    windows: Option<(ShellKind, PathExt)>,
}

impl CommandIndex {
    /// Collects every name the shell can run: aliases, functions, builtins, reserved words and `PATH` executables.
    ///
    /// # Arguments
    /// * `metadata` - The latest metadata from the shell.
    /// * `scanner` - Reads the `PATH` directories.
    ///
    /// # Returns
    /// The index.
    pub fn new(metadata: &ShellMetadata, scanner: &dyn PathScanner) -> Self {
        let defined = metadata
            .aliases
            .iter()
            .map(|(name, _)| name)
            .chain(&metadata.functions)
            .chain(&metadata.builtins)
            .chain(&metadata.reserved)
            .cloned()
            .collect();
        let mut seen = HashSet::new();
        let executables = metadata
            .path
            .split(':')
            .filter(|directory| directory.starts_with('/') && seen.insert(*directory))
            .flat_map(|directory| scanner.executables(Path::new(directory)))
            .map(|name| name.to_lowercase())
            .collect();
        Self {
            defined,
            executables,
            suffixes: metadata.suffix_aliases.iter().cloned().collect(),
            auto_cd: metadata.option("autocd"),
            windows: None,
        }
    }

    /// Collects every name a shell of Windows can run, in lower case but for what bash defines, the only names where case counts.
    ///
    /// # Arguments
    /// * `kind` - PowerShell, cmd, whose own commands are added, or the bash of Git.
    /// * `metadata` - The latest metadata from the shell, with a `PATH` split by `;`.
    /// * `endings` - The endings that make a file a command.
    /// * `scanner` - Lists every file of the `PATH` directories.
    ///
    /// # Returns
    /// The index, where a command file is known without its ending too, and any other one by its whole name, which opens it; cmd only does so when it has an ending.
    pub fn windows(
        kind: ShellKind,
        metadata: &ShellMetadata,
        endings: PathExt,
        scanner: &dyn PathScanner,
    ) -> Self {
        let endings = match kind {
            ShellKind::PowerShell => endings.with_powershell_scripts(),
            _ => endings,
        };
        let builtins = match kind {
            ShellKind::Cmd => CMD_BUILTINS,
            _ => &[],
        };
        let defined = metadata
            .aliases
            .iter()
            .map(|(name, _)| name.as_str())
            .chain(metadata.functions.iter().map(String::as_str))
            .chain(metadata.builtins.iter().map(String::as_str))
            .chain(metadata.reserved.iter().map(String::as_str))
            .chain(builtins.iter().copied())
            .map(|name| match kind {
                ShellKind::Bash => name.to_string(),
                _ => name.to_lowercase(),
            })
            .collect();
        let executables = search_folders(&metadata.path)
            .flat_map(|directory| scanner.executables(Path::new(directory)))
            .flat_map(|file| {
                let command = endings.command(&file).map(str::to_lowercase);
                let whole = kind != ShellKind::Cmd || file.contains('.');
                [whole.then(|| file.to_lowercase()), command]
            })
            .flatten()
            .collect();
        Self {
            defined,
            executables,
            suffixes: HashSet::new(),
            auto_cd: metadata.option("autocd"),
            windows: Some((kind, endings)),
        }
    }

    /// Tells whether the shell can run a command name without looking at the filesystem again.
    ///
    /// # Arguments
    /// * `name` - The unquoted command word.
    ///
    /// # Returns
    /// True for a defined name, a `PATH` executable (case-insensitive, as macOS volumes are), a zsh suffix alias, or what PowerShell finds by adding `Get-`.
    pub fn knows(&self, name: &str) -> bool {
        if let Some((kind, _)) = &self.windows {
            let lower = name.to_lowercase();
            let (defined, name) = match kind {
                ShellKind::Bash => (name, &lower),
                _ => (lower.as_str(), &lower),
            };
            return self.defined.contains(defined)
                || self.executables.contains(name)
                || (*kind == ShellKind::PowerShell
                    && self.defined.contains(&format!("get-{name}")));
        }
        self.defined.contains(name)
            || self.executables.contains(&name.to_lowercase())
            || name
                .rsplit_once('.')
                .is_some_and(|(stem, suffix)| !stem.is_empty() && self.suffixes.contains(suffix))
    }

    /// Finds command words the shell would not find.
    ///
    /// # Arguments
    /// * `commands` - Command words from the analysis.
    /// * `cursor` - The caret; the word it touches is being typed and is skipped.
    /// * `cwd` - The shell's directory, for `autocd`.
    /// * `scanner` - Checks directories for `autocd`.
    ///
    /// # Returns
    /// Ranges of unknown command words.
    pub fn unknown(
        &self,
        commands: &[CommandWord],
        cursor: Option<usize>,
        cwd: Option<&Path>,
        scanner: &dyn PathScanner,
    ) -> Vec<Range<usize>> {
        commands
            .iter()
            .filter(|word| cursor.is_none_or(|at| at < word.range.start || at > word.range.end))
            .filter(|word| {
                word.name
                    .as_deref()
                    .is_some_and(|name| !self.runs(name, cwd, scanner))
            })
            .map(|word| word.range.clone())
            .collect()
    }

    /// Tells whether a command name would run.
    ///
    /// # Arguments
    /// * `name` - The unquoted command word.
    /// * `cwd` - The shell's directory.
    /// * `scanner` - Checks directories for `autocd`.
    ///
    /// # Returns
    /// True for paths, known names, directories with `autocd`, which on Windows are not looked for, and in cmd the files of its own folder, or while nobody knows them.
    fn runs(&self, name: &str, cwd: Option<&Path>, scanner: &dyn PathScanner) -> bool {
        if let Some((kind, endings)) = &self.windows {
            let runs_it = |file: &str| {
                let starts = file.get(..name.len());
                starts.is_some_and(|start| start.eq_ignore_ascii_case(name))
                    && ((file.len() == name.len() && file.contains('.'))
                        || endings
                            .command(file)
                            .is_some_and(|command| command.len() == name.len()))
            };
            return name.contains(['/', '\\', ':'])
                || self.knows(name)
                || self.auto_cd
                || (*kind == ShellKind::Cmd
                    && cwd.is_some_and(|folder| scanner.may_hold(folder, &runs_it)));
        }
        name.contains('/')
            || self.knows(name)
            || (self.auto_cd
                && (name == "~" || cwd.is_some_and(|cwd| scanner.is_directory(&cwd.join(name)))))
    }
}

/// Lists the folders of a `PATH` of Windows that say where they are.
///
/// # Arguments
/// * `path` - The value, split by `;`.
///
/// # Returns
/// Each folder once, without quotes; relative ones depend on the current folder and are left out.
pub fn search_folders(path: &str) -> impl Iterator<Item = &str> {
    let mut seen = HashSet::new();
    path.split(';')
        .map(|directory| directory.trim().trim_matches('"'))
        .filter(move |directory| rooted(directory) && seen.insert(directory.to_lowercase()))
}

/// Tells whether a `PATH` entry of Windows names a folder from its root.
///
/// # Arguments
/// * `directory` - The entry.
///
/// # Returns
/// True for a drive with a folder and for a network path.
fn rooted(directory: &str) -> bool {
    let mut characters = directory.chars();
    directory.starts_with("\\\\")
        || (characters
            .next()
            .is_some_and(|drive| drive.is_ascii_alphabetic())
            && characters.next() == Some(':')
            && matches!(characters.next(), Some('\\' | '/')))
}
