//! Runs the statements agents sent, as an audit log recorded them, through the agents' function
//! list (ADR-072, "What would change this"), and counts the refusals by function. It prints
//! only counts and function names, never a statement: an audit log is private.
//!
//! ```text
//! cargo run -p spelaion-core --example replay_agent_functions -- \
//!     [--engine postgres] [--connection NAME]... [--list FILE] STATE_DB...
//! ```
//!
//! Each `STATE_DB` is a `state.db` (`<user dir>/db/state.db`); `--list` reads more of them from
//! a file, one path per line. Its `audit` rows of `run_query`
//! and `explain_query` go through `classify_agent_read`, and those of `execute_write` through
//! `check_agent_write`, as the engine's agents get them, with no `[mcp] functions` of a
//! connection. The audit does not record a connection's engine: `--connection` (repeated) keeps
//! only the connections that are of `--engine`; without it every row is replayed.

use std::collections::{BTreeMap, BTreeSet};

use spelaion_core::{
    AgentFunctions, ReadError, WriteError, check_agent_write, classify_agent_read,
};

#[derive(Default)]
struct Counts {
    rows: usize,
    distinct: BTreeSet<(String, String)>,
    /// Refused by today's check (the classifier, the write barrier, the refused names).
    refused_today: usize,
    passed: usize,
    refused_by_list: usize,
    /// Function → (statements, distinct statements, connections).
    functions: BTreeMap<String, (usize, BTreeSet<String>, BTreeSet<String>)>,
    /// Connection → statements the list refuses.
    connections: BTreeMap<String, (usize, usize)>,
}

fn main() {
    let mut engine = "postgres".to_string();
    let mut connections = BTreeSet::new();
    let mut files = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--engine" => engine = args.next().expect("--engine NAME"),
            "--connection" => {
                connections.insert(args.next().expect("--connection NAME"));
            }
            "--list" => {
                let list = std::fs::read_to_string(args.next().expect("--list FILE"))
                    .expect("the list of files");
                files.extend(
                    list.lines()
                        .filter(|l| !l.trim().is_empty())
                        .map(String::from),
                );
            }
            _ => files.push(arg),
        }
    }
    let dialect = spelaion_dialect::for_engine(&engine).expect("a known engine");
    let none = AgentFunctions::default();
    let mut counts = Counts::default();
    let mut unreadable = 0;
    for file in &files {
        let Ok(db) =
            rusqlite::Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        else {
            unreadable += 1;
            continue;
        };
        let Ok(mut query) = db.prepare(
            "select connection, tool, statement from audit
             where tool in ('run_query', 'explain_query', 'execute_write')
               and decision <> 'write_intent'",
        ) else {
            unreadable += 1;
            continue;
        };
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .expect("audit rows");
        for row in rows {
            let (connection, tool, sql) = row.expect("an audit row");
            if !connections.is_empty() && !connections.contains(&connection) {
                continue;
            }
            counts.rows += 1;
            let new = counts.distinct.insert((tool.clone(), sql.clone()));
            let sql = sql.trim().trim_end_matches(';').trim();
            let refusal = if tool == "execute_write" {
                match check_agent_write(dialect.as_ref(), sql, &none) {
                    Ok(()) => None,
                    Err(WriteError::FunctionNotListed(reason)) => Some(Ok(reason)),
                    Err(other) => Some(Err(other.to_string())),
                }
            } else {
                match classify_agent_read(&engine, sql, &none) {
                    Ok(_) => None,
                    Err(ReadError::FunctionNotListed(reason)) => Some(Ok(reason)),
                    Err(other) => Some(Err(other.to_string())),
                }
            };
            match refusal {
                None => counts.passed += 1,
                Some(Err(_)) => counts.refused_today += 1,
                Some(Ok(reason)) => {
                    counts.refused_by_list += 1;
                    let name = reason.split("()").next().unwrap_or(&reason).to_string();
                    let entry = counts.functions.entry(name).or_default();
                    entry.0 += 1;
                    if new {
                        entry.1.insert(sql.to_string());
                    }
                    entry.2.insert(connection.clone());
                    let by = counts.connections.entry(connection).or_default();
                    by.0 += 1;
                    by.1 += usize::from(new);
                }
            }
        }
    }
    println!("engine: {engine}");
    println!("files: {} ({unreadable} without an audit)", files.len());
    println!(
        "statements: {} ({} distinct)",
        counts.rows,
        counts.distinct.len()
    );
    println!("refused by today's check: {}", counts.refused_today);
    println!(
        "checked by the list: {}",
        counts.passed + counts.refused_by_list
    );
    println!("  passed: {}", counts.passed);
    println!("  refused by the list: {}", counts.refused_by_list);
    for (name, (statements, distinct, connections)) in &counts.functions {
        println!(
            "    {name}: {statements} statements ({} distinct), {} connections",
            distinct.len(),
            connections.len()
        );
    }
    println!("connections with a refusal: {}", counts.connections.len());
}
