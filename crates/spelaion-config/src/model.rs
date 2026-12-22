//! Format of the configuration files (ADR-009). Changing something here changes the format
//! teams store in git: the JSON Schema (`schema/`) must be regenerated and, if it is not
//! compatible, `schema_version` must be bumped.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Format version understood by this version of SpelaionDB.
pub const SCHEMA_VERSION: u32 = 1;

/// A connection: `.spelaion/connections/<folders>/<id>.toml`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionFile {
    /// Format version of this file.
    pub schema_version: u32,
    /// Display name. If missing, the identifier (the file path) is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What the database is for, in the user's words: shown as the connection's tooltip and
    /// to agents in `list_connections`. It may span lines; at most 2000 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Short labels to find and group connections (`billing`, `eu`, `reporting`…): at most
    /// 20, of up to 32 characters each, without commas, and unique ignoring case.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    pub engine: Engine,
    /// A named protocol-compatible server chosen in the picker. For display only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_kind: Option<String>,
    /// With `engine = "external"` only, and always there: the engine, by the name its plugin's
    /// manifest gives it (`foodb`), served by a plugin the user added themselves that is not
    /// part of SpelaionDB (ADR-041, ADR-055). It names an engine, never a plugin: no file,
    /// address or hash, so nothing here can install one or point to one. A connection whose
    /// engine no added plugin serves says so and does not open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_engine: Option<String>,
    /// Connection type (ADR-029): `dev`, `test`, `prod` (or `production`) or the id of a type
    /// in `connection-types.toml`; its badge and safeguards apply. Any other text is a plain
    /// label with no behaviour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Database; for SQLite and DuckDB, the file path (relative to the repository root).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    /// DuckDB only: `database` is a folder of CSV, TSV and Parquet files, opened as an
    /// in-memory database with one view per file, always read-only (SDB-316). Nothing outside
    /// the folder can be read and nothing is written to it; agents never see it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub file_folder: bool,
    /// The user it logs in as: a server's, or one of an H2 or HSQLDB file's own users (without
    /// one, the file's administrator: `sa` on H2, `SA` on HSQLDB). SQLite and DuckDB files have
    /// no users and take none (SDB-544).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Reference to the secret, never the value: `{ secret = "keychain" }`. As `user`: a
    /// server's, or an H2 or HSQLDB file's; never SQLite's or DuckDB's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<SecretSpec>,
    /// Name of a tunnel (a network profile) in `.spelaion/tunnels/`. With a Kubernetes profile
    /// (ADR-050), `[kubernetes]` may set what the profile leaves out, such as the resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel: Option<String>,
    /// A fixed port on 127.0.0.1 for this connection's end of its SSH tunnel, so other tools
    /// can use it too. A free port when absent (from the personal `[tunnels]` range, if set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_port: Option<u16>,
    /// Reach the database with `kubectl port-forward` to a resource of a cluster (ADR-015):
    /// `port` is then the resource's port and `host` is only the name TLS checks. With a
    /// Kubernetes network profile in `tunnel` (ADR-050), only what the profile leaves out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubernetes: Option<KubernetesConfig>,
    /// SQLite with a tunnel: the file is on the tunnel's last hop, opened by its `sqlite3`
    /// (ADR-018); this names that program when it is not `sqlite3` on the PATH.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sqlite3: Option<String>,
    /// Read-only (ADR-053): only reads, session settings and transaction control run, and the
    /// engine's own read-only mode is set where it has one (the file opened read-only on SQLite
    /// and DuckDB, read-only transactions on PostgreSQL, MySQL and MariaDB).
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_only: bool,
    /// Seconds of idleness after which the app sends the server a keep-alive (ADR-028), so a
    /// firewall or the server's own idle timeout does not end an idle session. None while a
    /// transaction is open. Off when absent or 0; database servers only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keepalive: Option<u32>,
    /// Seconds the database may take to answer when connecting: the TCP connection, TLS and
    /// the login (ADR-032). 15 when absent; database servers only. A tunnel's hops have their
    /// own `connect_timeout` in the tunnel file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_timeout: Option<u32>,
    /// Seconds a statement run from the editor may take before it is cancelled and fails as
    /// timed out (ADR-035); none when absent or 0. A run can set its own. Unlike
    /// `connect_timeout`, it counts once connected, for every engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub statement_timeout: Option<u32>,
    #[serde(default, skip_serializing_if = "TlsConfig::is_default")]
    pub tls: TlsConfig,
    /// PostgreSQL only: a connection pooler such as PgBouncer stands between the app and the
    /// server (SDB-396). `transaction` (its transaction mode): each transaction may run on
    /// another server connection, so no prepared statement and no session state is relied on;
    /// what is session state cannot be kept and is refused (`[session]`, `read_only`) or says
    /// so (the editor's schema). `session`: as a direct connection. Direct when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pooler: Option<PoolerMode>,
    /// MySQL and MariaDB only: allow the `mysql_clear_password` authentication plugin, which
    /// bastions such as Warpgate ask for (SDB-396). The password then travels as it is: the
    /// core refuses to connect unless TLS is verified (`verify-ca` or `verify-full`) or the
    /// connection goes through an SSH tunnel.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cleartext_password: bool,
    /// MySQL, MariaDB and SQL Server: the databases the explorer and the database picker show
    /// (SDB-396), by name; all when absent. PostgreSQL: the other databases of its server the
    /// connection opens (ADR-074), its own `database` always included; only its own when
    /// absent. At most 500 names, of up to 128 characters each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub databases: Option<Vec<String>>,
    /// PostgreSQL only: the connection opens every database its server lists (ADR-074),
    /// instead of naming them in `databases`; never both, and never behind a `pooler`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub all_databases: bool,
    /// How every new session starts (ADR-037): setup statements, the default schema and the
    /// isolation level, applied each time a session opens (reconnecting included).
    #[serde(default, skip_serializing_if = "SessionConfig::is_default")]
    pub session: SessionConfig,
    #[serde(default, skip_serializing_if = "McpConfig::is_default")]
    pub mcp: McpConfig,
    /// Columns whose values the app shows as `••••••` (ADR-051): in the grid, copies,
    /// exports, statistics and agents' answers.
    #[serde(default, skip_serializing_if = "MaskingConfig::is_default")]
    pub masking: MaskingConfig,
}

/// A connection's column masking (ADR-051). Patterns match result column names, ignoring
/// case: `*` is any characters, `?` one character, and a pattern without them is a name.
/// Masking keeps values off the screen, the clipboard, files and agents' answers in normal
/// work; it is not access control (an alias such as `SELECT email AS e` gets past it).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaskingConfig {
    /// Columns to mask (`*password*`, `email`, `card_number`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub always: Vec<String>,
    /// Columns to leave visible although a pattern of `always`, or one of the user's own
    /// patterns, matches them (`email_verified`). Never a connection type's `mask_columns`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub never: Vec<String>,
}

impl MaskingConfig {
    /// Most patterns in one list.
    pub const MAX_PATTERNS: usize = 100;
    /// Longest pattern accepted, in characters.
    pub const MAX_PATTERN: usize = 128;

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// How a PostgreSQL pooler hands out server connections (SDB-396).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PoolerMode {
    /// A server connection for the whole session: as a direct connection.
    Session,
    /// A server connection for each transaction (PgBouncer's transaction mode).
    Transaction,
}

impl PoolerMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PoolerMode::Session => "session",
            PoolerMode::Transaction => "transaction",
        }
    }
}

/// The most databases a connection's `databases` list names.
pub const MAX_SHOWN_DATABASES: usize = 500;
/// The longest database name it accepts, in characters.
pub const MAX_DATABASE_NAME: usize = 128;

/// What starts a SQL Server LocalDB instance's name in place of a host.
const LOCALDB_PREFIX: &str = "(localdb)\\";

/// The LocalDB instance a SQL Server connection names in place of a host, as SQL Server's own
/// tools write it (`(localdb)\MSSQLLocalDB`; SDB-312, ADR-068): reached on this machine through
/// the instance's pipe, which the plugin starts. `None` for any other connection.
pub fn localdb_instance(engine: Engine, host: Option<&str>) -> Option<&str> {
    if engine != Engine::Sqlserver {
        return None;
    }
    let host = host?.trim();
    let prefix = host.get(..LOCALDB_PREFIX.len())?;
    prefix
        .eq_ignore_ascii_case(LOCALDB_PREFIX)
        .then(|| &host[LOCALDB_PREFIX.len()..])
}

/// A LocalDB instance's name as the plugin passes it to `SqlLocalDB`: letters, digits, spaces,
/// `_`, `-` and `.`, up to 128 characters, starting with a letter, a digit or `_`.
pub fn check_localdb_name(name: &str) -> Result<(), String> {
    let ok = name
        .chars()
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
        && name.chars().count() <= 128
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{name:?} is not a LocalDB instance name: use letters, digits, spaces, _, - and ., up to 128 characters"
        ))
    }
}

/// Base engine for a picker kind. This is presentation metadata, never a server capability.
pub fn engine_kind_base(kind: &str) -> Option<Engine> {
    match kind {
        "localdb" => Some(Engine::Sqlserver),
        "tidb" | "oceanbase" | "singlestore" | "greptimedb" | "starrocks" => Some(Engine::Mysql),
        "cockroachdb" | "yugabytedb" | "timescaledb" | "risingwave" | "materialize" | "cratedb" => {
            Some(Engine::Postgres)
        }
        "influxdb" => Some(Engine::Flightsql),
        "valkey" => Some(Engine::Redis),
        "scylladb" => Some(Engine::Cassandra),
        _ => None,
    }
}

/// The longest name an engine of someone else's plugin may have.
pub const MAX_EXTERNAL_ENGINE: usize = 40;

/// Whether `name` may name an engine served by a plugin that is not part of SpelaionDB: a
/// connection's `external_engine`, and the engine a plugin's manifest adds (one rule for both).
/// Lowercase letters, digits and `-`, starting with a letter, up to 40 characters; never the
/// name of one of SpelaionDB's own engines or of a server kind of its picker, nor anything that
/// starts with `spelaion`, so an engine that is not ours can never pass for one that is.
pub fn check_external_engine(name: &str) -> Result<(), String> {
    let shaped = name.len() >= 2
        && name.len() <= MAX_EXTERNAL_ENGINE
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !shaped {
        return Err(format!(
            "{name:?} is not an engine's name: use lowercase letters, digits and -, starting with \
             a letter, up to {MAX_EXTERNAL_ENGINE} characters"
        ));
    }
    if Engine::parse(name).is_some() || engine_kind_base(name).is_some() {
        return Err(format!(
            "{name:?} is one of SpelaionDB's own engines: a plugin that is not part of SpelaionDB \
             cannot serve it"
        ));
    }
    if name.starts_with("spelaion") {
        return Err(format!(
            "{name:?} starts with \"spelaion\", which only SpelaionDB's own engines and plugins \
             may"
        ));
    }
    Ok(())
}

impl ConnectionFile {
    /// Identifier used by the engine-mark catalogue.
    pub fn engine_mark(&self) -> &str {
        if self.file_folder {
            "file-folder"
        } else {
            self.engine_kind.as_deref().unwrap_or(self.engine.as_str())
        }
    }

    /// What the connection form suggests for new connections.
    pub const SUGGESTED_KEEPALIVE: u32 = 300;
    /// Longest keep-alive interval accepted: a day.
    pub const MAX_KEEPALIVE: u32 = 86_400;
    /// Longest connect timeout accepted, in seconds: ten minutes.
    pub const MAX_CONNECT_TIMEOUT: u32 = 600;
    /// Longest statement timeout accepted, in seconds: a day.
    pub const MAX_STATEMENT_TIMEOUT: u32 = 86_400;
    /// Longest description accepted, in characters: a few paragraphs.
    pub const MAX_DESCRIPTION: usize = 2_000;
    /// Most tags on one connection.
    pub const MAX_TAGS: usize = 20;
    /// Longest tag accepted, in characters.
    pub const MAX_TAG: usize = 32;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Postgres,
    Sqlite,
    Mysql,
    Mariadb,
    Duckdb,
    Sqlserver,
    /// MongoDB, and the servers that speak its protocol (FerretDB). Its language is not SQL:
    /// the core reads it and sends requests (ADR-056).
    Mongodb,
    // ClickHouse, served only by its plugin (ADR-041, stage 3).
    Clickhouse,
    /// Redis, and the servers that speak its protocol (Valkey). Its language is not SQL: the
    /// core reads each command line and sends its arguments (ADR-056).
    Redis,
    // Trino and Presto, one plugin for both (the same protocol).
    Trino,
    Presto,
    /// Oracle Database, served only by its plugin, on Oracle's thin driver (ADR-059).
    Oracle,
    /// libSQL (`sqld`, Turso): SQLite's SQL behind Hrana over HTTP, served only by its plugin
    /// (ADR-058).
    Libsql,
    /// Apache Cassandra, and the servers that speak its protocol (ScyllaDB). Its language,
    /// CQL, is shaped like SQL but is not SQL: sent as text, read by the core's own lists
    /// (ADR-056).
    Cassandra,
    /// TDengine, through taosAdapter's REST API. Its SQL is shaped like SQL but its own (super
    /// tables, tags): sent as text, read by the core's own lists (ADR-056).
    Tdengine,
    // Arrow Flight SQL, one plugin: any server that speaks it, and Dremio and GizmoSQL by name.
    Flightsql,
    Dremio,
    Gizmosql,
    /// Neo4j, a graph database served only by its plugin over its HTTP Query API. Its language,
    /// Cypher, is not SQL: the core reads each statement and sends it as a request (ADR-056).
    Neo4j,
    // HiveServer2's protocol, one plugin: Apache Hive, Spark's Thrift server, Apache Kyuubi and
    // Apache Impala.
    Hive,
    Spark,
    Kyuubi,
    Impala,
    /// Databend, served only by its plugin over its HTTP query API. It enforces no read-only
    /// mode (SDB-350): no read-only connection and no agents.
    Databend,
    /// Google Cloud Spanner (GoogleSQL), served only by its plugin over its REST API. The
    /// access token is the password. No read-only mode and no agents yet.
    Spanner,
    Elasticsearch,
    Opensearch,
    Solr,
    Meilisearch,
    /// H2's database files, opened through SpelaionDB's JDBC bridge, a plugin that runs the
    /// user's Java (ADR-059). No read-only mode and no agents.
    H2,
    /// HSQLDB's database files, through the same JDBC bridge as H2 (ADR-059).
    Hsqldb,
    /// An engine served by a plugin the user added themselves, which is not part of
    /// SpelaionDB (ADR-041, point 5; ADR-055, point 5): the connection's `external_engine`
    /// names which. It has no read-only mode and agents never see it.
    External,
    /// Firebird 3 to 5, served by its plugin over Firebird's wire protocol (SDB-319). Its read
    /// barrier is a read-only transaction, read back from `MON$TRANSACTIONS`. A running
    /// statement can be cancelled (SDB-547).
    Firebird,
    /// Google Cloud Firestore, served only by its plugin over its REST API (SDB-336). Its
    /// language is the query builder of Firestore's libraries, read by the core (ADR-056); its
    /// credentials are a service account key the core signs with, or an access token (ADR-095).
    /// A connection with a host is the emulator, without credentials. No read-only mode and no
    /// agents.
    Firestore,
    /// OrientDB 3.2, a multi-model (document and graph) database served only by its plugin over
    /// the server's HTTP API, one database per connection. Its SQL is shaped like SQL but its
    /// own: sent as text, one statement per request, read by the core's own lists (ADR-056).
    /// No read-only mode and no agents.
    Orientdb,
    /// Apache CouchDB 3, a document database served only by its plugin over its HTTP API. Its
    /// language is the core's HTTP requests (a method, a plain path, a JSON body), the same the
    /// search engines use; the explorer shows its databases as schemas. No read-only mode and
    /// no agents.
    Couchdb,
    /// SurrealDB 4, a multi-model database served only by its plugin over the server's HTTP API.
    /// A connection's database is a namespace and a database, `namespace/database`, which the
    /// tab's picker changes. SurrealQL is shaped like SQL but its own: sent as text, one
    /// statement (or one whole transaction) per request, read by the core's own lists
    /// (ADR-056). No read-only mode and no agents.
    Surrealdb,
    /// Couchbase Server 7.6 and later, served only by its plugin over the cluster's Query
    /// Service. Its SQL++ (N1QL) is shaped like SQL but its own: sent as text, one statement
    /// per request, read by the core's own lists (ADR-056). `database`, when set, is the one
    /// bucket the explorer shows. No read-only mode and no agents.
    Couchbase,
    /// Harper 5 (formerly HarperDB), served only by its plugin over its operations API. Its SQL
    /// subset is shaped like SQL but read by AlaSQL, not standard SQL: sent as text, one
    /// statement per request, read by the core's own lists (ADR-056, ADR-096). `database`, when
    /// set, is the one database the explorer shows. No read-only mode and no agents.
    Harper,
}

impl Engine {
    /// Every engine, in declaration order. `tests/engine_names.rs` checks it against a match
    /// with no `_`, so a new engine fails there until it is listed here.
    pub const ALL: [Engine; 39] = [
        Engine::Postgres,
        Engine::Sqlite,
        Engine::Mysql,
        Engine::Mariadb,
        Engine::Duckdb,
        Engine::Sqlserver,
        Engine::Mongodb,
        Engine::Clickhouse,
        Engine::Redis,
        Engine::Trino,
        Engine::Presto,
        Engine::Oracle,
        Engine::Libsql,
        Engine::Cassandra,
        Engine::Tdengine,
        Engine::Flightsql,
        Engine::Dremio,
        Engine::Gizmosql,
        Engine::Neo4j,
        Engine::Hive,
        Engine::Spark,
        Engine::Kyuubi,
        Engine::Impala,
        Engine::Databend,
        Engine::Spanner,
        Engine::Elasticsearch,
        Engine::Opensearch,
        Engine::Solr,
        Engine::Meilisearch,
        Engine::H2,
        Engine::Hsqldb,
        Engine::External,
        Engine::Firebird,
        Engine::Firestore,
        Engine::Orientdb,
        Engine::Couchdb,
        Engine::Surrealdb,
        Engine::Couchbase,
        Engine::Harper,
    ];

    /// The engine a connection file names (`as_str`'s text). Read through the same names the
    /// file format uses, so a new engine is named here as soon as it exists.
    pub fn parse(name: &str) -> Option<Engine> {
        use serde::de::IntoDeserializer;
        let name: serde::de::value::StrDeserializer<'_, serde::de::value::Error> =
            name.into_deserializer();
        Engine::deserialize(name).ok()
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Engine::Postgres => "postgres",
            Engine::Sqlite => "sqlite",
            Engine::Mysql => "mysql",
            Engine::Mariadb => "mariadb",
            Engine::Duckdb => "duckdb",
            Engine::Sqlserver => "sqlserver",
            Engine::Mongodb => "mongodb",
            Engine::Clickhouse => "clickhouse",
            Engine::Redis => "redis",
            Engine::Trino => "trino",
            Engine::Presto => "presto",
            Engine::Oracle => "oracle",
            Engine::Libsql => "libsql",
            Engine::Cassandra => "cassandra",
            Engine::Tdengine => "tdengine",
            Engine::Flightsql => "flightsql",
            Engine::Dremio => "dremio",
            Engine::Gizmosql => "gizmosql",
            Engine::Neo4j => "neo4j",
            Engine::Hive => "hive",
            Engine::Spark => "spark",
            Engine::Kyuubi => "kyuubi",
            Engine::Impala => "impala",
            Engine::Databend => "databend",
            Engine::Spanner => "spanner",
            Engine::Elasticsearch => "elasticsearch",
            Engine::Opensearch => "opensearch",
            Engine::Solr => "solr",
            Engine::Meilisearch => "meilisearch",
            Engine::H2 => "h2",
            Engine::Hsqldb => "hsqldb",
            Engine::External => "external",
            Engine::Firebird => "firebird",
            Engine::Firestore => "firestore",
            Engine::Orientdb => "orientdb",
            Engine::Couchdb => "couchdb",
            Engine::Surrealdb => "surrealdb",
            Engine::Couchbase => "couchbase",
            Engine::Harper => "harper",
        }
    }

    /// The engine's name as people write it, for messages ("SQL Server", "libSQL").
    pub fn label(self) -> &'static str {
        match self {
            Engine::Postgres => "PostgreSQL",
            Engine::Mysql => "MySQL",
            Engine::Mariadb => "MariaDB",
            Engine::Sqlserver => "SQL Server",
            Engine::Sqlite => "SQLite",
            Engine::Duckdb => "DuckDB",
            Engine::Mongodb => "MongoDB",
            Engine::Clickhouse => "ClickHouse",
            Engine::Redis => "Redis",
            Engine::Trino => "Trino",
            Engine::Presto => "Presto",
            Engine::Oracle => "Oracle",
            Engine::Libsql => "libSQL",
            Engine::Cassandra => "Cassandra",
            Engine::Tdengine => "TDengine",
            Engine::Flightsql => "Arrow Flight SQL",
            Engine::Dremio => "Dremio",
            Engine::Gizmosql => "GizmoSQL",
            Engine::Neo4j => "Neo4j",
            Engine::Hive => "Apache Hive",
            Engine::Spark => "Spark's Thrift server",
            Engine::Kyuubi => "Apache Kyuubi",
            Engine::Impala => "Apache Impala",
            Engine::Databend => "Databend",
            Engine::Spanner => "Cloud Spanner",
            Engine::Elasticsearch => "Elasticsearch",
            Engine::Opensearch => "OpenSearch",
            Engine::Solr => "Solr",
            Engine::Meilisearch => "Meilisearch",
            Engine::H2 => "H2",
            Engine::Hsqldb => "HSQLDB",
            Engine::External => "External engine (not part of SpelaionDB)",
            Engine::Firebird => "Firebird",
            Engine::Firestore => "Firestore",
            Engine::Orientdb => "OrientDB",
            Engine::Couchdb => "CouchDB",
            Engine::Surrealdb => "SurrealDB",
            Engine::Couchbase => "Couchbase",
            Engine::Harper => "Harper",
        }
    }

    /// Whether the engine is queried with SQL. One that is not (ADR-056) has no read-only mode
    /// and no agents until its own barrier exists, and none has one yet.
    pub fn is_sql(self) -> bool {
        match self {
            Engine::Postgres
            | Engine::Sqlite
            | Engine::Mysql
            | Engine::Mariadb
            | Engine::Duckdb
            | Engine::Sqlserver
            | Engine::Clickhouse
            | Engine::Trino
            | Engine::Presto
            | Engine::Oracle
            | Engine::Libsql
            | Engine::Flightsql
            | Engine::Dremio
            | Engine::Gizmosql
            | Engine::Hive
            | Engine::Spark
            | Engine::Kyuubi
            | Engine::Impala
            | Engine::Databend
            | Engine::Spanner
            | Engine::H2
            | Engine::Hsqldb
            | Engine::External
            | Engine::Firebird => true,
            Engine::Mongodb
            | Engine::Redis
            | Engine::Cassandra
            | Engine::Tdengine
            | Engine::Orientdb
            | Engine::Couchbase
            | Engine::Surrealdb
            | Engine::Harper
            | Engine::Neo4j
            | Engine::Elasticsearch
            | Engine::Couchdb
            | Engine::Opensearch
            | Engine::Solr
            | Engine::Meilisearch
            | Engine::Firestore => false,
        }
    }

    /// Whether a connection of the engine may open other databases of its server, each in a
    /// session of its own (PostgreSQL, ADR-074; SQL Server, ADR-094): what its `databases` and
    /// `all_databases` name. A session the core opens on one never moves to another.
    pub fn opens_other_databases(self) -> bool {
        match self {
            Engine::Postgres | Engine::Sqlserver => true,
            Engine::Mysql
            | Engine::Mariadb
            | Engine::Sqlite
            | Engine::Duckdb
            | Engine::Mongodb
            | Engine::Clickhouse
            | Engine::Redis
            | Engine::Trino
            | Engine::Presto
            | Engine::Oracle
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
            | Engine::Firestore
            | Engine::Orientdb
            | Engine::Couchbase
            | Engine::Surrealdb
            | Engine::Harper
            | Engine::Elasticsearch
            | Engine::Couchdb
            | Engine::Opensearch
            | Engine::Solr
            | Engine::Meilisearch
            | Engine::H2
            | Engine::Hsqldb
            | Engine::External
            | Engine::Firebird => false,
        }
    }

    /// Whether `databases` only widens what a connection of the engine reaches (PostgreSQL):
    /// without it the connection is its own database alone. On SQL Server it also narrows the
    /// tab's picker, which without it lists every database (ADR-094 point 2), so a copy or a
    /// paste keeps it there.
    pub fn databases_only_widen(self) -> bool {
        self.opens_other_databases() && !self.chooses_databases()
    }

    /// Whether the engine's database names are matched without regard to case where a file
    /// names them (SDB-396, ADR-094 point 2): SQL Server's, MySQL's and MariaDB's. PostgreSQL's
    /// are case-sensitive (ADR-074), and so are SurrealDB's namespaces and databases.
    pub fn database_names_ignore_case(self) -> bool {
        self.chooses_databases() && self != Engine::Surrealdb
    }

    /// Whether a tab of the engine chooses its database from the server's list (MySQL,
    /// MariaDB, SQL Server): what a connection's `databases` narrows (SDB-396).
    pub fn chooses_databases(self) -> bool {
        match self {
            // SurrealDB's tab picks one of its namespaces' databases (SDB-334).
            Engine::Mysql | Engine::Mariadb | Engine::Sqlserver | Engine::Surrealdb => true,
            Engine::Postgres
            | Engine::Sqlite
            | Engine::Duckdb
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
            | Engine::Harper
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
            | Engine::Firestore
            | Engine::Elasticsearch
            | Engine::Couchdb
            | Engine::Opensearch
            | Engine::Solr
            | Engine::Meilisearch
            | Engine::H2
            | Engine::Hsqldb
            | Engine::External
            | Engine::Firebird => false,
        }
    }

    /// Whether SpelaionDB has a read barrier of its own for the engine (ADR-020: its dialect,
    /// and a barrier the engine enforces): only then is there a read-only mode and do agents
    /// see it. An engine whose language is not SQL has none yet; nor have the Flight SQL ones,
    /// which may be any server (ADR-041: an engine with no barrier of ours gets neither).
    pub fn has_read_barrier(self) -> bool {
        match self {
            Engine::Postgres
            | Engine::Sqlite
            | Engine::Mysql
            | Engine::Mariadb
            | Engine::Duckdb
            | Engine::Sqlserver
            | Engine::Clickhouse
            | Engine::Trino
            | Engine::Presto
            // A read-only transaction, read back from `MON$TRANSACTIONS` (SDB-319).
            | Engine::Firebird
            // Oracle's barrier is a user the database keeps read-only, in a database with no way for
            // that user's code to reach a writable session; each session proves it at open and each
            // agent read re-checks (ADR-092). The engine is visible to agents and read-only
            // connections load; a session that does not prove it is refused per session, not here.
            | Engine::Oracle => true,
            Engine::Mongodb
            | Engine::Libsql
            | Engine::Redis
            | Engine::Cassandra
            | Engine::Tdengine
            | Engine::Orientdb
            | Engine::Couchbase
            | Engine::Surrealdb
            | Engine::Harper
            | Engine::Flightsql
            | Engine::Dremio
            | Engine::Gizmosql
            | Engine::Neo4j
            | Engine::Elasticsearch
            | Engine::Couchdb
            | Engine::Opensearch
            | Engine::Solr
            | Engine::Meilisearch
            | Engine::Databend
            | Engine::Spanner
            | Engine::Hive
            | Engine::Spark
            | Engine::Kyuubi
            | Engine::Impala
            // Reached through the JDBC bridge (ADR-059): no dialect of ours, no barrier tested.
            | Engine::H2
            | Engine::Hsqldb
            | Engine::External
            // Its language only reads, but no barrier of the engine's own is known (ADR-056).
            | Engine::Firestore => false,
        }
    }

    /// Whether the core reads the engine's SQL with the standard reading because it has no
    /// dialect of its own for it (ADR-079): statements end at `;`, strings are `'…'`, names are
    /// `"…"`, and a server may read some text otherwise. The form and the guide say so. An
    /// engine of someone else's plugin is read this way unless its manifest names one of the
    /// core's dialects, which then decides (ADR-041).
    pub fn reads_as_standard_sql(self) -> bool {
        match self {
            Engine::Flightsql
            | Engine::Gizmosql
            // Reached through the JDBC bridge (ADR-059): standard SQL under each engine's name.
            | Engine::H2
            | Engine::Hsqldb
            | Engine::External => true,
            Engine::Postgres
            | Engine::Firebird
            | Engine::Sqlite
            | Engine::Mysql
            | Engine::Mariadb
            | Engine::Duckdb
            | Engine::Sqlserver
            | Engine::Clickhouse
            | Engine::Trino
            | Engine::Presto
            | Engine::Mongodb
            | Engine::Oracle
            | Engine::Libsql
            | Engine::Redis
            | Engine::Cassandra
            | Engine::Tdengine
            | Engine::Orientdb
            | Engine::Couchbase
            | Engine::Surrealdb
            | Engine::Harper
            | Engine::Neo4j
            | Engine::Elasticsearch
            | Engine::Couchdb
            | Engine::Opensearch
            | Engine::Solr
            | Engine::Meilisearch
            | Engine::Databend
            | Engine::Spanner
            | Engine::Firestore
            | Engine::Hive
            | Engine::Spark
            | Engine::Kyuubi
            | Engine::Impala
            // Its own lexical dialect (`dremio.rs`, SDB-472), even with no barrier of ours.
            | Engine::Dremio => false,
        }
    }

    /// Whether a connection of this engine logs in with a user and a password: every server, and
    /// the embedded engines whose files have users of their own (H2 and HSQLDB, SDB-544). SQLite
    /// and DuckDB have no users: a connection of theirs takes neither.
    pub fn takes_login(self) -> bool {
        !self.is_file() || self.file_has_users()
    }

    /// An embedded engine whose database file has users of its own, each with a password
    /// (H2 and HSQLDB, SDB-544): a connection may name one, and without one the core logs in as
    /// the engine's administrator (`spelaion-core`'s `jdbc.rs`).
    pub fn file_has_users(self) -> bool {
        match self {
            Engine::H2 | Engine::Hsqldb => true,
            Engine::Sqlite
            | Engine::Duckdb
            | Engine::Postgres
            | Engine::Mysql
            | Engine::Mariadb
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
            | Engine::Flightsql
            | Engine::Dremio
            | Engine::Gizmosql
            | Engine::Neo4j
            | Engine::Elasticsearch
            | Engine::Couchdb
            | Engine::Opensearch
            | Engine::Solr
            | Engine::Meilisearch
            | Engine::Databend
            | Engine::Spanner
            | Engine::Firestore
            | Engine::Hive
            | Engine::Spark
            | Engine::Kyuubi
            | Engine::Impala
            | Engine::External
            | Engine::Firebird => false,
        }
    }

    /// Embedded engines: `database` is a file, and there is no server or tunnel. Only the ones
    /// whose files have users ([`Self::file_has_users`]) take a user and a password.
    pub fn is_file(self) -> bool {
        match self {
            Engine::Sqlite | Engine::Duckdb | Engine::H2 | Engine::Hsqldb => true,
            Engine::Postgres
            | Engine::Mysql
            | Engine::Mariadb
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
            | Engine::Flightsql
            | Engine::Dremio
            | Engine::Gizmosql
            | Engine::Neo4j
            | Engine::Elasticsearch
            | Engine::Couchdb
            | Engine::Opensearch
            | Engine::Solr
            | Engine::Meilisearch
            | Engine::Databend
            | Engine::Spanner
            | Engine::Firestore
            | Engine::Hive
            | Engine::Spark
            | Engine::Kyuubi
            | Engine::Impala
            | Engine::External
            | Engine::Firebird => false,
        }
    }

    /// The endings of the files an embedded engine's database is made of, when its name is the
    /// file's without the whole ending (`shop.mv.db` is H2's database `shop`; `shop.script` and
    /// `shop.properties` are HSQLDB's), as `spelaion-core`'s `jdbc.rs` reads them. Empty where
    /// the name is the file's without its last extension (`shop.sqlite`), or there is no file.
    pub fn database_file_endings(self) -> &'static [&'static str] {
        match self {
            Engine::H2 => &[".mv.db", ".h2.db"],
            Engine::Hsqldb => &[".script", ".properties", ".data", ".log", ".backup"],
            Engine::Sqlite
            | Engine::Duckdb
            // A server: its `.fdb` files are the server's, never a connection's.
            | Engine::Firebird
            | Engine::Postgres
            | Engine::Mysql
            | Engine::Mariadb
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
            | Engine::Flightsql
            | Engine::Dremio
            | Engine::Gizmosql
            | Engine::Neo4j
            | Engine::Elasticsearch
            | Engine::Couchdb
            | Engine::Opensearch
            | Engine::Solr
            | Engine::Meilisearch
            | Engine::Databend
            | Engine::Spanner
            | Engine::Firestore
            | Engine::Hive
            | Engine::Spark
            | Engine::Kyuubi
            | Engine::Impala
            | Engine::External => &[],
        }
    }

    pub fn default_port(self) -> Option<u16> {
        match self {
            Engine::Postgres => Some(5432),
            Engine::Sqlite | Engine::Duckdb | Engine::H2 | Engine::Hsqldb => None,
            Engine::Mysql | Engine::Mariadb => Some(3306),
            Engine::Sqlserver => Some(1433),
            Engine::Mongodb => Some(27017),
            // The HTTP interface; 8443 with TLS.
            Engine::Clickhouse => Some(8123),
            Engine::Redis => Some(6379),
            Engine::Trino | Engine::Presto => Some(8080),
            // The listener; TCPS is often on 2484.
            Engine::Oracle => Some(1521),
            // sqld's HTTP port; Turso is HTTPS on 443.
            Engine::Libsql => Some(8080),
            Engine::Cassandra => Some(9042),
            Engine::Tdengine => Some(6041),
            // A generic Flight SQL server has no usual port.
            Engine::Flightsql => None,
            Engine::Dremio => Some(32010),
            Engine::Gizmosql => Some(31337),
            // The HTTP port (the Query API); 7473 with TLS.
            Engine::Neo4j => Some(7474),
            // HiveServer2's binary port; Kyuubi's own; Impala's HiveServer2 port.
            Engine::Hive | Engine::Spark => Some(10000),
            Engine::Kyuubi => Some(10009),
            Engine::Impala => Some(21050),
            // The HTTP query handler; 443 on Databend Cloud.
            Engine::Databend => Some(8000),
            // The emulator's: Google's own host and port are the core's (ADR-095).
            Engine::Spanner => Some(9020),
            Engine::Elasticsearch | Engine::Opensearch => Some(9200),
            Engine::Solr => Some(8983),
            Engine::Meilisearch => Some(7700),
            // The plugin's own engine: the connection says its port.
            Engine::External => None,
            Engine::Firebird => Some(3050),
            // The emulator's: Google's own host and port are the core's (ADR-095).
            Engine::Firestore => Some(8080),
            // The HTTP API; the binary protocol's 2424 is not used.
            Engine::Orientdb => Some(2480),
            Engine::Couchdb => Some(5984),
            // Its HTTP API.
            Engine::Surrealdb => Some(8000),
            // The Query Service; 18093 with TLS.
            Engine::Couchbase => Some(8093),
            // The operations API.
            Engine::Harper => Some(9925),
        }
    }
}

/// Reference to a secret. Accepted forms:
/// `keychain`, `keychain:<name>`, `env:<VARIABLE>`, `op://<vault>/<item>/<field>`,
/// `cmd:<command>` and `prompt` (asked when connecting).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SecretSpec {
    pub secret: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TlsConfig {
    #[serde(default)]
    pub mode: TlsModeConfig,
    /// Certificate (PEM) of the authority, relative to the repository root or with `~/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca: Option<String>,
    /// Client certificate (PEM) to log in without a password (ADR-022): PostgreSQL, MySQL and
    /// MariaDB. Relative to the repository root or with `~/`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert: Option<String>,
    /// Private key (PEM) of the client certificate. Never inside the repository: `~/…`, an
    /// absolute path or a `${user.…}` variable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

impl TlsConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Same names as libpq's `sslmode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum TlsModeConfig {
    Disable,
    #[default]
    Prefer,
    Require,
    VerifyCa,
    VerifyFull,
}

/// How every new session of a connection starts (ADR-037). Applied in this order when a
/// session opens: the isolation level, the default schema, then the setup statements.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionConfig {
    /// SQL run on every new session, split into statements like the editor does (`SET
    /// search_path TO app, public;`, `SET TIME ZONE 'UTC';`…). Sent as written: `${…}`
    /// variables are not expanded here. On a read-only connection, on Production and in
    /// agents' sessions it may only read or change session settings; a statement that writes
    /// refuses the session. At most 20000 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
    /// A setup statement the database rejects is skipped instead of failing the session. A
    /// statement refused because it writes on a read-only connection still refuses it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ignore_setup_errors: bool,
    /// Where unqualified names are found when a session opens: `search_path` on PostgreSQL
    /// (this schema, then `public`), the database on MySQL and MariaDB, `SET schema` on DuckDB.
    /// SQL Server and SQLite have no per-session schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// The isolation level of the session's transactions; the server's default when absent.
    /// PostgreSQL, MySQL, MariaDB and SQL Server (`snapshot` only there).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation: Option<IsolationLevel>,
}

impl SessionConfig {
    /// Longest setup accepted, in characters.
    pub const MAX_SETUP: usize = 20_000;
    /// Longest default schema accepted, in characters.
    pub const MAX_SCHEMA: usize = 128;

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// A transaction isolation level (ADR-037), as SQL names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum IsolationLevel {
    ReadUncommitted,
    ReadCommitted,
    RepeatableRead,
    Serializable,
    /// SQL Server only, where the database allows snapshot isolation.
    Snapshot,
}

impl IsolationLevel {
    pub const ALL: [IsolationLevel; 5] = [
        IsolationLevel::ReadUncommitted,
        IsolationLevel::ReadCommitted,
        IsolationLevel::RepeatableRead,
        IsolationLevel::Serializable,
        IsolationLevel::Snapshot,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            IsolationLevel::ReadUncommitted => "read-uncommitted",
            IsolationLevel::ReadCommitted => "read-committed",
            IsolationLevel::RepeatableRead => "repeatable-read",
            IsolationLevel::Serializable => "serializable",
            IsolationLevel::Snapshot => "snapshot",
        }
    }

    /// The words SQL uses after `ISOLATION LEVEL`.
    pub fn sql(self) -> &'static str {
        match self {
            IsolationLevel::ReadUncommitted => "READ UNCOMMITTED",
            IsolationLevel::ReadCommitted => "READ COMMITTED",
            IsolationLevel::RepeatableRead => "REPEATABLE READ",
            IsolationLevel::Serializable => "SERIALIZABLE",
            IsolationLevel::Snapshot => "SNAPSHOT",
        }
    }

    /// Whether `engine` can set this level for a session.
    pub fn available_on(self, engine: Engine) -> bool {
        match engine {
            Engine::Postgres | Engine::Mysql | Engine::Mariadb => self != IsolationLevel::Snapshot,
            Engine::Sqlserver => true,
            // A file engine has one level: SQLite serializes, DuckDB uses snapshots. MongoDB,
            // Redis and Cassandra have no session isolation level.
            Engine::Sqlite
            | Engine::Duckdb
            | Engine::Mongodb
            | Engine::Redis
            | Engine::Cassandra
            | Engine::Tdengine
            | Engine::Orientdb
            | Engine::Couchbase
            | Engine::Surrealdb
            | Engine::Harper
            | Engine::H2
            | Engine::Hsqldb
            | Engine::External => false,
            // ClickHouse has no transactions to isolate; Trino and Presto set none per session.
            Engine::Clickhouse
            | Engine::Trino
            | Engine::Presto
            | Engine::Oracle
            | Engine::Firebird
            | Engine::Libsql
            | Engine::Flightsql
            | Engine::Dremio
            | Engine::Gizmosql
            | Engine::Neo4j
            | Engine::Elasticsearch
            | Engine::Couchdb
            | Engine::Opensearch
            | Engine::Solr
            | Engine::Meilisearch
            | Engine::Databend
            | Engine::Spanner
            | Engine::Firestore
            | Engine::Hive
            | Engine::Spark
            | Engine::Kyuubi
            | Engine::Impala => false,
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.as_str() == text)
    }
}

impl Engine {
    /// Whether a session of this engine has a schema of its own to switch to (ADR-037).
    pub fn has_session_schema(self) -> bool {
        match self {
            Engine::Postgres | Engine::Mysql | Engine::Mariadb | Engine::Duckdb => true,
            Engine::Sqlserver
            | Engine::Sqlite
            | Engine::Mongodb
            | Engine::Clickhouse
            | Engine::Redis
            | Engine::Trino
            | Engine::Presto
            | Engine::Oracle
            | Engine::Firebird
            | Engine::Libsql
            | Engine::Cassandra
            | Engine::Tdengine
            | Engine::Orientdb
            | Engine::Couchbase
            | Engine::Surrealdb
            | Engine::Harper
            | Engine::Flightsql
            | Engine::Dremio
            | Engine::Gizmosql
            | Engine::Neo4j
            | Engine::Elasticsearch
            | Engine::Couchdb
            | Engine::Opensearch
            | Engine::Solr
            | Engine::Meilisearch
            | Engine::Databend
            | Engine::Spanner
            | Engine::Firestore
            | Engine::Hive
            | Engine::Spark
            | Engine::Kyuubi
            | Engine::Impala
            | Engine::H2
            | Engine::Hsqldb
            | Engine::External => false,
        }
    }
}

/// What an agent can do with this connection (ADR-008).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct McpConfig {
    /// Visible to agents. Off by default.
    #[serde(default)]
    pub exposed: bool,
    /// Maximum rows per response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rows: Option<u32>,
    /// What agents may do (ADR-019, ADR-071): `deny` (read only, the default), `confirm`
    /// (writes through `execute_write` once a person approves each one in the app; refused
    /// while the app is closed) or `allow` (writes through `execute_write` unattended).
    #[serde(default)]
    pub writes: WritePolicy,
    /// Functions agents may call on this connection besides the engine's own harmless
    /// built-ins (ADR-072, point 3): a name (`order_total`), a schema and a name
    /// (`reporting.order_total`), a name prefix (`st_*`) or every function of one schema
    /// (`analytics.*`). An entry without a schema allows calls written without one; one with a
    /// schema allows calls written with it. A bare `*` is refused. It never allows a function
    /// that reaches outside the database.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<String>,
}

impl McpConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum WritePolicy {
    #[default]
    Deny,
    Confirm,
    Allow,
}

/// A network profile (ADR-027): `.spelaion/tunnels/<name>.toml`. SSH hops, after a proxy or an
/// AWS SSM session, or one of those alone; or a Kubernetes cluster (ADR-050).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TunnelFile {
    pub schema_version: u32,
    /// Seconds without hearing from a server before sending it an SSH keep-alive (OpenSSH's
    /// `ServerAliveInterval`), so a NAT or firewall does not drop an idle tunnel. 15 when
    /// absent; 0 sends none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keepalive_interval: Option<u32>,
    /// Unanswered keep-alives before the tunnel is closed as down (`ServerAliveCountMax`). 3
    /// when absent; 0 never gives up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keepalive_count: Option<u32>,
    /// Seconds each hop may take to answer and finish the SSH handshake (authentication,
    /// which may wait for the person, is not counted). 15 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_timeout: Option<u32>,
    /// A SOCKS5, SOCKS4 or HTTP proxy (ADR-027): the first hop is reached through it or, with
    /// no hops, it reaches the database itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<ProxyConfig>,
    /// AWS SSM Session Manager port forwarding through a managed node (ADR-050): the first hop
    /// is reached through it or, with no hops, it reaches the database itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssm: Option<SsmConfig>,
    /// `kubectl port-forward` through a cluster, shared by every connection that names this
    /// profile (ADR-050). It has no hops or proxy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubernetes: Option<KubernetesProfileConfig>,
    /// A program run before the route opens, and waited for (ADR-076). It may stand alone: a
    /// profile that only prepares a direct route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<BeforeConfig>,
    /// Hops in order; the last one is the one that reaches the database. None with a proxy
    /// that reaches the database alone, with Kubernetes, or with only a `[before]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hops: Vec<HopConfig>,
}

/// The program a network profile runs before its route opens (ADR-076): an argument list, never
/// a line of shell. The route opens once it exits with 0. It must be safe to run twice.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BeforeConfig {
    /// A program's name (found on the PATH), an absolute path or one under the home folder
    /// (`~/…`). A repository profile's cannot be a file inside the repository.
    pub program: String,
    /// Its arguments, each its own text. Only `${user.…}` variables are expanded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Seconds it may take before it is stopped and the opening fails, at most 600. 30 when
    /// absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u32>,
}

impl BeforeConfig {
    pub const DEFAULT_TIMEOUT: u32 = 30;
    /// Longest time limit accepted: ten minutes.
    pub const MAX_TIMEOUT: u32 = 600;
    pub const MAX_ARGS: usize = 100;
    /// Longest program or argument, in characters.
    pub const MAX_TEXT: usize = 4_000;
}

/// AWS SSM in a network profile (ADR-050). It holds no secret: the AWS CLI uses the user's own
/// credentials.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SsmConfig {
    /// The managed node: an instance (`i-…`), on-premises (`mi-…`) or ECS target.
    pub target: String,
    /// The AWS region; the AWS CLI's default when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    /// The AWS CLI profile; its default when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The AWS CLI executable; `aws` on the PATH (or in its installer's folder) when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aws: Option<String>,
}

/// A Kubernetes network profile (ADR-050): the settings of `[kubernetes]` in a connection
/// (ADR-015), shared. Each one is set here or in the connection that uses the profile, never
/// in both; the resource may be left to each connection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KubernetesProfileConfig {
    /// Context of the kubeconfig; its current context when absent here and in the connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// The context's namespace when absent here and in the connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    /// `svc/<name>`, `pod/<name>` or `deployment/<name>`; when absent, each connection names
    /// its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    /// A kubeconfig file instead of the default one (`KUBECONFIG` or `~/.kube/config`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig: Option<String>,
    /// The `kubectl` executable; `kubectl` on the PATH when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubectl: Option<String>,
}

/// A tunnel's proxy (ADR-027).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProxyConfig {
    /// `socks5` (the proxy resolves the target's name), `socks4` (SOCKS4 for an IPv4 target,
    /// SOCKS4a for a name; no password, no IPv6 target) or `http` (`CONNECT`).
    #[serde(rename = "type")]
    pub kind: ProxyType,
    pub host: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Reference to the secret, never the value, as for hops. Only with `user`, and never
    /// for `socks4`, which sends the user as its user id and has no password.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<SecretSpec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProxyType {
    Socks5,
    Socks4,
    Http,
}

impl TunnelFile {
    pub const DEFAULT_KEEPALIVE_INTERVAL: u32 = 15;
    pub const DEFAULT_KEEPALIVE_COUNT: u32 = 3;
    /// Longest keep-alive interval accepted: a day.
    pub const MAX_KEEPALIVE_INTERVAL: u32 = 86_400;
    pub const MAX_KEEPALIVE_COUNT: u32 = 1_000;
    pub const DEFAULT_CONNECT_TIMEOUT: u32 = 15;
    /// Longest connect timeout accepted: ten minutes.
    pub const MAX_CONNECT_TIMEOUT: u32 = 600;

    /// Whether the database is reached through something the profile opens. One with only a
    /// `[before]` prepares a direct route (ADR-076).
    pub fn opens_route(&self) -> bool {
        !self.hops.is_empty()
            || self.proxy.is_some()
            || self.ssm.is_some()
            || self.kubernetes.is_some()
    }
}

/// The cluster resource a connection reaches through `kubectl port-forward` (ADR-015).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KubernetesConfig {
    /// Context of the kubeconfig; its current context when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// The context's namespace when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    /// `svc/<name>`, `pod/<name>` or `deployment/<name>`. Left out only when the connection's
    /// Kubernetes network profile names it (ADR-050).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resource: String,
    /// A kubeconfig file instead of the default one (`KUBECONFIG` or `~/.kube/config`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig: Option<String>,
    /// The `kubectl` executable; `kubectl` on the PATH when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubectl: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HopConfig {
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub user: String,
    /// Methods to try, in order. Defaults to `["agent"]`.
    #[serde(default = "default_auth")]
    pub auth: Vec<SshAuth>,
    /// A specific private key (it also filters the agent's keys).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<SecretSpec>,
    /// External command used as the transport, like `ProxyCommand` (`%h` and `%p`).
    /// Requires trusting the repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

fn default_auth() -> Vec<SshAuth> {
    vec![SshAuth::Agent]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SshAuth {
    Agent,
    Key,
    Password,
    KeyboardInteractive,
}

/// Connection types (ADR-029): `.spelaion/connection-types.toml` (the team's, shared in git)
/// and `connection-types.toml` in the personal directory, with the same format.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionTypesFile {
    #[serde(default = "current_version")]
    pub schema_version: u32,
    /// One table per type, by id (lowercase letters, digits, `-` and `_`). `dev`, `test` and
    /// `prod` are the built-in ones: defining them changes their looks or adds safeguards.
    #[serde(default)]
    pub types: BTreeMap<String, ConnectionTypeConfig>,
}

/// One connection type. Safeguards only add up: a layer can turn one on, never off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionTypeConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The tone of its badge, from the app's palette (it looks right in both themes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The editor asks before running any script.
    #[serde(default, skip_serializing_if = "is_false")]
    pub confirm_execution: bool,
    /// The editor asks before any statement that is not a read, and table edits are
    /// confirmed (what Production does).
    #[serde(default, skip_serializing_if = "is_false")]
    pub confirm_data_changes: bool,
    /// Close a session after this many seconds without use. Never while a transaction is
    /// open; nothing reconnects by itself. Off when absent or 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_idle_after: Option<u32>,
    /// Roll back an editor tab's transaction left open this many seconds without use, after a
    /// warning in the tab (ADR-081). A session in use is never touched, and nothing is
    /// committed. Off when absent or 0; otherwise 60 to 86400.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_idle_transaction_after: Option<u32>,
    /// Editor tabs start with auto-commit off: changes wait for Commit (ADR-031).
    #[serde(default, skip_serializing_if = "is_false")]
    pub manual_commit: bool,
    /// The first statement that is not a read switches an auto-commit tab to manual commit,
    /// until that transaction is committed or rolled back (ADR-031). On for Production.
    #[serde(default, skip_serializing_if = "is_false")]
    pub smart_commit: bool,
    /// A person approves each agent's write in the app before it runs (ADR-071).
    #[serde(default, skip_serializing_if = "is_false")]
    pub confirm_agent_writes: bool,
    /// Columns every connection of this type masks (ADR-051), as `[masking] always`
    /// patterns. They add up across layers, and no connection's `never` unmasks them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mask_columns: Vec<String>,
    /// The personal file only (ADR-098): this user is not asked before data changes in the
    /// editor on this type, unless a team defines it. Dropping, truncating and changing every
    /// row still ask. An error in a team's file.
    #[serde(default, skip_serializing_if = "is_false")]
    pub waive_confirm_data_changes: bool,
    /// The personal file only (ADR-098): this user is not asked before every run in the editor
    /// on this type, unless a team defines it. An error in a team's file.
    #[serde(default, skip_serializing_if = "is_false")]
    pub waive_confirm_execution: bool,
    /// The personal file only (ADR-101): this user's writes in the editor on this type commit
    /// as they run instead of switching the tab to manual commit, unless a team defines it.
    /// `manual_commit`, idle rollback and the questions stay. An error in a team's file.
    #[serde(default, skip_serializing_if = "is_false")]
    pub waive_smart_commit: bool,
}

/// The tones a connection type's badge can have: a fixed palette the app draws for the light
/// and the dark theme (ADR-029).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Neutral,
    Green,
    Blue,
    Amber,
    Red,
}

impl Tone {
    pub fn as_str(self) -> &'static str {
        match self {
            Tone::Neutral => "neutral",
            Tone::Green => "green",
            Tone::Blue => "blue",
            Tone::Amber => "amber",
            Tone::Red => "red",
        }
    }
}

impl ConnectionTypeConfig {
    /// Longest idle time accepted: a day.
    pub const MAX_CLOSE_IDLE_AFTER: u32 = 86_400;
    /// Shortest time before an idle transaction is rolled back: a warning must come first,
    /// and a result just run must be readable (ADR-081). The longest is a day too.
    pub const MIN_CLOSE_IDLE_TRANSACTION_AFTER: u32 = 60;
    /// Longest name and description accepted, in characters.
    pub const MAX_NAME: usize = 40;
    pub const MAX_DESCRIPTION: usize = 200;
}

/// Personal configuration: `<user config>/spelaiondb/user.toml`. Never goes to git.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UserFile {
    #[serde(default = "current_version")]
    pub schema_version: u32,
    /// Values for `${user.<name>}` in the repository's connections.
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "TunnelPreferences::is_default")]
    pub tunnels: TunnelPreferences,
    /// Columns masked on every connection on this computer (ADR-051).
    #[serde(default, skip_serializing_if = "UserMasking::is_default")]
    pub masking: UserMasking,
}

/// The user's own masking patterns, for every connection (ADR-051).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UserMasking {
    /// Columns to mask, as a connection's `[masking] always` patterns. A personal
    /// connection's `never` may leave one of them visible; a repository connection's cannot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub always: Vec<String>,
}

impl UserMasking {
    pub fn is_default(&self) -> bool {
        self.always.is_empty()
    }
}

/// Personal settings of every SSH tunnel on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TunnelPreferences {
    /// Local ports for tunnels are taken from `port_min` to `port_max` (both included), for
    /// a firewall that only allows some; any free port when absent. Both or neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_min: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_max: Option<u16>,
}

impl TunnelPreferences {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The range, if it is a valid one.
    pub fn range(&self) -> Result<Option<(u16, u16)>, String> {
        match (self.port_min, self.port_max) {
            (None, None) => Ok(None),
            (Some(min), Some(max)) if min >= 1 && min <= max => Ok(Some((min, max))),
            (Some(_), Some(_)) => {
                Err("[tunnels] port_min must be at least 1 and not above port_max".into())
            }
            (Some(_), None) | (None, Some(_)) => {
                Err("[tunnels] needs both port_min and port_max, or neither".into())
            }
        }
    }
}

fn current_version() -> u32 {
    SCHEMA_VERSION
}
