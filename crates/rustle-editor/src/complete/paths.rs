use std::path::{Component, Path, PathBuf};

use rustle_core::path_style::{from_git_bash, is_absolute, join};
use rustle_core::platform::Platform;
use rustle_shell::ShellKind;

use super::windows::{
    Expanded, Target, literal_path, needs_quotes, with_powershell_variables, with_variables,
};
use super::{Request, Scene, Sources};

const HOME_VARIABLES: [&str; 2] = ["$HOME/", "${HOME}/"];
const HOME: &str = "~\\";
const TEMPORARY: &str = "/tmp";
const TEMPORARY_VARIABLE: &str = "TEMP";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    Typed,
    Path(String),
    Raw(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place<'a> {
    pub typed: String,
    pub prefix: &'a str,
    pub folder: Option<PathBuf>,
    pub separator: &'static str,
    pub written: Written,
}

/// Tells whether a character separates folders for a shell.
///
/// # Arguments
/// * `kind` - The shell family.
/// * `character` - The character.
///
/// # Returns
/// True for `/`, and for `\` where it does not escape.
fn separates(kind: ShellKind, character: char) -> bool {
    character == '/'
        || (character == '\\' && matches!(kind, ShellKind::PowerShell | ShellKind::Cmd))
}

/// Tells whether a word is a drive alone, as in `D:`.
///
/// # Arguments
/// * `kind` - The shell family.
/// * `word` - The typed word.
///
/// # Returns
/// True in PowerShell and cmd, whose files are then those of its root.
fn is_drive(kind: ShellKind, word: &str) -> bool {
    matches!(kind, ShellKind::PowerShell | ShellKind::Cmd)
        && word.len() == 2
        && is_absolute(Platform::Windows, &format!("{word}\\"))
}

/// Tells whether a typed word is plainly a path.
///
/// # Arguments
/// * `kind` - The shell family.
/// * `word` - The typed word.
///
/// # Returns
/// True when it names a folder; in cmd a word that starts with `/` is an option.
pub fn is_path(kind: ShellKind, word: &str) -> bool {
    word.contains(|character| separates(kind, character))
        && !(kind == ShellKind::Cmd && word.starts_with('/'))
}

impl<'a> Place<'a> {
    /// Splits a typed path into the folder to list and the name that goes on, and picks how a suggestion is written.
    ///
    /// # Arguments
    /// * `scene` - The shell, its folders and the word as typed.
    /// * `query` - The word without its quotes.
    ///
    /// # Returns
    /// The place; its folder is `None` when no folder of a disk is meant.
    pub fn new(scene: &Scene<'_>, query: &'a str) -> Self {
        let kind = scene.kind;
        let at = query
            .rfind(|character| separates(kind, character))
            .map_or(0, |at| at + 1);
        let (typed, prefix) = if is_drive(kind, query) {
            (format!("{query}\\"), "")
        } else {
            (query[..at].to_string(), &query[at..])
        };
        let (meant, written) = scene.read(&typed);
        let folder = meant.and_then(|meant| resolve(kind, &meant, scene.request, scene.sources));
        let separator = match kind {
            ShellKind::PowerShell if !typed.ends_with('/') => "\\",
            ShellKind::Cmd => "\\",
            _ => "/",
        };
        Self {
            typed,
            prefix,
            folder,
            separator,
            written,
        }
    }
}

impl Scene<'_> {
    /// Replaces the variables of a typed folder and picks how it goes back into the line.
    ///
    /// # Arguments
    /// * `typed` - The folder without quotes, with its last separator.
    ///
    /// # Returns
    /// The folder the shell will see, `None` with a variable nobody knows here, and what a suggestion starts with.
    pub(super) fn read(&self, typed: &str) -> (Option<String>, Written) {
        let home = self.request.home.to_string_lossy();
        let kept = self
            .raw
            .rfind(|character| separates(self.kind, character))
            .map_or("", |at| &self.raw[..=at]);
        let value = |name: &str| self.sources.variable(name);
        match self.kind {
            ShellKind::Cmd => {
                let meant = with_variables(typed, &value);
                let folder = backslashes(typed);
                let written = if meant == typed {
                    Written::Path(folder)
                } else if kept.starts_with('"') || needs_quotes(&meant) {
                    Written::Raw(format!("\"{folder}"))
                } else {
                    Written::Raw(folder)
                };
                (Some(meant), written)
            }
            ShellKind::PowerShell => match with_powershell_variables(kept, &home, &value) {
                Expanded::Known(meant) => {
                    let meant = match self.wildcards {
                        true => literal_path(&meant),
                        false => meant,
                    };
                    (Some(meant), Written::Raw(single(kept).to_string()))
                }
                Expanded::Unknown => (None, Written::Typed),
                Expanded::Plain => {
                    let written = match typed.strip_prefix(['~']) {
                        Some(rest)
                            if self.target == Target::Program && rest.starts_with(['/', '\\']) =>
                        {
                            Written::Path(join(Platform::Windows, &home, &rest[1..]))
                        }
                        _ if single(typed) != typed => Written::Path(single(typed).to_string()),
                        _ => Written::Typed,
                    };
                    (Some(typed.to_string()), written)
                }
            },
            _ => {
                let bare = kept.strip_prefix('"').unwrap_or(kept);
                match HOME_VARIABLES
                    .iter()
                    .find_map(|name| bare.starts_with(name).then(|| &typed[name.len()..]))
                {
                    Some(rest) => (
                        Some(format!("{home}/{rest}")),
                        Written::Raw(kept.to_string()),
                    ),
                    None => (Some(typed.to_string()), Written::Typed),
                }
            }
        }
    }
}

/// Undoes a last `\` that was doubled for a program.
///
/// # Arguments
/// * `folder` - The folder, with its last separator.
///
/// # Returns
/// The folder with one; the two that start a server stay.
fn single(folder: &str) -> &str {
    match folder.strip_suffix("\\\\") {
        Some(before) if !before.is_empty() => &folder[..before.len() + 1],
        _ => folder,
    }
}

/// Writes a path the way cmd reads it for its own commands, which take `/` for an option.
///
/// # Arguments
/// * `path` - The path.
///
/// # Returns
/// The path with one `\` between its names; the two of a server stay.
fn backslashes(path: &str) -> String {
    let path = path.replace('/', "\\");
    let mut out = String::with_capacity(path.len());
    for (at, character) in path.char_indices() {
        if character != '\\' || at <= 1 || !out.ends_with('\\') {
            out.push(character);
        }
    }
    out
}

/// Finds the folder a typed path names.
///
/// # Arguments
/// * `kind` - The shell family.
/// * `typed` - The folder as the shell sees it, with its last separator; empty for the current one.
/// * `request` - The pane's folders.
/// * `sources` - Tells where Git Bash keeps its own files.
///
/// # Returns
/// The folder to list, or `None` when the path is not one of a disk.
fn resolve(
    kind: ShellKind,
    typed: &str,
    request: &Request<'_>,
    sources: &dyn Sources,
) -> Option<PathBuf> {
    match (kind, sources.git_bash_root()) {
        (ShellKind::PowerShell | ShellKind::Cmd, _) => on_windows(kind, typed, request),
        (_, Some(root)) => {
            let temporary = typed
                .strip_prefix(TEMPORARY)
                .filter(|rest| rest.starts_with('/'))
                .and_then(|rest| Some(format!("{}{rest}", sources.variable(TEMPORARY_VARIABLE)?)));
            let native = temporary.unwrap_or_else(|| from_git_bash(typed, root));
            on_windows(kind, &native, request)
        }
        (_, None) => Some(on_unix(typed, request)),
    }
}

/// Finds the folder a path of Windows names, without asking the disk.
///
/// # Arguments
/// * `kind` - The shell family; cmd does not know `~`.
/// * `typed` - The path.
/// * `request` - The pane's folders.
///
/// # Returns
/// The folder, or `None` for a provider of PowerShell, a server without a share, and a relative path while the shell is in no folder of a disk.
fn on_windows(kind: ShellKind, typed: &str, request: &Request<'_>) -> Option<PathBuf> {
    let (cwd, home) = (request.cwd.to_str()?, request.home.to_str()?);
    let typed = typed.replace('/', "\\");
    let path = if let Some(rest) = typed.strip_prefix(HOME).filter(|_| kind != ShellKind::Cmd) {
        join(Platform::Windows, home, rest)
    } else if is_absolute(Platform::Windows, &typed) {
        typed
    } else if let Some(rest) = typed.strip_prefix('\\') {
        let drive = cwd.get(..2).filter(|drive| is_drive(kind, drive))?;
        format!("{drive}\\{rest}")
    } else if cwd.is_empty() || typed.contains(':') {
        return None;
    } else {
        let names: Vec<&str> = typed.split('\\').filter(|name| *name != ".").collect();
        join(Platform::Windows, cwd, &names.join("\\"))
    };
    let server = path.strip_prefix("\\\\");
    if server.is_some_and(|rest| rest.split('\\').filter(|part| !part.is_empty()).count() < 2) {
        return None;
    }
    let trimmed = path.trim_end_matches('\\');
    Some(if trimmed.ends_with(':') {
        PathBuf::from(format!("{trimmed}\\"))
    } else {
        PathBuf::from(trimmed)
    })
}

/// Finds the folder a path of macOS names.
///
/// # Arguments
/// * `typed` - The path, up to and including the last `/`.
/// * `request` - The pane's folders.
///
/// # Returns
/// The absolute folder to list.
fn on_unix(typed: &str, request: &Request<'_>) -> PathBuf {
    if typed.is_empty() {
        return request.cwd.to_path_buf();
    }
    if typed.trim_matches('/').is_empty() {
        return PathBuf::from("/");
    }
    let trimmed = typed.trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return request.home.join(rest);
    }
    if trimmed == "~" {
        return request.home.to_path_buf();
    }
    request
        .cwd
        .join(Path::new(trimmed))
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect()
}
