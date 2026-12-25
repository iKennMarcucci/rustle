use std::collections::BTreeMap;
use std::path::Path;

use rustle_shell::{PathExt, PathScanner, ShellKind, ShellMetadata, search_folders};

use super::Kind;

const WINDOWS_POWERSHELL: &str = "5.";
const SCRIPTS: [&str; 3] = ["sh", "cmd", "bat"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEntry {
    pub name: String,
    pub kind: Kind,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    endings: Option<PathExt>,
    loses_last_backslash: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Commands {
    entries: Vec<CommandEntry>,
    rules: Rules,
}

impl Commands {
    /// Collects the names the shell can run, keeping the kind the shell would pick first.
    ///
    /// # Arguments
    /// * `metadata` - The latest metadata from the shell.
    /// * `scanner` - Lists the `PATH` directories.
    ///
    /// # Returns
    /// Aliases (with their value as detail), functions, builtins, reserved words and executables, sorted by name.
    pub fn new(metadata: &ShellMetadata, scanner: &dyn PathScanner) -> Self {
        let mut found: BTreeMap<String, (Kind, Option<String>)> = BTreeMap::new();
        let mut seen = std::collections::HashSet::new();
        for directory in metadata.path.split(':') {
            if !directory.starts_with('/') || !seen.insert(directory) {
                continue;
            }
            for name in scanner.executables(Path::new(directory)) {
                found.entry(name).or_insert((Kind::Command, None));
            }
        }
        for (name, kind, detail) in defined(metadata) {
            found.insert(name.clone(), (kind, detail.cloned()));
        }
        Self {
            entries: found
                .into_iter()
                .map(|(name, (kind, detail))| CommandEntry { name, kind, detail })
                .collect(),
            rules: Rules::default(),
        }
    }

    /// Collects the names a shell of Windows can run, each once whatever its case.
    ///
    /// # Arguments
    /// * `kind` - PowerShell, cmd or the bash of Git.
    /// * `metadata` - The latest metadata from the shell, with a `PATH` split by `;`.
    /// * `endings` - The endings that make a file a command.
    /// * `scanner` - Lists every file of the `PATH` directories.
    ///
    /// # Returns
    /// The names the shell reported and the programs without their endings, and for bash the scripts, sorted by name.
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
        let mut found: BTreeMap<String, CommandEntry> = BTreeMap::new();
        for directory in search_folders(&metadata.path) {
            for file in scanner.executables(Path::new(directory)) {
                let script = kind == ShellKind::Bash && is_script(&file);
                if let Some(name) = endings.command(&file).or(script.then_some(&file)) {
                    found
                        .entry(name.to_lowercase())
                        .or_insert_with(|| CommandEntry {
                            name: name.to_string(),
                            kind: Kind::Command,
                            detail: None,
                        });
                }
            }
        }
        for (name, kind, detail) in defined(metadata) {
            let entry = CommandEntry {
                name: name.clone(),
                kind,
                detail: detail.cloned(),
            };
            found.insert(name.to_lowercase(), entry);
        }
        let old = metadata.version.starts_with(WINDOWS_POWERSHELL);
        Self::from_entries(found.into_values().collect()).with_rules(Rules {
            endings: Some(endings),
            loses_last_backslash: kind == ShellKind::PowerShell && old,
        })
    }

    /// Builds a set from explicit entries.
    ///
    /// # Arguments
    /// * `entries` - Names with their kind and detail.
    ///
    /// # Returns
    /// The set, sorted by name with later duplicates dropped.
    pub fn from_entries(mut entries: Vec<CommandEntry>) -> Self {
        entries.sort_by(|left, right| left.name.cmp(&right.name));
        entries.dedup_by(|later, earlier| later.name == earlier.name);
        Self {
            entries,
            rules: Rules::default(),
        }
    }

    /// Returns what the shell does with files and arguments.
    ///
    /// # Returns
    /// The rules.
    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    /// Gives the names the rules of a shell.
    ///
    /// # Arguments
    /// * `rules` - The rules.
    ///
    /// # Returns
    /// The set.
    pub fn with_rules(self, rules: Rules) -> Self {
        Self { rules, ..self }
    }

    /// Tells whether a program gets a last `\` wrongly, together with what follows, when the argument has a blank.
    ///
    /// # Returns
    /// True for Windows PowerShell.
    pub fn loses_last_backslash(&self) -> bool {
        self.rules.loses_last_backslash
    }

    /// Tells whether a file is one the shell runs.
    ///
    /// # Arguments
    /// * `file` - The file name.
    ///
    /// # Returns
    /// True on Windows for an ending of `PATHEXT`.
    pub fn runs(&self, file: &str) -> bool {
        self.rules
            .endings
            .as_ref()
            .is_some_and(|endings| endings.command(file).is_some())
    }

    /// Finds a name, whatever its case.
    ///
    /// # Arguments
    /// * `name` - The name.
    ///
    /// # Returns
    /// The entry, or `None` for a name the shell did not report.
    pub fn named(&self, name: &str) -> Option<&CommandEntry> {
        self.entries
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case(name))
    }

    /// Returns every entry in name order.
    ///
    /// # Returns
    /// The entries.
    pub fn entries(&self) -> &[CommandEntry] {
        &self.entries
    }

    /// Tells how many names the set holds.
    ///
    /// # Returns
    /// The count.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Tells whether the set is empty.
    ///
    /// # Returns
    /// True before the shell reported anything.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Tells from its name whether bash may run a file as a script.
///
/// # Arguments
/// * `file` - The file name.
///
/// # Returns
/// True for a name without an ending, and for the endings of scripts of both systems.
fn is_script(file: &str) -> bool {
    match file.rsplit_once('.') {
        Some((_, ending)) => SCRIPTS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(ending)),
        None => true,
    }
}

/// Lists the names the shell reported, the one it picks last at the end.
///
/// # Arguments
/// * `metadata` - The latest metadata from the shell.
///
/// # Returns
/// Reserved words, builtins, functions and aliases, these with their value.
fn defined(metadata: &ShellMetadata) -> impl Iterator<Item = (&String, Kind, Option<&String>)> {
    let named = [
        (Kind::Keyword, &metadata.reserved),
        (Kind::Builtin, &metadata.builtins),
        (Kind::Function, &metadata.functions),
    ];
    named
        .into_iter()
        .flat_map(|(kind, names)| names.iter().map(move |name| (name, kind, None)))
        .chain(
            metadata
                .aliases
                .iter()
                .map(|(name, value)| (name, Kind::Alias, Some(value))),
        )
}
