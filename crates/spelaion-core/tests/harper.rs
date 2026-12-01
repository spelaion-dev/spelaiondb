//! Harper, served only by its plugin, through the core (ADR-056, ADR-096, SDB-335): a script of
//! Harper's SQL is split by the core (`;` in strings, names and comments kept, the comments
//! before a statement left out of it) and each statement sent as it is written, one per request;
//! what Harper would misread (a line break after the first word, a comment in a backtick name)
//! is refused with its place and never sent; an error stops at its statement; the guard reads
//! Harper's four statements; the explorer's databases and tables open with a bounded statement;
//! there is no read-only mode nor agents; and connections go through the two SSH bastions,
//! opened by the core (a plugin opens no tunnel).
//!
//! A test binary of its own, run with the warehouses' memory-bounded phase (`testing/docker`'s
//! `warehouse` profile). It needs `SPELAION_TEST_HARPER` (127.0.0.1:19925, user `admin`, password
//! `spelaion`) and, until the plugin is pinned, one built on this machine
//! (`SPELAION_DEV_PLUGIN_HARPER`). The tunnel test also needs `SPELAION_TEST_SSH`. Without them
//! the tests are skipped, which does not count as tested.
//!
//! Harper's SQL cannot create a database or a table: each test makes its own through the
//! operations API ([`op`]), in a database of its own, dropped when it ends.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt;
use serde_json::{Value, json};
use spelaion_config::{
    ConnectionId, Resolver, Safeguards, Source, SystemBackend, TrustStore, load,
};
use spelaion_core::{
    AgentView, CoreEvent, Engines, OpenConnection, OpenOptions, ResultId, ResultStore, Risk,
    TunnelPool, agent_view, open_connection, script_risks,
};
use spelaion_driver_api::{ObjectKind, Secret, Value as Cell};
use spelaion_ssh::KnownHosts;

fn server() -> Option<(String, u16)> {
    let Ok(addr) = std::env::var("SPELAION_TEST_HARPER") else {
        eprintln!("SPELAION_TEST_HARPER not set: test skipped");
        return None;
    };
    if std::env::var_os("SPELAION_DEV_PLUGIN_HARPER").is_none() {
        eprintln!("SPELAION_DEV_PLUGIN_HARPER not set: the plugin is not pinned yet, test skipped");
        return None;
    }
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    Some((host.to_string(), port.parse().expect("a port")))
}

/// One operation sent straight to the test server (as `admin`), for what SQL cannot do: its
/// answer, or a panic.
fn op(body: Value) -> Value {
    let (host, port) = server().expect("the test server");
    let mut stream = std::net::TcpStream::connect((host.as_str(), port)).expect("connects");
    let body = body.to_string();
    write!(
        stream,
        "POST / HTTP/1.1\r\nHost: {host}:{port}\r\nAuthorization: Basic YWRtaW46c3BlbGFpb24=\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    let (head, rest) = answer.split_once("\r\n\r\n").expect("an HTTP answer");
    assert!(head.starts_with("HTTP/1.1 200"), "{body}: {answer}");
    let text = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        let mut out = String::new();
        let mut lines = rest.split("\r\n");
        while let Some(size) = lines.next() {
            if usize::from_str_radix(size.trim(), 16).unwrap_or(0) == 0 {
                break;
            }
            out.push_str(lines.next().unwrap_or(""));
        }
        out
    } else {
        rest.to_string()
    };
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

/// A database of this test's own, made anew, with its tables keyed by `id`.
fn database(test: &str, tables: &[&str]) -> String {
    let db = format!("core{}_{test}", std::process::id());
    if op(json!({ "operation": "describe_all" }))
        .get(&db)
        .is_some()
    {
        op(json!({ "operation": "drop_database", "database": db }));
    }
    op(json!({ "operation": "create_database", "database": db }));
    for table in tables {
        op(
            json!({ "operation": "create_table", "database": db, "table": table, "primary_key": "id" }),
        );
    }
    db
}

fn drop_database(db: &str) {
    op(json!({ "operation": "drop_database", "database": db }));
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
        "schema_version = 1\nengine = \"harper\"\nhost = \"{host}\"\nport = {port}\nuser = \"admin\"\npassword = {{ secret = \"cmd:echo spelaion\" }}\n{extra}\n[tls]\nmode = \"disable\"\n"
    )
}

/// A connection straight to the test server.
async fn direct(label: &str) -> Option<(Workspace, OpenConnection)> {
    let (host, port) = server()?;
    let ws = Workspace::new(label);
    ws.write(
        ".spelaion/connections/records.toml",
        &connection(&host, port, ""),
    );
    let open = ws.open("records").await;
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
        .map_or_else(|| "NULL".into(), |v: Cell| v.to_string())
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

/// A script is split by the core: a `;` in a string, a name or a comment stays in its
/// statement, the comments before a statement are left out of it, and each statement is sent
/// as it is written.
#[tokio::test]
async fn a_script_runs_statement_by_statement() {
    let Some((_ws, open)) = direct("harper-script").await else {
        return;
    };
    let db = database("script", &["dog"]);
    let script = format!(
        "-- Two dogs; one named with a `;`.\n\
         INSERT INTO {db}.dog (id, name) VALUES (1, 'Ana; María');\n\
         /* The second; */ INSERT INTO {db}.dog (id, name) VALUES (2, 'Luis \\'L;\\'');\n\
         UPDATE {db}.dog SET [the;flag] = true WHERE name = 'Ana; María';\n\
         SELECT id, name, [the;flag] FROM {db}.dog ORDER BY id;\n\
         SELECT COUNT(*) AS n FROM {db}.dog\n"
    );
    let ran = run(&open, &script).await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    assert_eq!(ran.finished, 5);
    let pair = ran.results[ran.results.len() - 2];
    assert_eq!(
        cell(&open, pair, 0, column(&open, pair, "name")),
        "Ana; María"
    );
    assert_eq!(
        cell(&open, pair, 0, column(&open, pair, "the;flag")),
        "true"
    );
    assert_eq!(
        cell(&open, pair, 1, column(&open, pair, "name")),
        "Luis 'L;'"
    );
    let count = *ran.results.last().unwrap();
    assert_eq!(cell(&open, count, 0, 0), "2");
    drop_database(&db);
    open.close().await;
}

/// The server's error stops the script at its statement, and the session goes on. What Harper
/// would misread is refused before it is sent, with why.
#[tokio::test]
async fn an_error_stops_at_its_statement_and_what_harper_misreads_is_never_sent() {
    let Some((_ws, open)) = direct("harper-error").await else {
        return;
    };
    let db = database("error", &["t"]);
    let ran = run(
        &open,
        &format!("SELECT 1 AS one;\nSELECT * FROM {db}.nowhere;\nSELECT 3 AS three"),
    )
    .await;
    assert_eq!(ran.results.len(), 1, "{ran:?}");
    let (index, message) = ran.errors.first().expect("an error").clone();
    assert_eq!(index, 1);
    assert!(message.contains("does not exist"), "{message}");

    for (refused, says) in [
        (
            format!("INSERT\nINTO {db}.t (id) VALUES (1)"),
            "write a space right after the first word",
        ),
        (
            format!("INSERT INTO {db}.t (id, `a--b`) VALUES (2, 1)"),
            "cannot be written in Harper's SQL",
        ),
    ] {
        let ran = run(&open, &format!("{refused};\nSELECT 'after' AS s")).await;
        let (index, message) = ran.errors.first().expect("refused").clone();
        assert_eq!(index, 0, "{refused}");
        assert!(message.contains(says), "{message}");
        assert!(ran.results.is_empty(), "{ran:?}");
    }
    // Nothing of them reached the server.
    let ran = run(&open, &format!("SELECT COUNT(*) AS n FROM {db}.t")).await;
    assert_eq!(cell(&open, ran.results[0], 0, 0), "0");
    drop_database(&db);
    open.close().await;
}

/// The explorer lists Harper's databases and their tables; opening one runs the dialect's
/// bounded statement; a table whose name cannot be written has none.
#[tokio::test]
async fn the_explorer_browses_databases_and_tables() {
    let Some((_ws, open)) = direct("harper-explorer").await else {
        return;
    };
    let db = database("explorer", &["dog", "we'ird"]);
    op(
        json!({ "operation": "insert", "database": db, "table": "dog", "records": [
        { "id": 1, "name": "Penny" }, { "id": 2, "name": "Kato" }
    ] }),
    );
    let connection = open.session.connection();
    let schemas = connection.list_schemas().await.unwrap();
    assert!(
        schemas.iter().any(|s| s.name == db && !s.system),
        "{schemas:?}"
    );
    let objects = connection.list_objects(&db).await.unwrap();
    let dialect = spelaion_dialect::for_engine("harper").unwrap();
    let dog = objects
        .iter()
        .find(|o| o.name == "dog" && o.kind == ObjectKind::Table)
        .unwrap_or_else(|| panic!("dog not listed: {objects:?}"));
    let statement = dialect.browse_statement(dog).expect("a statement");
    assert!(statement.ends_with("LIMIT 200"), "{statement}");
    let ran = run(&open, &statement).await;
    assert!(ran.errors.is_empty(), "{statement}: {:?}", ran.errors);
    let first = ran.results[0];
    let mut names = [
        cell(&open, first, 0, column(&open, first, "name")),
        cell(&open, first, 1, column(&open, first, "name")),
    ];
    names.sort();
    assert_eq!(names, ["Kato", "Penny"]);
    let weird = objects
        .iter()
        .find(|o| o.name == "we'ird")
        .unwrap_or_else(|| panic!("we'ird not listed: {objects:?}"));
    assert_eq!(dialect.browse_statement(weird), None);
    let table = connection.describe_table(&db, "dog").await.unwrap();
    assert_eq!(table.primary_key, ["id"]);
    assert_eq!(table.columns[0].name, "id");
    drop_database(&db);
    open.close().await;
}

#[test]
fn the_guard_asks_before_what_harper_would_lose() {
    let dialect = spelaion_dialect::for_engine("harper").expect("Harper's SQL");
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
    assert_eq!(risk("DELETE FROM dev.dog", &plain), [Risk::DeleteAll]);
    assert_eq!(
        risk("UPDATE dev.dog SET age = 1", &plain),
        [Risk::UpdateAll]
    );
    for quiet in [
        "INSERT INTO dev.dog (id) VALUES (1)",
        "SELECT * FROM dev.dog",
        "DELETE FROM dev.dog WHERE id = 1",
    ] {
        assert!(risk(quiet, &plain).is_empty(), "{quiet}");
    }
    for asks in [
        "INSERT INTO dev.dog (id) VALUES (1)",
        "UPDATE dev.dog SET age = 1 WHERE id = 1",
    ] {
        assert_eq!(risk(asks, &production), [Risk::DataChange], "{asks}");
    }
    for read in ["SELECT * FROM dev.dog", "select count(*) from dev.dog"] {
        assert!(risk(read, &production).is_empty(), "{read}");
    }
}

#[test]
fn harper_has_no_read_only_mode_nor_agents_yet() {
    let ws = Workspace::new("harper-no-barrier");
    ws.write(
        ".spelaion/connections/ro.toml",
        &connection("db", 9925, "read_only = true\n"),
    );
    let problems: Vec<String> = ws.config().problems.iter().map(|p| p.to_string()).collect();
    assert!(
        problems
            .iter()
            .any(|p| p.contains("Harper has no read-only mode")),
        "{problems:?}"
    );

    let ws = Workspace::new("harper-no-agents");
    ws.write(
        ".spelaion/connections/records.toml",
        &connection("db", 9925, "\n[mcp]\nexposed = true\nwrites = \"allow\"\n"),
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
async fn harper_through_two_bastions() {
    if server().is_none() {
        return;
    }
    let Ok(addr) = std::env::var("SPELAION_TEST_SSH") else {
        eprintln!("SPELAION_TEST_SSH not set: test skipped");
        return;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let ws = Workspace::new("harper-tunnel");
    let identity = toml_path(&keys().join("id_ed25519"));
    ws.write(
        ".spelaion/tunnels/bastions.toml",
        &format!(
            "schema_version = 1\n\n[[hops]]\nhost = \"{host}\"\nport = {port}\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n\n[[hops]]\nhost = \"bastion2\"\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n"
        ),
    );
    ws.write(
        ".spelaion/connections/records.toml",
        &connection("harper", 9925, "tunnel = \"bastions\"\n"),
    );
    let open = ws.open("records").await;
    let ran = run(&open, "SELECT 'behind two bastions' AS s").await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    assert_eq!(cell(&open, ran.results[0], 0, 0), "behind two bastions");
    open.session.connection().list_schemas().await.unwrap();
    open.close().await;
}
