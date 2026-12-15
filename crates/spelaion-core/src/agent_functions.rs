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
//!   `` `count` `` up as a stored function), and a database as written; on ClickHouse as
//!   written, quoted or not, with the list saying which names are case-insensitive and which
//!   aggregates take combinators (`countIf`); on Trino and Presto in lower case, quoted or not;
//!   on SQL Server a
//!   function's name without a schema in lower case when unquoted and never a built-in when
//!   bracketed or quoted (`[len](…)` is not the built-in), and every part of a name with a schema
//!   as written (`[dbo].[fn]` is `dbo.fn`; `dbo.FN` may be another function in a case-sensitive
//!   database); on SQLite every part in lower case, quoted or not, as SQLite looks names up;
//! - on SQL Server, a method of a value (`x.value(…)`, `g.STDistance(…)`, `FROM x.nodes(…)`) is
//!   allowed when its name, as written, is one of the methods of the built-in `xml`,
//!   `hierarchyid`, `geography` and `geometry` types; a static method (`geography::Point(…)`)
//!   only of those types; and `$PARTITION.pf(…)`, which only reads a partition function's
//!   boundaries;
//! - a call chained after a value (`x.f(1).g()`) is a method of that value: the first is read
//!   with the name before it (`dbo.f(1).x` is `dbo.f`), the next ones as methods only;
//! - on ClickHouse a table function (`FROM numbers(10)`) is matched against a list of its own:
//!   the session's `readonly` setting stops writes, not reads that reach outside the server;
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
    AccessExpr, CastKind, Expr, Function, Ident, ObjectName, ObjectNamePart, PipeOperator, Query,
    Statement, TableFactor, Value, Visit, Visitor,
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
    /// The methods of the engine's built-in types, as written (SQL Server's are case
    /// sensitive): a call with more than one part whose last part is one of these, unquoted, is
    /// a method of a value.
    pub(crate) methods: &'static [&'static str],
    /// Relations agents may not name at all, in lower case: refused wherever a table goes
    /// (`FROM`, a join, a CTE, a subquery, the target of a write), bare or with arguments,
    /// with any schema and any quoting, and no entry allows them. An exception to point 6, which
    /// checks a relation only when it has arguments.
    pub(crate) refused_relations: &'static [RefusedRelation],
}

/// A relation agents may not name ([`EngineFunctions::refused_relations`]), and why.
#[derive(Debug)]
pub(crate) struct RefusedRelation {
    pub(crate) name: &'static str,
    pub(crate) reason: &'static str,
}

/// SQLite's: virtual tables that do more than read rows, though written without arguments
/// they look like any table. `sqlite_dbpage` is in the test server's `sqlite3` shell (not in
/// the bundled SQLite); read bare, it hands out every page of the file, the bytes of deleted
/// rows included, and written, it changes them. `pragma_optimize` takes its argument as a
/// column too (`where arg = …`), and an agent's write is not stopped by `query_only`.
const SQLITE_REFUSED_RELATIONS: &[RefusedRelation] = &[
    RefusedRelation {
        name: "sqlite_dbpage",
        reason: "reads and writes the database file's raw pages, deleted rows included",
    },
    RefusedRelation {
        name: "pragma_optimize",
        reason: "runs PRAGMA optimize, which may write to the database",
    },
    RefusedRelation {
        name: "dbstat",
        reason: "reads how the database file's pages are used",
    },
];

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
    /// ClickHouse: every part as written, quoted or not (a function's name is case-sensitive,
    /// and quotes do not change it); its list says which names the server also finds in any
    /// letter case, and which aggregates take the combinators' suffixes
    /// ([`clickhouse_listed`]).
    Clickhouse,
    /// Trino and Presto: every part in lower case, quoted or not, as both servers read a
    /// function's name (`"LOWER"('a')` is `lower`).
    Trino,
    /// SQL Server: a function's name without a schema in lower case when unquoted (built-in names
    /// are not case sensitive), and never a built-in when bracketed or quoted (the server reads
    /// `[len](…)` as no function at all). A name with a schema as written, every part, quoted or
    /// not: a user's scalar function is always called with its schema, and whether `dbo.FN` is
    /// `dbo.fn` depends on the database's collation.
    Sqlserver,
    /// SQLite: every part in lower case, quoted or not. SQLite looks a function and a table-valued
    /// function up by name in any letter case, and a quoted name is the same name:
    /// `"LOWER"('A')` is `lower('A')`. No schema names a built-in (`main.lower(…)` does not parse
    /// on SQLite).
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

/// SQL Server's built-ins that only compute, from the T-SQL reference's index of functions and
/// reviewed by name (ADR-072, point 9): SQL Server lists no catalog of its built-in functions.
/// The catalog test (`tests/agents_engines.rs`) calls every name and fails when the server does
/// not know it.
const SQLSERVER_LIST: &str = include_str!("agent_functions/sqlserver.txt");

/// SQL Server's built-in syntax that the SQL parser reads as a call: `CURRENT_TIMESTAMP`,
/// `COALESCE`, `NULLIF`, `GROUP BY ROLLUP(…)` and `CUBE(…)`, the full-text predicates
/// `CONTAINS(…)` and `FREETEXT(…)`, and the table hints `WITH (INDEX(…), FORCESEEK(…))`. A
/// one-part call is never a user's scalar function on SQL Server, which needs its schema.
const SQLSERVER_SYNTAX: &[&str] = &[
    "coalesce",
    "contains",
    "cube",
    "current_timestamp",
    "forceseek",
    "freetext",
    "index",
    "nullif",
    "rollup",
];

/// The methods of SQL Server's built-in types agents may call on a value, as written: `xml`'s
/// that read (`modify` only stands in an `UPDATE … SET`, which the parser does not read),
/// `hierarchyid`'s, and `geography`'s and `geometry`'s. Those types are the server's own: no one
/// adds a method to them. The catalog test calls each on a value of its types.
#[doc(hidden)]
pub const SQLSERVER_XML_METHODS: &[&str] = &["exist", "nodes", "query", "value"];

#[doc(hidden)]
pub const SQLSERVER_HIERARCHYID_METHODS: &[&str] = &[
    "GetAncestor",
    "GetDescendant",
    "GetLevel",
    "GetReparentedValue",
    "IsDescendantOf",
    "ToString",
];

/// `geography`'s and `geometry`'s methods; each is a method of at least one of the two.
#[doc(hidden)]
pub const SQLSERVER_SPATIAL_METHODS: &[&str] = &[
    "AsBinaryZM",
    "AsGml",
    "AsTextZM",
    "BufferWithCurves",
    "BufferWithTolerance",
    "CurveToLineWithTolerance",
    "EnvelopeAngle",
    "EnvelopeCenter",
    "Filter",
    "InstanceOf",
    "IsValidDetailed",
    "MakeValid",
    "MinDbCompatibilityLevel",
    "NumRings",
    "Reduce",
    "ReorientObject",
    "RingN",
    "STArea",
    "STAsBinary",
    "STAsText",
    "STBoundary",
    "STBuffer",
    "STCentroid",
    "STContains",
    "STConvexHull",
    "STCrosses",
    "STCurveN",
    "STCurveToLine",
    "STDifference",
    "STDimension",
    "STDisjoint",
    "STDistance",
    "STEndPoint",
    "STEnvelope",
    "STEquals",
    "STExteriorRing",
    "STGeometryN",
    "STGeometryType",
    "STInteriorRingN",
    "STIntersection",
    "STIntersects",
    "STIsClosed",
    "STIsEmpty",
    "STIsRing",
    "STIsSimple",
    "STIsValid",
    "STLength",
    "STNumCurves",
    "STNumGeometries",
    "STNumInteriorRing",
    "STNumPoints",
    "STOverlaps",
    "STPointN",
    "STPointOnSurface",
    "STRelate",
    "STStartPoint",
    "STSymDifference",
    "STTouches",
    "STUnion",
    "STWithin",
    "ShortestLineTo",
    "ToString",
];

/// The built-in types whose static methods agents may call (`geography::Point(…)`): the
/// server's own, so no one adds a method to them.
const SQLSERVER_STATIC_TYPES: &[&str] = &["geography", "geometry", "hierarchyid"];

static SQLSERVER_METHODS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    SQLSERVER_XML_METHODS
        .iter()
        .chain(SQLSERVER_HIERARCHYID_METHODS)
        .chain(SQLSERVER_SPATIAL_METHODS)
        .copied()
        .collect()
});
/// SQLite's built-ins that only compute, for local files and for files on a server (ADR-018),
/// generated from the catalogs of the bundled SQLite and of the test server's `sqlite3` shell
/// and reviewed (`scripts/agent-functions-sqlite.sh`, ADR-072, point 9): its functions and its
/// table-valued functions (`json_each`, `pragma_table_info`…), marked `table`. A name only one
/// of them has is marked `local` (the bundled SQLite) or `shell` (the server's shell: SQLite's
/// math functions, which the bundled build leaves out, and `generate_series`). The shell's own
/// functions (`readfile`, `writefile`, `edit`, `sha3_query`, `shell_*`…) are not on it. libSQL
/// reads SQL as SQLite does and would use it too, but gets no agents yet (ADR-058).
const SQLITE_LIST: &str = include_str!("agent_functions/sqlite.txt");

/// A line of SQLite's list: its name, whether it is a table-valued function, and the one catalog
/// that has it (`local` or `shell`), if only one does.
fn sqlite_lines() -> impl Iterator<Item = (&'static str, bool, Option<&'static str>)> {
    SQLITE_LIST
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut words = line.split_whitespace();
            let name = words.next().unwrap_or(line);
            let mut table = false;
            let mut only = None;
            for word in words {
                match word {
                    "table" => table = true,
                    other => only = Some(other),
                }
            }
            (name, table, only)
        })
}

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
        // ClickHouse's functions, without the combinators' suffixes.
        "clickhouse" => clickhouse_lines()
            .filter(|(_, marks)| !marks.contains(&"combinator"))
            .map(|(name, _)| name)
            .collect(),
        "trino" => list_names(TRINO_LIST).collect(),
        "presto" => list_names(PRESTO_LIST).collect(),
        "sqlserver" => list_names(SQLSERVER_LIST).collect(),
        "sqlite" => sqlite_lines().map(|(name, _, _)| name).collect(),
        _ => Vec::new(),
    }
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

/// The names of SQLite's list that `catalog` (`local`, the bundled SQLite, or `shell`, the test
/// server's `sqlite3` shell) has, each with whether it is a table-valued function, for the tests
/// that ask each catalog for each of them.
#[doc(hidden)]
pub fn generated_sqlite_agent_functions(catalog: &str) -> Vec<(&'static str, bool)> {
    sqlite_lines()
        .filter(|(_, _, only)| only.is_none_or(|only| only == catalog))
        .map(|(name, table, _)| (name, table))
        .collect()
}

static POSTGRES: LazyLock<EngineFunctions> = LazyLock::new(|| EngineFunctions {
    system_schemas: &["pg_catalog"],
    names: list_names(POSTGRES_LIST)
        .chain(POSTGRES_SYNTAX.iter().copied())
        .collect(),
    rules: NameRules::Postgres,
    methods: &[],
    refused_relations: &[],
});

/// A built-in cannot be written with a schema on MySQL: `mysql.lower(…)` is a stored function of
/// the database `mysql`, as `sys.format_bytes(…)` is one of `sys`.
static MYSQL: LazyLock<EngineFunctions> = LazyLock::new(|| EngineFunctions {
    system_schemas: &[],
    names: list_names(MYSQL_LIST)
        .chain(MYSQL_SYNTAX.iter().copied())
        .collect(),
    rules: NameRules::Mysql,
    methods: &[],
    refused_relations: &[],
});

/// A built-in cannot be written with a schema on SQL Server: `sys.len(…)` is no function.
static SQLSERVER: LazyLock<EngineFunctions> = LazyLock::new(|| EngineFunctions {
    system_schemas: &[],
    names: list_names(SQLSERVER_LIST)
        .chain(SQLSERVER_SYNTAX.iter().copied())
        .collect(),
    rules: NameRules::Sqlserver,
    methods: SQLSERVER_METHODS.as_slice(),
    refused_relations: &[],
});

static SQLITE: LazyLock<EngineFunctions> = LazyLock::new(|| EngineFunctions {
    system_schemas: &[],
    names: sqlite_lines().map(|(name, _, _)| name).collect(),
    rules: NameRules::Sqlite,
    methods: &[],
    refused_relations: SQLITE_REFUSED_RELATIONS,
});

/// ClickHouse's functions that only compute, generated from the test image's `system.functions`
/// (the server's own, never a user's SQL or executable function) and reviewed
/// (`scripts/agent-functions-clickhouse.sh`, ADR-072, point 9). A line is a name as the server
/// writes it, then `aggregate`, `case-insensitive`, or `combinator` for an aggregate
/// combinator's suffix.
const CLICKHOUSE_LIST: &str = include_str!("agent_functions/clickhouse.txt");

/// ClickHouse's table functions that read nothing outside the server: generators and the
/// server's own tables, from `system.table_functions` and reviewed one by one (the same script).
/// The session's `readonly` setting stops writes, not reads that reach outside, so every other
/// table function is refused, and one a newer server adds too.
const CLICKHOUSE_TABLE_LIST: &str = include_str!("agent_functions/clickhouse-tables.txt");

/// What ClickHouse's list says beyond its exact names.
#[derive(Debug)]
struct ClickhouseNames {
    /// The names the server finds in any letter case, in lower case.
    case_insensitive: HashSet<String>,
    /// The aggregate functions, as written.
    aggregates: HashSet<&'static str>,
    /// The aggregate functions the server finds in any letter case, in lower case.
    aggregates_case_insensitive: HashSet<String>,
    /// The aggregate combinators' suffixes (`If`, `Array`, `State`…), as written.
    combinators: Vec<&'static str>,
    /// The table functions, as written.
    tables: HashSet<&'static str>,
}

/// A line of ClickHouse's list: its name and its marks.
fn clickhouse_lines() -> impl Iterator<Item = (&'static str, Vec<&'static str>)> {
    CLICKHOUSE_LIST
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut words = line.split_whitespace();
            let name = words.next().unwrap_or(line);
            (name, words.collect())
        })
}

static CLICKHOUSE_NAMES: LazyLock<ClickhouseNames> = LazyLock::new(|| {
    let mut names = ClickhouseNames {
        case_insensitive: HashSet::new(),
        aggregates: HashSet::new(),
        aggregates_case_insensitive: HashSet::new(),
        combinators: Vec::new(),
        tables: list_names(CLICKHOUSE_TABLE_LIST).collect(),
    };
    for (name, marks) in clickhouse_lines() {
        if marks.contains(&"combinator") {
            names.combinators.push(name);
            continue;
        }
        let insensitive = marks.contains(&"case-insensitive");
        if insensitive {
            names.case_insensitive.insert(name.to_ascii_lowercase());
        }
        if marks.contains(&"aggregate") {
            names.aggregates.insert(name);
            if insensitive {
                names
                    .aggregates_case_insensitive
                    .insert(name.to_ascii_lowercase());
            }
        }
    }
    names
});

/// No function is written with a schema on ClickHouse: `default.lower(…)` is no function.
static CLICKHOUSE: LazyLock<EngineFunctions> = LazyLock::new(|| EngineFunctions {
    system_schemas: &[],
    names: clickhouse_lines()
        .filter(|(_, marks)| !marks.contains(&"combinator"))
        .map(|(name, _)| name)
        .collect(),
    rules: NameRules::Clickhouse,
    methods: &[],
    refused_relations: &[],
});

/// Whether ClickHouse's list has `name`, as the server finds a function: by its exact name, by
/// its name in lower case when it is case-insensitive, or as an aggregate followed by one or
/// more combinators' suffixes (`countIf`, `sumArrayIf`, `COUNTIf`; a suffix is matched as
/// written, as the server matches it).
fn clickhouse_listed(name: &str) -> bool {
    let names = &*CLICKHOUSE_NAMES;
    CLICKHOUSE.names.contains(name)
        || names.case_insensitive.contains(&name.to_ascii_lowercase())
        || clickhouse_combined_aggregate(names, name)
}

/// `name` is an aggregate of the list followed by one or more combinators' suffixes.
fn clickhouse_combined_aggregate(names: &ClickhouseNames, name: &str) -> bool {
    names.combinators.iter().any(|suffix| {
        name.strip_suffix(suffix).is_some_and(|nested| {
            !nested.is_empty()
                && (names.aggregates.contains(nested)
                    || names
                        .aggregates_case_insensitive
                        .contains(&nested.to_ascii_lowercase())
                    || clickhouse_combined_aggregate(names, nested))
        })
    })
}

/// Trino's built-ins, generated from the test image's `SHOW FUNCTIONS` and reviewed
/// (`scripts/agent-functions-trino.sh`, ADR-072, point 9).
const TRINO_LIST: &str = include_str!("agent_functions/trino.txt");

/// Presto's built-ins, from the same script and its own test image.
const PRESTO_LIST: &str = include_str!("agent_functions/presto.txt");

/// Trino's and Presto's built-in syntax that the SQL parser reads as a call, though `SHOW
/// FUNCTIONS` does not list it: `COALESCE`, `IF`, `TRY`, `CURRENT_USER`, the SQL/JSON forms…
const TRINO_SYNTAX: &[&str] = &[
    "coalesce",
    "current_catalog",
    "current_path",
    "current_schema",
    "current_time",
    "current_timestamp",
    "current_user",
    "format",
    "grouping",
    "if",
    "json_array",
    "json_exists",
    "json_object",
    "json_query",
    "json_value",
    "localtime",
    "localtimestamp",
    "nullif",
    "try",
];

/// Both servers' sessions read SQL with one dialect (`trino`): an agent of either may call a
/// name of either list, and a server without it answers that it does not exist. A built-in is
/// written without a catalog and a schema: `system.builtin.lower(…)` is refused unless a
/// connection names it, as every catalog's function is (`pg.system.query`).
static TRINO: LazyLock<EngineFunctions> = LazyLock::new(|| EngineFunctions {
    system_schemas: &[],
    names: list_names(TRINO_LIST)
        .chain(list_names(PRESTO_LIST))
        .chain(TRINO_SYNTAX.iter().copied())
        .collect(),
    rules: NameRules::Trino,
    methods: &[],
    refused_relations: &[],
});

/// The names of ClickHouse's table function list, for the test that asks the server for each.
#[doc(hidden)]
pub fn generated_clickhouse_table_functions() -> Vec<&'static str> {
    list_names(CLICKHOUSE_TABLE_LIST).collect()
}

/// The lines of ClickHouse's function list, each a name and its marks (`aggregate`,
/// `case-insensitive`, `combinator`), for the test that asks the server for each.
#[doc(hidden)]
pub fn generated_clickhouse_agent_functions() -> Vec<(&'static str, Vec<&'static str>)> {
    clickhouse_lines().collect()
}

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
        "clickhouse" => Some(&CLICKHOUSE),
        // Presto's sessions classify as `trino`, its dialect.
        "trino" | "presto" => Some(&TRINO),
        // Babelfish gets no agents (ADR-020): only SQL Server's own sessions classify here.
        "sqlserver" => Some(&SQLSERVER),
        // Local files and files on a server (the server's `sqlite3` shell) alike.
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
    /// It names a relation agents may not name at all ([`EngineFunctions::refused_relations`]):
    /// no entry allows it.
    #[error("{0}")]
    RefusedRelation(String),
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
                AgentFunctionRefusal::Unreadable(reason)
                | AgentFunctionRefusal::RefusedRelation(reason) => ReadError::Rejected(reason),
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
            chained: HashSet::new(),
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
    /// The calls of a chain (`x.f(1).g()`), already checked with what stands before them when
    /// the walk met the chain: the walk only counts them when it reaches them.
    chained: HashSet<*const Function>,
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
    /// Refuses a relation agents may not name ([`EngineFunctions::refused_relations`]): its
    /// own name (the last part), as the engine reads it, whatever schema or quotes it is
    /// written with.
    fn relation(&self, relation: &ObjectName) -> ControlFlow<AgentFunctionRefusal> {
        let Some(ObjectNamePart::Identifier(ident)) = relation.0.last() else {
            // A name built by a function: `call` refuses it where it is a call; as a table, it
            // names nothing this list could compare.
            return ControlFlow::Continue(());
        };
        if self.list.refused_relations.is_empty() {
            return ControlFlow::Continue(());
        }
        let (name, _) = read_part(self.list.rules, ident, true, relation.0.len() > 1);
        match self
            .list
            .refused_relations
            .iter()
            .find(|refused| refused.name == name)
        {
            Some(refused) => ControlFlow::Break(AgentFunctionRefusal::RefusedRelation(format!(
                "{relation} is refused to agents: it {}",
                refused.reason
            ))),
            None => ControlFlow::Continue(()),
        }
    }

    fn call(&mut self, name: &ObjectName) -> ControlFlow<AgentFunctionRefusal> {
        // A method of a value (`x.value(…)`, `t.c.STAsText()`), by its own name as written.
        if name.0.len() > 1 && self.is_method(name.0.last()) {
            return ControlFlow::Continue(());
        }
        let mut parts = Vec::with_capacity(name.0.len());
        let last = name.0.len().saturating_sub(1);
        let qualified = name.0.len() > 1;
        // Whether the function's own name (the last part) may be a built-in, as the engine
        // reads it.
        let mut built_in = true;
        for (i, part) in name.0.iter().enumerate() {
            match part {
                ObjectNamePart::Identifier(ident) => {
                    let (text, may_be_built_in) =
                        read_part(self.list.rules, ident, i == last, qualified);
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
        let listed = |name: &str| built_in && listed_name(self.list, name);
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

    /// Whether `part` is, unquoted and as written, a method of the engine's built-in types.
    fn is_method(&self, part: Option<&ObjectNamePart>) -> bool {
        matches!(
            part,
            Some(ObjectNamePart::Identifier(ident))
                if ident.quote_style.is_none() && self.list.methods.contains(&ident.value.as_str())
        )
    }

    /// A chain of accesses after `root` (`x.f(1).g()`, `dbo.f(1).x`, `$PARTITION.pf(a)`): each
    /// call in it is checked here, and only counted when the walk reaches it. The first call
    /// after a name is read with that name before it (`dbo.f` is a function of `dbo`); every
    /// other call is a method of the value before it.
    fn chain(&mut self, root: &Expr, chain: &[AccessExpr]) -> ControlFlow<AgentFunctionRefusal> {
        for (i, access) in chain.iter().enumerate() {
            let AccessExpr::Dot(Expr::Function(function)) = access else {
                continue;
            };
            self.chained.insert(function as *const Function);
            if i == 0 {
                let before: Option<Vec<Ident>> = match root {
                    Expr::Identifier(ident) => Some(vec![ident.clone()]),
                    Expr::CompoundIdentifier(idents) => Some(idents.clone()),
                    _ => None,
                };
                if let Some(before) = before {
                    let mut name: Vec<ObjectNamePart> =
                        before.into_iter().map(ObjectNamePart::Identifier).collect();
                    name.extend(function.name.0.iter().cloned());
                    self.call(&ObjectName(name))?;
                    continue;
                }
                // `$PARTITION.pf(a)`: the partition a value falls in, from the boundaries of the
                // partition function `pf`, which runs no code.
                if self.list.rules == NameRules::Sqlserver
                    && matches!(root, Expr::Value(value)
                        if matches!(&value.value, Value::Placeholder(p) if p.eq_ignore_ascii_case("$partition")))
                {
                    continue;
                }
            }
            if !(function.name.0.len() == 1 && self.is_method(function.name.0.last())) {
                return ControlFlow::Break(AgentFunctionRefusal::Unreadable(format!(
                    "{}() is called as a method of a value, and it is not a method agents may call",
                    function.name
                )));
            }
        }
        ControlFlow::Continue(())
    }
}

/// Whether the engine's list has the function `name`, read as the engine reads it.
fn listed_name(list: &EngineFunctions, name: &str) -> bool {
    match list.rules {
        NameRules::Clickhouse => clickhouse_listed(name),
        NameRules::Postgres
        | NameRules::Mysql
        | NameRules::Trino
        | NameRules::Sqlserver
        | NameRules::Sqlite => list.names.contains(name),
    }
}

impl Calls<'_> {
    /// `FROM f(…)`: on ClickHouse a table function, matched against its own list, exactly as
    /// written (the server finds a table function by its exact name), or allowed by an entry;
    /// on every other engine a call like any other.
    fn table_call(&mut self, name: &ObjectName) -> ControlFlow<AgentFunctionRefusal> {
        if self.list.rules != NameRules::Clickhouse {
            return self.call(name);
        }
        let allowed = match name.0.as_slice() {
            [ObjectNamePart::Identifier(ident)] => {
                CLICKHOUSE_NAMES.tables.contains(ident.value.as_str())
                    || self.entries.iter().any(|e| e.allows(None, &ident.value))
            }
            [
                ObjectNamePart::Identifier(schema),
                ObjectNamePart::Identifier(ident),
            ] => self
                .entries
                .iter()
                .any(|e| e.allows(Some(&schema.value), &ident.value)),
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
fn read_part(rules: NameRules, ident: &Ident, last: bool, qualified: bool) -> (String, bool) {
    let quoted = ident.quote_style.is_some();
    match rules {
        // Unquoted in lower case (ASCII, as PostgreSQL folds it), quoted as written.
        NameRules::Postgres if quoted => (ident.value.clone(), true),
        NameRules::Postgres => (ident.value.to_ascii_lowercase(), true),
        NameRules::Mysql if !last => (ident.value.clone(), true),
        NameRules::Mysql if quoted => (ident.value.clone(), false),
        NameRules::Mysql => (ident.value.to_ascii_lowercase(), true),
        NameRules::Clickhouse => (ident.value.clone(), true),
        NameRules::Trino => (ident.value.to_ascii_lowercase(), true),
        NameRules::Sqlserver if qualified => (ident.value.clone(), false),
        NameRules::Sqlserver if quoted => (ident.value.clone(), false),
        NameRules::Sqlserver => (ident.value.to_ascii_lowercase(), true),
        // ASCII, as SQLite folds names.
        NameRules::Sqlite => (ident.value.to_ascii_lowercase(), true),
    }
}

impl Visitor for Calls<'_> {
    type Break = AgentFunctionRefusal;

    fn pre_visit_relation(&mut self, relation: &ObjectName) -> ControlFlow<Self::Break> {
        // Every table name, wherever it goes (`FROM`, a join, a CTE's body, a subquery, the
        // target of `INSERT`, `UPDATE` or `DELETE`), with or without arguments.
        self.relation(relation)
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<Self::Break> {
        // A call anywhere an expression goes: the select list, WHERE, ORDER BY, an aggregate's
        // FILTER and ORDER BY, a window, a DEFAULT, an index's expression, ON CONFLICT,
        // RETURNING, MERGE, a LATERAL VIEW, a method (`x.f()`)…
        match expr {
            Expr::Function(function) => {
                self.seen.functions += 1;
                if self.chained.contains(&(function as *const Function)) {
                    return ControlFlow::Continue(());
                }
                self.call(&function.name)
            }
            Expr::CompoundFieldAccess { root, access_chain } => self.chain(root, access_chain),
            // On SQL Server `::` is no cast: it calls a type's static method
            // (`geography::Point(…)`), which the parser holds as a cast to a type.
            Expr::Cast {
                kind: CastKind::DoubleColon,
                expr,
                data_type,
                ..
            } if self.list.rules == NameRules::Sqlserver => {
                let built_in = matches!(&**expr, Expr::Identifier(ident)
                    if ident.quote_style.is_none()
                        && SQLSERVER_STATIC_TYPES.contains(&ident.value.to_ascii_lowercase().as_str()));
                if built_in {
                    ControlFlow::Continue(())
                } else {
                    ControlFlow::Break(AgentFunctionRefusal::Unreadable(format!(
                        "{expr}::{data_type} calls a static method of a type other than geography, geometry and hierarchyid, which agents may not call"
                    )))
                }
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
                // A refused relation's own refusal first: no entry lifts it.
                self.relation(name)?;
                self.table_call(name)
            }
            // `LATERAL f(…)`.
            TableFactor::Function { name, .. } => {
                self.seen.functions += 1;
                self.relation(name)?;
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
        methods: &[],
        refused_relations: &[],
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
        assert!(classify_agent_read("duckdb", "select my_func(1)", &none).is_ok());
        assert!(classify_agent_read("duckdb", "select read_text('x')", &none).is_err());
        let _list = WithTestList::on();
        assert!(classify_agent_read("duckdb", "select my_func(1)", &none).is_ok());
    }

    /// PostgreSQL's generated list, as agents get it (no test list on).
    fn postgres(sql: &str, functions: &AgentFunctions) -> Result<ReadKind, ReadError> {
        classify_agent_read("postgres", sql, functions)
    }

    #[test]
    fn postgres_has_its_list_and_ordinary_queries_pass() {
        let none = AgentFunctions::default();
        assert!(generated_agent_functions("postgres").len() > 1000);
        assert!(generated_agent_functions("duckdb").is_empty());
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

    /// SQL Server's list, as agents get it.
    fn sqlserver(sql: &str, functions: &AgentFunctions) -> Result<ReadKind, ReadError> {
        classify_agent_read("sqlserver", sql, functions)
    }

    fn sqlserver_write(sql: &str, functions: &AgentFunctions) -> Result<(), crate::WriteError> {
        crate::check_agent_write(&spelaion_dialect::SqlServerDialect, sql, functions)
    }

    #[track_caller]
    fn sqlserver_not_listed(sql: &str, functions: &AgentFunctions, name: &str) {
        match sqlserver(sql, functions) {
            Err(ReadError::FunctionNotListed(reason)) => {
                assert!(reason.starts_with(&format!("{name}()")), "{sql}: {reason}")
            }
            other => panic!("{sql}: {other:?}"),
        }
    }

    #[track_caller]
    fn sqlserver_unreadable(sql: &str, functions: &AgentFunctions, says: &str) {
        match sqlserver(sql, functions) {
            Err(ReadError::Rejected(reason)) => assert!(reason.contains(says), "{sql}: {reason}"),
            other => panic!("{sql}: {other:?}"),
        }
    }

    #[test]
    fn sqlserver_has_its_list_and_ordinary_queries_pass() {
        let none = AgentFunctions::default();
        assert!(generated_agent_functions("sqlserver").len() > 200);
        for sql in [
            "select len(name), upper(name), LOWER(name), Left(name, 2), count(*) from t group by len(name), upper(name), lower(name), left(name, 2)",
            "select top 5 dateadd(day, 1, d), datediff(day, a, b), datepart(year, d), eomonth(d), format(d, 'yyyy-MM') from t",
            "select getdate(), sysdatetime(), current_timestamp, current_user, session_user, @@version, @@rowcount",
            "select coalesce(a, b), nullif(a, 0), isnull(a, 1), iif(a > 0, 1, 0), choose(1, 'a', 'b'), greatest(a, b) from t",
            "select cast(a as int), convert(varchar(10), d, 120), try_convert(int, a), try_cast(a as int) from t",
            "select substring(a, 1, 2), trim(a), ltrim(a), rtrim(a), replace(a, 'x', 'y'), concat_ws(',', a, b), string_agg(a, ',') within group (order by a) from t",
            "select row_number() over (order by a), rank() over (order by a), lag(a) over (order by a), percentile_cont(0.5) within group (order by a) over () from t",
            "select json_value(doc, '$.a'), json_query(doc, '$.a'), isjson(doc), json_object('a': 1), json_array(1, 2) from t",
            "select * from openjson('[1, 2]') with (x int '$')",
            "select * from t cross apply openjson(t.doc)",
            "select value from string_split('a,b', ',')",
            "select * from t cross apply string_split(t.a, ',') s",
            "select value from generate_series(1, 10)",
            "select object_id('t'), object_name(1), db_name(), schema_name(), objectproperty(1, 'IsTable'), object_definition(object_id('v'))",
            "select newid(), rand(), checksum(a), binary_checksum(*), hashbytes('SHA2_256', a), crypt_gen_random(8) from t",
            "select a from t group by rollup(a)",
            "select a from t group by cube(a, b)",
            "select * from t where contains(c, 'x') or freetext(c, 'y')",
            "select * from containstable(t, c, 'x')",
            "select * from t with (index(ix_a))",
            "select * from t pivot (sum(a) for b in ([x], [y])) p",
            // Methods of the built-in types, on a column, a variable and a table's column.
            "select x.value('(/a)[1]', 'int'), x.query('/a'), x.exist('/a') from t",
            "select @x.value('.', 'int')",
            "select t.x.value('.', 'int') from t",
            "select n.c.value('.', 'int') from t cross apply t.x.nodes('/a') as n(c)",
            "select g.STAsText(), g.STDistance(h), g.STIntersects(h), g.MakeValid() from t",
            "select h.GetLevel(), h.GetAncestor(1).ToString(), h.IsDescendantOf(hierarchyid::GetRoot()) from t",
            "select geography::Point(1, 2, 4326), geometry::STGeomFromText('POINT(1 1)', 0), hierarchyid::Parse('/1/')",
            "select $partition.pf(a) from t",
            "explain select lower(a) from t",
        ] {
            if let Err(e) = sqlserver(sql, &none) {
                panic!("{sql}: {e}");
            }
        }
        // Writes: a DEFAULT, a view, MERGE.
        for sql in [
            "insert into t (id, a, b) values (1, newid(), getdate())",
            "update t set a = upper(a), d = dateadd(day, 1, d) where id = 1",
            "create view v as select lower(a) as a, count(*) as n from t group by lower(a)",
            "merge into t using s on t.id = s.id when matched then update set a = upper(s.a) when not matched then insert (a) values (lower(s.a));",
            "delete from t where d < dateadd(day, -30, getdate())",
        ] {
            if let Err(e) = sqlserver_write(sql, &none) {
                panic!("{sql}: {e}");
            }
        }
    }

    #[test]
    fn sqlserver_refuses_what_is_not_a_built_in_that_only_computes() {
        let none = AgentFunctions::default();
        for (sql, name) in [
            // A user's scalar function, CLR or not, is always written with its schema.
            ("select dbo.order_total(1)", "dbo.order_total"),
            ("select [dbo].[order_total](1)", "[dbo].[order_total]"),
            (
                "select spelaion.dbo.order_total(1)",
                "spelaion.dbo.order_total",
            ),
            // A user's table-valued function, with its schema or without one.
            ("select * from dbo.orders_of(1)", "dbo.orders_of"),
            ("select * from orders_of(1)", "orders_of"),
            (
                "select * from t cross apply dbo.orders_of(t.id) o",
                "dbo.orders_of",
            ),
            // The sys schema's functions are written with it: only an entry allows them.
            (
                "select * from sys.dm_exec_sql_text(0x01)",
                "sys.dm_exec_sql_text",
            ),
            (
                "select * from sys.fn_get_audit_file('x', null, null)",
                "sys.fn_get_audit_file",
            ),
            (
                "select * from sys.fn_helpcollations()",
                "sys.fn_helpcollations",
            ),
            // A built-in's name with a schema is not the built-in.
            ("select dbo.len('a')", "dbo.len"),
            ("select sys.len('a')", "sys.len"),
            // Left off by review.
            ("select pwdcompare('x', 0x01)", "pwdcompare"),
            (
                "select loginproperty('sa', 'PasswordHash')",
                "loginproperty",
            ),
            ("select decryptbykey(a) from t", "decryptbykey"),
            ("select certprivatekey(1, 'x')", "certprivatekey"),
            (
                "select applock_test('public', 'x', 'Exclusive', 'Transaction')",
                "applock_test",
            ),
            ("select cursor_status('global', 'c')", "cursor_status"),
            ("select eventdata()", "eventdata"),
            ("select {fn ucase('a')}", "ucase"),
            // In a nested place.
            ("select a from t where a in (select dbo.f(1))", "dbo.f"),
            (
                "with x as (select dbo.f(a) v from t) select * from x",
                "dbo.f",
            ),
            ("select (dbo.f(1)).x", "dbo.f"),
        ] {
            sqlserver_not_listed(sql, &none, name);
        }
        // The rowset functions and four-part names stay refused for everyone, entries or not.
        let wide = entries(&[
            "openrowset",
            "openquery",
            "opendatasource",
            "srv.*",
            "dbo.*",
        ]);
        for sql in [
            "select * from openrowset('SQLNCLI', 'server=x', 'select 1')",
            "select * from openquery(other, 'select 1')",
            "select * from srv.spelaion.dbo.t",
        ] {
            assert!(
                matches!(sqlserver(sql, &wide), Err(ReadError::Rejected(r)) if r.contains("reaches outside") || r.contains("another server")),
                "{sql}"
            );
        }
        for sql in [
            "insert into t select * from openquery(other, 'select 1')",
            "insert into t select * from srv.spelaion.dbo.t",
        ] {
            assert!(
                matches!(
                    sqlserver_write(sql, &wide),
                    Err(crate::WriteError::Rejected(_))
                ),
                "{sql}"
            );
        }
        // And as writes, a user's function is refused too.
        for sql in [
            "insert into t (a) values (dbo.f(1))",
            "update t set a = dbo.f(a) where id = 1",
            "insert into t (a) select a from dbo.orders_of(1)",
        ] {
            assert!(
                matches!(
                    sqlserver_write(sql, &none),
                    Err(crate::WriteError::FunctionNotListed(_))
                ),
                "{sql}"
            );
        }
    }

    #[test]
    fn sqlserver_reads_names_as_the_server_does() {
        let none = AgentFunctions::default();
        // A bracketed or quoted name without a schema is not the built-in (`[len](…)` is no
        // function on SQL Server).
        sqlserver_not_listed("select [len]('a')", &none, "[len]");
        sqlserver_not_listed("select \"len\"('a')", &none, "\"len\"");
        // An entry allows a user's function by its schema and name; bracket names are names
        // with a schema, compared as written.
        let entry = entries(&["dbo.order_total", "\"Reports\".\"Total\"", "orders_of"]);
        for sql in [
            "select dbo.order_total(1)",
            "select [dbo].[order_total](1)",
            "select \"dbo\".\"order_total\"(1)",
            "select [Reports].[Total](1), Reports.Total(1)",
            "select * from orders_of(1)",
            "select dbo.order_total(1).ToString()",
        ] {
            if let Err(e) = sqlserver(sql, &entry) {
                panic!("{sql}: {e}");
            }
        }
        for (sql, name) in [
            ("select DBO.order_total(1)", "DBO.order_total"),
            ("select dbo.Order_Total(1)", "dbo.Order_Total"),
            ("select [DBO].[ORDER_TOTAL](1)", "[DBO].[ORDER_TOTAL]"),
            ("select reports.total(1)", "reports.total"),
            ("select order_total(1)", "order_total"),
            ("select other.order_total(1)", "other.order_total"),
            (
                "select spelaion.dbo.order_total(1)",
                "spelaion.dbo.order_total",
            ),
            ("select * from dbo.orders_of(1)", "dbo.orders_of"),
        ] {
            sqlserver_not_listed(sql, &entry, name);
        }
        // `dbo.*` allows the schema's functions, not another schema's.
        assert!(sqlserver("select dbo.anything(1)", &entries(&["dbo.*"])).is_ok());
        sqlserver_not_listed(
            "select sales.anything(1)",
            &entries(&["dbo.*"]),
            "sales.anything",
        );
        // A connection's entry never allows a refused name.
        assert!(matches!(
            sqlserver("select * from openquery(other, 'select 1')", &entries(&["openquery"])),
            Err(ReadError::Rejected(r)) if r.contains("reaches outside")
        ));
        // The person's own reads keep today's check.
        assert!(classify_read_only("sqlserver", "select dbo.order_total(1), x.evil()").is_ok());
    }

    #[test]
    fn sqlserver_methods_and_chains_do_not_hide_a_call() {
        let none = AgentFunctions::default();
        // A method's name is compared as written: SQL Server's are case sensitive.
        sqlserver_not_listed("select x.VALUE('.', 'int') from t", &none, "x.VALUE");
        sqlserver_not_listed("select x.[value]('.', 'int') from t", &none, "x.[value]");
        sqlserver_not_listed("select g.stastext() from t", &none, "g.stastext");
        // A name that is no method of a built-in type, after a value, is a user's function.
        sqlserver_not_listed("select x.evil(1) from t", &none, "x.evil");
        sqlserver_not_listed("select t.x.evil(1) from t", &none, "t.x.evil");
        sqlserver_not_listed(
            "select * from t cross apply t.x.evil(1) e",
            &none,
            "t.x.evil",
        );
        // A call chained after a call is checked with the name before it: `dbo.len(1).x` is the
        // user's `dbo.len`, not the built-in `len`.
        sqlserver_not_listed("select dbo.len(1).ToString()", &none, "dbo.len");
        sqlserver_not_listed("select dbo.f(1).value('.', 'int')", &none, "dbo.f");
        sqlserver_not_listed("select x.f(1).g(2) from t", &none, "x.f");
        // A call chained after a method is only a method of its value.
        sqlserver_unreadable(
            "select h.GetAncestor(1).evil() from t",
            &none,
            "called as a method of a value",
        );
        sqlserver_unreadable(
            "select h.GetAncestor(1).len('a') from t",
            &none,
            "called as a method of a value",
        );
        // A static method only of the server's own types.
        sqlserver_unreadable(
            "select dbo.MyType::Create(1)",
            &none,
            "static method of a type other than",
        );
        sqlserver_unreadable(
            "select [geography]::Point(1, 2, 4326)",
            &none,
            "static method of a type other than",
        );
        sqlserver_unreadable("select x::Evil(1) from t", &none, "static method");
        // Nor in a write.
        assert!(matches!(
            sqlserver_write("update t set a = dbo.MyType::Create(1)", &none),
            Err(crate::WriteError::Rejected(_))
        ));
        // `NEXT VALUE FOR` does not parse: refused, as anything the barrier cannot read.
        assert!(sqlserver("select next value for dbo.s", &none).is_err());
    }

    #[test]
    fn no_sqlserver_listed_name_is_refused_today() {
        let names = generated_agent_functions("sqlserver")
            .into_iter()
            .chain(SQLSERVER_SYNTAX.iter().copied());
        for name in names {
            assert_eq!(name.to_ascii_lowercase(), name);
            let sql = format!("select {name}(1)");
            let statement =
                sqlparser::parser::Parser::parse_sql(&sqlparser::dialect::MsSqlDialect {}, &sql)
                    .unwrap_or_else(|e| panic!("{sql}: {e}"));
            assert_eq!(
                crate::classify::reaches_outside("sqlserver", &statement),
                None,
                "{name}"
            );
        }
        for method in SQLSERVER_METHODS.iter() {
            assert!(
                !["openrowset", "openquery", "opendatasource"]
                    .contains(&method.to_ascii_lowercase().as_str())
            );
        }
    }

    /// SQLite's list, as agents get it, local files and files on a server alike.
    fn sqlite(sql: &str, functions: &AgentFunctions) -> Result<ReadKind, ReadError> {
        classify_agent_read("sqlite", sql, functions)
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

    #[test]
    fn sqlite_has_its_list_and_ordinary_queries_pass() {
        let none = AgentFunctions::default();
        assert!(generated_agent_functions("sqlite").len() > 150);
        let local = generated_sqlite_agent_functions("local");
        let shell = generated_sqlite_agent_functions("shell");
        // The math functions are the shell's; the bundled build leaves them out.
        assert!(shell.contains(&("sqrt", false)) && !local.contains(&("sqrt", false)));
        assert!(local.contains(&("json_each", true)) && shell.contains(&("json_each", true)));
        assert!(local.contains(&("pragma_table_info", true)));
        assert!(shell.contains(&("generate_series", true)));
        for sql in [
            "select lower(name), upper(name), length(name), count(*) from t group by 1, 2, 3",
            "select LOWER(a), \"Upper\"(a), [lower](a), `upper`(a), substr(a, 1, 2) from t",
            "select date('now'), datetime(d, '+1 day'), strftime('%Y', d), julianday(d), unixepoch() from t",
            "select coalesce(a, b), ifnull(a, 1), nullif(a, 0), iif(a > 0, 'y', 'n'), max(a, b) from t",
            "select group_concat(a, ','), string_agg(a, ','), total(a), avg(a), sum(a) from t",
            "select row_number() over (order by a), rank() over (order by a), lag(a) over () from t",
            "select json_extract(doc, '$.a'), doc -> '$.a', doc ->> '$.a', json_object('a', 1) from t",
            "select key, value from json_each('[1, 2]'), json_tree('{}')",
            "select name, type from pragma_table_info('t')",
            "select * from pragma_index_list('t') join pragma_foreign_key_list('t')",
            "select name from sqlite_schema where type = 'table'",
            "select random(), randomblob(4), hex(a), quote(a), typeof(a), printf('%d', a) from t",
            "select changes(), total_changes(), last_insert_rowid(), sqlite_version()",
            "select sqrt(a), pow(a, 2), ln(a), floor(a), ceil(a), pi() from t",
            "select value from generate_series(1, 3)",
            "select a from t where a like 'x%' and b glob 'y*' and c regexp 'z'",
            "select cast(a as text), a collate nocase from t",
            "explain query plan select lower(a) from t",
        ] {
            if let Err(e) = sqlite(sql, &none) {
                panic!("{sql}: {e}");
            }
        }
        // Writes: a DEFAULT, an expression index, an upsert.
        for sql in [
            "insert into t (a, d) values (lower('X'), datetime('now')) on conflict (a) do update set d = excluded.d",
            "update t set a = upper(a), d = date(d, '+1 day') where a = 'x'",
            "create table u (id integer primary key, d text default (datetime('now')))",
            "create index u_lower on t (lower(a))",
            "delete from t where d < date('now', '-30 days')",
        ] {
            if let Err(e) = crate::check_agent_write(&spelaion_dialect::SqliteDialect, sql, &none) {
                panic!("{sql}: {e}");
            }
        }
    }

    #[test]
    fn sqlite_refuses_sql_text_and_the_pragma_optimize_and_dbstat_relations() {
        let lifted = entries(&[
            "sha3*",
            "sha3_query",
            "pragma_optimize",
            "pragma_*",
            "dbstat",
            "main.*",
        ]);
        for functions in [&AgentFunctions::default(), &lifted] {
            for (sql, reason) in [
                ("select sha3_query('select 1')", "runs SQL given as text"),
                (
                    "with x as (select SHA3_QUERY(a) v from t) select * from x",
                    "runs SQL given as text",
                ),
                ("select * from pragma_optimize", "is refused to agents"),
                (
                    "select * from pragma_optimize where arg = 65538",
                    "is refused to agents",
                ),
                (
                    "select * from pragma_optimize(65538)",
                    "is refused to agents",
                ),
                (
                    "select * from main.\"PRAGMA_OPTIMIZE\"",
                    "is refused to agents",
                ),
                ("select * from dbstat", "is refused to agents"),
                ("select * from dbstat('main')", "is refused to agents"),
                (
                    "select a from t where a in (select pageno from [DbStat])",
                    "is refused to agents",
                ),
            ] {
                match sqlite(sql, functions) {
                    Err(ReadError::Rejected(why)) => {
                        assert!(why.contains(reason), "{sql}: {why}")
                    }
                    other => panic!("{sql}: {other:?}"),
                }
                let write = format!("insert into t (a) select 1 where exists ({sql})");
                // A CTE cannot stand inside `exists (…)` for this parser; the plain read covers it.
                if sql.starts_with("with") {
                    continue;
                }
                match crate::check_agent_write(&spelaion_dialect::SqliteDialect, &write, functions)
                {
                    Err(crate::WriteError::Rejected(why)) => {
                        assert!(why.contains(reason), "{write}: {why}")
                    }
                    other => panic!("{write}: {other:?}"),
                }
            }
        }
    }

    #[test]
    fn sqlite_refuses_what_is_not_a_built_in_that_only_computes() {
        let none = AgentFunctions::default();
        for (sql, name) in [
            // An extension's function (libSQL's vectors, SpatiaLite's) and a made-up one.
            (
                "select vector_distance_cos(a, b) from t",
                "vector_distance_cos",
            ),
            ("select st_area(g) from t", "st_area"),
            ("select my_func(1)", "my_func"),
            // The shell's own, besides the file functions refused for everyone.
            (
                "select shell_add_schema('x', 'main', 't')",
                "shell_add_schema",
            ),
            ("select usleep(1000)", "usleep"),
            ("select * from fsdir('/etc')", "fsdir"),
            ("select * from zipfile('x.zip')", "zipfile"),
            ("select sha3(a) from t", "sha3"),
            // Built-ins that write, log or hand out pointers, and what reads raw pages or
            // compiles SQL text.
            ("select optimize(t) from t", "optimize"),
            ("select sqlite_log(1, 'x')", "sqlite_log"),
            ("select fts5(null)", "fts5"),
            ("select * from bytecode('select 1')", "bytecode"),
            ("select * from fts3tokenize('simple', 'x')", "fts3tokenize"),
            // No schema names a built-in, and quoting does not make another name.
            ("select main.lower('a')", "main.lower"),
            ("select * from main.json_each('[1]')", "main.json_each"),
            ("select \"my_func\"(1)", "\"my_func\""),
            // In a nested place.
            (
                "select a from t where a in (select my_func(b) from u)",
                "my_func",
            ),
        ] {
            sqlite_not_listed(sql, &none, name);
        }
        // A virtual table read without arguments is a table to the list (ADR-072, point 6), as
        // any relation is. `sqlite_dbpage` is an exception: the file's raw pages, deleted rows included, are
        // refused to agents however the relation is written, read or written, and no entry
        // lifts it (SDB-492, Pablo's decision).
        let lifted = entries(&["sqlite_dbpage", "main.sqlite_dbpage", "sqlite_*", "main.*"]);
        let refused_read = |sql: &str, functions: &AgentFunctions| match sqlite(sql, functions) {
            Err(ReadError::Rejected(reason)) => assert!(
                reason.contains("is refused to agents") && reason.contains("raw pages"),
                "{sql}: {reason}"
            ),
            other => panic!("{sql}: {other:?}"),
        };
        for sql in [
            "select * from sqlite_dbpage",
            "select data from sqlite_dbpage where pgno = 1",
            "select * from sqlite_dbpage('main')",
            "select * from sqlite_dbpage(1)",
            "select * from main.sqlite_dbpage",
            "select * from temp.sqlite_dbpage",
            "select * from \"sqlite_dbpage\"",
            "select * from [sqlite_dbpage]",
            "select * from `sqlite_dbpage`",
            "select * from \"main\".\"SQLITE_DBPAGE\"",
            "select * from SQLite_DbPage",
            "select * from sqlite_dbpage as p",
            "select count(*) from t join sqlite_dbpage p on p.pgno = t.a",
            "select * from t where a in (select pgno from sqlite_dbpage)",
            "select (select data from sqlite_dbpage limit 1)",
            "select exists (select 1 from sqlite_dbpage)",
            "with pages as (select * from sqlite_dbpage) select * from pages",
            "with recursive r(n) as (select 1 union all select n + 1 from r, sqlite_dbpage where n < 3) select * from r",
            "select * from (select * from sqlite_dbpage) x",
            "select a from t union all select pgno from sqlite_dbpage",
        ] {
            refused_read(sql, &none);
            refused_read(sql, &lifted);
        }
        let refused_write = |sql: &str| {
            for functions in [&none, &lifted] {
                match crate::check_agent_write(&spelaion_dialect::SqliteDialect, sql, functions) {
                    Err(crate::WriteError::Rejected(reason)) => assert!(
                        reason.contains("is refused to agents") && reason.contains("raw pages"),
                        "{sql}: {reason}"
                    ),
                    other => panic!("{sql}: {other:?}"),
                }
            }
        };
        for sql in [
            "insert into sqlite_dbpage (pgno, data) values (1, x'00')",
            "insert into main.sqlite_dbpage values (1, x'00')",
            "insert into \"SQLITE_DBPAGE\" (pgno, data) select 1, x'00'",
            "update sqlite_dbpage set data = x'00' where pgno = 1",
            "delete from sqlite_dbpage where pgno = 2",
            "insert into t (a) select pgno from sqlite_dbpage",
            "update t set a = (select pgno from sqlite_dbpage limit 1) where a = 1",
            "delete from t where a in (select pgno from sqlite_dbpage)",
        ] {
            refused_write(sql);
        }
        // Only that name: a table whose name merely starts so is a table.
        assert!(sqlite("select * from sqlite_dbpages", &none).is_ok());
        assert!(sqlite("select sqlite_dbpage from t", &none).is_ok());
        let sql = "insert into t (a) values (my_func(1))";
        assert!(matches!(
            crate::check_agent_write(&spelaion_dialect::SqliteDialect, sql, &none),
            Err(crate::WriteError::FunctionNotListed(_))
        ));
        // The names refused for everyone keep their refusal, whatever the entries say.
        let all = entries(&[
            "load_extension",
            "readfile",
            "writefile",
            "edit",
            "fts3_tokenizer",
        ]);
        for sql in [
            "select load_extension('/tmp/x.so')",
            "select readfile('/etc/passwd')",
            "select writefile('/tmp/x', 'y')",
            "select edit('x', 'vi')",
            "select fts3_tokenizer('simple')",
            "select \"READFILE\"('/etc/passwd')",
        ] {
            for functions in [&none, &all] {
                match sqlite(sql, functions) {
                    Err(ReadError::Rejected(reason)) => {
                        assert!(reason.contains("reaches outside"), "{sql}: {reason}")
                    }
                    other => panic!("{sql}: {other:?}"),
                }
            }
        }
        // A connection's entry allows an extension's functions, in any letter case.
        let vectors = entries(&["vector*", "libsql_vector_idx"]);
        assert!(
            sqlite(
                "select vector_distance_cos(a, vector32('[1]')) from t",
                &vectors
            )
            .is_ok()
        );
        assert!(
            sqlite(
                "select VECTOR_EXTRACT(a), \"Vector32\"('[1]') from t",
                &vectors
            )
            .is_ok()
        );
        sqlite_not_listed("select my_func(1)", &vectors, "my_func");
        // The person's own reads keep today's check.
        assert!(classify_read_only("sqlite", "select my_func(1), sha3(a) from t").is_ok());
        assert!(classify_read_only("sqlite", "select readfile('x')").is_err());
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
            assert!(
                matches!(
                    words.as_slice(),
                    [_] | [_, "table"] | [_, "local" | "shell"] | [_, "table", "local" | "shell"]
                ),
                "{line}"
            );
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

    // ClickHouse, Trino and Presto (SDB-490).

    #[track_caller]
    fn engine_passes(engine: &str, sql: &str, functions: &AgentFunctions) {
        if let Err(e) = classify_agent_read(engine, sql, functions) {
            panic!("{engine}: {sql}: refused: {e}");
        }
    }

    #[track_caller]
    fn engine_not_listed(engine: &str, sql: &str, functions: &AgentFunctions, name: &str) {
        match classify_agent_read(engine, sql, functions) {
            Err(ReadError::FunctionNotListed(reason)) => {
                assert!(reason.starts_with(&format!("{name}()")), "{sql}: {reason}")
            }
            other => panic!("{engine}: {sql}: {other:?}"),
        }
    }

    /// Refused for everyone, with its own message: no entry allows it.
    #[track_caller]
    fn engine_refused(engine: &str, sql: &str, functions: &AgentFunctions) {
        match classify_agent_read(engine, sql, functions) {
            Err(ReadError::Rejected(_)) => {}
            other => panic!("{engine}: {sql}: {other:?}"),
        }
    }

    #[test]
    fn clickhouse_has_its_lists_and_ordinary_queries_pass() {
        let none = AgentFunctions::default();
        assert!(generated_agent_functions("clickhouse").len() > 1500);
        assert!(generated_clickhouse_table_functions().contains(&"numbers"));
        assert!(CLICKHOUSE_NAMES.combinators.contains(&"If"));
        assert!(
            generated_clickhouse_agent_functions()
                .contains(&("count", vec!["aggregate", "case-insensitive"]))
        );
        for sql in [
            "select lower(name), upper(name), length(name), count() from t group by 1, 2, 3",
            // Case-insensitive names in any letter case, case-sensitive ones as written.
            "select LOWER(name), Upper(name), COUNT(*), Sum(n), toString(n), toStartOfDay(now()) from t group by 1, 2, 5, 6",
            "select formatDateTime(now(), '%F'), dateDiff('day', d, today()), toDate('2024-01-01'), now() - interval 1 day from t",
            "select if(n > 1, 'a', 'b'), multiIf(n = 1, 'x', 'y'), coalesce(a, b), ifNull(a, 1), nullIf(a, 0) from t",
            "select JSONExtractString(doc, 'a'), JSONExtractInt(doc, 'b'), simpleJSONExtractString(doc, 'c') from t",
            // Aggregates with combinators and parameters.
            "select countIf(n > 1), sumIf(n, n > 1), avgArray(arr), sumArrayIf(arr, n > 0), COUNTIf(n > 2), uniqExactIf(n, n > 0) from t",
            "select uniqState(n), uniqMerge(s), sumForEach(arr), maxOrNull(n), argMax(a, n), groupArrayDistinct(n), sumResample(0, 10, 2)(n, n) from t",
            "select quantile(0.5)(n), quantiles(0.5, 0.9)(n), quantileIf(0.5)(n, n > 1), topK(3)(n), groupArray(10)(n) from t",
            // Lambdas, arrays, tuples, maps, windows.
            "select arrayMap(x -> lower(x), arr), arrayFilter(x -> x > 1, nums), arraySum(nums), tupleElement(tuple(1, 2), 1), map('a', 1)['a'] from t",
            "select row_number() over (order by n), rank() over w, lagInFrame(n) over w from t window w as (order by n)",
            // Table functions that read nothing outside the server.
            "select number from numbers(10)",
            "select * from numbers(3) as a join zeros(3) as b on 1 = 1",
            "select * from generateRandom('a UInt8, b String') limit 3",
            "select * from (select number from numbers_mt(5)) where number in (select number from numbers(2))",
            "select number from system.numbers limit 10",
            "select * from t where n in (1, 2) and toString(n) like '1%'",
            "select `lower`('A'), \"upper\"('b')",
            "explain select lower(a) from t",
        ] {
            engine_passes("clickhouse", sql, &none);
        }
    }

    #[test]
    fn clickhouse_refuses_what_is_not_a_built_in_that_only_computes() {
        let none = AgentFunctions::default();
        for (sql, name) in [
            // A user's SQL or executable function.
            ("select my_udf(1)", "my_udf"),
            ("select `my_udf`(1)", "`my_udf`"),
            ("select default.lower('a')", "default.lower"),
            // Left off by review: waits, dictionaries, the server's files and binary, Keeper.
            ("select sleep(1)", "sleep"),
            ("select sleepEachRow(1) from t", "sleepEachRow"),
            ("select dictGet('d', 'a', toUInt64(1))", "dictGet"),
            (
                "select dictGetString('d', 'a', toUInt64(1))",
                "dictGetString",
            ),
            ("select dictHas('d', toUInt64(1))", "dictHas"),
            ("select regionToName(1)", "regionToName"),
            (
                "select hasColumnInTable('h', 'db', 't', 'c')",
                "hasColumnInTable",
            ),
            ("select generateSerialID('s')", "generateSerialID"),
            ("select logTrace('x')", "logTrace"),
            ("select catboostEvaluate('/m.bin', 1)", "catboostEvaluate"),
            ("select filesystemAvailable()", "filesystemAvailable"),
            ("select getOSKernelVersion()", "getOSKernelVersion"),
            ("select showCertificate()", "showCertificate"),
            (
                "select getClientHTTPHeader('authorization')",
                "getClientHTTPHeader",
            ),
            ("select addressToSymbol(1)", "addressToSymbol"),
            ("select __getScalar('x')", "__getScalar"),
            // A case-sensitive name in another letter case is not the built-in.
            ("select tostring(1)", "tostring"),
            ("select TOSTRING(1)", "TOSTRING"),
            ("select SLEEP(1)", "SLEEP"),
            // Combinators only follow an aggregate, as written.
            ("select countIF(n > 1) from t", "countIF"),
            ("select sleepIf(1, 1)", "sleepIf"),
            ("select lowerIf(a, 1) from t", "lowerIf"),
            ("select dictGetIf('d', 'a', 1, 1)", "dictGetIf"),
            ("select State(1)", "State"),
            ("select IfIf(1)", "IfIf"),
            ("select my_udfState(n) from t", "my_udfState"),
            // Nested: in a lambda, a subquery, IN, a parametric aggregate's argument.
            ("select arrayMap(x -> sleep(x), [1])", "sleep"),
            (
                "select * from t where n in (select dictGet('d', 'a', toUInt64(1)))",
                "dictGet",
            ),
            ("select 1 in dictionary('d')", "dictionary"),
            ("select quantile(0.5)(my_udf(n)) from t", "my_udf"),
            ("select countIf(my_udf(n) > 1) from t", "my_udf"),
            // Table functions off their list, in any place, and the scalar list does not count.
            ("select * from dictionary('d')", "dictionary"),
            ("select * from Numbers(3)", "Numbers"),
            ("select * from NUMBERS(3)", "NUMBERS"),
            ("select * from default.numbers(3)", "default.numbers"),
            ("select * from lower('a')", "lower"),
            (
                "select * from (select * from dictionary('d')) as x",
                "dictionary",
            ),
            (
                "select * from numbers(3) as a join dictionary('d') as b on 1 = 1",
                "dictionary",
            ),
            (
                "select * from t where n in (select * from dictionary('d'))",
                "dictionary",
            ),
            ("select * from my_table_function(1)", "my_table_function"),
        ] {
            engine_not_listed("clickhouse", sql, &none, name);
        }
    }

    #[test]
    fn clickhouse_reads_names_as_the_server_does_and_entries_add_to_them() {
        let none = AgentFunctions::default();
        // The refused names stay and win, whatever the entries say.
        let wide = entries(&[
            "url",
            "file",
            "s3*",
            "remote",
            "executable",
            "sleep",
            "my_udf",
            "dictionary",
        ]);
        for sql in [
            "select * from url('http://x/y.csv', CSV, 'a String')",
            "select * from URL('http://x/y.csv', CSV, 'a String')",
            "select * from file('/etc/passwd', LineAsString)",
            "select file('/etc/passwd')",
            "select * from s3Cluster('c', 'https://b/x')",
            "select * from remote('h:9000', system.one)",
            "select * from executable('x.sh', CSV, 'a String')",
            "select * from (select * from url('http://x', CSV, 'a String'))",
            "select 1 in (select * from url('http://x', CSV, 'a String'))",
        ] {
            engine_refused("clickhouse", sql, &wide);
            engine_refused("clickhouse", sql, &none);
        }
        // An entry adds a user's function, a table function off the list, a waiting one; an
        // unquoted entry is the name in lower case, a quoted one as written, as ClickHouse
        // reads every call.
        engine_passes(
            "clickhouse",
            "select my_udf(1), sleep(1), countIf(my_udf(n) > 1) from t",
            &wide,
        );
        engine_passes("clickhouse", "select * from dictionary('d')", &wide);
        engine_not_listed("clickhouse", "select MY_UDF(1)", &wide, "MY_UDF");
        engine_not_listed("clickhouse", "select my_udfIf(1, 1)", &wide, "my_udfIf");
        let camel = entries(&["\"myUdf\"", "reporting.*"]);
        engine_passes("clickhouse", "select myUdf(1)", &camel);
        engine_not_listed("clickhouse", "select myudf(1)", &camel, "myudf");
        engine_not_listed("clickhouse", "select reporting.f(1)", &none, "reporting.f");
        // The person's own reads keep today's check.
        assert!(classify_read_only("clickhouse", "select my_udf(1), sleep(1)").is_ok());
        assert!(classify_read_only("clickhouse", "select * from dictionary('d')").is_ok());
    }

    #[test]
    fn no_clickhouse_listed_name_is_refused_today() {
        let dialect = sqlparser::dialect::ClickHouseDialect {};
        let names = generated_agent_functions("clickhouse");
        for name in names
            .iter()
            .copied()
            .chain(generated_clickhouse_table_functions())
        {
            for sql in [
                format!("select `{name}`(1)"),
                format!("select * from `{name}`(1)"),
            ] {
                let statement = sqlparser::parser::Parser::parse_sql(&dialect, &sql)
                    .unwrap_or_else(|e| panic!("{sql}: {e}"));
                assert_eq!(
                    crate::classify::reaches_outside("clickhouse", &statement),
                    None,
                    "{name}"
                );
            }
        }
        // Each line is a name and its marks, and a combinator is no function.
        for (name, marks) in clickhouse_lines() {
            assert!(!name.is_empty());
            for mark in &marks {
                assert!(
                    ["aggregate", "case-insensitive", "combinator"].contains(mark),
                    "{name}: {mark}"
                );
            }
            if marks.contains(&"combinator") {
                assert_eq!(marks.len(), 1, "{name}");
                assert!(!names.contains(&name), "{name}");
            }
        }
    }

    #[test]
    fn trino_has_its_lists_and_ordinary_queries_pass() {
        let none = AgentFunctions::default();
        assert!(generated_agent_functions("trino").len() > 350);
        assert!(generated_agent_functions("presto").len() > 400);
        for sql in [
            "select lower(name), upper(name), length(name), count(*) from t group by 1, 2, 3",
            "select LOWER(name), \"LOWER\"(name), Upper(name), COUNT(*) from t group by 1, 2, 3",
            "select date_trunc('day', created_at), sum(total), avg(total), approx_distinct(id) from orders group by 1",
            "select now(), current_timestamp, current_date, localtimestamp, current_user, current_catalog, current_schema",
            "select coalesce(a, b), nullif(a, 0), if(a > 0, 'y', 'n'), try(a / 0), greatest(a, b), least(a, b) from t",
            "select format('%s', a), format_datetime(now(), 'yyyy'), date_format(now(), '%Y'), cast(a as varchar), try_cast(a as integer) from t",
            "select row_number() over (order by a), rank() over (order by a), lag(a) over (order by a) from t",
            "select count(*) filter (where a > 1), array_agg(a order by a), listagg(a, ',') within group (order by a) from t",
            "select transform(arr, x -> x + 1), filter(arr, x -> x > 1), reduce(arr, 0, (s, x) -> s + x, s -> s) from t",
            "select json_extract_scalar(doc, '$.a'), json_query(doc, 'lax $.a'), json_value(doc, 'lax $.a') from t",
            "select ST_Point(1, 2), st_astext(ST_Point(1, 2)), regexp_like(a, 'x'), split_part(a, ',', 1) from t",
            "select a from t group by grouping sets ((a), ())",
            "select * from unnest(sequence(1, 3)) as s(x)",
            "select * from table(sequence(start => 1, stop => 3))",
            // Presto's own names, for its agents.
            "select array_sum(arr), secure_random(), ends_with(a, 'x') from t",
            "select catalog_name from system.metadata.catalogs",
            "explain select lower(a) from t",
        ] {
            engine_passes("trino", sql, &none);
        }
    }

    #[test]
    fn trino_refuses_what_is_not_a_built_in() {
        let none = AgentFunctions::default();
        for (sql, name) in [
            // A user's function, with its catalog and schema or not.
            ("select my_fn(1)", "my_fn"),
            ("select default.my_fn(1)", "default.my_fn"),
            ("select memory.default.my_fn(1)", "memory.default.my_fn"),
            // A built-in written with its catalog and schema, or a schema that is not its own.
            ("select system.builtin.lower('a')", "system.builtin.lower"),
            ("select builtin.lower('a')", "builtin.lower"),
            ("select presto.default.lower('a')", "presto.default.lower"),
            // A catalog's table function.
            (
                "select * from table(memory.system.my_table_function(a => 1))",
                "memory.system.my_table_function",
            ),
            ("select * from my_table_function(1)", "my_table_function"),
            // Nested.
            ("select transform(arr, x -> my_fn(x)) from t", "my_fn"),
            ("select a from t where a in (select my_fn(1))", "my_fn"),
            ("select \"MY_FN\"(1)", "\"MY_FN\""),
        ] {
            engine_not_listed("trino", sql, &none, name);
        }
        // The pass-through queries stay refused, however they are written, entries or not.
        let wide = entries(&["query", "raw_query", "system.*", "default.my_fn", "my_fn"]);
        for sql in [
            "select * from table(pg.system.query(query => 'delete from t'))",
            "select * from TABLE(pg.system.QUERY(query => 'delete from t'))",
            "select * from table(pg.system.\"query\"(query => 'select 1'))",
            "select * from table(system.query(query => 'select 1'))",
            "select * from table(query(query => 'select 1'))",
            "select * from table(es.system.raw_query(schema => 'x', index => 'i', query => '{}'))",
            "select * from (select * from table(pg.system.query(query => 'select 1')))",
            "select a from t where a in (select * from table(pg.system.query(query => 'select 1')))",
            // A function defined inside the query is not read.
            "with function f(x bigint) returns bigint return x * 2 select f(3)",
        ] {
            engine_refused("trino", sql, &wide);
            engine_refused("trino", sql, &none);
        }
        // A connection's entry allows a user's function, in any letter case (both servers
        // read a function's name in lower case).
        engine_passes(
            "trino",
            "select default.my_fn(1), DEFAULT.MY_FN(2), my_fn(3)",
            &wide,
        );
        engine_not_listed("trino", "select other.my_fn(1)", &wide, "other.my_fn");
        // The person's own reads keep today's check.
        assert!(classify_read_only("trino", "select my_fn(1)").is_ok());
    }

    #[test]
    fn no_trino_listed_name_is_refused_today() {
        let dialect = sqlparser::dialect::GenericDialect {};
        let names = generated_agent_functions("trino")
            .into_iter()
            .chain(generated_agent_functions("presto"))
            .chain(TRINO_SYNTAX.iter().copied());
        for name in names {
            assert_eq!(name.to_ascii_lowercase(), name);
            let sql = format!("select \"{name}\"(1)");
            let statement = sqlparser::parser::Parser::parse_sql(&dialect, &sql)
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
            assert_eq!(
                crate::classify::reaches_outside("trino", &statement),
                None,
                "{name}"
            );
        }
    }
}
