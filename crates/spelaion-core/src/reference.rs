//! The supported engines reference page (`docs/reference/engines.md`), written from the engine
//! catalog the "add connection" picker shows and from what the core knows about each engine
//! (its language, its read barrier, agents' writes and plans), so a new engine or a change in
//! what one can do cannot happen without the page saying so: `tests/reference.rs` compares this
//! text with the committed file (SDB-686).

use spelaion_config::Engine;

use crate::catalog::{EngineAccess, EngineCategory, EngineInfo, engine_catalog};
use crate::plan::agent_plan_engines;
use crate::{has_read_barrier, runs_agent_writes};

/// The whole page, with `\n` line endings. It reads the same on every platform: SQL Server
/// LocalDB, which the catalog lists under another name and without a driver off Windows, is
/// always written as it is on Windows with its limit said in its own column.
pub fn render_engines() -> String {
    let catalog = engine_catalog();
    let plans = agent_plan_engines();
    let mut out = String::new();
    out.push_str(
        "<!-- Generated from the engine catalog of spelaion-core by \
         `spelaion_core::reference`. Do not edit by hand: see docs/reference/README.md. -->\n\n",
    );
    out.push_str("# Supported engines\n\n");
    out.push_str(
        "The databases SpelaionDB can connect to, in the order the *Add connection* picker lists \
         them. How to add each one is in [Adding connections](../guide/connections.md).\n\n",
    );
    out.push_str("| Column | Meaning |\n| --- | --- |\n");
    for (column, meaning) in [
        (
            "Status",
            "*Available* has a driver and can be used in a connection. *Planned* is listed in the \
             picker but cannot be picked yet.",
        ),
        (
            "Reached by",
            "*network* (host and port), *file* (a database file on this computer) or *folder* \
             (a folder of files read as tables).",
        ),
        (
            "Language",
            "*Standard SQL* means the core has no dialect of its own for the engine and reads its \
             SQL by the standard's rules (statements end at `;`, strings are `'…'`, names are \
             `\"…\"`). *Own dialect* is a SQL dialect the core reads itself. *Not SQL* is queried \
             in the engine's own language.",
        ),
        (
            "Read-only and agents",
            "A read-only connection, and AI agents on the connection, are possible: the core has a \
             barrier that keeps reads from writing on this engine.",
        ),
        (
            "Agent writes",
            "An agent's write can run on this engine, in a transaction of its own, when the \
             connection allows it.",
        ),
        (
            "Agent plans",
            "An agent can ask for a normalized query plan (`explain_query` with `structured`).",
        ),
    ] {
        out.push_str(&format!("| {column} | {meaning} |\n"));
    }
    out.push('\n');
    for (category, heading) in [
        (EngineCategory::Relational, "Relational"),
        (EngineCategory::Analytical, "Analytical"),
        (EngineCategory::NoSql, "NoSQL"),
    ] {
        out.push_str(&format!("## {heading}\n\n"));
        out.push_str(
            "| Engine | Id | Status | Reached by | Port | Language | Read-only and agents | \
             Agent writes | Agent plans |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- |\n",
        );
        for info in catalog.iter().filter(|info| info.category == category) {
            write_row(&mut out, info, &plans);
        }
        out.push('\n');
    }
    out
}

fn write_row(out: &mut String, info: &EngineInfo, plans: &[Engine]) {
    // LocalDB is a SQL Server connection only on Windows (ADR-068): written as it is there.
    let localdb = info.id == "localdb";
    let engine = if localdb {
        Some(Engine::Sqlserver)
    } else {
        info.engine
    };
    let name = if localdb {
        "SQL Server LocalDB"
    } else {
        info.name
    };
    let status = match (localdb, info.engine) {
        (true, _) => "Available on Windows only",
        (false, Some(_)) => "Available",
        (false, None) => "Planned",
    };
    let id = match engine.filter(|engine| engine.as_str() != info.id) {
        Some(of) => format!("`{}` (connection of {})", info.id, of.label()),
        None => format!("`{}`", info.id),
    };
    let access = match info.access {
        EngineAccess::Network => "network",
        EngineAccess::File => "file",
        EngineAccess::Folder => "folder",
    };
    let port = info
        .default_port
        .map(|port| port.to_string())
        .unwrap_or_default();
    let (language, barrier, writes, plan) = match engine {
        None => ("", "", "", ""),
        Some(engine) => (
            if !engine.is_sql() {
                "Not SQL"
            } else if engine.reads_as_standard_sql() {
                "Standard SQL"
            } else {
                "Own dialect"
            },
            yes(has_read_barrier(engine)),
            yes(runs_agent_writes(engine)),
            yes(plans.contains(&engine)),
        ),
    };
    out.push_str(&format!(
        "| {name} | {id} | {status} | {access} | {port} | {language} | {barrier} | {writes} | {plan} |\n"
    ));
}

fn yes(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}
