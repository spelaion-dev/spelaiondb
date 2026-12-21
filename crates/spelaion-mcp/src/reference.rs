//! The MCP tools reference page (`docs/reference/mcp-tools.md`), written from the tool router
//! the server really serves (names, descriptions, annotations and argument schemas), so a tool or
//! an argument cannot change without the page saying so: `tests/reference.rs` compares this text
//! with the committed file (SDB-685).

use serde_json::Value;

use crate::{SpelaionMcp, with_plan_engines};

/// The whole page, with the tools in alphabetical order (the router's own) and `\n` line
/// endings. The two sentences every tool's description ends with are said once, in their own
/// section, and taken out of each tool.
pub fn render() -> String {
    let failures = failure_codes!().trim();
    let catalog = catalog_limit!().trim();
    let mut out = String::new();
    out.push_str(
        "<!-- Generated from the tool router of spelaion-mcp by `spelaion_mcp::reference`. \
         Do not edit by hand: see docs/reference/README.md. -->\n\n",
    );
    out.push_str("# MCP tools reference\n\n");
    out.push_str(
        "What an agent can call on `spelaiondb mcp`. Which connections it can reach, and whether \
         it may write on them, is decided by you; see [For AI agents (MCP)](../guide/mcp.md).\n\n",
    );
    out.push_str("## Failures\n\n");
    out.push_str(&format!(
        "Every tool's description ends with:\n\n> {failures}\n\n"
    ));
    out.push_str("## Catalog answers\n\n");
    out.push_str(&format!(
        "The tools marked *catalog* below end their description with:\n\n> {catalog}\n\n"
    ));
    out.push_str("## Tools\n\n");
    let router = with_plan_engines(SpelaionMcp::tool_router());
    for tool in router.list_all() {
        let tool = serde_json::to_value(&tool).expect("a tool is JSON");
        write_tool(&mut out, &tool, failures, catalog);
    }
    out
}

fn write_tool(out: &mut String, tool: &Value, failures: &str, catalog: &str) {
    let name = tool["name"].as_str().unwrap_or_default();
    let full = tool["description"].as_str().unwrap_or_default();
    let is_catalog = full.contains(catalog);
    let description = full.replace(failures, "").replace(catalog, "");
    out.push_str(&format!("### `{name}`\n\n"));
    out.push_str(&format!("{}\n\n", one_line(&description)));
    let mut facts = Vec::new();
    match tool["annotations"]["readOnlyHint"].as_bool() {
        Some(true) => facts.push("read-only"),
        Some(false) => facts.push("can change data"),
        None => {}
    }
    if is_catalog {
        facts.push("*catalog*");
    }
    if !facts.is_empty() {
        out.push_str(&format!("Kind: {}.\n\n", facts.join("; ")));
    }
    let schema = &tool["inputSchema"];
    let required: Vec<&str> = schema["required"]
        .as_array()
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let Some(properties) = schema["properties"]
        .as_object()
        .filter(|properties| !properties.is_empty())
    else {
        out.push_str("No arguments.\n\n");
        return;
    };
    // The schema's own order depends on a serde_json feature another crate may turn on: the
    // page lists the required arguments first, then the rest, each group by name.
    let mut properties: Vec<_> = properties.iter().collect();
    properties.sort_by_key(|(argument, _)| (!required.contains(&argument.as_str()), *argument));
    out.push_str("| Argument | Type | Required | Description |\n| --- | --- | --- | --- |\n");
    for (argument, property) in properties {
        let description = property["description"].as_str().unwrap_or_default();
        out.push_str(&format!(
            "| `{argument}` | {} | {} | {} |\n",
            type_text(property, schema),
            if required.contains(&argument.as_str()) {
                "yes"
            } else {
                "no"
            },
            one_line(description).replace('|', "\\|"),
        ));
    }
    out.push('\n');
}

/// A property's type as a person reads it: `string`, `integer`, or the values an enum allows
/// (`json` or `toon`). An optional argument's `null` is left out: the Required column says it.
fn type_text(property: &Value, schema: &Value) -> String {
    let property = resolve(property, schema);
    if let Some(values) = property["enum"].as_array() {
        return values_text(values);
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(variants) = property[key].as_array() {
            let parts: Vec<String> = variants
                .iter()
                .map(|variant| resolve(variant, schema))
                .filter(|variant| variant["type"] != "null")
                .map(|variant| match variant["enum"].as_array() {
                    Some(values) => values_text(values),
                    None => match variant["const"].as_str() {
                        Some(constant) => format!("`{constant}`"),
                        None => type_text(&variant, schema),
                    },
                })
                .collect();
            return parts.join(" or ");
        }
    }
    match &property["type"] {
        Value::String(kind) => kind.clone(),
        Value::Array(kinds) => kinds
            .iter()
            .filter_map(Value::as_str)
            .filter(|kind| *kind != "null")
            .collect::<Vec<_>>()
            .join(" or "),
        _ => "any".into(),
    }
}

/// Follows a `$ref` to the definition it names in the schema's own `$defs`.
fn resolve(property: &Value, schema: &Value) -> Value {
    let Some(reference) = property["$ref"].as_str() else {
        return property.clone();
    };
    let name = reference.rsplit('/').next().unwrap_or_default();
    schema["$defs"][name]
        .as_object()
        .map(|definition| Value::Object(definition.clone()))
        .unwrap_or_else(|| property.clone())
}

fn values_text(values: &[Value]) -> String {
    values
        .iter()
        .filter_map(Value::as_str)
        .map(|value| format!("`{value}`"))
        .collect::<Vec<_>>()
        .join(" or ")
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
