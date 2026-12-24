use rustle_shell::{Language, analyze, powershell_string};

use crate::model::Alias;
use crate::shells::{AliasShell, aliases_of};

const HEADER: &str = "\u{feff}# Made by Rustle from aliases.toml. What you change here is lost at the next change.\n";
const SCRIPT: &str = include_str!("../../scripts/aliases.ps1");
const CALL: char = '&';
const SOURCE: char = '.';
const AND: &str = "&&";

/// Writes the script that gives PowerShell its aliases and takes back the ones it gave before.
///
/// # Arguments
/// * `aliases` - The managed aliases.
///
/// # Returns
/// The text of `aliases.ps1`, with the mark that makes Windows PowerShell read it as UTF-8.
pub fn powershell_aliases(aliases: &[Alias]) -> String {
    let mut text = format!("{HEADER}{} @(\n", SCRIPT.trim_end());
    for alias in aliases_of(aliases, Some(AliasShell::PowerShell)) {
        text.push_str(&format!(
            "  , @({}, {})\n",
            powershell_string(&alias.name),
            powershell_string(&own_commands(&alias))
        ));
    }
    text.push_str(")\n");
    text
}

/// Makes a command that carries the alias's own name run what had that name before, as bash does.
///
/// # Arguments
/// * `alias` - The alias.
///
/// # Returns
/// Its command, which would otherwise call itself for ever.
fn own_commands(alias: &Alias) -> String {
    let mut text = alias.value.clone();
    let own = |name: &Option<String>| {
        let name = name.as_deref().unwrap_or_default();
        AliasShell::PowerShell.same_name(name, &alias.name)
    };
    for word in analyze(&alias.value, Language::PowerShell)
        .commands
        .iter()
        .rev()
        .filter(|word| own(&word.name))
    {
        let before = alias.value[..word.range.start].trim_end();
        let called = before.ends_with([CALL, SOURCE]) && !before.ends_with(AND);
        let original = format!("(__Rustle-Original {})", powershell_string(&alias.name));
        let command = if called {
            original
        } else {
            format!("{CALL} {original}")
        };
        text.replace_range(word.range.clone(), &command);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_of(name: &str, value: &str) -> String {
        own_commands(&Alias::new(name, value, None).in_shells(&AliasShell::ALL))
    }

    #[test]
    fn a_command_with_the_aliass_own_name_runs_the_original() {
        assert_eq!(text_of("gs", "git status"), "git status");
        assert_eq!(
            text_of("ls", "ls -Force | sort; LS"),
            "& (__Rustle-Original 'ls') -Force | sort; & (__Rustle-Original 'ls')"
        );
        assert_eq!(
            text_of("git", "& git --no-pager"),
            "& (__Rustle-Original 'git') --no-pager"
        );
        assert_eq!(text_of("ls", "echo ls 'ls'"), "echo ls 'ls'");
        assert_eq!(text_of("gc", "a && gc"), "a && & (__Rustle-Original 'gc')");
    }

    #[test]
    fn the_script_lists_every_alias_as_quoted_text() {
        let list = [
            Alias::new("say", "echo 'it’s' \"$x\"", None).in_shells(&AliasShell::ALL),
            Alias::new("ll", "ls -la", None).in_shells(&[AliasShell::GitBash]),
        ];
        let script = powershell_aliases(&list);
        assert!(script.starts_with("\u{feff}# Made by Rustle"));
        assert!(script.ends_with("} @(\n  , @('say', 'echo ''it’’s'' \"$x\"')\n)\n"));
        assert!(powershell_aliases(&[]).ends_with("} @(\n)\n"));
    }
}
