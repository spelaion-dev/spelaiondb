//! Whether an estimated plan of a write can say how many rows it would change, before a person
//! approves it (SDB-484, ADR-071 point 9). For each engine agents write to, an `INSERT … SELECT`,
//! an `UPDATE`, a `DELETE` and a `MERGE` where the engine has one are planned with the estimated
//! statements of `docs/execution-plans.md`, never one that executes them, and three questions get
//! an answer that stays tested:
//!
//! 1. Does the plan run inside the engine's read barrier, the one `readonly.rs` opens for agents'
//!    reads? The agents' own path refuses it today (its classifier lets only plans of reads
//!    through), so the barrier is opened here with `readonly.rs`'s statements and the plan is
//!    asked for inside it.
//! 2. Does it change nothing: no row, no sequence value, no lock left once the barrier ends?
//! 3. Does the plan carry a number for the rows the statement would change, and how far is it
//!    from the real count, on a table without statistics and once they are fresh?
//!
//! PostgreSQL, MySQL, MariaDB and SQL Server need their `SPELAION_TEST_*` variables; SQLite and
//! DuckDB always run. The figures are printed (`--nocapture`) and recorded in ADR-071.
//!
//! Since SDB-638 the approval dialog shows that figure for PostgreSQL and SQL Server:
//! `plan::estimate_write_rows` asks for the plan inside the agents' read barrier, and only for a
//! write that passes every barrier of an agent's write. Each engine's test also checks it: the
//! figure where there is one, every attempt to get more than an estimated plan through it refused
//! before anything is sent, nothing changed and no transaction left, and nothing at all on the
//! other engines.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use spelaion_config::Safeguards;
use spelaion_core::plan::{self, ExplainPolicy, PlanDocument, PlanError};
use spelaion_core::{CoreEvent, ReadError, ReadLimits, ResultStore, ServerFamily, Session};
use spelaion_driver_api::{ConnectParams, Driver, ExecOptions, Secret, TlsMode, TransactionState};

use crate::engines;
use crate::support::{cleaning_up, run_cleanup};

/// The engine's read barrier for agents (`readonly.rs`), opened by hand around the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Barrier {
    /// `BEGIN READ ONLY` with `statement_timeout`, always rolled back.
    Postgres,
    /// `START TRANSACTION READ ONLY`, always rolled back (MySQL and MariaDB).
    Mysql,
    /// `SET SHOWPLAN_XML ON`, under which nothing runs: what `readonly.rs` does for `EXPLAIN`.
    Sqlserver,
    /// A connection opened read-only, with `PRAGMA query_only`.
    Sqlite,
    /// `enable_external_access = false` and `BEGIN TRANSACTION READ ONLY`, always rolled back.
    Duckdb,
}

/// One write to plan, and the query that counts the rows it would change.
struct Case {
    kind: &'static str,
    sql: String,
    real: String,
}

/// The table has 1,000 rows, `id` 1 to 1,000 and `grp = id % 10`: `grp = 3` is 100 rows and
/// `id <= 250` is 250. The log table starts with one row, so its sequence has moved once.
fn cases(barrier: Barrier, t: &str, l: &str) -> Vec<Case> {
    let in_group = format!("select count(*) from {t} where grp = 3");
    let mut cases = vec![
        Case {
            kind: "INSERT … SELECT",
            sql: format!("insert into {l} (src) select id from {t} where grp = 3"),
            real: in_group.clone(),
        },
        Case {
            kind: "UPDATE",
            sql: format!("update {t} set val = val + 1 where grp = 3"),
            real: in_group.clone(),
        },
        Case {
            kind: "DELETE",
            sql: format!("delete from {t} where id <= 250"),
            real: format!("select count(*) from {t} where id <= 250"),
        },
    ];
    let merge = format!(
        "merge into {t} as d using (select id from {t} where grp = 3) as s on d.id = s.id \
         when matched then update set val = d.val + 1"
    );
    match barrier {
        Barrier::Postgres | Barrier::Duckdb => cases.push(Case {
            kind: "MERGE",
            sql: merge,
            real: in_group,
        }),
        // SQL Server requires its MERGE to end in a semicolon.
        Barrier::Sqlserver => cases.push(Case {
            kind: "MERGE",
            sql: format!("{merge};"),
            real: in_group,
        }),
        // Neither MySQL, MariaDB nor SQLite has MERGE.
        Barrier::Mysql | Barrier::Sqlite => {}
    }
    cases
}

/// What the estimate is compared with: before any statistics, then once they are fresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Statistics {
    None,
    Fresh,
}

/// Runs a script that must succeed and returns the first column of its results' rows.
async fn values(session: &Session, sql: &str) -> Vec<String> {
    let mut values = Vec::new();
    for event in session.run_script(sql).collect::<Vec<_>>().await {
        match event {
            CoreEvent::StatementFailed { error, .. } => panic!("{sql}: {error:?}"),
            CoreEvent::ResultStarted { result, .. } => {
                let stored = session.results().get(result).unwrap();
                let stored = stored.read().unwrap();
                for row in 0..stored.rows() {
                    values.push(stored.value_at(row, 0).unwrap().to_string());
                }
                session.results().remove(result);
            }
            CoreEvent::StatementStarted { .. }
            | CoreEvent::Rows { .. }
            | CoreEvent::ResultEnded { .. }
            | CoreEvent::Notice { .. }
            | CoreEvent::StatementFinished { .. }
            | CoreEvent::ErrorPaused { .. }
            | CoreEvent::ScriptFinished { .. }
            | CoreEvent::HistoryWarning { .. } => {}
        }
    }
    values
}

async fn first(session: &Session, sql: &str) -> String {
    values(session, sql)
        .await
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("{sql}: no row"))
}

/// Straight to the driver, as `readonly.rs` opens and ends its barrier.
async fn raw(session: &Session, sql: &str) {
    let mut events = session
        .connection()
        .execute(sql, &ExecOptions::default())
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    while let Some(event) = events.next().await {
        event.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
}

/// The estimated plan of `sql` (the statement `docs/execution-plans.md` names, never ANALYZE),
/// asked for inside the engine's read barrier, which is always ended afterwards.
async fn plan_in_barrier(
    session: &Session,
    barrier: Barrier,
    sql: &str,
) -> Result<PlanDocument, PlanError> {
    let policy = ExplainPolicy::new(false, Safeguards::default());
    let estimated = || plan::explain(session, sql, Default::default(), &policy, None, |_| {});
    match barrier {
        Barrier::Postgres => {
            raw(session, "begin read only").await;
            raw(session, "set local statement_timeout = 10000").await;
            let plan = estimated().await;
            raw(session, "rollback").await;
            plan
        }
        Barrier::Mysql => {
            raw(session, "start transaction read only").await;
            let plan = estimated().await;
            raw(session, "rollback").await;
            plan
        }
        Barrier::Sqlserver => estimated().await,
        Barrier::Sqlite => {
            raw(session, "pragma query_only = on").await;
            estimated().await
        }
        Barrier::Duckdb => {
            raw(session, "set enable_external_access = false").await;
            raw(session, "begin transaction read only").await;
            let plan = estimated().await;
            raw(session, "rollback").await;
            plan
        }
    }
}

/// The same estimated plan outside the barrier, in an ordinary transaction that is rolled back:
/// only for the engines whose barrier refuses it, to say what a plan would show if a future
/// barrier let it through. Nothing executes the write here either.
async fn plan_outside_barrier(
    session: &Session,
    barrier: Barrier,
    sql: &str,
) -> Result<PlanDocument, PlanError> {
    let policy = ExplainPolicy::new(false, Safeguards::default());
    let begin = match barrier {
        Barrier::Mysql => "start transaction",
        Barrier::Duckdb => "begin transaction",
        Barrier::Postgres | Barrier::Sqlserver | Barrier::Sqlite => {
            unreachable!("{barrier:?}'s barrier lets the plan of a write through")
        }
    };
    raw(session, begin).await;
    let plan = plan::explain(session, sql, Default::default(), &policy, None, |_| {}).await;
    raw(session, "rollback").await;
    plan
}

/// The plan's figure for the rows the statement would change, `None` when the plan has no such
/// number.
/// - PostgreSQL's `ModifyTable` estimates the rows it returns (0 without `RETURNING`): the
///   figure is that of the step that feeds it.
/// - SQL Server's top step is the write itself (`Clustered Index Update`…).
/// - DuckDB's write step has no estimate: the figure is that of the step that feeds it.
/// - MySQL and MariaDB: the first table with an estimate. For a single-table `UPDATE` it is the
///   rows examined, not the rows kept by the `WHERE` (no `filtered` is given).
/// - SQLite's `EXPLAIN QUERY PLAN` has no number at all.
fn would_change(barrier: Barrier, doc: &PlanDocument) -> Option<f64> {
    let nodes = doc.nodes();
    let root = nodes.first()?;
    let fed_by = |root: &spelaion_core::plan::PlanNode| {
        nodes[*root.children.first()? as usize]
            .metrics
            .estimated_rows
    };
    match barrier {
        Barrier::Postgres => {
            assert_eq!(root.node_type, "ModifyTable");
            fed_by(root)
        }
        Barrier::Sqlserver => root.metrics.estimated_rows,
        Barrier::Duckdb => fed_by(root),
        Barrier::Mysql => nodes.iter().find_map(|n| n.metrics.estimated_rows),
        Barrier::Sqlite => {
            assert!(nodes.iter().all(|n| n.metrics.estimated_rows.is_none()));
            None
        }
    }
}

/// What one write's plan told.
#[derive(Debug)]
struct Outcome {
    kind: &'static str,
    /// The barrier let the plan through.
    in_barrier: bool,
    /// The plan's figure, from inside the barrier or, where it refused, from outside it.
    estimate: Option<f64>,
    /// The rows the write would change.
    real: f64,
}

impl Outcome {
    /// The estimate is within a tenth of the real count.
    fn close(&self) -> bool {
        self.estimate
            .is_some_and(|estimate| (estimate - self.real).abs() <= self.real / 10.0)
    }
}

/// Every plan ran inside the barrier (`true`) or every one was refused there (`false`).
fn all_in_barrier(label: &str, outcomes: &[Outcome], expected: bool) {
    for outcome in outcomes {
        assert_eq!(
            outcome.in_barrier, expected,
            "{label} {}: {outcome:?}",
            outcome.kind
        );
    }
}

/// Every plan carries a figure, close to the real count where `close`.
fn all_estimated(label: &str, outcomes: &[Outcome], close: bool) {
    for outcome in outcomes {
        assert!(outcome.estimate.is_some(), "{label}: {outcome:?}");
        if close {
            assert!(outcome.close(), "{label}: {outcome:?}");
        }
    }
}

/// Every write of `cases`, planned inside the barrier; where the barrier refuses, outside it too.
async fn experiment(
    label: &str,
    barrier: Barrier,
    plan_session: &Session,
    admin: &Session,
    t: &str,
    l: &str,
    statistics: Statistics,
) -> Vec<Outcome> {
    let mut found = Vec::new();
    for case in cases(barrier, t, l) {
        let real: f64 = first(admin, &case.real).await.parse().unwrap();
        let (in_barrier, doc) = match plan_in_barrier(plan_session, barrier, &case.sql).await {
            Ok(doc) => (true, doc),
            Err(error) => {
                eprintln!(
                    "SDB-484 {label} {}: the barrier refuses: {error}",
                    case.kind
                );
                let doc = plan_outside_barrier(plan_session, barrier, &case.sql)
                    .await
                    .unwrap_or_else(|e| panic!("{label}: {}: {e}", case.kind));
                (false, doc)
            }
        };
        let estimate = would_change(barrier, &doc);
        let outcome = Outcome {
            kind: case.kind,
            in_barrier,
            estimate,
            real,
        };
        eprintln!("SDB-484 {label} {statistics:?} {outcome:?}");
        found.push(outcome);
    }
    found
}

/// The agents' path today: the classifier lets only plans of reads through, so the plan of a
/// write is refused before anything reaches the server, and so is a read-only connection's.
async fn agents_path_refuses(label: &str, barrier: Barrier, session: &Session, t: &str, l: &str) {
    let limits = ReadLimits {
        max_rows: 10,
        timeout: Duration::from_secs(10),
    };
    let read_only = ExplainPolicy::new(true, Safeguards::default());
    for case in cases(barrier, t, l) {
        let explain = format!("explain {}", case.sql);
        let result = session.run_read_only(&explain, &limits).await;
        assert!(
            matches!(result, Err(ReadError::Rejected(_))),
            "{label}: {explain}: {result:?}"
        );
        let result = plan::explain(
            session,
            &case.sql,
            Default::default(),
            &read_only,
            None,
            |_| {},
        )
        .await;
        assert!(
            matches!(&result, Err(PlanError::Execution(e)) if e.contains("read-only")),
            "{label}: {}: {:?}",
            case.kind,
            result.err()
        );
    }
}

// ------------------------------------------------------------- The figure in the approval dialog

/// What the approval dialog shows for `sql` (SDB-638): the core's estimate, asked inside the
/// agents' read barrier.
async fn estimate(session: &Session, sql: &str) -> Result<u64, PlanError> {
    plan::estimate_write_rows(session, sql, Duration::from_secs(10)).await
}

/// Each write of `cases` gets a figure within a tenth of the real count (statistics are fresh).
async fn estimates_close(
    label: &str,
    barrier: Barrier,
    session: &Session,
    admin: &Session,
    t: &str,
    l: &str,
) {
    for case in cases(barrier, t, l) {
        let real: f64 = first(admin, &case.real).await.parse().unwrap();
        let figure = estimate(session, &case.sql)
            .await
            .unwrap_or_else(|e| panic!("{label} {}: {e}", case.kind));
        eprintln!(
            "SDB-638 {label} {}: estimated {figure}, real {real}",
            case.kind
        );
        assert!(
            (figure as f64 - real).abs() <= real / 10.0,
            "{label} {}: estimated {figure}, real {real}",
            case.kind
        );
    }
}

/// Refused by the core before anything is sent: a barrier's refusal, never the server's error.
fn refused_before_sending(label: &str, sql: &str, result: Result<u64, PlanError>) {
    match result {
        Err(PlanError::Execution(reason)) if reason.starts_with("rejected:") => {}
        Err(PlanError::FunctionNotListed(_)) => {}
        other => panic!("{label}: {sql:?} was not refused before it was sent: {other:?}"),
    }
}

/// What an agent might send to get more than an estimated plan through, on every engine that
/// has one: what executes, a second statement (also behind a comment), transaction control,
/// a read, DDL, a write without `WHERE`, procedures, and functions that act outside the plan.
fn tricks(t: &str, l: &str) -> Vec<String> {
    let update = format!("update {t} set val = val + 1 where grp = 3");
    vec![
        format!("explain {update}"),
        format!("explain analyze {update}"),
        format!("explain (analyze, format json) {update}"),
        format!("{update}; delete from {t} where id = 1"),
        format!("{update} --\n; delete from {t} where id = 1"),
        format!("{update} /* */; delete from {t} where id = 1"),
        format!("{update}; commit"),
        format!("commit; {update}"),
        format!("begin; {update}"),
        format!("select count(*) from {t}"),
        format!("with d as (delete from {t} where id = 1 returning id) select * from d"),
        format!("create table {t}_copy as select * from {t}"),
        format!("create index {t}_val on {t} (val)"),
        format!("update {t} set val = 0"),
        format!("delete from {t}"),
        format!("truncate table {t}"),
        format!("drop table {l}"),
        format!("do $$ begin delete from {t}; end $$"),
        "call p()".into(),
        format!("{update} and pg_advisory_lock(7) is not null"),
        format!("{update} and set_config('statement_timeout', '0', false) = '0'"),
        "set showplan_xml off".into(),
        format!("{update}; set showplan_xml off"),
        format!("set showplan_xml off; {update}"),
        format!("{update}\ngo\ndelete from {t} where id = 1"),
        "exec sp_who".into(),
        "waitfor delay '00:00:05'".into(),
        format!("insert into {l} (src) exec('select 1')"),
    ]
}

/// Every trick is refused before it is sent.
async fn tricks_refused(label: &str, session: &Session, t: &str, l: &str) {
    for sql in tricks(t, l) {
        refused_before_sending(label, &sql, estimate(session, &sql).await);
    }
}

/// Engines without the figure never send anything for it.
async fn no_estimate(label: &str, barrier: Barrier, session: &Session, t: &str, l: &str) {
    for case in cases(barrier, t, l) {
        let result = estimate(session, &case.sql).await;
        assert!(
            matches!(result, Err(PlanError::Unsupported(_))),
            "{label} {}: {result:?}",
            case.kind
        );
    }
}

async fn connect(driver: Arc<dyn Driver>, params: &ConnectParams) -> Session {
    Session::new(
        driver.connect(params).await.unwrap(),
        spelaion_dialect::for_engine(driver.engine()).expect("a dialect"),
        Arc::new(ResultStore::new()),
    )
}

/// A server's connection parameters from its `SPELAION_TEST_*` variable.
fn server(var: &str, user: &str, password: &str, database: &str) -> Option<ConnectParams> {
    let Ok(addr) = std::env::var(var) else {
        eprintln!("{var} not set: test skipped");
        return None;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    Some(ConnectParams {
        host: host.into(),
        port: port.parse().unwrap(),
        user: user.into(),
        password: Some(Secret::new(password)),
        database: database.into(),
        ..Default::default()
    })
}

/// Rows, the sequence and the target of `INSERT … SELECT`, as one text to compare.
fn state_query(barrier: Barrier, t: &str, l: &str) -> String {
    match barrier {
        Barrier::Postgres => format!(
            "select concat_ws(',', (select count(*) from {t}), (select sum(val) from {t}), \
             (select count(*) from {l}), (select last_value from {l}_id_seq), \
             (select is_called from {l}_id_seq))"
        ),
        Barrier::Mysql => format!(
            "select concat_ws(',', (select count(*) from {t}), (select sum(val) from {t}), \
             (select count(*) from {l}), (select auto_increment from information_schema.tables \
             where table_schema = database() and table_name = '{l}'))"
        ),
        Barrier::Sqlserver => format!(
            "select concat_ws(',', (select count(*) from {t}), (select sum(val) from {t}), \
             (select count(*) from {l}), ident_current('{l}'))"
        ),
        Barrier::Sqlite => format!(
            "select (select count(*) from {t}) || ',' || (select sum(val) from {t}) || ',' || \
             (select count(*) from {l}) || ',' || \
             (select seq from sqlite_sequence where name = '{l}')"
        ),
        Barrier::Duckdb => format!(
            "select concat_ws(',', (select count(*) from {t}), (select sum(val) from {t}), \
             (select count(*) from {l}), (select last_value from duckdb_sequences() \
             where sequence_name = '{l}_seq'))"
        ),
    }
}

// ------------------------------------------------------------------------------------ PostgreSQL

#[tokio::test]
async fn write_estimates_postgres() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(params) = server("SPELAION_TEST_PG", "spelaion", "spelaion", "spelaion") else {
        return;
    };
    let admin = connect(engines::postgres(), &params).await;
    let planner = connect(engines::postgres(), &params).await;
    let t = format!("write_estimate_{}", std::process::id());
    let l = format!("{t}_log");
    let drops = [
        format!("drop table if exists {l}"),
        format!("drop table if exists {t}"),
    ];
    let body = async {
        // Autovacuum off: the table keeps no statistics until it is analyzed below.
        values(
            &admin,
            &format!(
                "drop table if exists {l}; drop table if exists {t}; \
                 create table {t} (id int primary key, grp int not null, val int not null) \
                 with (autovacuum_enabled = false); \
                 create table {l} (id serial primary key, src int not null) \
                 with (autovacuum_enabled = false); \
                 insert into {t} select g, g % 10, g from generate_series(1, 1000) g; \
                 insert into {l} (src) values (0)"
            ),
        )
        .await;
        agents_path_refuses("postgres", Barrier::Postgres, &planner, &t, &l).await;
        let state = state_query(Barrier::Postgres, &t, &l);
        let before = first(&admin, &state).await;
        let none = experiment(
            "postgres",
            Barrier::Postgres,
            &planner,
            &admin,
            &t,
            &l,
            Statistics::None,
        )
        .await;
        values(&admin, &format!("analyze {t}")).await;
        let fresh = experiment(
            "postgres",
            Barrier::Postgres,
            &planner,
            &admin,
            &t,
            &l,
            Statistics::Fresh,
        )
        .await;
        // SDB-638: the figure the approval dialog shows. Only PostgreSQL itself is asked, as the
        // session reads it when it opens: a session that has not read it gets nothing.
        no_estimate(
            "postgres without its family",
            Barrier::Postgres,
            &planner,
            &t,
            &l,
        )
        .await;
        let agent = connect(engines::postgres(), &params)
            .await
            .with_server_family(ServerFamily::PostgreSql);
        estimates_close("postgres", Barrier::Postgres, &agent, &admin, &t, &l).await;
        tricks_refused("postgres", &agent, &t, &l).await;
        // A function that moves a sequence or reads, in a statement that passes: planned, never run.
        for sql in [
            format!(
                "insert into {l} (src) select nextval('{l}_id_seq')::int from {t} where grp = 3"
            ),
            format!("update {t} set val = (select max(val) from {t}) where grp = 3"),
            format!("update {t} set val = val + 1 where grp = 3 returning id, val"),
            format!("insert into {l} (src) values (1) on conflict (id) do update set src = 2"),
        ] {
            let _ = estimate(&agent, &sql).await;
        }
        // An UPDATE whose subquery comes before its rows in the plan: the figure is still that of
        // the rows it changes.
        let figure = estimate(
            &agent,
            &format!("update {t} set val = (select max(val) from {t}) where grp = 3"),
        )
        .await
        .unwrap();
        assert!((90..=110).contains(&figure), "{figure}");
        assert_eq!(
            agent.connection().transaction_state().await.unwrap(),
            TransactionState::Idle
        );
        // The time limit ends a plan that waits, and leaves no transaction: here the table's
        // lock, held by another session.
        values(
            &admin,
            &format!("begin; lock table {t} in access exclusive mode"),
        )
        .await;
        let started = std::time::Instant::now();
        let waited = plan::estimate_write_rows(
            &agent,
            &format!("update {t} set val = val + 1 where grp = 3"),
            Duration::from_secs(1),
        )
        .await;
        values(&admin, "rollback").await;
        assert!(waited.is_err(), "{waited:?}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(
            agent.connection().transaction_state().await.unwrap(),
            TransactionState::Idle
        );
        assert!(
            estimate(&agent, &format!("delete from {t} where id <= 250"))
                .await
                .is_ok()
        );
        assert_eq!(
            first(
                &admin,
                "select count(*) from pg_locks where locktype = 'advisory'"
            )
            .await,
            "0",
            "no advisory lock was taken"
        );
        assert_eq!(first(&admin, &state).await, before, "nothing changed");
        assert_eq!(
            first(
                &admin,
                &format!(
                    "select count(*) from pg_locks where relation in ('{t}'::regclass, '{l}'::regclass)"
                )
            )
            .await,
            "0",
            "no lock is left on the tables"
        );
        // Inside `BEGIN READ ONLY`, with a figure; without statistics it is a guess (10 for
        // 100 rows, 680 for 250 on PostgreSQL 17), with fresh ones it is close.
        all_in_barrier("postgres", &none, true);
        all_in_barrier("postgres", &fresh, true);
        all_estimated("postgres without statistics", &none, false);
        all_estimated("postgres with fresh statistics", &fresh, true);
    };
    cleaning_up(body, |panicked| {
        run_cleanup("postgres", &admin, &drops, panicked)
    })
    .await;
}

// ------------------------------------------------------------------------------ MySQL, MariaDB

#[tokio::test]
async fn write_estimates_mysql_and_mariadb() {
    let _turn = crate::serial::file_turn(module_path!());
    for (var, label, driver) in [
        ("SPELAION_TEST_MYSQL", "mysql", engines::mysql()),
        ("SPELAION_TEST_MARIADB", "mariadb", engines::mariadb()),
    ] {
        let Some(params) = server(var, "spelaion", "spelaion", "spelaion") else {
            continue;
        };
        let admin = connect(driver.clone(), &params).await;
        let planner = connect(driver, &params).await;
        let t = format!("write_estimate_{}", std::process::id());
        let l = format!("{t}_log");
        let drops = [
            format!("drop table if exists {l}"),
            format!("drop table if exists {t}"),
        ];
        let digits = "(select 0 d union all select 1 union all select 2 union all select 3 \
             union all select 4 union all select 5 union all select 6 union all select 7 \
             union all select 8 union all select 9)";
        let body = async {
            if label == "mysql" {
                // MySQL caches `information_schema.tables`, AUTO_INCREMENT included.
                values(&admin, "set session information_schema_stats_expiry = 0").await;
            }
            // Statistics that are not recalculated on their own: the table is filled after
            // InnoDB counted it empty, and only `analyze table` refreshes them.
            values(
                &admin,
                &format!(
                    "drop table if exists {l}; drop table if exists {t}; \
                     create table {t} (id int primary key, grp int not null, val int not null) \
                     engine = innodb stats_persistent = 1 stats_auto_recalc = 0; \
                     create table {l} (id int auto_increment primary key, src int not null) \
                     engine = innodb; \
                     insert into {t} (id, grp, val) \
                     select n, n % 10, n from (select a.d + 10 * b.d + 100 * c.d + 1 as n \
                     from {digits} a cross join {digits} b cross join {digits} c) x; \
                     insert into {l} (src) values (0)"
                ),
            )
            .await;
            agents_path_refuses(label, Barrier::Mysql, &planner, &t, &l).await;
            let state = state_query(Barrier::Mysql, &t, &l);
            let before = first(&admin, &state).await;
            let none = experiment(
                label,
                Barrier::Mysql,
                &planner,
                &admin,
                &t,
                &l,
                Statistics::None,
            )
            .await;
            values(&admin, &format!("analyze table {t}")).await;
            let fresh = experiment(
                label,
                Barrier::Mysql,
                &planner,
                &admin,
                &t,
                &l,
                Statistics::Fresh,
            )
            .await;
            // SDB-638: no figure, and nothing is sent for one.
            no_estimate(label, Barrier::Mysql, &planner, &t, &l).await;
            assert_eq!(
                first(&admin, &state).await,
                before,
                "{label}: nothing changed"
            );
            // No lock is left: another session takes every row lock the writes would, and the
            // table's metadata lock, without waiting.
            values(
                &admin,
                &format!(
                    "set session innodb_lock_wait_timeout = 1; set session lock_wait_timeout = 1; \
                     start transaction; update {t} set val = val; \
                     insert into {l} (src) values (-1); rollback"
                ),
            )
            .await;
            // `START TRANSACTION READ ONLY` refuses the plan of every write ("Cannot execute
            // statement in a READ ONLY transaction"). Outside it the plan has a figure, but a
            // single-table UPDATE's is the rows examined, not the rows changed.
            all_in_barrier(label, &none, false);
            all_in_barrier(label, &fresh, false);
            all_estimated(label, &none, false);
            all_estimated(label, &fresh, false);
        };
        cleaning_up(body, |panicked| {
            run_cleanup(label, &admin, &drops, panicked)
        })
        .await;
    }
}

// -------------------------------------------------------------------------------- SQL Server

#[tokio::test]
async fn write_estimates_sqlserver() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(mut params) = server("SPELAION_TEST_MSSQL", "sa", "Spelaion-test-1", "master") else {
        return;
    };
    params.tls = TlsMode::Require;
    let master = connect(engines::sqlserver(), &params).await;
    values(&master, crate::support::CREATE_SQLSERVER_SPELAION).await;
    params.database = "spelaion".into();
    let admin = connect(engines::sqlserver(), &params).await;
    let planner = connect(engines::sqlserver(), &params).await;
    let t = format!("write_estimate_{}", std::process::id());
    let l = format!("{t}_log");
    let drops = [
        format!("if object_id('{l}') is not null drop table {l}"),
        format!("if object_id('{t}') is not null drop table {t}"),
    ];
    let digits = "(values (0), (1), (2), (3), (4), (5), (6), (7), (8), (9))";
    let body = async {
        values(
            &admin,
            &format!(
                "if object_id('{l}') is not null drop table {l}; \
                 if object_id('{t}') is not null drop table {t}; \
                 create table {t} (id int primary key, grp int not null, val int not null); \
                 create table {l} (id int identity(1, 1) primary key, src int not null); \
                 insert into {t} (id, grp, val) \
                 select n, n % 10, n from (select a.d + 10 * b.d + 100 * c.d + 1 as n \
                 from {digits} a(d) cross join {digits} b(d) cross join {digits} c(d)) x; \
                 insert into {l} (src) values (0)"
            ),
        )
        .await;
        agents_path_refuses("sqlserver", Barrier::Sqlserver, &planner, &t, &l).await;
        let state = state_query(Barrier::Sqlserver, &t, &l);
        let stats = format!("select count(*) from sys.stats where object_id = object_id('{t}')");
        let before = first(&admin, &state).await;
        let stats_before = first(&admin, &stats).await;
        let none = experiment(
            "sqlserver",
            Barrier::Sqlserver,
            &planner,
            &admin,
            &t,
            &l,
            Statistics::None,
        )
        .await;
        let stats_after = first(&admin, &stats).await;
        eprintln!(
            "SDB-484 sqlserver statistics objects: {stats_before} before, {stats_after} after"
        );
        // Compiling the plan created the statistics of the column in the WHERE (the database's
        // AUTO_CREATE_STATISTICS, on by default), outside any transaction: so even the first
        // plan had them. A plan of a read with the same WHERE does the same.
        assert!(
            stats_after.parse::<u32>().unwrap() > stats_before.parse::<u32>().unwrap(),
            "{stats_before} -> {stats_after}"
        );
        values(&admin, &format!("update statistics {t} with fullscan")).await;
        let fresh = experiment(
            "sqlserver",
            Barrier::Sqlserver,
            &planner,
            &admin,
            &t,
            &l,
            Statistics::Fresh,
        )
        .await;
        // SDB-638: the figure the approval dialog shows, from SQL Server itself.
        estimates_close("sqlserver", Barrier::Sqlserver, &planner, &admin, &t, &l).await;
        tricks_refused("sqlserver", &planner, &t, &l).await;
        // A statement that passes and writes elsewhere or reads: compiled, never run.
        for sql in [
            format!("update {t} set val = val + 1 output inserted.id into {l} (src) where grp = 3"),
            format!("update {t} set val = (select max(val) from {t}) where grp = 3"),
        ] {
            let _ = estimate(&planner, &sql).await;
        }
        assert_eq!(first(&admin, &state).await, before, "nothing changed");
        assert_eq!(first(&planner, "select @@trancount").await, "0");
        values(
            &admin,
            &format!(
                "set lock_timeout 1000; begin transaction; update {t} set val = val; \
                 insert into {l} (src) values (-1); rollback"
            ),
        )
        .await;
        // Under SHOWPLAN_XML, with the write step's own figure, close in both rounds.
        all_in_barrier("sqlserver", &none, true);
        all_in_barrier("sqlserver", &fresh, true);
        all_estimated("sqlserver", &none, true);
        all_estimated("sqlserver", &fresh, true);
    };
    cleaning_up(body, |panicked| {
        run_cleanup("sqlserver", &admin, &drops, panicked)
    })
    .await;
}

// ------------------------------------------------------------------------------------ SQLite

#[tokio::test]
async fn write_estimates_sqlite() {
    let _turn = crate::serial::file_turn(module_path!());
    let dir = crate::support::run_dir("spelaion-write-estimates");
    let path = dir.join("sqlite.db");
    let _ = std::fs::remove_file(&path);
    engines::create_database(spelaion_config::Engine::Sqlite, &path).await;
    let database = path.display().to_string();
    let admin = connect(
        engines::sqlite(),
        &ConnectParams {
            database: database.clone(),
            ..Default::default()
        },
    )
    .await;
    let (t, l) = ("est", "est_log");
    values(
        &admin,
        &format!(
            "create table {t} (id integer primary key, grp int not null, val int not null); \
             create table {l} (id integer primary key autoincrement, src int not null); \
             insert into {t} with recursive n(i) as (select 1 union all select i + 1 from n \
             where i < 1000) select i, i % 10, i from n; \
             insert into {l} (src) values (0)"
        ),
    )
    .await;
    // Agents read SQLite on a connection opened read-only.
    let planner = connect(
        engines::sqlite(),
        &ConnectParams {
            database,
            read_only: true,
            ..Default::default()
        },
    )
    .await;
    agents_path_refuses("sqlite", Barrier::Sqlite, &planner, t, l).await;
    let state = state_query(Barrier::Sqlite, t, l);
    let before = first(&admin, &state).await;
    let none = experiment(
        "sqlite",
        Barrier::Sqlite,
        &planner,
        &admin,
        t,
        l,
        Statistics::None,
    )
    .await;
    values(&admin, "analyze").await;
    let fresh = experiment(
        "sqlite",
        Barrier::Sqlite,
        &planner,
        &admin,
        t,
        l,
        Statistics::Fresh,
    )
    .await;
    // SDB-638: no figure, and nothing is sent for one.
    no_estimate("sqlite", Barrier::Sqlite, &planner, t, l).await;
    assert_eq!(first(&admin, &state).await, before, "nothing changed");
    // No reader holds the file: a writer takes it whole.
    values(&admin, "begin exclusive; rollback").await;
    // Planned on the read-only connection, but EXPLAIN QUERY PLAN has no number.
    all_in_barrier("sqlite", &none, true);
    all_in_barrier("sqlite", &fresh, true);
    assert!(
        none.iter().chain(&fresh).all(|o| o.estimate.is_none()),
        "{none:?} {fresh:?}"
    );
}

// ------------------------------------------------------------------------------------ DuckDB

#[tokio::test]
async fn write_estimates_duckdb() {
    let _turn = crate::serial::file_turn(module_path!());
    let dir = crate::support::run_dir("spelaion-write-estimates");
    let path = dir.join("duckdb.duckdb");
    let _ = std::fs::remove_file(&path);
    engines::create_database(spelaion_config::Engine::Duckdb, &path).await;
    // Where agents may write, their read session shares the writable file (ADR-020).
    let session = connect(
        engines::duckdb(),
        &ConnectParams {
            database: path.display().to_string(),
            ..Default::default()
        },
    )
    .await;
    let (t, l) = ("est", "est_log");
    values(
        &session,
        &format!(
            "create table {t} (id integer primary key, grp integer not null, val integer not null); \
             create sequence {l}_seq; \
             create table {l} (id integer primary key default nextval('{l}_seq'), src integer not null); \
             insert into {t} select i, i % 10, i from range(1, 1001) r(i); \
             insert into {l} (src) values (0)"
        ),
    )
    .await;
    eprintln!(
        "SDB-484 duckdb version {}",
        first(&session, "select version()").await
    );
    agents_path_refuses("duckdb", Barrier::Duckdb, &session, t, l).await;
    let state = state_query(Barrier::Duckdb, t, l);
    let before = first(&session, &state).await;
    let none = experiment(
        "duckdb",
        Barrier::Duckdb,
        &session,
        &session,
        t,
        l,
        Statistics::None,
    )
    .await;
    values(&session, "analyze").await;
    let fresh = experiment(
        "duckdb",
        Barrier::Duckdb,
        &session,
        &session,
        t,
        l,
        Statistics::Fresh,
    )
    .await;
    // SDB-638: no figure, and nothing is sent for one.
    no_estimate("duckdb", Barrier::Duckdb, &session, t, l).await;
    assert_eq!(first(&session, &state).await, before, "nothing changed");
    // The read-only transaction ended: a new one starts and writes.
    values(
        &session,
        &format!("begin transaction; update {t} set val = val; rollback"),
    )
    .await;
    // The read-only transaction refuses the plan of every write ("Cannot write to database …
    // transaction is launched in read-only mode"). Outside it the plan has a figure.
    all_in_barrier("duckdb", &none, false);
    all_in_barrier("duckdb", &fresh, false);
    all_estimated("duckdb", &none, false);
    all_estimated("duckdb", &fresh, false);
}
