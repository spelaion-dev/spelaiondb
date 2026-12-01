//! CouchDB, served only by its plugin, through the core (ADR-056, SDB-333): a script of HTTP
//! requests is split by the core (a JSON body whole, its strings and braces kept) and each request
//! is read by the core and sent as the request it read; a path that could leave the server is
//! refused with its place and never sent; an error stops at its request; the guard reads
//! CouchDB's own routes; the explorer's databases, design documents and views open with a bounded
//! request; there is no read-only mode nor agents; and connections go through the two SSH
//! bastions, opened by the core (a plugin opens no tunnel).
//!
//! A test binary of its own, run with the search engines and Firestore's emulator in their
//! memory-bounded phase (`testing/docker`'s `documents` profile). It needs `SPELAION_TEST_COUCHDB`
//! (127.0.0.1:15984, administrator `spelaion`, password `spelaion`) and the plugin, which is not
//! pinned yet: one built on this machine (`SPELAION_DEV_PLUGIN_COUCHDB`). The tunnel test also
//! needs `SPELAION_TEST_SSH`. Without them the tests are skipped, which does not count as tested.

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
    let Ok(addr) = std::env::var("SPELAION_TEST_COUCHDB") else {
        eprintln!("SPELAION_TEST_COUCHDB not set: test skipped");
        return None;
    };
    if std::env::var_os("SPELAION_DEV_PLUGIN_COUCHDB").is_none() {
        eprintln!(
            "SPELAION_DEV_PLUGIN_COUCHDB not set: the plugin is not pinned yet, test skipped"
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
        "schema_version = 1\nengine = \"couchdb\"\nhost = \"{host}\"\nport = {port}\nuser = \"spelaion\"\npassword = {{ secret = \"cmd:echo spelaion\" }}\n{extra}\n[tls]\nmode = \"disable\"\n"
    )
}

/// A connection straight to the test server.
async fn direct(label: &str) -> Option<(Workspace, OpenConnection)> {
    let (host, port) = server()?;
    let ws = Workspace::new(label);
    ws.write(
        ".spelaion/connections/docs.toml",
        &connection(&host, port, ""),
    );
    let open = ws.open("docs").await;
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

/// The number of rows of a stored result.
fn rows(open: &OpenConnection, result: ResultId) -> usize {
    let stored = open.session.results().get(result).unwrap();
    let stored = stored.read().unwrap();
    stored.rows()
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

/// A database with two people, a design document with a view, and a Mango index, written by
/// a script the core reads.
fn people(database: &str) -> String {
    format!(
        "# {database}: two people, a view and an index.\n\
         PUT /{database}\n\
         POST /{database}/_bulk_docs\n\
         {{\"docs\": [\n  {{\"_id\": \"alice\", \"name\": \"Alice; María\", \"age\": 30}},\n  {{\"_id\": \"bob\", \"name\": \"Bob {{x}}\", \"age\": 41}}\n]}}\n\
         PUT /{database}/_design/people\n\
         {{\"views\": {{\"by_name\": {{\"map\": \"function (doc) {{ if (doc.name) emit(doc.name, doc.age); }}\"}}}}}}\n\
         POST /{database}/_index\n\
         {{\"index\": {{\"fields\": [\"age\"]}}, \"ddoc\": \"by_age\", \"type\": \"json\"}}\n"
    )
}

/// Deletes `database` if a run before left it.
async fn drop_database(open: &OpenConnection, database: &str) {
    run(open, &format!("DELETE /{database}")).await;
}

/// A script is split by the core: a JSON body stays whole with its `;`, braces and quotes, a
/// `#` line is a comment, and each request runs as the core read it.
#[tokio::test]
async fn a_script_runs_request_by_request() {
    let Some((_ws, open)) = direct("couchdb-script").await else {
        return;
    };
    drop_database(&open, "core_script").await;
    let script = format!(
        "{}\nPOST /core_script/_find\n{{\"selector\": {{\"age\": {{\"$gt\": 35}}}}, \"fields\": [\"_id\", \"name\", \"age\"]}}\n\
         GET /core_script/_design/people/_view/by_name?limit=10\n",
        people("core_script")
    );
    let ran = run(&open, &script).await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    assert_eq!(ran.finished, 6, "{ran:?}");
    let found = ran.results[ran.results.len() - 2];
    assert_eq!(rows(&open, found), 1);
    assert_eq!(cell(&open, found, 0, column(&open, found, "_id")), "bob");
    assert_eq!(
        cell(&open, found, 0, column(&open, found, "name")),
        "Bob {x}"
    );
    assert_eq!(cell(&open, found, 0, column(&open, found, "age")), "41");
    let view = *ran.results.last().unwrap();
    assert_eq!(rows(&open, view), 2);
    assert_eq!(
        cell(&open, view, 0, column(&open, view, "key")),
        "Alice; María"
    );
    drop_database(&open, "core_script").await;
    open.close().await;
}

/// The server's error stops the script at its request, and the session goes on. A path that
/// could leave the server is refused before it is sent.
#[tokio::test]
async fn an_error_stops_at_its_request_and_no_request_leaves_the_server() {
    let Some((_ws, open)) = direct("couchdb-error").await else {
        return;
    };
    let ran = run(&open, "GET /\nGET /core_no_such_database\nGET /_up").await;
    assert_eq!(ran.results.len(), 1, "{ran:?}");
    let (index, message) = ran.errors.first().expect("an error").clone();
    assert_eq!(index, 1);
    assert!(message.contains("not_found"), "{message}");

    for elsewhere in [
        "GET https://elsewhere.invalid/x",
        "GET //elsewhere.invalid/x",
        "GET /core/../_node/_local/_config",
        "GET /%2e%2e/_config",
    ] {
        let ran = run(&open, &format!("GET /_up\n{elsewhere}\nGET /_up")).await;
        let (index, _) = ran.errors.first().expect("refused").clone();
        assert_eq!(index, 1, "{elsewhere}");
        assert_eq!(ran.results.len(), 1, "{elsewhere}: {ran:?}");
    }

    let ran = run(&open, "GET /").await;
    assert_eq!(
        cell(
            &open,
            ran.results[0],
            0,
            column(&open, ran.results[0], "couchdb")
        ),
        "Welcome"
    );
    open.close().await;
}

/// The explorer lists the server's databases, and in one its documents, design documents and
/// views; opening each runs the dialect's bounded request.
#[tokio::test]
async fn the_explorer_browses_databases_design_documents_and_views() {
    let Some((_ws, open)) = direct("couchdb-explorer").await else {
        return;
    };
    drop_database(&open, "core_explorer").await;
    let setup = run(&open, &people("core_explorer")).await;
    assert!(setup.errors.is_empty(), "{:?}", setup.errors);
    let connection = open.session.connection();
    let schemas = connection.list_schemas().await.unwrap();
    assert!(
        schemas
            .iter()
            .any(|s| s.name == "core_explorer" && !s.system),
        "{schemas:?}"
    );
    assert!(schemas.iter().any(|s| s.name == "_users" && s.system));
    let objects = connection.list_objects("core_explorer").await.unwrap();
    assert!(objects.iter().all(|o| o.kind == ObjectKind::Collection));
    let dialect = spelaion_dialect::for_engine("couchdb").unwrap();
    for (name, expected_rows, first_column) in [
        // Mango leaves design documents out.
        ("_all_docs", 2, "_id"),
        ("_design/people", 1, "_id"),
        ("_design/people/_view/by_name", 2, "id"),
    ] {
        let object = objects
            .iter()
            .find(|o| o.name == name)
            .unwrap_or_else(|| panic!("{name} not listed: {objects:?}"));
        let statement = dialect.browse_statement(object).expect("a request");
        let ran = run(&open, &statement).await;
        assert!(ran.errors.is_empty(), "{statement}: {:?}", ran.errors);
        let result = ran.results[0];
        assert_eq!(rows(&open, result), expected_rows, "{statement}");
        assert_eq!(column(&open, result, first_column), 0, "{statement}");
    }
    // The Mango index is listed, without views to open.
    assert!(objects.iter().any(|o| o.name == "_design/by_age"));
    assert!(
        !objects
            .iter()
            .any(|o| o.name.starts_with("_design/by_age/"))
    );
    drop_database(&open, "core_explorer").await;
    open.close().await;
}

#[test]
fn the_guard_asks_before_what_couchdb_would_lose() {
    let dialect = spelaion_dialect::for_engine("couchdb").expect("CouchDB's requests");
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
    for drop in [
        "DELETE /orders",
        "DELETE /orders/_design/app?rev=1-a",
        "POST /orders/_purge\n{\"alice\": [\"1-a\"]}",
    ] {
        assert_eq!(risk(drop, &plain), [Risk::Drop], "{drop}");
    }
    // A write and what the core cannot tell ask nothing by default…
    for quiet in [
        "PUT /orders/alice\n{\"name\": \"Alice\"}",
        "DELETE /orders/alice?rev=1-a",
        "PUT /_node/_local/_config/log/level\n\"debug\"",
        "POST /orders/_find\n{\"selector\": {}}",
    ] {
        assert!(risk(quiet, &plain).is_empty(), "{quiet}");
    }
    // …and on Production a write and what the core cannot tell ask, never a read.
    for asks in [
        "POST /orders/_bulk_docs\n{\"docs\": []}",
        "DELETE /orders/alice?rev=1-a",
        "PUT /_node/_local/_config/log/level\n\"debug\"",
        "GET /orders/_design/app/_show/page/alice",
        "PUT /orders/_security\n{}",
    ] {
        assert_eq!(risk(asks, &production), [Risk::DataChange], "{asks}");
    }
    for read in [
        "GET /orders/_all_docs?limit=10",
        "POST /orders/_find\n{\"selector\": {\"script\": 1}}",
        "POST /orders/_design/app/_view/by_name\n{\"keys\": [\"a\"]}",
        "HEAD /orders/alice",
    ] {
        assert!(risk(read, &production).is_empty(), "{read}");
    }
}

#[test]
fn couchdb_has_no_read_only_mode_nor_agents_yet() {
    let ws = Workspace::new("couchdb-no-barrier");
    ws.write(
        ".spelaion/connections/ro.toml",
        &connection("db", 5984, "read_only = true\n"),
    );
    let problems: Vec<String> = ws.config().problems.iter().map(|p| p.to_string()).collect();
    assert!(
        problems
            .iter()
            .any(|p| p.contains("CouchDB has no read-only mode")),
        "{problems:?}"
    );

    let ws = Workspace::new("couchdb-no-agents");
    ws.write(
        ".spelaion/connections/docs.toml",
        &connection("db", 5984, "\n[mcp]\nexposed = true\nwrites = \"allow\"\n"),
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
async fn couchdb_through_two_bastions() {
    if server().is_none() {
        return;
    }
    let Ok(addr) = std::env::var("SPELAION_TEST_SSH") else {
        eprintln!("SPELAION_TEST_SSH not set: test skipped");
        return;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let ws = Workspace::new("couchdb-tunnel");
    let identity = toml_path(&keys().join("id_ed25519"));
    ws.write(
        ".spelaion/tunnels/bastions.toml",
        &format!(
            "schema_version = 1\n\n[[hops]]\nhost = \"{host}\"\nport = {port}\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n\n[[hops]]\nhost = \"bastion2\"\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n"
        ),
    );
    ws.write(
        ".spelaion/connections/docs.toml",
        &connection("couchdb", 5984, "tunnel = \"bastions\"\n"),
    );
    let open = ws.open("docs").await;
    let ran = run(&open, "GET /").await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    assert_eq!(
        cell(
            &open,
            ran.results[0],
            0,
            column(&open, ran.results[0], "couchdb")
        ),
        "Welcome"
    );
    let schemas = open.session.connection().list_schemas().await.unwrap();
    assert!(schemas.iter().any(|s| s.name == "_users"), "{schemas:?}");
    open.close().await;
}
