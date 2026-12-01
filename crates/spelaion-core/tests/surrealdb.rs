//! SurrealDB, served only by its plugin, through the core (ADR-056, SDB-334): a script of
//! SurrealQL is split by the core (blocks and transactions whole; `;` in strings, regular
//! expressions and objects kept) and each statement sent as it is written, one per request, in
//! the connection's namespace and database; `USE` and a lone `COMMIT` are refused with their
//! place and never sent; an error stops at its statement; the guard reads SurrealQL's own lists;
//! the explorer's tables open with a bounded statement and the tab's picker moves the session to
//! another namespace's database; there is no read-only mode nor agents; and connections go
//! through the two SSH bastions, opened by the core (a plugin opens no tunnel).
//!
//! A test binary of its own, run with the warehouses' memory-bounded phase (`testing/docker`'s
//! `warehouse` profile). It needs `SPELAION_TEST_SURREALDB` (127.0.0.1:18010, root user `root`,
//! password `spelaion`, the server's default `main/main`) and the plugin, which is not pinned
//! yet: one built on this machine (`SPELAION_DEV_PLUGIN_SURREALDB`). The tunnel test also needs
//! `SPELAION_TEST_SSH`. Without them the tests are skipped, which does not count as tested.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt;
use spelaion_config::{
    ConnectionId, Resolver, Safeguards, Source, SystemBackend, TrustStore, load,
};
use spelaion_core::{
    AgentView, CoreEvent, Engines, OpenConnection, OpenOptions, ResultId, ResultStore, Risk,
    TunnelPool, agent_view, open_connection, script_risks,
};
use spelaion_driver_api::{ObjectKind, Secret, Value};
use spelaion_ssh::KnownHosts;

fn server() -> Option<(String, u16)> {
    let Ok(addr) = std::env::var("SPELAION_TEST_SURREALDB") else {
        eprintln!("SPELAION_TEST_SURREALDB not set: test skipped");
        return None;
    };
    if std::env::var_os("SPELAION_DEV_PLUGIN_SURREALDB").is_none() {
        eprintln!(
            "SPELAION_DEV_PLUGIN_SURREALDB not set: the plugin is not pinned yet, test skipped"
        );
        return None;
    }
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

    fn config(&self) -> spelaion_config::Config {
        load(Some(&self.base.join("repo")), &self.base.join("user"))
    }

    async fn open(&self, id: &str) -> OpenConnection {
        let config = self.config();
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let mut trust = TrustStore::load(&self.base.join("user")).unwrap();
        trust.trust(&config).unwrap();
        let resolved = Resolver::new(&config, &trust, &SystemBackend)
            .resolve(&ConnectionId {
                source: Source::Workspace,
                path: id.into(),
            })
            .expect("resolving");
        open_connection(
            resolved,
            &Engines::builtin(),
            OpenOptions {
                tunnels: Arc::new(TunnelPool::new()),
                known_hosts: KnownHosts {
                    team_files: Vec::new(),
                    user_file: None,
                    app_file: self.base.join("user/known_hosts"),
                },
                interaction: Arc::new(AcceptHosts),
                password: None,
                read_only_session: false,
            },
            Arc::new(ResultStore::new()),
        )
        .await
        .expect("opens")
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

fn connection(host: &str, port: u16, extra: &str) -> String {
    format!(
        "schema_version = 1\nengine = \"surrealdb\"\nhost = \"{host}\"\nport = {port}\ndatabase = \"main/main\"\nuser = \"root\"\npassword = {{ secret = \"cmd:echo spelaion\" }}\n{extra}\n[tls]\nmode = \"disable\"\n"
    )
}

/// A connection straight to the test server.
async fn direct(label: &str) -> Option<(Workspace, OpenConnection)> {
    let (host, port) = server()?;
    let ws = Workspace::new(label);
    ws.write(
        ".spelaion/connections/shop.toml",
        &connection(&host, port, ""),
    );
    let open = ws.open("shop").await;
    Some((ws, open))
}

/// What a script did: each result, and each failed statement's index and message.
#[derive(Default, Debug)]
struct Ran {
    results: Vec<ResultId>,
    finished: usize,
    errors: Vec<(usize, String)>,
}

async fn run(open: &OpenConnection, script: &str) -> Ran {
    let mut ran = Ran::default();
    let mut events = open.session.run_script(script);
    while let Some(event) = events.next().await {
        match event {
            CoreEvent::ResultStarted { result, .. } => ran.results.push(result),
            CoreEvent::StatementFinished { .. } => ran.finished += 1,
            CoreEvent::StatementFailed { index, error } => ran.errors.push((index, error.message)),
            _ => {}
        }
    }
    ran
}

/// The cell at `row`, `column` of a stored result, as text.
fn cell(open: &OpenConnection, result: ResultId, row: usize, column: usize) -> String {
    let stored = open.session.results().get(result).unwrap();
    let stored = stored.read().unwrap();
    stored
        .value_at(row, column)
        .map_or_else(|| "NULL".into(), |v: Value| v.to_string())
}

/// The index of `name` among a stored result's columns.
fn column(open: &OpenConnection, result: ResultId, name: &str) -> usize {
    let stored = open.session.results().get(result).unwrap();
    let stored = stored.read().unwrap();
    stored
        .schema()
        .columns
        .iter()
        .position(|c| c.name == name)
        .unwrap_or_else(|| panic!("no column {name}"))
}

/// A script is split by the core: a `;` in a string, a regular expression, an object and inside
/// a block or a transaction stays in its statement, and each statement runs in the connection's
/// namespace and database.
#[tokio::test]
async fn a_script_runs_statement_by_statement() {
    let Some((_ws, open)) = direct("surrealdb-script").await else {
        return;
    };
    let script = "REMOVE TABLE IF EXISTS core_knows;\n\
                  REMOVE TABLE IF EXISTS core_person;\n\
                  # The demo's graph; two people.\n\
                  CREATE core_person:ana CONTENT { name: 'Ana; María', tags: ['a;b'] };\n\
                  BEGIN TRANSACTION;\n\
                  CREATE core_person:luis SET name = \"Luis\";\n\
                  RELATE core_person:ana->core_knows->core_person:luis SET since = 2020;\n\
                  COMMIT TRANSACTION;\n\
                  FOR $n IN ['x;1', 'y;2'] { CREATE core_person SET name = $n; };\n\
                  SELECT name, ->core_knows->core_person.name AS knows FROM core_person:ana;\n\
                  SELECT * FROM core_person WHERE name = /^x;/;\n\
                  RETURN count(SELECT * FROM core_person)\n";
    let ran = run(&open, script).await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    let n = ran.results.len();
    let pair = ran.results[n - 3];
    assert_eq!(
        cell(&open, pair, 0, column(&open, pair, "name")),
        "Ana; María"
    );
    assert_eq!(
        cell(&open, pair, 0, column(&open, pair, "knows")),
        "[\"Luis\"]"
    );
    let matched = ran.results[n - 2];
    assert_eq!(
        cell(&open, matched, 0, column(&open, matched, "name")),
        "x;1"
    );
    let count = ran.results[n - 1];
    assert_eq!(cell(&open, count, 0, 0), "4");
    assert_eq!(
        spelaion_core::active_schema(&open.session).await,
        Ok(Some("main/main".into()))
    );
    run(&open, "REMOVE TABLE core_knows; REMOVE TABLE core_person").await;
    open.close().await;
}

/// The server's error stops the script at its statement, and the session goes on. `USE` and a
/// `COMMIT` with no transaction are refused before they are sent; a cancelled transaction
/// writes nothing and says so.
#[tokio::test]
async fn an_error_stops_at_its_statement_and_use_is_never_sent() {
    let Some((_ws, open)) = direct("surrealdb-error").await else {
        return;
    };
    let ran = run(
        &open,
        "RETURN 1;\nSELECT * FROM core_no_such_table;\nRETURN 3",
    )
    .await;
    assert_eq!(ran.results.len(), 1, "{ran:?}");
    let (index, message) = ran.errors.first().expect("an error").clone();
    assert_eq!(index, 1);
    assert!(message.contains("core_no_such_table"), "{message}");

    for (script, says) in [
        ("USE NS other DB other;\nRETURN 'after'", "database picker"),
        ("COMMIT;\nRETURN 'after'", "no transaction to end"),
    ] {
        let ran = run(&open, script).await;
        let (index, message) = ran.errors.first().expect("refused").clone();
        assert_eq!(index, 0);
        assert!(message.contains(says), "{message}");
        assert!(ran.results.is_empty(), "{ran:?}");
    }

    let ran = run(
        &open,
        "REMOVE TABLE IF EXISTS core_tx;\nBEGIN; CREATE core_tx:1; CANCEL;\nRETURN count(SELECT * FROM core_tx)",
    )
    .await;
    let (index, message) = ran.errors.first().expect("cancelled").clone();
    assert_eq!(index, 1);
    assert!(message.contains("cancelled transaction"), "{message}");

    let ran = run(&open, "RETURN 'still here'").await;
    assert_eq!(cell(&open, ran.results[0], 0, 0), "still here");
    open.close().await;
}

/// The explorer lists the database's tables, relation tables apart; opening one runs the
/// dialect's bounded statement. The tab's picker lists the namespaces' databases and moves the
/// session to another.
#[tokio::test]
async fn the_explorer_browses_tables_and_the_picker_moves_the_session() {
    let Some((_ws, open)) = direct("surrealdb-explorer").await else {
        return;
    };
    let setup = run(
        &open,
        "REMOVE TABLE IF EXISTS core_link;\n\
         REMOVE TABLE IF EXISTS core_node;\n\
         DEFINE TABLE core_node SCHEMAFULL;\n\
         DEFINE FIELD n ON core_node TYPE int;\n\
         DEFINE TABLE core_link TYPE RELATION IN core_node OUT core_node;\n\
         CREATE core_node:1 SET n = 1;\n\
         CREATE core_node:2 SET n = 2;\n\
         RELATE core_node:1->core_link->core_node:2;\n\
         DEFINE DATABASE IF NOT EXISTS core_other",
    )
    .await;
    assert!(setup.errors.is_empty(), "{:?}", setup.errors);
    let connection = open.session.connection();
    let schemas = connection.list_schemas().await.unwrap();
    assert!(
        schemas.iter().any(|s| s.name == "main" && !s.system),
        "{schemas:?}"
    );
    let objects = connection.list_objects("main").await.unwrap();
    let dialect = spelaion_dialect::for_engine("surrealdb").unwrap();
    for (name, kind) in [
        ("core_node", ObjectKind::Collection),
        ("core_link", ObjectKind::RelationshipType),
    ] {
        let object = objects
            .iter()
            .find(|o| o.name == name && o.kind == kind)
            .unwrap_or_else(|| panic!("{name} not listed: {objects:?}"));
        let statement = dialect.browse_statement(object).expect("a statement");
        assert!(statement.ends_with("LIMIT 200"), "{statement}");
        let ran = run(&open, &statement).await;
        assert!(ran.errors.is_empty(), "{statement}: {:?}", ran.errors);
        let first = ran.results[0];
        assert!(
            cell(&open, first, 0, column(&open, first, "id")).starts_with(&format!("{name}:")),
            "{statement}"
        );
    }
    let table = connection
        .describe_table("main", "core_node")
        .await
        .unwrap();
    assert!(
        table
            .columns
            .iter()
            .any(|c| c.name == "n" && c.native_type == "int")
    );

    let places = connection.list_databases().await.unwrap();
    for place in ["main/main", "main/core_other"] {
        assert!(places.iter().any(|p| p == place), "{place} in {places:?}");
    }
    connection.select_database("main/core_other").await.unwrap();
    assert_eq!(
        connection.current_database().await.unwrap().as_deref(),
        Some("main/core_other")
    );
    let ran = run(&open, "RETURN $session.db").await;
    assert_eq!(cell(&open, ran.results[0], 0, 0), "core_other");
    connection.select_database("main/main").await.unwrap();
    run(&open, "REMOVE TABLE core_link; REMOVE TABLE core_node").await;
    open.close().await;
}

#[test]
fn the_guard_asks_before_what_surrealdb_would_lose() {
    let dialect = spelaion_dialect::for_engine("surrealdb").expect("SurrealQL");
    let plain = Safeguards::default();
    let production = Safeguards {
        confirm_data_changes: true,
        ..Safeguards::default()
    };
    let risk = |script: &str, safeguards: &Safeguards| -> Vec<Risk> {
        script_risks(dialect.as_ref(), script, safeguards)
            .into_iter()
            .map(|r| r.risk)
            .collect()
    };
    assert_eq!(risk("DELETE person", &plain), [Risk::DeleteAll]);
    assert_eq!(risk("UPDATE person SET age = 1", &plain), [Risk::UpdateAll]);
    assert_eq!(risk("REMOVE TABLE person", &plain), [Risk::Drop]);
    // What a block or a transaction runs is what it is.
    assert_eq!(
        risk(
            "IF true { SELECT * FROM person; REMOVE TABLE person; }",
            &plain
        ),
        [Risk::Drop]
    );
    assert_eq!(
        risk("BEGIN; CREATE t:1; DELETE person; COMMIT", &plain),
        [Risk::DeleteAll]
    );
    // A write, a read and a security change ask nothing by default…
    for quiet in [
        "CREATE person SET name = 'Bob'",
        "SELECT * FROM person",
        "DEFINE USER u ON DATABASE PASSWORD 'p' ROLES VIEWER",
        "DELETE person WHERE name = 'Bob'",
    ] {
        assert!(risk(quiet, &plain).is_empty(), "{quiet}");
    }
    // …and on Production a write and what the core cannot tell ask, never a read.
    for asks in [
        "CREATE person SET name = 'Bob'",
        "UPDATE person:bob SET age = 1",
        "DEFINE USER u ON DATABASE PASSWORD 'p' ROLES VIEWER",
        "RETURN fn::mine()",
    ] {
        assert_eq!(risk(asks, &production), [Risk::DataChange], "{asks}");
    }
    for read in [
        "SELECT * FROM person",
        "SELECT ->knows->person FROM person:tobie",
        "INFO FOR DB",
    ] {
        assert!(risk(read, &production).is_empty(), "{read}");
    }
}

#[test]
fn surrealdb_has_no_read_only_mode_nor_agents_yet() {
    let ws = Workspace::new("surrealdb-no-barrier");
    ws.write(
        ".spelaion/connections/ro.toml",
        &connection("db", 8000, "read_only = true\n"),
    );
    let problems: Vec<String> = ws.config().problems.iter().map(|p| p.to_string()).collect();
    assert!(
        problems
            .iter()
            .any(|p| p.contains("SurrealDB has no read-only mode")),
        "{problems:?}"
    );

    let ws = Workspace::new("surrealdb-no-agents");
    ws.write(
        ".spelaion/connections/shop.toml",
        &connection("db", 8000, "\n[mcp]\nexposed = true\nwrites = \"allow\"\n"),
    );
    let config = ws.config();
    assert!(config.problems.is_empty(), "{:?}", config.problems);
    assert_eq!(
        agent_view(&config.connections[0], true, false),
        AgentView::EngineWithoutBarrier
    );
}

/// Through the two bastions of `testing/docker`: the plugin connects to the tunnel's local end.
#[tokio::test]
async fn surrealdb_through_two_bastions() {
    if server().is_none() {
        return;
    }
    let Ok(addr) = std::env::var("SPELAION_TEST_SSH") else {
        eprintln!("SPELAION_TEST_SSH not set: test skipped");
        return;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let ws = Workspace::new("surrealdb-tunnel");
    let identity = toml_path(&keys().join("id_ed25519"));
    ws.write(
        ".spelaion/tunnels/bastions.toml",
        &format!(
            "schema_version = 1\n\n[[hops]]\nhost = \"{host}\"\nport = {port}\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n\n[[hops]]\nhost = \"bastion2\"\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n"
        ),
    );
    ws.write(
        ".spelaion/connections/shop.toml",
        &connection("surrealdb", 8000, "tunnel = \"bastions\"\n"),
    );
    let open = ws.open("shop").await;
    let ran = run(&open, "RETURN 'behind two bastions'").await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    assert_eq!(cell(&open, ran.results[0], 0, 0), "behind two bastions");
    assert!(
        open.session
            .connection()
            .list_schemas()
            .await
            .unwrap()
            .iter()
            .any(|s| s.name == "main")
    );
    open.close().await;
}
