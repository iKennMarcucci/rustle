use std::collections::HashMap;

use rustle_core::config::FileIssue;
use rustle_core::keymap::{Keymap, KeymapProblem, commands};
use rustle_core::platform::Platform;
use toml_edit::{Array, Item, Value};

use crate::doc::{Located, parse, parse_mut, set_value, shown_value, walk};

/// Reads the shortcut overrides from the text of a system's shortcut file.
///
/// # Arguments
/// * `platform` - The system.
/// * `text` - The file's text.
///
/// # Returns
/// The keymap and the entries that were skipped, with their lines.
///
/// # Errors
/// Returns the line and reason when the text is not valid TOML.
pub fn read_keymap(platform: Platform, text: &str) -> Result<(Keymap, Vec<Located>), Located> {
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
                    text: shown_value(item),
                },
            )),
        },
    );
    let (keymap, skipped) = Keymap::from_entries(platform, &entries);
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

/// Writes the commands whose shortcuts changed into the text of their system's file, leaving the rest as written.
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
    let platform = keymap.platform();
    let mut document = parse_mut(text)?;
    let written = match text {
        Some(text) => read_keymap(platform, text)?.0,
        None => Keymap::new(platform),
    };
    let overrides: HashMap<&str, Vec<String>> = keymap.entries().into_iter().collect();
    let root = document.as_table_mut();
    for command in commands(platform) {
        if written.shortcuts_of(command.id) == keymap.shortcuts_of(command.id) {
            continue;
        }
        match overrides.get(command.id) {
            Some(shortcuts) => write_entry(root, command.id, shortcut_value(shortcuts)),
            None => remove_entry(root, command.id),
        }
    }
    Ok(document.to_string())
}

/// Writes a command's value where the file already has its group, else as a quoted key at the top.
///
/// # Arguments
/// * `root` - The document's root table.
/// * `id` - The command id.
/// * `value` - The new value.
fn write_entry(root: &mut toml_edit::Table, id: &str, value: Value) {
    let group = id
        .split_once('.')
        .and_then(|(group, name)| Some((root.get_mut(group)?.as_table_like_mut()?, name)));
    match group {
        Some((table, name)) => {
            set_value(table, name, value);
            root.remove(id);
        }
        None => set_value(root, id, value),
    }
}

/// Removes a command written as a quoted key or under its group.
///
/// # Arguments
/// * `root` - The document's root table.
/// * `id` - The command id.
fn remove_entry(root: &mut toml_edit::Table, id: &str) {
    root.remove(id);
    remove_dotted(root, id);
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

/// Removes a command written with dotted keys or in its group's table, dropping the group once empty unless it carries a comment.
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
    let commented = root
        .get(group)
        .and_then(Item::as_table)
        .and_then(|table| table.decor().prefix())
        .and_then(|prefix| prefix.as_str())
        .is_some_and(|prefix| prefix.contains('#'));
    if root
        .get(group)
        .and_then(Item::as_table_like)
        .is_some_and(|table| table.is_empty())
        && !commented
    {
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
        let (keymap, problems) = read_keymap(Platform::MacOs, text).unwrap();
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
        let (keymap, problems) = read_keymap(Platform::MacOs, text).unwrap();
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
        let (mut keymap, _) = read_keymap(Platform::MacOs, text).unwrap();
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
        assert_eq!(read_keymap(Platform::MacOs, &written).unwrap().0, keymap);
    }

    #[test]
    fn only_changed_commands_are_touched_and_tables_keep_their_comments() {
        let text = "# My shortcuts\n[pane]\nsplit_right = [\"cmd-d\", \"cmd-e\"] # two\n\n# zoom\n[view]\nzoom_in = \"hyper-z\"\nzoom_out = \"cmd-j\"\n";
        let (mut keymap, _) = read_keymap(Platform::MacOs, text).unwrap();
        keymap.set(
            "pane.split_right",
            vec![parse_shortcut("cmd-d"), parse_shortcut("cmd-t")],
        );
        keymap.set("session.new", Vec::new());
        keymap.set("view.zoom_out", vec![parse_shortcut("cmd--")]);
        let written = write_keymap(Some(text), &keymap).unwrap();
        assert_eq!(
            written,
            "\"session.new\" = \"\"\n# My shortcuts\n[pane]\nsplit_right = [\"cmd-d\", \"cmd-t\"] # two\n\n# zoom\n[view]\nzoom_in = \"hyper-z\"\n"
        );
        assert_eq!(read_keymap(Platform::MacOs, &written).unwrap().0, keymap);
        let mut reset = keymap.clone();
        reset.set("pane.split_right", vec![parse_shortcut("cmd-d")]);
        let again = write_keymap(Some(&written), &reset).unwrap();
        assert!(again.contains("# My shortcuts\n[pane]\n"), "{again}");
        assert!(!again.contains("split_right"), "{again}");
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
