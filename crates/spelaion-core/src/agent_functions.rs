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
//! - an unquoted part is read as the engine reads it, in lower case; a quoted one as written;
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

/// An engine's list: the built-ins agents may call, and the schema that names them.
#[derive(Debug)]
pub(crate) struct EngineFunctions {
    /// The engine's system schemas (`pg_catalog`): a name written with one is a built-in.
    pub(crate) system_schemas: &'static [&'static str],
    /// The built-ins, in lower case.
    pub(crate) names: HashSet<&'static str>,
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

/// The names of a list file: one per line, `#` starts a comment line.
fn list_names(file: &'static str) -> impl Iterator<Item = &'static str> {
    file.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// An engine's generated list, as its data file has it (the built-in syntax is not on it), for
/// the tests that check it against the engine's catalog (ADR-072, point 9). Empty for an engine
/// without a list.
#[doc(hidden)]
pub fn generated_agent_functions(engine: &str) -> Vec<&'static str> {
    match engine {
        "postgres" => list_names(POSTGRES_LIST).collect(),
        _ => Vec::new(),
    }
}

static POSTGRES: LazyLock<EngineFunctions> = LazyLock::new(|| EngineFunctions {
    system_schemas: &["pg_catalog"],
    names: list_names(POSTGRES_LIST)
        .chain(POSTGRES_SYNTAX.iter().copied())
        .collect(),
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
        for part in &name.0 {
            match part {
                ObjectNamePart::Identifier(ident) => parts.push(read_part(ident)),
                ObjectNamePart::Function(_) => {
                    return ControlFlow::Break(AgentFunctionRefusal::Unreadable(format!(
                        "{name} is a name built by a function, which the agents' function check cannot read"
                    )));
                }
            }
        }
        let listed = |name: &str| self.list.names.contains(name);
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

/// A part of a name as the engine reads it: unquoted in lower case (ASCII, as PostgreSQL
/// folds it), quoted as written.
fn read_part(ident: &Ident) -> String {
    match ident.quote_style {
        Some(_) => ident.value.clone(),
        None => ident.value.to_ascii_lowercase(),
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
        for engine in ["mysql", "sqlite", "sqlserver", "duckdb"] {
            assert!(
                classify_agent_read(engine, "select my_func(1)", &none).is_ok(),
                "{engine}"
            );
        }
        assert!(classify_agent_read("mysql", "select load_file('x')", &none).is_err());
        let _list = WithTestList::on();
        assert!(classify_agent_read("mysql", "select my_func(1)", &none).is_ok());
        assert!(classify_agent_read("sqlite", "select my_func(1)", &none).is_ok());
    }

    /// PostgreSQL's generated list, as agents get it (no test list on).
    fn postgres(sql: &str, functions: &AgentFunctions) -> Result<ReadKind, ReadError> {
        classify_agent_read("postgres", sql, functions)
    }

    #[test]
    fn postgres_has_its_list_and_ordinary_queries_pass() {
        let none = AgentFunctions::default();
        assert!(generated_agent_functions("postgres").len() > 1000);
        assert!(generated_agent_functions("mysql").is_empty());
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
