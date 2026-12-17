//! The Flight SQL engines, one plugin (ADR-041), through the core: GizmoSQL as `gizmosql` and as
//! the generic `flightsql`, opened from a connection file directly and through the two SSH
//! bastions; and what they do not get: agents' reads, as SpelaionDB has no read barrier of its
//! own for them. Dremio is tested in the plugin's repository.
//!
//! They need `SPELAION_TEST_GIZMOSQL` (127.0.0.1:31337, `testing/docker`) and the plugin: the
//! pinned build or one built on this machine (`SPELAION_DEV_PLUGIN_GIZMOSQL`,
//! `SPELAION_DEV_PLUGIN_FLIGHTSQL`). The tunnel test also needs `SPELAION_TEST_SSH`. Without them
//! the tests are skipped, which does not count as tested.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt;
use spelaion_config::{ConnectionId, Resolver, Source, SystemBackend, TrustStore, load};
use spelaion_core::{
    CoreEvent, Engines, OpenConnection, OpenError, OpenOptions, ReadError, ReadLimits, ResultStore,
    TunnelPool, open_connection,
};
use spelaion_driver_api::Secret;
use spelaion_ssh::KnownHosts;

fn server() -> Option<(String, u16)> {
    let Ok(addr) = std::env::var("SPELAION_TEST_GIZMOSQL") else {
        eprintln!("SPELAION_TEST_GIZMOSQL not set: test skipped");
        return None;
    };
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    Some((host.to_string(), port.parse().expect("a port")))
}

/// A temporary, trusted repository whose connections a test writes.
struct Workspace {
    base: PathBuf,
}

impl Workspace {
    fn new(label: &str) -> Self {
        let base = std::env::temp_dir().join(format!("spelaion-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("repo/.spelaion")).unwrap();
        std::fs::create_dir_all(base.join("user")).unwrap();
        Self { base }
    }

    fn write(&self, relative: &str, content: &str) {
        let path = self.base.join("repo").join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    async fn open(&self, id: &str) -> OpenConnection {
        self.try_open(id).await.expect("opens")
    }

    async fn try_open(&self, id: &str) -> Result<OpenConnection, OpenError> {
        let config = load(Some(&self.base.join("repo")), &self.base.join("user"));
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let mut trust = TrustStore::load(&self.base.join("user")).unwrap();
        trust.trust(&config).unwrap();
        let resolved = Resolver::new(&config, &trust, &SystemBackend)
            .resolve(&ConnectionId {
                source: Source::Workspace,
                path: id.into(),
            })
            .expect("resolving");
        let options = OpenOptions {
            tunnels: Arc::new(TunnelPool::new()),
            known_hosts: KnownHosts {
                team_files: Vec::new(),
                user_file: None,
                app_file: self.base.join("user/known_hosts"),
            },
            interaction: Arc::new(AcceptHosts),
            password: Some(Secret::new("spelaion")),
            read_only_session: false,
        };
        open_connection(
            resolved,
            &Engines::builtin(),
            options,
            Arc::new(ResultStore::new()),
        )
        .await
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

struct AcceptHosts;

#[async_trait::async_trait]
impl spelaion_ssh::Interaction for AcceptHosts {
    async fn confirm_unknown_host(&self, _host: &spelaion_ssh::HostInfo) -> bool {
        true
    }
    async fn ask_secret(&self, _request: &spelaion_ssh::SecretRequest) -> Option<Secret> {
        None
    }
}

fn toml_path(path: &Path) -> String {
    format!("{:?}", path.display().to_string().replace('\\', "/"))
}

fn keys() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testing/docker/keys")
}

/// The first value of the last result of a script run as the editor runs it, as text.
async fn value(open: &OpenConnection, sql: &str) -> String {
    let mut events = open.session.run_script(sql);
    let mut last = None;
    while let Some(event) = events.next().await {
        match event {
            CoreEvent::ResultStarted { result, .. } => last = Some(result),
            CoreEvent::StatementFailed { error, .. } => panic!("{sql}: {}", error.message),
            _ => {}
        }
    }
    let id = last.unwrap_or_else(|| panic!("{sql}: no result"));
    let stored = open.session.results().get(id).expect("the result");
    let cell = stored.read().unwrap().value_at(0, 0).expect("a cell");
    cell.to_string()
}

fn connection(engine: &str, host: &str, port: u16, tunnel: Option<&str>) -> String {
    let tunnel = tunnel
        .map(|t| format!("tunnel = \"{t}\"\n"))
        .unwrap_or_default();
    format!(
        "schema_version = 1\nengine = \"{engine}\"\nhost = \"{host}\"\nport = {port}\nuser = \"spelaion\"\npassword = {{ secret = \"prompt\" }}\n{tunnel}\n[tls]\nmode = \"disable\"\n"
    )
}

/// A script of several statements runs as the editor runs it: split by the core, each statement
/// sent alone, results as Arrow straight from the server.
#[tokio::test]
async fn gizmosql_runs_scripts_and_browses_as_named_and_as_generic() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some((host, port)) = server() else { return };
    for engine in ["gizmosql", "flightsql"] {
        let ws = Workspace::new(&format!("{engine}-script"));
        ws.write(
            ".spelaion/connections/lake.toml",
            &connection(engine, &host, port, None),
        );
        let open = ws.open("lake").await;
        let table = format!("lake_{engine}_{}", std::process::id());
        let script = format!(
            "CREATE OR REPLACE TABLE {table} AS SELECT range AS id, 'r' || range AS name FROM range(1000);\n\
             SELECT count(*), max(name) FROM {table} WHERE name LIKE 'r9%';"
        );
        assert_eq!(value(&open, &script).await, "111", "{engine}");
        let objects = open
            .session
            .connection()
            .list_objects("main")
            .await
            .unwrap();
        assert!(objects.iter().any(|o| o.name == table), "{engine}");
        let _ = value(&open, &format!("DROP TABLE {table}; SELECT 1")).await;

        // No barrier of ours: agents' reads are not run here, whatever the statement.
        let refused = open
            .session
            .run_read_only("SELECT 1", &ReadLimits::default())
            .await;
        assert!(
            matches!(refused, Err(ReadError::Unsupported(_))),
            "{engine}: {refused:?}"
        );

        // ADR-079, point 6: read as standard SQL, text its server may read otherwise asks on any
        // connection type. One statement to the core; three to a server that reads `\'` as an
        // escaped quote.
        let example = r"SELECT 'a\'b'; DROP TABLE t; SELECT 'c\'d'";
        let plain = spelaion_config::Safeguards::default();
        let asked = spelaion_core::check_run(&open.session, example, &plain, false);
        assert!(
            matches!(
                &asked,
                Err(spelaion_core::RunRefused::NeedsConfirmation(needs))
                    if needs.risks.iter().all(|r| r.risk == spelaion_core::Risk::OtherReading)
            ),
            "{engine}: {asked:?}"
        );
        assert!(spelaion_core::check_run(&open.session, "SELECT 'a''b'", &plain, false).is_ok());
        open.close().await;
    }
}

/// Through the two bastions of `testing/docker`: the plugin's gRPC goes to the tunnel's local
/// end, whose far end is `gizmosql:31337`, a name only the bastions resolve.
#[tokio::test]
async fn gizmosql_through_two_bastions() {
    let _turn = crate::serial::file_turn(module_path!());
    if server().is_none() {
        return;
    }
    let Ok(addr) = std::env::var("SPELAION_TEST_SSH") else {
        eprintln!("SPELAION_TEST_SSH not set: test skipped");
        return;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let ws = Workspace::new("gizmosql-tunnel");
    let identity = toml_path(&keys().join("id_ed25519"));
    ws.write(
        ".spelaion/tunnels/bastions.toml",
        &format!(
            "schema_version = 1\n\n[[hops]]\nhost = \"{host}\"\nport = {port}\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n\n[[hops]]\nhost = \"bastion2\"\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n"
        ),
    );
    ws.write(
        ".spelaion/connections/lake.toml",
        &connection("gizmosql", "gizmosql", 31337, Some("bastions")),
    );
    let open = ws.open("lake").await;
    assert_eq!(
        value(&open, "SELECT count(*) FROM range(250000)").await,
        "250000"
    );
    assert!(
        !open
            .session
            .connection()
            .list_schemas()
            .await
            .unwrap()
            .is_empty()
    );
    open.close().await;
}

// ---- GizmoSQL's backends (SDB-473) ----
//
// What each backend reads and runs when the Flight SQL plugin sends it one text as one query
// request, as SpelaionDB does (ADR-079, point 7). The DuckDB backend is testing/docker's GizmoSQL
// (`SPELAION_TEST_GIZMOSQL`); the SQLite backend is `SPELAION_TEST_GIZMOSQL_SQLITE`, the same
// image with `DATABASE_BACKEND=sqlite`. The findings are in docs/agent-map/engines-standard-sql-and-more.md.

fn sqlite_backend() -> Option<(String, u16)> {
    let Ok(addr) = std::env::var("SPELAION_TEST_GIZMOSQL_SQLITE") else {
        eprintln!("SPELAION_TEST_GIZMOSQL_SQLITE not set: test skipped");
        return None;
    };
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    Some((host.to_string(), port.parse().expect("a port")))
}

/// The plugin's own connection to a GizmoSQL, without the core around it: what the server does
/// with exactly what it is sent.
async fn plugin_connection(host: &str, port: u16) -> Box<dyn spelaion_driver_api::Connection> {
    Engines::builtin()
        .get(spelaion_config::Engine::Gizmosql)
        .expect("the Flight SQL plugin")
        .connect(&spelaion_driver_api::ConnectParams {
            host: host.into(),
            port,
            user: "spelaion".into(),
            password: Some(Secret::new("spelaion")),
            tls: spelaion_driver_api::TlsMode::Disable,
            ..Default::default()
        })
        .await
        .expect("connects")
}

/// One text sent as one request, its rows as text, or the server's error.
async fn raw(
    connection: &dyn spelaion_driver_api::Connection,
    sql: &str,
) -> Result<Vec<Vec<String>>, String> {
    use spelaion_driver_api::{ExecEvent, ExecOptions, Value};
    let mut events = connection
        .execute(sql, &ExecOptions::default())
        .await
        .map_err(|e| e.to_string())?;
    let mut columns = None;
    let mut rows = Vec::new();
    while let Some(event) = events.next().await {
        match event.map_err(|e| e.to_string())? {
            ExecEvent::Columns(schema) => columns = Some(schema),
            ExecEvent::Batch(batch) => {
                let schema = columns.as_ref().expect("columns come first");
                for r in 0..batch.num_rows() {
                    rows.push(
                        (0..batch.num_columns())
                            .map(|c| {
                                Value::from_array(batch.column(c), r, schema.columns[c].logical)
                                    .map(|v| v.to_string())
                                    .unwrap_or_default()
                            })
                            .collect(),
                    );
                }
            }
            _ => {}
        }
    }
    Ok(rows)
}

/// The single value a text returns.
async fn one(connection: &dyn spelaion_driver_api::Connection, sql: &str) -> String {
    let rows = raw(connection, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    rows.first()
        .and_then(|row| row.first())
        .unwrap_or_else(|| panic!("{sql}: no value"))
        .clone()
}

/// GizmoSQL's SQLite backend runs every statement twice: once when it is asked about it, again
/// when its result is read. So SpelaionDB refuses it as it connects, as `gizmosql` and as the
/// generic `flightsql`, with the reason, before anything runs.
#[tokio::test]
async fn gizmosqls_sqlite_backend_runs_each_statement_twice_and_is_refused() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some((host, port)) = sqlite_backend() else {
        return;
    };
    // Why: through the plugin alone, each statement sent once runs twice.
    let direct = plugin_connection(&host, port).await;
    assert!(
        direct
            .server_version()
            .await
            .unwrap()
            .starts_with("gizmosql sqlite"),
        "the backend says what it is"
    );
    let table = format!("twice_{}", std::process::id());
    let _ = raw(direct.as_ref(), &format!("DROP TABLE IF EXISTS {table}")).await;
    let created = raw(
        direct.as_ref(),
        &format!("CREATE TABLE {table} (a INTEGER)"),
    )
    .await;
    assert!(
        created
            .as_ref()
            .is_err_and(|e| e.contains("already exists")),
        "the second run of CREATE TABLE finds the first one's table: {created:?}"
    );
    raw(direct.as_ref(), &format!("INSERT INTO {table} VALUES (1)"))
        .await
        .unwrap();
    assert_eq!(
        one(direct.as_ref(), &format!("SELECT count(*) FROM {table}")).await,
        "2",
        "one INSERT, two rows"
    );
    raw(direct.as_ref(), &format!("UPDATE {table} SET a = a + 10"))
        .await
        .unwrap();
    assert_eq!(
        one(direct.as_ref(), &format!("SELECT sum(a) FROM {table}")).await,
        "42",
        "one UPDATE of +10, applied twice to each of the two rows"
    );
    let _ = raw(direct.as_ref(), &format!("DROP TABLE IF EXISTS {table}")).await;
    drop(direct);

    // So the core refuses it, whatever engine the connection names.
    for engine in ["gizmosql", "flightsql"] {
        let ws = Workspace::new(&format!("{engine}-sqlite-backend"));
        ws.write(
            ".spelaion/connections/lake.toml",
            &connection(engine, &host, port, None),
        );
        let refused = ws.try_open("lake").await.err().expect("refused");
        assert!(
            matches!(refused, OpenError::RefusedServer(_)),
            "{engine}: {refused}"
        );
        let message = refused.to_string();
        assert!(
            message.contains("SQLite backend runs each statement twice")
                && message.contains("DuckDB backend"),
            "{engine}: {message}"
        );
    }
}

/// The DuckDB backend: opened as before (it runs a statement once), and what it reads and runs.
/// It runs every statement of one request, so a text the standard reading takes for one
/// statement can hold several by DuckDB's: `E'\''` is a string to DuckDB, the end of one and the
/// start of another to the standard. ADR-079's question for a backslash before a quote is what
/// stands between such a text and its hidden statements. Its read-only transaction is ended by a
/// `COMMIT` sent in the same request: no barrier SpelaionDB could rely on.
#[tokio::test]
async fn gizmosqls_duckdb_backend_runs_a_whole_request_and_reads_as_duckdb() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some((host, port)) = server() else { return };
    let ws = Workspace::new("gizmosql-duckdb-backend");
    ws.write(
        ".spelaion/connections/lake.toml",
        &connection("gizmosql", &host, port, None),
    );
    let open = ws.open("lake").await;
    let c = open.session.connection().as_ref();
    let version = c.server_version().await.unwrap();
    assert!(version.starts_with("gizmosql duckdb"), "{version}");
    let t = format!("whole_{}", std::process::id());

    // Once: one INSERT, one row.
    raw(c, &format!("CREATE OR REPLACE TABLE {t} (a INTEGER)"))
        .await
        .unwrap();
    raw(c, &format!("INSERT INTO {t} VALUES (1)"))
        .await
        .unwrap();
    assert_eq!(one(c, &format!("SELECT count(*) FROM {t}")).await, "1");

    // A whole request: the statement after the first runs too.
    raw(
        c,
        &format!("INSERT INTO {t} VALUES (2); INSERT INTO {t} VALUES (3)"),
    )
    .await
    .unwrap();
    assert_eq!(one(c, &format!("SELECT count(*) FROM {t}")).await, "3");
    assert_eq!(one(c, &format!("SELECT 1; DROP TABLE {t}")).await, "1");
    assert!(
        raw(c, &format!("SELECT count(*) FROM {t}")).await.is_err(),
        "dropped"
    );

    // One statement to the standard reading, two to DuckDB.
    let hidden = format!("SELECT E'\\''; DROP TABLE {t}; --'");
    let standard = spelaion_dialect::for_engine("gizmosql").unwrap();
    assert_eq!(standard.split_statements(&hidden).len(), 1, "{hidden}");
    raw(c, &format!("CREATE TABLE {t} (a INTEGER)"))
        .await
        .unwrap();
    assert_eq!(one(c, &hidden).await, "'");
    assert!(
        raw(c, &format!("SELECT count(*) FROM {t}")).await.is_err(),
        "the hidden DROP ran"
    );

    // DuckDB's reading.
    assert_eq!(one(c, "SELECT 'it''s'").await, "it's");
    assert_eq!(one(c, r"SELECT 'C:\data\'").await, r"C:\data\");
    assert!(
        raw(c, r"SELECT 'a\'b'").await.is_err(),
        "a backslash is no escape"
    );
    assert_eq!(one(c, r"SELECT E'a\'b'").await, "a'b");
    assert_eq!(one(c, "SELECT $$a;b$$").await, "a;b");
    assert_eq!(one(c, "SELECT $t$a;b$t$").await, "a;b");
    assert_eq!(one(c, "SELECT /* a /* b */ c */ 1").await, "1");
    for unknown in ["SELECT 1 AS `a`", "SELECT 1 AS [a]", "SELECT 1 # x"] {
        assert!(raw(c, unknown).await.is_err(), "{unknown}");
    }

    // A read-only transaction refuses a write, but a COMMIT in the same request ends it.
    raw(c, "BEGIN TRANSACTION READ ONLY").await.unwrap();
    let refused = raw(c, &format!("CREATE TABLE {t} (a INTEGER)")).await;
    assert!(
        refused.as_ref().is_err_and(|e| e.contains("read-only")),
        "{refused:?}"
    );
    raw(c, "ROLLBACK").await.unwrap();
    raw(c, "BEGIN TRANSACTION READ ONLY").await.unwrap();
    raw(c, &format!("COMMIT; CREATE TABLE {t} (a INTEGER)"))
        .await
        .unwrap();
    assert_eq!(
        one(c, &format!("SELECT count(*) FROM {t}")).await,
        "0",
        "written"
    );
    raw(c, &format!("DROP TABLE {t}")).await.unwrap();
    open.close().await;
}

/// The SQLite backend, through the plugin alone (the core refuses it): it runs only the first
/// statement of a request, reads SQLite's SQL, and serves every client from one connection, so
/// what one client leaves (a temporary table here) is another's.
#[tokio::test]
async fn gizmosqls_sqlite_backend_runs_only_the_first_statement_on_one_shared_connection() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some((host, port)) = sqlite_backend() else {
        return;
    };
    let c = plugin_connection(&host, port).await;
    let t = format!("first_{}", std::process::id());
    let _ = raw(c.as_ref(), &format!("CREATE TABLE {t} (a INTEGER)")).await;
    assert_eq!(
        one(c.as_ref(), &format!("SELECT 1; DROP TABLE {t}")).await,
        "1"
    );
    assert_eq!(
        one(c.as_ref(), &format!("SELECT count(*) FROM {t}")).await,
        "0",
        "the DROP after the first statement did not run"
    );
    // SQLite's reading.
    assert_eq!(one(c.as_ref(), "SELECT 1 AS `a;b`").await, "1");
    assert_eq!(one(c.as_ref(), "SELECT 1 AS [a;b]").await, "1");
    for unknown in [
        r"SELECT E'a\'b'",
        "SELECT /* a /* b */ c */ 1",
        "SELECT 1 # x",
    ] {
        assert!(raw(c.as_ref(), unknown).await.is_err(), "{unknown}");
    }
    assert_ne!(
        one(c.as_ref(), "SELECT $$a;b$$").await,
        "a;b",
        "a dollar sign starts a parameter, not a string"
    );
    // One connection for every client: a temporary table, which SQLite keeps per connection, is
    // seen by another client.
    let temp = format!("shared_{}", std::process::id());
    let _ = raw(c.as_ref(), &format!("CREATE TEMP TABLE {temp} (a INTEGER)")).await;
    let other = plugin_connection(&host, port).await;
    assert_eq!(
        one(other.as_ref(), &format!("SELECT count(*) FROM temp.{temp}")).await,
        "0",
        "another client sees the first one's temporary table"
    );
    let _ = raw(c.as_ref(), &format!("DROP TABLE IF EXISTS temp.{temp}")).await;
    let _ = raw(c.as_ref(), &format!("DROP TABLE IF EXISTS {t}")).await;
}
