//! The plugin protocol from end to end: `spelaion-plugin-host` (the core's side) starts
//! `spelaion-test-plugin`, a made-up engine served with `spelaion-plugin-sdk` (the plugin's
//! side), and talks to it through the `Driver` and `Connection` every engine has.
//!
//! Every test is bounded: a lost answer fails in seconds instead of hanging.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arrow::array::{Array, Int64Array, StringArray};
use futures_util::StreamExt;
use spelaion_driver_api::{
    ConnectParams, Connection, DependencyKind, Driver, DriverError, ExecEvent, ExecOptions,
    InsertTarget, KeepAlive, LogicalType, NameFilter, ObjectKind, PlanMode, Result,
    SchemaObjectKind, Secret, ServerObjectKind, TextRows, TlsMode, TransactionState,
};
use spelaion_plugin_host::{Plugin, REDACTED, VERSION};

const PROGRAM: &str = env!("CARGO_BIN_EXE_spelaion-test-plugin");
const PASSWORD: &str = "hunter2-s3cret";

async fn within<T>(what: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(60), what)
        .await
        .expect("the plugin did not answer in time")
}

fn params(database: &str) -> ConnectParams {
    ConnectParams {
        host: "db.test".into(),
        port: 5555,
        user: "app".into(),
        password: Some(Secret::new(PASSWORD)),
        database: database.into(),
        ..Default::default()
    }
}

async fn connect(plugin: &Plugin) -> Box<dyn Connection> {
    within(plugin.driver("test").connect(&params("made")))
        .await
        .expect("connecting")
}

async fn run(connection: &dyn Connection, sql: &str) -> Vec<Result<ExecEvent>> {
    let events = connection
        .execute(sql, &ExecOptions::default())
        .await
        .expect("the statement starts");
    within(events.collect()).await
}

/// What each event is, without its data.
fn shape(events: &[Result<ExecEvent>]) -> Vec<String> {
    events
        .iter()
        .map(|event| match event {
            Ok(ExecEvent::Columns(schema)) => format!("columns {}", schema.columns.len()),
            Ok(ExecEvent::Batch(batch)) => format!("batch {}", batch.num_rows()),
            Ok(ExecEvent::Notice(notice)) => format!("notice {}", notice.message),
            Ok(ExecEvent::Done { rows_affected }) => format!("done {rows_affected:?}"),
            Err(error) => format!("error {error}"),
        })
        .collect()
}

/// The first column of every batch, as text.
fn texts(events: &[Result<ExecEvent>]) -> Vec<String> {
    let mut out = Vec::new();
    for event in events {
        if let Ok(ExecEvent::Batch(batch)) = event {
            let column = batch
                .column(0)
                .as_any()
                .downcast_ref::<StringArray>()
                .expect("a text column");
            out.extend((0..column.len()).map(|i| column.value(i).to_string()));
        }
    }
    out
}

async fn one(connection: &dyn Connection, sql: &str) -> String {
    texts(&run(connection, sql).await)
        .pop()
        .unwrap_or_else(|| panic!("{sql} returned nothing"))
}

/// The plugin's program under another name, which makes it another program (see its `main`).
fn program_named(name: &str) -> PathBuf {
    let extension = std::env::consts::EXE_SUFFIX;
    // Next to the build, on its file system, so it can be a hard link.
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("spelaion-{name}-{}{extension}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    // A hard link, not a copy: a copy is a file open for writing, and while another test's
    // thread forks to start a process, its child holds that file open too, so running the copy
    // can fail with "Text file busy" on Linux. A link opens nothing.
    if std::fs::hard_link(PROGRAM, &path).is_err() {
        std::fs::copy(PROGRAM, &path).expect("copying the test plugin");
    }
    path
}

// ------------------------------------------------------------------------ results

#[tokio::test]
async fn events_arrive_in_the_drivers_order_with_their_batches() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let events = connection
        .execute(
            "rows 25",
            &ExecOptions {
                batch_size: 10,
                origins: false,
            },
        )
        .await
        .unwrap();
    let events: Vec<_> = within(events.collect()).await;
    assert_eq!(
        shape(&events),
        ["columns 2", "batch 10", "batch 10", "batch 5", "done None"]
    );
    // The schema is the driver's: names, logical and native types, the engine's type id.
    let Ok(ExecEvent::Columns(schema)) = &events[0] else {
        panic!()
    };
    assert_eq!(schema.columns[0].name, "id");
    assert_eq!(schema.columns[0].logical, LogicalType::Int);
    assert_eq!(schema.columns[0].native_type, "int8");
    assert_eq!(schema.columns[0].native_id, Some(7));
    // And so are the values, in order.
    let Ok(ExecEvent::Batch(last)) = &events[3] else {
        panic!()
    };
    assert_eq!(last.schema(), schema.arrow);
    let ids = last
        .column(0)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap();
    assert_eq!(ids.values(), &[20, 21, 22, 23, 24]);
}

#[tokio::test]
async fn several_result_sets_notices_and_row_counts() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let events = run(connection.as_ref(), "results").await;
    assert_eq!(
        shape(&events),
        [
            "columns 2",
            "batch 2",
            "columns 1",
            "batch 2",
            "notice two results",
            "done Some(2)"
        ]
    );
    // The second result is its own: a native type, with a NULL.
    let Ok(ExecEvent::Columns(schema)) = &events[2] else {
        panic!()
    };
    assert_eq!(schema.columns[0].logical, LogicalType::Native);
    assert_eq!(schema.columns[0].native_type, "geometry");
    let Ok(ExecEvent::Batch(batch)) = &events[3] else {
        panic!()
    };
    assert!(batch.column(0).is_null(1));

    // A result with no rows still has its columns; a statement with no result has none.
    assert_eq!(
        shape(&run(connection.as_ref(), "empty").await),
        ["columns 2", "done None"]
    );
    assert_eq!(
        shape(&run(connection.as_ref(), "update").await),
        ["done Some(3)"]
    );
}

#[tokio::test]
async fn a_drivers_error_arrives_whole() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    // Refused before it starts.
    let Err(error) = connection.execute("refused", &ExecOptions::default()).await else {
        panic!("it started");
    };
    let DriverError::Database {
        code,
        message,
        detail,
        hint,
        position,
    } = error
    else {
        panic!("{error:?}");
    };
    assert_eq!(code.as_deref(), Some("42P01"));
    assert_eq!(message, "relation \"t\" does not exist");
    assert_eq!(detail.as_deref(), Some("it never did"));
    assert_eq!(hint.as_deref(), Some("create it"));
    assert_eq!(position, Some(15));

    // Failing after some rows: the rows, then the error, then nothing.
    let events = run(connection.as_ref(), "fails").await;
    assert_eq!(events.len(), 3);
    assert!(matches!(
        &events[2],
        Err(DriverError::Database { code: Some(c), .. }) if c == "42P01"
    ));
    // The session goes on.
    assert_eq!(one(connection.as_ref(), "engine").await, "test");
}

#[tokio::test]
async fn bound_values_and_plans_take_their_own_paths() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let events = connection
        .execute_bound(
            "select $1, $2",
            vec!["a".into(), "ñ'\"".into()],
            &ExecOptions::default(),
        )
        .await
        .unwrap();
    let events: Vec<_> = within(events.collect()).await;
    assert_eq!(texts(&events), ["select $1, $2", "a", "ñ'\""]);

    let events = connection
        .execute_plan("select 1", PlanMode::Analyze { query_result: true })
        .await
        .unwrap();
    let events: Vec<_> = within(events.collect()).await;
    assert_eq!(
        texts(&events),
        ["select 1 as Analyze { query_result: true }"]
    );
    let events = connection
        .execute_plan("select 1", PlanMode::Estimated)
        .await
        .unwrap();
    let events: Vec<_> = within(events.collect()).await;
    assert_eq!(texts(&events), ["select 1 as Estimated"]);
}

#[tokio::test]
async fn a_million_rows_arrive_and_only_as_fast_as_they_are_read() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let watcher = connect(&plugin).await;
    let before: u64 = one(watcher.as_ref(), "produced").await.parse().unwrap();

    let options = ExecOptions {
        batch_size: 1_000,
        origins: false,
    };
    let mut events = connection.execute("rows 1000000", &options).await.unwrap();
    // Nobody reads: the plugin stops producing once its credit is spent, however long it is
    // left alone. A thousand batches are waiting to be made.
    let credit = within(plugin.describe()).await.unwrap().credit as u64;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let produced: u64 = one(watcher.as_ref(), "produced").await.parse().unwrap();
    let produced = produced - before;
    assert!(
        produced <= credit + 1,
        "{produced} batches were produced with a credit of {credit} and nobody reading"
    );

    // Read to the end: every row, once, in order.
    let mut rows = 0i64;
    let mut done = false;
    while let Some(event) = within(events.next()).await {
        match event.expect("no error") {
            ExecEvent::Batch(batch) => {
                let ids = batch
                    .column(0)
                    .as_any()
                    .downcast_ref::<Int64Array>()
                    .unwrap();
                assert_eq!(ids.value(0), rows);
                rows += batch.num_rows() as i64;
            }
            ExecEvent::Done { .. } => done = true,
            ExecEvent::Columns(_) | ExecEvent::Notice(_) => {}
        }
    }
    assert_eq!(rows, 1_000_000);
    assert!(done);
}

#[tokio::test]
async fn a_result_nobody_finishes_reading_stops_in_the_plugin() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let options = ExecOptions {
        batch_size: 10,
        origins: false,
    };
    let mut events = connection.execute("rows 1000000", &options).await.unwrap();
    // The columns and a batch, then the reader goes away.
    within(events.next()).await.unwrap().unwrap();
    within(events.next()).await.unwrap().unwrap();
    drop(events);
    // The plugin stops producing, and the session is free for the next statement.
    assert_eq!(one(connection.as_ref(), "engine").await, "test");
    let first: u64 = one(connection.as_ref(), "produced").await.parse().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let later: u64 = one(connection.as_ref(), "produced").await.parse().unwrap();
    assert_eq!(first, later, "the dropped result went on being produced");
}

/// SDB-867: closing a session whose statement had not answered left it, and its connection, in the
/// plugin until the engine answered.
#[tokio::test]
async fn a_closed_session_lets_go_of_a_statement_that_did_not_answer() {
    let plugin = Plugin::new(PROGRAM);
    let watching = connect(&plugin).await;
    let connection = connect(&plugin).await;
    assert_eq!(one(watching.as_ref(), "open").await, "2");
    let options = ExecOptions::default();
    let waited = tokio::time::timeout(
        Duration::from_millis(300),
        connection.execute("sleep-unanswered", &options),
    )
    .await;
    assert!(waited.is_err(), "it has no answer");
    // The session goes on, and closes when it is asked to.
    assert_eq!(one(connection.as_ref(), "engine").await, "test");
    drop(connection);
    within(async {
        while one(watching.as_ref(), "open").await != "1" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// SDB-867: when an agent runs out of time, the core lets go of the statement first, then sends its
/// cancel, then rolls back. The cancel must find the statement still in the driver, or the engine
/// goes on with it and the rollback waits behind it.
#[tokio::test]
async fn a_cancel_still_finds_the_statement_that_the_core_let_go_of() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let options = ExecOptions::default();
    for _ in 0..20 {
        let waited = tokio::time::timeout(
            Duration::from_millis(20),
            connection.execute("numbered-unanswered", &options),
        )
        .await;
        assert!(waited.is_err(), "it has no answer");
        // Time for the plugin to read that it was let go of.
        tokio::time::sleep(Duration::from_millis(20)).await;
        within(connection.cancel_handle().cancel()).await.unwrap();
        let next = within(async { one(connection.as_ref(), "after-the-one-before").await }).await;
        assert_eq!(next, "ran");
    }
}

// ------------------------------------------------------------------------ cancel

#[tokio::test]
async fn cancel_is_obeyed_while_a_statement_runs() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let mut events = connection
        .execute("sleep", &ExecOptions::default())
        .await
        .unwrap();
    // It is running: its columns arrived and nothing else will until it is cancelled.
    assert!(matches!(
        within(events.next()).await,
        Some(Ok(ExecEvent::Columns(_)))
    ));
    let waiting = tokio::time::timeout(Duration::from_millis(200), events.next()).await;
    assert!(waiting.is_err(), "the statement ended by itself");

    within(connection.cancel_handle().cancel()).await.unwrap();
    assert!(matches!(
        within(events.next()).await,
        Some(Err(DriverError::Cancelled))
    ));
    assert!(within(events.next()).await.is_none());
    // Only that statement: the session is still there.
    assert_eq!(one(connection.as_ref(), "engine").await, "test");
}

/// SDB-428: a cancel written on the pipe right after `execute` stops that statement, every
/// time. The plugin used to serve each request in a task of its own, so the cancel's could
/// reach a driver that numbers its statements (as the MySQL and PostgreSQL plugins do) before
/// the execute's had numbered it: the driver saw nothing in flight, and the statement ran.
#[tokio::test]
async fn a_cancel_written_right_after_execute_always_finds_its_statement() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let options = ExecOptions::default();
    for round in 0..200 {
        let handle = connection.cancel_handle();
        // Polled in this order, so `execute` is on the pipe before `cancel`.
        let (started, cancelled) = tokio::join!(
            connection.execute("numbered-sleep 3000", &options),
            handle.cancel()
        );
        cancelled.expect("the cancel is answered");
        let events = within(started.expect("the statement starts").collect::<Vec<_>>()).await;
        assert!(
            matches!(events.last(), Some(Err(DriverError::Cancelled))),
            "round {round}: the cancel missed its statement: {:?}",
            shape(&events)
        );
    }
}

/// A cancel that arrives once its statement has ended reaches nothing: never the statement
/// sent after it.
#[tokio::test]
async fn a_cancel_after_its_statement_ended_never_reaches_the_next() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let options = ExecOptions::default();
    for _ in 0..20 {
        let ended = run(connection.as_ref(), "numbered-sleep 1").await;
        assert!(matches!(ended.last(), Some(Ok(ExecEvent::Done { .. }))));
        within(connection.cancel_handle().cancel()).await.unwrap();
        let next = connection
            .execute("numbered-sleep 100", &options)
            .await
            .expect("the next statement starts");
        let events = within(next.collect::<Vec<_>>()).await;
        assert!(
            matches!(events.last(), Some(Ok(ExecEvent::Done { .. }))),
            "a cancel reached the next statement: {:?}",
            shape(&events)
        );
    }
}

// ------------------------------------------------------------------------ loading rows

#[tokio::test]
async fn rows_are_loaded_as_they_were_given() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let target = InsertTarget {
        schema: "public".into(),
        table: format!("t{}", std::process::id()),
        columns: vec!["a".into(), "b".into()],
    };
    let rows = vec![
        vec![Some("1".to_string()), None],
        vec![Some(String::new()), Some("ñ\n'\";--".to_string())],
        vec![None, Some("x".repeat(100_000))],
    ];
    let loaded = within(connection.insert_rows(&target, TextRows::from_rows(2, &rows).unwrap()))
        .await
        .unwrap();
    assert_eq!(loaded, 3);
    let name = format!("public.{}(a,b)", target.table);
    let inserted: Vec<String> = texts(&run(connection.as_ref(), "inserted").await)
        .into_iter()
        .filter(|row| row.starts_with(&name))
        .collect();
    let expected: Vec<String> = rows.iter().map(|row| format!("{name} {row:?}")).collect();
    assert_eq!(inserted, expected);

    // A row of another width never leaves the core.
    let one_wide = TextRows::from_rows(1, &[vec![None]]).unwrap();
    let wrong = within(connection.insert_rows(&target, one_wide)).await;
    assert!(wrong.is_err());
}

/// A column of bytes reaches a plugin of 1.3 that takes them as the same bytes, every one of
/// them (SDB-464).
#[tokio::test]
async fn bytes_are_loaded_as_they_were_given() {
    use spelaion_driver_api::{Cell, ColumnKind};
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    assert!(connection.capabilities().insert_bytes);
    let target = InsertTarget {
        schema: "public".into(),
        table: format!("b{}", std::process::id()),
        columns: vec!["id".into(), "data".into()],
    };
    let every: Vec<u8> = (0..=255).collect();
    let mut rows = TextRows::builder_with(&[ColumnKind::Text, ColumnKind::Bytes]);
    rows.push_cells([Some(Cell::Text("1")), Some(Cell::Bytes(&every))])
        .unwrap();
    rows.push_cells([Some(Cell::Text("2")), Some(Cell::Bytes(&[]))])
        .unwrap();
    rows.push_cells([Some(Cell::Text("3")), None]).unwrap();
    let loaded = within(connection.insert_rows(&target, rows.finish()))
        .await
        .unwrap();
    assert_eq!(loaded, 3);
    let name = format!("public.{}(id,data)", target.table);
    let inserted: Vec<String> = texts(&run(connection.as_ref(), "inserted").await)
        .into_iter()
        .filter(|row| row.starts_with(&name))
        .collect();
    let hex: String = every.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        inserted,
        [
            format!("{name} [Some(\"1\"), Some(\"0x{hex}\")]"),
            format!("{name} [Some(\"2\"), Some(\"0x\")]"),
            format!("{name} [Some(\"3\"), None]"),
        ]
    );
}

// ------------------------------------------------------------------------ the catalog

#[tokio::test]
async fn the_catalog_and_the_session_calls_answer_as_the_driver_does() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let c = connection.as_ref();
    assert_eq!(within(c.server_version()).await.unwrap(), "made-up 1.0");
    assert_eq!(
        within(c.keep_alive()).await.unwrap(),
        KeepAlive::InTransaction
    );
    assert_eq!(
        within(c.transaction_state()).await.unwrap(),
        TransactionState::Failed
    );
    assert_eq!(
        within(c.current_database()).await.unwrap().as_deref(),
        Some("made")
    );
    // The default of a driver that keeps no context.
    assert_eq!(within(c.database_context()).await.unwrap(), None);
    assert_eq!(within(c.list_databases()).await.unwrap(), ["made", "up"]);
    within(c.select_database("made")).await.unwrap();
    assert!(within(c.select_database("nope")).await.is_err());

    let schemas = within(c.list_schemas()).await.unwrap();
    assert_eq!(schemas.len(), 2);
    assert!(schemas[1].system);
    let filter = NameFilter {
        include: vec!["s*".into()],
        exclude: Vec::new(),
    };
    let narrowed = within(c.list_schemas_matching(&filter)).await.unwrap();
    assert_eq!(narrowed.len(), 1);
    assert_eq!(narrowed[0].name, "sys");

    let objects = within(c.list_objects("main")).await.unwrap();
    assert_eq!(objects[0].kind, ObjectKind::Table);
    assert_eq!(objects[0].estimated_rows, Some(42));
    assert_eq!(objects[1].kind, ObjectKind::View);
    let filter = NameFilter {
        include: Vec::new(),
        exclude: vec!["people".into()],
    };
    let narrowed = within(c.list_objects_matching("main", &filter))
        .await
        .unwrap();
    assert_eq!(narrowed.len(), 1);

    let table = within(c.describe_table("main", "people")).await.unwrap();
    assert_eq!(table.primary_key, ["id"]);
    assert_eq!(table.columns[0].default.as_deref(), Some("nextval('s')"));
    // The trait's default, computed in the plugin from the driver's own answers.
    let columns = within(c.list_columns("main")).await;
    assert!(columns.is_err(), "the view has no description: {columns:?}");
    // Every table of a schema in one request (1.4, SDB-220), as `describe_table` describes each;
    // the driver's failure in its own words.
    assert_eq!(
        within(c.describe_tables("main")).await.unwrap(),
        Some(vec![table.clone()])
    );
    assert_eq!(
        within(c.describe_tables("sys"))
            .await
            .unwrap_err()
            .to_string(),
        "cannot read the tables of sys"
    );

    // What a driver does not support says so with the driver's own words.
    let refused = within(c.relation_definition("main", "people"))
        .await
        .unwrap_err();
    assert_eq!(refused.to_string(), "this engine has no table definitions");
    // 1.3's kinds and a server object's definition (ADR-082), as the driver gave them.
    let schema_objects = within(c.list_schema_objects("main")).await.unwrap();
    assert_eq!(schema_objects.len(), 1);
    assert_eq!(schema_objects[0].kind, SchemaObjectKind::Sink);
    assert!(
        within(c.list_schema_objects("sys"))
            .await
            .unwrap()
            .is_empty()
    );
    let server = within(c.list_server_objects()).await.unwrap();
    assert_eq!(
        server.iter().map(|o| o.kind).collect::<Vec<_>>(),
        [ServerObjectKind::Cluster, ServerObjectKind::ClusterReplica]
    );
    assert_eq!(
        within(c.server_object_definition(&server[0]))
            .await
            .unwrap(),
        "CREATE CLUSTER quickstart (SIZE = '25cc');"
    );
    assert_eq!(
        within(c.server_object_definition(&server[1]))
            .await
            .unwrap_err()
            .to_string(),
        "no definition for r1"
    );

    // A relation's properties, partitions and dependencies (1.2, SDB-393), as the driver gave
    // them, an engine's own property name and a kind not tracked included.
    let properties = within(c.object_properties("main", "people")).await.unwrap();
    assert_eq!(properties.len(), 2);
    assert_eq!(properties[0].name, "owner");
    assert_eq!(properties[1].name, "made_up_flag");
    let partitioning = within(c.table_partitions("main", "people"))
        .await
        .unwrap()
        .expect("partitioned");
    assert_eq!(partitioning.method, "range");
    assert_eq!(partitioning.partitions.len(), 2);
    assert_eq!(
        partitioning.partitions[0].bound.as_deref(),
        Some("FOR VALUES FROM (0) TO (100)")
    );
    assert!(partitioning.partitions[1].subpartitioned);
    assert_eq!(
        within(c.table_partitions("main", "adults")).await.unwrap(),
        None
    );
    let dependencies = within(c.object_dependencies("main", "people"))
        .await
        .unwrap()
        .expect("told");
    assert_eq!(dependencies.uses[0].kind, DependencyKind::Sequence);
    assert_eq!(dependencies.used_by[0].name, "adults");
    assert_eq!(dependencies.untracked, [DependencyKind::Trigger]);
    // An engine that cannot tell says so: never an empty list.
    assert_eq!(
        within(c.object_dependencies("main", "adults"))
            .await
            .unwrap(),
        None
    );
    let refused = within(c.object_properties("main", "nope"))
        .await
        .unwrap_err();
    assert_eq!(refused.to_string(), "no table main.nope");
}

#[tokio::test]
async fn connect_carries_what_the_driver_needs_and_nothing_else() {
    let plugin = Plugin::new(PROGRAM);
    let mut params = params("made");
    params.tls = TlsMode::VerifyFull;
    params.connect_addr = Some("127.0.0.1:50211".parse().unwrap());
    params.read_only = true;
    params.application_name = Some("SpelaionDB".into());
    params.connect_timeout = Some(Duration::from_secs(7));
    params.ca_certificate = Some(PathBuf::from("ca.pem"));
    let connection = within(plugin.driver("test2").connect(&params))
        .await
        .unwrap();
    let seen = one(connection.as_ref(), "params").await;
    assert_eq!(
        seen,
        "db.test:5555 user=app tls=VerifyFull addr=Some(127.0.0.1:50211) read_only=true \
         app=Some(\"SpelaionDB\") timeout=Some(7s) ca=Some(\"ca.pem\") options={}"
    );
    assert_eq!(one(connection.as_ref(), "engine").await, "test2");
    assert!(connection.capabilities().insert_rows);
    assert!(!connection.capabilities().editable_results);
}

#[tokio::test]
async fn a_request_reaches_the_driver_as_the_core_sent_it() {
    // ADR-056: an engine whose language is not SQL is sent the canonical request the core
    // read, never the typed text, and its results come back as any statement's do.
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let request = serde_json::json!({
        "database": "shop",
        "command": {"find": "users", "filter": {"age": {"$gt": 30}, "name": "ñ'\""}},
    });
    let events = connection
        .execute_request(request.clone(), &ExecOptions::default())
        .await
        .expect("the request starts");
    let events: Vec<_> = within(events.collect()).await;
    let seen = texts(&events);
    assert_eq!(seen.len(), 1);
    let back: serde_json::Value = serde_json::from_str(&seen[0]).unwrap();
    assert_eq!(back, request);
    assert_eq!(shape(&events).last().unwrap(), "done None");
}

#[tokio::test]
async fn connect_carries_the_engines_own_settings() {
    let plugin = Plugin::new(PROGRAM);
    let mut params = params("made");
    params.options.insert("authSource".into(), "admin".into());
    params.options.insert("replicaSet".into(), "rs0".into());
    let connection = within(plugin.driver("test").connect(&params))
        .await
        .unwrap();
    let seen = one(connection.as_ref(), "params").await;
    assert!(
        seen.ends_with(r#"options={"authSource": "admin", "replicaSet": "rs0"}"#),
        "{seen}"
    );
}

#[tokio::test]
async fn a_plugin_of_version_1_0_is_never_sent_a_request_or_settings() {
    let program = program_named("minor-zero");
    let plugin = Plugin::new(&program);
    let connection = within(plugin.driver("test").connect(&params("made")))
        .await
        .expect("a plugin of 1.0 still serves what 1.0 has");
    let Err(error) = connection
        .execute_request(
            serde_json::json!({"args": ["PING"]}),
            &ExecOptions::default(),
        )
        .await
    else {
        panic!("a request was sent to a plugin of 1.0");
    };
    let message = error.to_string();
    assert!(message.contains("speaks version 1.0"), "{message}");
    assert!(message.contains("need version 1.1"), "{message}");

    let mut with_settings = params("made");
    with_settings
        .options
        .insert("authSource".into(), "admin".into());
    let Err(error) = within(plugin.driver("test").connect(&with_settings)).await else {
        panic!("settings were sent to a plugin of 1.0");
    };
    assert!(error.to_string().contains("connection settings"), "{error}");
    // 1.2's details are not asked of it: its engine tells none, as a driver without them.
    assert!(
        within(connection.object_properties("main", "people"))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        within(connection.table_partitions("main", "people"))
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        within(connection.object_dependencies("main", "people"))
            .await
            .unwrap(),
        None
    );
    // Nor 1.4's batched tables (SDB-220): the core describes each table instead.
    assert_eq!(
        within(connection.describe_tables("main")).await.unwrap(),
        None
    );
    // Nor 1.3's definitions of server objects (ADR-082): its engine has none.
    let cluster = spelaion_driver_api::ServerObject {
        name: "quickstart".into(),
        kind: ServerObjectKind::Cluster,
        detail: None,
        system: false,
    };
    let refused = within(connection.server_object_definition(&cluster))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("no definitions"), "{refused}");
    // It says it takes bytes, which 1.0 had not: the core does not believe it, and rows with
    // bytes are refused before they are sent (SDB-464).
    assert!(!connection.capabilities().insert_bytes);
    let mut rows = TextRows::builder_with(&[spelaion_driver_api::ColumnKind::Bytes]);
    rows.push_cells([Some(spelaion_driver_api::Cell::Bytes(b"\x00\xff"))])
        .unwrap();
    let target = InsertTarget {
        schema: "main".into(),
        table: "people".into(),
        columns: vec!["photo".into()],
    };
    let Err(error) = within(connection.insert_rows(&target, rows.finish())).await else {
        panic!("bytes were sent to a plugin of 1.0");
    };
    let message = error.to_string();
    assert!(
        message.contains("cannot load columns of bytes"),
        "{message}"
    );
    assert!(message.contains("1.3"), "{message}");
    // It was refused in the core: the plugin is still there, and never saw any of it.
    assert!(within(plugin.is_running()).await);
    drop(connection);
    let _ = std::fs::remove_file(program);
}

// ------------------------------------------------------------------------ one process

#[tokio::test]
async fn one_process_serves_every_session_of_its_engines() {
    let plugin = Plugin::new(PROGRAM);
    assert!(
        !within(plugin.is_running()).await,
        "nothing starts it early"
    );
    let a = connect(&plugin).await;
    let b = connect(&plugin).await;
    let other_engine = within(plugin.driver("test2").connect(&params("made")))
        .await
        .unwrap();
    let pid = one(a.as_ref(), "pid").await;
    assert_eq!(one(b.as_ref(), "pid").await, pid);
    assert_eq!(one(other_engine.as_ref(), "pid").await, pid);
    assert_ne!(pid, std::process::id().to_string());

    // Sessions run at the same time: one waits, the other answers.
    let mut sleeping = a.execute("sleep", &ExecOptions::default()).await.unwrap();
    within(sleeping.next()).await.unwrap().unwrap();
    assert_eq!(one(b.as_ref(), "engine").await, "test");
    within(a.cancel_handle().cancel()).await.unwrap();

    // Closing a session closes it in the plugin.
    assert_eq!(one(b.as_ref(), "open").await, "3");
    drop(other_engine);
    drop(sleeping);
    drop(a);
    for _ in 0..50 {
        if one(b.as_ref(), "open").await == "1" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the closed sessions are still open in the plugin");
}

/// A plugin is shared by a whole program, so it belongs to no caller's runtime: the one that
/// started it may end (every test of the core has its own) and the others go on.
#[test]
fn a_plugin_outlives_the_runtime_that_started_it() {
    let runtime = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    };
    let plugin = Plugin::new(PROGRAM);

    let first = runtime();
    let (kept, pid) = first.block_on(async {
        let connection = connect(&plugin).await;
        let pid = one(connection.as_ref(), "pid").await;
        (connection, pid)
    });
    drop(first);

    let second = runtime();
    second.block_on(async {
        assert!(
            within(plugin.is_running()).await,
            "it stopped with a runtime"
        );
        // The session opened from the first runtime still answers, and so does a new one, from
        // the same process.
        assert_eq!(one(kept.as_ref(), "pid").await, pid);
        let other = connect(&plugin).await;
        assert_eq!(one(other.as_ref(), "pid").await, pid);
        assert_eq!(one(other.as_ref(), "open").await, "2");
    });
}

#[tokio::test]
async fn a_connection_given_up_is_not_left_open_in_the_plugin() {
    let plugin = Plugin::new(PROGRAM);
    let watcher = connect(&plugin).await;
    // The driver takes ten minutes to connect; the core stops waiting.
    let driver = plugin.driver("test");
    let slow = params("slow");
    let attempt = tokio::spawn(async move { driver.connect(&slow).await.map(|_| ()) });
    for _ in 0..100 {
        if one(watcher.as_ref(), "connecting").await == "1" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(one(watcher.as_ref(), "connecting").await, "1");
    attempt.abort();
    // The attempt stops in the plugin there and then (a login the user stopped is not left
    // open until the server answers), not when the ten minutes are over.
    let mut connecting = String::new();
    for _ in 0..100 {
        connecting = one(watcher.as_ref(), "connecting").await;
        if connecting == "0" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(connecting, "0", "the driver is still connecting");
    // And one that fails leaves nothing either.
    let refused = within(plugin.driver("test").connect(&params("refuse"))).await;
    let Err(DriverError::Connection(message)) = refused else {
        panic!("it connected");
    };
    assert_eq!(message, "no database for app");
    assert_eq!(one(watcher.as_ref(), "open").await, "1");
}

#[tokio::test]
async fn what_a_plugin_cannot_serve_is_refused_by_the_core() {
    let plugin = Plugin::new(PROGRAM);
    let Err(error) = within(plugin.driver("postgres").connect(&params("made"))).await else {
        panic!("it connected");
    };
    assert!(
        error.to_string().contains("does not serve the engine"),
        "{error}"
    );
    // A program that does not exist.
    let missing = Plugin::new("spelaion-no-such-plugin");
    let Err(error) = within(missing.driver("test").connect(&params("made"))).await else {
        panic!("it connected");
    };
    assert!(
        error.to_string().contains("could not be started"),
        "{error}"
    );
}

/// An engine whose databases are files has them created by its driver: through a plugin too.
#[tokio::test]
async fn a_file_database_is_created_by_the_plugins_driver() {
    let plugin = Plugin::new(PROGRAM);
    let driver = plugin.driver("test");
    within(driver.create_database("new.db")).await.unwrap();

    // An existing file is never touched: the driver's refusal arrives as it wrote it.
    let error = within(driver.create_database("new.db")).await.unwrap_err();
    assert!(
        matches!(&error, DriverError::Other(message) if message.contains("already exists")),
        "{error:?}"
    );
    let connection = connect(&plugin).await;
    assert_eq!(
        texts(&run(connection.as_ref(), "created").await),
        ["new.db"]
    );

    // An engine that is not a file refuses, and one the plugin does not serve is not asked.
    let error = within(plugin.driver("test2").create_database("x"))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("is not a file"), "{error}");
    let error = within(plugin.driver("postgres").create_database("x"))
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("does not serve the engine"),
        "{error}"
    );
}

// ------------------------------------------------------------------------ versions

#[tokio::test]
async fn a_plugin_of_another_version_is_refused_with_both_versions() {
    for name in ["other-version", "other-version-claims"] {
        let program = program_named(name);
        let plugin = Plugin::new(&program);
        let Err(error) = within(plugin.driver("test").connect(&params("made"))).await else {
            panic!("{name} connected");
        };
        let message = error.to_string();
        assert!(message.contains("speaks version 2.0"), "{name}: {message}");
        assert!(
            message.contains(&format!("this SpelaionDB speaks version {VERSION}")),
            "{name}: {message}"
        );
        assert!(!within(plugin.is_running()).await);
        let _ = std::fs::remove_file(program);
    }
}

/// A core of protocol 1.2 cannot read 1.3's kinds (ADR-082): the plugin SDK leaves those
/// objects out of its lists for it, so the rest of each list still arrives. Spoken frame by
/// frame, as such a core would.
#[test]
fn a_core_of_version_1_2_is_never_sent_the_kinds_1_3_added() {
    use spelaion_plugin_protocol::{Frame, Message, read_frame, write_frame};
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let mut child = Command::new(PROGRAM)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("starting the test plugin");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut ask = |id: u64, method: &str, params: serde_json::Value| -> serde_json::Value {
        let frame = Frame::Message(Message::request(id, method, params).to_bytes());
        write_frame(&mut stdin, &frame).unwrap();
        stdin.flush().unwrap();
        loop {
            let Some(Frame::Message(bytes)) = read_frame(&mut stdout).unwrap() else {
                continue;
            };
            let message = Message::from_bytes(&bytes).unwrap();
            if message.id == Some(id) {
                let answer = serde_json::to_value(&message).unwrap();
                assert!(answer.get("error").is_none(), "{method}: {answer}");
                return answer["result"].clone();
            }
        }
    };
    let chosen = ask(
        1,
        "initialize",
        serde_json::json!({"protocols": [{"major": 1, "minor": 2}],
                           "host": {"name": "spelaiondb", "version": "0.15.0"}}),
    );
    assert_eq!(
        chosen["protocol"],
        serde_json::json!({"major": 1, "minor": 2})
    );
    ask(
        2,
        "connect",
        serde_json::json!({"session": 1, "engine": "test", "host": "db.test", "port": 5555,
                           "user": "app", "password": PASSWORD, "database": "made",
                           "tls": serde_json::to_value(TlsMode::Disable).unwrap()}),
    );
    let schema_objects = ask(
        3,
        "list_schema_objects",
        serde_json::json!({"session": 1, "schema": "main"}),
    );
    assert_eq!(schema_objects["objects"], serde_json::json!([]), "no sink");
    let server = ask(4, "list_server_objects", serde_json::json!({"session": 1}));
    assert_eq!(server["objects"], serde_json::json!([]), "no cluster");
    drop(stdin);
    let _ = child.wait();
}

#[tokio::test]
async fn a_program_that_is_not_a_plugin_is_refused() {
    let program = program_named("not-a-plugin");
    let plugin = Plugin::new(&program);
    let Err(error) = within(plugin.driver("test").connect(&params("made"))).await else {
        panic!("it connected");
    };
    let message = error.to_string();
    assert!(
        message.contains("may not speak the plugin protocol"),
        "{message}"
    );
    let _ = std::fs::remove_file(program);
}

// ------------------------------------------------------------------------ a plugin that stops

#[tokio::test]
async fn a_plugin_that_dies_loses_its_sessions_and_nothing_is_run_again() {
    let plugin = Plugin::new(PROGRAM);
    let doomed = connect(&plugin).await;
    let bystander = connect(&plugin).await;
    let first_pid = one(bystander.as_ref(), "pid").await;
    assert!(!doomed.is_closed());

    let events = run(doomed.as_ref(), "crash").await;
    // What had arrived, then the loss: an error, and the end.
    assert_eq!(shape(&events)[..2], ["columns 2", "batch 1"]);
    let Some(Err(DriverError::Connection(message))) = events.last() else {
        panic!("{:?}", shape(&events));
    };
    assert!(message.contains("stopped"), "{message}");

    // Every session of that process is lost, and says so without being asked.
    assert!(doomed.is_closed());
    assert!(bystander.is_closed());
    assert!(!within(plugin.is_running()).await);
    let after = bystander.execute("engine", &ExecOptions::default()).await;
    assert!(matches!(after, Err(DriverError::Connection(_))));
    assert!(matches!(
        within(bystander.server_version()).await,
        Err(DriverError::Connection(_))
    ));

    // The next connection starts the plugin again; the old sessions stay lost.
    let fresh = connect(&plugin).await;
    assert_ne!(one(fresh.as_ref(), "pid").await, first_pid);
    assert!(bystander.is_closed());
    assert!(!fresh.is_closed());
}

#[tokio::test]
async fn output_that_is_not_the_protocol_ends_the_plugin() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let events = connection.execute("print", &ExecOptions::default()).await;
    // Whether the text arrived before the answer or after, the session is lost.
    if let Ok(events) = events {
        let _: Vec<_> = within(events.collect()).await;
    }
    for _ in 0..100 {
        if connection.is_closed() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(connection.is_closed());
    assert!(matches!(
        within(connection.server_version()).await,
        Err(DriverError::Connection(_))
    ));
}

#[tokio::test]
async fn a_driver_that_panics_still_answers() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let failed = within(connection.execute("panic", &ExecOptions::default())).await;
    let Err(error) = failed else {
        panic!("it started");
    };
    assert!(error.to_string().contains("the plugin failed"), "{error}");
    // The plugin and the session are still there.
    assert_eq!(one(connection.as_ref(), "engine").await, "test");
}

#[tokio::test]
async fn a_connection_the_server_closed_is_known_to_be_closed() {
    let plugin = Plugin::new(PROGRAM);
    // Found out by a statement.
    let connection = connect(&plugin).await;
    let failed = connection
        .execute("drop-connection", &ExecOptions::default())
        .await;
    assert!(matches!(failed, Err(DriverError::Connection(_))));
    assert!(
        connection.is_closed(),
        "known by the time the error is read"
    );
    // Found out while idle.
    let idle = connect(&plugin).await;
    run(idle.as_ref(), "close-later").await;
    assert!(!idle.is_closed());
    for _ in 0..100 {
        if idle.is_closed() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(idle.is_closed());
    // Other sessions are not: the plugin is fine.
    let other = connect(&plugin).await;
    assert!(!other.is_closed());
}

#[tokio::test]
async fn stopping_a_plugin_is_like_its_death() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    within(plugin.stop()).await;
    assert!(connection.is_closed());
    assert!(!within(plugin.is_running()).await);
    assert!(
        connection
            .execute("engine", &ExecOptions::default())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_running_plugins_memory_processor_time_and_sessions_are_read() {
    // SDB-399: read from the operating system for that one process, never by starting it.
    let plugin = Plugin::new(PROGRAM);
    assert_eq!(
        within(plugin.usage()).await,
        None,
        "nothing runs, nothing is started"
    );
    assert!(!within(plugin.is_running()).await);
    let first = connect(&plugin).await;
    let usage = within(plugin.usage()).await.expect("it runs");
    assert!(usage.pid > 0);
    assert!(
        usage.memory_bytes.is_some_and(|bytes| bytes > 1024 * 1024),
        "{usage:?}"
    );
    assert!(
        usage.cpu_seconds.is_some_and(|seconds| seconds >= 0.0),
        "{usage:?}"
    );
    assert_eq!(usage.cpu_percent, None, "no share at the first reading");
    assert_eq!(usage.sessions, 1);
    let second = connect(&plugin).await;
    // Work for the processor: a million rows read through.
    let events = run(second.as_ref(), "rows 1000000").await;
    assert!(events.iter().all(Result::is_ok));
    let later = within(plugin.usage()).await.expect("it runs");
    assert_eq!(later.pid, usage.pid, "the same process serves both");
    assert_eq!(later.sessions, 2);
    assert!(
        later.cpu_seconds >= usage.cpu_seconds,
        "{usage:?} then {later:?}"
    );
    assert!(
        later.cpu_percent.is_some_and(|share| share >= 0.0),
        "{later:?}"
    );
    assert!(later.uptime >= usage.uptime);
    drop((first, second));
}

/// SDB-546: on Windows the JDBC bridge's launcher starts the Java runtime as a child, so what a
/// plugin starts counts in its usage there. Elsewhere the launcher becomes the runtime, and the
/// plugin's own process is all that is read.
#[cfg(windows)]
#[tokio::test]
async fn on_windows_what_a_plugin_starts_counts_in_its_usage() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let before = within(plugin.usage()).await.expect("it runs");
    let child: u32 = one(connection.as_ref(), "child 64")
        .await
        .parse()
        .expect("a process id");
    assert_ne!(child, before.pid);
    let after = within(plugin.usage()).await.expect("it runs");
    assert_eq!(
        after.pid, before.pid,
        "the plugin's own id, not its child's"
    );
    let memory = |usage: &spelaion_plugin_host::ProcessUsage| usage.memory_bytes.expect("memory");
    assert!(
        memory(&after) >= memory(&before) + 60 * 1024 * 1024,
        "the child's 64 MiB: {before:?} then {after:?}"
    );
    let cpu = |usage: &spelaion_plugin_host::ProcessUsage| usage.cpu_seconds.expect("time");
    assert!(
        cpu(&after) >= cpu(&before) + 0.2,
        "the child's processor time: {before:?} then {after:?}"
    );
    drop(connection);
}

#[tokio::test]
async fn a_restart_loses_its_sessions_and_the_next_connection_starts_a_new_process() {
    // SDB-399: what Settings › Plugins' Restart does. The sessions are lost (ADR-028), nothing
    // is run again, and the next connection starts the program again.
    let plugin = Plugin::new(PROGRAM);
    let before = connect(&plugin).await;
    let pid = within(plugin.usage()).await.expect("it runs").pid;
    within(plugin.stop()).await;
    assert!(before.is_closed(), "its session is lost");
    assert_eq!(within(plugin.usage()).await, None);
    let after = connect(&plugin).await;
    let usage = within(plugin.usage()).await.expect("it runs again");
    assert_ne!(usage.pid, pid, "a new process");
    assert_eq!(
        usage.sessions, 1,
        "only the new session: the old one is not reopened"
    );
    assert!(before.is_closed());
    assert!(
        before
            .execute("engine", &ExecOptions::default())
            .await
            .is_err()
    );
    assert_eq!(one(after.as_ref(), "engine").await, "test");
}

#[tokio::test]
async fn the_plugin_ends_when_its_input_closes() {
    let mut child = std::process::Command::new(PROGRAM)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // Closing its standard input is all it takes: no message, no signal.
    drop(child.stdin.take());
    for _ in 0..200 {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{status}");
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let _ = child.kill();
    panic!("the plugin outlived its standard input");
}

/// A file of this test, that does not exist yet.
fn kept_file(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("spelaion-kept-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

/// What a `file:` database wrote: every line it kept, then `closed`, for each time it closed.
fn written(path: &PathBuf) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn a_stopped_plugin_lets_its_driver_write_what_it_holds_before_it_ends() {
    // What a DuckDB file goes through when the app quits, or replaces the plugin, while it
    // writes: the connection is closed, and the driver writes what it holds into the file on a
    // thread of its own. Killed at once, the plugin would leave the file without it.
    let path = kept_file("stopped");
    let database = format!("file:{}", path.display());
    let plugin = Plugin::new(PROGRAM);
    let mut expected = Vec::new();
    for i in 0..20 {
        // Each time from a new process: the one stopped before is started again.
        let connection = within(plugin.driver("test").connect(&params(&database)))
            .await
            .expect("connecting");
        let line = format!("line-{i}");
        run(connection.as_ref(), &format!("keep {line}")).await;
        // Still open half of the times, as a session the user left open when quitting.
        if i % 2 == 0 {
            drop(connection);
            within(plugin.stop()).await;
        } else {
            within(plugin.stop()).await;
            drop(connection);
        }
        assert!(!within(plugin.is_running()).await);
        expected.extend([line, "closed".to_string()]);
        assert_eq!(written(&path), expected, "after stop {i}");
    }
    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn a_plugin_dropped_lets_its_driver_write_what_it_holds_before_it_ends() {
    let path = kept_file("dropped");
    let plugin = Plugin::new(PROGRAM);
    let connection = within(
        plugin
            .driver("test")
            .connect(&params(&format!("file:{}", path.display()))),
    )
    .await
    .expect("connecting");
    run(connection.as_ref(), "keep the-only-line").await;
    // The last of the plugin goes with these two: its process is asked to end, and waited for.
    drop(connection);
    drop(plugin);
    assert_eq!(written(&path), ["the-only-line", "closed"]);
    let _ = std::fs::remove_file(&path);
}

#[tokio::test]
async fn a_plugin_that_does_not_end_when_asked_is_killed() {
    // Its driver never finishes closing: the plugin is killed after its grace, and stopping it
    // still ends.
    let path = kept_file("hangs");
    let plugin = Plugin::new(PROGRAM);
    let connection = within(
        plugin
            .driver("test")
            .connect(&params(&format!("file-hang:{}", path.display()))),
    )
    .await
    .expect("connecting");
    run(connection.as_ref(), "keep never-written").await;
    drop(connection);
    let started = std::time::Instant::now();
    within(plugin.stop()).await;
    let took = started.elapsed();
    assert!(
        took >= Duration::from_secs(4) && took < Duration::from_secs(20),
        "stopping took {took:?}"
    );
    assert!(!within(plugin.is_running()).await);
    assert!(written(&path).is_empty());
}

#[tokio::test]
async fn a_statement_still_running_does_not_hold_up_the_end() {
    // The plugin stops what it was running when it is asked to end, and does not wait for it
    // (nor is it killed for it).
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let mut events = connection
        .execute("sleep", &ExecOptions::default())
        .await
        .expect("the statement starts");
    assert!(matches!(
        within(events.next()).await,
        Some(Ok(ExecEvent::Columns(_)))
    ));
    let started = std::time::Instant::now();
    within(plugin.stop()).await;
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "stopping took {:?}",
        started.elapsed()
    );
    // What it was reading ends with the plugin's loss, not with silence.
    assert!(matches!(within(events.next()).await, Some(Err(_))));
}

// ------------------------------------------------------------------------ secrets

#[tokio::test]
async fn the_password_is_in_no_argument_and_no_environment_variable() {
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    let started = texts(&run(connection.as_ref(), "started").await);
    // It was started with no arguments at all.
    assert!(
        !started.iter().any(|line| line.starts_with("arg ")),
        "{started:?}"
    );
    // And the password it was given is not in its environment.
    assert!(started.iter().any(|line| line.starts_with("env ")));
    assert!(
        !started.iter().any(|line| line.contains(PASSWORD)),
        "the password is in the plugin's environment"
    );
}

#[tokio::test]
async fn a_plugin_that_repeats_the_password_is_not_heard_saying_it() {
    let lines: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = lines.clone();
    let plugin = Plugin::new(PROGRAM).with_log(Arc::new(move |line: &str| {
        sink.lock().unwrap().push(line.to_string());
    }));

    // In the error of a login that fails.
    let Err(error) = within(plugin.driver("test").connect(&params("leak"))).await else {
        panic!("it connected");
    };
    let message = error.to_string();
    assert!(!message.contains(PASSWORD), "{message}");
    assert!(message.contains(REDACTED), "{message}");

    // In a notice, in every field of an error, and in what it writes to standard error.
    let connection = connect(&plugin).await;
    let events = run(connection.as_ref(), "leak").await;
    let all = format!("{events:?}");
    assert!(!all.contains(PASSWORD), "{all}");
    let Ok(ExecEvent::Notice(notice)) = &events[0] else {
        panic!("{all}");
    };
    assert_eq!(notice.message, format!("your password is {REDACTED}"));
    let Err(DriverError::Database {
        code,
        message,
        detail,
        hint,
        position,
    }) = &events[1]
    else {
        panic!("{all}");
    };
    assert_eq!(code.as_deref(), Some(REDACTED));
    assert_eq!(message, &format!("bad statement near {REDACTED}"));
    assert_eq!(
        detail.as_deref(),
        Some(format!("detail {REDACTED}").as_str())
    );
    assert_eq!(hint.as_deref(), Some(format!("hint {REDACTED}").as_str()));
    assert_eq!(*position, Some(3));

    // The log line arrives, without the password.
    for _ in 0..100 {
        if !lines.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let lines = lines.lock().unwrap().clone();
    assert_eq!(
        lines,
        [format!("debug: connected with password {REDACTED}")]
    );
}

#[tokio::test]
async fn a_renewed_password_reaches_the_plugin_and_is_never_heard_either() {
    // ADR-095: the core renews a short-lived credential on an open session.
    const RENEWED: &str = "renewed-token-9f3a7c";
    let plugin = Plugin::new(PROGRAM);
    let connection = connect(&plugin).await;
    within(connection.renew_password(Secret::new(RENEWED)))
        .await
        .expect("renewing");
    let events = run(connection.as_ref(), "leak").await;
    let all = format!("{events:?}");
    assert!(!all.contains(RENEWED), "{all}");
    assert!(!all.contains(PASSWORD), "{all}");
    let Ok(ExecEvent::Notice(notice)) = &events[0] else {
        panic!("{all}");
    };
    // The plugin uses the new one from then on, and it is taken out like the first.
    assert_eq!(notice.message, format!("your password is {REDACTED}"));
}

// ------------------------------------------------------------------------ conformance

/// The set every plugin runs against itself (ADR-042), run against this one.
#[tokio::test]
async fn the_test_plugin_conforms() {
    use spelaion_plugin_host::conformance::{Target, assert_conforms, check};
    let target = Target {
        program: PROGRAM.into(),
        engine: "test".into(),
        params: params("made"),
        one_row: "rows 1".into(),
        refused: "refused".into(),
        slow: Some("sleep".into()),
    };
    assert_conforms(&target).await;

    // An engine that answers `execute` only when the statement ends is cancelled too: the
    // cancel does not wait for that answer.
    let unanswered = Target {
        slow: Some("sleep-unanswered".into()),
        program: PROGRAM.into(),
        engine: "test".into(),
        params: params("made"),
        one_row: "rows 1".into(),
        refused: "refused".into(),
    };
    within(assert_conforms(&unanswered)).await;

    // And it does find what is wrong: results that are not one row, statements that are not
    // refused, one that ends by itself instead of waiting to be cancelled.
    let wrong = Target {
        one_row: "rows 3".into(),
        refused: "rows 1".into(),
        slow: Some("update".into()),
        engine: "test".into(),
        program: PROGRAM.into(),
        params: params("made"),
    };
    let failures = check(&wrong).await.join(
        "
",
    );
    assert!(failures.contains("returned 3 rows, not one"), "{failures}");
    assert!(failures.contains("was not refused"), "{failures}");
    assert!(
        failures.contains("without saying it was cancelled"),
        "{failures}"
    );
    // A program that is not a plugin, and an engine it does not serve.
    let not_served = Target {
        engine: "postgres".into(),
        ..target
    };
    let failures = check(&not_served).await.join(
        "
",
    );
    assert!(failures.contains("not \"postgres\""), "{failures}");
}

#[tokio::test]
async fn a_plugin_of_requests_is_checked_through_requests() {
    use spelaion_plugin_host::conformance::{
        RequestTarget, assert_conforms_requests, check_requests,
    };
    let target = RequestTarget {
        program: PROGRAM.into(),
        engine: "test".into(),
        params: params("made"),
        one_row: serde_json::json!({"run": "rows 1"}),
        refused: serde_json::json!({"run": "refused"}),
        slow: Some(serde_json::json!({"run": "sleep"})),
    };
    assert_conforms_requests(&target).await;

    let wrong = RequestTarget {
        one_row: serde_json::json!({"run": "rows 3"}),
        refused: serde_json::json!({"run": "rows 1"}),
        slow: Some(serde_json::json!({"run": "update"})),
        ..target
    };
    let failures = check_requests(&wrong).await.join("\n");
    assert!(failures.contains("returned 3 rows, not one"), "{failures}");
    assert!(failures.contains("was not refused"), "{failures}");
    assert!(
        failures.contains("without saying it was cancelled"),
        "{failures}"
    );

    // A plugin that chose 1.0 cannot pass as a plugin of requests.
    let program = program_named("minor-zero-conformance");
    let old = RequestTarget {
        program: program.clone(),
        engine: "test".into(),
        params: params("made"),
        one_row: serde_json::json!({"run": "rows 1"}),
        refused: serde_json::json!({"run": "refused"}),
        slow: None,
    };
    let failures = check_requests(&old).await.join("\n");
    assert!(
        failures.contains("speaks version 1.0 of the protocol; requests need 1.1"),
        "{failures}"
    );
    let _ = std::fs::remove_file(program);
}

/// A plugin that is not part of SpelaionDB (ADR-055, point 5) says whose it is before each of
/// its errors: what it reports, what the host says about it, and why it was not started. Its
/// secrets are still taken out, and a cancellation stays a cancellation.
#[tokio::test]
async fn a_plugin_with_an_attribution_says_whose_it_is_in_its_errors() {
    const WHOSE: &str = "plugin acme 1.0.0 (not part of SpelaionDB)";
    let plugin = Plugin::new(PROGRAM).with_attribution(WHOSE);
    assert_eq!(plugin.attribution(), Some(WHOSE));
    let Err(DriverError::Connection(message)) =
        within(plugin.driver("test").connect(&params("refuse"))).await
    else {
        panic!("it connected");
    };
    assert_eq!(message, format!("{WHOSE}: no database for app"));
    let Err(DriverError::Connection(message)) =
        within(plugin.driver("test").connect(&params("leak"))).await
    else {
        panic!("it connected");
    };
    assert!(message.starts_with(WHOSE), "{message}");
    assert!(!message.contains(PASSWORD), "{message}");
    let Err(error) = within(plugin.driver("postgres").connect(&params("made"))).await else {
        panic!("it connected");
    };
    assert!(error.to_string().contains(WHOSE), "{error}");
    // One that may not be started says so with whose it is.
    let refused = Plugin::new(PROGRAM)
        .with_check(Arc::new(|_: &std::path::Path| {
            Err("its file changed".to_string())
        }))
        .with_attribution(WHOSE);
    let Err(error) = within(refused.driver("test").connect(&params("made"))).await else {
        panic!("it was started");
    };
    assert!(error.to_string().contains(WHOSE), "{error}");
    assert!(error.to_string().contains("its file changed"), "{error}");
    assert!(matches!(
        spelaion_plugin_host::attribute(Some(WHOSE), DriverError::Cancelled),
        DriverError::Cancelled
    ));
    // Ours say nothing more.
    let Err(DriverError::Connection(message)) = within(
        Plugin::new(PROGRAM)
            .driver("test")
            .connect(&params("refuse")),
    )
    .await
    else {
        panic!("it connected");
    };
    assert_eq!(message, "no database for app");
}
