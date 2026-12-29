//! Google Cloud Firestore, served only by its plugin, through the core (SDB-336): what is typed
//! is read by the core's Firestore language and sent as the request it checked (ADR-056), a
//! statement the core cannot read is refused before anything is sent, the explorer lists the
//! root collections and opens one as a bounded query, results are stored rows, a write changes
//! the one document it names and asks where a data change is confirmed, there is no
//! read-only mode nor agents, and the credential rules of ADR-095 hold: an emulator gets none,
//! Google's own host is fixed by the core.
//!
//! They need `SPELAION_TEST_FIRESTORE` (`testing/docker`'s `firestore`, Google's emulator on
//! 127.0.0.1:18085, in CI's search and document phase) and the plugin: the pinned build
//! (`spelaion-fetch-plugins`) or one built on this machine (`SPELAION_DEV_PLUGIN_FIRESTORE`).
//! Without them the tests that need a server are skipped, which does not count as tested. Each
//! test uses a project of its own, which the emulator keeps apart.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;

use futures_util::StreamExt;
use spelaion_config::{
    ConnectionId, Engine, Resolver, Safeguards, Source, SystemBackend, TrustStore, load,
};
use spelaion_core::{
    AgentRules, AgentView, CoreEvent, Engines, OpenConnection, OpenOptions, ResultId, ResultStore,
    Risk, TunnelPool, agent_view, open_connection, script_risks,
};
use spelaion_driver_api::{ObjectKind, Secret, TlsMode, Value};
use spelaion_ssh::KnownHosts;

/// The emulator's address, when the core also has the plugin; why not, otherwise.
fn server() -> Option<(String, u16)> {
    let Ok(addr) = std::env::var("SPELAION_TEST_FIRESTORE") else {
        eprintln!("SPELAION_TEST_FIRESTORE not set: test skipped");
        return None;
    };
    let engines = Engines::builtin();
    if engines.get(Engine::Firestore).is_none() || engines.plugin_unavailable("firestore") {
        eprintln!(
            "the Firestore plugin is neither pinned nor pointed at ({}): test skipped",
            spelaion_core::plugins::dev_plugin_variable("firestore")
        );
        return None;
    }
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    Some((host.to_string(), port.parse().expect("a port")))
}

/// One plain HTTP request to the emulator, as its administrator; its status.
fn http(host: &str, port: u16, method: &str, path: &str, body: &str) -> u16 {
    let mut stream = std::net::TcpStream::connect((host, port)).expect("the emulator answers");
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer owner\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    // The emulator may keep the connection open whatever the request says: only the status
    // line is read.
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .unwrap();
    let mut answer = Vec::new();
    let mut byte = [0u8; 1];
    while !answer.ends_with(b"\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => answer.push(byte[0]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&answer)
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

/// Empties `project`'s database and writes `documents` (path, REST fields) to it.
fn seed(host: &str, port: u16, project: &str, documents: &[(&str, &str)]) {
    let status = http(
        host,
        port,
        "DELETE",
        &format!("/emulator/v1/projects/{project}/databases/(default)/documents"),
        "",
    );
    assert_eq!(status, 200, "the emulator did not empty {project}");
    let database = format!("projects/{project}/databases/(default)");
    let writes: Vec<String> = documents
        .iter()
        .map(|(path, fields)| {
            format!(r#"{{"update":{{"name":"{database}/documents/{path}","fields":{fields}}}}}"#)
        })
        .collect();
    let status = http(
        host,
        port,
        "POST",
        &format!("/v1/{database}/documents:commit"),
        &format!(r#"{{"writes":[{}]}}"#, writes.join(",")),
    );
    assert_eq!(status, 200, "the emulator did not take the documents");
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

    fn problems(&self) -> Vec<String> {
        self.config()
            .problems
            .iter()
            .map(|p| p.to_string())
            .collect()
    }

    fn resolved(&self, id: &str) -> spelaion_config::ResolvedConnection {
        let config = self.config();
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let mut trust = TrustStore::load(&self.base.join("user")).unwrap();
        trust.trust(&config).unwrap();
        Resolver::new(&config, &trust, &SystemBackend)
            .resolve(&ConnectionId {
                source: Source::Workspace,
                path: id.into(),
            })
            .expect("resolving")
    }

    async fn open(&self, id: &str) -> OpenConnection {
        open_connection(
            self.resolved(id),
            &Engines::builtin(),
            OpenOptions {
                tunnels: Arc::new(TunnelPool::new()),
                known_hosts: KnownHosts {
                    team_files: Vec::new(),
                    user_file: None,
                    app_file: self.base.join("user/known_hosts"),
                },
                interaction: Arc::new(NoQuestions),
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

struct NoQuestions;

#[async_trait::async_trait]
impl spelaion_ssh::Interaction for NoQuestions {
    async fn confirm_unknown_host(&self, _host: &spelaion_ssh::HostInfo) -> bool {
        false
    }
    async fn ask_secret(&self, _request: &spelaion_ssh::SecretRequest) -> Option<Secret> {
        None
    }
}

fn emulator(host: &str, port: u16, project: &str, extra: &str) -> String {
    format!(
        "schema_version = 1\nengine = \"firestore\"\nhost = \"{host}\"\nport = {port}\n\
         database = \"projects/{project}/databases/(default)\"\n{extra}"
    )
}

/// What a script did: each result, and each failed statement's index and message.
#[derive(Default, Debug)]
struct Ran {
    results: Vec<ResultId>,
    errors: Vec<(usize, String)>,
}

async fn run(open: &OpenConnection, script: &str) -> Ran {
    let mut ran = Ran::default();
    let mut events = open.session.run_script(script);
    while let Some(event) = events.next().await {
        match event {
            CoreEvent::ResultStarted { result, .. } => ran.results.push(result),
            CoreEvent::StatementFailed { index, error } => ran.errors.push((index, error.message)),
            _ => {}
        }
    }
    ran
}

/// The column names of a stored result.
fn columns(open: &OpenConnection, result: ResultId) -> Vec<String> {
    let stored = open.session.results().get(result).unwrap();
    let stored = stored.read().unwrap();
    stored
        .schema()
        .columns
        .iter()
        .map(|c| c.name.clone())
        .collect()
}

fn rows(open: &OpenConnection, result: ResultId) -> usize {
    let stored = open.session.results().get(result).unwrap();
    let stored = stored.read().unwrap();
    stored.total_rows()
}

/// The cell at `row`, `column` of a stored result, as text.
fn cell(open: &OpenConnection, result: ResultId, row: usize, column: usize) -> String {
    let stored = open.session.results().get(result).unwrap();
    let stored = stored.read().unwrap();
    stored
        .value_at(row, column)
        .map_or_else(|| "NULL".into(), |v: Value| v.to_string())
}

/// A script read by the core: each statement becomes the query it says, runs through the
/// plugin, and its documents are stored rows with typed columns.
#[tokio::test]
async fn a_script_of_queries_runs_through_the_core() {
    let Some((host, port)) = server() else {
        return;
    };
    let project = "core-script";
    seed(
        &host,
        port,
        project,
        &[
            (
                "users/alice",
                r#"{"age":{"integerValue":"30"},"name":{"stringValue":"Alice"},"city":{"stringValue":"Madrid"}}"#,
            ),
            (
                "users/bob",
                r#"{"age":{"integerValue":"15"},"name":{"stringValue":"Bob"},"city":{"stringValue":"Lisboa"}}"#,
            ),
            (
                "users/carol",
                r#"{"age":{"integerValue":"40"},"name":{"stringValue":"Carol"},"city":{"stringValue":"Madrid"}}"#,
            ),
            ("users/alice/orders/o1", r#"{"total":{"doubleValue":9.5}}"#),
        ],
    );
    let ws = Workspace::new("firestore-script");
    ws.write(
        ".spelaion/connections/fs.toml",
        &emulator(&host, port, project, ""),
    );
    let open = ws.open("fs").await;
    let ran = run(
        &open,
        "// adults in Madrid; a semicolon in a string: 'x;y'\n\
         collection(\"users\")\n  .where(\"city\", \"==\", \"Madrid\")\n  .where(\"age\", \">=\", 18)\n  .orderBy(\"age\", \"desc\")\n  .limit(10)\n\
         doc('users/alice/orders/o1'); collectionGroup(\"orders\").select(\"total\")",
    )
    .await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    assert_eq!(ran.results.len(), 3);
    let adults = ran.results[0];
    assert_eq!(columns(&open, adults), ["_id", "age", "name", "city", "…"]);
    assert_eq!(rows(&open, adults), 2);
    assert_eq!(cell(&open, adults, 0, 0), "carol");
    assert_eq!(cell(&open, adults, 0, 1), "40");
    assert_eq!(cell(&open, adults, 1, 2), "Alice");
    assert_eq!(cell(&open, ran.results[1], 0, 0), "o1");
    assert_eq!(cell(&open, ran.results[1], 0, 1), "9.5");
    // A collection group's rows are named by their path.
    assert_eq!(cell(&open, ran.results[2], 0, 0), "users/alice/orders/o1");
    open.close().await;
}

/// What the core cannot read is never sent: the statement fails with its position, the ones
/// before it ran, and the session goes on.
#[tokio::test]
async fn what_the_core_cannot_read_stops_at_its_statement() {
    let Some((host, port)) = server() else {
        return;
    };
    let project = "core-refused";
    seed(
        &host,
        port,
        project,
        &[("users/alice", r#"{"n":{"integerValue":"1"}}"#)],
    );
    let ws = Workspace::new("firestore-refused");
    ws.write(
        ".spelaion/connections/fs.toml",
        &emulator(&host, port, project, ""),
    );
    let open = ws.open("fs").await;
    let ran = run(
        &open,
        "doc(\"users/alice\"); collection(\"users\").where(\"n\", \"==\", 1).delete(); doc(\"users/alice\")",
    )
    .await;
    assert_eq!(ran.results.len(), 1, "{ran:?}");
    let (index, message) = ran.errors.first().expect("an error").clone();
    assert_eq!(index, 1);
    assert!(message.contains("delete(…) is not read"), "{message}");
    // Nothing was deleted.
    let ran = run(&open, "collection(\"users\")").await;
    assert_eq!(rows(&open, ran.results[0]), 1);
    // The server's own refusal is its error.
    let ran = run(
        &open,
        "collection(\"users\").orderBy(\"n\").offset(1).limit(1)",
    )
    .await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    open.close().await;
}

/// The explorer lists the root collections, and opening one runs a bounded query.
#[tokio::test]
async fn the_explorer_opens_a_collection_as_a_bounded_query() {
    let Some((host, port)) = server() else {
        return;
    };
    let project = "core-explorer";
    seed(
        &host,
        port,
        project,
        &[
            ("orders/o1", r#"{"total":{"integerValue":"3"}}"#),
            ("users/alice", r#"{}"#),
        ],
    );
    let ws = Workspace::new("firestore-explorer");
    ws.write(
        ".spelaion/connections/fs.toml",
        &emulator(&host, port, project, ""),
    );
    let open = ws.open("fs").await;
    let connection = open.session.connection();
    let schemas = connection.list_schemas().await.unwrap();
    assert_eq!(schemas[0].name, "(default)");
    let objects = connection.list_objects("(default)").await.unwrap();
    let names: Vec<_> = objects.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["orders", "users"]);
    let orders = objects.iter().find(|o| o.name == "orders").unwrap();
    assert_eq!(orders.kind, ObjectKind::Collection);
    let dialect = spelaion_core::dialect_of(Engine::Firestore).unwrap();
    let statement = dialect.browse_statement(orders).unwrap();
    assert_eq!(statement, "collection(\"orders\").limit(200)");
    let ran = run(&open, &statement).await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    assert_eq!(cell(&open, ran.results[0], 0, 1), "3");
    open.close().await;
}

/// The rows each finished statement says it changed.
async fn changed(open: &OpenConnection, script: &str) -> Vec<Option<u64>> {
    let mut changed = Vec::new();
    let mut events = open.session.run_script(script);
    while let Some(event) = events.next().await {
        match event {
            CoreEvent::StatementFinished { rows_affected, .. } => changed.push(rows_affected),
            CoreEvent::StatementFailed { error, .. } => panic!("{script}: {}", error.message),
            _ => {}
        }
    }
    changed
}

/// Each write runs through the core and the plugin, changes the document it names and leaves
/// what it does not name as it was.
#[tokio::test]
async fn writes_change_the_document_they_name() {
    let Some((host, port)) = server() else {
        return;
    };
    let project = "core-writes";
    seed(
        &host,
        port,
        project,
        &[("users/bob", r#"{"n":{"integerValue":"7"}}"#)],
    );
    let ws = Workspace::new("firestore-writes");
    ws.write(
        ".spelaion/connections/fs.toml",
        &emulator(&host, port, project, ""),
    );
    let open = ws.open("fs").await;
    assert_eq!(
        changed(
            &open,
            r#"doc("users/alice").set({"n": 1, "address": {"city": "Lugo", "zip": "27001"}})
            doc("users/alice").update({"address.city": "Vigo", "seen": timestamp("2026-01-02T03:04:05Z")})
            doc("users/alice").set({"address": {"door": 3}, "boss": ref("users/bob")}, {"merge": true})"#
        )
        .await,
        [Some(1), Some(1), Some(1)]
    );
    let ran = run(&open, "doc(\"users/alice\").get()").await;
    let row: Vec<(String, String)> = columns(&open, ran.results[0])
        .into_iter()
        .enumerate()
        .map(|(i, name)| (name, cell(&open, ran.results[0], 0, i)))
        .collect();
    let value = |name: &str| {
        row.iter()
            .find(|(column, _)| column == name)
            .unwrap_or_else(|| panic!("no {name} in {row:?}"))
            .1
            .clone()
    };
    assert_eq!(value("n"), "1");
    assert!(value("seen").contains("2026-01-02"), "{row:?}");
    assert!(value("boss").contains("users/bob"), "{row:?}");
    let address: serde_json::Value = serde_json::from_str(&value("address")).unwrap();
    assert_eq!(
        address,
        serde_json::json!({"city": "Vigo", "zip": "27001", "door": 3})
    );

    // Without merge the document is what is given and nothing else.
    changed(&open, "doc(\"users/alice\").set({\"only\": true})").await;
    let ran = run(&open, "doc(\"users/alice\")").await;
    assert_eq!(columns(&open, ran.results[0]), ["_id", "only", "…"]);

    // An added document is a row, which shows the id it was given.
    let ran = run(&open, "collection(\"users\").add({\"n\": 2})").await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    let id = cell(&open, ran.results[0], 0, 0);
    let ran = run(&open, &format!("doc(\"users/{id}\")")).await;
    assert_eq!(cell(&open, ran.results[0], 0, 1), "2");

    // A delete is of one document; whether it was there is not known.
    assert_eq!(
        changed(&open, "doc(\"users/alice\").delete()").await,
        [None]
    );
    let ran = run(&open, "collection(\"users\")").await;
    assert_eq!(rows(&open, ran.results[0]), 2);

    // update(…) does not create, and the session goes on after its error.
    let ran = run(&open, "doc(\"users/nobody\").update({\"n\": 1})").await;
    assert_eq!(ran.errors.len(), 1, "{ran:?}");
    let ran = run(&open, "doc(\"users/nobody\")").await;
    assert_eq!(rows(&open, ran.results[0]), 0);
    open.close().await;
}

/// The document at `path` as its result shows it: each column's name and its cell.
async fn row(open: &OpenConnection, path: &str) -> Vec<(String, String)> {
    let ran = run(open, &format!("doc(\"{path}\")")).await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    columns(open, ran.results[0])
        .into_iter()
        .enumerate()
        .map(|(i, name)| (name, cell(open, ran.results[0], 0, i)))
        .collect()
}

/// The special values of Firestore's libraries: the server works them out, or the field is gone,
/// and what is beside them stays.
#[tokio::test]
async fn special_values_are_worked_out_by_the_server() {
    let Some((host, port)) = server() else {
        return;
    };
    let project = "core-special";
    seed(&host, port, project, &[]);
    let ws = Workspace::new("firestore-special");
    ws.write(
        ".spelaion/connections/fs.toml",
        &emulator(&host, port, project, ""),
    );
    let open = ws.open("fs").await;
    let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
    let value = |row: &[(String, String)], name: &str| {
        row.iter()
            .find(|(column, _)| column == name)
            .unwrap_or_else(|| panic!("no {name} in {row:?}"))
            .1
            .clone()
    };
    // The whole document: an increment starts from nothing, the server's time is there.
    changed(
        &open,
        r#"doc("users/alice").set({"old": 1})
        doc("users/alice").set({"n": increment(2), "tags": ["a", "b"], "away": 1, "kept": true, "at": serverTimestamp(), "m": {"x": 1, "y": 2}})"#,
    )
    .await;
    let first = row(&open, "users/alice").await;
    assert_eq!(value(&first, "n"), "2");
    assert!(value(&first, "at").starts_with("20"), "{first:?}");
    assert!(!first.iter().any(|(name, _)| name == "old"), "{first:?}");

    // Each of them in an update, a field inside a map too.
    changed(
        &open,
        r#"doc("users/alice").update({"n": increment(0.5), "tags": arrayUnion("b", "c"), "away": deleteField(), "m.x": increment(-3), "m.y": deleteField()})"#,
    )
    .await;
    let second = row(&open, "users/alice").await;
    assert_eq!(value(&second, "n"), "2.5");
    assert_eq!(
        json(&value(&second, "tags")),
        serde_json::json!(["a", "b", "c"])
    );
    assert_eq!(json(&value(&second, "m")), serde_json::json!({"x": -2}));
    assert_eq!(value(&second, "kept"), "true");
    assert_eq!(value(&second, "at"), value(&first, "at"));
    assert!(!second.iter().any(|(name, _)| name == "away"), "{second:?}");

    // And in a merge, where a map that holds only special values keeps the rest of it.
    changed(
        &open,
        r#"doc("users/alice").set({"tags": arrayRemove("a", "z"), "m": {"z": serverTimestamp()}, "n": deleteField()}, {"merge": true})"#,
    )
    .await;
    let third = row(&open, "users/alice").await;
    assert_eq!(json(&value(&third, "tags")), serde_json::json!(["b", "c"]));
    let m = json(&value(&third, "m"));
    assert_eq!(m["x"], -2, "{m}");
    assert!(m["z"].is_string(), "{m}");
    assert_eq!(value(&third, "kept"), "true");
    assert!(!third.iter().any(|(name, _)| name == "n"), "{third:?}");

    // A field of another type is replaced, as the guide says: the server gives no error.
    changed(
        &open,
        r#"doc("users/bob").set({"n": "x", "u": "x", "r": 7})
        doc("users/bob").update({"n": increment(5), "u": arrayUnion("q"), "r": arrayRemove("q")})"#,
    )
    .await;
    let bob = row(&open, "users/bob").await;
    assert_eq!(value(&bob, "n"), "5");
    assert_eq!(json(&value(&bob, "u")), serde_json::json!(["q"]));
    assert_eq!(json(&value(&bob, "r")), serde_json::json!([]));

    // On a field that is not there, and in a map given whole: as the guide says too.
    changed(
        &open,
        r#"doc("users/eve").set({"stats": {"visits": 8, "since": 2020}})
        doc("users/eve").update({"n": increment(4), "r": arrayRemove("q"), "stats": {"visits": increment(1)}})"#,
    )
    .await;
    let eve = row(&open, "users/eve").await;
    assert_eq!(value(&eve, "n"), "4");
    assert_eq!(json(&value(&eve, "r")), serde_json::json!([]));
    assert_eq!(
        json(&value(&eve, "stats")),
        serde_json::json!({"visits": 1})
    );

    // An update still creates nothing.
    let ran = run(&open, "doc(\"users/nobody\").update({\"n\": increment(1)})").await;
    assert_eq!(ran.errors.len(), 1, "{ran:?}");
    let ran = run(&open, "doc(\"users/nobody\")").await;
    assert_eq!(rows(&open, ran.results[0]), 0);
    open.close().await;
}

#[test]
fn queries_read_and_writes_ask_where_the_type_confirms_changes() {
    let dialect = spelaion_core::dialect_of(Engine::Firestore).expect("Firestore's language");
    let production = Safeguards {
        confirm_data_changes: true,
        ..Safeguards::default()
    };
    for script in [
        "collection(\"users\").where(\"a\", \"==\", 1)",
        "doc(\"users/alice\")",
        "collectionGroup(\"orders\").limit(5)",
    ] {
        assert!(
            script_risks(dialect.as_ref(), script, &production).is_empty(),
            "{script}"
        );
    }
    for write in [
        "doc(\"users/alice\").set({\"a\": 1})",
        "doc(\"users/alice\").set({\"a\": 1}, {\"merge\": true})",
        "doc(\"users/alice\").update({\"a\": 1})",
        "doc(\"users/alice\").update({\"a\": increment(1)})",
        "doc(\"users/alice\").update({\"a\": deleteField()})",
        "doc(\"users/alice\").delete()",
        "db.doc('users/alice') // note\n  .delete()",
        "collection(\"users\").add({\"a\": 1})",
        // What cannot be read asks too: it is never taken for a read.
        "collection(\"users\").delete()",
    ] {
        // So that a special value which stopped being read would not pass for one that asks.
        assert_eq!(
            dialect.to_request(write, "").is_some_and(|r| r.is_ok()),
            write != "collection(\"users\").delete()",
            "{write}"
        );
        let script = format!("collection(\"users\")\n{write}");
        let risks = script_risks(dialect.as_ref(), &script, &production);
        let found: Vec<_> = risks.iter().map(|r| (r.index, r.risk)).collect();
        assert_eq!(found, [(1, Risk::DataChange)], "{write}");
        // Each is of one document: a type that confirms nothing does not ask.
        assert!(
            script_risks(dialect.as_ref(), &script, &Safeguards::default()).is_empty(),
            "{write}"
        );
    }
    assert!(!spelaion_core::has_read_barrier(Engine::Firestore));
}

#[test]
fn firestore_has_no_read_only_mode_nor_agents() {
    let ws = Workspace::new("firestore-no-barrier");
    ws.write(
        ".spelaion/connections/ro.toml",
        &emulator("db", 8080, "p", "read_only = true\n"),
    );
    assert!(
        ws.problems()
            .iter()
            .any(|p| p.contains("Firestore has no read-only mode")),
        "{:?}",
        ws.problems()
    );
    let ws = Workspace::new("firestore-no-agents");
    ws.write(
        ".spelaion/connections/fs.toml",
        &emulator("db", 8080, "p", "\n[mcp]\nexposed = true\n"),
    );
    let config = ws.config();
    assert!(config.problems.is_empty(), "{:?}", config.problems);
    assert_eq!(
        agent_view(&config.connections[0], true, AgentRules::NONE),
        AgentView::EngineWithoutBarrier
    );
}

/// ADR-095, points 5, 6 and 8: what a connection file may say.
#[test]
fn a_connection_file_names_a_credential_only_where_it_can_go() {
    let refused = |label: &str, file: &str, expected: &str| {
        let ws = Workspace::new(label);
        ws.write(".spelaion/connections/fs.toml", file);
        let problems = ws.problems();
        assert!(
            problems.iter().any(|p| p.contains(expected)),
            "{label}: {problems:?}"
        );
    };
    let google = "schema_version = 1\nengine = \"firestore\"\ndatabase = \"projects/p/databases/(default)\"\n";
    refused(
        "firestore-emulator-password",
        &emulator(
            "127.0.0.1",
            8080,
            "p",
            "password = { secret = \"env:TOKEN\" }\n",
        ),
        "takes no credential",
    );
    refused("firestore-no-credential", google, "needs a credential");
    refused(
        "firestore-google-host",
        &format!(
            "{google}host = \"Firestore.GoogleAPIs.com\"\npassword = {{ secret = \"keychain\" }}\n"
        ),
        "leave `host` out",
    );
    refused(
        "firestore-tls",
        &format!("{google}password = {{ secret = \"keychain\" }}\n[tls]\nmode = \"require\"\n"),
        "Remove `[tls]`",
    );
    refused(
        "firestore-database",
        "schema_version = 1\nengine = \"firestore\"\nhost = \"db\"\ndatabase = \"my-project\"\n",
        "projects/<project>/databases/<database>",
    );
    refused(
        "firestore-key-path",
        &format!("{google}password = {{ secret = \"keychain\" }}\nkey_file = \"sa.json\"\n"),
        "key_file",
    );
}

/// Without a host the connection is Google's own Firestore: the core fixes its host, port and
/// verified TLS; with one, it is the emulator over plain HTTP.
#[test]
fn the_core_fixes_googles_host_and_the_emulators_plain_http() {
    let ws = Workspace::new("firestore-resolve");
    ws.write(
        ".spelaion/connections/google.toml",
        "schema_version = 1\nengine = \"firestore\"\ndatabase = \"projects/p/databases/(default)\"\npassword = { secret = \"prompt\" }\n",
    );
    ws.write(
        ".spelaion/connections/emulator.toml",
        &emulator("127.0.0.1", 9999, "p", ""),
    );
    let google = ws.resolved("google");
    assert_eq!(google.params.host, spelaion_config::FIRESTORE_HOST);
    assert_eq!(google.params.port, 443);
    assert_eq!(google.params.tls, TlsMode::VerifyFull);
    let emulator = ws.resolved("emulator");
    assert_eq!(emulator.params.host, "127.0.0.1");
    assert_eq!(emulator.params.port, 9999);
    assert_eq!(emulator.params.tls, TlsMode::Disable);
    assert!(emulator.connect_params(None).password.is_none());
}
