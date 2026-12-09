//! Agents call only the functions on a list (ADR-072): their engine's built-ins that only
//! compute, plus what their connection names in `[mcp] functions`.
//!
//! It is the agents' rule only (point 5): it runs on what an agent sends through `run_query`,
//! `explain_query` and `execute_write` ([`classify_agent_read`], [`crate::check_agent_write`]),
//! never on the person's own statements nor on a connection's session setup, which keep
//! [`classify_read_only`]'s check. It runs after that check, so the names refused for everyone
//! (`reaches_outside`) are refused first, with their own message, and no entry of a connection
//! can allow one (point 4).
//!
//! An engine without a list keeps today's check: no call is refused here (point 8).
//!
//! How a call is matched (point 6):
//! - by its name, never its signature;
//! - written without a schema, it is allowed when the engine's list has the name or an entry
//!   without a schema allows it; written with the engine's system schema, when the list has the
//!   name or an entry with that schema allows it; with any other schema, only by an entry with
//!   that schema; with more parts (a database, a server), never;
//! - a part is read as the engine reads it ([`NameRules`]): on PostgreSQL an unquoted part in
//!   lower case and a quoted one as written; on MySQL and MariaDB a function's unquoted name in
//!   lower case, a quoted one as written and never as a built-in (the server looks a quoted
//!   `` `count` `` up as a stored function), and a database as written; on SQLite every part in
//!   lower case, quoted or not (SQLite looks functions up without regard to case or quotes);
//! - a relation is a call only when it has arguments (`FROM generate_series(1, 3)`);
//! - the parser's own nodes for built-in syntax (`CAST`, `EXTRACT`, `CASE`…) are not calls.
//!
//! The walk over the statement is the parser's visitor, and it fails closed: a statement in
//! which the parser holds a function call in a place the walk does not count is refused
//! ([`unvisited_calls`]).

use std::collections::HashSet;
use std::ops::ControlFlow;
use std::sync::LazyLock;

use spelaion_config::FunctionEntry;
use sqlparser::ast::{
    Expr, Ident, ObjectName, ObjectNamePart, PipeOperator, Query, Statement, TableFactor, Visit,
    Visitor,
};

use crate::ReadError;
use crate::classify::{ReadKind, classify_read_only_statement};

/// An engine's list: the built-ins agents may call, the schema that names them, and how the
/// engine reads a call's name.
#[derive(Debug)]
pub(crate) struct EngineFunctions {
    /// The engine's system schemas (`pg_catalog`): a name written with one is a built-in.
    pub(crate) system_schemas: &'static [&'static str],
    /// The built-ins, in lower case.
    pub(crate) names: HashSet<&'static str>,
    pub(crate) rules: NameRules,
}

/// How an engine reads the parts of a call's name (ADR-072, point 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NameRules {
    /// PostgreSQL: an unquoted part in lower case, a quoted one as written, and a quoted
    /// `"lower"` is the built-in `lower`.
    Postgres,
    /// MySQL and MariaDB: a function's unquoted name in lower case (function names are not case
    /// sensitive), a quoted one as written and never a built-in: the server looks
    /// `` `count`(1) `` up as the database's stored function `count`. A database's name as
    /// written, quoted or not: whether `Reporting` is `reporting` depends on the server's
    /// `lower_case_table_names`.
    Mysql,
    /// SQLite: every part in lower case (ASCII, as SQLite compares names), quoted or not:
    /// `"LOWER"(x)`, `` `lower`(x) `` and `[lower](x)` all call the built-in `lower`.
    Sqlite,
}

/// PostgreSQL's built-ins that only compute, generated from `pg_catalog` and reviewed
/// (`scripts/agent-functions-postgres.sh`, ADR-072, point 9). The servers of its protocol use
/// it too (CockroachDB, YugabyteDB): their own functions are refused until a connection names
/// them (point 8).
const POSTGRES_LIST: &str = include_str!("agent_functions/postgres.txt");

/// The VOLATILE names on PostgreSQL's list, reviewed one by one: random values, the clock, the
/// database's own sizes and its partitions, and a sequence's next and current values (a write's
/// DEFAULT and INSERT use them; a read-only transaction refuses `nextval`). The script's
/// `VOLATILE_ON`; the catalog test (`tests/agents_engines.rs`) fails when the list holds any
/// other VOLATILE name.
#[doc(hidden)]
pub const POSTGRES_REVIEWED_VOLATILE: &[&str] = &[
    "array_sample",
    "array_shuffle",
    "clock_timestamp",
    "currval",
    "gen_random_uuid",
    "lastval",
    "nextval",
    "pg_database_size",
    "pg_indexes_size",
    "pg_partition_ancestors",
    "pg_partition_tree",
    "pg_relation_size",
    "pg_table_size",
    "pg_total_relation_size",
    "random",
    "random_normal",
    "timeofday",
];

/// PostgreSQL's built-in syntax that the SQL parser reads as a call, though `pg_proc` has no
/// function by that name: `COALESCE`, `CURRENT_TIMESTAMP`, `ROW`, the SQL/XML and SQL/JSON
/// forms…
/// The grammar builds these, so no schema can define them in their place.
const POSTGRES_SYNTAX: &[&str] = &[
    "coalesce",
    "current_catalog",
    "current_date",
    "current_time",
    "current_timestamp",
    "greatest",
    "grouping",
    "json",
    "json_array",
    "json_arrayagg",
    "json_exists",
    "json_objectagg",
    "json_query",
    "json_scalar",
    "json_serialize",
    "json_value",
    "least",
    "localtime",
    "localtimestamp",
    "merge_action",
    "nullif",
    "row",
    "user",
    "xmlattributes",
    "xmlconcat",
    "xmlelement",
    "xmlforest",
    "xmlparse",
    "xmlpi",
    "xmlroot",
    "xmlserialize",
];

/// MySQL's and MariaDB's built-ins that only compute, one list for the dialect, generated from
/// the servers' help tables and MariaDB's `information_schema.SQL_FUNCTIONS`, asked of both
/// servers, and reviewed (`scripts/agent-functions-mysql.sh`, ADR-072, point 9). A name only one
/// server has is followed by that server's name (`json_storage_size mysql`); agents of either
/// server may call every name, and a server without it answers that it does not exist. The
/// servers of MySQL's protocol that get agents (OceanBase, ADR-020) use it too.
const MYSQL_LIST: &str = include_str!("agent_functions/mysql.txt");

/// MySQL's and MariaDB's built-in syntax that the SQL parser reads as a call, though no server
/// answers `name(…)` as a function outside that syntax: MariaDB's ordered-set aggregates
/// (`PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY …)`).
const MYSQL_SYNTAX: &[&str] = &["percentile_cont", "percentile_disc"];

/// SQLite's built-ins that only compute, for files on this machine and on a server (ADR-018),
/// generated from `pragma function_list` of the SQLite the app bundles and reviewed
/// (`scripts/agent-functions-sqlite.sh`, ADR-072, point 9), with the table-valued functions
/// that only read JSON or describe the schema (`json_each`, `pragma_table_info`). A name the
/// test server's `sqlite3` lacks is followed by `local`. The functions the `sqlite3` shell adds
/// on a server (`readfile`, `writefile`, `edit`, `sha3_query`…) are not on it: refused until
/// reviewed. libSQL reads SQL as SQLite does and shares the dialect's name, but gets no agents
/// (ADR-058).
const SQLITE_LIST: &str = include_str!("agent_functions/sqlite.txt");

/// The lines of a list file: one name per line, maybe followed by the one server that has it;
/// `#` starts a comment line.
fn list_lines(file: &'static str) -> impl Iterator<Item = (&'static str, Option<&'static str>)> {
    file.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut words = line.split_whitespace();
            let name = words.next().unwrap_or(line);
            (name, words.next())
        })
}

/// The names of a list file.
fn list_names(file: &'static str) -> impl Iterator<Item = &'static str> {
    list_lines(file).map(|(name, _)| name)
}

/// An engine's generated list, as its data file has it (the built-in syntax is not on it), for
/// the tests that check it against the engine's catalog (ADR-072, point 9). Empty for an engine
/// without a list.
#[doc(hidden)]
pub fn generated_agent_functions(engine: &str) -> Vec<&'static str> {
    match engine {
        "postgres" => list_names(POSTGRES_LIST).collect(),
        "mysql" => list_names(MYSQL_LIST).collect(),
        "sqlite" => list_names(SQLITE_LIST).collect(),
        _ => Vec::new(),
    }
}

/// The names of SQLite's list that the test server's `sqlite3` lacks (`local`), or that it has,
/// for the tests that ask the bundled library and the server's shell for each of them.
#[doc(hidden)]
pub fn generated_sqlite_agent_functions(local_only: bool) -> Vec<&'static str> {
    list_lines(SQLITE_LIST)
        .filter(|(_, only)| (*only == Some("local")) == local_only)
        .map(|(name, _)| name)
        .collect()
}

/// The names of MySQL's list that `server` (`mysql` or `mariadb`) has: those of both and its
/// own, for the test that asks each server for each of them.
#[doc(hidden)]
pub fn generated_mysql_agent_functions(server: &str) -> Vec<&'static str> {
    list_lines(MYSQL_LIST)
        .filter(|(_, only)| only.is_none_or(|only| only == server))
        .map(|(name, _)| name)
        .collect()
}

static POSTGRES: LazyLock<EngineFunctions> = LazyLock::new(|| EngineFunctions {
    system_schemas: &["pg_catalog"],
    names: list_names(POSTGRES_LIST)
        .chain(POSTGRES_SYNTAX.iter().copied())
        .collect(),
    rules: NameRules::Postgres,
});

/// A built-in cannot be written with a schema on MySQL: `mysql.lower(…)` is a stored function of
/// the database `mysql`, as `sys.format_bytes(…)` is one of `sys`.
static MYSQL: LazyLock<EngineFunctions> = LazyLock::new(|| EngineFunctions {
    system_schemas: &[],
    names: list_names(MYSQL_LIST)
        .chain(MYSQL_SYNTAX.iter().copied())
        .collect(),
    rules: NameRules::Mysql,
});

/// A function cannot be written with a schema on SQLite, and a table-valued one written with
/// one (`main.json_each(…)`) is allowed only by a connection's entry.
static SQLITE: LazyLock<EngineFunctions> = LazyLock::new(|| EngineFunctions {
    system_schemas: &[],
    names: list_names(SQLITE_LIST).collect(),
    rules: NameRules::Sqlite,
});

/// The engine's list, or `None` where the engine has none yet and keeps today's check.
fn engine_functions(engine: &str) -> Option<&'static EngineFunctions> {
    #[cfg(test)]
    if let Some(list) = tests::test_list(engine) {
        return Some(list);
    }
    // One engine per change (ADR-072, "What follows", 3 to 6).
    match engine {
        "postgres" => Some(&POSTGRES),
        // MariaDB's dialect is MySQL's: its sessions classify as `mysql`.
        "mysql" | "mariadb" => Some(&MYSQL),
        // Local files and files on a server (ADR-018): one dialect, `sqlite`.
        "sqlite" => Some(&SQLITE),
        _ => None,
    }
}

/// The functions a connection lets agents call (`[mcp] functions`), read.
#[derive(Debug, Clone, Default)]
pub struct AgentFunctions {
    entries: Vec<FunctionEntry>,
}

impl AgentFunctions {
    /// The connection's entries. One that cannot be read (the file's check refuses it before
    /// this) is left out: it allows nothing.
    pub fn new(entries: &[String]) -> Self {
        Self {
            entries: entries
                .iter()
                .filter_map(|entry| FunctionEntry::parse(entry).ok())
                .collect(),
        }
    }
}

/// Why the agents' check refused a statement.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AgentFunctionRefusal {
    /// It calls a function that is not on the list (ADR-072, point 7).
    #[error(
        "{0}() is not on the list of functions agents may call on this connection: the query can be written without it, or the user can allow it in the connection's settings ([mcp] functions)"
    )]
    NotListed(String),
    /// It holds a call this check cannot read: refused, as anything the barrier cannot read.
    #[error("{0}")]
    Unreadable(String),
}

/// [`classify_read_only`] for what an agent sends (`run_query`, `explain_query`), with the
/// agents' function list on top (ADR-072).
///
/// [`classify_read_only`]: crate::classify_read_only
pub fn classify_agent_read(
    engine: &str,
    sql: &str,
    functions: &AgentFunctions,
) -> Result<ReadKind, ReadError> {
    let (kind, statement) =
        classify_read_only_statement(engine, sql).map_err(ReadError::Rejected)?;
    if let Some(statement) = statement {
        check_agent_calls(engine, std::slice::from_ref(&statement), functions).map_err(
            |refusal| match refusal {
                AgentFunctionRefusal::NotListed(_) => {
                    ReadError::FunctionNotListed(refusal.to_string())
                }
                AgentFunctionRefusal::Unreadable(reason) => ReadError::Rejected(reason),
            },
        )?;
    }
    Ok(kind)
}

/// Whether every function `statements` call, nested statements included, is on the engine's
/// list or allowed by `functions`. `Ok` on an engine without a list.
pub(crate) fn check_agent_calls(
    engine: &str,
    statements: &[Statement],
    functions: &AgentFunctions,
) -> Result<(), AgentFunctionRefusal> {
    let Some(list) = engine_functions(engine) else {
        return Ok(());
    };
    for statement in statements {
        let mut calls = Calls {
            list,
            entries: &functions.entries,
            seen: Seen::default(),
        };
        if let ControlFlow::Break(refusal) = statement.visit(&mut calls) {
            return Err(refusal);
        }
        if let Some(reason) = unvisited_calls(statement, calls.seen) {
            return Err(AgentFunctionRefusal::Unreadable(reason));
        }
    }
    Ok(())
}

/// The walk: every call it finds is checked, and counted.
struct Calls<'a> {
    list: &'static EngineFunctions,
    entries: &'a [FunctionEntry],
    seen: Seen,
}

/// What the walk checked, to compare with the parser's tree ([`unvisited_calls`]).
#[derive(Debug, Default, Clone, Copy)]
struct Seen {
    /// The parser's `Function` nodes, and `TableFactor::Function`.
    functions: usize,
    /// Relations with arguments (`TableFunctionArgs`).
    table_functions: usize,
}

impl Calls<'_> {
    fn call(&mut self, name: &ObjectName) -> ControlFlow<AgentFunctionRefusal> {
        let mut parts = Vec::with_capacity(name.0.len());
        let last = name.0.len().saturating_sub(1);
        // Whether the function's own name (the last part) may be a built-in, as the engine
        // reads it.
        let mut built_in = true;
        for (i, part) in name.0.iter().enumerate() {
            match part {
                ObjectNamePart::Identifier(ident) => {
                    let (text, may_be_built_in) = read_part(self.list.rules, ident, i == last);
                    if i == last {
                        built_in = may_be_built_in;
                    }
                    parts.push(text);
                }
                ObjectNamePart::Function(_) => {
                    return ControlFlow::Break(AgentFunctionRefusal::Unreadable(format!(
                        "{name} is a name built by a function, which the agents' function check cannot read"
                    )));
                }
            }
        }
        let listed = |name: &str| built_in && self.list.names.contains(name);
        let allowed = match parts.as_slice() {
            [name] => listed(name) || self.entries.iter().any(|e| e.allows(None, name)),
            [schema, name] => {
                (self.list.system_schemas.contains(&schema.as_str()) && listed(name))
                    || self.entries.iter().any(|e| e.allows(Some(schema), name))
            }
            _ => false,
        };
        if allowed {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(AgentFunctionRefusal::NotListed(name.to_string()))
        }
    }
}

/// A part of a name as the engine reads it ([`NameRules`]), and, for the function's own name
/// (`last`), whether it may be a built-in.
fn read_part(rules: NameRules, ident: &Ident, last: bool) -> (String, bool) {
    let quoted = ident.quote_style.is_some();
    match rules {
        // Unquoted in lower case (ASCII, as PostgreSQL folds it), quoted as written.
        NameRules::Postgres if quoted => (ident.value.clone(), true),
        NameRules::Postgres => (ident.value.to_ascii_lowercase(), true),
        NameRules::Mysql if !last => (ident.value.clone(), true),
        NameRules::Mysql if quoted => (ident.value.clone(), false),
        NameRules::Mysql => (ident.value.to_ascii_lowercase(), true),
        NameRules::Sqlite => (ident.value.to_ascii_lowercase(), true),
    }
}

impl Visitor for Calls<'_> {
    type Break = AgentFunctionRefusal;

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<Self::Break> {
        // A call anywhere an expression goes: the select list, WHERE, ORDER BY, an aggregate's
        // FILTER and ORDER BY, a window, a DEFAULT, an index's expression, ON CONFLICT,
        // RETURNING, MERGE, a LATERAL VIEW, a method (`x.f()`)…
        match expr {
            Expr::Function(function) => {
                self.seen.functions += 1;
                self.call(&function.name)
            }
            _ => ControlFlow::Continue(()),
        }
    }

    fn pre_visit_table_factor(&mut self, table_factor: &TableFactor) -> ControlFlow<Self::Break> {
        match table_factor {
            // `FROM f(…)`: a relation with arguments is a table function. Without them, a table.
            TableFactor::Table {
                name,
                args: Some(_),
                ..
            } => {
                self.seen.table_functions += 1;
                self.call(name)
            }
            // `LATERAL f(…)`.
            TableFactor::Function { name, .. } => {
                self.seen.functions += 1;
                self.call(name)
            }
            _ => ControlFlow::Continue(()),
        }
    }

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<Self::Break> {
        // `|> CALL f(…)`.
        for operator in &query.pipe_operators {
            if let PipeOperator::Call { function, .. } = operator {
                self.seen.functions += 1;
                self.call(&function.name)?;
            }
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_statement(&mut self, statement: &Statement) -> ControlFlow<Self::Break> {
        // `CALL f(…)`: no agent's statement may be one, but a call is a call.
        if let Statement::Call(function) = statement {
            self.seen.functions += 1;
            return self.call(&function.name);
        }
        ControlFlow::Continue(())
    }
}

/// Why the walk may have missed a call in `statement`, if it may have: the parser's tree, as
/// its `Debug` writes it, holds other `Function` nodes or relations with arguments than the
/// walk checked (`seen`), or a name built by a function. A new version of the parser that keeps a call somewhere the walk
/// does not look refuses the statement instead of letting the call through. Text the statement
/// holds (strings, quoted names, comments) is skipped: only the tree's own words count.
fn unvisited_calls(statement: &Statement, seen: Seen) -> Option<String> {
    let tree = format!("{statement:?}");
    let words = tree_words(&tree);
    if count_word(&words, "ObjectNamePartFunction {") > 0
        || count_word(&words, "Function {") != seen.functions
        || count_word(&words, "TableFunctionArgs {") != seen.table_functions
    {
        return Some(
            "the statement holds a function call in a place the agents' function check does not read"
                .into(),
        );
    }
    None
}

/// `tree` without the contents of its string and character literals, which are text the
/// statement holds, not the parser's words.
fn tree_words(tree: &str) -> String {
    let mut out = String::with_capacity(tree.len());
    let mut chars = tree.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                out.push('"');
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => {
                            chars.next();
                        }
                        '"' => break,
                        _ => {}
                    }
                }
                out.push('"');
            }
            '\'' => {
                out.push('\'');
                // A char literal: one character or one escape (`'\''`, `'\u{202e}'`), then `'`.
                if chars.next() == Some('\\') && chars.next() == Some('u') {
                    for c in chars.by_ref() {
                        if c == '}' {
                            break;
                        }
                    }
                }
                chars.next();
                out.push('\'');
            }
            other => out.push(other),
        }
    }
    out
}

/// How many times `word` stands in `text` as a whole word (not the end of a longer name:
/// `TableFunction {` is not `Function {`).
fn count_word(text: &str, word: &str) -> usize {
    text.match_indices(word)
        .filter(|(at, _)| {
            text[..*at]
                .chars()
                .next_back()
                .is_none_or(|c| !(c.is_alphanumeric() || c == '_'))
        })
        .count()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::classify::{classify_read_only, classify_read_only_connection};

    /// A small list, used only by the tests of the rule itself, so they do not depend on
    /// PostgreSQL's generated list.
    static TEST_LIST: LazyLock<EngineFunctions> = LazyLock::new(|| EngineFunctions {
        system_schemas: &["pg_catalog"],
        rules: NameRules::Postgres,
        names: [
            "lower",
            "upper",
            "count",
            "sum",
            "coalesce",
            "now",
            "generate_series",
            "row_number",
            "string_agg",
            "unnest",
            "nextval",
        ]
        .into_iter()
        .collect(),
    });

    thread_local! {
        static LIST_ON: Cell<bool> = const { Cell::new(false) };
    }

    /// The test list, for PostgreSQL, while a test of this thread has it on.
    pub(crate) fn test_list(engine: &str) -> Option<&'static EngineFunctions> {
        (engine == "postgres" && LIST_ON.with(Cell::get)).then_some(&TEST_LIST)
    }

    /// Turns the test list on for PostgreSQL on this thread until dropped.
    pub(crate) struct WithTestList;

    impl WithTestList {
        pub(crate) fn on() -> Self {
            LIST_ON.with(|on| on.set(true));
            WithTestList
        }
    }

    impl Drop for WithTestList {
        fn drop(&mut self) {
            LIST_ON.with(|on| on.set(false));
        }
    }

    fn entries(items: &[&str]) -> AgentFunctions {
        AgentFunctions::new(&items.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    fn read(sql: &str, functions: &AgentFunctions) -> Result<ReadKind, ReadError> {
        classify_agent_read("postgres", sql, functions)
    }

    #[track_caller]
    fn passes(sql: &str, functions: &AgentFunctions) {
        if let Err(e) = read(sql, functions) {
            panic!("{sql}: refused: {e}");
        }
    }

    #[track_caller]
    fn not_listed(sql: &str, functions: &AgentFunctions, name: &str) {
        match read(sql, functions) {
            Err(ReadError::FunctionNotListed(reason)) => {
                assert!(reason.starts_with(&format!("{name}()")), "{sql}: {reason}");
                assert!(
                    reason.contains(
                        "not on the list of functions agents may call on this connection"
                    ) && reason.contains("can be written without it")
                        && reason.contains("connection's settings"),
                    "{reason}"
                );
            }
            other => panic!("{sql}: {other:?}"),
        }
    }

    #[test]
    fn a_listed_call_passes_and_an_unlisted_one_is_refused_wherever_it_is() {
        let _list = WithTestList::on();
        let none = AgentFunctions::default();
        for (allowed, refused) in [
            // A plain call.
            ("select lower(name) from t", "select my_func(name) from t"),
            // In a CTE.
            (
                "with x as (select upper(a) as a from t) select * from x",
                "with x as (select my_func(a) as a from t) select * from x",
            ),
            // In a subquery, in WHERE and in the select list.
            (
                "select * from t where a in (select count(*) from u)",
                "select * from t where a in (select my_func(b) from u)",
            ),
            (
                "select (select sum(b) from u) from t",
                "select (select my_func(b) from u) from t",
            ),
            // In FROM, as a table function and as a derived table.
            (
                "select * from generate_series(1, 3)",
                "select * from my_func(1, 3)",
            ),
            (
                "select * from (select lower(a) from t) s",
                "select * from (select my_func(a) from t) s",
            ),
            // In an EXPLAIN.
            (
                "explain select lower(a) from t",
                "explain select my_func(a) from t",
            ),
            (
                "explain (format json) select lower(a) from t",
                "explain (format json) select my_func(a) from t",
            ),
        ] {
            passes(allowed, &none);
            not_listed(refused, &none, "my_func");
        }
    }

    #[test]
    fn every_place_a_call_can_stand_is_read() {
        let _list = WithTestList::on();
        let none = AgentFunctions::default();
        for sql in [
            "select count(*) filter (where my_func(a)) from t",
            "select sum(a) filter (where a > 0) over (order by my_func(b)) from t",
            "select row_number() over (partition by my_func(a)) from t",
            "select string_agg(a, ',' order by my_func(a)) from t",
            "select a from t order by my_func(a)",
            "select a from t group by my_func(a)",
            "select a from t group by a having my_func(a) > 0",
            "select * from t, lateral my_func(t.a)",
            "select * from t cross join lateral (select my_func(t.a)) s",
            "select * from unnest(my_func(1))",
            "select * from t join u on my_func(t.a) = u.b",
            "select case when my_func(a) then 1 else 2 end from t",
            "select cast(my_func(a) as int) from t",
            "select coalesce(a, my_func(b)) from t",
            "select lower(my_func(a)) from t",
            "select a from t where exists (select 1 from u where my_func(u.b))",
            "select a from t union select my_func(b) from u",
            "values (my_func(1))",
            "select a from t limit my_func(1)",
            "select array[my_func(1)]",
            "select (my_func(a)).x from t",
            "select a::text from t where a = any(my_func(1))",
        ] {
            match read(sql, &none) {
                Err(ReadError::FunctionNotListed(reason)) => {
                    assert!(reason.contains("my_func"), "{sql}: {reason}")
                }
                other => panic!("{sql}: {other:?}"),
            }
        }
    }

    #[test]
    fn built_in_syntax_and_tables_are_not_calls() {
        let _list = WithTestList::on();
        let none = AgentFunctions::default();
        for sql in [
            "select cast(a as int), extract(year from b), case when a then 1 end from t",
            "select substring(a from 1 for 2), trim(a), position('x' in a) from t",
            "select a from t where a between 1 and 2 and b is not null",
            "select * from t, u",
            // A table named like a function is not a call.
            "select * from my_func",
            "select * from lower",
            "select my_func.a from my_func",
            "select * from unnest(array[1, 2])",
        ] {
            passes(sql, &none);
        }
    }

    #[test]
    fn a_connection_adds_its_own_names() {
        let _list = WithTestList::on();
        let functions = entries(&["st_*", "reporting.order_total", "analytics.*"]);
        passes("select st_distance(a, b) from t", &functions);
        passes("select ST_Distance(a, b) from t", &functions);
        passes("select reporting.order_total(1)", &functions);
        passes(
            "select analytics.anything(1), analytics.other()",
            &functions,
        );
        passes("select * from analytics.series(1)", &functions);
        // An entry without a schema allows calls written without one only, and the other way.
        not_listed(
            "select public.st_distance(a, b) from t",
            &functions,
            "public.st_distance",
        );
        not_listed("select order_total(1)", &functions, "order_total");
        not_listed(
            "select other.order_total(1)",
            &functions,
            "other.order_total",
        );
        not_listed(
            "select analytics2.anything(1)",
            &functions,
            "analytics2.anything",
        );
        // The system schema names the built-in; more parts are never allowed.
        passes("select pg_catalog.lower(a) from t", &functions);
        not_listed("select db.analytics.f(1)", &functions, "db.analytics.f");
        not_listed(
            "select db.pg_catalog.lower(a) from t",
            &functions,
            "db.pg_catalog.lower",
        );
    }

    #[test]
    fn tries_to_get_around_the_list_are_refused() {
        let _list = WithTestList::on();
        let none = AgentFunctions::default();
        // A quoted name is compared as written: `"LOWER"` is not `lower`.
        not_listed("select \"LOWER\"(a) from t", &none, "\"LOWER\"");
        not_listed("select \"Lower\"(a) from t", &none, "\"Lower\"");
        passes("select \"lower\"(a) from t", &none);
        // Neither is an entry's name another letter case's quoted one.
        not_listed("select \"ST_X\"(a) from t", &entries(&["st_*"]), "\"ST_X\"");
        // A built-in's name with a schema that is not the system's is not the built-in.
        not_listed("select public.lower(a) from t", &none, "public.lower");
        not_listed("select evil.lower(a) from t", &none, "evil.lower");
        not_listed(
            "select \"PG_CATALOG\".lower(a) from t",
            &none,
            "\"PG_CATALOG\".lower",
        );
        // A table named like a function is not a call, and a call is not a table.
        not_listed("select * from my_func()", &none, "my_func");
        // Built-in syntax around an unlisted call does not hide it.
        not_listed("select cast(my_func() as int)", &none, "my_func");
    }

    #[test]
    fn a_connection_entry_never_allows_a_refused_name() {
        let _list = WithTestList::on();
        let functions = entries(&["dblink*", "pg_read_file", "pg_catalog.*", "public.*"]);
        for sql in [
            "select dblink('host=x', 'select 1')",
            "select * from dblink('host=x', 'select 1') as t",
            "select pg_read_file('/etc/passwd')",
            "select pg_catalog.pg_read_file('/etc/passwd')",
            "select query_to_xml('select 1', true, true, '')",
            "select public.dblink_exec('x')",
        ] {
            match read(sql, &functions) {
                Err(ReadError::Rejected(reason)) => assert!(
                    reason.contains("reaches outside") || reason.contains("runs SQL given as text"),
                    "{sql}: {reason}"
                ),
                other => panic!("{sql}: {other:?}"),
            }
        }
    }

    #[test]
    fn entries_that_would_switch_the_list_off_allow_nothing() {
        let _list = WithTestList::on();
        // A bare `*` and `*` in the middle are refused when the file loads; were one to reach
        // the core, it would allow nothing.
        for entry in ["*", "st_*x", "*.f", "a*.b"] {
            not_listed("select my_func(1)", &entries(&[entry]), "my_func");
            not_listed("select st_x(1)", &entries(&[entry]), "st_x");
        }
    }

    #[test]
    fn an_engine_without_a_list_keeps_todays_check() {
        // No list: any function passes, the refused names still do not.
        let none = AgentFunctions::default();
        for engine in ["sqlserver", "duckdb"] {
            assert!(
                classify_agent_read(engine, "select my_func(1)", &none).is_ok(),
                "{engine}"
            );
        }
        assert!(classify_agent_read("duckdb", "select getenv('HOME')", &none).is_err());
        let _list = WithTestList::on();
        assert!(classify_agent_read("sqlserver", "select my_func(1)", &none).is_ok());
    }

    /// PostgreSQL's generated list, as agents get it (no test list on).
    fn postgres(sql: &str, functions: &AgentFunctions) -> Result<ReadKind, ReadError> {
        classify_agent_read("postgres", sql, functions)
    }

    #[test]
    fn postgres_has_its_list_and_ordinary_queries_pass() {
        let none = AgentFunctions::default();
        assert!(generated_agent_functions("postgres").len() > 1000);
        assert!(generated_agent_functions("sqlserver").is_empty());
        for sql in [
            "select lower(name), upper(name), length(name), count(*) from t group by 1, 2, 3",
            "select date_trunc('day', created_at), sum(total), avg(total) from orders group by 1",
            "select now(), current_timestamp, current_date, localtimestamp, current_user",
            "select coalesce(a, b), nullif(a, 0), greatest(a, b), least(a, b) from t",
            "select to_char(now(), 'YYYY-MM-DD'), extract(year from now()), age(now())",
            "select row_number() over (order by a), rank() over (order by a), lag(a) over () from t",
            "select string_agg(a, ','), array_agg(a), json_agg(t), jsonb_build_object('a', 1) from t",
            "select * from generate_series(1, 3), unnest(array[1, 2])",
            "select pg_catalog.format_type(atttypid, atttypmod) from pg_attribute",
            "select pg_get_viewdef('v'::regclass), pg_total_relation_size('t'), pg_size_pretty(1)",
            "select random(), gen_random_uuid(), clock_timestamp()",
            "select regexp_replace(a, 'x', 'y'), split_part(a, ',', 1), md5(a) from t",
            "select jsonb_path_query(doc, '$.a'), doc ->> 'a' from t",
            "select xmlforest(a, b), xmlconcat(a, b), row(1, 2), json_value(doc, '$.a') from t",
        ] {
            if let Err(e) = postgres(sql, &none) {
                panic!("{sql}: {e}");
            }
        }
    }

    #[test]
    fn postgres_refuses_what_is_not_a_built_in_that_only_computes() {
        let none = AgentFunctions::default();
        for (sql, name) in [
            // An extension's function, a user's function, and the servers of the protocol's own.
            ("select st_distance(a, b) from t", "st_distance"),
            ("select public.st_astext(g) from t", "public.st_astext"),
            ("select my_func(1)", "my_func"),
            ("select crdb_internal.node_id()", "crdb_internal.node_id"),
            ("select yb_servers()", "yb_servers"),
            // VOLATILE built-ins that move, wait, or change the session.
            ("select setval('s', 1)", "setval"),
            ("select pg_sleep(10)", "pg_sleep"),
            ("select setseed(0.5)", "setseed"),
            ("select pg_notify('c', 'x')", "pg_notify"),
            ("select lo_get(1)", "lo_get"),
            ("select pg_advisory_xact_lock(1)", "pg_advisory_xact_lock"),
            // Not VOLATILE, and still off: it reads the server's files.
            (
                "select * from pg_available_extensions()",
                "pg_available_extensions",
            ),
            // A built-in's name in a schema that is not the system's.
            ("select public.lower('a')", "public.lower"),
        ] {
            match postgres(sql, &none) {
                Err(ReadError::FunctionNotListed(reason)) => {
                    assert!(reason.starts_with(&format!("{name}()")), "{sql}: {reason}")
                }
                other => panic!("{sql}: {other:?}"),
            }
        }
        // A connection's entry allows an extension's functions, and never a refused name.
        let postgis = entries(&["st_*", "pg_read_file"]);
        assert!(postgres("select st_distance(a, b) from t", &postgis).is_ok());
        assert!(matches!(
            postgres("select pg_read_file('/etc/passwd')", &postgis),
            Err(ReadError::Rejected(reason)) if reason.contains("reaches outside")
        ));
    }

    #[test]
    fn no_listed_name_is_refused_today() {
        // The refused names stay and win (ADR-072, point 4): none is on the list, nor in
        // the reviewed sets.
        let names = generated_agent_functions("postgres")
            .into_iter()
            .chain(POSTGRES_SYNTAX.iter().copied())
            .chain(POSTGRES_REVIEWED_VOLATILE.iter().copied());
        for name in names {
            let sql = format!("select \"{name}\"(1)");
            let statement = sqlparser::parser::Parser::parse_sql(
                &sqlparser::dialect::PostgreSqlDialect {},
                &sql,
            )
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
            assert_eq!(
                crate::classify::reaches_outside("postgres", &statement),
                None,
                "{name}"
            );
        }
    }

    #[test]
    fn the_reviewed_volatile_names_and_the_syntax_are_lower_case_and_listed() {
        let listed: HashSet<_> = generated_agent_functions("postgres").into_iter().collect();
        for name in POSTGRES_REVIEWED_VOLATILE {
            assert!(listed.contains(name), "{name} is reviewed but not listed");
        }
        for name in POSTGRES_SYNTAX.iter().chain(listed.iter()) {
            assert_eq!(name.to_ascii_lowercase(), *name);
        }
    }

    /// MySQL's and MariaDB's list, as agents get it.
    fn mysql(sql: &str, functions: &AgentFunctions) -> Result<ReadKind, ReadError> {
        classify_agent_read("mysql", sql, functions)
    }

    #[track_caller]
    fn mysql_not_listed(sql: &str, functions: &AgentFunctions, name: &str) {
        match mysql(sql, functions) {
            Err(ReadError::FunctionNotListed(reason)) => {
                assert!(reason.starts_with(&format!("{name}()")), "{sql}: {reason}")
            }
            other => panic!("{sql}: {other:?}"),
        }
    }

    #[test]
    fn mysql_has_its_list_and_ordinary_queries_pass() {
        let none = AgentFunctions::default();
        assert!(generated_agent_functions("mysql").len() > 400);
        let on_mysql = generated_mysql_agent_functions("mysql");
        let on_mariadb = generated_mysql_agent_functions("mariadb");
        assert!(
            on_mysql.contains(&"json_storage_size") && !on_mariadb.contains(&"json_storage_size")
        );
        assert!(on_mariadb.contains(&"json_detailed") && !on_mysql.contains(&"json_detailed"));
        assert!(on_mysql.contains(&"lower") && on_mariadb.contains(&"lower"));
        for sql in [
            "select lower(name), upper(name), length(name), count(*) from t group by 1, 2, 3",
            "select LOWER(name), Upper(name), CONCAT(a, b), concat_ws(',', a, b) from t",
            "select date_format(created_at, '%Y-%m'), sum(total), avg(total) from orders group by 1",
            "select now(), current_timestamp, current_timestamp(), current_date, curdate(), sysdate(), utc_timestamp()",
            "select current_user, current_user(), user(), database(), schema(), version(), connection_id()",
            "select coalesce(a, b), nullif(a, 0), ifnull(a, 1), if(a > 0, 'y', 'n'), greatest(a, b), least(a, b) from t",
            "select date_add(d, interval 1 day), date_sub(d, interval 2 hour), adddate(d, 1), datediff(a, b) from t",
            "select timestampdiff(day, a, b), timestampadd(hour, 1, a), extract(year from d), year(d), month(d) from t",
            "select str_to_date('2024-01-01', '%Y-%m-%d'), unix_timestamp(), from_unixtime(1), last_day(d) from t",
            "select row_number() over (order by a), rank() over (order by a), lag(a) over (), dense_rank() over w from t window w as (order by a)",
            "select group_concat(a order by a separator ','), json_arrayagg(a), json_objectagg(a, b) from t",
            "select json_extract(doc, '$.a'), json_unquote(json_extract(doc, '$.a')), doc->'$.a', doc->>'$.a', json_object('a', 1) from t",
            "select regexp_replace(a, 'x', 'y'), substring_index(a, ',', 1), md5(a), sha2(a, 256), uuid() from t",
            "select cast(a as char), convert(a, unsigned), convert(a using utf8mb4), substring(a, 1, 2), trim(a), position('x' in a) from t",
            "select round(a, 2), floor(a), ceil(a), mod(a, 2), abs(a), rand(), format(a, 2), truncate(a, 1) from t",
            "select char_length(a), left(a, 2), right(a, 2), lpad(a, 5, '0'), replace(a, 'x', 'y'), insert(a, 1, 1, 'z') from t",
            "select st_astext(st_geomfromtext('POINT(1 1)')), st_distance_sphere(p, q) from t",
            "select * from t where match(a) against ('x' in boolean mode)",
            "select found_rows(), row_count()",
            "select table_name, table_rows from information_schema.tables where table_schema = database()",
            "select * from json_table('[1, 2]', '$[*]' columns (x int path '$')) as j",
            "select percentile_cont(0.5) within group (order by a) over (), median(a) over () from t",
            "show create table t",
            "explain select lower(a) from t",
        ] {
            if let Err(e) = mysql(sql, &none) {
                panic!("{sql}: {e}");
            }
        }
        // Writes: a DEFAULT, ON DUPLICATE KEY UPDATE's VALUES(), a generated column, a view.
        for sql in [
            "insert into t (id, a, b) values (1, now(), uuid()) on duplicate key update a = values(a)",
            "update t set a = concat(a, '!'), b = date_add(b, interval 1 day) where id = 1",
            "create table u (id int, d datetime default current_timestamp, g int as (id * 2),              key ((lower(name))))",
            "create view v as select lower(a) as a, count(*) as n from t group by 1",
            "delete from t where created_at < now() - interval 30 day",
        ] {
            if let Err(e) = crate::check_agent_write(&spelaion_dialect::MysqlDialect, sql, &none) {
                panic!("{sql}: {e}");
            }
        }
    }

    #[test]
    fn mysql_refuses_what_is_not_a_built_in_that_only_computes() {
        let none = AgentFunctions::default();
        for (sql, name) in [
            // A stored function, written plainly or with its database; a loadable function.
            ("select order_total(1)", "order_total"),
            ("select mydb.order_total(1)", "mydb.order_total"),
            ("select sys.format_bytes(1)", "sys.format_bytes"),
            ("select mysql.lower('a')", "mysql.lower"),
            ("select metaphon(a) from t", "metaphon"),
            // What only waits or burns time, changes the session, or reads the server's state.
            ("select sleep(10)", "sleep"),
            ("select benchmark(1000000, md5('a'))", "benchmark"),
            ("select last_insert_id(5)", "last_insert_id"),
            ("select last_insert_id()", "last_insert_id"),
            ("select master_pos_wait('log', 4)", "master_pos_wait"),
            ("select source_pos_wait('log', 4)", "source_pos_wait"),
            (
                "select wait_for_executed_gtid_set('x')",
                "wait_for_executed_gtid_set",
            ),
            ("select is_used_lock('x')", "is_used_lock"),
            ("select is_free_lock('x')", "is_free_lock"),
            ("select setval(s, 10)", "setval"),
            ("select binlog_gtid_pos('log', 4)", "binlog_gtid_pos"),
            ("select des_encrypt('a')", "des_encrypt"),
            ("select roles_graphml()", "roles_graphml"),
            ("select ps_thread_id(1)", "ps_thread_id"),
            (
                "select internal_table_rows('a', 'b', 'c', 1, 1, 1, 1, 1)",
                "internal_table_rows",
            ),
            (
                "select spider_direct_sql('select 1', 't', 'srv \"x\"')",
                "spider_direct_sql",
            ),
            (
                "select group_replication_set_as_primary('x')",
                "group_replication_set_as_primary",
            ),
            // In a nested place.
            ("select a from t where a in (select sleep(1))", "sleep"),
            (
                "with x as (select order_total(a) v from t) select * from x",
                "order_total",
            ),
        ] {
            mysql_not_listed(sql, &none, name);
        }
    }

    #[test]
    fn mysql_reads_names_as_the_server_does() {
        let none = AgentFunctions::default();
        // A function's name is not case sensitive on MySQL.
        assert!(mysql("select LOWER(a), Lower(a) from t", &none).is_ok());
        // A quoted name is looked up as the database's stored function (`` `count` `` is not
        // `count(…)`), so it is never a built-in.
        mysql_not_listed("select `count`(1)", &none, "`count`");
        mysql_not_listed("select `lower`('a')", &none, "`lower`");
        // Only an entry allows it, as written.
        assert!(mysql("select `Total`(1)", &entries(&["\"Total\""])).is_ok());
        mysql_not_listed("select `TOTAL`(1)", &entries(&["\"Total\""]), "`TOTAL`");
        // An entry's database is compared as written: `Reporting` may be another database.
        let reporting = entries(&["reporting.*", "order_total"]);
        assert!(mysql("select reporting.f(1), `reporting`.g(1)", &reporting).is_ok());
        assert!(mysql("select ORDER_TOTAL(1)", &reporting).is_ok());
        mysql_not_listed("select Reporting.f(1)", &reporting, "Reporting.f");
        mysql_not_listed("select `REPORTING`.f(1)", &reporting, "`REPORTING`.f");
        mysql_not_listed("select reporting.x.f(1)", &reporting, "reporting.x.f");
        // A connection's entry never allows a refused name.
        for sql in ["select load_file('/etc/passwd')", "select get_lock('x', 1)"] {
            match mysql(sql, &entries(&["load_file", "get_lock", "sleep"])) {
                Err(ReadError::Rejected(reason)) => {
                    assert!(reason.contains("reaches outside"), "{sql}: {reason}")
                }
                other => panic!("{sql}: {other:?}"),
            }
        }
        assert!(mysql("select sleep(1)", &entries(&["sleep"])).is_ok());
        // Executable comments stay refused on the raw text, before any list is read (SDB-116):
        // the session refuses them first (`run_read_only`, `check_agent_write`).
        assert!(
            crate::classify::reject_mysql_executable_comments(
                "mysql",
                "select lower('/*!50000 a') /*!50000 , sleep(10) */"
            )
            .is_err()
        );
        assert!(matches!(
            crate::check_agent_write(
                &spelaion_dialect::MysqlDialect,
                "insert into t values (1) /*!50000 , (sleep(10)) */",
                &entries(&["sleep"])
            ),
            Err(crate::WriteError::Rejected(reason)) if reason.contains("executable comment")
        ));
        // The person's own reads keep today's check.
        assert!(classify_read_only("mysql", "select order_total(1), sleep(1)").is_ok());
    }

    #[test]
    fn no_mysql_listed_name_is_refused_today() {
        let names = generated_agent_functions("mysql")
            .into_iter()
            .chain(MYSQL_SYNTAX.iter().copied());
        for name in names {
            assert_eq!(name.to_ascii_lowercase(), name);
            let sql = format!("select `{name}`(1)");
            let statement =
                sqlparser::parser::Parser::parse_sql(&sqlparser::dialect::MySqlDialect {}, &sql)
                    .unwrap_or_else(|e| panic!("{sql}: {e}"));
            assert_eq!(
                crate::classify::reaches_outside("mysql", &statement),
                None,
                "{name}"
            );
        }
        for line in MYSQL_LIST.lines().filter(|l| !l.starts_with('#')) {
            let words: Vec<_> = line.split_whitespace().collect();
            assert!(
                matches!(words.as_slice(), [_] | [_, "mysql" | "mariadb"]),
                "{line}"
            );
        }
    }

    /// SQLite's list, as agents get it, local files and files on a server alike.
    fn sqlite(sql: &str, functions: &AgentFunctions) -> Result<ReadKind, ReadError> {
        classify_agent_read("sqlite", sql, functions)
    }

    fn sqlite_write(sql: &str, functions: &AgentFunctions) -> Result<(), crate::WriteError> {
        crate::check_agent_write(&spelaion_dialect::SqliteDialect, sql, functions)
    }

    #[track_caller]
    fn sqlite_not_listed(sql: &str, functions: &AgentFunctions, name: &str) {
        match sqlite(sql, functions) {
            Err(ReadError::FunctionNotListed(reason)) => {
                assert!(reason.starts_with(&format!("{name}()")), "{sql}: {reason}")
            }
            other => panic!("{sql}: {other:?}"),
        }
    }

    #[track_caller]
    fn sqlite_reaches_outside(sql: &str, functions: &AgentFunctions) {
        match sqlite(sql, functions) {
            Err(ReadError::Rejected(reason)) => {
                assert!(reason.contains("reaches outside"), "{sql}: {reason}")
            }
            other => panic!("{sql}: {other:?}"),
        }
    }

    #[test]
    fn sqlite_has_its_list_and_ordinary_queries_pass() {
        let none = AgentFunctions::default();
        let listed = generated_agent_functions("sqlite");
        assert!(listed.len() > 100, "{}", listed.len());
        let local = generated_sqlite_agent_functions(true);
        let on_server = generated_sqlite_agent_functions(false);
        assert_eq!(local.len() + on_server.len(), listed.len());
        assert!(on_server.contains(&"lower") && !local.contains(&"lower"));
        for sql in [
            "select lower(name), upper(name), length(name), count(*) from t group by 1, 2, 3",
            "select LOWER(name), Upper(name), \"lower\"(name), `upper`(name) from t",
            "select date('now'), datetime(d, '+1 day'), strftime('%Y-%m', d), julianday(d), unixepoch(d) from t",
            "select current_timestamp, current_date, current_time, timediff(a, b) from t",
            "select coalesce(a, b), ifnull(a, 1), iif(a > 0, 'y', 'n'), nullif(a, 0), max(a, b), min(a, b) from t",
            "select substr(a, 1, 2), instr(a, 'x'), replace(a, 'x', 'y'), trim(a), ltrim(a), rtrim(a) from t",
            "select printf('%d', a), format('%s', a), quote(a), hex(a), unhex('00'), typeof(a), unicode(a), char(65) from t",
            "select abs(a), round(a, 2), sign(a), random(), hex(randomblob(4)), zeroblob(4), total(a), sum(a), avg(a) from t",
            "select group_concat(a, ',' order by a), string_agg(a, ','), concat(a, b), concat_ws(',', a, b) from t",
            "select row_number() over (order by a), rank() over w, lag(a) over w, ntile(2) over w from t window w as (order by a)",
            "select json_extract(doc, '$.a'), doc -> '$.a', doc ->> '$.a', json_object('a', 1), json_group_array(a) from t",
            "select key, value from json_each('[1, 2]'), json_tree('{\"a\": 1}')",
            "select t.a, j.value from t, json_each(t.doc) as j",
            "select name, type from pragma_table_info('t') union all select name, '' from pragma_index_list('t')",
            "select * from pragma_foreign_key_list('t'), pragma_table_xinfo('t'), pragma_index_xinfo('i')",
            "select * from pragma_table_list, pragma_database_list, sqlite_master",
            "select cast(a as integer), case when a like 'x%' then 1 when a glob 'y*' then 2 end from t",
            "select changes(), total_changes(), last_insert_rowid(), sqlite_version(), sqlite_source_id()",
            "select likely(a), unlikely(a), likelihood(a, 0.5) from t",
            "with recursive c(x) as (select 1 union all select x + 1 from c where x < 3) select sum(x) from c",
            "explain query plan select lower(a) from t where a in (select max(b) from u)",
        ] {
            if let Err(e) = sqlite(sql, &none) {
                panic!("{sql}: {e}");
            }
        }
        // Writes: a DEFAULT, an upsert, a generated column, an index on an expression, a view.
        for sql in [
            "insert into t (id, a, b) values (1, datetime('now'), lower('X')) on conflict (id) do update set a = excluded.a",
            "update t set a = a || '!', b = date(b, '+1 day') where id = 1",
            "create table u (id integer primary key, d text default (current_timestamp), g int as (id * 2))",
            "create index u_lower on u (lower(d))",
            "create view v as select lower(a) as a, count(*) as n from t group by 1",
            "delete from t where d < date('now', '-30 days')",
        ] {
            if let Err(e) = sqlite_write(sql, &none) {
                panic!("{sql}: {e}");
            }
        }
    }

    #[test]
    fn sqlite_refuses_what_is_not_a_built_in_that_only_computes() {
        let none = AgentFunctions::default();
        for (sql, name) in [
            // What the `sqlite3` shell adds on a server: SQL given as text, a wait, and
            // functions the bundled library does not have, refused until reviewed.
            ("select sha3_query('select 1')", "sha3_query"),
            ("select usleep(1000000)", "usleep"),
            ("select sha3('a'), base64('a')", "sha3"),
            ("select decimal_add('1', '2')", "decimal_add"),
            ("select a from t where regexp('x', a)", "regexp"),
            ("select shell_add_schema('a', 'b', 'c')", "shell_add_schema"),
            ("select * from generate_series(1, 3)", "generate_series"),
            ("select * from fsdir('/etc')", "fsdir"),
            ("select * from zipfile('/tmp/x.zip')", "zipfile"),
            ("select * from completion('sel')", "completion"),
            // Built-ins off the list: the error log, FTS's write and its C API, a check that
            // builds SQL.
            ("select sqlite_log(1, 'x')", "sqlite_log"),
            ("select optimize(t) from t", "optimize"),
            ("select fts5(null)", "fts5"),
            ("select rtreecheck('r')", "rtreecheck"),
            // Pragmas' tables that run ANALYZE, read the whole file or its settings, and the
            // file's pages.
            ("select * from pragma_optimize(65538)", "pragma_optimize"),
            (
                "select * from pragma_integrity_check('t')",
                "pragma_integrity_check",
            ),
            (
                "select * from pragma_quick_check('t')",
                "pragma_quick_check",
            ),
            (
                "select * from pragma_journal_mode('main')",
                "pragma_journal_mode",
            ),
            ("select * from dbstat('main')", "dbstat"),
            ("select * from sqlite_dbpage('main')", "sqlite_dbpage"),
            // A function or a table function written with a schema is never the built-in.
            ("select main.lower('a')", "main.lower"),
            ("select * from main.json_each('[1]')", "main.json_each"),
            (
                "select * from temp.pragma_table_info('t')",
                "temp.pragma_table_info",
            ),
            // An extension's function.
            ("select st_distance(a, b) from t", "st_distance"),
            // In nested places.
            ("select a from t where a in (select usleep(1))", "usleep"),
            (
                "with x as (select sha3_query(a) v from t) select * from x",
                "sha3_query",
            ),
            (
                "select * from (select * from generate_series(1, 2))",
                "generate_series",
            ),
            ("select (select sqlite_log(1, a)) from t", "sqlite_log"),
            ("explain query plan select usleep(1)", "usleep"),
        ] {
            sqlite_not_listed(sql, &none, name);
        }
        // Writes, and a view's query.
        for (sql, name) in [
            ("insert into t select usleep(1)", "usleep"),
            ("update t set a = sha3(a) where id = 1", "sha3"),
            ("create view v as select sha3_query(a) from t", "sha3_query"),
            (
                "create table u (id int, d text default (sqlite_log(1, 'x')))",
                "sqlite_log",
            ),
        ] {
            match sqlite_write(sql, &none) {
                Err(crate::WriteError::FunctionNotListed(reason)) => {
                    assert!(reason.starts_with(&format!("{name}()")), "{sql}: {reason}")
                }
                other => panic!("{sql}: {other:?}"),
            }
        }
    }

    #[test]
    fn sqlite_reads_names_as_the_engine_does_and_refused_names_win() {
        let none = AgentFunctions::default();
        // SQLite looks a function up without regard to case or quotes: a quoted name is the
        // built-in, and a refused name is refused however it is written.
        assert!(sqlite("select \"LOWER\"('a'), `Upper`('a'), [lower]('a')", &none).is_ok());
        for sql in [
            "select load_extension('/tmp/x.so')",
            "select readfile('/etc/passwd')",
            "select writefile('/tmp/x', 'a')",
            "select edit('a', 'vi')",
            "select fts3_tokenizer('simple')",
            "select \"ReadFile\"('/etc/passwd')",
            "select `LOAD_EXTENSION`('/tmp/x.so')",
            "select [readfile]('/etc/passwd')",
            "select * from t where a = (select writefile('/tmp/x', a))",
            "with x as (select readfile('/etc/passwd') as f) select * from x",
        ] {
            sqlite_reaches_outside(sql, &none);
        }
        // A connection's entry allows an extension's functions and the shell's, as written
        // and in any case, and never a refused name.
        let allowed = entries(&["sha3*", "readfile", "load_extension", "edit", "decimal_*"]);
        assert!(
            sqlite(
                "select sha3('a'), SHA3('a'), decimal_add('1', '2')",
                &allowed
            )
            .is_ok()
        );
        for sql in [
            "select readfile('/etc/passwd')",
            "select load_extension('/tmp/x.so')",
            "select edit('a', 'vi')",
        ] {
            sqlite_reaches_outside(sql, &allowed);
        }
        assert!(matches!(
            sqlite_write("insert into t select readfile('/etc/passwd')", &allowed),
            Err(crate::WriteError::Rejected(reason)) if reason.contains("reaches outside")
        ));
        // An entry with a schema allows calls written with it, and only those.
        let main = entries(&["main.*"]);
        assert!(sqlite("select * from main.json_each('[1]')", &main).is_ok());
        sqlite_not_listed("select sha3('a')", &main, "sha3");
        // The person's own reads keep today's check.
        assert!(classify_read_only("sqlite", "select sha3('a'), usleep(1)").is_ok());
        assert!(classify_read_only("sqlite", "select readfile('/etc/passwd')").is_err());
    }

    #[test]
    fn no_sqlite_listed_name_is_refused_today() {
        for name in generated_agent_functions("sqlite") {
            assert_eq!(name.to_ascii_lowercase(), name);
            let sql = format!("select \"{name}\"(1)");
            let statement =
                sqlparser::parser::Parser::parse_sql(&sqlparser::dialect::SQLiteDialect {}, &sql)
                    .unwrap_or_else(|e| panic!("{sql}: {e}"));
            assert_eq!(
                crate::classify::reaches_outside("sqlite", &statement),
                None,
                "{name}"
            );
        }
        for line in SQLITE_LIST.lines().filter(|l| !l.starts_with('#')) {
            let words: Vec<_> = line.split_whitespace().collect();
            assert!(matches!(words.as_slice(), [_] | [_, "local"]), "{line}");
        }
    }

    #[test]
    fn the_persons_own_statements_keep_todays_check() {
        let _list = WithTestList::on();
        // The person's reads (exports, the data search, statistics, plans) and a read-only
        // connection's editor call the person's functions.
        for sql in [
            "select my_func(a) from t",
            "select * from my_func(1)",
            "explain select my_func(a) from t",
        ] {
            assert!(classify_read_only("postgres", sql).is_ok(), "{sql}");
            assert!(
                classify_read_only_connection("postgres", sql).is_ok(),
                "{sql}"
            );
        }
        // Session setup keeps its own classifier too.
        assert!(crate::classify::classify_session_setup("postgres", "select my_func(1)").is_ok());
    }

    #[test]
    fn text_in_the_statement_does_not_count_as_a_call() {
        let _list = WithTestList::on();
        let none = AgentFunctions::default();
        passes("select 'Function { name' from t", &none);
        passes("select a as \"Function { x\" from t", &none);
        passes("select 'it''s Function {' , lower('\\') from t", &none);
    }

    #[test]
    fn the_tree_words_skip_literals() {
        let tree = r#"Function { name: "Function { x", quote: Some('"'), c: '\'', u: '\u{202e}' } TableFunction { x }"#;
        let words = tree_words(tree);
        assert_eq!(count_word(&words, "Function {"), 1, "{words}");
        // A walk that counted fewer nodes than the tree holds refuses the statement.
        let statement = sqlparser::parser::Parser::parse_sql(
            &sqlparser::dialect::PostgreSqlDialect {},
            "select lower(upper(a)) from t",
        )
        .unwrap()
        .remove(0);
        let seen = |functions, table_functions| Seen {
            functions,
            table_functions,
        };
        assert!(unvisited_calls(&statement, seen(2, 0)).is_none());
        assert!(unvisited_calls(&statement, seen(1, 0)).is_some());
        let statement = sqlparser::parser::Parser::parse_sql(
            &sqlparser::dialect::PostgreSqlDialect {},
            "select * from generate_series(1, lower('a'))",
        )
        .unwrap()
        .remove(0);
        assert!(unvisited_calls(&statement, seen(1, 1)).is_none());
        assert!(unvisited_calls(&statement, seen(1, 0)).is_some());
    }
}
