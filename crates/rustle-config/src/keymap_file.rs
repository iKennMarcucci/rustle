use std::collections::HashMap;

use rustle_core::config::FileIssue;
use rustle_core::keymap::{COMMANDS, Keymap, KeymapProblem};
use toml_edit::{Array, Item, Value};

use crate::doc::{Located, parse, parse_mut, set_value, walk};

/// Reads the shortcut overrides from the text of `keymap.toml`.
///
/// # Arguments
/// * `text` - The file's text.
///
/// # Returns
/// The keymap and the entries that were skipped, with their lines.
///
/// # Errors
/// Returns the line and reason when the text is not valid TOML.
pub fn read_keymap(text: &str) -> Result<(Keymap, Vec<Located>), Located> {
    let document = parse(text)?;
    let mut entries: Vec<(String, Vec<String>)> = Vec::new();
    let mut lines: HashMap<String, Option<usize>> = HashMap::new();
    let mut problems = Vec::new();
    walk(
        text,
        document.as_table(),
        "",
        &|_| true,
        &mut |id, line, item| match shortcut_texts(item) {
            Some(texts) => {
                lines.insert(id.clone(), line);
                entries.push((id, texts));
            }
            None => problems.push((
                line,
                FileIssue::BadValue {
                    key: id,
                    text: item.to_string().trim().to_string(),
                },
            )),
        },
    );
    let (keymap, skipped) = Keymap::from_entries(&entries);
    for problem in skipped {
        let id = match &problem {
            KeymapProblem::UnknownCommand(id) | KeymapProblem::BadShortcut { command: id, .. } => {
                id.clone()
            }
            KeymapProblem::Taken { command, .. } => (*command).to_string(),
        };
        problems.push((
            lines.get(&id).copied().flatten(),
            FileIssue::Keymap(problem),
        ));
    }
    problems.sort_by_key(|(line, _)| line.unwrap_or(usize::MAX));
    Ok((keymap, problems))
}

/// Writes the keymap's overrides into the text of `keymap.toml`, keeping comments and other keys.
///
/// # Arguments
/// * `text` - The file's text, or `None` when there is no file yet.
/// * `keymap` - The keymap.
///
/// # Returns
/// The new text.
///
/// # Errors
/// Returns the line and reason when the current text is not valid TOML.
pub fn write_keymap(text: Option<&str>, keymap: &Keymap) -> Result<String, Located> {
    let mut document = parse_mut(text)?;
    let overrides: HashMap<&str, Vec<String>> = keymap.entries().into_iter().collect();
    let root = document.as_table_mut();
    for command in &COMMANDS {
        remove_dotted(root, command.id);
        match overrides.get(command.id) {
            Some(shortcuts) => set_value(root, command.id, shortcut_value(shortcuts)),
            None => {
                root.remove(command.id);
            }
        }
    }
    Ok(document.to_string())
}

/// Reads the shortcut texts written for a command.
///
/// # Arguments
/// * `item` - A text or a list of texts.
///
/// # Returns
/// The texts, or `None` for any other value.
fn shortcut_texts(item: &Item) -> Option<Vec<String>> {
    match item.as_value()? {
        Value::String(text) => Some(vec![text.value().clone()]),
        Value::Array(list) => list
            .iter()
            .map(|entry| entry.as_str().map(str::to_string))
            .collect(),
        _ => None,
    }
}

/// Writes a command's shortcuts as one text, a list, or `""` for none.
///
/// # Arguments
/// * `shortcuts` - The shortcuts in notation.
///
/// # Returns
/// The TOML value.
fn shortcut_value(shortcuts: &[String]) -> Value {
    match shortcuts {
        [] => Value::from(""),
        [one] => Value::from(one.as_str()),
        many => Value::Array(many.iter().map(String::as_str).collect::<Array>()),
    }
}

/// Removes a command written with dotted keys, such as `session.new = …` unquoted.
///
/// # Arguments
/// * `root` - The document's root table.
/// * `id` - The command id.
fn remove_dotted(root: &mut toml_edit::Table, id: &str) {
    let Some((group, name)) = id.split_once('.') else {
        return;
    };
    let Some(table) = root.get_mut(group).and_then(Item::as_table_like_mut) else {
        return;
    };
    table.remove(name);
    if table.is_empty() {
        root.remove(group);
    }
}

#[cfg(test)]
mod tests {
    use rustle_core::keymap::{Shortcut, ShortcutError, Taken};

    use super::*;

    fn parse_shortcut(text: &str) -> Shortcut {
        Shortcut::parse(text).unwrap()
    }

    #[test]
    fn quoted_dotted_and_listed_entries_are_read() {
        let text = "# my keys\n\"session.new\" = \"cmd-y\"\npane.close = \"\"\n\"terminal.top\" = [\"cmd-up\", \"f5\"]\n";
        let (keymap, problems) = read_keymap(text).unwrap();
        assert_eq!(
            keymap.shortcuts_of("session.new"),
            vec![parse_shortcut("cmd-y")]
        );
        assert!(keymap.shortcuts_of("pane.close").is_empty());
        assert_eq!(
            keymap.shortcuts_of("terminal.top"),
            vec![parse_shortcut("f5")]
        );
        assert_eq!(
            problems,
            vec![(
                Some(4),
                FileIssue::Keymap(KeymapProblem::Taken {
                    command: "terminal.top",
                    shortcut: parse_shortcut("cmd-up"),
                    taken: Taken::Fixed,
                })
            )]
        );
    }

    #[test]
    fn unusable_entries_are_reported_with_their_lines() {
        let text =
            "\"no.such\" = \"cmd-j\"\n\"session.new\" = 5\n\"pane.close\" = \"cmd-banana\"\n";
        let (keymap, problems) = read_keymap(text).unwrap();
        assert_eq!(keymap, Keymap::default());
        assert_eq!(
            problems,
            vec![
                (
                    Some(1),
                    FileIssue::Keymap(KeymapProblem::UnknownCommand("no.such".into()))
                ),
                (
                    Some(2),
                    FileIssue::BadValue {
                        key: "session.new".into(),
                        text: "5".into()
                    }
                ),
                (
                    Some(3),
                    FileIssue::Keymap(KeymapProblem::BadShortcut {
                        command: "pane.close".into(),
                        text: "cmd-banana".into(),
                        error: ShortcutError::UnknownKey("banana".into()),
                    })
                ),
            ]
        );
    }

    #[test]
    fn writing_keeps_comments_and_drops_overrides_back_at_default() {
        let text = "# my keys\n\"session.new\" = \"cmd-y\" # muscle memory\n\"no.such\" = \"cmd-j\"\npane.close = \"\"\n";
        let (mut keymap, _) = read_keymap(text).unwrap();
        keymap.set("session.new", vec![parse_shortcut("cmd-u")]);
        keymap.set("pane.close", vec![parse_shortcut("cmd-w")]);
        keymap.set(
            "pane.split_down",
            vec![parse_shortcut("cmd-e"), parse_shortcut("f6")],
        );
        let written = write_keymap(Some(text), &keymap).unwrap();
        assert_eq!(
            written,
            "# my keys\n\"session.new\" = \"cmd-u\" # muscle memory\n\"no.such\" = \"cmd-j\"\n\"pane.split_down\" = [\"cmd-e\", \"f6\"]\n"
        );
        assert_eq!(read_keymap(&written).unwrap().0, keymap);
    }

    #[test]
    fn an_empty_keymap_writes_an_empty_file() {
        assert_eq!(write_keymap(None, &Keymap::default()).unwrap(), "");
        let mut keymap = Keymap::default();
        keymap.set("app.gallery", vec![parse_shortcut("alt-cmd-g")]);
        assert_eq!(
            write_keymap(None, &keymap).unwrap(),
            "\"app.gallery\" = \"alt-cmd-g\"\n"
        );
    }
}
