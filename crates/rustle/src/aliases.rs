use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use gpui::{App, Global};
use rustle_alias::{
    Alias, AliasFile, AliasFs, AliasShell, FsError, Managed, RcShell, RcState, RcStatus, RcTarget,
    Refusal, StartupFs, WindowsAliases, aliases_of, aliases_path, load, rc_status, rc_targets,
    same_name, startup_status, startup_targets,
};
use rustle_config::TomlAliases;
use rustle_core::dirs::AppDirs;
use rustle_core::i18n::Text;
use rustle_core::platform::Platform;
use rustle_editor::complete::{CommandEntry, Commands, Kind};
use rustle_shell::{ShellKind, ShellMetadata, ShellProfile};
use rustle_store::FileAliasFs;

use crate::platform::{PLATFORM, app_dirs, login_shell};

static TURN: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BookError {
    Unread(FsError),
    Outdated(FsError),
}

#[derive(Debug, Clone, Default)]
pub struct AliasBook {
    aliases: Arc<[Alias]>,
    error: Option<BookError>,
}

impl Global for AliasBook {}

impl AliasBook {
    /// Returns the aliases Rustle manages, as last read from the alias file.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The aliases, empty before the first read.
    pub fn aliases(cx: &App) -> Arc<[Alias]> {
        cx.try_global::<Self>()
            .map(|book| Arc::clone(&book.aliases))
            .unwrap_or_default()
    }

    /// Returns the aliases Rustle gives a shell.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `shell` - The shell of a session.
    ///
    /// # Returns
    /// Every alias on macOS, those marked for the shell on Windows.
    pub fn aliases_in(cx: &App, shell: &ShellProfile) -> Arc<[Alias]> {
        aliases_of(&Self::aliases(cx), alias_shell(shell)).into()
    }

    /// Returns what went wrong with the alias files the last time.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// Why the aliases could not be read or did not reach a shell, or `None` when all went well.
    pub fn error(cx: &App) -> Option<BookError> {
        cx.try_global::<Self>().and_then(|book| book.error.clone())
    }

    /// Replaces the snapshot with what a read or a write found, which makes every pane rebuild its index.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `managed` - The aliases now in the file.
    pub fn set(cx: &mut App, managed: Managed) {
        let outdated = managed.outdated.map(BookError::Outdated);
        Self::store(cx, Some(managed.aliases), outdated);
    }

    /// Stores a snapshot when it differs from the current one.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `aliases` - The new aliases, or `None` to keep the current ones.
    /// * `error` - What went wrong, if anything.
    fn store(cx: &mut App, aliases: Option<Vec<Alias>>, error: Option<BookError>) {
        let current = cx.try_global::<Self>().cloned().unwrap_or_default();
        let aliases: Arc<[Alias]> = match aliases {
            Some(aliases) => aliases.into(),
            None => current.aliases,
        };
        let book = Self { aliases, error };
        if cx
            .try_global::<Self>()
            .is_some_and(|current| *current.aliases == *book.aliases && current.error == book.error)
        {
            return;
        }
        cx.set_global(book);
    }

    /// Rereads the alias file off the main thread; an unreadable file keeps the last snapshot.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn reload(cx: &mut App) {
        let dirs = app_dirs();
        cx.spawn(async move |cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { read_aliases(&dirs) })
                .await;
            cx.update(|cx| match loaded {
                Ok(managed) => Self::set(cx, managed),
                Err(error) => Self::store(cx, None, Some(BookError::Unread(error))),
            });
        })
        .detach();
    }
}

/// Reads the aliases the way this system keeps them.
///
/// # Arguments
/// * `dirs` - Rustle's folders.
///
/// # Returns
/// The aliases of `aliases.sh`, or on Windows those of `aliases.toml`.
///
/// # Errors
/// Returns why that file could not be read.
fn read_aliases(dirs: &AppDirs) -> Result<Managed, FsError> {
    match PLATFORM {
        Platform::MacOs => load(&FileAliasFs, &dirs.settings_home).map(in_file),
        Platform::Windows => with_windows_aliases(dirs, |book| book.load()),
    }
}

/// Takes the aliases out of an `aliases.sh`, which every shell of macOS reads itself.
///
/// # Arguments
/// * `file` - The file.
///
/// # Returns
/// The aliases.
pub fn in_file(file: AliasFile) -> Managed {
    Managed {
        aliases: file.aliases().into_iter().cloned().collect(),
        outdated: None,
    }
}

/// Works on the alias files of Windows, one caller at a time because a change writes several.
///
/// # Arguments
/// * `dirs` - Rustle's folders.
/// * `work` - Reads or changes the aliases.
///
/// # Returns
/// What `work` returns.
pub fn with_windows_aliases<T>(dirs: &AppDirs, work: impl FnOnce(&WindowsAliases) -> T) -> T {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    work(&WindowsAliases::new(
        &FileAliasFs,
        &TomlAliases,
        &dirs.settings_home,
        &dirs.state,
    ))
}

/// Tells which of the shells an alias can be marked for a session runs.
///
/// # Arguments
/// * `shell` - The session's shell.
///
/// # Returns
/// The shell, or `None` on macOS, where aliases have no marks.
pub fn alias_shell(shell: &ShellProfile) -> Option<AliasShell> {
    match PLATFORM {
        Platform::MacOs => None,
        Platform::Windows => AliasShell::from_id(&shell.id),
    }
}

/// Finds the file a shell loads its aliases from.
///
/// # Arguments
/// * `dirs` - Rustle's folders.
/// * `shell` - The shell.
///
/// # Returns
/// `aliases.sh`, or on Windows the file generated for that shell.
pub fn alias_file(dirs: &AppDirs, shell: &ShellProfile) -> PathBuf {
    match alias_shell(shell) {
        None => aliases_path(&dirs.settings_home),
        Some(AliasShell::GitBash) => WindowsAliases::bash_file(&dirs.state),
        Some(_) => WindowsAliases::powershell_file(&dirs.state),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RcEntry {
    pub target: RcTarget,
    pub status: Result<RcStatus, FsError>,
}

impl RcEntry {
    /// Returns the file's state when it could be read.
    ///
    /// # Returns
    /// The state, or `None` after a read error.
    pub fn state(&self) -> Option<RcState> {
        self.status.as_ref().ok().map(|status| status.state)
    }
}

/// Tells why Rustle leaves a startup file alone.
///
/// # Arguments
/// * `refusal` - The reason.
///
/// # Returns
/// The text key.
pub fn refusal_text(refusal: Refusal) -> Text {
    match refusal {
        Refusal::ReadOnly => Text::RcReadOnly,
        Refusal::Link => Text::RcIsLink,
        Refusal::Unanswered => Text::RcUnanswered,
        Refusal::Encoding => Text::RcOtherEncoding,
    }
}

/// Returns the user's own `ZDOTDIR`, ignoring an empty value.
///
/// # Returns
/// The folder zsh reads `.zshrc` from, when it is not the home folder.
pub fn user_zdotdir() -> Option<PathBuf> {
    std::env::var_os("ZDOTDIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Tells whether the user's login shell is bash.
///
/// # Returns
/// True when the passwd entry names a shell called `bash`.
pub fn bash_login() -> bool {
    login_shell().kind == ShellKind::Bash
}

/// Reads the startup files to offer and how each one loads the alias file.
///
/// # Arguments
/// * `fs` - The file system.
/// * `home` - The home folder.
/// * `zdotdir` - The user's `ZDOTDIR`, when set.
/// * `bash_login` - Whether the login shell is bash.
///
/// # Returns
/// One entry per file, zsh first, each with its state or its read error.
pub fn read_rc(
    fs: &dyn AliasFs,
    home: &Path,
    zdotdir: Option<&Path>,
    bash_login: bool,
) -> Vec<RcEntry> {
    rc_targets(fs, home, zdotdir, bash_login)
        .into_iter()
        .map(|target| RcEntry {
            status: rc_status(fs, &target),
            target,
        })
        .collect()
}

/// Tells which installed shell runs a startup file.
///
/// # Arguments
/// * `shell` - The shell of the file.
///
/// # Returns
/// Its id among the shells of Windows, or `None` for one of macOS.
pub fn profile_id(shell: RcShell) -> Option<&'static str> {
    match shell {
        RcShell::Zsh | RcShell::Bash => None,
        RcShell::PowerShell => Some("pwsh"),
        RcShell::WindowsPowerShell => Some("powershell"),
        RcShell::GitBash => Some("git-bash"),
    }
}

/// Reads the startup files of the shells of Windows, all at once because a folder on the network may take long to answer.
///
/// # Arguments
/// * `fs` - The file system.
/// * `documents` - The user's documents folder.
/// * `bash_home` - The folder Git Bash takes as home.
/// * `shells` - The shells of this PC.
///
/// # Returns
/// One entry per shell that is installed, each with its state or its read error.
pub fn read_startup(
    fs: &(dyn StartupFs + Sync),
    documents: &Path,
    bash_home: &Path,
    shells: &[ShellProfile],
) -> Vec<RcEntry> {
    let installed = |target: &RcTarget| {
        shells
            .iter()
            .any(|shell| Some(shell.id.as_str()) == profile_id(target.shell))
    };
    let targets = startup_targets(fs, documents, bash_home).into_iter();
    thread::scope(|scope| {
        let reads: Vec<_> = targets
            .filter(installed)
            .map(|target| {
                scope.spawn(move || RcEntry {
                    status: startup_status(fs, &target),
                    target,
                })
            })
            .collect();
        reads
            .into_iter()
            .filter_map(|read| read.join().ok())
            .collect()
    })
}

/// Installs the alias snapshot and reads the alias file for the first time.
///
/// # Arguments
/// * `cx` - Application context.
pub fn init(cx: &mut App) {
    cx.set_global(AliasBook::default());
    AliasBook::reload(cx);
}

/// Adds the managed aliases to what the shell reported, the managed definition winning on a shared name.
///
/// # Arguments
/// * `metadata` - The shell's latest metadata.
/// * `managed` - The aliases Rustle manages.
/// * `kind` - The shell.
///
/// # Returns
/// The metadata with the managed aliases included.
pub fn with_managed(metadata: &ShellMetadata, managed: &[Alias], kind: ShellKind) -> ShellMetadata {
    let mut merged = metadata.clone();
    merged.aliases.retain(|(name, _)| {
        !managed
            .iter()
            .any(|alias| same_name(kind, &alias.name, name))
    });
    merged.aliases.extend(
        managed
            .iter()
            .map(|alias| (alias.name.clone(), alias.value.clone())),
    );
    merged
}

/// Shows a managed alias's description, when it has one, instead of its command.
///
/// # Arguments
/// * `commands` - The names built from the merged metadata.
/// * `managed` - The aliases Rustle manages.
/// * `kind` - The shell.
///
/// # Returns
/// The names with the descriptions as detail.
pub fn described(commands: Commands, managed: &[Alias], kind: ShellKind) -> Commands {
    if managed.iter().all(|alias| alias.description.is_none()) {
        return commands;
    }
    let described = |entry: &CommandEntry| {
        let named = |alias: &&Alias| same_name(kind, &alias.name, &entry.name);
        let alias = managed.iter().find(named)?;
        Some(CommandEntry {
            detail: Some(alias.description.clone()?),
            ..entry.clone()
        })
    };
    let entries = commands
        .entries()
        .iter()
        .map(|entry| {
            Some(entry)
                .filter(|entry| entry.kind == Kind::Alias)
                .and_then(described)
                .unwrap_or_else(|| entry.clone())
        })
        .collect();
    Commands::from_entries(entries)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rustle_shell::{CommandIndex, PathScanner};

    use super::*;

    struct NoPath;

    impl PathScanner for NoPath {
        fn executables(&self, _: &Path) -> Vec<String> {
            Vec::new()
        }

        fn is_directory(&self, _: &Path) -> bool {
            false
        }
    }

    fn shell_metadata() -> ShellMetadata {
        ShellMetadata {
            aliases: vec![
                ("ll".to_string(), "ls -l".to_string()),
                ("gs".to_string(), "git status --short".to_string()),
            ],
            builtins: vec!["cd".to_string()],
            ..ShellMetadata::default()
        }
    }

    fn managed() -> Vec<Alias> {
        vec![
            Alias::new("gs", "git status", Some("Short status")),
            Alias::new("deploy", "make deploy", None),
            Alias::new("cd", "cd -P", Some("Physical cd")),
        ]
    }

    #[test]
    fn managed_aliases_join_the_shell_ones_and_win_on_a_shared_name() {
        let merged = with_managed(&shell_metadata(), &managed(), ShellKind::Zsh);
        assert_eq!(
            merged.aliases,
            vec![
                ("ll".to_string(), "ls -l".to_string()),
                ("gs".to_string(), "git status".to_string()),
                ("deploy".to_string(), "make deploy".to_string()),
                ("cd".to_string(), "cd -P".to_string()),
            ]
        );
        assert_eq!(
            with_managed(&shell_metadata(), &[], ShellKind::Zsh),
            shell_metadata()
        );
    }

    #[test]
    fn names_that_differ_in_case_are_one_alias_only_where_the_shell_says_so() {
        let mut reported = shell_metadata();
        reported
            .aliases
            .push(("GS".to_string(), "Get-Service".to_string()));
        for (kind, left) in [
            (ShellKind::PowerShell, 0),
            (ShellKind::Cmd, 0),
            (ShellKind::Bash, 1),
        ] {
            let merged = with_managed(&reported, &managed(), kind);
            let own = merged.aliases.iter().filter(|(name, _)| name == "GS");
            assert_eq!(own.count(), left, "{kind:?}");
        }
        let capital = [Alias::new("LL", "dir", Some("Long list"))];
        let detail = |kind| {
            let commands = Commands::new(&shell_metadata(), &NoPath);
            let commands = described(commands, &capital, kind);
            let entry = commands.entries().iter().find(|entry| entry.name == "ll");
            entry.unwrap().detail.clone().unwrap()
        };
        assert_eq!(detail(ShellKind::PowerShell), "Long list");
        assert_eq!(detail(ShellKind::Bash), "ls -l");
    }

    #[test]
    fn lint_knows_a_managed_alias_before_the_shell_reports_it() {
        let merged = with_managed(&shell_metadata(), &managed(), ShellKind::Zsh);
        let index = CommandIndex::new(&merged, &NoPath);
        assert!(index.knows("deploy"));
        assert!(!CommandIndex::new(&shell_metadata(), &NoPath).knows("deploy"));
    }

    #[test]
    fn completion_shows_the_description_or_else_the_command() {
        let managed = managed();
        let commands = described(
            Commands::new(
                &with_managed(&shell_metadata(), &managed, ShellKind::Zsh),
                &NoPath,
            ),
            &managed,
            ShellKind::Zsh,
        );
        let detail = |name: &str| {
            commands
                .entries()
                .iter()
                .find(|entry| entry.name == name)
                .map(|entry| (entry.kind, entry.detail.clone()))
        };
        assert_eq!(
            detail("gs"),
            Some((Kind::Alias, Some("Short status".to_string())))
        );
        assert_eq!(
            detail("deploy"),
            Some((Kind::Alias, Some("make deploy".to_string())))
        );
        assert_eq!(detail("ll"), Some((Kind::Alias, Some("ls -l".to_string()))));
        assert_eq!(
            detail("cd"),
            Some((Kind::Alias, Some("Physical cd".to_string())))
        );
    }
}
