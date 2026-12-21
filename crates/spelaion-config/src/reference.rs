//! The configuration files reference (`docs/reference/configuration.md`), written from the JSON
//! schemas of [`crate::json_schemas`] (SDB-688). `tests/configuration_page.rs` compares it with
//! the committed page, so a key added, renamed or described differently fails
//! `cargo test -p spelaion-config` until the page is rewritten. A key's description is the doc
//! comment of its field in `model.rs` (or `types.rs`, `tunnel_draft.rs`…): write it for the
//! person who edits the file, not for the code.

use serde_json::{Map, Value};

use crate::json_schemas;

/// Where the schemas are served (ADR-115).
const SCHEMA_URL: &str = "https://spelaion.dev/schema/db";

/// The files in the order the page lists them, with the heading each one has.
const FILES: [(&str, &str); 4] = [
    ("connection", "Connection files"),
    ("tunnel", "Network profile files"),
    ("connection-types", "Connection types files"),
    ("user", "Personal configuration file"),
];

/// The whole page as Markdown, in a stable order and with nothing that changes at each release.
pub fn render() -> String {
    let schemas = json_schemas();
    let mut out = String::from(
        "# Configuration files\n\n\
         The keys of every configuration file, written from the JSON schemas the program \
         validates them with. Each file starts with a `#:schema` line that names its schema, so \
         an editor with TOML support completes and checks the keys as you type; the files the \
         program writes already have it.\n",
    );
    for (name, heading) in FILES {
        let (_, schema) = schemas
            .iter()
            .find(|(candidate, _)| *candidate == name)
            .unwrap_or_else(|| panic!("json_schemas() has no `{name}` schema"));
        out.push_str(&file(name, heading, schema));
    }
    out
}

/// One file's section: what it is, its schema's address, its keys and the tables they hold.
fn file(name: &str, heading: &str, schema: &Value) -> String {
    let mut out = format!("\n## {heading}\n\n");
    if let Some(text) = schema.get("description").and_then(Value::as_str) {
        out.push_str(&paragraph(text));
        out.push_str("\n\n");
    }
    out.push_str(&format!("Schema: `{SCHEMA_URL}/{name}.schema.json`\n"));
    out.push_str(&keys_table(schema));
    let defs = schema.get("$defs").and_then(Value::as_object);
    for (def_name, def) in sorted(defs) {
        out.push_str(&format!("\n### `{def_name}`\n\n"));
        out.push_str(&definition(def));
    }
    out
}

/// The members of an object, in name order (the order of a JSON map depends on the build).
fn sorted(map: Option<&Map<String, Value>>) -> Vec<(&String, &Value)> {
    let mut entries: Vec<_> = map.into_iter().flatten().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    entries
}

/// A definition: a table of keys, or the values a text may have.
fn definition(def: &Value) -> String {
    let mut out = String::new();
    if let Some(text) = def.get("description").and_then(Value::as_str) {
        out.push_str(&paragraph(text));
        out.push_str("\n\n");
    }
    if def.get("properties").is_some() {
        out.push_str(keys_table(def).trim_start_matches('\n'));
        return out;
    }
    let values = value_list(def);
    if values.is_empty() {
        out.push_str(&format!("Type: {}.\n", type_text(def)));
    } else {
        out.push_str("One of:\n\n");
        out.push_str(&values.join("\n"));
        out.push('\n');
    }
    out
}

/// The table of an object's keys: required ones first, then by name.
fn keys_table(object: &Value) -> String {
    let required: Vec<&str> = object
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut keys = sorted(object.get("properties").and_then(Value::as_object));
    keys.sort_by_key(|(key, _)| !required.contains(&key.as_str()));
    let mut out = String::from(
        "\n| Key | Type | Required | Default | Description |\n| --- | --- | --- | --- | --- |\n",
    );
    for (key, property) in keys {
        let default = property
            .get("default")
            .map(|value| format!("`{}`", cell(&value.to_string())))
            .unwrap_or_default();
        let description = property
            .get("description")
            .and_then(Value::as_str)
            .map(paragraph)
            .unwrap_or_default();
        out.push_str(&format!(
            "| `{key}` | {} | {} | {default} | {} |\n",
            cell(&type_text(property)),
            if required.contains(&key.as_str()) {
                "yes"
            } else {
                "no"
            },
            cell(&description),
        ));
    }
    out
}

/// The values of a text that has a fixed set: an `enum`, or a `oneOf` of them and of constants
/// with their own descriptions.
fn value_list(def: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(values) = def.get("enum").and_then(Value::as_array) {
        for value in values.iter().filter_map(Value::as_str) {
            lines.push(format!("- `{value}`"));
        }
    }
    if let Some(Value::Array(branches)) = def.get("oneOf") {
        for branch in branches {
            lines.extend(value_list(branch));
            if let Some(constant) = branch.get("const").and_then(Value::as_str) {
                let note = branch
                    .get("description")
                    .and_then(Value::as_str)
                    .map(|text| format!(": {}", paragraph(text)))
                    .unwrap_or_default();
                lines.push(format!("- `{constant}`{note}"));
            }
        }
    }
    lines
}

/// A property's type as the person editing the file reads it: `text`, `list of text`,
/// `table of …`, a named table of this page, or one of a few values. `null` is left out: a key
/// that may be absent says so in the Required column.
fn type_text(schema: &Value) -> String {
    if let Some(name) = schema
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|reference| reference.rsplit('/').next())
    {
        return format!("`{name}`");
    }
    for combinator in ["anyOf", "oneOf"] {
        if let Some(Value::Array(branches)) = schema.get(combinator) {
            let parts: Vec<String> = branches
                .iter()
                .filter(|branch| branch.get("type").and_then(Value::as_str) != Some("null"))
                .map(type_text)
                .collect();
            return parts.join(" or ");
        }
    }
    if let Some(values) = schema.get("enum").and_then(Value::as_array) {
        let values: Vec<String> = values
            .iter()
            .filter_map(Value::as_str)
            .map(|value| format!("`{value}`"))
            .collect();
        return format!("one of {}", values.join(", "));
    }
    let kinds: Vec<&str> = match schema.get("type") {
        Some(Value::String(kind)) => vec![kind.as_str()],
        Some(Value::Array(kinds)) => kinds.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let kinds: Vec<&str> = kinds.into_iter().filter(|kind| *kind != "null").collect();
    let kind = kinds.first().copied().unwrap_or("any");
    match kind {
        "string" => "text".to_string(),
        "integer" => match (schema.get("minimum"), schema.get("maximum")) {
            (Some(min), Some(max)) => format!("integer, {min} to {max}"),
            _ => "integer".to_string(),
        },
        "boolean" => "true or false".to_string(),
        "array" => format!(
            "list of {}",
            schema
                .get("items")
                .map(type_text)
                .unwrap_or_else(|| "any".to_string())
        ),
        "object" => match schema.get("additionalProperties") {
            Some(value) if value.is_object() => format!("table of {}", type_text(value)),
            _ => "table".to_string(),
        },
        other => other.to_string(),
    }
}

/// A description on one line (its line breaks are only the source's wrapping).
fn paragraph(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Text that goes in a table cell.
fn cell(text: &str) -> String {
    text.replace('|', "\\|")
}
