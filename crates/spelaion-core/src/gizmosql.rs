//! GizmoSQL's backends, as its server reports them (SDB-473).
//!
//! GizmoSQL serves DuckDB or SQLite behind Arrow Flight SQL, and says which in its server name and
//! version (`gizmosql duckdb v1.5.6`, `gizmosql sqlite 3`, Flight SQL's `SqlInfo`, which the plugin
//! gives as `server_version`). **Its SQLite backend runs every statement twice**: once when it is
//! asked about the statement (`GetFlightInfo`), again when its result is read (`DoGet`). One
//! `INSERT` adds two rows there, an `UPDATE` applies twice, and a `BEGIN` fails as a transaction is
//! already open. SpelaionDB sends each statement once, as a query request (ADR-079, point 7), so it
//! does not connect to that backend at all: not even reads, since a `SELECT` may call a function
//! with effects, and every client shares that backend's one connection.
//!
//! The server is asked right after connecting, on every engine of the Flight SQL plugin: GizmoSQL
//! may be reached as `gizmosql` or as the generic `flightsql`. A server that does not say, or says
//! anything else, is connected to as before.

use spelaion_config::Engine;
use spelaion_driver_api::Connection;

/// What the user reads when GizmoSQL's SQLite backend is refused.
pub(crate) const SQLITE_BACKEND_REFUSED: &str = "GizmoSQL's SQLite backend runs each statement twice (once \
     when it is asked about it, again when its result is read), so SpelaionDB does not connect to \
     it: use GizmoSQL's DuckDB backend";

/// Why SpelaionDB does not use `connection`, just opened for `engine`, if it does not: the server
/// is GizmoSQL's SQLite backend.
pub(crate) async fn refusal(engine: Engine, connection: &dyn Connection) -> Option<String> {
    if !asks_the_server(engine) {
        return None;
    }
    let version = connection.server_version().await.ok()?;
    is_sqlite_backend(&version).then(|| SQLITE_BACKEND_REFUSED.to_string())
}

/// The engines GizmoSQL can be reached as: the Flight SQL plugin's.
fn asks_the_server(engine: Engine) -> bool {
    match engine {
        Engine::Flightsql | Engine::Dremio | Engine::Gizmosql => true,
        Engine::Postgres
        | Engine::Sqlite
        | Engine::Mysql
        | Engine::Mariadb
        | Engine::Duckdb
        | Engine::Sqlserver
        | Engine::Mongodb
        | Engine::Clickhouse
        | Engine::Redis
        | Engine::Trino
        | Engine::Presto
        | Engine::Oracle
        | Engine::Libsql
        | Engine::Cassandra
        | Engine::Tdengine
        | Engine::Orientdb
        | Engine::Couchbase
        | Engine::Surrealdb
        | Engine::Harper
        | Engine::Neo4j
        | Engine::Hive
        | Engine::Spark
        | Engine::Kyuubi
        | Engine::Impala
        | Engine::Databend
        | Engine::Spanner
        | Engine::Firestore
        | Engine::Elasticsearch
        | Engine::Couchdb
        | Engine::Opensearch
        | Engine::Solr
        | Engine::Meilisearch
        | Engine::Firebird
        | Engine::H2
        | Engine::Hsqldb
        | Engine::External => false,
    }
}

/// Whether a server's name and version are GizmoSQL's SQLite backend's.
fn is_sqlite_backend(version: &str) -> bool {
    let mut words = version.split_whitespace();
    matches!(
        (words.next(), words.next()),
        (Some(server), Some(backend))
            if server.eq_ignore_ascii_case("gizmosql") && backend.eq_ignore_ascii_case("sqlite")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_gizmosqls_sqlite_backend_is_recognised() {
        for refused in [
            "gizmosql sqlite 3",
            "GizmoSQL SQLite 3.45",
            "gizmosql  sqlite",
        ] {
            assert!(is_sqlite_backend(refused), "{refused}");
        }
        for kept in [
            "gizmosql duckdb v1.5.6",
            "gizmosql",
            "",
            "sqlite 3",
            "Dremio 25.0",
            "gizmosqlite 3",
            "my gizmosql sqlite",
        ] {
            assert!(!is_sqlite_backend(kept), "{kept:?}");
        }
    }

    #[test]
    fn only_the_flight_sql_plugins_engines_ask_the_server() {
        let asking: Vec<_> = Engine::ALL
            .into_iter()
            .filter(|engine| asks_the_server(*engine))
            .collect();
        assert_eq!(
            asking,
            [Engine::Flightsql, Engine::Dremio, Engine::Gizmosql]
        );
    }
}
