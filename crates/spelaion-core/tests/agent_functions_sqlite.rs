//! SQLite's list of the functions agents may call (ADR-072), checked against the catalogs it was
//! generated from: the bundled SQLite (always) and, with `SPELAION_TEST_SSH`, the `sqlite3` shell
//! of the test server (`sqlitehost`, ADR-018). And agents' reads and writes on a local file and on
//! a file on that server: listed functions pass, the shell's file functions and `load_extension`
//! keep their refusal, and anything else off the list is refused before it is sent.

use crate::support::UnattendedWrite as _;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use spelaion_config::{ConnectionId, Resolver, Source, SystemBackend, TrustStore, load};
use spelaion_core::{
    AgentFunctions, CoreEvent, Engines, OpenConnection, OpenOptions, ReadError, ReadLimits,
    ResultStore, Session, TunnelPool, WriteError, WriteLimits, generated_sqlite_agent_functions,
    open_connection,
};
use spelaion_driver_api::{ConnectParams, Driver, Secret, Value};
use spelaion_ssh::{HostInfo, Interaction, KnownHosts, SecretRequest};

use crate::engines;

fn limits() -> ReadLimits {
    ReadLimits {
        max_rows: 50,
        timeout: Duration::from_secs(10),
    }
}

fn write_limits() -> WriteLimits {
    WriteLimits {
        timeout: Duration::from_secs(5),
    }
}

/// The first column of every row a person's statement returns, as text; `Err` with the
/// failure's message when it fails.
async fn column(session: &Session, sql: &str) -> Result<Vec<String>, String> {
    let events: Vec<CoreEvent> = session.run_script(sql).collect().await;
    if let Some(error) = events.iter().find_map(|e| match e {
        CoreEvent::StatementFailed { error, .. } => Some(error.message.clone()),
        _ => None,
    }) {
        return Err(error);
    }
    let Some(result) = events.iter().find_map(|e| match e {
        CoreEvent::ResultStarted { result, .. } => Some(*result),
        _ => None,
    }) else {
        return Ok(Vec::new());
    };
    let stored = session.results().get(result).unwrap();
    let stored = stored.read().unwrap();
    let mut values = Vec::new();
    for batch in stored.window(0, usize::MAX) {
        for row in 0..batch.num_rows() {
            values.push(
                Value::from_array(
                    batch.column(0).as_ref(),
                    row,
                    stored.schema().columns[0].logical,
                )
                .unwrap()
                .to_string(),
            );
        }
    }
    Ok(values)
}

#[track_caller]
fn not_listed<T: std::fmt::Debug>(result: Result<T, ReadError>, sql: &str, name: &str) {
    match result {
        Err(ReadError::FunctionNotListed(reason)) => {
            assert!(reason.starts_with(&format!("{name}()")), "{sql}: {reason}")
        }
        other => panic!("{sql}: {other:?}"),
    }
}

#[track_caller]
fn reaches_outside<T: std::fmt::Debug>(result: Result<T, ReadError>, sql: &str) {
    match result {
        Err(ReadError::Rejected(reason)) => {
            assert!(reason.contains("reaches outside"), "{sql}: {reason}")
        }
        other => panic!("{sql}: {other:?}"),
    }
}

/// `sqlite_dbpage`'s refusal (SDB-492): refused to agents as a relation, however written.
#[track_caller]
fn dbpage_refused(reason: &str, sql: &str) {
    assert!(
        reason.contains("is refused to agents") && reason.contains("raw pages"),
        "{sql}: {reason}"
    );
}

/// Every way an agent might name `sqlite_dbpage` in a read: bare, with arguments, with a schema,
/// quoted, in another case, in a CTE, a subquery and a join.
const DBPAGE_READS: &[&str] = &[
    "select * from sqlite_dbpage",
    "select pgno, length(data) from sqlite_dbpage where pgno = 1",
    "select * from sqlite_dbpage('main')",
    "select * from main.sqlite_dbpage",
    "select * from \"sqlite_dbpage\"",
    "select * from [SQLITE_DBPAGE]",
    "select * from \"main\".\"Sqlite_DbPage\"",
    "with pages as (select * from sqlite_dbpage) select count(*) from pages",
    "select count(*) from (select data from sqlite_dbpage)",
    "select (select count(*) from sqlite_dbpage)",
];

/// And in a write: as its target, and read inside one.
const DBPAGE_WRITES: &[&str] = &[
    "update sqlite_dbpage set data = zeroblob(4096) where pgno = 2",
    "insert into main.sqlite_dbpage (pgno, data) values (1, zeroblob(4096))",
    "delete from \"sqlite_dbpage\" where pgno = 2",
];

/// What else is refused to agents on SQLite (SDB-645), with what each refusal says.
const REFUSED_READS: &[(&str, &str)] = &[
    ("select sha3_query('select 1')", "runs SQL given as text"),
    ("select * from pragma_optimize", "is refused to agents"),
    (
        "select * from pragma_optimize where arg = 65538",
        "is refused to agents",
    ),
    ("select * from dbstat", "is refused to agents"),
    ("select * from \"main\".\"DBSTAT\"", "is refused to agents"),
];

/// Every listed name `catalog` should have, missing from the names it has: `functions` from its
/// `pragma function_list`, `tables` its table-valued functions.
fn missing(
    catalog: &str,
    functions: &BTreeSet<String>,
    tables: &BTreeSet<String>,
) -> Vec<&'static str> {
    generated_sqlite_agent_functions(catalog)
        .into_iter()
        .filter(|(name, table)| {
            if *table {
                !tables.contains(*name)
            } else {
                !functions.contains(*name)
            }
        })
        .map(|(name, _)| name)
        .collect()
}

#[test]
fn agent_functions_sqlite_list_is_in_the_bundled_catalog() {
    let _turn = crate::serial::file_turn(module_path!());
    let db = rusqlite::Connection::open_in_memory().unwrap();
    let mut query = db
        .prepare("select distinct name from pragma_function_list")
        .unwrap();
    let functions: BTreeSet<String> = query
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let listed = generated_sqlite_agent_functions("local");
    assert!(listed.len() > 150, "{}", listed.len());
    let tables: BTreeSet<String> = listed
        .iter()
        .filter(|(_, table)| *table)
        .filter(|(name, _)| {
            db.prepare(&format!("select * from \"{name}\" limit 0"))
                .is_ok()
                || db
                    .prepare(&format!("select * from \"{name}\"(1) limit 0"))
                    .is_ok()
        })
        .map(|(name, _)| name.to_string())
        .collect();
    let missing = missing("local", &functions, &tables);
    assert!(
        missing.is_empty(),
        "listed, and not in the bundled SQLite: {missing:?}"
    );
}

/// A local SQLite file, deleted when the test ends.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
        }
    }
}

async fn local_session(path: &Path, functions: &[&str]) -> Session {
    let driver = engines::sqlite();
    let params = ConnectParams {
        database: path.display().to_string(),
        ..Default::default()
    };
    Session::new(
        driver.connect(&params).await.unwrap(),
        spelaion_dialect::for_engine(driver.engine()).expect("a dialect"),
        Arc::new(ResultStore::new()),
    )
    .with_agent_functions(AgentFunctions::new(
        &functions.iter().map(|f| f.to_string()).collect::<Vec<_>>(),
    ))
}

#[tokio::test]
async fn agent_functions_sqlite_local_agents_call_only_listed_functions() {
    let _turn = crate::serial::file_turn(module_path!());
    let file = TempFile(std::env::temp_dir().join(format!(
        "spelaion-agent-functions-sqlite-{}.db",
        std::process::id()
    )));
    engines::create_database(spelaion_config::Engine::Sqlite, &file.0).await;
    let session = local_session(&file.0, &[]).await;
    // A read leaves its session `query_only` for good, as the MCP's are (`spelaion-mcp`):
    // writes get a session of their own.
    let writer = local_session(&file.0, &[]).await;
    column(
        &writer,
        "create table t (id integer primary key, v text, doc text);
         insert into t values (1, 'a', '{\"k\": [1, 2]}')",
    )
    .await
    .unwrap();

    // Listed built-ins pass: functions, table-valued functions, pragmas as tables.
    for sql in [
        "select lower(v), upper(v), length(v), count(*), json_extract(doc, '$.k[0]') from t group by 1",
        "select key, value from t, json_each(t.doc, '$.k')",
        "select name, type from pragma_table_info('t')",
        "select date('now') is not null, strftime('%Y', 'now'), random() is not null, hex(randomblob(2))",
        "select row_number() over (order by id), group_concat(v, ',') over () from t",
        "select \"LOWER\"(v), [upper](v) from t",
        "explain query plan select lower(v) from t",
    ] {
        if let Err(e) = session.run_read_only(sql, &limits()).await {
            panic!("{sql}: {e}");
        }
    }
    writer
        .run_unattended_write(
            "insert into t (id, v) values (2, lower('X') || datetime('now'))",
            &write_limits(),
        )
        .await
        .unwrap();

    // Off the list: refused before anything is sent, reads and writes.
    for (sql, name) in [
        ("select my_func(1)", "my_func"),
        ("select * from fsdir('.')", "fsdir"),
        ("select * from zipfile('x.zip')", "zipfile"),
        ("select optimize(v) from t", "optimize"),
        ("select sqlite_log(1, 'x')", "sqlite_log"),
        ("select main.lower(v) from t", "main.lower"),
        (
            "with x as (select usleep(10) as v) select * from x",
            "usleep",
        ),
    ] {
        not_listed(session.run_read_only(sql, &limits()).await, sql, name);
    }
    let sql = "insert into t (id, v) values (3, sha3_query('select 1'))";
    assert!(
        matches!(
            writer.run_unattended_write(sql, &write_limits()).await,
            Err(WriteError::Rejected(reason)) if reason.contains("runs SQL given as text")
        ),
        "{sql}"
    );
    // The file functions and load_extension keep their refusal.
    for sql in [
        "select load_extension('x')",
        "select readfile('x')",
        "select writefile('x', 'y')",
        "select edit('x', 'vi')",
    ] {
        reaches_outside(session.run_read_only(sql, &limits()).await, sql);
    }
    assert!(matches!(
        writer
            .run_unattended_write(
                "insert into t (id, v) values (4, readfile('x'))",
                &write_limits()
            )
            .await,
        Err(WriteError::Rejected(_))
    ));
    // `sqlite_dbpage` is refused to agents however it is written, read or written, before
    // anything is sent (the bundled SQLite has none: the engine would say "no such table"), and
    // no entry lifts it (SDB-492).
    let lifting = local_session(&file.0, &["sqlite_dbpage", "sqlite_*"]).await;
    let lifting_writer = local_session(&file.0, &["sqlite_dbpage", "sqlite_*"]).await;
    for sql in DBPAGE_READS {
        for s in [&session, &lifting] {
            match s.run_read_only(sql, &limits()).await {
                Err(ReadError::Rejected(reason)) => dbpage_refused(&reason, sql),
                other => panic!("{sql}: {other:?}"),
            }
        }
    }
    for sql in DBPAGE_WRITES
        .iter()
        .chain(&["insert into t (id, v) select pgno, 'x' from sqlite_dbpage"])
    {
        for s in [&writer, &lifting_writer] {
            match s.run_unattended_write(sql, &write_limits()).await {
                Err(WriteError::Rejected(reason)) => dbpage_refused(&reason, sql),
                other => panic!("{sql}: {other:?}"),
            }
        }
    }
    let lifting = local_session(&file.0, &["sha3*", "pragma_*", "dbstat"]).await;
    for (sql, why) in REFUSED_READS {
        for s in [&session, &lifting] {
            match s.run_read_only(sql, &limits()).await {
                Err(ReadError::Rejected(reason)) => {
                    assert!(reason.contains(why), "{sql}: {reason}")
                }
                other => panic!("{sql}: {other:?}"),
            }
        }
        let write = format!("insert into t (id, v) select 9, 'x' where exists ({sql})");
        match writer.run_unattended_write(&write, &write_limits()).await {
            Err(WriteError::Rejected(reason)) => assert!(reason.contains(why), "{write}: {reason}"),
            other => panic!("{write}: {other:?}"),
        }
    }
    // Nothing refused was written.
    assert_eq!(
        column(&session, "select count(*) from t").await.unwrap(),
        ["2"]
    );

    // A connection's entry lets the check pass; the engine then answers for itself (the bundled
    // SQLite has no such function). It never allows a refused name.
    let listed = local_session(&file.0, &["my_*", "readfile"]).await;
    match listed.run_read_only("select my_func(1)", &limits()).await {
        Err(ReadError::Database(e)) => assert!(e.to_string().contains("no such function"), "{e}"),
        other => panic!("{other:?}"),
    }
    reaches_outside(
        listed
            .run_read_only("select readfile('x')", &limits())
            .await,
        "readfile",
    );
    // The person's own statements keep today's check.
    assert!(
        column(&session, "select lower(v) from t where id = 1")
            .await
            .is_ok()
    );
}

// ---------------------------------------------------------------------------------------
// SQLite on a server (ADR-018), through the Docker bastion and `sqlitehost`.
// ---------------------------------------------------------------------------------------

struct AcceptHosts;

#[async_trait]
impl Interaction for AcceptHosts {
    async fn confirm_unknown_host(&self, _host: &HostInfo) -> bool {
        true
    }

    async fn ask_secret(&self, _request: &SecretRequest) -> Option<Secret> {
        None
    }
}

/// A trusted repository with the tunnel to `sqlitehost` and a connection to its `other.db`,
/// which tests only read: every write here is refused before it is sent.
async fn open_remote(addr: &str) -> (OpenConnection, PathBuf) {
    let base = std::env::temp_dir().join(format!(
        "spelaion-agent-functions-remote-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("repo/.spelaion/tunnels")).unwrap();
    std::fs::create_dir_all(base.join("repo/.spelaion/connections")).unwrap();
    std::fs::create_dir_all(base.join("user")).unwrap();
    let (host, port) = addr.rsplit_once(':').unwrap();
    let identity = format!(
        "'{}'",
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testing/docker/keys/id_ed25519")
            .display()
    );
    std::fs::write(
        base.join("repo/.spelaion/tunnels/server.toml"),
        format!(
            "schema_version = 1\n\n[[hops]]\nhost = \"{host}\"\nport = {port}\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n\n[[hops]]\nhost = \"sqlitehost\"\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        base.join("repo/.spelaion/connections/shop.toml"),
        "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"/home/spelaion/other.db\"\ntunnel = \"server\"\n",
    )
    .unwrap();
    let config = load(Some(&base.join("repo")), &base.join("user"));
    assert!(config.problems.is_empty(), "{:?}", config.problems);
    let mut trust = TrustStore::load(&base.join("user")).unwrap();
    trust.trust(&config).unwrap();
    let resolved = Resolver::new(&config, &trust, &SystemBackend)
        .resolve(&ConnectionId {
            source: Source::Workspace,
            path: "shop".into(),
        })
        .expect("resolving");
    let open = open_connection(
        resolved,
        &Engines::builtin(),
        OpenOptions {
            tunnels: Arc::new(TunnelPool::new()),
            known_hosts: KnownHosts {
                team_files: Vec::new(),
                user_file: None,
                app_file: base.join("user/known_hosts"),
            },
            interaction: Arc::new(AcceptHosts),
            password: None,
            read_only_session: false,
        },
        Arc::new(ResultStore::new()),
    )
    .await
    .expect("opening the remote file");
    (open, base)
}

#[tokio::test]
async fn agent_functions_sqlite_on_a_server_list_matches_the_shell_and_is_enforced() {
    let _turn = crate::serial::file_turn(module_path!());
    let Ok(addr) = std::env::var("SPELAION_TEST_SSH") else {
        eprintln!("SPELAION_TEST_SSH not set: SQLite's list on a server not tested");
        return;
    };
    let (open, base) = open_remote(&addr).await;
    let session = &open.session;

    // The shell's catalog, asked by the person's statements: every listed name the shell should
    // have is there.
    let functions: BTreeSet<String> = column(
        session,
        "select distinct name from pragma_function_list order by 1",
    )
    .await
    .unwrap()
    .into_iter()
    .collect();
    assert!(functions.contains("readfile"), "the shell's own functions");
    let mut tables = BTreeSet::new();
    for (name, table) in generated_sqlite_agent_functions("shell") {
        if !table {
            continue;
        }
        let bare = column(session, &format!("select * from \"{name}\" limit 0")).await;
        let with_argument = column(session, &format!("select * from \"{name}\"(1) limit 0")).await;
        if bare.is_ok() || with_argument.is_ok() {
            tables.insert(name.to_string());
        }
    }
    let missing = missing("shell", &functions, &tables);
    assert!(
        missing.is_empty(),
        "listed, and not in the server's sqlite3 shell: {missing:?}"
    );

    // Agents: listed built-ins pass, the shell's math functions and generate_series included.
    for sql in [
        "select lower(name), count(*) from product group by 1",
        "select key, value from json_each('[1, 2]')",
        "select name from pragma_table_info('product')",
        "select sqrt(16.0), pow(2, 3), floor(1.5)",
        "select value from generate_series(1, 3)",
        "select \"UPPER\"(name) from product",
    ] {
        if let Err(e) = session.run_read_only(sql, &limits()).await {
            panic!("{sql}: {e}");
        }
    }
    // The shell's file functions and load_extension keep their refusal; its other own functions
    // are off the list.
    for sql in [
        "select readfile('/etc/passwd')",
        "select writefile('/tmp/agent', 'x')",
        "select edit('x', 'vi')",
        "select load_extension('/tmp/x.so')",
    ] {
        reaches_outside(session.run_read_only(sql, &limits()).await, sql);
    }
    for (sql, name) in [
        ("select usleep(1000)", "usleep"),
        (
            "select shell_add_schema('x', 'main', 't')",
            "shell_add_schema",
        ),
        ("select * from fsdir('/etc')", "fsdir"),
        ("select sha3(name) from product", "sha3"),
        ("select decimal_add('1', '2')", "decimal_add"),
        ("select my_func(1)", "my_func"),
    ] {
        not_listed(session.run_read_only(sql, &limits()).await, sql, name);
    }
    for (sql, refused) in [
        (
            "insert into product (name) values (readfile('/etc/passwd'))",
            "reaches outside",
        ),
        (
            "update product set name = sha3_query('select 1') where id = 1",
            "sha3_query()",
        ),
    ] {
        match session.run_unattended_write(sql, &write_limits()).await {
            Err(WriteError::Rejected(reason) | WriteError::FunctionNotListed(reason)) => {
                assert!(reason.contains(refused), "{sql}: {reason}")
            }
            other => panic!("{sql}: {other:?}"),
        }
    }
    // `sqlite_dbpage`: this shell has it, and it would hand out the file's raw pages, deleted
    // rows included. Refused to agents however it is written, and no entry lifts it (SDB-492).
    // The person's own statements read it (so the shell has it): the refusal is for agents only.
    let pages = column(session, "select count(*) from sqlite_dbpage")
        .await
        .expect("the person reads sqlite_dbpage");
    assert_ne!(pages, ["0"]);
    for sql in DBPAGE_READS {
        match session.run_read_only(sql, &limits()).await {
            Err(ReadError::Rejected(reason)) => dbpage_refused(&reason, sql),
            other => panic!("{sql}: {other:?}"),
        }
    }
    for sql in DBPAGE_WRITES
        .iter()
        .chain(&["insert into product (name) select data from sqlite_dbpage"])
    {
        match session.run_unattended_write(sql, &write_limits()).await {
            Err(WriteError::Rejected(reason)) => dbpage_refused(&reason, sql),
            other => panic!("{sql}: {other:?}"),
        }
    }
    for (sql, why) in REFUSED_READS {
        match session.run_read_only(sql, &limits()).await {
            Err(ReadError::Rejected(reason)) => assert!(reason.contains(why), "{sql}: {reason}"),
            other => panic!("{sql}: {other:?}"),
        }
        let write = format!("insert into product (name) select 'x' where exists ({sql})");
        match session.run_unattended_write(&write, &write_limits()).await {
            Err(WriteError::Rejected(reason)) => assert!(reason.contains(why), "{write}: {reason}"),
            other => panic!("{write}: {other:?}"),
        }
    }
    // The session is still there: nothing refused reached the shell, which `-safe` would end.
    assert!(
        session
            .run_read_only("select count(*) from product", &limits())
            .await
            .is_ok()
    );
    let _ = std::fs::remove_dir_all(&base);
}
