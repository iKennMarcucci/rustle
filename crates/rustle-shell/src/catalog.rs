use std::path::PathBuf;

use crate::ShellKind;

const FALLBACK_NAME: &str = "sh";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellProfile {
    pub id: String,
    pub kind: ShellKind,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub name: String,
}

impl ShellProfile {
    /// Describes a login shell known only by its program.
    ///
    /// # Arguments
    /// * `program` - The shell's program.
    ///
    /// # Returns
    /// The shell named after its file, started without arguments.
    pub fn login(program: PathBuf) -> Self {
        let name = program.file_name().map_or_else(
            || FALLBACK_NAME.to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        Self {
            id: name.clone(),
            kind: ShellKind::detect(&program),
            program,
            args: Vec::new(),
            name,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellCatalog {
    shells: Vec<ShellProfile>,
    preferred: usize,
}

impl ShellCatalog {
    /// Gathers the shells found and the one new sessions run.
    ///
    /// # Arguments
    /// * `shells` - The shells, the best one first.
    /// * `preferred` - The id chosen in the settings, empty or gone when the first one should do.
    ///
    /// # Returns
    /// The catalogue.
    pub fn new(shells: Vec<ShellProfile>, preferred: &str) -> Self {
        let preferred = shells
            .iter()
            .position(|shell| shell.id == preferred)
            .unwrap_or(0);
        Self { shells, preferred }
    }

    /// Changes the shell new sessions run.
    ///
    /// # Arguments
    /// * `preferred` - The id chosen, as in `new`.
    ///
    /// # Returns
    /// The same shells.
    pub fn prefer(&self, preferred: &str) -> Self {
        Self::new(self.shells.clone(), preferred)
    }

    /// Returns every shell found.
    ///
    /// # Returns
    /// The shells, the best one first.
    pub fn shells(&self) -> &[ShellProfile] {
        &self.shells
    }

    /// Returns the shell new sessions run.
    ///
    /// # Returns
    /// The shell, or a nameless one that cannot start when none was found.
    pub fn preferred(&self) -> ShellProfile {
        self.shells
            .get(self.preferred)
            .cloned()
            .unwrap_or_else(|| ShellProfile::login(PathBuf::new()))
    }

    /// Lists what a menu offers beside the shell new sessions run.
    ///
    /// # Returns
    /// The other shells; none on a system that has a single shell.
    pub fn others(&self) -> impl Iterator<Item = &ShellProfile> {
        self.shells
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != self.preferred)
            .map(|(_, shell)| shell)
    }

    /// Finds the shell a stored pane reopens with.
    ///
    /// # Arguments
    /// * `id` - The shell it ran.
    ///
    /// # Returns
    /// The shell and whether it stands in for one that is gone, which a system with a single shell never reports.
    pub fn reopen(&self, id: &str) -> (ShellProfile, bool) {
        match self.shells.iter().find(|shell| shell.id == id) {
            Some(shell) => (shell.clone(), false),
            None => (self.preferred(), self.shells.len() > 1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(ids: &[&str]) -> Vec<ShellProfile> {
        ids.iter()
            .map(|id| ShellProfile::login(PathBuf::from(format!("/bin/{id}"))))
            .collect()
    }

    #[test]
    fn the_chosen_shell_is_preferred_and_the_first_one_stands_in_for_it() {
        let shells = found(&["pwsh", "cmd", "git-bash"]);
        let ids = |catalog: &ShellCatalog| -> Vec<String> {
            catalog.others().map(|shell| shell.id.clone()).collect()
        };
        let chosen = ShellCatalog::new(shells.clone(), "cmd");
        assert_eq!(chosen.preferred().id, "cmd");
        assert_eq!(ids(&chosen), ["pwsh", "git-bash"]);
        for gone in ["", "fish"] {
            let first = ShellCatalog::new(shells.clone(), gone);
            assert_eq!(first.preferred().id, "pwsh");
            assert_eq!(ids(&first), ["cmd", "git-bash"]);
        }
        assert_eq!(chosen.shells(), shells);
        assert_eq!(chosen.prefer("git-bash").preferred().id, "git-bash");
    }

    #[test]
    fn a_stored_shell_reopens_or_its_stand_in_is_reported() {
        let catalog = ShellCatalog::new(found(&["pwsh", "cmd"]), "cmd");
        let reopened = |id: &str| {
            let (shell, replaced) = catalog.reopen(id);
            (shell.id, replaced)
        };
        assert_eq!(reopened("pwsh"), ("pwsh".to_string(), false));
        assert_eq!(reopened("git-bash"), ("cmd".to_string(), true));
        assert_eq!(reopened(""), ("cmd".to_string(), true));
    }

    #[test]
    fn a_system_with_one_shell_offers_no_choice_and_never_reports_another() {
        let catalog = ShellCatalog::new(found(&["bash"]), "zsh");
        assert_eq!(catalog.others().count(), 0);
        let (shell, replaced) = catalog.reopen("zsh");
        assert_eq!((shell.id.as_str(), replaced), ("bash", false));
        let empty = ShellCatalog::default();
        assert_eq!(empty.preferred().program, PathBuf::new());
        assert!(!empty.reopen("zsh").1);
    }

    #[test]
    fn a_login_shell_is_named_after_its_program() {
        let shell = ShellProfile::login(PathBuf::from("/opt/homebrew/bin/bash"));
        assert_eq!((shell.id.as_str(), shell.name.as_str()), ("bash", "bash"));
        assert_eq!(shell.kind, ShellKind::Bash);
        assert!(shell.args.is_empty());
        let odd = ShellProfile::login(PathBuf::from("/"));
        assert_eq!((odd.name.as_str(), odd.kind), ("sh", ShellKind::Other));
    }
}
