//! Writes the user's `connection-types.toml` from the Settings page (ADR-029), touching only the
//! type being saved: comments and the other types stay.

use std::path::Path;

use toml_edit::{DocumentMut, Item, Table};

use crate::atomic_file::NewFileMode;
use crate::edit::{read_doc, write_doc};
use crate::error::ConfigError;
use crate::load::{CONNECTION_TYPES_FILE, validate_type, validate_types};
use crate::model::{ConnectionTypeConfig, ConnectionTypesFile, SCHEMA_VERSION};

/// Saves one personal connection type, creating the file if needed. Empty texts and a zero
/// idle time are left out, as if not set.
pub fn set_personal_type(
    user_dir: &Path,
    id: &str,
    kind: &ConnectionTypeConfig,
) -> Result<(), ConfigError> {
    let path = user_dir.join(CONNECTION_TYPES_FILE);
    let kind = tidy(kind);
    validate_type(id, &kind).map_err(|m| ConfigError::new(&path, m))?;
    let mut doc = if path.is_file() {
        read_doc(&path)?.1
    } else {
        let mut doc = DocumentMut::new();
        doc["schema_version"] = toml_edit::value(i64::from(SCHEMA_VERSION));
        doc
    };
    if !doc.contains_table("types") {
        let mut types = Table::new();
        types.set_implicit(true);
        doc["types"] = Item::Table(types);
    }
    let types = doc["types"]
        .as_table_mut()
        .ok_or_else(|| ConfigError::new(&path, "[types] is not a table"))?;
    let table = match types.get_mut(id).and_then(Item::as_table_mut) {
        Some(table) => table,
        None => {
            types.insert(id, Item::Table(Table::new()));
            types[id]
                .as_table_mut()
                .expect("the table was just inserted")
        }
    };
    let text = |table: &mut Table, key: &str, value: &Option<String>| match value {
        Some(value) => table[key] = toml_edit::value(value.as_str()),
        None => {
            table.remove(key);
        }
    };
    let flag = |table: &mut Table, key: &str, value: bool| {
        if value {
            table[key] = toml_edit::value(true);
        } else {
            table.remove(key);
        }
    };
    text(table, "name", &kind.name);
    match kind.tone {
        Some(tone) => table["tone"] = toml_edit::value(tone.as_str()),
        None => {
            table.remove("tone");
        }
    }
    text(table, "description", &kind.description);
    flag(table, "confirm_execution", kind.confirm_execution);
    flag(table, "confirm_data_changes", kind.confirm_data_changes);
    flag(table, "manual_commit", kind.manual_commit);
    flag(table, "smart_commit", kind.smart_commit);
    flag(table, "confirm_agent_writes", kind.confirm_agent_writes);
    flag(
        table,
        "waive_confirm_data_changes",
        kind.waive_confirm_data_changes,
    );
    flag(
        table,
        "waive_confirm_execution",
        kind.waive_confirm_execution,
    );
    flag(table, "waive_smart_commit", kind.waive_smart_commit);
    for (key, value) in [
        ("close_idle_after", kind.close_idle_after),
        (
            "close_idle_transaction_after",
            kind.close_idle_transaction_after,
        ),
    ] {
        match value {
            Some(seconds) => table[key] = toml_edit::value(i64::from(seconds)),
            None => {
                table.remove(key);
            }
        }
    }
    save(&path, &doc)
}

/// Removes one personal connection type (or the personal changes to a built-in or team type).
pub fn remove_personal_type(user_dir: &Path, id: &str) -> Result<(), ConfigError> {
    let path = user_dir.join(CONNECTION_TYPES_FILE);
    if !path.is_file() {
        return Ok(());
    }
    let (_, mut doc) = read_doc(&path)?;
    if let Some(types) = doc.get_mut("types").and_then(Item::as_table_mut) {
        types.remove(id);
    }
    save(&path, &doc)
}

fn tidy(kind: &ConnectionTypeConfig) -> ConnectionTypeConfig {
    let text = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(String::from)
    };
    ConnectionTypeConfig {
        name: text(&kind.name),
        tone: kind.tone,
        description: text(&kind.description),
        confirm_execution: kind.confirm_execution,
        confirm_data_changes: kind.confirm_data_changes,
        close_idle_after: kind.close_idle_after.filter(|s| *s > 0),
        close_idle_transaction_after: kind.close_idle_transaction_after.filter(|s| *s > 0),
        manual_commit: kind.manual_commit,
        smart_commit: kind.smart_commit,
        confirm_agent_writes: kind.confirm_agent_writes,
        mask_columns: kind
            .mask_columns
            .iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        waive_confirm_data_changes: kind.waive_confirm_data_changes,
        waive_confirm_execution: kind.waive_confirm_execution,
        waive_smart_commit: kind.waive_smart_commit,
    }
}

/// Which waiver [`set_personal_waiver`] sets: one of the editor's questions (ADR-098), or
/// smart commit (ADR-101).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaivedQuestion {
    DataChanges,
    Execution,
    SmartCommit,
}

/// Turns one of the editor's questions (ADR-098) or smart commit (ADR-101) off (`waived`) or
/// back on for this user on type `id`, in the personal file only, leaving the rest of the type and the file as they are.
/// A built-in type gets a personal table with just this key. Whether the type may be waived (no
/// team defines it) is the caller's to check; on a team type the key is ignored anyway.
pub fn set_personal_waiver(
    user_dir: &Path,
    id: &str,
    question: WaivedQuestion,
    waived: bool,
) -> Result<(), ConfigError> {
    let path = user_dir.join(CONNECTION_TYPES_FILE);
    validate_type(id, &ConnectionTypeConfig::default()).map_err(|m| ConfigError::new(&path, m))?;
    let key = match question {
        WaivedQuestion::DataChanges => "waive_confirm_data_changes",
        WaivedQuestion::Execution => "waive_confirm_execution",
        WaivedQuestion::SmartCommit => "waive_smart_commit",
    };
    let mut doc = if path.is_file() {
        read_doc(&path)?.1
    } else if !waived {
        return Ok(());
    } else {
        let mut doc = DocumentMut::new();
        doc["schema_version"] = toml_edit::value(i64::from(SCHEMA_VERSION));
        doc
    };
    if !doc.contains_table("types") {
        let mut types = Table::new();
        types.set_implicit(true);
        doc["types"] = Item::Table(types);
    }
    let types = doc["types"]
        .as_table_mut()
        .ok_or_else(|| ConfigError::new(&path, "[types] is not a table"))?;
    if waived {
        if types.get(id).and_then(Item::as_table).is_none() {
            types.insert(id, Item::Table(Table::new()));
        }
        let table = types[id]
            .as_table_mut()
            .ok_or_else(|| ConfigError::new(&path, format!("[types.{id}] is not a table")))?;
        table[key] = toml_edit::value(true);
    } else if let Some(table) = types.get_mut(id).and_then(Item::as_table_mut) {
        // The table stays, even empty: it may be a personal type of its own.
        table.remove(key);
    }
    save(&path, &doc)
}

/// The edited file must still load before it replaces the old one.
fn save(path: &Path, doc: &DocumentMut) -> Result<(), ConfigError> {
    let edited = doc.to_string();
    let file: ConnectionTypesFile = toml::from_str(&edited)
        .map_err(|e| ConfigError::new(path, format!("the edited file is not valid: {e}")))?;
    validate_types(path, file)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| ConfigError::new(parent, e.to_string()))?;
    }
    write_doc(path, doc, NewFileMode::OwnerOnly)
}
