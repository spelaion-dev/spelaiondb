//! The functions the SQL editor suggests on each engine (SDB-753).
//!
//! They are hints for a person who is typing: nothing is allowed, refused or run from them.
//! The names come from the lists agents may call (`agent_functions`, ADR-072), read here and
//! never changed, because those were taken from real servers. Four things differ:
//! - PostgreSQL's list also holds what is behind operators, types and indexes (`int82ne`,
//!   `boolsend`): the editor has a shorter one, made from the server's own descriptions
//!   (`scripts/suggested-functions-postgres.sh`);
//! - DuckDB and Oracle have no list for agents: the editor has one of its own for each, made from
//!   the engine's catalog (`scripts/suggested-functions-duckdb.sh` and `-oracle.sh`). It is not
//!   a list of what an agent may call, and must not become one without ADR-072's review;
//! - what a parser reads as syntax (`CAST`, `EXTRACT`, `COALESCE`) is missing from those lists
//!   and is written like a function: it is added here, engine by engine;
//! - table functions are left out: they go after `FROM`, where the editor offers tables.
//!
//! An engine without a list has nothing to suggest: the editor keeps its keywords.

use serde::Serialize;
use spelaion_config::Engine;

use crate::agent_functions::{
    generated_agent_functions, generated_clickhouse_agent_functions,
    generated_mysql_agent_functions, generated_sqlite_agent_functions,
};

/// PostgreSQL's, out of the agents' list.
const POSTGRES_LIST: &str = include_str!("suggested_functions/postgres.txt");

/// DuckDB's and Oracle's, out of their catalogs (SDB-754).
const DUCKDB_LIST: &str = include_str!("suggested_functions/duckdb.txt");
const ORACLE_LIST: &str = include_str!("suggested_functions/oracle.txt");

/// The names of a list file: one per line, `#` starts a comment line.
fn listed(file: &'static str) -> impl Iterator<Item = &'static str> {
    file.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// Syntax written like a function that most of these engines share. SQLite has no `EXTRACT`, SQL
/// Server has its own below, and ClickHouse lists both.
const CAST_AND_EXTRACT: &[&str] = &["cast", "extract"];

const POSTGRES_SYNTAX: &[&str] = &[
    "coalesce",
    "current_catalog",
    "current_date",
    "current_time",
    "current_timestamp",
    "greatest",
    "grouping",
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
    "nullif",
    "trim",
    "xmlconcat",
    "xmlelement",
    "xmlforest",
    "xmlparse",
    "xmlserialize",
];

/// MariaDB's ordered-set aggregates.
const MARIADB_SYNTAX: &[&str] = &["percentile_cont", "percentile_disc"];

/// SQL Server's syntax, and its functions that are off the agents' list for reasons that are
/// not the user's: keys and certificates, triggers, cursors, other servers, and the ones newer
/// than the list. The editor already suggested all of these.
const SQLSERVER_MORE: &[&str] = &[
    "applock_mode",
    "applock_test",
    "asymkey_id",
    "asymkeyproperty",
    "cast",
    "cert_id",
    "certencoded",
    "certprivatekey",
    "certproperty",
    "coalesce",
    "columns_updated",
    "convert",
    "current_timestamp",
    "current_user",
    "cursor_status",
    "decryptbyasymkey",
    "decryptbycert",
    "decryptbykey",
    "decryptbykeyautoasymkey",
    "decryptbykeyautocert",
    "decryptbypassphrase",
    "edit_distance",
    "edit_distance_similarity",
    "encryptbyasymkey",
    "encryptbycert",
    "encryptbykey",
    "encryptbypassphrase",
    "eventdata",
    "filepropertyex",
    "get_filestream_transaction_context",
    "identity",
    "is_objectsigned",
    "jaro_winkler_distance",
    "jaro_winkler_similarity",
    "json_contains",
    "key_guid",
    "key_id",
    "key_name",
    "loginproperty",
    "nullif",
    "opendatasource",
    "openjson",
    "openquery",
    "openrowset",
    "openxml",
    "parse",
    "product",
    "publishingservername",
    "pwdcompare",
    "pwdencrypt",
    "regexp_count",
    "regexp_instr",
    "regexp_like",
    "regexp_matches",
    "regexp_replace",
    "regexp_split_to_table",
    "regexp_substr",
    "session_user",
    "signbyasymkey",
    "signbycert",
    "symkeyproperty",
    "system_user",
    "textptr",
    "textvalid",
    "trigger_nestlevel",
    "trim",
    "try_cast",
    "try_convert",
    "try_parse",
    "vector_distance",
    "vector_search",
    "vectorproperty",
    "verifysignedbyasymkey",
    "verifysignedbycert",
];

/// DuckDB's syntax: its catalog lists the rest (`nullif` and `current_date` too).
const DUCKDB_SYNTAX: &[&str] = &[
    "cast",
    "coalesce",
    "columns",
    "current_time",
    "current_timestamp",
    "extract",
    "grouping",
    "grouping_id",
    "ifnull",
    "localtime",
    "localtimestamp",
    "try",
    "try_cast",
    "unnest",
];

/// What `v$sqlfn_metadata` lacks: Oracle's syntax and the functions its parser reads by itself.
/// `cast`, `extract` and `coalesce` are in it.
const ORACLE_MORE: &[&str] = &[
    "collect",
    "current_date",
    "current_timestamp",
    "dbtimezone",
    "every",
    "from_vector",
    "iteration_number",
    "localtimestamp",
    "ora_invoking_user",
    "ora_invoking_userid",
    "scn_to_timestamp",
    "sys_xmlagg",
    "sysdate",
    "systimestamp",
    "timestamp_to_scn",
    "timestampdiff",
    "to_vector",
    "treat",
    "uid",
    "user",
    "value",
    "vector_dims",
    "xmlagg",
    "xmlcolattval",
    "xmlelement",
    "xmlexists",
    "xmlforest",
    "xmlparse",
    "xmlpi",
    "xmlroot",
    "xmlsequence",
    "xmlserialize",
];

/// Trino's and Presto's.
const TRINO_SYNTAX: &[&str] = &[
    "coalesce",
    "current_date",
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
    "try_cast",
];

/// A function the editor suggests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "bindings", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct SuggestedFunction {
    /// Its name as the engine's list writes it.
    pub name: String,
    /// The engine finds it in any letter case, so the editor may write it as the user writes
    /// keywords. ClickHouse finds most of its functions only as written (`toDate`).
    pub any_case: bool,
}

/// The functions the editor suggests on `engine`, sorted and without repeats; none where the
/// core has no list for it.
pub fn suggested_functions(engine: Engine) -> Vec<SuggestedFunction> {
    let mut functions: Vec<SuggestedFunction> = match engine {
        Engine::Postgres => in_any_case(
            listed(POSTGRES_LIST)
                .chain(POSTGRES_SYNTAX.iter().copied())
                .chain(CAST_AND_EXTRACT.iter().copied()),
        ),
        Engine::Mysql => in_any_case(
            generated_mysql_agent_functions("mysql")
                .into_iter()
                .chain(CAST_AND_EXTRACT.iter().copied()),
        ),
        Engine::Mariadb => in_any_case(
            generated_mysql_agent_functions("mariadb")
                .into_iter()
                .chain(MARIADB_SYNTAX.iter().copied())
                .chain(CAST_AND_EXTRACT.iter().copied()),
        ),
        Engine::Sqlserver => in_any_case(
            generated_agent_functions("sqlserver")
                .into_iter()
                .chain(SQLSERVER_MORE.iter().copied()),
        ),
        // The bundled SQLite's. A file on a server is read by that server's `sqlite3`, which
        // also has the math functions: those are not suggested.
        Engine::Sqlite => in_any_case(
            generated_sqlite_agent_functions("local")
                .into_iter()
                .filter(|(_, table)| !table)
                .map(|(name, _)| name)
                .chain(["cast"]),
        ),
        Engine::Clickhouse => generated_clickhouse_agent_functions()
            .into_iter()
            .filter(|(name, marks)| !marks.contains(&"combinator") && !clickhouse_plumbing(name))
            .map(|(name, marks)| SuggestedFunction {
                name: name.to_owned(),
                any_case: marks.contains(&"case-insensitive"),
            })
            .collect(),
        Engine::Trino => trino("trino"),
        Engine::Presto => trino("presto"),
        Engine::Duckdb => in_any_case(listed(DUCKDB_LIST).chain(DUCKDB_SYNTAX.iter().copied())),
        Engine::Oracle => in_any_case(listed(ORACLE_LIST).chain(ORACLE_MORE.iter().copied())),
        Engine::Mongodb
        | Engine::Redis
        | Engine::Libsql
        | Engine::Cassandra
        | Engine::Tdengine
        | Engine::Flightsql
        | Engine::Dremio
        | Engine::Gizmosql
        | Engine::Neo4j
        | Engine::Hive
        | Engine::Spark
        | Engine::Kyuubi
        | Engine::Impala
        | Engine::Databend
        | Engine::Spanner
        | Engine::Elasticsearch
        | Engine::Opensearch
        | Engine::Solr
        | Engine::Meilisearch
        | Engine::H2
        | Engine::Hsqldb
        | Engine::External
        | Engine::Firebird
        | Engine::Firestore
        | Engine::Orientdb
        | Engine::Couchdb
        | Engine::Surrealdb
        | Engine::Couchbase
        | Engine::Harper => Vec::new(),
    };
    // A name in both a list and its syntax stays once.
    functions.sort_by(|a, b| a.name.cmp(&b.name));
    functions.dedup_by(|a, b| a.name == b.name);
    functions
}

fn in_any_case(names: impl Iterator<Item = &'static str>) -> Vec<SuggestedFunction> {
    names
        .map(|name| SuggestedFunction {
            name: name.to_owned(),
            any_case: true,
        })
        .collect()
}

fn trino(server: &str) -> Vec<SuggestedFunction> {
    in_any_case(
        generated_agent_functions(server)
            .into_iter()
            .chain(TRINO_SYNTAX.iter().copied())
            .chain(CAST_AND_EXTRACT.iter().copied()),
    )
}

/// ClickHouse's functions behind its operators (`in`, `notIn`…), which nobody calls by name.
fn clickhouse_plumbing(name: &str) -> bool {
    name.starts_with('_')
        || name.contains("IgnoreSet")
        || matches!(name, "in" | "notIn" | "globalIn" | "globalNotIn")
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// The engines with a list.
    const LISTED: &[Engine] = &[
        Engine::Postgres,
        Engine::Mysql,
        Engine::Mariadb,
        Engine::Sqlserver,
        Engine::Sqlite,
        Engine::Clickhouse,
        Engine::Trino,
        Engine::Presto,
        Engine::Duckdb,
        Engine::Oracle,
    ];

    fn names(engine: Engine) -> HashSet<String> {
        suggested_functions(engine)
            .into_iter()
            .map(|function| function.name.to_ascii_lowercase())
            .collect()
    }

    #[test]
    fn every_listed_engine_suggests_the_functions_people_write() {
        for (engine, wanted) in [
            (
                Engine::Mysql,
                "now concat date_format ifnull group_concat round count sum cast extract any_value",
            ),
            (
                Engine::Mariadb,
                "now concat date_format ifnull group_concat round count sum cast extract add_months",
            ),
            (
                Engine::Postgres,
                "now concat date_trunc string_agg coalesce nullif greatest round count sum cast \
                 extract trim current_date array_cat starts_with jsonb_build_object",
            ),
            (
                Engine::Sqlserver,
                "getdate concat dateadd isnull string_agg coalesce round count sum cast convert \
                 trim openjson error_message",
            ),
            (
                Engine::Sqlite,
                "date strftime concat ifnull group_concat json_extract round count sum cast",
            ),
            (
                Engine::Clickhouse,
                "now concat todate grouparray round count sum cast",
            ),
            (
                Engine::Trino,
                "now concat date_trunc array_agg coalesce round count sum cast try_cast extract",
            ),
            (
                Engine::Presto,
                "now concat date_trunc array_agg coalesce round count sum cast try_cast extract",
            ),
            (
                Engine::Duckdb,
                "now concat date_trunc string_agg list_aggregate struct_pack coalesce round count \
                 sum cast try_cast extract strftime row_number json_extract today unnest",
            ),
            (
                Engine::Oracle,
                "sysdate concat to_char to_date nvl decode listagg coalesce round count sum cast \
                 extract add_months regexp_like substrb sys_context xmlelement",
            ),
        ] {
            let suggested = names(engine);
            for name in wanted.split_whitespace() {
                assert!(suggested.contains(name), "{engine:?} suggests {name}");
            }
        }
    }

    #[test]
    fn a_server_is_not_offered_the_other_ones_functions() {
        assert!(!names(Engine::Mysql).contains("add_months"));
        assert!(!names(Engine::Mariadb).contains("any_value"));
        assert!(!names(Engine::Trino).contains("map_top_n_keys"));
        assert!(names(Engine::Presto).contains("map_top_n_keys"));
        // The bundled SQLite has no math functions: only the shell on a server does.
        assert!(!names(Engine::Sqlite).contains("cosh"));
    }

    #[test]
    fn no_plumbing_and_no_table_function_is_suggested() {
        for name in ["int82ne", "boolsend", "btfloat8cmp", "float8_accum"] {
            assert!(!names(Engine::Postgres).contains(name), "{name}");
        }
        for name in ["json_each", "pragma_table_info"] {
            assert!(!names(Engine::Sqlite).contains(name), "{name}");
        }
        for name in ["_cast", "notin", "nullinignoreset"] {
            assert!(!names(Engine::Clickhouse).contains(name), "{name}");
        }
        for name in [
            "read_csv",
            "__internal_barrier",
            "pg_sleep",
            "icu_collate_de",
        ] {
            assert!(!names(Engine::Duckdb).contains(name), "{name}");
        }
        for name in ["opttad", "sys_op_descend", "hier_depth", "xmltable"] {
            assert!(!names(Engine::Oracle).contains(name), "{name}");
        }
    }

    #[test]
    fn clickhouse_says_which_names_must_stay_as_written() {
        let functions = suggested_functions(Engine::Clickhouse);
        let any_case = |name: &str| {
            functions
                .iter()
                .find(|function| function.name == name)
                .map(|function| function.any_case)
        };
        assert_eq!(any_case("toDate"), Some(false));
        assert_eq!(any_case("concat"), Some(true));
        for engine in LISTED {
            if *engine != Engine::Clickhouse {
                assert!(suggested_functions(*engine).iter().all(|f| f.any_case));
            }
        }
    }

    #[test]
    fn the_lists_are_sorted_plain_names_without_repeats() {
        for engine in LISTED {
            let functions = suggested_functions(*engine);
            assert!(functions.len() > 100, "{engine:?}: {}", functions.len());
            assert!(
                functions.windows(2).all(|pair| pair[0].name < pair[1].name),
                "{engine:?}"
            );
            for function in functions {
                assert!(
                    !function.name.is_empty()
                        && function
                            .name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '_'),
                    "{engine:?}: {}",
                    function.name
                );
            }
        }
    }

    /// PostgreSQL's shorter list is made from the agents' one: a name on it that is not on the
    /// other means one was regenerated without the other.
    #[test]
    fn postgres_shorter_list_is_part_of_the_agents_one() {
        let agents: HashSet<_> = generated_agent_functions("postgres").into_iter().collect();
        for name in listed(POSTGRES_LIST) {
            assert!(agents.contains(name), "{name}");
        }
    }

    #[test]
    fn an_engine_without_a_list_suggests_nothing() {
        for engine in &Engine::ALL {
            assert_eq!(
                suggested_functions(*engine).is_empty(),
                !LISTED.contains(engine),
                "{engine:?}"
            );
        }
    }
}
