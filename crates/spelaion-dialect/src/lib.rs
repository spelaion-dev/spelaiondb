//! Each engine's SQL dialect: how a script is split into statements, how a name is quoted and
//! which parts of a script are code ([`Dialect`], ADR-005).
//!
//! ADR-041: a driver is the wire, not the rules. What decides whether something may run is the
//! core's, compiled into it, and is never asked of the program that talks to the server; the
//! dialects are the part of those rules that reads each engine's SQL text. They live here, in a
//! crate with no network or native dependency, and the core takes an engine's dialect from
//! [`for_engine`], never from its driver. A driver uses its engine's module only for what it
//! writes itself (quoting the names of its catalog queries, the words it must recognise in a
//! statement it is about to send).

use std::sync::Arc;

use spelaion_driver_api::{Dialect, RequestError, StatementSpan};

pub mod clickhouse;
pub mod couchbase;
pub mod cql;
pub mod databend;
pub mod dremio;
pub mod duckdb;
pub mod external;
pub mod firebird;
pub mod firestore;
pub mod harper;
pub mod hive;
pub mod http;
pub mod mongodb;
pub mod mysql;
pub mod neo4j;
pub mod oracle;
pub mod orientdb;
pub mod postgres;
pub mod redis;
mod scanner;
pub mod spanner;
pub mod sqlite;
pub mod sqlserver;
pub mod standard;
pub mod surrealdb;
pub mod tdengine;
pub mod trino;

pub use clickhouse::ClickhouseDialect;
pub use couchbase::CouchbaseDialect;
pub use cql::CqlDialect;
pub use databend::DatabendDialect;
pub use dremio::DremioDialect;
pub use duckdb::DuckdbDialect;
pub use external::{EXTERNAL, ExternalDialect};
pub use firebird::FirebirdDialect;
pub use firestore::FirestoreDialect;
pub use harper::HarperDialect;
pub use hive::HiveDialect;
pub use http::HttpDialect;
pub use mongodb::MongodbDialect;
pub use mysql::MysqlDialect;
pub use neo4j::Neo4jDialect;
pub use oracle::OracleDialect;
pub use orientdb::OrientdbDialect;
pub use postgres::PostgresDialect;
pub use redis::RedisDialect;
pub use spanner::SpannerDialect;
pub use sqlite::SqliteDialect;
pub use sqlserver::SqlServerDialect;
use standard::LineCommentEnd;
pub use standard::StandardDialect;
pub use surrealdb::SurrealdbDialect;
pub use tdengine::TdengineDialect;
pub use trino::TrinoDialect;

/// The client commands of SpelaionDB's scripts (ADR-078): what a line starting with `@` may
/// name. `@export` is not one of them: it is refused for good, with what to do instead.
pub const CLIENT_COMMANDS: &[&str] = &["set", "unset", "echo", "include"];

/// The word of the client command line (ADR-078) that `statement` starts with, lower case:
/// `@` and an ASCII letter, then letters, digits and `_`. `None` for any other statement. A
/// SQL dialect's scanner gives such a line as a statement of its own.
pub fn client_command(statement: &str) -> Option<String> {
    let rest = statement.trim_start().strip_prefix('@')?;
    if !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    Some(
        rest.chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect::<String>()
            .to_ascii_lowercase(),
    )
}

/// Why a client command line (ADR-078) is not sent, when `statement` is one: nothing resolves
/// a command where a statement is sent, an `@export` is never built, and an unknown `@word` is
/// not a command. A line starting with `@` and a letter is never sent to a server as SQL.
pub fn refuse_client_command(statement: &str) -> Option<RequestError> {
    let word = client_command(statement)?;
    let message = match word.as_str() {
        "export" => "@export is not supported: run the query, then use Export".to_string(),
        known if CLIENT_COMMANDS.contains(&known) => format!(
            "@{known} is a command of SpelaionDB's scripts, and nothing runs it here: it is never sent to the server"
        ),
        unknown => format!(
            "@{unknown} is not a command of SpelaionDB's scripts, and a line starting with @ is never sent to the server as SQL"
        ),
    };
    Some(RequestError {
        position: 0,
        message,
    })
}

/// Whether a backslash escapes the next character in a `'…'` string of the dialect named
/// `name` (its [`Dialect::name`]), as that dialect's splitter reads it: ClickHouse, Databend,
/// Spanner, HiveQL's engines, TDengine, OrientDB, SurrealDB, Couchbase and Harper. A literal
/// written for them escapes `\` and `'` with a backslash, or a value ending in `\` would end
/// its literal early (SDB-435). MySQL's
/// depends on the session's `sql_mode`, so it is not here: its literals with a backslash are
/// written in hex instead.
pub fn backslash_escapes(name: &str) -> bool {
    matches!(
        name,
        "clickhouse"
            | "databend"
            | "spanner"
            | "hive"
            | "spark"
            | "kyuubi"
            | "impala"
            | "tdengine"
            | "orientdb"
            | "surrealdb"
            | "couchbase"
            | "harper"
    )
}

/// Whether the character at byte `i` of `script` is white space. The one rule every splitter
/// uses, and the one `str::trim` uses (Unicode's White_Space: a no-break space, a vertical tab,
/// U+2028 and U+3000 too), so a statement is never counted as code by one and then trimmed
/// away by the other (SDB-434). A byte inside a character is white space: the character was
/// decided at its first byte.
pub(crate) fn is_white_space_at(script: &str, i: usize) -> bool {
    if !script.is_char_boundary(i) {
        return true;
    }
    script[i..].chars().next().is_some_and(char::is_whitespace)
}

/// Whether the character just before byte `i` is white space, by the same rule: a word may
/// start after it, even where a byte outside ASCII would otherwise continue a name.
pub(crate) fn white_space_before(script: &str, i: usize) -> bool {
    script.is_char_boundary(i)
        && script[..i]
            .chars()
            .next_back()
            .is_some_and(char::is_whitespace)
}

/// Where a line comment that starts at byte `i` ends on a server whose lexer ends it at a
/// carriage return as well as at a line feed: the first `\r` or `\n` from `i`, or the end of the
/// script (SDB-551). PostgreSQL and most others read it so: `SELECT 1 AS a -- c\r, 2 AS b`
/// returns two columns there, one on MySQL. Each dialect says whether its comment includes the
/// break.
pub(crate) fn line_break_from(b: &[u8], i: usize) -> usize {
    b[i..]
        .iter()
        .position(|&c| c == b'\n' || c == b'\r')
        .map_or(b.len(), |p| i + p)
}

/// The byte after a line comment that starts at `i` and ends at a carriage return or a line
/// feed, which it includes ([`line_break_from`]).
pub(crate) fn through_line_break(b: &[u8], i: usize) -> usize {
    (line_break_from(b, i) + 1).min(b.len())
}

/// The span of `script[start..end]` without the white space around it, or `None` when there is
/// nothing else: a statement that is only white space, of any kind, is no statement (SDB-434).
pub(crate) fn trimmed(script: &str, start: usize, end: usize) -> Option<StatementSpan> {
    let text = &script[start..end];
    let body = text.trim();
    if body.is_empty() {
        return None;
    }
    let lead = text.len() - text.trim_start().len();
    Some(StatementSpan {
        start: start + lead,
        end: start + lead + body.len(),
    })
}

/// The dialect of an engine, by the name the configuration uses (`engine = "postgres"`).
/// `None` for an engine the core has no dialect for: nothing is split, classified or guarded
/// for it, so nothing that depends on those may be offered on it (ADR-041).
pub fn for_engine(engine: &str) -> Option<Arc<dyn Dialect>> {
    match engine {
        "postgres" => Some(Arc::new(PostgresDialect)),
        // One dialect for both servers; a session's `sql_mode` gives its own
        // (`Dialect::with_sql_mode`).
        "mysql" | "mariadb" => Some(Arc::new(MysqlDialect)),
        "sqlite" => Some(Arc::new(SqliteDialect)),
        "sqlserver" => Some(Arc::new(SqlServerDialect)),
        "duckdb" => Some(Arc::new(DuckdbDialect)),
        // Not SQL: the core reads it and sends requests (ADR-056).
        "mongodb" => Some(Arc::new(MongodbDialect)),
        "clickhouse" => Some(Arc::new(ClickhouseDialect)),
        "redis" => Some(Arc::new(RedisDialect)),
        // One dialect for both: Presto is where Trino came from, and their grammar is one.
        "trino" | "presto" => Some(Arc::new(TrinoDialect)),
        "oracle" => Some(Arc::new(OracleDialect)),
        // Cypher, read by the core (ADR-056).
        "neo4j" => Some(Arc::new(Neo4jDialect)),
        "databend" => Some(Arc::new(DatabendDialect)),
        // GoogleSQL, Spanner's default dialect.
        "spanner" => Some(Arc::new(SpannerDialect)),
        // libSQL's server reads SQL as SQLite does (ADR-058).
        "libsql" => Some(Arc::new(SqliteDialect)),
        // Shaped like SQL, but its own: sent as text, read here (ADR-056).
        "cassandra" => Some(Arc::new(CqlDialect)),
        // Shaped like SQL, but its own: sent as text, read here (ADR-056).
        "tdengine" => Some(Arc::new(TdengineDialect)),
        // OrientDB's SQL, shaped like SQL but its own: sent as text, read here (ADR-056).
        "orientdb" => Some(Arc::new(OrientdbDialect)),
        // SurrealQL, shaped like SQL but its own: sent as text, read here (ADR-056).
        "surrealdb" => Some(Arc::new(SurrealdbDialect)),
        // Couchbase's SQL++, shaped like SQL but its own: sent as text, read here (ADR-056).
        "couchbase" => Some(Arc::new(CouchbaseDialect)),
        // Harper's SQL, parsed by AlaSQL: shaped like SQL but its own, read here (ADR-096).
        "harper" => Some(Arc::new(HarperDialect)),
        // Flight SQL: standard SQL under each engine's own name, which no barrier answers to,
        // until the engine has had its own check (ADR-079, point 2).
        "flightsql" => Some(Arc::new(StandardDialect::named("flightsql"))),
        // Standard SQL with Calcite's line comments, checked against Dremio (SDB-472); no
        // barrier answers to it either.
        "dremio" => Some(Arc::new(DremioDialect)),
        // DuckDB's `--` comment ends at a carriage return too (SDB-551).
        "gizmosql" => Some(Arc::new(StandardDialect::reading(
            "gizmosql",
            LineCommentEnd::LineBreak,
        ))),
        // The JDBC bridge's engines (ADR-059): standard SQL under each engine's own name, which
        // no barrier answers to (ADR-079), with what each one's lexer reads of its own: H2's
        // comments and backquotes (SDB-665), HSQLDB's end of a `--` comment (SDB-551).
        "h2" => Some(Arc::new(StandardDialect::h2())),
        "hsqldb" => Some(Arc::new(StandardDialect::reading(
            "hsqldb",
            LineCommentEnd::FirstCarriageReturn,
        ))),
        // `SET TERM` and PSQL modules (SDB-319).
        "firebird" => Some(Arc::new(FirebirdDialect)),
        // HiveServer2's engines: HiveQL's lexical rules under each engine's own name.
        "hive" => Some(Arc::new(HiveDialect::named("hive"))),
        "spark" => Some(Arc::new(HiveDialect::spark("spark"))),
        "kyuubi" => Some(Arc::new(HiveDialect::spark("kyuubi"))),
        "impala" => Some(Arc::new(HiveDialect::named("impala"))),
        "firestore" => Some(Arc::new(FirestoreDialect)),
        "elasticsearch" => Some(Arc::new(HttpDialect::named("elasticsearch"))),
        "opensearch" => Some(Arc::new(HttpDialect::named("opensearch"))),
        "solr" => Some(Arc::new(HttpDialect::named("solr"))),
        "meilisearch" => Some(Arc::new(HttpDialect::named("meilisearch"))),
        // CouchDB's HTTP API, in the same request language with its own routes (SDB-333).
        "couchdb" => Some(Arc::new(HttpDialect::named("couchdb"))),
        // An engine of someone else's plugin, before its manifest is known (the editor's own
        // reading): standard SQL under the one name no barrier answers to. A session reads its
        // script with the dialect its manifest names (`ExternalDialect`).
        "external" => Some(Arc::new(StandardDialect::named(EXTERNAL))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_engine_of_the_configuration_has_its_dialect() {
        for (engine, dialect) in [
            ("postgres", "postgres"),
            ("mysql", "mysql"),
            ("mariadb", "mysql"),
            ("sqlite", "sqlite"),
            ("sqlserver", "sqlserver"),
            ("duckdb", "duckdb"),
            ("mongodb", "mongodb"),
            ("clickhouse", "clickhouse"),
            ("redis", "redis"),
            ("trino", "trino"),
            ("presto", "trino"),
            ("oracle", "oracle"),
            ("cassandra", "cassandra"),
            ("tdengine", "tdengine"),
            ("orientdb", "orientdb"),
            ("surrealdb", "surrealdb"),
            ("couchbase", "couchbase"),
            ("harper", "harper"),
            ("flightsql", "flightsql"),
            ("dremio", "dremio"),
            ("gizmosql", "gizmosql"),
            ("h2", "h2"),
            ("hsqldb", "hsqldb"),
            ("firebird", "firebird"),
            ("neo4j", "neo4j"),
            ("databend", "databend"),
            ("spanner", "spanner"),
            ("hive", "hive"),
            ("spark", "spark"),
            ("kyuubi", "kyuubi"),
            ("impala", "impala"),
            ("couchdb", "couchdb"),
        ] {
            let found = for_engine(engine).unwrap_or_else(|| panic!("{engine} has no dialect"));
            assert_eq!(found.name(), dialect, "{engine}");
        }
    }

    #[test]
    fn only_a_language_that_is_not_sql_reads_requests() {
        // ADR-056: a SQL engine's statements are sent as text; only MongoDB's and Redis's become requests.
        for engine in [
            "postgres",
            "mysql",
            "mariadb",
            "sqlite",
            "sqlserver",
            "duckdb",
        ] {
            let dialect = for_engine(engine).unwrap();
            assert!(!dialect.reads_requests(), "{engine}");
            assert!(dialect.to_request("select 1", "db").is_none(), "{engine}");
        }
        let mongodb = for_engine("mongodb").unwrap();
        assert!(mongodb.reads_requests());
        assert!(matches!(
            mongodb.to_request("db.c.find()", "db"),
            Some(Ok(_))
        ));
        let redis = for_engine("redis").unwrap();
        assert!(redis.reads_requests());
        assert!(matches!(redis.to_request("GET k", "0"), Some(Ok(_))));
    }

    /// `backslash_escapes` says what each dialect's own splitter reads: `'\''` is one string
    /// where a backslash escapes, and an open one where it does not (SDB-435).
    #[test]
    fn backslash_escapes_as_each_splitter_reads_it() {
        for engine in [
            "postgres",
            "sqlite",
            "sqlserver",
            "duckdb",
            "clickhouse",
            "trino",
            "presto",
            "oracle",
            "databend",
            "spanner",
            "libsql",
            "cassandra",
            "tdengine",
            "orientdb",
            "surrealdb",
            "couchbase",
            "harper",
            "flightsql",
            "dremio",
            "gizmosql",
            "h2",
            "hsqldb",
            "firebird",
            "hive",
            "spark",
            "kyuubi",
            "impala",
        ] {
            let dialect = for_engine(engine).unwrap();
            let splits_after_the_string =
                dialect.split_statements("select '\\'';\nselect 2").len() == 2;
            assert_eq!(
                backslash_escapes(dialect.name()),
                splits_after_the_string,
                "{engine}"
            );
        }
        // MySQL's depends on the session: its literals with a backslash are hex.
        assert!(!backslash_escapes("mysql"));
    }

    /// Where each server ends a line comment (SDB-551): whether `select 1 <comment> c\r, 2`
    /// holds the `, 2` as code, as each server's answer said (two columns or one;
    /// `docs/agent-map/dialects.md` has the statements and versions).
    #[test]
    fn a_line_comment_ends_at_a_carriage_return_where_its_server_ends_it() {
        for (engine, opener, ends_there) in [
            ("postgres", "--", true),
            ("duckdb", "--", true),
            ("gizmosql", "--", true),
            ("sqlserver", "--", true),
            ("trino", "--", true),
            ("presto", "--", true),
            ("h2", "--", true),
            ("hsqldb", "--", true),
            ("dremio", "--", true),
            ("dremio", "//", true),
            ("spanner", "--", true),
            ("spanner", "#", true),
            ("hive", "--", true),
            ("spark", "--", true),
            ("kyuubi", "--", true),
            ("impala", "--", true),
            ("cassandra", "--", true),
            ("cassandra", "//", true),
            ("firebird", "--", true),
            ("couchbase", "--", true),
            ("harper", "--", true),
            ("neo4j", "//", true),
            ("mysql", "--", false),
            ("mysql", "#", false),
            ("mariadb", "--", false),
            ("sqlite", "--", false),
            ("libsql", "--", false),
            ("oracle", "--", false),
            ("clickhouse", "--", false),
            ("clickhouse", "#", false),
            ("databend", "--", false),
            ("tdengine", "--", false),
            ("surrealdb", "--", false),
            ("surrealdb", "#", false),
            ("surrealdb", "//", false),
            // A server not known, InfluxDB 3 among them: the guard asks too (SDB-666).
            ("flightsql", "--", true),
        ] {
            let dialect = for_engine(engine).unwrap();
            let script = format!("select 1 {opener} c\r, 2");
            let code: String = dialect
                .code_ranges(&script)
                .into_iter()
                .map(|r| &script[r])
                .collect();
            assert_eq!(
                code.contains(", 2"),
                ends_there,
                "{engine} {opener}: {code:?}"
            );
        }
    }

    #[test]
    fn an_unknown_engine_has_no_dialect() {
        for engine in [
            "",
            "snowflake",
            "Oracle",
            "Postgres",
            "postgres ",
            "mysql;",
            "sqlite\0",
        ] {
            assert!(for_engine(engine).is_none(), "{engine:?}");
        }
    }
}
