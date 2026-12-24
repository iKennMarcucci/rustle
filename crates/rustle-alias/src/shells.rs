use rustle_shell::{Language, ShellKind, ShellMetadata, analyze};

use crate::model::{
    Alias, Problem, description_problem, name_form_problem, name_problem, value_problem,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasShell {
    PowerShell,
    CommandPrompt,
    GitBash,
}

impl AliasShell {
    pub const ALL: [Self; 3] = [Self::PowerShell, Self::CommandPrompt, Self::GitBash];

    /// Names the shell in `aliases.toml`.
    ///
    /// # Returns
    /// `powershell`, `cmd` or `git-bash`.
    pub fn id(self) -> &'static str {
        match self {
            Self::PowerShell => "powershell",
            Self::CommandPrompt => "cmd",
            Self::GitBash => "git-bash",
        }
    }

    /// Finds the shell of an id, of `aliases.toml` or of a session.
    ///
    /// # Arguments
    /// * `id` - The id; both PowerShells share their aliases.
    ///
    /// # Returns
    /// The shell, or `None` for any other text.
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "pwsh" => Some(Self::PowerShell),
            _ => Self::ALL.into_iter().find(|shell| shell.id() == id),
        }
    }

    /// Returns the grammar the shell reads.
    ///
    /// # Returns
    /// The shell family.
    fn kind(self) -> ShellKind {
        match self {
            Self::PowerShell => ShellKind::PowerShell,
            Self::CommandPrompt => ShellKind::Cmd,
            Self::GitBash => ShellKind::Bash,
        }
    }

    /// Tells whether the shell takes two names for the same one.
    ///
    /// # Arguments
    /// * `one` - A name.
    /// * `other` - Another name.
    ///
    /// # Returns
    /// True for equal names, in any case except in Git Bash.
    pub fn same_name(self, one: &str, other: &str) -> bool {
        same_name(self.kind(), one, other)
    }

    /// Checks that the shell runs a command when the name is typed.
    ///
    /// # Arguments
    /// * `name` - The name.
    ///
    /// # Returns
    /// The problem, or `None` for a name that works.
    fn name_problem(self, name: &str) -> Option<Problem> {
        if self == Self::GitBash {
            return name_problem(name);
        }
        name_form_problem(name).or_else(|| {
            let read = analyze(name, Language::new(self.kind(), &ShellMetadata::default()));
            let whole = match read.commands.as_slice() {
                [word] => word.name.as_deref() == Some(name) && word.range == (0..name.len()),
                _ => false,
            };
            (!whole).then_some(Problem::Unusable(self))
        })
    }

    /// Checks that the shell would run the text without asking for more.
    ///
    /// # Arguments
    /// * `value` - The command.
    ///
    /// # Returns
    /// The problem, or `None` when nothing is left open.
    fn value_problem(self, value: &str) -> Option<Problem> {
        let language = Language::new(self.kind(), &ShellMetadata::default());
        (!analyze(value, language).complete).then_some(Problem::Unfinished(self))
    }
}

/// Tells whether a shell runs the same alias for two names.
///
/// # Arguments
/// * `kind` - The shell.
/// * `one` - A name.
/// * `other` - Another name.
///
/// # Returns
/// True for equal names, and in PowerShell and Command Prompt for those that differ only in case.
pub fn same_name(kind: ShellKind, one: &str, other: &str) -> bool {
    match kind {
        ShellKind::PowerShell | ShellKind::Cmd => one.eq_ignore_ascii_case(other),
        ShellKind::Zsh | ShellKind::Bash | ShellKind::Other => one == other,
    }
}

/// Checks a name against the shells it is for.
///
/// # Arguments
/// * `name` - The name.
/// * `shells` - The shells.
///
/// # Returns
/// The first problem found.
pub fn name_problem_in(name: &str, shells: &[AliasShell]) -> Option<Problem> {
    name_form_problem(name).or_else(|| shells.iter().find_map(|shell| shell.name_problem(name)))
}

/// Checks a command against the shells it is for.
///
/// # Arguments
/// * `value` - The command.
/// * `shells` - The shells.
///
/// # Returns
/// The first problem found.
pub fn value_problem_in(value: &str, shells: &[AliasShell]) -> Option<Problem> {
    value_problem(value).or_else(|| shells.iter().find_map(|shell| shell.value_problem(value)))
}

impl Alias {
    /// Tells whether a shell gets the alias.
    ///
    /// # Arguments
    /// * `shell` - The shell.
    ///
    /// # Returns
    /// True when the alias is for that shell, which can run its name.
    pub fn works_in(&self, shell: AliasShell) -> bool {
        self.shells.contains(&shell)
            && shell.name_problem(&self.name).is_none()
            && value_problem(&self.value).is_none()
    }

    /// Tells whether two aliases cannot live in the same list.
    ///
    /// # Arguments
    /// * `other` - The other alias.
    ///
    /// # Returns
    /// True for the same name, and for names one of their common shells does not tell apart.
    pub fn clashes_with(&self, other: &Self) -> bool {
        self.name == other.name
            || self.shells.iter().any(|shell| {
                other.shells.contains(shell) && shell.same_name(&self.name, &other.name)
            })
    }

    /// Lists what keeps the alias from being saved for its shells.
    ///
    /// # Returns
    /// The problems with the name, the command, the description and the shells, in that order.
    pub fn shell_problems(&self) -> Vec<Problem> {
        let mut problems: Vec<Problem> = name_problem_in(&self.name, &self.shells)
            .into_iter()
            .collect();
        problems.extend(value_problem_in(&self.value, &self.shells));
        problems.extend(self.description.as_deref().and_then(description_problem));
        if self.shells.is_empty() {
            problems.push(Problem::NoShell);
        }
        problems
    }
}

/// Picks the aliases a shell has.
///
/// # Arguments
/// * `aliases` - The managed aliases.
/// * `shell` - The shell, or `None` on macOS, where every alias works in every shell.
///
/// # Returns
/// The aliases, in the same order.
pub fn aliases_of(aliases: &[Alias], shell: Option<AliasShell>) -> Vec<Alias> {
    aliases
        .iter()
        .filter(|alias| shell.is_none_or(|shell| alias.works_in(shell)))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alias(name: &str, value: &str, shells: &[AliasShell]) -> Alias {
        Alias::new(name, value, None).in_shells(shells)
    }

    #[test]
    fn ids_come_back_and_both_powershells_share_one() {
        for shell in AliasShell::ALL {
            assert_eq!(AliasShell::from_id(shell.id()), Some(shell));
        }
        assert_eq!(AliasShell::from_id("pwsh"), Some(AliasShell::PowerShell));
        assert_eq!(AliasShell::from_id("zsh"), None);
    }

    #[test]
    fn each_shell_says_which_names_it_can_run() {
        use AliasShell::{CommandPrompt, GitBash, PowerShell};
        for name in ["gp", "ls", "cd", "g++", "a.b", "g-s", "_x", "7z", "select"] {
            assert_eq!(name_problem_in(name, &[PowerShell]), None, "{name}");
        }
        for name in ["if", "FOREACH", "7", "1e3", "10kb", "a,b", "return"] {
            let problem = name_problem_in(name, &[PowerShell]);
            assert_eq!(problem, Some(Problem::Unusable(PowerShell)), "{name}");
        }
        for name in ["gp", "ls", "cd", "7", "foreach", "return"] {
            assert_eq!(name_problem_in(name, &[CommandPrompt]), None, "{name}");
        }
        for name in ["if", "for", "REM", "a,b", ":x", "@x"] {
            let problem = name_problem_in(name, &[CommandPrompt]);
            assert_eq!(problem, Some(Problem::Unusable(CommandPrompt)), "{name}");
        }
        assert_eq!(name_problem_in("a,b", &[GitBash]), None);
        assert_eq!(
            name_problem_in("select", &[PowerShell, GitBash]),
            Some(Problem::ReservedWord)
        );
        for shell in AliasShell::ALL {
            assert_eq!(name_problem_in("", &[shell]), Some(Problem::EmptyName));
            assert_eq!(
                name_problem_in("a b", &[shell]),
                Some(Problem::BadCharacter(' '))
            );
        }
        assert_eq!(
            name_problem_in("a/b", &[]),
            Some(Problem::BadCharacter('/'))
        );
    }

    #[test]
    fn a_text_left_open_is_reported_for_the_shell_that_waits() {
        use AliasShell::{CommandPrompt, GitBash, PowerShell};
        assert_eq!(value_problem_in("git status", &AliasShell::ALL), None);
        assert_eq!(
            value_problem_in("", &AliasShell::ALL),
            Some(Problem::EmptyValue)
        );
        assert_eq!(
            value_problem_in("git commit -m 'x", &[CommandPrompt, PowerShell]),
            Some(Problem::Unfinished(PowerShell))
        );
        assert_eq!(value_problem_in("git commit -m 'x", &[CommandPrompt]), None);
        assert_eq!(
            value_problem_in("echo it's", &[GitBash]),
            Some(Problem::Unfinished(GitBash))
        );
        assert_eq!(
            value_problem_in("(echo a", &[CommandPrompt]),
            Some(Problem::Unfinished(CommandPrompt))
        );
    }

    #[test]
    fn a_shell_gets_only_the_aliases_marked_for_it() {
        use AliasShell::{CommandPrompt, GitBash, PowerShell};
        let list = [
            alias("gs", "git status", &AliasShell::ALL),
            alias("ll", "ls -la", &[GitBash]),
            alias("if", "echo", &AliasShell::ALL),
            alias("old", "echo", &[]),
        ];
        let names = |shell| {
            aliases_of(&list, shell)
                .iter()
                .map(|alias| alias.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(Some(PowerShell)), ["gs"]);
        assert_eq!(names(Some(CommandPrompt)), ["gs"]);
        assert_eq!(names(Some(GitBash)), ["gs", "ll"]);
        assert_eq!(names(None), ["gs", "ll", "if", "old"]);
    }

    #[test]
    fn names_clash_in_a_shell_that_ignores_case() {
        use AliasShell::{GitBash, PowerShell};
        let lower = alias("gs", "a", &[PowerShell, GitBash]);
        assert!(lower.clashes_with(&alias("GS", "b", &[PowerShell])));
        assert!(!lower.clashes_with(&alias("GS", "b", &[GitBash])));
        assert!(lower.clashes_with(&alias("gs", "b", &[])));
        assert!(!lower.clashes_with(&alias("gd", "b", &[PowerShell])));
    }

    #[test]
    fn an_alias_needs_a_shell() {
        assert_eq!(
            alias("gs", "git status", &[]).shell_problems(),
            [Problem::NoShell]
        );
        assert!(
            alias("gs", "git status", &AliasShell::ALL)
                .shell_problems()
                .is_empty()
        );
    }
}
