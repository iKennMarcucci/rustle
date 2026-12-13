use rustle_core::color::Rgba;
use rustle_core::config::FileIssue;
use rustle_core::theme::{ANSI_NAMES, Appearance, StatusColors, ThemeBase, default_status};
use toml_edit::{DocumentMut, Item, Table, TableLike, value};

use crate::doc::{Located, parse, span_line, walk};

const NAME: &str = "name";
const APPEARANCE: &str = "appearance";
const BACKGROUND: &str = "background";
const FOREGROUND: &str = "foreground";
const ACCENT: &str = "accent";
const ANSI: &str = "ansi";
const STATUS: &str = "status";
const STATUS_NAMES: [&str; 4] = ["success", "warn", "error", "info"];
const DARK: &str = "dark";
const LIGHT: &str = "light";

/// Reads a theme from the text of its file.
///
/// # Arguments
/// * `text` - The file's text.
///
/// # Returns
/// The theme and the keys that were skipped, with their lines.
///
/// # Errors
/// Returns every missing or unusable required value, or the parse error.
pub fn read_theme(text: &str) -> Result<(ThemeBase, Vec<Located>), Vec<Located>> {
    let document = parse(text).map_err(|error| vec![error])?;
    let root = document.as_table();
    let mut errors = Vec::new();
    let mut notes = Vec::new();
    walk(
        text,
        root,
        "",
        &|path| path == ANSI || path == STATUS,
        &mut |path, line, _| {
            if !is_theme_key(&path) {
                notes.push((line, FileIssue::UnknownKey(path)));
            }
        },
    );
    let name = match root.get(NAME).and_then(Item::as_str).map(str::trim) {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => {
            errors.push(missing_or_bad(text, root, NAME));
            String::new()
        }
    };
    let appearance = match root.get(APPEARANCE).and_then(Item::as_str) {
        Some(DARK) => Appearance::Dark,
        Some(LIGHT) => Appearance::Light,
        _ => {
            errors.push(missing_or_bad(text, root, APPEARANCE));
            Appearance::Dark
        }
    };
    let mut color = |table: &dyn TableLike, key: &str, path: &str| match table
        .get(key)
        .and_then(Item::as_str)
        .and_then(Rgba::parse)
    {
        Some(color) => color,
        None => {
            errors.push(missing_or_bad_at(text, table, key, path));
            Rgba::BLACK
        }
    };
    let background = color(root, BACKGROUND, BACKGROUND);
    let foreground = color(root, FOREGROUND, FOREGROUND);
    let accent = color(root, ACCENT, ACCENT);
    let empty = Table::new();
    let ansi_table = root
        .get(ANSI)
        .and_then(Item::as_table_like)
        .unwrap_or(&empty);
    let ansi = ANSI_NAMES.map(|name| color(ansi_table, name, &format!("{ANSI}.{name}")));
    let defaults = default_status(appearance);
    let status_table = root
        .get(STATUS)
        .and_then(Item::as_table_like)
        .unwrap_or(&empty);
    let mut status_color = |key: &str, fallback: Rgba| {
        if status_table.get(key).is_none() {
            return fallback;
        }
        color(status_table, key, &format!("{STATUS}.{key}"))
    };
    let status = StatusColors {
        success: status_color(STATUS_NAMES[0], defaults.success),
        warn: status_color(STATUS_NAMES[1], defaults.warn),
        error: status_color(STATUS_NAMES[2], defaults.error),
        info: status_color(STATUS_NAMES[3], defaults.info),
    };
    if !errors.is_empty() {
        return Err(errors);
    }
    let base = ThemeBase {
        name,
        appearance,
        background,
        foreground,
        accent,
        ansi,
        status,
    };
    Ok((base, notes))
}

/// Writes a theme as the text of its file.
///
/// # Arguments
/// * `theme` - The theme.
///
/// # Returns
/// The file's text, status colors included.
pub fn write_theme(theme: &ThemeBase) -> String {
    let mut document = DocumentMut::new();
    document[NAME] = value(theme.name.trim());
    document[APPEARANCE] = value(match theme.appearance {
        Appearance::Dark => DARK,
        Appearance::Light => LIGHT,
    });
    document[BACKGROUND] = value(theme.background.to_hex());
    document[FOREGROUND] = value(theme.foreground.to_hex());
    document[ACCENT] = value(theme.accent.to_hex());
    let mut ansi = Table::new();
    for (name, color) in ANSI_NAMES.iter().zip(theme.ansi) {
        ansi[name] = value(color.to_hex());
    }
    document[ANSI] = Item::Table(ansi);
    let mut status = Table::new();
    let colors = [
        theme.status.success,
        theme.status.warn,
        theme.status.error,
        theme.status.info,
    ];
    for (name, color) in STATUS_NAMES.iter().zip(colors) {
        status[name] = value(color.to_hex());
    }
    document[STATUS] = Item::Table(status);
    document.to_string()
}

/// Tells whether a dotted path is one a theme file uses.
///
/// # Arguments
/// * `path` - The path.
///
/// # Returns
/// True for the name, appearance, the three base colors, the ANSI and the status colors.
fn is_theme_key(path: &str) -> bool {
    match path.split_once('.') {
        None => [NAME, APPEARANCE, BACKGROUND, FOREGROUND, ACCENT].contains(&path),
        Some((ANSI, name)) => ANSI_NAMES.contains(&name),
        Some((STATUS, name)) => STATUS_NAMES.contains(&name),
        Some(_) => false,
    }
}

/// Describes a required root key that is missing or unusable.
///
/// # Arguments
/// * `text` - The file's text, for lines.
/// * `root` - The root table.
/// * `key` - The key.
///
/// # Returns
/// The located issue.
fn missing_or_bad(text: &str, root: &dyn TableLike, key: &str) -> Located {
    missing_or_bad_at(text, root, key, key)
}

/// Describes a required key that is missing or unusable.
///
/// # Arguments
/// * `text` - The file's text, for lines.
/// * `table` - The table that should hold it.
/// * `key` - The key inside the table.
/// * `path` - The key's dotted path, for the message.
///
/// # Returns
/// `MissingValue` without a line, or `BadValue` at the value's line.
fn missing_or_bad_at(text: &str, table: &dyn TableLike, key: &str, path: &str) -> Located {
    match table.get(key) {
        None => (None, FileIssue::MissingValue(path.to_string())),
        Some(item) => (
            span_line(text, item.span()),
            FileIssue::BadValue {
                key: path.to_string(),
                text: item.to_string().trim().to_string(),
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use rustle_core::theme::{dark_base, light_base};

    use super::*;

    #[test]
    fn a_written_theme_reads_back_the_same() {
        let mut theme = dark_base();
        theme.name = "Dark copy".into();
        assert_eq!(read_theme(&write_theme(&theme)), Ok((theme, Vec::new())));
        let text = write_theme(&light_base());
        let (read, notes) = read_theme(&text).unwrap();
        assert!(notes.is_empty());
        assert_eq!(write_theme(&read), text);
    }

    #[test]
    fn the_file_layout_is_the_documented_one() {
        let text = write_theme(&dark_base());
        assert!(
            text.starts_with(
                "name = \"Rustle Dark\"\nappearance = \"dark\"\nbackground = \"#0A0C0F\"\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("\n[ansi]\nblack = \"#5C6370\"\nred = "),
            "{text}"
        );
        assert!(text.contains("\n[status]\nsuccess = "), "{text}");
    }

    #[test]
    fn status_colors_are_optional_and_default_by_appearance() {
        let mut text = write_theme(&light_base());
        let start = text.find("\n[status]").unwrap();
        text.truncate(start + 1);
        text.push_str("[status]\nerror = \"#FF0000\"\n");
        let (theme, notes) = read_theme(&text).unwrap();
        assert!(notes.is_empty());
        assert_eq!(
            theme.status.success,
            default_status(Appearance::Light).success
        );
        assert_eq!(theme.status.error.to_hex(), "#FF0000");
    }

    #[test]
    fn missing_and_bad_values_are_all_reported() {
        let text = "name = \"Bad\"\nappearance = \"dim\"\nbackground = \"#12\"\nforeground = \"#FFFFFF\"\n[ansi]\nblack = \"#000000\"\n";
        let errors = read_theme(text).unwrap_err();
        assert_eq!(
            errors[0],
            (
                Some(2),
                FileIssue::BadValue {
                    key: "appearance".into(),
                    text: "\"dim\"".into()
                }
            )
        );
        assert_eq!(
            errors[1],
            (
                Some(3),
                FileIssue::BadValue {
                    key: "background".into(),
                    text: "\"#12\"".into()
                }
            )
        );
        assert_eq!(errors[2], (None, FileIssue::MissingValue("accent".into())));
        assert_eq!(
            errors[3],
            (None, FileIssue::MissingValue("ansi.red".into()))
        );
        assert_eq!(errors.len(), 2 + 1 + 15);
        assert_eq!(
            read_theme("name = \"\"\n").unwrap_err()[0],
            (
                Some(1),
                FileIssue::BadValue {
                    key: "name".into(),
                    text: "\"\"".into()
                }
            )
        );
    }

    #[test]
    fn unknown_keys_are_notes_not_errors() {
        let mut text = write_theme(&dark_base());
        text = text.replacen("accent = ", "font = \"Menlo\"\naccent = ", 1);
        text.push_str("orange = \"#FFA500\"\n");
        let (theme, notes) = read_theme(&text).unwrap();
        assert_eq!(theme, dark_base());
        assert_eq!(
            notes,
            vec![
                (Some(5), FileIssue::UnknownKey("font".into())),
                (Some(31), FileIssue::UnknownKey("status.orange".into())),
            ]
        );
    }
}
