use rustle_alias::{Alias, AliasDocument, AliasShell};
use rustle_core::config::FileIssue;
use toml_edit::{Array, ArrayOfTables, Item, Table, Value};

use crate::doc::{Located, parse, parse_mut, set_value};

const HEADER: &str = "# Rustle aliases for Windows. Change them here or in the Alias tab.\n\n";
const LIST: &str = "alias";
const NAME: &str = "name";
const COMMAND: &str = "command";
const DESCRIPTION: &str = "description";
const SHELLS: &str = "shells";
const NOT_A_LIST: &str = "aliases.toml: write each alias under its own [[alias]]";

#[derive(Debug, Clone, Copy, Default)]
pub struct TomlAliases;

impl AliasDocument for TomlAliases {
    fn read(&self, text: &str) -> Result<Vec<Alias>, String> {
        let document = parse(text).map_err(located)?;
        let list = match document.get(LIST) {
            Some(item) => Some(item.as_array_of_tables().ok_or(NOT_A_LIST)?),
            None => None,
        };
        let mut aliases: Vec<Alias> = Vec::new();
        for alias in list.into_iter().flatten().filter_map(read_alias) {
            aliases.retain(|other| other.name != alias.name);
            aliases.push(alias);
        }
        Ok(aliases)
    }

    fn write(
        &self,
        text: Option<&str>,
        previous: Option<&str>,
        alias: &Alias,
    ) -> Result<String, String> {
        let mut document = parse_mut(Some(text.unwrap_or(HEADER))).map_err(located)?;
        let list = document
            .entry(LIST)
            .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
            .as_array_of_tables_mut()
            .ok_or(NOT_A_LIST)?;
        let edited = previous.and_then(|name| {
            let named = |at: &usize| list.get(*at).and_then(name_of) == Some(name);
            (0..list.len()).rev().find(named)
        });
        match edited.and_then(|at| list.get_mut(at)) {
            Some(table) => write_alias(table, alias),
            None => {
                let mut table = Table::new();
                write_alias(&mut table, alias);
                list.push(table);
            }
        }
        Ok(document.to_string())
    }

    fn remove(&self, text: &str, name: &str) -> Result<String, String> {
        let mut document = parse_mut(Some(text)).map_err(located)?;
        if let Some(list) = document
            .get_mut(LIST)
            .and_then(Item::as_array_of_tables_mut)
        {
            list.retain(|table| name_of(table) != Some(name));
        }
        Ok(document.to_string())
    }
}

/// Returns the name of an alias.
///
/// # Arguments
/// * `table` - Its table.
///
/// # Returns
/// The name, or `None` when it is missing or not text.
fn name_of(table: &Table) -> Option<&str> {
    table.get(NAME)?.as_str()
}

/// Reads one alias.
///
/// # Arguments
/// * `table` - Its table.
///
/// # Returns
/// The alias with the shells Rustle knows, or `None` without a name and a command.
fn read_alias(table: &Table) -> Option<Alias> {
    let shells: Vec<AliasShell> = table
        .get(SHELLS)
        .and_then(Item::as_array)
        .into_iter()
        .flatten()
        .filter_map(|shell| AliasShell::from_id(shell.as_str()?))
        .collect();
    let description = table.get(DESCRIPTION).and_then(Item::as_str);
    let command = table.get(COMMAND)?.as_str()?;
    Some(Alias::new(name_of(table)?, command, description).in_shells(&shells))
}

/// Writes an alias into its table, keeping the comments around it.
///
/// # Arguments
/// * `table` - The table.
/// * `alias` - The alias.
fn write_alias(table: &mut Table, alias: &Alias) {
    set_value(table, NAME, Value::from(alias.name.as_str()));
    set_value(table, COMMAND, Value::from(alias.value.as_str()));
    match &alias.description {
        Some(description) => set_value(table, DESCRIPTION, Value::from(description.as_str())),
        None => {
            table.remove(DESCRIPTION);
        }
    }
    let shells: Array = alias.shells.iter().map(|shell| shell.id()).collect();
    set_value(table, SHELLS, Value::Array(shells));
}

/// Says where and why a file cannot be read.
///
/// # Arguments
/// * `problem` - The line and the parser's reason.
///
/// # Returns
/// The message.
fn located((line, issue): Located) -> String {
    let reason = match issue {
        FileIssue::Unparsable(reason) => reason,
        _ => String::new(),
    };
    match line {
        Some(line) => format!("aliases.toml:{line}: {reason}"),
        None => reason,
    }
}
