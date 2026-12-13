use rustle_core::color::Rgba;
use rustle_core::config::{FileIssue, ImportNote, Imported};
use rustle_core::theme::{Appearance, ThemeBase, default_status};

use crate::doc::Located;

const ANSI_KEYS: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];
const TERMINAL_COLORS: &str = "terminal_colors";
const NORMAL: &str = "normal";
const BRIGHT: &str = "bright";
const ACCENT: &str = "accent";
const BACKGROUND: &str = "background";
const FOREGROUND: &str = "foreground";
const DETAILS: &str = "details";
const BACKGROUND_IMAGE: &str = "background_image";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Node {
    key: String,
    line: usize,
    value: Option<String>,
    children: Vec<Node>,
}

impl Node {
    /// Finds a direct child by key.
    ///
    /// # Arguments
    /// * `key` - The key.
    ///
    /// # Returns
    /// The child, or `None`.
    fn child(&self, key: &str) -> Option<&Node> {
        self.children.iter().find(|child| child.key == key)
    }
}

/// Reads a Warp theme file into a Rustle theme.
///
/// # Arguments
/// * `text` - The YAML text, in the subset Warp themes use.
/// * `name` - The name to give the theme, such as the file's name.
///
/// # Returns
/// The theme with notes on what was changed or left out.
///
/// # Errors
/// Returns every unparsable line and every missing or unusable color.
pub fn read_warp(text: &str, name: &str) -> Result<Imported, Vec<Located>> {
    let root = parse_tree(text)?;
    let mut errors = Vec::new();
    let mut notes = Vec::new();
    for node in &root.children {
        match node.key.as_str() {
            ACCENT | BACKGROUND | FOREGROUND | DETAILS | TERMINAL_COLORS => {}
            BACKGROUND_IMAGE => notes.push((Some(node.line), ImportNote::BackgroundImage)),
            other => notes.push((Some(node.line), ImportNote::SkippedKey(other.to_string()))),
        }
    }
    let accent = gradient_color(
        &root,
        ACCENT,
        ImportNote::GradientAccent,
        &mut notes,
        &mut errors,
    );
    let background = gradient_color(
        &root,
        BACKGROUND,
        ImportNote::GradientBackground,
        &mut notes,
        &mut errors,
    );
    let foreground = color(root.child(FOREGROUND), FOREGROUND, &mut errors);
    let palette = root.child(TERMINAL_COLORS);
    if let Some(palette) = palette {
        for child in palette
            .children
            .iter()
            .filter(|child| child.key != NORMAL && child.key != BRIGHT)
        {
            notes.push((
                Some(child.line),
                ImportNote::SkippedKey(format!("{TERMINAL_COLORS}.{}", child.key)),
            ));
        }
    }
    let mut ansi = [Rgba::BLACK; 16];
    for (offset, group) in [(0, NORMAL), (8, BRIGHT)] {
        let node = palette.and_then(|palette| palette.child(group));
        for (index, key) in ANSI_KEYS.iter().enumerate() {
            let path = format!("{TERMINAL_COLORS}.{group}.{key}");
            ansi[offset + index] = color(node.and_then(|node| node.child(key)), &path, &mut errors);
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let appearance = appearance(&root, background, &mut notes);
    Ok(Imported {
        base: ThemeBase {
            name: name.trim().to_string(),
            appearance,
            background,
            foreground,
            accent,
            ansi,
            status: default_status(appearance),
        },
        notes,
    })
}

/// Reads the appearance from `details`, or guesses it from the background.
///
/// # Arguments
/// * `root` - The parsed file.
/// * `background` - The background color.
/// * `notes` - Receives a note when the appearance is guessed.
///
/// # Returns
/// Dark for `darker`, light for `lighter`, else the one the background looks like.
fn appearance(
    root: &Node,
    background: Rgba,
    notes: &mut Vec<(Option<usize>, ImportNote)>,
) -> Appearance {
    let details = root.child(DETAILS);
    match details.and_then(|node| node.value.as_deref()) {
        Some("darker") => Appearance::Dark,
        Some("lighter") => Appearance::Light,
        _ => {
            let guessed = if background.contrast(Rgba::BLACK) >= background.contrast(Rgba::WHITE) {
                Appearance::Light
            } else {
                Appearance::Dark
            };
            notes.push((
                details.map(|node| node.line),
                ImportNote::AppearanceGuessed(guessed),
            ));
            guessed
        }
    }
}

/// Reads a color that may be given as a gradient, taking the gradient's first color.
///
/// # Arguments
/// * `root` - The parsed file.
/// * `key` - The top-level key.
/// * `note` - The note to add for a gradient.
/// * `notes` - Receives the note.
/// * `errors` - Receives a missing or unusable color.
///
/// # Returns
/// The color, or black after an error.
fn gradient_color(
    root: &Node,
    key: &str,
    note: ImportNote,
    notes: &mut Vec<(Option<usize>, ImportNote)>,
    errors: &mut Vec<Located>,
) -> Rgba {
    let node = root.child(key);
    match node.and_then(|node| node.children.first()) {
        Some(first) => {
            notes.push((node.map(|node| node.line), note));
            color(Some(first), &format!("{key}.{}", first.key), errors)
        }
        None => color(node, key, errors),
    }
}

/// Reads a color value.
///
/// # Arguments
/// * `node` - The node holding it, if any.
/// * `path` - Its dotted path, for errors.
/// * `errors` - Receives a missing or unusable color.
///
/// # Returns
/// The color, or black after an error.
fn color(node: Option<&Node>, path: &str, errors: &mut Vec<Located>) -> Rgba {
    let Some(node) = node else {
        errors.push((None, FileIssue::MissingValue(path.to_string())));
        return Rgba::BLACK;
    };
    match node.value.as_deref().and_then(Rgba::parse) {
        Some(color) => color,
        None => {
            errors.push((
                Some(node.line),
                FileIssue::BadValue {
                    key: path.to_string(),
                    text: node.value.clone().unwrap_or_default(),
                },
            ));
            Rgba::BLACK
        }
    }
}

/// Parses indented `key: value` lines into a tree.
///
/// # Arguments
/// * `text` - The YAML text.
///
/// # Returns
/// A root node whose children are the top-level keys.
///
/// # Errors
/// Returns each line that is not a `key: value` or `key:` line.
fn parse_tree(text: &str) -> Result<Node, Vec<Located>> {
    let mut stack: Vec<(usize, Node)> = vec![(
        0,
        Node {
            key: String::new(),
            line: 0,
            value: None,
            children: Vec::new(),
        },
    )];
    let mut errors = Vec::new();
    for (index, raw) in text.split('\n').enumerate() {
        let line = index + 1;
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let trimmed = raw.trim_start_matches(' ');
        if trimmed.trim().is_empty() || trimmed.starts_with('#') || trimmed.trim() == "---" {
            continue;
        }
        let Some((key, value)) = split_entry(trimmed) else {
            errors.push((
                Some(line),
                FileIssue::Unparsable(trimmed.trim().to_string()),
            ));
            continue;
        };
        let indent = raw.len() - trimmed.len();
        while stack.len() > 1 && stack.last().is_some_and(|(depth, _)| *depth >= indent) {
            fold(&mut stack);
        }
        stack.push((
            indent,
            Node {
                key,
                line,
                value,
                children: Vec::new(),
            },
        ));
    }
    while stack.len() > 1 {
        fold(&mut stack);
    }
    match (errors.is_empty(), stack.pop()) {
        (true, Some((_, root))) => Ok(root),
        _ => Err(errors),
    }
}

/// Moves the innermost open node into its parent.
///
/// # Arguments
/// * `stack` - The open nodes, outermost first.
fn fold(stack: &mut Vec<(usize, Node)>) {
    if let Some((_, node)) = stack.pop()
        && let Some((_, parent)) = stack.last_mut()
    {
        parent.children.push(node);
    }
}

/// Splits a line into its key and its value, without quotes or a trailing comment.
///
/// # Arguments
/// * `line` - The line without its indentation.
///
/// # Returns
/// The key and the value, `None` for a key that opens a map; `None` for a line that is not an entry.
fn split_entry(line: &str) -> Option<(String, Option<String>)> {
    let (key, rest) = if let Some(quoted) = line.strip_prefix(['"', '\'']) {
        let quote = line.chars().next()?;
        let end = quoted.find(quote)?;
        let rest = quoted[end + 1..].trim_start().strip_prefix(':')?;
        (quoted[..end].to_string(), rest)
    } else {
        let colon = line
            .find(": ")
            .or_else(|| line.trim_end().strip_suffix(':').map(str::len))?;
        (line[..colon].trim().to_string(), &line[colon + 1..])
    };
    if key.is_empty() || key.starts_with("- ") {
        return None;
    }
    Some((key, scalar(rest.trim())))
}

/// Reads a scalar value: quoted, a bare hex color, or bare text up to a comment.
///
/// # Arguments
/// * `text` - The text after the colon, trimmed.
///
/// # Returns
/// The value, or `None` when nothing but a comment follows.
fn scalar(text: &str) -> Option<String> {
    if let Some(inner) = text.strip_prefix('\'') {
        return single_quoted(inner);
    }
    if let Some(inner) = text.strip_prefix('"') {
        let end = inner.find('"')?;
        return Some(inner[..end].replace("\\\\", "\\"));
    }
    let bare_hex = text.split_whitespace().next().filter(|word| {
        word.strip_prefix('#').is_some_and(|digits| {
            matches!(digits.len(), 6 | 8) && digits.chars().all(|c| c.is_ascii_hexdigit())
        })
    });
    if let Some(hex) = bare_hex {
        return Some(hex.to_string());
    }
    let value = match text.find(" #") {
        Some(comment) => &text[..comment],
        None if text.starts_with('#') => "",
        None => text,
    };
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// Reads the body of a single-quoted scalar, where `''` stands for one quote.
///
/// # Arguments
/// * `inner` - The text after the opening quote.
///
/// # Returns
/// The value, or `None` when the closing quote is missing.
fn single_quoted(inner: &str) -> Option<String> {
    let mut value = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(character) = chars.next() {
        if character != '\'' {
            value.push(character);
        } else if chars.peek() == Some(&'\'') {
            chars.next();
            value.push('\'');
        } else {
            return Some(value);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOLARIZED: &str = "# A theme written for these tests\n---\naccent: '#268bd2'\nbackground: '#002b36'\nforeground: \"#839496\"\ndetails: darker # dark\nterminal_colors:\n  normal:\n    black: '#073642'\n    red: '#dc322f'\n    green: '#859900'\n    yellow: '#b58900'\n    blue: '#268bd2'\n    magenta: '#d33682'\n    cyan: '#2aa198'\n    white: '#eee8d5'\n  bright:\n    black: '#002b36'\n    red: '#cb4b16'\n    green: '#586e75'\n    yellow: '#657b83'\n    blue: '#839496'\n    magenta: '#6c71c4'\n    cyan: '#93a1a1'\n    white: '#fdf6e3'\n";

    #[test]
    fn a_plain_theme_is_read_with_no_notes() {
        let imported = read_warp(SOLARIZED, "Solarized").unwrap();
        assert!(imported.notes.is_empty(), "{:?}", imported.notes);
        let base = imported.base;
        assert_eq!(base.name, "Solarized");
        assert_eq!(base.appearance, Appearance::Dark);
        assert_eq!(base.accent.to_hex(), "#268BD2");
        assert_eq!(base.foreground.to_hex(), "#839496");
        assert_eq!(base.ansi[1].to_hex(), "#DC322F");
        assert_eq!(base.ansi[15].to_hex(), "#FDF6E3");
        assert_eq!(base.status, default_status(Appearance::Dark));
    }

    #[test]
    fn crlf_bare_and_quoted_scalars_read_alike() {
        let bare = SOLARIZED.replace(['\'', '"'], "");
        let crlf = SOLARIZED.replace('\n', "\r\n");
        let plain = read_warp(SOLARIZED, "x").unwrap().base;
        assert_eq!(read_warp(&bare, "x").unwrap().base, plain);
        assert_eq!(read_warp(&crlf, "x").unwrap().base, plain);
    }

    #[test]
    fn gradients_take_their_first_color_and_images_are_left_out() {
        let text = SOLARIZED
            .replace("accent: '#268bd2'\n", "accent:\n  left: '#ff0000'\n  right: '#00ff00'\n")
            .replace("background: '#002b36'\n", "background:\n  top: '#101010'\n  bottom: '#202020'\nbackground_image:\n  path: 'stars.jpg'\n  opacity: 60\n");
        let imported = read_warp(&text, "Sky").unwrap();
        assert_eq!(imported.base.accent.to_hex(), "#FF0000");
        assert_eq!(imported.base.background.to_hex(), "#101010");
        assert_eq!(
            imported.notes,
            vec![
                (Some(9), ImportNote::BackgroundImage),
                (Some(3), ImportNote::GradientAccent),
                (Some(6), ImportNote::GradientBackground),
            ]
        );
    }

    #[test]
    fn without_details_the_appearance_comes_from_the_background() {
        let dark = SOLARIZED.replace("details: darker # dark\n", "");
        let imported = read_warp(&dark, "x").unwrap();
        assert_eq!(imported.base.appearance, Appearance::Dark);
        assert_eq!(
            imported.notes,
            vec![(None, ImportNote::AppearanceGuessed(Appearance::Dark))]
        );
        let light = dark.replace("background: '#002b36'", "background: '#fdf6e3'");
        let imported = read_warp(&light, "x").unwrap();
        assert_eq!(imported.base.appearance, Appearance::Light);
        assert_eq!(imported.base.status, default_status(Appearance::Light));
    }

    #[test]
    fn unknown_keys_are_skipped_with_a_note() {
        let text = format!("name: 'Mine'\n{SOLARIZED}  dim:\n    black: '#000000'\n");
        let imported = read_warp(&text, "File name").unwrap();
        assert_eq!(imported.base.name, "File name");
        assert_eq!(
            imported.notes,
            vec![
                (Some(1), ImportNote::SkippedKey("name".into())),
                (
                    Some(27),
                    ImportNote::SkippedKey("terminal_colors.dim".into())
                ),
            ]
        );
    }

    #[test]
    fn missing_and_bad_colors_are_errors_with_their_lines() {
        let text = SOLARIZED
            .replace("    red: '#dc322f'\n", "")
            .replace("foreground: \"#839496\"", "foreground: 'teal'");
        let errors = read_warp(&text, "x").unwrap_err();
        assert_eq!(
            errors,
            vec![
                (
                    Some(5),
                    FileIssue::BadValue {
                        key: "foreground".into(),
                        text: "teal".into()
                    }
                ),
                (
                    None,
                    FileIssue::MissingValue("terminal_colors.normal.red".into())
                ),
            ]
        );
        let errors = read_warp("accent '#fff'\n", "x").unwrap_err();
        assert_eq!(
            errors,
            vec![(Some(1), FileIssue::Unparsable("accent '#fff'".into()))]
        );
    }

    #[test]
    fn comments_and_quotes_inside_values_are_handled() {
        assert_eq!(scalar("'it''s' # note"), Some("it's".into()));
        assert_eq!(scalar("#ff00aa # pink"), Some("#ff00aa".into()));
        assert_eq!(scalar("# just a comment"), None);
        assert_eq!(scalar("darker # dark"), Some("darker".into()));
        assert_eq!(scalar("\"a\\\\b\""), Some("a\\b".into()));
        assert_eq!(scalar("'open"), None);
    }
}
