//! Prints the catalog of the SQLite the app bundles, for `scripts/agent-functions-sqlite.sh`
//! (ADR-072, point 9): its version, every function `pragma function_list` names, and the
//! table-valued functions (eponymous virtual tables) a query can call in `FROM`.
//!
//! ```text
//! cargo run -p spelaion-core --example sqlite_functions [TABLE_FUNCTION]...
//! ```
//!
//! The arguments are more names to try as table-valued functions.
//!
//! One line each, its fields separated by tabs:
//! - `version`, `3.x.y`;
//! - `function`, name, builtin, type, flags: one per form (`pragma function_list` has a row for
//!   each number of arguments and text encoding);
//! - `table`, name: a virtual table module (`pragma module_list`) or a pragma
//!   (`pragma pragma_list`, as `pragma_name`) that a statement can read without creating it,
//!   with no argument or with one, which is what makes it callable as `FROM name(…)`.
//!
//! It opens an empty database in memory and runs nothing else.

fn main() -> rusqlite::Result<()> {
    let db = rusqlite::Connection::open_in_memory()?;
    let version: String = db.query_row("select sqlite_version()", [], |row| row.get(0))?;
    println!("version\t{version}");

    let mut functions =
        db.prepare("select name, builtin, type, flags from pragma_function_list order by 1, 3")?;
    let rows = functions.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    for row in rows {
        let (name, builtin, kind, flags) = row?;
        println!("function\t{name}\t{builtin}\t{kind}\t{flags}");
    }

    // A virtual table module is a table-valued function when it is eponymous: a statement can
    // read it without `CREATE VIRTUAL TABLE`. Preparing `select * from name` says which.
    let mut names: Vec<String> = Vec::new();
    let mut modules = db.prepare("select name from pragma_module_list")?;
    for name in modules.query_map([], |row| row.get::<_, String>(0))? {
        names.push(name?);
    }
    let mut pragmas = db.prepare("select name from pragma_pragma_list")?;
    for name in pragmas.query_map([], |row| row.get::<_, String>(0))? {
        names.push(format!("pragma_{}", name?));
    }
    // SQLite registers some table-valued functions only when a statement names them (the JSON
    // ones, since 3.45): `pragma module_list` leaves them out, so the script names them.
    names.extend(std::env::args().skip(1));
    names.sort();
    names.dedup();
    for name in names {
        let quoted = format!("\"{}\"", name.replace('"', "\"\""));
        let bare = db
            .prepare(&format!("select * from {quoted} limit 0"))
            .is_ok();
        // Some need an argument to be read at all (`generate_series`).
        let with_argument = db
            .prepare(&format!("select * from {quoted}(1) limit 0"))
            .is_ok();
        if bare || with_argument {
            println!("table\t{name}");
        }
    }
    Ok(())
}
