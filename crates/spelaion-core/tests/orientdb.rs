//! OrientDB, served only by its plugin, through the core (ADR-056, SDB-346): a script of
//! OrientDB's SQL is split by the core (blocks whole, `;` in strings and JSON kept) and each
//! statement sent as it is written, one per request, in the connection's database; `BEGIN` on
//! its own is refused with its place and never sent; an error stops at its statement; the guard
//! reads OrientDB's own lists; the explorer's classes open with a bounded statement; there is no
//! read-only mode nor agents; and connections go through the two SSH bastions, opened by the core
//! (a plugin opens no tunnel).
//!
//! A test binary of its own, run with the warehouses' memory-bounded phase (`testing/docker`'s
//! `warehouse` profile). It needs `SPELAION_TEST_ORIENTDB` (127.0.0.1:12480, database `spelaion`,
//! user `admin`, password `spelaion`) and the plugin, which is not pinned yet: one built on this
//! machine (`SPELAION_DEV_PLUGIN_ORIENTDB`). The tunnel test also needs `SPELAION_TEST_SSH`.
//! Without them the tests are skipped, which does not count as tested.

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
    let Ok(addr) = std::env::var("SPELAION_TEST_ORIENTDB") else {
        eprintln!("SPELAION_TEST_ORIENTDB not set: test skipped");
        return None;
    };
    if std::env::var_os("SPELAION_DEV_PLUGIN_ORIENTDB").is_none() {
        eprintln!(
            "SPELAION_DEV_PLUGIN_ORIENTDB not set: the plugin is not pinned yet, test skipped"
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
        "schema_version = 1\nengine = \"orientdb\"\nhost = \"{host}\"\nport = {port}\ndatabase = \"spelaion\"\nuser = \"admin\"\npassword = {{ secret = \"cmd:echo spelaion\" }}\n{extra}\n[tls]\nmode = \"disable\"\n"
    )
}

/// A connection straight to the test server.
async fn direct(label: &str) -> Option<(Workspace, OpenConnection)> {
    let (host, port) = server()?;
    let ws = Workspace::new(label);
    ws.write(
        ".spelaion/connections/graph.toml",
        &connection(&host, port, ""),
    );
    let open = ws.open("graph").await;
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

/// A script is split by the core: a `;` in a string, in JSON content and inside a block stays in
/// its statement, and each statement runs in the connection's database.
#[tokio::test]
async fn a_script_runs_statement_by_statement() {
    let Some((_ws, open)) = direct("orientdb-script").await else {
        return;
    };
    let script = "DROP CLASS CoreKnows IF EXISTS UNSAFE;\n\
                  DROP CLASS CorePerson IF EXISTS UNSAFE;\n\
                  /* The demo's graph; two people. */\n\
                  CREATE CLASS CorePerson EXTENDS V;\n\
                  CREATE CLASS CoreKnows EXTENDS E;\n\
                  CREATE VERTEX CorePerson CONTENT {\"name\": \"Ana; María\", \"tags\": [\"a;b\"]};\n\
                  IF (1 = 1) { CREATE VERTEX CorePerson SET name = 'Luis'; CREATE EDGE CoreKnows FROM (SELECT FROM CorePerson WHERE name = 'Ana; María') TO (SELECT FROM CorePerson WHERE name = 'Luis') SET since = 2020; };\n\
                  SELECT name, out('CoreKnows').name AS knows FROM CorePerson WHERE name LIKE 'Ana%';\n\
                  SELECT count(*) AS n FROM CorePerson\n";
    let ran = run(&open, script).await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    let pair = ran.results[ran.results.len() - 2];
    assert_eq!(
        cell(&open, pair, 0, column(&open, pair, "name")),
        "Ana; María"
    );
    assert_eq!(
        cell(&open, pair, 0, column(&open, pair, "knows")),
        "[\"Luis\"]"
    );
    let count = *ran.results.last().unwrap();
    assert_eq!(cell(&open, count, 0, 0), "2");
    assert_eq!(
        spelaion_core::active_schema(&open.session).await,
        Ok(Some("spelaion".into()))
    );
    run(
        &open,
        "DROP CLASS CoreKnows UNSAFE; DROP CLASS CorePerson UNSAFE",
    )
    .await;
    open.close().await;
}

/// The server's error stops the script at its statement, and the session goes on. A `BEGIN`
/// on its own is refused before it is sent: a transaction cannot span two requests.
#[tokio::test]
async fn an_error_stops_at_its_statement_and_begin_is_never_sent() {
    let Some((_ws, open)) = direct("orientdb-error").await else {
        return;
    };
    let ran = run(
        &open,
        "SELECT 1 AS one;\nSELECT FROM CoreNoSuchClass;\nSELECT 3 AS three",
    )
    .await;
    assert_eq!(ran.results.len(), 1, "{ran:?}");
    let (index, message) = ran.errors.first().expect("an error").clone();
    assert_eq!(index, 1);
    assert!(message.contains("Class not found"), "{message}");

    let ran = run(&open, "BEGIN;\nSELECT 'after' AS s").await;
    let (index, message) = ran.errors.first().expect("refused").clone();
    assert_eq!(index, 0);
    assert!(
        message.contains("a transaction cannot span statements"),
        "{message}"
    );
    assert!(ran.results.is_empty(), "{ran:?}");

    let ran = run(&open, "SELECT 'still here' AS s").await;
    assert_eq!(cell(&open, ran.results[0], 0, 0), "still here");
    open.close().await;
}

/// The explorer lists the database's classes by what they extend; opening one runs the
/// dialect's bounded statement.
#[tokio::test]
async fn the_explorer_browses_classes() {
    let Some((_ws, open)) = direct("orientdb-explorer").await else {
        return;
    };
    let setup = run(
        &open,
        "DROP CLASS CoreLink IF EXISTS UNSAFE;\n\
         DROP CLASS CoreNode IF EXISTS UNSAFE;\n\
         DROP CLASS CoreNote IF EXISTS UNSAFE;\n\
         CREATE CLASS CoreNode EXTENDS V;\n\
         CREATE CLASS CoreLink EXTENDS E;\n\
         CREATE CLASS CoreNote;\n\
         CREATE VERTEX CoreNode SET n = 1;\n\
         CREATE VERTEX CoreNode SET n = 2;\n\
         CREATE EDGE CoreLink FROM (SELECT FROM CoreNode WHERE n = 1) TO (SELECT FROM CoreNode WHERE n = 2);\n\
         INSERT INTO CoreNote SET text = 'hi'",
    )
    .await;
    assert!(setup.errors.is_empty(), "{:?}", setup.errors);
    let connection = open.session.connection();
    let schemas = connection.list_schemas().await.unwrap();
    assert!(
        schemas.iter().any(|s| s.name == "spelaion" && !s.system),
        "{schemas:?}"
    );
    let objects = connection.list_objects("spelaion").await.unwrap();
    assert!(objects.iter().all(|o| o.name != "OUser"), "{objects:?}");
    let dialect = spelaion_dialect::for_engine("orientdb").unwrap();
    for (name, kind) in [
        ("CoreNode", ObjectKind::NodeLabel),
        ("CoreLink", ObjectKind::RelationshipType),
        ("CoreNote", ObjectKind::Collection),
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
        assert_eq!(cell(&open, first, 0, column(&open, first, "@class")), name);
    }
    run(
        &open,
        "DROP CLASS CoreLink UNSAFE; DROP CLASS CoreNode UNSAFE; DROP CLASS CoreNote UNSAFE",
    )
    .await;
    open.close().await;
}

#[test]
fn the_guard_asks_before_what_orientdb_would_lose() {
    let dialect = spelaion_dialect::for_engine("orientdb").expect("OrientDB's SQL");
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
    assert_eq!(risk("DELETE VERTEX Person", &plain), [Risk::DeleteAll]);
    assert_eq!(
        risk("TRUNCATE CLASS Person UNSAFE", &plain),
        [Risk::DeleteAll]
    );
    assert_eq!(risk("UPDATE Person SET age = 1", &plain), [Risk::UpdateAll]);
    assert_eq!(risk("DROP CLASS Person UNSAFE", &plain), [Risk::Drop]);
    // What a block runs is what it is.
    assert_eq!(
        risk("IF (1 = 1) { SELECT 1; DROP CLASS Person; }", &plain),
        [Risk::Drop]
    );
    // A write, a read and a security change ask nothing by default…
    for quiet in [
        "INSERT INTO Person SET name = 'Bob'",
        "SELECT FROM Person",
        "GRANT READ ON database.class.Person TO reader",
        "DELETE FROM Person WHERE name = 'Bob'",
    ] {
        assert!(risk(quiet, &plain).is_empty(), "{quiet}");
    }
    // …and on Production a write and what the core cannot tell ask, never a read.
    for asks in [
        "CREATE VERTEX Person SET name = 'Bob'",
        "UPDATE #12:0 SET age = 1",
        "GRANT READ ON database.class.Person TO reader",
    ] {
        assert_eq!(risk(asks, &production), [Risk::DataChange], "{asks}");
    }
    for read in [
        "SELECT FROM Person",
        "MATCH {class: Person, as: p} RETURN p",
        "TRAVERSE out() FROM #12:0",
    ] {
        assert!(risk(read, &production).is_empty(), "{read}");
    }
}

#[test]
fn orientdb_has_no_read_only_mode_nor_agents_yet() {
    let ws = Workspace::new("orientdb-no-barrier");
    ws.write(
        ".spelaion/connections/ro.toml",
        &connection("db", 2480, "read_only = true\n"),
    );
    let problems: Vec<String> = ws.config().problems.iter().map(|p| p.to_string()).collect();
    assert!(
        problems
            .iter()
            .any(|p| p.contains("OrientDB has no read-only mode")),
        "{problems:?}"
    );

    let ws = Workspace::new("orientdb-no-agents");
    ws.write(
        ".spelaion/connections/graph.toml",
        &connection("db", 2480, "\n[mcp]\nexposed = true\nwrites = \"allow\"\n"),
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
async fn orientdb_through_two_bastions() {
    if server().is_none() {
        return;
    }
    let Ok(addr) = std::env::var("SPELAION_TEST_SSH") else {
        eprintln!("SPELAION_TEST_SSH not set: test skipped");
        return;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let ws = Workspace::new("orientdb-tunnel");
    let identity = toml_path(&keys().join("id_ed25519"));
    ws.write(
        ".spelaion/tunnels/bastions.toml",
        &format!(
            "schema_version = 1\n\n[[hops]]\nhost = \"{host}\"\nport = {port}\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n\n[[hops]]\nhost = \"bastion2\"\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n"
        ),
    );
    ws.write(
        ".spelaion/connections/graph.toml",
        &connection("orientdb", 2480, "tunnel = \"bastions\"\n"),
    );
    let open = ws.open("graph").await;
    let ran = run(&open, "SELECT 'behind two bastions' AS s").await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    assert_eq!(cell(&open, ran.results[0], 0, 0), "behind two bastions");
    let objects = open
        .session
        .connection()
        .list_objects("spelaion")
        .await
        .unwrap();
    assert!(objects.iter().any(|o| o.name == "V"), "{objects:?}");
    open.close().await;
}
