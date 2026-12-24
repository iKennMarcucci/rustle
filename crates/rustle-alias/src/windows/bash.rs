use crate::file::alias_line;
use crate::model::Alias;
use crate::shells::{AliasShell, aliases_of};

const HEADER: &str =
    "# Made by Rustle from aliases.toml. What you change here is lost at the next change.\n";

/// Writes the aliases of Git Bash.
///
/// # Arguments
/// * `aliases` - The managed aliases.
///
/// # Returns
/// The text of `aliases.bash`, one `alias` line each.
pub fn bash_aliases(aliases: &[Alias]) -> String {
    let mut text = HEADER.to_string();
    for alias in aliases_of(aliases, Some(AliasShell::GitBash)) {
        text.push_str(&alias_line(&alias.name, &alias.value));
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_holds_only_the_aliases_of_git_bash() {
        let list = [
            Alias::new("gs", "git 'x'", Some("note")).in_shells(&AliasShell::ALL),
            Alias::new("ls", "dir", None).in_shells(&[AliasShell::CommandPrompt]),
        ];
        assert_eq!(
            bash_aliases(&list),
            format!("{HEADER}alias gs='git '\\''x'\\'''\n")
        );
    }
}
