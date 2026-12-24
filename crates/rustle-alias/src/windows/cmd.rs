use crate::model::Alias;
use crate::shells::{AliasShell, aliases_of};

const WORD_ENDS: &str = " \t&|<>()/,;=\"^";
const ARGUMENTS: &str = " $*";

/// Lists the aliases of Command Prompt as doskey writes its macros.
///
/// # Arguments
/// * `aliases` - The managed aliases.
///
/// # Returns
/// Names and bodies, each with `$*` where the arguments go and `$$` for a dollar.
pub fn cmd_aliases(aliases: &[Alias]) -> Vec<(String, String)> {
    aliases_of(aliases, Some(AliasShell::CommandPrompt))
        .into_iter()
        .map(|alias| {
            let body = format!("{}{ARGUMENTS}", alias.value.replace('$', "$$"));
            (alias.name, body)
        })
        .collect()
}

/// Puts an alias's command in the place of its name when a line starts with it.
///
/// # Arguments
/// * `line` - What was typed for Command Prompt.
/// * `aliases` - What `cmd_aliases` lists.
///
/// # Returns
/// The line to run, or `None` when its first word is not an alias; the new first word is not looked up again.
pub fn expand_first_word(line: &str, aliases: &[(String, String)]) -> Option<String> {
    let start = line.len() - line.trim_start_matches([' ', '\t']).len();
    let (before, typed) = line.split_at(start);
    let end = typed
        .find(|letter| WORD_ENDS.contains(letter))
        .unwrap_or(typed.len());
    let (word, rest) = typed.split_at(end);
    aliases
        .iter()
        .find(|(name, _)| AliasShell::CommandPrompt.same_name(name, word))
        .map(|(_, body)| {
            let command = body.strip_suffix(ARGUMENTS).unwrap_or(body);
            format!("{before}{}{rest}", command.replace("$$", "$"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expanded(line: &str) -> Option<String> {
        let list = [
            ("gp", "git push"),
            ("cd", "cd /d"),
            ("ls", "dir /b"),
            ("dir", "dir /b"),
            ("cost", "set COST=$5"),
        ]
        .map(|(name, value)| Alias::new(name, value, None).in_shells(&AliasShell::ALL));
        expand_first_word(line, &cmd_aliases(&list))
    }

    #[test]
    fn the_first_word_becomes_the_command_and_the_rest_stays() {
        for (line, wanted) in [
            ("gp", "git push"),
            ("GP --force", "git push --force"),
            ("  gp  a", "  git push  a"),
            ("gp&echo x", "git push&echo x"),
            ("ls|more", "dir /b|more"),
            ("ls>a.txt", "dir /b>a.txt"),
            ("cd \"C:\\a b\"", "cd /d \"C:\\a b\""),
            ("dir/w", "dir /b/w"),
            ("dir dir", "dir /b dir"),
            ("cost", "set COST=$5"),
        ] {
            assert_eq!(expanded(line).as_deref(), Some(wanted), "{line}");
        }
    }

    #[test]
    fn any_other_line_is_left_alone() {
        for line in ["", "  ", "git gp", "gpx", "\"gp\"", "cd..", "ls.exe", "@gp"] {
            assert_eq!(expanded(line), None, "{line}");
        }
    }

    #[test]
    fn only_aliases_for_command_prompt_are_listed() {
        let pair = |name: &str, body: &str| (name.to_string(), body.to_string());
        let list = [
            Alias::new("a", "x", None).in_shells(&[AliasShell::PowerShell]),
            Alias::new("if", "x", None).in_shells(&AliasShell::ALL),
            Alias::new("b", "y $5", None).in_shells(&AliasShell::ALL),
        ];
        assert_eq!(cmd_aliases(&list), [pair("b", "y $$5 $*")]);
    }
}
