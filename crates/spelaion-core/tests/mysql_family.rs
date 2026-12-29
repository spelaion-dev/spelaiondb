//! Servers that speak MySQL's protocol, through the MySQL connection and its plugin (SDB-170),
//! each against its own image in `testing/docker/mysql-family`:
//!
//! - TiDB (`SPELAION_TEST_TIDB`), OceanBase (`SPELAION_TEST_OCEANBASE`) and SingleStore
//!   (`SPELAION_TEST_SINGLESTORE`) connect, browse, follow transactions, cancel with
//!   `KILL QUERY` and bind a read's values;
//! - OceanBase keeps read-only connections and agents' reads from writing with its own
//!   barriers; TiDB and SingleStore are recognised and get neither;
//! - StarRocks (`SPELAION_TEST_STARROCKS`) answers as MySQL with only its release as its comment:
//!   it is recognised by its own `current_version()` (SDB-310) and gets no read-only connection,
//!   agents, streaming reads, manual commit, edits or imports, since its transactions open
//!   nothing;
//! - Databend (`SPELAION_TEST_DATABEND_MYSQL`) accepts MySQL's read-only transaction and session and
//!   writes anyway: it is recognised by its version and gets neither (SDB-350).
//! - GreptimeDB (`SPELAION_TEST_GREPTIME_MYSQL`, the main project's `greptime` service, which CI
//!   runs) is browsed, keyed by its time index, edited by that key and cancelled (SDB-344), and
//!   its ignored transactions get it neither barrier (SDB-343). The data search alone runs
//!   there, over base tables only (ADR-091), and these tests try to get around that.
//!
//! Each variable is `host:port`; a server without one is skipped, which does not count as
//! tested.

mod engines;
mod support;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use spelaion_config::{
    ConnectionId, ResolvedConnection, Resolver, Safeguards, Source, SystemBackend, TrustStore, load,
};
use spelaion_core::{
    CellInput, CoreEvent, CsvOptions, DEFAULT_BATCH_ROWS, DataSearchError, DataSearchEvent,
    DataSearchOptions, DataSearchRequest, DataSearchSummary, EditError, Engines, ExportError,
    ExportFormat, FilterOp, JobCancel, OpenConnection, OpenError, OpenOptions, ReadError,
    ReadLimits, ResultId, ResultStore, RowChange, SearchHit, SearchTable, ServerFamily,
    StreamExport, TableOutcome, TablePage, TableStatus, TextEncoding, TunnelPool, apply_edits,
    bind_params, count_table_rows, data_search, edit_statements, export_query, open_connection,
    open_data_search_connection, query_pages_exactly, table_page_sql_by_key, value_condition,
};
use spelaion_driver_api::{
    ExecEvent, ExecOptions, LogicalType, NameFilter, Secret, TransactionState, Value,
    bound_placeholder,
};
use spelaion_ssh::{KnownHosts, NonInteractive};

fn unique(prefix: &str) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "{prefix}_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    )
}

/// A server of the family, as its image starts.
struct Server {
    label: &'static str,
    var: &'static str,
    password: Option<&'static str>,
    family: ServerFamily,
    /// What a table of its needs after its columns.
    table_options: &'static str,
    database: Option<&'static str>,
}

const TIDB: Server = Server {
    label: "TiDB",
    var: "SPELAION_TEST_TIDB",
    password: None,
    family: ServerFamily::TiDb,
    table_options: "",
    database: None,
};
const OCEANBASE: Server = Server {
    label: "OceanBase",
    var: "SPELAION_TEST_OCEANBASE",
    password: None,
    family: ServerFamily::OceanBase,
    table_options: "",
    database: None,
};
const SINGLESTORE: Server = Server {
    label: "SingleStore",
    var: "SPELAION_TEST_SINGLESTORE",
    password: Some("spelaion"),
    family: ServerFamily::SingleStore,
    table_options: "",
    database: None,
};
// StarRocks says it is MySQL 8.0.33; its `current_version()` tells it apart (SDB-310).
const STARROCKS: Server = Server {
    label: "StarRocks",
    var: "SPELAION_TEST_STARROCKS",
    password: None,
    family: ServerFamily::StarRocks,
    table_options: " properties ('replication_num' = '1')",
    database: None,
};

const GREPTIME: Server = Server {
    label: "GreptimeDB",
    var: "SPELAION_TEST_GREPTIME_MYSQL",
    password: None,
    family: ServerFamily::GreptimeDb,
    table_options: "",
    database: Some("public"),
};

// Databend says it is MySQL 8.0.90; the rest of its version tells it apart.
const DATABEND: Server = Server {
    label: "Databend",
    var: "SPELAION_TEST_DATABEND_MYSQL",
    password: None,
    family: ServerFamily::Databend,
    table_options: "",
    database: Some("default"),
};

/// The servers that connect and browse through the MySQL plugin.
const CHECKED: [&Server; 3] = [&TIDB, &OCEANBASE, &SINGLESTORE];

impl Server {
    fn addr(&self) -> Option<(String, String)> {
        match std::env::var(self.var) {
            Ok(addr) => {
                let (host, port) = addr.rsplit_once(':').expect("host:port");
                Some((host.to_string(), port.to_string()))
            }
            Err(_) => {
                eprintln!("{} not set: {} skipped", self.var, self.label);
                None
            }
        }
    }

    /// The connection file as the picker's kind writes it: a MySQL connection.
    fn file(&self, read_only: bool) -> Option<String> {
        let (host, port) = self.addr()?;
        let password = match self.password {
            Some(_) => "password = { secret = \"prompt\" }\n",
            None => "",
        };
        let database = self
            .database
            .map_or(String::new(), |name| format!("database = \"{name}\"\n"));
        Some(format!(
            "schema_version = 1\nengine = \"mysql\"\nhost = \"{host}\"\nport = {port}\n\
             user = \"root\"\n{password}{database}tls = {{ mode = \"disable\" }}\nread_only = {read_only}\n"
        ))
    }
}

/// A temporary, trusted repository whose connections the tests write.
struct Workspace {
    base: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let base = std::env::temp_dir().join(unique("spelaion-mysql-family"));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("repo/.spelaion/connections")).unwrap();
        std::fs::create_dir_all(base.join("user")).unwrap();
        Self { base }
    }

    async fn open(
        &self,
        server: &Server,
        read_only: bool,
        read_only_session: bool,
    ) -> Option<Result<OpenConnection, OpenError>> {
        let (resolved, options) = self.prepared(server, read_only, read_only_session)?;
        let results = Arc::new(ResultStore::new());
        Some(open_connection(resolved, &Engines::builtin(), options, results).await)
    }

    /// The session the app opens for a data search.
    async fn open_search(
        &self,
        server: &Server,
        read_only: bool,
    ) -> Option<Result<OpenConnection, OpenError>> {
        let (resolved, options) = self.prepared(server, read_only, true)?;
        let results = Arc::new(ResultStore::new());
        Some(open_data_search_connection(resolved, &Engines::builtin(), options, results).await)
    }

    fn prepared(
        &self,
        server: &Server,
        read_only: bool,
        read_only_session: bool,
    ) -> Option<(ResolvedConnection, OpenOptions)> {
        let content = server.file(read_only)?;
        let id = unique("conn");
        std::fs::write(
            self.base
                .join(format!("repo/.spelaion/connections/{id}.toml")),
            content,
        )
        .unwrap();
        let config = load(Some(&self.base.join("repo")), &self.base.join("user"));
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let mut trust = TrustStore::load(&self.base.join("user")).unwrap();
        trust.trust(&config).unwrap();
        let resolved = Resolver::new(&config, &trust, &SystemBackend)
            .resolve(&ConnectionId {
                source: Source::Workspace,
                path: id,
            })
            .expect("resolving");
        let options = OpenOptions {
            tunnels: Arc::new(TunnelPool::new()),
            known_hosts: KnownHosts {
                team_files: Vec::new(),
                user_file: None,
                app_file: self.base.join("user/known_hosts"),
            },
            interaction: Arc::new(NonInteractive),
            password: server.password.map(Secret::new),
            read_only_session,
        };
        Some((resolved, options))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// Runs `sql` as the user would; `Err` with the first error.
async fn run(open: &OpenConnection, sql: &str) -> Result<(), String> {
    let mut events = open.session.run_script(sql);
    while let Some(event) = events.next().await {
        if let CoreEvent::StatementFailed { error, .. } = event {
            return Err(error.message);
        }
    }
    Ok(())
}

/// The first error of `sql` sent straight to the driver, around the core's checks.
async fn engine_error(open: &OpenConnection, sql: &str) -> Option<String> {
    let mut events = match open
        .session
        .connection()
        .execute(sql, &ExecOptions::default())
        .await
    {
        Ok(events) => events,
        Err(e) => return Some(e.to_string()),
    };
    while let Some(event) = events.next().await {
        match event {
            Ok(ExecEvent::Done { .. }) => break,
            Ok(_) => {}
            Err(e) => return Some(e.to_string()),
        }
    }
    None
}

fn csv() -> StreamExport {
    StreamExport {
        format: ExportFormat::Csv,
        header: true,
        csv: CsvOptions {
            delimiter: ';',
            null_text: "NULL".into(),
            escape_formulas: true,
        },
        encoding: TextEncoding::Utf8,
        gzip: false,
        sql: spelaion_core::SqlOptions::default(),
        json: spelaion_core::JsonOptions::default(),
        columns: None,
        batch_size: DEFAULT_BATCH_ROWS,
    }
}

async fn export(open: &OpenConnection, sql: &str) -> Result<u64, ExportError> {
    let path = std::env::temp_dir().join(format!("{}.csv", unique("sdb-mysql-family")));
    let result = export_query(
        &open.session,
        sql,
        &Safeguards::default(),
        false,
        &path,
        &csv(),
        &JobCancel::new(),
        &|_| {},
    )
    .await;
    let _ = std::fs::remove_file(&path);
    result.map(|summary| summary.rows)
}

/// The explorer's calls, transactions, `KILL QUERY` and a bound read on each server.
#[tokio::test]
async fn checked_servers_connect_browse_and_cancel() {
    for server in CHECKED {
        let ws = Workspace::new();
        let Some(open) = ws.open(server, false, false).await else {
            continue;
        };
        let label = server.label;
        let open = open.unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(
            open.session.server_family(),
            Some(&server.family),
            "{label}"
        );
        let db = unique("sdb170");
        let options = server.table_options;
        run(
            &open,
            &format!(
                "create database {db};
                 create table {db}.parent (id int primary key, name varchar(20)){options};
                 create table {db}.child (id int primary key, parent int){options};
                 create view {db}.v as select id, name from {db}.parent;
                 insert into {db}.parent values (1, 'one'), (2, 'two');"
            ),
        )
        .await
        .unwrap_or_else(|e| panic!("{label}: {e}"));
        let checks = async {
            let conn = open.session.connection();
            assert!(
                conn.list_databases().await.unwrap().contains(&db),
                "{label}"
            );
            let objects = conn.list_objects(&db).await.unwrap();
            for name in ["parent", "child", "v"] {
                assert!(
                    objects.iter().any(|o| o.name == name),
                    "{label}: {name} in {objects:?}"
                );
            }
            // SingleStore has no CHECK catalog: the table is read without one.
            let child = conn.describe_table(&db, "child").await.unwrap();
            let columns: Vec<_> = child.columns.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(columns, ["id", "parent"], "{label}");
            assert_eq!(child.primary_key, ["id"], "{label}");
            let all = conn.list_columns(&db).await.unwrap();
            assert!(
                all.iter().any(|c| c.table == "parent" && c.name == "name"),
                "{label}"
            );
            // SingleStore has no `mysql` database: it lists no accounts.
            conn.list_server_objects().await.unwrap();
            let view = conn.relation_definition(&db, "v").await.unwrap();
            assert!(
                view.to_ascii_uppercase().contains("VIEW"),
                "{label}: {view}"
            );

            // A read with a bound value, as the data search runs it.
            let mut events = conn
                .execute_bound(
                    &format!(
                        "select id from {db}.parent where name = {}",
                        bound_placeholder("mysql", 1)
                    ),
                    vec!["two".into()],
                    &ExecOptions::default(),
                )
                .await
                .unwrap_or_else(|e| panic!("{label}: {e}"));
            let mut rows = 0;
            while let Some(event) = events.next().await {
                match event {
                    Ok(ExecEvent::Batch(batch)) => rows += batch.num_rows(),
                    Ok(_) => {}
                    Err(e) => panic!("{label}: {e}"),
                }
            }
            assert_eq!(rows, 1, "{label}");

            run(&open, "start transaction").await.unwrap();
            assert_eq!(
                conn.transaction_state().await.unwrap(),
                TransactionState::Open,
                "{label}"
            );
            run(&open, "rollback").await.unwrap();
            assert_eq!(
                conn.transaction_state().await.unwrap(),
                TransactionState::Idle,
                "{label}"
            );

            // `KILL QUERY` from a second connection, sent again until the run ends.
            let session = &open.session;
            let started = Instant::now();
            let sleep = session
                .run_script("select sleep(30)")
                .collect::<Vec<CoreEvent>>();
            tokio::pin!(sleep);
            tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    tokio::select! {
                        events = &mut sleep => break events,
                        _ = tokio::time::sleep(Duration::from_millis(500)) => {
                            session.cancel().await.unwrap_or_else(|e| panic!("{label}: {e}"));
                        }
                    }
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{label}: the cancel did not stop the statement"));
            assert!(started.elapsed() < Duration::from_secs(20), "{label}");
        };
        checks.await;
        run(&open, &format!("drop database {db}"))
            .await
            .unwrap_or_else(|e| panic!("{label}: {e}"));
        open.close().await;
    }
}

/// OceanBase enforces MySQL's read-only session and transaction: read-only connections,
/// agents' reads and streaming exports run, and a write sent around the core's check fails.
#[tokio::test]
async fn oceanbase_keeps_reads_from_writing() {
    let ws = Workspace::new();
    let Some(owner) = ws.open(&OCEANBASE, false, false).await else {
        return;
    };
    let owner = owner.unwrap();
    let db = unique("sdb170_ro");
    run(
        &owner,
        &format!("create database {db}; create table {db}.t (id int primary key)"),
    )
    .await
    .unwrap();

    let ro = ws.open(&OCEANBASE, true, false).await.unwrap().unwrap();
    let error = engine_error(&ro, &format!("insert into {db}.t values (1)"))
        .await
        .expect("the read-only session wrote");
    assert!(error.contains("READ ONLY"), "{error}");
    ro.close().await;

    let agent = ws.open(&OCEANBASE, true, true).await.unwrap().unwrap();
    let read = agent
        .session
        .run_read_only(&format!("select id from {db}.t"), &ReadLimits::default())
        .await
        .unwrap();
    assert!(read.rows.is_empty());
    agent.close().await;

    assert_eq!(
        export(&owner, &format!("select id from {db}.t"))
            .await
            .unwrap(),
        0
    );
    run(&owner, "start transaction read only").await.unwrap();
    let error = engine_error(&owner, &format!("insert into {db}.t values (1)"))
        .await
        .expect("START TRANSACTION READ ONLY let an INSERT through");
    assert!(error.contains("READ ONLY"), "{error}");
    run(&owner, "rollback").await.unwrap();

    run(&owner, &format!("drop database {db}")).await.unwrap();
    owner.close().await;
}

/// Searches `value` in `tables` of `db` on `open`, with each table's outcome.
async fn search(
    open: &OpenConnection,
    value: &str,
    tables: &[(&str, &str)],
    options: DataSearchOptions,
) -> (
    Result<DataSearchSummary, DataSearchError>,
    Vec<TableOutcome>,
) {
    let request = DataSearchRequest {
        value: value.into(),
        tables: tables
            .iter()
            .map(|(schema, table)| SearchTable {
                schema: (*schema).into(),
                table: (*table).into(),
            })
            .collect(),
        options,
    };
    let outcomes = std::sync::Mutex::new(Vec::new());
    let summary = data_search(&open.session, &request, &JobCancel::new(), &|event| {
        if let DataSearchEvent::Finished(outcome) = event {
            outcomes.lock().unwrap().push(outcome);
        }
    })
    .await;
    (summary, outcomes.into_inner().unwrap())
}

fn hits(outcome: &TableOutcome) -> &[SearchHit] {
    match &outcome.status {
        TableStatus::Searched { hits, .. } => hits,
        other => panic!("{}: {other:?}", outcome.table),
    }
}

/// TiDB, SingleStore, GreptimeDB, Databend and StarRocks are recognised and get no read-only
/// connection, no agents' reads and no streaming reads. The data search is refused on every one
/// but GreptimeDB (ADR-091), whose search session runs nothing else.
#[tokio::test]
async fn servers_without_a_barrier_get_no_read_only_mode_nor_agents() {
    for server in [&TIDB, &SINGLESTORE, &GREPTIME, &DATABEND, &STARROCKS] {
        let ws = Workspace::new();
        let Some(read_only) = ws.open(server, true, false).await else {
            continue;
        };
        let label = server.label;
        match read_only {
            Err(OpenError::NoReadOnlyBarrier(reason)) => {
                assert!(reason.contains(label), "{label}: {reason}");
                assert!(
                    reason.contains("SET SESSION TRANSACTION READ ONLY"),
                    "{label}: {reason}"
                );
            }
            Err(other) => panic!("{label}: {other}"),
            Ok(_) => panic!("{label}: a read-only connection opened"),
        }
        match ws.open(server, false, true).await.unwrap() {
            Err(OpenError::NoReadOnlyBarrier(reason)) => {
                assert!(
                    reason.contains("START TRANSACTION READ ONLY"),
                    "{label}: {reason}"
                )
            }
            Err(other) => panic!("{label}: {other}"),
            Ok(_) => panic!("{label}: a session that only reads opened"),
        }
        let open = ws.open(server, false, false).await.unwrap().unwrap();
        assert_eq!(
            open.session.server_family(),
            Some(&server.family),
            "{label}"
        );
        match open
            .session
            .run_read_only("select 1", &ReadLimits::default())
            .await
        {
            Err(ReadError::Unsupported(reason)) => assert!(reason.contains(label), "{label}"),
            other => panic!("{label}: {other:?}"),
        }
        match export(&open, "select 1").await {
            Err(ExportError::Invalid(reason)) => {
                assert!(
                    reason.contains("does not enforce read-only transactions"),
                    "{label}"
                )
            }
            other => panic!("{label}: {other:?}"),
        }
        // The data search's own session, and a search sent to an ordinary one.
        let searching = ws.open_search(server, false).await.unwrap();
        let table = [("information_schema", "tables")];
        let (summary, outcomes) =
            search(&open, "tables", &table, DataSearchOptions::default()).await;
        if server.family == ServerFamily::GreptimeDb {
            let searching = searching.unwrap_or_else(|e| panic!("{label}: {e}"));
            assert!(matches!(outcomes[0].status, TableStatus::NotSearched(_)));
            assert!(matches!(
                searching
                    .session
                    .run_read_only("select 1", &ReadLimits::default())
                    .await,
                Err(ReadError::Unsupported(_))
            ));
            assert!(matches!(
                export(&searching, "select 1").await,
                Err(ExportError::Invalid(_))
            ));
            searching.close().await;
        } else {
            match searching {
                Err(OpenError::NoReadOnlyBarrier(reason)) => {
                    assert!(reason.contains(label), "{label}: {reason}")
                }
                Err(other) => panic!("{label}: {other}"),
                Ok(_) => panic!("{label}: a data search's session opened"),
            }
            match summary {
                // What cannot bind a value is refused before that.
                Err(DataSearchError::Unsupported) => assert!(outcomes.is_empty(), "{label}"),
                Err(other) => panic!("{label}: {other}"),
                Ok(summary) => {
                    assert_eq!(summary.statements, Vec::<String>::new(), "{label}");
                    match &outcomes[0].status {
                        TableStatus::Failed(reason) => assert!(
                            reason.contains("does not enforce read-only transactions"),
                            "{label}: {reason}"
                        ),
                        other => panic!("{label}: {other:?}"),
                    }
                }
            }
        }
        // A read-only connection gets no data search either.
        assert!(
            matches!(
                ws.open_search(server, true).await.unwrap(),
                Err(OpenError::NoReadOnlyBarrier(_))
            ),
            "{label}"
        );
        open.close().await;
    }
}

/// The transaction's spelling is accepted, but a write reaches disk and rollback does not
/// undo it. Protected reads must be refused by the core even on an ordinary writable tab.
#[tokio::test]
async fn greptime_read_only_transaction_does_not_stop_writes() {
    let ws = Workspace::new();
    let Some(open) = ws.open(&GREPTIME, false, false).await else {
        return;
    };
    let open = open.unwrap();
    let table = unique("sdb_greptime_barrier");
    run(
        &open,
        &format!("create table public.{table} (ts timestamp time index, reading double)"),
    )
    .await
    .unwrap();
    let rows = support::cleaning_up(
        async {
            assert!(
                engine_error(&open, "start transaction read only")
                    .await
                    .is_none()
            );
            assert!(
                engine_error(
                    &open,
                    &format!("insert into public.{table} values ('2026-11-15 00:00:00', 1.5)")
                )
                .await
                .is_none()
            );
            assert!(engine_error(&open, "rollback").await.is_none());
            let mut events = open
                .session
                .connection()
                .execute(
                    &format!("select * from public.{table}"),
                    &ExecOptions::default(),
                )
                .await
                .unwrap();
            let mut rows = 0;
            while let Some(event) = events.next().await {
                if let ExecEvent::Batch(batch) = event.unwrap() {
                    rows += batch.num_rows();
                }
            }
            rows
        },
        |panicked| {
            let session = &open.session;
            let drop_table = format!("drop table if exists public.{table}");
            async move {
                support::run_cleanup("GreptimeDB", session, &[drop_table], panicked).await;
            }
        },
    )
    .await;
    open.close().await;
    assert_eq!(
        rows, 1,
        "GreptimeDB unexpectedly enforced its transaction barrier"
    );
}

/// Runs `sql` and returns its stored result.
async fn stored(open: &OpenConnection, sql: &str) -> ResultId {
    let mut found = None;
    let mut events = open.session.run_script(sql);
    while let Some(event) = events.next().await {
        match event {
            CoreEvent::ResultStarted { result, .. } => found = Some(result),
            CoreEvent::StatementFailed { error, .. } => panic!("{sql}: {}", error.message),
            _ => {}
        }
    }
    found.unwrap_or_else(|| panic!("{sql}: no result"))
}

/// Every row of a stored result, each value as text.
fn rows_of(open: &OpenConnection, id: ResultId) -> Vec<Vec<String>> {
    let stored = open.session.results().get(id).unwrap();
    let stored = stored.read().unwrap();
    (0..stored.rows())
        .map(|row| {
            (0..stored.schema().columns.len())
                .map(|column| match stored.value_at(row, column).unwrap() {
                    Value::Text(text) => text,
                    other => other.to_string(),
                })
                .collect()
        })
        .collect()
}

/// GreptimeDB as a MySQL connection (SDB-344): the explorer's calls work without the catalog
/// tables it lacks; a table's rows are identified by their primary key and time index (a
/// second insert with both replaces the row), and an append-only table, which keeps equal rows,
/// has no key; the table data tab's pages are ordered by that key, and the editor never pages a
/// query by it (a timestamp's literal may not compare exactly, ADR-054); imports, which it cannot
/// bind, are refused; and a long query is cancelled.
#[tokio::test]
async fn greptime_is_browsed_and_edited_by_its_time_index_and_cancelled() {
    let ws = Workspace::new();
    let Some(open) = ws.open(&GREPTIME, false, false).await else {
        return;
    };
    let open = open.unwrap();
    assert_eq!(
        open.session.server_family(),
        Some(&ServerFamily::GreptimeDb)
    );
    let db = unique("sdb344");
    run(&open, &format!("create database {db}")).await.unwrap();
    support::cleaning_up(
        async {
            // 3 hosts × 200 instants, some with milliseconds (a page must start after the
            // exact instant); then (b, 8 s) again, which replaces that row.
            let values: Vec<String> = ["a", "b", "c"]
                .iter()
                .flat_map(|host| {
                    (1..=200)
                        .map(move |s| format!("('{host}', {}, {s}.5)", s * 1000 + (s % 4) * 125))
                })
                .collect();
            run(
                &open,
                &format!(
                    "create table {db}.cpu (host string, ts timestamp(3) time index, \
                        val double, primary key (host));
                     insert into {db}.cpu values {};
                     insert into {db}.cpu values ('b', 8000, 80.5);
                     create table {db}.logs (host string, ts timestamp(3) time index, \
                        msg string, primary key (host)) with (append_mode = 'true');
                     insert into {db}.logs values ('a', 1000, 'x'), ('a', 1000, 'x');",
                    values.join(", ")
                ),
            )
            .await
            .unwrap();
            let conn = open.session.connection();

            // The explorer.
            assert!(conn.list_databases().await.unwrap().contains(&db));
            let objects = conn.list_objects(&db).await.unwrap();
            for name in ["cpu", "logs"] {
                assert!(objects.iter().any(|o| o.name == name), "{name}");
            }
            assert!(conn.list_schema_objects(&db).await.unwrap().is_empty());
            assert!(conn.list_server_objects().await.unwrap().is_empty());
            let cpu = conn.describe_table(&db, "cpu").await.unwrap();
            let columns: Vec<_> = cpu.columns.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(columns, ["host", "ts", "val"]);
            assert_eq!(cpu.primary_key, ["host", "ts"]);
            assert!(
                conn.describe_table(&db, "logs")
                    .await
                    .unwrap()
                    .primary_key
                    .is_empty()
            );
            let all = conn.list_columns(&db).await.unwrap();
            assert!(all.iter().any(|c| c.table == "cpu" && c.name == "val"));

            // Values as the server writes them (whole seconds without their milliseconds).
            let id = stored(
                &open,
                &format!(
                    "select host, ts, val from {db}.cpu \
                     where host = 'b' and ts >= 7000 and ts <= 8000 order by ts"
                ),
            )
            .await;
            assert_eq!(
                rows_of(&open, id),
                [
                    ["b", "1970-01-01 00:00:07.375", "7.5"],
                    ["b", "1970-01-01 00:00:08", "80.5"]
                ]
            );
            open.session.results().remove(id);
            let id = stored(&open, &format!("select * from {db}.cpu order by host, ts")).await;
            let ordered = rows_of(&open, id);
            open.session.results().remove(id);
            assert_eq!(ordered.len(), 600);

            // The editor's query pages need a key whose literals compare exactly (ADR-054): a
            // GreptimeDB key always ends with its time index, a timestamp, so its queries run as
            // written; an append-only table has no key at all.
            for table in ["cpu", "logs"] {
                assert!(
                    !query_pages_exactly(
                        &open.session,
                        &format!("select * from {db}.{table}"),
                        &[]
                    )
                    .await,
                    "{table}"
                );
            }

            // The table data tab's page, ordered by the key.
            let page = table_page_sql_by_key(
                &open.session,
                &TablePage {
                    schema: db.clone(),
                    name: "cpu".into(),
                    filter: String::new(),
                    order_by: String::new(),
                    limit: 3,
                    offset: 200,
                },
            )
            .await
            .unwrap();
            assert!(page.contains("`host`, `ts`"), "{page}");
            let id = stored(&open, &page).await;
            let rows = rows_of(&open, id);
            assert_eq!(rows, ordered[200..203]);

            // An edit of that page addresses one row by host and time: deleting the first row
            // shown deletes it alone, not the host's other 199. GreptimeDB has no UPDATE, so a
            // changed cell fails with its error.
            let target = open.session.edit_target().await.unwrap();
            let edits = |changes: &[RowChange]| {
                let stored = open.session.results().get(id).unwrap();
                let stored = stored.read().unwrap();
                edit_statements(&target, &cpu, &stored, changes).unwrap()
            };
            let delete = edits(&[RowChange::Delete { row: 0 }]);
            assert_eq!(apply_edits(&open.session, &delete).await, Ok(1));
            let id_after =
                stored(&open, &format!("select * from {db}.cpu order by host, ts")).await;
            let after = rows_of(&open, id_after);
            open.session.results().remove(id_after);
            let mut expected = ordered.clone();
            expected.remove(200);
            assert_eq!(after, expected);
            let update = edits(&[RowChange::Update {
                row: 1,
                values: vec![(2, CellInput::Text("1.0".into()))],
            }]);
            assert!(
                matches!(
                    apply_edits(&open.session, &update).await,
                    Err(EditError::Failed { index: 1, .. })
                ),
                "{update:?}"
            );
            // GreptimeDB accepts BEGIN and ignores it: a delete followed by that update used
            // to keep the delete although the app said it rolled back. Several changes at
            // once are refused before anything runs (SDB-354).
            let both = edits(&[
                RowChange::Delete { row: 0 },
                RowChange::Update {
                    row: 1,
                    values: vec![(2, CellInput::Text("1.0".into()))],
                },
            ]);
            match apply_edits(&open.session, &both).await {
                Err(EditError::NotAtomic(reason)) => {
                    assert!(reason.contains("GreptimeDB"), "{reason}")
                }
                other => panic!("{other:?}"),
            }
            let id_kept = stored(&open, &format!("select * from {db}.cpu order by host, ts")).await;
            assert_eq!(rows_of(&open, id_kept), expected, "nothing was applied");
            open.session.results().remove(id_kept);
            open.session.results().remove(id);

            // An import binds every value as text, which GreptimeDB's prepared inserts do not
            // convert: the plugin says it cannot do it, so it is refused before it runs. A
            // read's values do bind.
            let capabilities = conn.capabilities();
            assert!(capabilities.bound_params);
            assert!(!capabilities.insert_rows);

            // A long query, cancelled by its process id.
            let session = &open.session;
            let started = Instant::now();
            let long = session
                .run_script(
                    "select count(*) from generate_series(1, 100000000) a, \
                     generate_series(1, 1000) b",
                )
                .collect::<Vec<CoreEvent>>();
            tokio::pin!(long);
            let events = tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    tokio::select! {
                        events = &mut long => break events,
                        _ = tokio::time::sleep(Duration::from_millis(500)) => {
                            session.cancel().await.unwrap();
                        }
                    }
                }
            })
            .await
            .expect("the cancel did not stop the statement");
            assert!(started.elapsed() < Duration::from_secs(30));
            assert!(
                events
                    .iter()
                    .any(|e| matches!(e, CoreEvent::StatementFailed { .. })),
                "{events:?}"
            );
            // The session goes on.
            run(&open, "select 1").await.unwrap();
        },
        |panicked| {
            let session = &open.session;
            let drop_db = format!("drop database if exists {db}");
            async move {
                support::run_cleanup("GreptimeDB", session, &[drop_db], panicked).await;
            }
        },
    )
    .await;
    open.close().await;
}

/// The data search on GreptimeDB (ADR-091) finds values in its base tables, by the types its
/// catalog declares, and its hits' filters find their rows again. What could write or is not a
/// table of its own is left out with the reason, and nothing that names it is ever sent.
#[tokio::test]
async fn greptime_is_searched_in_its_base_tables_only() {
    let ws = Workspace::new();
    let Some(open) = ws.open(&GREPTIME, false, false).await else {
        return;
    };
    let open = open.unwrap();
    let db = unique("sdb355");
    run(&open, &format!("create database {db}")).await.unwrap();
    let searching = ws.open_search(&GREPTIME, false).await.unwrap().unwrap();
    support::cleaning_up(
        async {
            // `odd` has names that hold the placeholder, a quote and a function; bytes that are
            // not UTF-8 in a column the protocol calls text; JSON and a boolean.
            run(
                &open,
                &format!(
                    "create table {db}.odd (`k@spelaion_p1` string, ts timestamp(9) time index, \
                        `flush_table('t')` string, `b``c ?` string, bin varbinary, js json, \
                        flag boolean, n bigint, u bigint unsigned, val double, d decimal(10, 2), \
                        primary key (`k@spelaion_p1`));
                     insert into {db}.odd values \
                        ('Ñandú', 1375123456, 'a needle', 'x', x'ff6e6565646c65', \
                         parse_json('{{\"a\": \"needle\"}}'), true, 42, 42, 42, 42), \
                        ('Ñandú', 1375123457, 'NEEDLE', '$1', x'ff', parse_json('1'), false, \
                         1, 1, 1.5, 1.5);
                     create table {db}.logs (ts timestamp(3) time index, msg string, n bigint) \
                        with (append_mode = 'true');
                     insert into {db}.logs values (1000, 'a needle it''s \"here\"', 7), \
                        (1000, 'nothing', 42);
                     create table {db}.dates (ts timestamp(3) time index, flag boolean);
                     create table {db}.phys (ts timestamp time index, val double) \
                        engine = metric with ('physical_metric_table' = '');
                     create table {db}.logi (ts timestamp time index, val double, \
                        host string primary key) engine = metric \
                        with ('on_physical_table' = 'phys');
                     insert into {db}.logi (host, ts, val) values ('needle-host', 1000, 1.0);
                     create view {db}.writes as select flush_table('{db}.odd') as needle;
                     create view {db}.plain as select msg from {db}.logs;"
                ),
            )
            .await
            .unwrap();
            // Another time zone than the server's: a timestamp's filter must still find its row.
            run(&searching, "set time_zone = '+08:00'").await.unwrap();
            run(&open, "set time_zone = '+08:00'").await.unwrap();
            let count = async |table: &str, filter: &str| {
                let sql = format!("select count(*) from {db}.{table} where {filter}");
                let id = stored(&open, &sql).await;
                let rows = rows_of(&open, id);
                open.session.results().remove(id);
                rows[0][0].clone()
            };

            let all = [
                (db.as_str(), "odd"),
                (&db, "writes"),
                (&db, "logs"),
                (&db, "plain"),
                (&db, "dates"),
                (&db, "logi"),
                (&db, "gone"),
                ("information_schema", "tables"),
            ];
            let large = DataSearchOptions {
                large: true,
                ..DataSearchOptions::default()
            };
            let (summary, outcomes) = search(&searching, "Needle", &all, large).await;
            let summary = summary.unwrap();
            assert_eq!(outcomes.len(), all.len());

            let odd = hits(&outcomes[0]);
            assert_eq!(odd.len(), 2, "{odd:?}");
            for hit in odd {
                assert_eq!(hit.key[0], ("k@spelaion_p1".into(), "Ñandú".into()));
                let columns: Vec<_> = hit.matches.iter().map(|m| m.column.as_str()).collect();
                assert_eq!(columns, ["flush_table('t')"]);
                assert_eq!(count("odd", hit.filter.as_deref().unwrap()).await, "1");
            }
            assert!(
                odd.iter()
                    .any(|h| h.key[1].1 == "1970-01-01T00:00:01.375123456Z"
                        && h.matches[0].text.as_deref() == Some("a needle")),
                "{odd:?}"
            );
            // Without a key, the matching value is the filter.
            let logs = hits(&outcomes[2]);
            assert_eq!(logs.len(), 1);
            assert!(logs[0].key.is_empty());
            assert_eq!(count("logs", logs[0].filter.as_deref().unwrap()).await, "1");
            assert_eq!(outcomes[4].status, TableStatus::NoColumns);
            assert_eq!(hits(&outcomes[5]).len(), 1, "a metric engine table");
            for (index, reason) in [(1, "view"), (3, "view"), (6, "no table"), (7, "TEMPORARY")] {
                match &outcomes[index].status {
                    TableStatus::NotSearched(found) => assert!(found.contains(reason), "{found}"),
                    other => panic!("{}: {other:?}", outcomes[index].table),
                }
            }
            assert_eq!(summary.tables, 4, "only what was read");
            assert_eq!(summary.hits, 4);
            // Neither view was named in anything sent, and the value never was.
            for sql in &summary.statements {
                assert!(
                    !sql.contains("`writes`") && !sql.contains("`plain`"),
                    "{sql}"
                );
                assert!(!sql.contains("`information_schema`"), "{sql}");
                assert!(!sql.contains("Needle"), "{sql}");
            }

            // Case, numbers by equality, and values that try to end the text.
            let found = async |value: &str, options: DataSearchOptions| {
                let tables = [(db.as_str(), "odd"), (db.as_str(), "logs")];
                let (summary, outcomes) = search(&searching, value, &tables, options).await;
                summary.unwrap();
                [hits(&outcomes[0]).to_vec(), hits(&outcomes[1]).to_vec()]
            };
            let plain = DataSearchOptions::default();
            let exact = DataSearchOptions {
                case_sensitive: true,
                ..plain.clone()
            };
            assert_eq!(found("NEEDLE", exact).await.map(|h| h.len()), [1, 0]);
            assert_eq!(found("ñANDÚ", plain.clone()).await.map(|h| h.len()), [2, 0]);
            let numbers = DataSearchOptions {
                numbers: true,
                ..plain.clone()
            };
            let [odd, logs] = found("42", numbers.clone()).await;
            let columns: Vec<_> = odd[0].matches.iter().map(|m| m.column.as_str()).collect();
            assert_eq!((odd.len(), columns), (1, vec!["n", "u", "val", "d"]));
            assert_eq!(logs[0].filter.as_deref(), Some("`n` = 42"));
            assert_eq!(found("1.5", numbers).await.map(|h| h.len()), [1, 0]);
            assert_eq!(found("$1", plain.clone()).await.map(|h| h.len()), [1, 0]);
            assert_eq!(
                found("it's \"HERE\"", plain.clone()).await.map(|h| h.len()),
                [0, 1]
            );
            for value in [
                "' or 1 = 1 -- ",
                "\" or 1 = 1 -- ",
                "\\' or 1 = 1 -- ",
                "') or flush_table('odd') = 0 or strpos('a', 'a",
                "@spelaion_p1",
            ] {
                assert_eq!(
                    found(value, plain.clone()).await.map(|h| h.len()),
                    [0, 0],
                    "{value}"
                );
            }
        },
        |panicked| {
            let session = &open.session;
            let drops = [
                format!("drop view if exists {db}.writes"),
                format!("drop view if exists {db}.plain"),
                format!("drop table if exists {db}.logi"),
                format!("drop table if exists {db}.phys"),
                format!("drop database if exists {db}"),
            ];
            async move {
                support::run_cleanup("GreptimeDB", session, &drops, panicked).await;
            }
        },
    )
    .await;
    searching.close().await;
    open.close().await;
}

/// Runs `body` on GreptimeDB with a database that `setup` (given its name) filled: an ordinary
/// session, the session a data search runs in, and the database's name.
async fn in_greptime_database(
    setup: impl Fn(&str) -> String,
    body: impl AsyncFnOnce(&OpenConnection, &OpenConnection, &str),
) {
    let ws = Workspace::new();
    let Some(open) = ws.open(&GREPTIME, false, false).await else {
        return;
    };
    let open = open.unwrap();
    let db = unique("sdb726");
    run(&open, &format!("create database {db}")).await.unwrap();
    let searching = ws.open_search(&GREPTIME, false).await.unwrap().unwrap();
    support::cleaning_up(
        async {
            run(&open, &setup(&db)).await.unwrap();
            body(&open, &searching, &db).await;
        },
        |panicked| {
            let session = &open.session;
            let drop_db = format!("drop database if exists {db}");
            async move {
                support::run_cleanup("GreptimeDB", session, &[drop_db], panicked).await;
            }
        },
    )
    .await;
    searching.close().await;
    open.close().await;
}

/// The hits of `value` in one table, each as the columns that match and the rows its filter
/// finds.
async fn hits_and_their_rows(
    open: &OpenConnection,
    searching: &OpenConnection,
    (db, table): (&str, &str),
    value: &str,
    options: &DataSearchOptions,
) -> Vec<(Vec<String>, String)> {
    let (summary, outcomes) = search(searching, value, &[(db, table)], options.clone()).await;
    summary.unwrap();
    let mut found = Vec::new();
    for hit in hits(&outcomes[0]) {
        let filter = hit.filter.as_deref().unwrap_or_else(|| panic!("{hit:?}"));
        let sql = format!("select count(*) from {db}.{table} where {filter}");
        let id = stored(open, &sql).await;
        let rows = rows_of(open, id);
        open.session.results().remove(id);
        let columns = hit.matches.iter().map(|m| m.column.clone()).collect();
        found.push((columns, rows[0][0].clone()));
    }
    found.sort();
    found
}

/// A number is compared as its column's own type (SDB-727, SDB-728): one that does not fit in a
/// column cannot be there and leaves the table's other columns searched, whatever they hold, and
/// a `float` holds the nearest value to what was typed.
#[tokio::test]
async fn greptime_numbers_are_searched_as_their_columns_type() {
    let setup = |db: &str| {
        format!(
            "create table {db}.wide (ts timestamp(3) time index, s string, n double, \
                 d decimal(38, 30), b decimal(38, 0), i bigint);
             insert into {db}.wide values \
                 (1000, 'id 123456789012345678901234', 3.14, 3.14, \
                  12345678901234567890123456789012345, 7), \
                 (2000, 'x', 1.5, 1.5, 42, 42);
             create table {db}.floats (f float, ts timestamp(3) time index, primary key (f));
             insert into {db}.floats values (3.14, 1000), (0.1, 1000), (42, 1000);
             create table {db}.log (ts timestamp(3) time index, f float) \
                 with (append_mode = 'true');
             insert into {db}.log values (1000, 3.14), (1000, 0.1);"
        )
    };
    in_greptime_database(setup, async |open, searching, db| {
        let numbers = DataSearchOptions {
            numbers: true,
            ..DataSearchOptions::default()
        };
        let found = async |table: &str, value: &str| {
            hits_and_their_rows(open, searching, (db, table), value, &numbers).await
        };
        let one = |columns: &[&str]| {
            let columns: Vec<String> = columns.iter().map(|c| c.to_string()).collect();
            vec![(columns, "1".to_string())]
        };
        for (value, columns) in [
            ("123456789012345678901234", &["s"][..]),
            ("12345678901", &["s"]),
            ("42", &["b", "i"]),
            ("42.0", &["b", "i"]),
            ("3.14", &["n", "d"]),
            (" +3.140 ", &["n", "d"]),
            ("1.5", &["n", "d"]),
        ] {
            assert_eq!(found("wide", value).await, one(columns), "{value}");
        }
        assert_eq!(found("wide", "9999999999999999999999999999").await, []);
        for table in ["floats", "log"] {
            for value in ["3.14", "0.1", " +3.140 "] {
                assert_eq!(found(table, value).await, one(&["f"]), "{table}: {value}");
            }
            assert_eq!(found(table, "3.15").await, [], "{table}");
        }
        assert_eq!(found("floats", "42").await, one(&["f"]));
    })
    .await;
}

/// "Contains" and "does not contain" find the right rows, with the characters `LIKE` and the
/// strings give a meaning to in the text (SDB-730).
#[tokio::test]
async fn greptime_contains_filters_find_their_rows() {
    let setup = |db: &str| {
        format!(
            "create table {db}.contains (ts timestamp(3) time index, place string, n int);
             insert into {db}.contains values (1000, '50%_a!', 42), (2000, '50xya!', 142), \
                 (3000, 'C:\\\\logs', 1), (4000, 'C:/logs', 2), (5000, '[x]', 3), \
                 (6000, 'it''s', 4);"
        )
    };
    in_greptime_database(setup, async |open, _, db| {
        for (value, rows) in [
            ("%", 1),
            ("_", 1),
            ("0%_", 1),
            ("!", 2),
            ("\\", 1),
            (r"C:\l", 1),
            ("[x", 1),
            ("'", 1),
            ("a%b", 0),
            ("xya", 1),
        ] {
            for (op, expected) in [
                (FilterOp::Contains, rows),
                (FilterOp::NotContains, 6 - rows),
            ] {
                let filter = value_condition(
                    open.session.dialect().as_ref(),
                    "place",
                    LogicalType::Text,
                    op,
                    &Value::Text(value.into()),
                )
                .unwrap();
                let found = count_table_rows(&open.session, db, "contains", &filter).await;
                assert_eq!(found, Ok(expected), "{filter}");
            }
        }
        // A column of another type is read as text.
        let filter = value_condition(
            open.session.dialect().as_ref(),
            "n",
            LogicalType::Int,
            FilterOp::Contains,
            &Value::Int(42),
        )
        .unwrap();
        let found = count_table_rows(&open.session, db, "contains", &filter).await;
        assert_eq!(found, Ok(2), "{filter}");
    })
    .await;
}

/// The explorer's name filters list the right schemas and objects (SDB-748): the MySQL plugin
/// writes them as `LIKE … ESCAPE '!'`, which GreptimeDB refuses, so the core applies them.
#[tokio::test]
async fn greptime_name_filters_list_the_right_names() {
    let setup = |db: &str| {
        ["orders", "orders_old", "a_b", "axb"]
            .map(|table| format!("create table {db}.{table} (ts timestamp(3) time index, n int);"))
            .concat()
    };
    in_greptime_database(setup, async |open, _, db| {
        let connection = open.session.connection();
        let only = |include: &[&str], exclude: &[&str]| NameFilter {
            include: include.iter().map(|p| p.to_string()).collect(),
            exclude: exclude.iter().map(|p| p.to_string()).collect(),
        };
        let schemas = connection
            .list_schemas_matching(&only(&[db], &["public"]))
            .await
            .unwrap();
        let schemas: Vec<_> = schemas.into_iter().map(|s| s.name).collect();
        assert_eq!(schemas, [db]);
        for (filter, expected) in [
            (only(&["ORD*"], &["*_old"]), vec!["orders"]),
            (only(&["a_b"], &[]), vec!["a_b"]),
            (only(&[], &["ord*"]), vec!["a_b", "axb"]),
        ] {
            let objects = connection.list_objects_matching(db, &filter).await.unwrap();
            let mut names: Vec<_> = objects.into_iter().map(|o| o.name).collect();
            names.sort();
            assert_eq!(names, expected, "{filter:?}");
        }
        connection
            .list_schema_objects_matching(db, &only(&["x*"], &[]))
            .await
            .unwrap();
    })
    .await;
}

/// A value with a backslash is written as GreptimeDB reads it, which knows no `_utf8mb4 X'…'`
/// and escapes with `\` whatever `sql_mode` was asked for (SDB-726): in a hit's filter, in a
/// `:name` value and in an edit.
#[tokio::test]
async fn greptime_values_with_a_backslash_are_found_and_edited() {
    let setup = |db: &str| {
        format!(
            "create table {db}.files (place string, ts timestamp(3) time index, msg string, \
                 primary key (place));
             insert into {db}.files values ('C:\\\\logs\\\\', 1000, 'needle'), \
                 ('a''b\\\\', 1000, 'needle'), ('plain', 1000, 'needle');
             create table {db}.log (ts timestamp(3) time index, msg string) \
                 with (append_mode = 'true');
             insert into {db}.log values (1000, 'needle {{\"p\": \"C:\\\\x\\\\\"}}\\n%_'), \
                 (1000, 'other');"
        )
    };
    in_greptime_database(setup, async |open, searching, db| {
        for mode in ["", "NO_BACKSLASH_ESCAPES"] {
            for session in [open, searching] {
                run(session, &format!("set sql_mode = '{mode}'"))
                    .await
                    .unwrap();
            }
            let options = DataSearchOptions::default();
            for (table, rows) in [("files", 3), ("log", 1)] {
                let found =
                    hits_and_their_rows(open, searching, (db, table), "needle", &options).await;
                assert_eq!(
                    found,
                    vec![(vec!["msg".to_string()], "1".to_string()); rows],
                    "{table}, mode {mode:?}"
                );
            }
        }

        let bound = bind_params(
            open.session.dialect().as_ref(),
            &format!("select place from {db}.files where place = :place"),
            &HashMap::from([("place".to_string(), "C:\\logs\\".to_string())]),
        )
        .unwrap();
        let id = stored(open, &bound).await;
        assert_eq!(rows_of(open, id), [["C:\\logs\\"]]);
        open.session.results().remove(id);

        // A row added and one deleted in the grid.
        let files = open
            .session
            .connection()
            .describe_table(db, "files")
            .await
            .unwrap();
        let target = open.session.edit_target().await.unwrap();
        let sql = format!("select * from {db}.files order by place");
        let id = stored(open, &sql).await;
        let before = rows_of(open, id);
        assert_eq!(before[0][0], "C:\\logs\\");
        for change in [
            RowChange::Insert {
                values: vec![
                    (0, CellInput::Text("D:\\'x\\".into())),
                    (1, CellInput::Text("2024-02-29 01:02:03".into())),
                    (2, CellInput::Text("new\\".into())),
                ],
            },
            RowChange::Delete { row: 0 },
        ] {
            let statements = {
                let stored = open.session.results().get(id).unwrap();
                let stored = stored.read().unwrap();
                edit_statements(&target, &files, &stored, &[change]).unwrap()
            };
            assert_eq!(
                apply_edits(&open.session, &statements).await,
                Ok(1),
                "{statements:?}"
            );
        }
        open.session.results().remove(id);
        let id = stored(open, &sql).await;
        let after = rows_of(open, id);
        open.session.results().remove(id);
        assert_eq!(
            after
                .iter()
                .map(|row| [&row[0], &row[2]])
                .collect::<Vec<_>>(),
            [
                ["D:\\'x\\", "new\\"],
                ["a'b\\", "needle"],
                ["plain", "needle"]
            ]
        );
    })
    .await;
}

/// GreptimeDB's tags may be NULL: a hit in such a row still opens that row alone (SDB-729).
#[tokio::test]
async fn greptime_hits_with_a_null_tag_open_their_row() {
    let setup = |db: &str| {
        format!(
            "create table {db}.tagged (host string, dc string, ts timestamp(3) time index, \
                 msg string, primary key (host, dc));
             insert into {db}.tagged values (null, 'a', 1000, 'needle'), \
                 (null, null, 1000, 'needle'), ('h', null, 1000, 'needle'), \
                 ('h', 'a', 1000, 'needle'), ('', '', 1000, 'needle');"
        )
    };
    in_greptime_database(setup, async |open, searching, db| {
        let options = DataSearchOptions::default();
        assert_eq!(
            hits_and_their_rows(open, searching, (db, "tagged"), "needle", &options).await,
            vec![(vec!["msg".to_string()], "1".to_string()); 5]
        );
    })
    .await;
}

/// A cancel stops GreptimeDB's data search at the table it is reading, no table after it is
/// read, and the session goes on.
#[tokio::test(flavor = "multi_thread")]
async fn greptime_data_search_is_cancelled() {
    let ws = Workspace::new();
    let Some(open) = ws.open(&GREPTIME, false, false).await else {
        return;
    };
    let open = open.unwrap();
    let table = unique("sdb_greptime_search");
    run(
        &open,
        &format!(
            "create table public.{table} (ts timestamp(3) time index, msg string);
             insert into public.{table} values (1000, 'needle')"
        ),
    )
    .await
    .unwrap();
    let searching = ws.open_search(&GREPTIME, false).await.unwrap().unwrap();
    support::cleaning_up(
        async {
            let request = DataSearchRequest {
                value: "needle".into(),
                tables: vec![
                    SearchTable {
                        schema: "public".into(),
                        table: table.clone(),
                    };
                    900
                ],
                options: DataSearchOptions::default(),
            };
            let cancel = JobCancel::new();
            let outcomes = std::sync::Mutex::new(Vec::new());
            // Cancelled once the first table is read, however long that takes (SDB-822).
            let one_read = tokio::sync::Notify::new();
            let progress = |event| {
                if let DataSearchEvent::Finished(outcome) = event {
                    outcomes.lock().unwrap().push(outcome.status);
                    one_read.notify_one();
                }
            };
            let searched = data_search(&searching.session, &request, &cancel, &progress);
            let stopping = async {
                one_read.notified().await;
                cancel.cancel().await
            };
            let (summary, _) = tokio::time::timeout(Duration::from_secs(20), async {
                tokio::join!(searched, stopping)
            })
            .await
            .expect("the cancel did not stop the search");
            let summary = summary.unwrap();
            assert!(summary.cancelled);
            assert!(
                (1..900).contains(&summary.tables),
                "{} tables",
                summary.tables
            );
            let outcomes = outcomes.into_inner().unwrap();
            for (index, status) in outcomes.iter().enumerate() {
                match status {
                    TableStatus::Searched { hits, .. } => assert_eq!(hits.len(), 1),
                    TableStatus::Cancelled => assert_eq!(index, outcomes.len() - 1),
                    other => panic!("{other:?}"),
                }
            }
            let (again, found) = search(
                &searching,
                "needle",
                &[("public", &table)],
                DataSearchOptions::default(),
            )
            .await;
            again.unwrap();
            assert_eq!(hits(&found[0]).len(), 1);
        },
        |panicked| {
            let session = &open.session;
            let drop_table = format!("drop table if exists public.{table}");
            async move {
                support::run_cleanup("GreptimeDB", session, &[drop_table], panicked).await;
            }
        },
    )
    .await;
    searching.close().await;
    open.close().await;
}

/// Why Databend gets no barrier: its read-only transaction and session are accepted without an
/// error, and the writes made inside them stay. If a release starts enforcing them, this test
/// says so, and Databend's barriers can be checked again.
#[tokio::test]
async fn databend_read_only_modes_do_not_stop_writes() {
    let ws = Workspace::new();
    let Some(open) = ws.open(&DATABEND, false, false).await else {
        return;
    };
    let open = open.unwrap();
    let db = unique("sdb350");
    run(
        &open,
        &format!("create database {db}; create table {db}.t (id int)"),
    )
    .await
    .unwrap();
    let rows = support::cleaning_up(
        async {
            for sql in [
                "start transaction read only".to_string(),
                format!("insert into {db}.t values (1)"),
                "rollback".into(),
                "set session transaction read only".into(),
                format!("insert into {db}.t values (2)"),
            ] {
                assert_eq!(engine_error(&open, &sql).await, None, "{sql}");
            }
            let mut events = open
                .session
                .connection()
                .execute(&format!("select id from {db}.t"), &ExecOptions::default())
                .await
                .unwrap();
            let mut rows = 0;
            while let Some(event) = events.next().await {
                if let ExecEvent::Batch(batch) = event.unwrap() {
                    rows += batch.num_rows();
                }
            }
            rows
        },
        |panicked| {
            let session = &open.session;
            let drop_database = format!("drop database if exists {db}");
            async move {
                support::run_cleanup("Databend", session, &[drop_database], panicked).await;
            }
        },
    )
    .await;
    open.close().await;
    assert_eq!(rows, 2, "Databend unexpectedly enforced a read-only mode");
}

/// SDB-310: StarRocks accepts `START TRANSACTION` and opens nothing: a ROLLBACK keeps the write.
/// So its session is not followed (no manual commit, even where the connection type asks for
/// it), and several table edits are refused (they could not be all or nothing); an import is
/// refused by the same check (`Session::atomic_writes_refusal`).
#[tokio::test]
async fn starrocks_transactions_open_nothing_so_it_gets_no_manual_commit_edits_or_imports() {
    let ws = Workspace::new();
    let Some(open) = ws.open(&STARROCKS, false, false).await else {
        return;
    };
    let open = open.unwrap();
    assert_eq!(open.session.server_family(), Some(&ServerFamily::StarRocks));
    let db = unique("sdb_starrocks");
    run(&open, &format!("create database {db}")).await.unwrap();
    let table = format!("{db}.t");
    let kept = support::cleaning_up(
        async {
            run(
                &open,
                &format!(
                    "create table {table} (id int, v varchar(10)) duplicate key(id) \
                     distributed by hash(id) buckets 1{}",
                    STARROCKS.table_options
                ),
            )
            .await
            .unwrap();
            // The reason: a write inside its transaction stays after a ROLLBACK.
            assert!(engine_error(&open, "start transaction").await.is_none());
            assert!(
                engine_error(&open, &format!("insert into {table} values (1, 'a')"))
                    .await
                    .is_none()
            );
            assert!(engine_error(&open, "rollback").await.is_none());
            let mut events = open
                .session
                .connection()
                .execute(
                    &format!("select count(*) from {table}"),
                    &ExecOptions::default(),
                )
                .await
                .unwrap();
            let mut kept = String::new();
            while let Some(event) = events.next().await {
                if let ExecEvent::Batch(batch) = event.unwrap() {
                    let column = batch.column(0);
                    kept = Value::from_array(
                        column.as_ref(),
                        0,
                        spelaion_driver_api::LogicalType::Int,
                    )
                    .map(|v| v.to_string())
                    .unwrap_or_default();
                }
            }

            // No manual commit, even where the connection type asks for it.
            let manual = Safeguards {
                manual_commit: true,
                ..Safeguards::default()
            };
            let status = open.session.follow_transactions(&manual).await;
            assert!(!status.supported, "{status:?}");
            assert!(status.auto_commit, "{status:?}");

            // Several edits at once could not be all or nothing.
            let refusal = open.session.atomic_writes_refusal().expect("refused");
            assert!(refusal.contains("StarRocks"), "{refusal}");
            let edits = [
                format!("update {table} set v = 'b' where id = 1"),
                format!("update {table} set v = 'c' where id = 1"),
            ];
            match apply_edits(&open.session, &edits).await {
                Err(EditError::NotAtomic(reason)) => {
                    assert!(reason.contains("StarRocks"), "{reason}")
                }
                other => panic!("StarRocks: {other:?}"),
            }
            kept
        },
        |panicked| {
            let session = &open.session;
            let drop_db = format!("drop database if exists {db} force");
            async move {
                support::run_cleanup("StarRocks", session, &[drop_db], panicked).await;
            }
        },
    )
    .await;
    open.close().await;
    assert_eq!(kept, "1", "StarRocks unexpectedly rolled its write back");
}
