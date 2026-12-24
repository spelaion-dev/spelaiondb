//! A relation's properties, partitions and dependencies (SDB-393) on every engine the details
//! are shown for: SQLite and DuckDB always; PostgreSQL, MySQL, MariaDB and SQL Server with their
//! `SPELAION_TEST_*` variables (without them they are skipped, which does not count as
//! tested).
//!
//! SQLite's are read here (its driver is compiled in); every other engine's come from its
//! plugin's own repository, and each plugin's tests check them against its engine in full. What
//! this file checks is that every build `plugins.toml` pins does tell them: an engine that
//! stops telling its properties, its partitions or its dependencies fails here, by name. That a
//! plugin of a protocol older than 1.2 is not asked, and its engine then tells none, is
//! `spelaion-test-plugin`'s `tests/protocol.rs`.

use crate::engines;
use crate::support;

use std::path::Path;
use std::sync::Arc;

use futures_util::StreamExt;
use spelaion_core::{CoreEvent, ResultStore, Session};
use spelaion_driver_api::{
    ConnectParams, DependencyInfo, DependencyKind, Driver, Secret, TlsMode, property,
};

struct Case {
    label: &'static str,
    driver: Arc<dyn Driver>,
    params: ConnectParams,
    schema: &'static str,
    /// A property the engine keeps of every table; `None` when a plain one has none (SQLite's
    /// are its options and a virtual table's module).
    property: Option<&'static str>,
    /// How a table partitioned by a range is made and dropped, on an engine that has them.
    partitioned: Option<Partitioned>,
}

/// Gives, for the name of a table, the statements that make it with two partitions, and the
/// ones that drop what they made besides the table itself.
type Partitioned = fn(&str) -> (Vec<String>, Vec<String>);

fn partitioned_postgres(table: &str) -> (Vec<String>, Vec<String>) {
    let make = vec![
        format!("create table {table} (id int not null, y int not null) partition by range (y)"),
        format!("create table {table}_a partition of {table} for values from (2024) to (2025)"),
        format!("create table {table}_b partition of {table} default"),
    ];
    (make, Vec::new())
}

fn partitioned_mysql(table: &str) -> (Vec<String>, Vec<String>) {
    let make = vec![format!(
        "create table {table} (id int not null, y int not null) partition by range (y) \
         (partition a values less than (2025), partition b values less than maxvalue)"
    )];
    (make, Vec::new())
}

fn partitioned_sqlserver(table: &str) -> (Vec<String>, Vec<String>) {
    let make = vec![
        format!("create partition function {table}_f (int) as range right for values (2025)"),
        format!("create partition scheme {table}_s as partition {table}_f all to ([PRIMARY])"),
        format!("create table {table} (id int not null, y int not null) on {table}_s (y)"),
    ];
    let drops = vec![
        format!(
            "if exists (select 1 from sys.partition_schemes where name = '{table}_s') \
             drop partition scheme {table}_s"
        ),
        format!(
            "if exists (select 1 from sys.partition_functions where name = '{table}_f') \
             drop partition function {table}_f"
        ),
    ];
    (make, drops)
}

fn server(var: &str) -> Option<(String, u16)> {
    let Ok(addr) = std::env::var(var) else {
        eprintln!("{var} not set: skipped");
        return None;
    };
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    Some((host.to_string(), port.parse().expect("port")))
}

fn login(host: &str, port: u16, user: &str, password: &str, database: &str) -> ConnectParams {
    ConnectParams {
        host: host.into(),
        port,
        user: user.into(),
        password: Some(Secret::new(password)),
        database: database.into(),
        ..Default::default()
    }
}

async fn cases() -> Vec<Case> {
    let dir = crate::support::run_dir("spelaion-details");
    let duck = dir.join("details.duckdb");
    let _ = std::fs::remove_file(&duck);
    engines::create_database(spelaion_config::Engine::Duckdb, &duck).await;
    let sqlite = dir.join("details.sqlite");
    std::fs::write(&sqlite, b"").unwrap();
    let file = |path: &Path| ConnectParams {
        database: path.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let mut out = vec![
        Case {
            label: "sqlite",
            driver: engines::sqlite(),
            params: file(&sqlite),
            schema: "main",
            property: None,
            partitioned: None,
        },
        Case {
            label: "duckdb",
            driver: engines::duckdb(),
            params: file(&duck),
            schema: "main",
            property: Some(property::PERSISTENCE),
            partitioned: None,
        },
    ];
    if let Some((host, port)) = server("SPELAION_TEST_PG") {
        out.push(Case {
            label: "postgres",
            driver: engines::postgres(),
            params: login(&host, port, "spelaion", "spelaion", "spelaion"),
            schema: "public",
            property: Some(property::OWNER),
            partitioned: Some(partitioned_postgres),
        });
    }
    for (label, var, driver) in [
        ("mysql", "SPELAION_TEST_MYSQL", engines::mysql()),
        ("mariadb", "SPELAION_TEST_MARIADB", engines::mariadb()),
    ] {
        if let Some((host, port)) = server(var) {
            out.push(Case {
                label,
                driver,
                params: login(&host, port, "spelaion", "spelaion", "spelaion"),
                schema: "spelaion",
                property: Some(property::ENGINE),
                partitioned: Some(partitioned_mysql),
            });
        }
    }
    if let Some((host, port)) = server("SPELAION_TEST_MSSQL") {
        out.push(Case {
            label: "sqlserver",
            driver: engines::sqlserver(),
            params: ConnectParams {
                tls: TlsMode::Require,
                ..login(&host, port, "sa", "Spelaion-test-1", "tempdb")
            },
            schema: "dbo",
            property: Some(property::OWNER),
            partitioned: Some(partitioned_sqlserver),
        });
    }
    out
}

async fn run(label: &str, session: &Session, sql: &str) {
    let events: Vec<CoreEvent> = session.run_script(sql).collect().await;
    for event in &events {
        if let CoreEvent::StatementFailed { error, .. } = event {
            panic!("{label}: {sql}\n→ {}", error.message);
        }
    }
}

/// The objects a run makes on an engine.
struct Names {
    table: String,
    /// It has a foreign key to `table`.
    child: String,
    view: String,
    partitioned: String,
}

#[tokio::test(flavor = "multi_thread")]
async fn every_engine_tells_its_details() {
    let _turn = crate::serial::file_turn(module_path!());
    let pid = std::process::id();
    // Gathered from every engine, so that one run names all the ones that stopped telling.
    let mut untold = Vec::new();
    for case in cases().await {
        let label = case.label;
        let conn = case
            .driver
            .connect(&case.params)
            .await
            .unwrap_or_else(|e| panic!("{label}: connecting: {e}"));
        let session = Session::new(
            conn,
            spelaion_dialect::for_engine(case.driver.engine()).expect("a dialect"),
            Arc::new(ResultStore::new()),
        );
        let names = Names {
            table: format!("details_t_{pid}"),
            child: format!("details_c_{pid}"),
            view: format!("details_v_{pid}"),
            partitioned: format!("details_p_{pid}"),
        };
        let (make, also) = case
            .partitioned
            .map(|statements| statements(&names.partitioned))
            .unwrap_or_default();
        let mut drops = vec![
            format!("drop view if exists {}", names.view),
            format!("drop table if exists {}", names.child),
            format!("drop table if exists {}", names.table),
            format!("drop table if exists {}", names.partitioned),
        ];
        drops.extend(also);
        for sql in &drops {
            run(label, &session, sql).await;
        }
        // The servers are shared: what a failed run leaves must not reach the next one.
        support::cleaning_up(
            details_on(&case, &session, &names, &make, &mut untold),
            |panicked| support::run_cleanup(label, &session, &drops, panicked),
        )
        .await;
    }
    assert!(untold.is_empty(), "\n{}", untold.join("\n"));
}

/// Makes the objects on one engine and reads their details. What the engine does not tell goes
/// to `untold`, one line for each.
async fn details_on(
    case: &Case,
    session: &Session,
    names: &Names,
    partitioned: &[String],
    untold: &mut Vec<String>,
) {
    let (label, schema) = (case.label, case.schema);
    let Names {
        table, child, view, ..
    } = names;
    let base = [
        format!("create table {table} (id int not null primary key, note varchar(20))"),
        format!(
            "create table {child} (id int not null primary key, t_id int, \
             foreign key (t_id) references {table} (id))"
        ),
        format!("create view {view} as select id, note from {table}"),
    ];
    for sql in base.iter().chain(partitioned) {
        run(label, session, sql).await;
    }
    let connection = session.connection();

    let properties = connection
        .object_properties(schema, table)
        .await
        .unwrap_or_else(|e| panic!("{label}: properties: {e}"));
    if let Some(kept) = case.property
        && !properties.iter().any(|p| p.name == kept)
    {
        untold.push(format!("{label}: no `{kept}` in {properties:?}"));
    }

    let partitions = async |name: &str| {
        connection
            .table_partitions(schema, name)
            .await
            .unwrap_or_else(|e| panic!("{label}: partitions: {e}"))
    };
    // A table that is not partitioned has no partitions, whatever the engine tells.
    assert_eq!(partitions(table).await, None, "{label}");
    if case.partitioned.is_some() {
        let told = partitions(&names.partitioned).await;
        if !told
            .as_ref()
            .is_some_and(|p| p.method.starts_with("range") && p.partitions.len() == 2)
        {
            untold.push(format!(
                "{label}: a range of two partitions told as {told:?}"
            ));
        }
    }

    // What the engine records is listed, and a kind it does not record is said untracked: never
    // left out in silence.
    let lists = |list: &[DependencyInfo], kind: DependencyKind, name: &str| {
        list.iter()
            .any(|d| d.kind == kind && d.name.eq_ignore_ascii_case(name))
    };
    for name in [table, child, view] {
        let told = connection
            .object_dependencies(schema, name)
            .await
            .unwrap_or_else(|e| panic!("{label}: dependencies: {e}"));
        let complete = told.as_ref().is_some_and(|d| {
            if name == table {
                // DuckDB and MariaDB do not record which views read a table.
                lists(&d.used_by, DependencyKind::ForeignKey, child)
                    && (lists(&d.used_by, DependencyKind::View, view)
                        || d.untracked.contains(&DependencyKind::View))
            } else if name == child {
                lists(&d.uses, DependencyKind::Table, table)
            } else {
                lists(&d.uses, DependencyKind::Table, table)
                    || d.untracked.contains(&DependencyKind::Table)
            }
        });
        if !complete {
            untold.push(format!(
                "{label}: the dependencies of {name} told as {told:?}"
            ));
        }
    }
}
