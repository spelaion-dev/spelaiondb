//! Couchbase, served only by its plugin, through the core (ADR-056, SDB-332): a script of SQL++
//! is split by the core (`;` in strings, names, comments and JSON kept) and each statement sent as
//! it is written, one per request; a transaction is refused with its place and never sent; an
//! error stops at its statement; the guard reads SQL++'s own lists; the explorer's buckets,
//! scopes and collections open with a bounded statement; there is no read-only mode nor agents;
//! and connections go through the two SSH bastions, opened by the core (a plugin opens no
//! tunnel).
//!
//! A test binary of its own, run with the warehouses' memory-bounded phase (`testing/docker`'s
//! `warehouse` profile). It needs `SPELAION_TEST_COUCHBASE` (127.0.0.1:18093, bucket `spelaion`,
//! user `Administrator`, password `spelaion`) and the plugin: the pinned build or one built on
//! this machine (`SPELAION_DEV_PLUGIN_COUCHBASE`). The tunnel test also needs `SPELAION_TEST_SSH`.
//! Without them the tests are skipped, which does not count as tested.
//!
//! Each test of a run works in a scope of its own (`core<pid>_<test>`), which it drops when it
//! ends: the Query Service keeps reading a dropped collection for a while when one of the same
//! name is created again, and sees a new one only a moment after it is created.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use spelaion_config::{
    ConnectionId, Resolver, Safeguards, Source, SystemBackend, TrustStore, load,
};
use spelaion_core::{
    AgentRules, AgentView, CoreEvent, Engines, OpenConnection, OpenOptions, ResultId, ResultStore,
    Risk, ScriptOptions, TunnelPool, agent_view, open_connection, script_risks,
};
use spelaion_driver_api::{ObjectKind, Secret, Value};
use spelaion_ssh::KnownHosts;

fn server() -> Option<(String, u16)> {
    let Ok(addr) = std::env::var("SPELAION_TEST_COUCHBASE") else {
        eprintln!("SPELAION_TEST_COUCHBASE not set: test skipped");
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
        "schema_version = 1\nengine = \"couchbase\"\nhost = \"{host}\"\nport = {port}\ndatabase = \"spelaion\"\nuser = \"Administrator\"\npassword = {{ secret = \"cmd:echo spelaion\" }}\n{extra}\n[tls]\nmode = \"disable\"\n"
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

/// How long one statement may take before the core cancels it and it fails as timed out: a
/// statement the service never answers fails the test instead of hanging the job (SDB-567).
const STATEMENT_TIMEOUT: Duration = Duration::from_secs(60);

/// An explorer request, which no statement timeout bounds, within [`STATEMENT_TIMEOUT`].
async fn bounded<T>(what: &str, request: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(STATEMENT_TIMEOUT, request)
        .await
        .unwrap_or_else(|_| panic!("{what} had no answer within {STATEMENT_TIMEOUT:?}"))
}

async fn run(open: &OpenConnection, script: &str) -> Ran {
    let mut ran = Ran::default();
    let mut events = open.session.run_script_with(
        script,
        ScriptOptions {
            statement_timeout: Some(STATEMENT_TIMEOUT),
            ..ScriptOptions::default()
        },
    );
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

/// The scope of the `spelaion` bucket that this run's test `test` works in.
fn scope(test: &str) -> String {
    format!("core{}_{test}", std::process::id())
}

/// A new collection `name` in the scope of the test `test`, with a primary index (a read sees
/// the writes before it only through an index), once the Query Service sees it. Returns its
/// keyspace.
async fn collection(open: &OpenConnection, test: &str, name: &str) -> String {
    let scope = scope(test);
    let keyspace = format!("spelaion.{scope}.{name}");
    let ran = run(
        open,
        &format!("CREATE SCOPE IF NOT EXISTS spelaion.{scope}"),
    )
    .await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    // The Query Service, too, sees a new scope only a moment after it is created.
    let mut ran = Ran::default();
    for _ in 0..120 {
        ran = run(open, &format!("CREATE COLLECTION IF NOT EXISTS {keyspace}")).await;
        let scope_unseen = ran
            .errors
            .iter()
            .any(|(_, message)| message.contains("Scope not found"));
        if !scope_unseen {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    let probe = format!("SELECT RAW 1 FROM {keyspace} LIMIT 1");
    let mut seen = false;
    for _ in 0..120 {
        if run(open, &probe).await.errors.is_empty() {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(seen, "the Query Service never saw {keyspace}");
    let _turn = INDEX_CHANGES.acquire().await.expect("never closed");
    let ran = run(open, &format!("CREATE PRIMARY INDEX ON {keyspace}")).await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    keyspace
}

/// One index of the bucket is created or dropped at a time, across the tests of this binary
/// (SDB-567). When the bucket's first index finishes building, the indexer opens the bucket's
/// maintenance stream; an index still catching up at that moment is refused by the projector
/// (`ErrPartialVbStart`) and retried every 6 s, for a minute or, on a loaded runner, past the
/// job's limit, while its `CREATE PRIMARY INDEX` waits unanswered. A fresh server's bucket has
/// no index, and dropping the last one closes that stream again.
static INDEX_CHANGES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

/// Drops the scope of the test `test`, with what it made in it.
async fn drop_scope(open: &OpenConnection, test: &str) {
    let _turn = INDEX_CHANGES.acquire().await.expect("never closed");
    run(
        open,
        &format!("DROP SCOPE IF EXISTS spelaion.{}", scope(test)),
    )
    .await;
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

/// A script is split by the core: a `;` in a string, a name, a comment or JSON content stays in
/// its statement, and each statement is sent as it is written.
#[tokio::test]
async fn a_script_runs_statement_by_statement() {
    let Some((_ws, open)) = direct("couchbase-script").await else {
        return;
    };
    let people = collection(&open, "script", "people").await;
    let script = format!(
        "-- Two people; one of them named with a `;`.\n\
         INSERT INTO {people} (KEY, VALUE) VALUES ('p1', {{\"name\": \"Ana; María\", \"tags\": [\"a;b\"]}});\n\
         /* The second; */ UPSERT INTO {people} (KEY, VALUE) VALUES (\"p2\", {{'name': 'Luis \\'L;\\''}});\n\
         UPDATE {people} SET `the;flag` = true WHERE name LIKE 'Ana%';\n\
         SELECT META(p).id AS id, p.name, p.`the;flag` FROM {people} AS p ORDER BY META(p).id;\n\
         SELECT RAW META().id FROM {people}\n"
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
    let keys = *ran.results.last().unwrap();
    assert_eq!(cell(&open, keys, 1, 0), "p2");
    drop_scope(&open, "script").await;
    open.close().await;
}

/// The server's error stops the script at its statement, and the session goes on. A
/// transaction is refused before it is sent: the service would tie it to a `txid` no later
/// request carries.
#[tokio::test]
async fn an_error_stops_at_its_statement_and_a_transaction_is_never_sent() {
    let Some((_ws, open)) = direct("couchbase-error").await else {
        return;
    };
    let ran = run(
        &open,
        "SELECT 1 AS one;\nSELECT * FROM spelaion._default.core_no_such_collection;\nSELECT 3 AS three",
    )
    .await;
    assert_eq!(ran.results.len(), 1, "{ran:?}");
    let (index, message) = ran.errors.first().expect("an error").clone();
    assert_eq!(index, 1);
    assert!(message.contains("Keyspace not found"), "{message}");

    for transaction in ["BEGIN WORK", "START TRANSACTION", "COMMIT", "ROLLBACK"] {
        let ran = run(&open, &format!("{transaction};\nSELECT 'after' AS s")).await;
        let (index, message) = ran.errors.first().expect("refused").clone();
        assert_eq!(index, 0, "{transaction}");
        assert!(
            message.contains("a transaction cannot span statements"),
            "{message}"
        );
        assert!(ran.results.is_empty(), "{ran:?}");
    }
    // Nothing was begun on the server.
    let ran = run(&open, "SELECT RAW COUNT(*) FROM system:transactions").await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    assert_eq!(cell(&open, ran.results[0], 0, 0), "0");

    let ran = run(&open, "SELECT 'still here' AS s").await;
    assert_eq!(cell(&open, ran.results[0], 0, 0), "still here");
    open.close().await;
}

/// The explorer lists each bucket's scopes as `bucket.scope` and their collections; opening one
/// runs the dialect's bounded statement, the document's key first.
#[tokio::test]
async fn the_explorer_browses_scopes_and_collections() {
    let Some((_ws, open)) = direct("couchbase-explorer").await else {
        return;
    };
    let orders = collection(&open, "explorer", "orders").await;
    let ran = run(
        &open,
        &format!("INSERT INTO {orders} (KEY, VALUE) VALUES ('o1', {{'n': 1}}), ('o2', {{'n': 2}})"),
    )
    .await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    let connection = open.session.connection();
    let ours = format!("spelaion.{}", scope("explorer"));
    // `system:scopes` lists a new scope a moment after it is created.
    let mut schemas = Vec::new();
    for _ in 0..120 {
        schemas = bounded("list_schemas", connection.list_schemas())
            .await
            .unwrap();
        if schemas.iter().any(|s| s.name == ours) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    for name in ["spelaion._default", ours.as_str()] {
        assert!(
            schemas.iter().any(|s| s.name == name && !s.system),
            "{name}: {schemas:?}"
        );
    }
    let objects = bounded("list_objects", connection.list_objects(&ours))
        .await
        .unwrap();
    let object = objects
        .iter()
        .find(|o| o.name == "orders" && o.kind == ObjectKind::Collection)
        .unwrap_or_else(|| panic!("orders not listed: {objects:?}"));
    let dialect = spelaion_dialect::for_engine("couchbase").unwrap();
    let statement = dialect.browse_statement(object).expect("a statement");
    assert!(statement.ends_with("LIMIT 200"), "{statement}");
    let ran = run(&open, &statement).await;
    assert!(ran.errors.is_empty(), "{statement}: {:?}", ran.errors);
    let first = ran.results[0];
    let key = column(&open, first, "META().id");
    assert_eq!(key, 0);
    let mut keys = [cell(&open, first, 0, key), cell(&open, first, 1, key)];
    keys.sort();
    assert_eq!(keys, ["o1", "o2"]);
    // `INFER` samples the documents without the index, so it sees new ones a moment later.
    let described = |columns: &[spelaion_driver_api::ColumnInfo]| {
        columns
            .iter()
            .any(|c| c.name == "n" && c.native_type == "number" && !c.nullable)
    };
    let mut columns = Vec::new();
    for _ in 0..120 {
        columns = bounded("describe_table", connection.describe_table(&ours, "orders"))
            .await
            .unwrap()
            .columns;
        if described(&columns) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(described(&columns), "{columns:?}");
    drop_scope(&open, "explorer").await;
    open.close().await;
}

#[test]
fn the_guard_asks_before_what_couchbase_would_lose() {
    let dialect = spelaion_dialect::for_engine("couchbase").expect("SQL++");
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
    assert_eq!(risk("DELETE FROM b.s.c", &plain), [Risk::DeleteAll]);
    assert_eq!(risk("UPDATE b.s.c SET n = 1", &plain), [Risk::UpdateAll]);
    assert_eq!(risk("DROP COLLECTION b.s.c", &plain), [Risk::Drop]);
    assert_eq!(risk("DROP INDEX ix ON b.s.c", &plain), [Risk::Drop]);
    // A write, a read and a role change ask nothing by default…
    for quiet in [
        "INSERT INTO b.s.c (KEY, VALUE) VALUES ('k', {})",
        "SELECT * FROM b.s.c",
        "GRANT query_select ON b TO u",
        "DELETE FROM b.s.c WHERE n = 1",
        "DELETE FROM b.s.c USE KEYS 'k'",
    ] {
        assert!(risk(quiet, &plain).is_empty(), "{quiet}");
    }
    // …and on Production a write and what the core cannot tell ask, never a read.
    for asks in [
        "UPSERT INTO b.s.c (KEY, VALUE) VALUES ('k', {})",
        "UPDATE b.s.c USE KEYS 'k' SET n = 1",
        "CREATE PRIMARY INDEX ON b.s.c",
        "EXECUTE FUNCTION f()",
    ] {
        assert_eq!(risk(asks, &production), [Risk::DataChange], "{asks}");
    }
    for read in [
        "SELECT * FROM b.s.c",
        "SELECT RAW name FROM system:keyspaces",
        "EXPLAIN DELETE FROM b.s.c",
        "INFER b.s.c",
    ] {
        assert!(risk(read, &production).is_empty(), "{read}");
    }
}

#[test]
fn couchbase_has_no_read_only_mode_nor_agents_yet() {
    let ws = Workspace::new("couchbase-no-barrier");
    ws.write(
        ".spelaion/connections/ro.toml",
        &connection("db", 8093, "read_only = true\n"),
    );
    let problems: Vec<String> = ws.config().problems.iter().map(|p| p.to_string()).collect();
    assert!(
        problems
            .iter()
            .any(|p| p.contains("Couchbase has no read-only mode")),
        "{problems:?}"
    );

    let ws = Workspace::new("couchbase-no-agents");
    ws.write(
        ".spelaion/connections/docs.toml",
        &connection("db", 8093, "\n[mcp]\nexposed = true\nwrites = \"allow\"\n"),
    );
    let config = ws.config();
    assert!(config.problems.is_empty(), "{:?}", config.problems);
    assert_eq!(
        agent_view(&config.connections[0], true, AgentRules::NONE),
        AgentView::EngineWithoutBarrier
    );
}

/// Through the two bastions of `testing/docker`: the plugin connects to the tunnel's local end.
#[tokio::test]
async fn couchbase_through_two_bastions() {
    if server().is_none() {
        return;
    }
    let Ok(addr) = std::env::var("SPELAION_TEST_SSH") else {
        eprintln!("SPELAION_TEST_SSH not set: test skipped");
        return;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let ws = Workspace::new("couchbase-tunnel");
    let identity = toml_path(&keys().join("id_ed25519"));
    ws.write(
        ".spelaion/tunnels/bastions.toml",
        &format!(
            "schema_version = 1\n\n[[hops]]\nhost = \"{host}\"\nport = {port}\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n\n[[hops]]\nhost = \"bastion2\"\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n"
        ),
    );
    ws.write(
        ".spelaion/connections/docs.toml",
        &connection("couchbase", 8093, "tunnel = \"bastions\"\n"),
    );
    let open = ws.open("docs").await;
    let ran = run(&open, "SELECT 'behind two bastions' AS s").await;
    assert!(ran.errors.is_empty(), "{:?}", ran.errors);
    assert_eq!(cell(&open, ran.results[0], 0, 0), "behind two bastions");
    let schemas = bounded("list_schemas", open.session.connection().list_schemas())
        .await
        .unwrap();
    assert!(
        schemas.iter().any(|s| s.name == "spelaion._default"),
        "{schemas:?}"
    );
    open.close().await;
}
