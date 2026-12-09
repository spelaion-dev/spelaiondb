//! Prints what the SQLite this driver bundles can call, for `scripts/agent-functions-sqlite.sh`
//! (ADR-072, point 9): `function <name>` for every name of `pragma function_list`, and
//! `table <name>` for every table-valued function, an eponymous virtual table with hidden
//! columns that a call's arguments fill (`json_each('[1]')`, `pragma_table_info('t')`). The
//! last line is `version <sqlite version>`.
//!
//!   cargo run -q -p spelaion-driver-sqlite --example sqlite-function-list

use std::collections::BTreeSet;

/// Eponymous virtual tables some builds of SQLite have and `pragma module_list` may leave out
/// (JSON's are built in since 3.38 and not listed as modules in recent releases).
const KNOWN_TABLES: &[&str] = &[
    "json_each",
    "json_tree",
    "jsonb_each",
    "jsonb_tree",
    "generate_series",
    "carray",
    "sqlite_dbpage",
    "sqlite_stmt",
    "dbstat",
    "fsdir",
    "zipfile",
    "completion",
];

fn main() -> rusqlite::Result<()> {
    let conn = rusqlite::Connection::open_in_memory()?;
    let names = |sql: &str| -> rusqlite::Result<BTreeSet<String>> {
        let mut statement = conn.prepare(sql)?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect()
    };
    for name in names("select distinct name from pragma_function_list")? {
        println!("function {name}");
    }
    // A pragma's table exists only for a pragma that returns rows and is made when first named,
    // so each pragma is asked for; the modules and the known names give the other ones.
    let candidates = names("select 'pragma_' || name from pragma_pragma_list")?
        .into_iter()
        .chain(names("select name from pragma_module_list")?)
        .chain(KNOWN_TABLES.iter().map(|name| name.to_string()))
        .collect::<BTreeSet<_>>();
    for table in candidates {
        // An eponymous table can be named without CREATE VIRTUAL TABLE; it takes arguments
        // when it has hidden columns.
        if conn
            .prepare(&format!("select * from \"{table}\" limit 0"))
            .is_err()
        {
            continue;
        }
        let hidden: i64 = conn.query_row(
            "select count(*) from pragma_table_xinfo(?1) where hidden",
            [&table],
            |row| row.get(0),
        )?;
        if hidden > 0 {
            println!("table {table}");
        }
    }
    let version: String = conn.query_row("select sqlite_version()", [], |row| row.get(0))?;
    println!("version {version}");
    Ok(())
}
