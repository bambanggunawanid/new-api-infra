//! Changes single values in Codex's `config.toml` and keeps comments, order and everything else.

use serde_json::Value;
use toml_edit::{DocumentMut, Item, Table};

use super::SetupError;

pub(super) fn parse(text: &str) -> Result<DocumentMut, SetupError> {
    text.parse()
        .map_err(|error: toml_edit::TomlError| SetupError::OtherSyntax(crate::text::short_line(error.message(), 200)))
}

/// The text of a changed file, with the line ends that it had.
pub(super) fn text(all: &DocumentMut, old: &str) -> String {
    crate::text::line_ends_like(old, &all.to_string())
}

/// The text of a TOML file with these entries.
pub(super) fn text_with(text: &str, entries: &[(Vec<String>, Value)]) -> Result<String, SetupError> {
    let mut all = parse(text)?;
    for (path, value) in entries {
        set(&mut all, path, value)?;
    }
    Ok(self::text(&all, text))
}

fn item(value: &Value) -> Item {
    match value {
        Value::Bool(yes) => toml_edit::value(*yes),
        Value::Array(list) => {
            let list: toml_edit::Array = list.iter().filter_map(Value::as_str).collect();
            toml_edit::value(list)
        }
        Value::String(text) => toml_edit::value(text.as_str()),
        other => toml_edit::value(other.to_string()),
    }
}

/// Whether there is a value or a table of this name.
pub(super) fn has(all: &DocumentMut, path: &[String]) -> bool {
    let mut item = all.as_item();
    path.iter().all(|name| item.get(name).map(|inner| item = inner).is_some())
}

/// The value without the comments around it.
pub(super) fn get(all: &DocumentMut, path: &[String]) -> Option<String> {
    let mut item = all.as_item();
    for name in path {
        item = item.get(name)?;
    }
    let mut value = item.as_value()?.clone();
    value.decor_mut().clear();
    Some(value.to_string())
}

/// Sets a value. Gives the outermost table that was made for it.
pub(super) fn set(all: &mut DocumentMut, path: &[String], value: &Value) -> Result<Option<Vec<String>>, SetupError> {
    let Some((name, above)) = path.split_last() else { return Ok(None) };
    let mut table = all.as_table_mut();
    let mut made = None;
    for (depth, part) in above.iter().enumerate() {
        if !table.contains_key(part) {
            let mut new = Table::new();
            // `[model_providers]` alone says nothing.
            new.set_implicit(depth + 1 < above.len() && depth == 0);
            table.insert(part, Item::Table(new));
            made.get_or_insert_with(|| path[..=depth].to_vec());
        }
        table = table
            .get_mut(part)
            .and_then(Item::as_table_mut)
            .ok_or_else(|| SetupError::OtherForm(path[..=depth].join(".")))?;
    }
    match table.get_mut(name) {
        Some(Item::Value(place)) => {
            let decor = place.decor().clone();
            if let Item::Value(mut new) = item(value) {
                *new.decor_mut() = decor;
                *place = new;
            }
        }
        Some(_) => return Err(SetupError::OtherForm(path.join("."))),
        None => {
            table.insert(name, item(value));
        }
    }
    Ok(made)
}

pub(super) fn restore(all: &mut DocumentMut, path: &[String], old: Option<&str>) {
    let Some((name, above)) = path.split_last() else { return };
    let mut table = all.as_table_mut();
    for part in above {
        match table.get_mut(part).and_then(Item::as_table_mut) {
            Some(inner) => table = inner,
            None => return,
        }
    }
    match old.and_then(|raw| raw.parse::<toml_edit::Value>().ok()) {
        Some(mut old) => {
            if let Some(Item::Value(place)) = table.get_mut(name) {
                *old.decor_mut() = place.decor().clone();
                *place = old;
            }
        }
        None => {
            table.remove(name);
        }
    }
}

/// Removes a table that we made, as far as nothing else was put in.
pub(super) fn prune(all: &mut DocumentMut, path: &[String]) {
    fn empty(item: &mut Item) -> bool {
        let Some(table) = item.as_table_mut() else { return false };
        let names: Vec<String> = table.iter().map(|(name, _)| name.to_owned()).collect();
        for name in names {
            if table.get_mut(&name).is_some_and(empty) {
                table.remove(&name);
            }
        }
        table.is_empty()
    }
    let Some((name, above)) = path.split_last() else { return };
    let mut table = all.as_table_mut();
    for part in above {
        match table.get_mut(part).and_then(Item::as_table_mut) {
            Some(inner) => table = inner,
            None => return,
        }
    }
    if table.get_mut(name).is_some_and(empty) {
        table.remove(name);
    }
}
