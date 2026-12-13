use std::ops::Range;

use rustle_core::config::FileIssue;
use rustle_core::settings::SettingValue;
use toml_edit::{Array, DocumentMut, ImDocument, Item, Table, TableLike, TomlError, Value};

pub type Located = (Option<usize>, FileIssue);

/// Parses a file keeping the position of every key and value.
///
/// # Arguments
/// * `text` - The file's text.
///
/// # Returns
/// The parsed document.
///
/// # Errors
/// Returns the line and reason when the text is not valid TOML.
pub fn parse(text: &str) -> Result<ImDocument<&str>, Located> {
    ImDocument::parse(text).map_err(|error| unparsable(text, &error))
}

/// Parses a file for editing.
///
/// # Arguments
/// * `text` - The file's text, or `None` for a new file.
///
/// # Returns
/// The editable document.
///
/// # Errors
/// Returns the line and reason when the text is not valid TOML.
pub fn parse_mut(text: Option<&str>) -> Result<DocumentMut, Located> {
    match text {
        Some(text) => parse(text).map(ImDocument::into_mut),
        None => Ok(DocumentMut::new()),
    }
}

/// Turns a parse error into a located issue.
///
/// # Arguments
/// * `text` - The file's text.
/// * `error` - The parser's error.
///
/// # Returns
/// The error's line and first message line.
fn unparsable(text: &str, error: &TomlError) -> Located {
    let line = error.span().map(|span| line_of(text, span.start));
    let message = error
        .message()
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_string();
    (line, FileIssue::Unparsable(message))
}

/// Counts the line a byte offset falls on.
///
/// # Arguments
/// * `text` - The file's text.
/// * `offset` - A byte offset into it.
///
/// # Returns
/// The line number, from 1.
pub fn line_of(text: &str, offset: usize) -> usize {
    text.as_bytes()
        .iter()
        .take(offset.min(text.len()))
        .filter(|byte| **byte == b'\n')
        .count()
        + 1
}

/// Finds the line of a span, when the parser kept one.
///
/// # Arguments
/// * `text` - The file's text.
/// * `span` - The span.
///
/// # Returns
/// The line number, from 1.
pub fn span_line(text: &str, span: Option<Range<usize>>) -> Option<usize> {
    span.map(|span| line_of(text, span.start))
}

/// Visits every value under a table, with its dotted path and the line of its key.
///
/// # Arguments
/// * `text` - The file's text, for lines.
/// * `table` - The table to walk.
/// * `prefix` - The table's own path, empty at the root.
/// * `known_table` - Tells whether a path names a table that is walked into.
/// * `visit` - Receives the path, the line and the item of each value or unknown table.
pub fn walk(
    text: &str,
    table: &dyn TableLike,
    prefix: &str,
    known_table: &dyn Fn(&str) -> bool,
    visit: &mut dyn FnMut(String, Option<usize>, &Item),
) {
    for (name, item) in table.iter() {
        let path = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}.{name}")
        };
        let line = table
            .key(name)
            .and_then(|key| span_line(text, key.span()))
            .or_else(|| span_line(text, item.span()));
        match item.as_table_like() {
            Some(inner) if known_table(&path) => walk(text, inner, &path, known_table, visit),
            _ => visit(path, line, item),
        }
    }
}

/// Gives a value as a person reads it in a message, without TOML's quotes around text.
///
/// # Arguments
/// * `item` - The value found in the file.
///
/// # Returns
/// The text of a string, else the value as written.
pub fn shown_value(item: &Item) -> String {
    item.as_str()
        .map_or_else(|| item.to_string().trim().to_string(), str::to_string)
}

/// Reads a plain value out of a TOML item.
///
/// # Arguments
/// * `item` - The item.
///
/// # Returns
/// The value, or `None` for tables, dates and lists holding anything but text.
pub fn setting_value(item: &Item) -> Option<SettingValue> {
    let value = item.as_value()?;
    match value {
        Value::Boolean(on) => Some(SettingValue::Bool(*on.value())),
        Value::Integer(number) => Some(SettingValue::Integer(*number.value())),
        Value::Float(number) => Some(SettingValue::Float(*number.value())),
        Value::String(text) => Some(SettingValue::Text(text.value().clone())),
        Value::Array(list) => list
            .iter()
            .map(|entry| entry.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .map(SettingValue::List),
        Value::Datetime(_) | Value::InlineTable(_) => None,
    }
}

/// Writes a plain value as a TOML value, whole numbers without a decimal point.
///
/// # Arguments
/// * `value` - The value.
///
/// # Returns
/// The TOML value.
pub fn toml_value(value: &SettingValue) -> Value {
    match value {
        SettingValue::Bool(on) => Value::from(*on),
        SettingValue::Integer(number) => Value::from(*number),
        SettingValue::Float(number) if number.fract() == 0.0 && number.abs() < 1e15 => {
            Value::from(*number as i64)
        }
        SettingValue::Float(number) => Value::from(*number),
        SettingValue::Text(text) => Value::from(text.as_str()),
        SettingValue::List(entries) => {
            Value::Array(entries.iter().map(String::as_str).collect::<Array>())
        }
    }
}

/// Finds or creates the table at a path, keeping existing tables and their comments.
///
/// # Arguments
/// * `table` - The table to start from, such as the document's root.
/// * `path` - Table names, outermost first.
///
/// # Returns
/// The table, created as needed; a non-table in the way is replaced.
pub fn table_at<'a>(table: &'a mut dyn TableLike, path: &[&str]) -> Option<&'a mut dyn TableLike> {
    let Some((name, rest)) = path.split_first() else {
        return Some(table);
    };
    let item = table.entry(name).or_insert(Item::None);
    if !item.is_table_like() {
        let mut fresh = Table::new();
        fresh.set_implicit(!rest.is_empty());
        *item = Item::Table(fresh);
    }
    table_at(item.as_table_like_mut()?, rest)
}

/// Sets a value in a table, keeping the comments around the old value.
///
/// # Arguments
/// * `table` - The table.
/// * `key` - The key.
/// * `value` - The new value.
pub fn set_value(table: &mut dyn TableLike, key: &str, mut value: Value) {
    match table.get_mut(key) {
        Some(item) => {
            if let Some(old) = item.as_value() {
                *value.decor_mut() = old.decor().clone();
            }
            *item = Item::Value(value);
        }
        None => {
            table.insert(key, Item::Value(value));
        }
    }
}
