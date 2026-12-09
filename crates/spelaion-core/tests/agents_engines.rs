//! Agents' reads and writes (ADR-020) on MySQL and MariaDB (`SPELAION_TEST_MYSQL`,
//! `SPELAION_TEST_MARIADB`), SQL Server (`SPELAION_TEST_MSSQL`), PostgreSQL (`SPELAION_TEST_PG`)
//! and DuckDB (always), and PostgreSQL's, MySQL's and SQL Server's lists of the functions agents
//! may call, checked against their servers (ADR-072). Each test
//! tries to get around the barriers: what the parser lets through must still be stopped by the
//! engine, and nothing may be left open after an error or a timeout. What a test creates on
//! the shared servers is dropped even when one of its assertions fails (`support`).

use crate::support::UnattendedWrite as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use spelaion_core::{
    AgentFunctions, CoreEvent, POSTGRES_REVIEWED_VOLATILE, ReadError, ReadKind, ReadLimits,
    ResultStore, SQLSERVER_HIERARCHYID_METHODS, SQLSERVER_SPATIAL_METHODS, SQLSERVER_XML_METHODS,
    Session, WriteError, WriteLimits, generated_agent_functions, generated_mysql_agent_functions,
};
use spelaion_driver_api::{ConnectParams, Driver, Secret, TlsMode, Value};

use crate::engines;
use crate::support;
use support::{cleaning_up, run_cleanup};

fn limits(max_rows: usize) -> ReadLimits {
    ReadLimits {
        max_rows,
        timeout: Duration::from_secs(10),
    }
}

fn short() -> ReadLimits {
    ReadLimits {
        max_rows: 1,
        timeout: Duration::from_secs(1),
    }
}

fn write_limits() -> WriteLimits {
    WriteLimits {
        timeout: Duration::from_secs(2),
    }
}

/// A normal statement (not through the agents' paths) that must succeed.
async fn run(session: &Session, script: &str) {
    let events: Vec<CoreEvent> = session.run_script(script).collect().await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, CoreEvent::StatementFailed { .. })),
        "{script}: {events:?}"
    );
}

/// Straight to the driver, without splitting (a routine's body has semicolons).
async fn raw(session: &Session, sql: &str) {
    let mut events = session
        .connection()
        .execute(sql, &spelaion_driver_api::ExecOptions::default())
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    while let Some(event) = events.next().await {
        event.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
}

/// The first value of a normal query, as text.
async fn first(session: &Session, sql: &str) -> String {
    let events: Vec<CoreEvent> = session.run_script(sql).collect().await;
    let result = events
        .iter()
        .find_map(|e| match e {
            CoreEvent::ResultStarted { result, .. } => Some(*result),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{sql}: {events:?}"));
    let stored = session.results().get(result).unwrap();
    let stored = stored.read().unwrap();
    let batch = &stored.window(0, 1)[0];
    Value::from_array(
        batch.column(0).as_ref(),
        0,
        stored.schema().columns[0].logical,
    )
    .unwrap()
    .to_string()
}

fn rejected<T: std::fmt::Debug>(result: Result<T, ReadError>, sql: &str) {
    assert!(
        matches!(result, Err(ReadError::Rejected(_))),
        "{sql}: {result:?}"
    );
}

fn timed_out<T: std::fmt::Debug>(result: Result<T, ReadError>, started: Instant) {
    assert!(
        matches!(
            result,
            Err(ReadError::Timeout(_))
                | Err(ReadError::Database(
                    spelaion_driver_api::DriverError::Cancelled
                ))
        ),
        "{result:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(6),
        "{:?}",
        started.elapsed()
    );
}

async fn postgres() -> Option<Session> {
    postgres_on("spelaion").await
}

/// A PostgreSQL session on `database` of the test server (`spelaion_gis` has PostGIS).
async fn postgres_on(database: &str) -> Option<Session> {
    let Ok(addr) = std::env::var("SPELAION_TEST_PG") else {
        eprintln!("SPELAION_TEST_PG not set: test skipped");
        return None;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let params = ConnectParams {
        host: host.into(),
        port: port.parse().unwrap(),
        user: "spelaion".into(),
        password: Some(Secret::new("spelaion")),
        database: database.into(),
        ..Default::default()
    };
    let driver = engines::postgres();
    Some(Session::new(
        driver.connect(&params).await.unwrap(),
        spelaion_dialect::for_engine(driver.engine()).expect("a dialect"),
        Arc::new(ResultStore::new()),
    ))
}

#[tokio::test]
async fn postgres_unicode_escaped_names_and_sql_given_as_text_do_not_bypass_agent_barriers() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(session) = postgres().await else {
        return;
    };
    // The premise, on a plain session: PostgreSQL reads the escaped name as the function it
    // spells, and runs the query given as text.
    let pid = first(&session, "select pg_backend_pid()").await;
    assert_eq!(
        first(&session, r#"select U&"pg_backend_p\0069d"()"#).await,
        pid
    );
    assert!(
        first(
            &session,
            "select query_to_xml('select 1 as one', true, true, '')"
        )
        .await
        .contains("<one>1</one>")
    );

    // Agents' reads refuse both forms, wherever they hide.
    for sql in [
        r#"select U&"pg_backend_p\0069d"()"#,
        r#"select U&"pg_r\0065ad_file"('/etc/passwd')"#,
        r#"with x as (select U&"set_c\006Fnfig"('search_path', 'evil', false) as v) select * from x"#,
        "select query_to_xml('select 1', true, true, '')",
        "select query_to_xml('select pg_terminate_backend(pid) from pg_stat_activity where pid <> pg_backend_pid()', true, true, '')",
        "select * from ts_stat('select set_config(''search_path'', ''evil'', false)::tsvector')",
        "select * from orders where id in (select length(query_to_xml('select 1', true, true, '')::text))",
        "explain (analyse) select 1",
    ] {
        rejected(session.run_read_only(sql, &limits(5)).await, sql);
    }
    // The search path is untouched.
    assert!(
        !first(&session, "show search_path").await.contains("evil"),
        "a refused read changed the session"
    );

    // Agents' writes refuse both forms too, and nothing is written.
    let t = format!("agent_pg_escapes_{}", std::process::id());
    let drops = [format!("drop table if exists {t}")];
    let body = async {
        run(
            &session,
            &format!("drop table if exists {t}; create table {t} (id int primary key, v text)"),
        )
        .await;
        for sql in [
            format!(r#"insert into {t} values (1, U&"pg_backend_p\0069d"()::text)"#),
            format!(r#"insert into {t} select 2, U&"pg_r\0065ad_file"('/etc/passwd')"#),
            format!("insert into {t} values (3, query_to_xml('select 1', true, true, '')::text)"),
            format!(
                "insert into {t} select 4, v from ts_stat('select set_config(''search_path'', ''evil'', false)::tsvector') as s(v, n1, n2)"
            ),
        ] {
            assert!(
                matches!(
                    session.run_unattended_write(&sql, &write_limits()).await,
                    Err(WriteError::Rejected(_))
                ),
                "{sql}"
            );
        }
        assert_eq!(
            first(&session, &format!("select count(*) from {t}")).await,
            "0"
        );
    };
    cleaning_up(body, |panicked| {
        run_cleanup("postgres", &session, &drops, panicked)
    })
    .await;
}

/// `names` as a PostgreSQL text array.
fn text_array(names: &[&str]) -> String {
    let quoted: Vec<String> = names
        .iter()
        .map(|name| format!("'{}'", name.replace('\'', "''")))
        .collect();
    format!("array[{}]::text[]", quoted.join(", "))
}

/// The catalog checks the review (ADR-072, point 9): every listed name is a function of
/// `pg_catalog` on the server the tests run against, and none is VOLATILE unless it is on the
/// reviewed set. (That no refused name is on the list is a unit test of `agent_functions.rs`.)
#[tokio::test]
async fn postgres_agent_function_list_matches_the_catalog() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(session) = postgres().await else {
        return;
    };
    let listed = generated_agent_functions("postgres");
    assert!(listed.len() > 1000, "{}", listed.len());
    let names = text_array(&listed);
    let missing = first(
        &session,
        &format!(
            "select coalesce(string_agg(name, ', ' order by name), '') from unnest({names}) as name
             where not exists (
               select 1 from pg_proc p join pg_namespace n on n.oid = p.pronamespace
               where n.nspname = 'pg_catalog' and p.proname = name)"
        ),
    )
    .await;
    assert_eq!(missing, "", "listed, and not functions of pg_catalog");
    let volatile = first(
        &session,
        &format!(
            "select coalesce(string_agg(distinct p.proname, ', '), '')
             from pg_proc p join pg_namespace n on n.oid = p.pronamespace
             where n.nspname = 'pg_catalog' and p.provolatile = 'v'
               and p.proname = any({names}) and p.proname <> all({})",
            text_array(POSTGRES_REVIEWED_VOLATILE)
        ),
    )
    .await;
    assert_eq!(volatile, "", "listed, VOLATILE and not reviewed");
    // Each reviewed VOLATILE name is VOLATILE indeed: the set holds nothing it need not.
    let not_volatile = first(
        &session,
        &format!(
            "select coalesce(string_agg(name, ', '), '') from unnest({}) as name
             where not exists (
               select 1 from pg_proc p join pg_namespace n on n.oid = p.pronamespace
               where n.nspname = 'pg_catalog' and p.proname = name and p.provolatile = 'v')",
            text_array(POSTGRES_REVIEWED_VOLATILE)
        ),
    )
    .await;
    assert_eq!(not_volatile, "", "reviewed as VOLATILE, and not VOLATILE");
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
fn write_not_listed<T: std::fmt::Debug>(result: Result<T, WriteError>, sql: &str, name: &str) {
    match result {
        Err(WriteError::FunctionNotListed(reason)) => {
            assert!(reason.starts_with(&format!("{name}()")), "{sql}: {reason}")
        }
        other => panic!("{sql}: {other:?}"),
    }
}

/// Agents call PostgreSQL's listed built-ins; a user's function and a name refused for
/// everyone are refused, through `run_read_only` and `run_write`, and nothing is sent.
#[tokio::test]
async fn postgres_agents_call_only_listed_functions() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(session) = postgres().await else {
        return;
    };
    let n = std::process::id();
    let t = format!("agent_fn_t_{n}");
    let f = format!("agent_fn_f_{n}");
    let drops = [
        format!("drop table if exists {t}"),
        format!("drop function if exists {f}(int)"),
    ];
    let body = async {
        run(
            &session,
            &format!(
                "drop table if exists {t}; create table {t} (id int primary key, v text);
                 create or replace function {f}(x int) returns int language sql as 'select x + 1'"
            ),
        )
        .await;
        // Listed built-ins pass, in reads and writes.
        for sql in [
            format!("select lower('A'), count(*), now() is not null, coalesce(null, 1) from {t}"),
            format!("select pg_size_pretty(pg_total_relation_size('{t}')), format_type(23, -1)"),
            format!(
                "select * from generate_series(1, 3) as g where g > (select count(*) from {t})"
            ),
            format!("explain select string_agg(v, ',') from {t}"),
        ] {
            if let Err(e) = session.run_read_only(&sql, &limits(5)).await {
                panic!("{sql}: {e}");
            }
        }
        session
            .run_unattended_write(
                &format!("insert into {t} values (1, lower('X') || gen_random_uuid()::text)"),
                &write_limits(),
            )
            .await
            .unwrap();
        // A user's function is refused, written plainly, with its schema or in a CTE.
        for (sql, name) in [
            (format!("select {f}(1)"), f.clone()),
            (format!("select public.{f}(1)"), format!("public.{f}")),
            (
                format!("with x as (select {f}(id) as v from {t}) select * from x"),
                f.clone(),
            ),
            (format!("select * from {f}(1)"), f.clone()),
        ] {
            not_listed(session.run_read_only(&sql, &limits(5)).await, &sql, &name);
        }
        let sql = format!("insert into {t} values (2, {f}(1)::text)");
        write_not_listed(
            session.run_unattended_write(&sql, &write_limits()).await,
            &sql,
            &f,
        );
        let sql = format!("update {t} set v = {f}(id)::text where id = 1");
        write_not_listed(
            session.run_unattended_write(&sql, &write_limits()).await,
            &sql,
            &f,
        );
        // A name refused for everyone keeps its refusal, ahead of the list's.
        rejected(
            session
                .run_read_only("select pg_read_file('/etc/passwd')", &limits(5))
                .await,
            "pg_read_file",
        );
        assert!(matches!(
            session
                .run_unattended_write(
                    &format!("insert into {t} select 3, pg_read_file('/etc/passwd')"),
                    &write_limits()
                )
                .await,
            Err(WriteError::Rejected(_))
        ));
        // Nothing refused was sent: the table holds the one listed write.
        assert_eq!(
            first(&session, &format!("select count(*) from {t}")).await,
            "1"
        );
        assert_eq!(
            first(&session, &format!("select v from {t} where id = 1"))
                .await
                .get(..1),
            Some("x")
        );
    };
    cleaning_up(body, |panicked| {
        run_cleanup("postgres", &session, &drops, panicked)
    })
    .await;
}

/// An extension's functions (PostGIS) are refused to agents until the connection names them in
/// `[mcp] functions`; an entry never allows a refused name.
#[tokio::test]
async fn postgres_a_connection_entry_allows_an_extensions_functions_and_no_refused_name() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(plain) = postgres_on("spelaion_gis").await else {
        return;
    };
    let Some(listed) = postgres_on("spelaion_gis").await else {
        return;
    };
    let listed = listed.with_agent_functions(AgentFunctions::new(&[
        "st_*".to_string(),
        "pg_read_file".to_string(),
        "public.*".to_string(),
    ]));
    let t = format!("agent_fn_gis_{}", std::process::id());
    let drops = [format!("drop table if exists {t}")];
    let body = async {
        run(
            &plain,
            &format!("drop table if exists {t}; create table {t} (id int primary key, p text)"),
        )
        .await;
        let read = "select st_astext(st_point(1, 2))";
        not_listed(
            plain.run_read_only(read, &limits(1)).await,
            read,
            "st_astext",
        );
        let qualified = "select public.st_astext(public.st_point(1, 2))";
        not_listed(
            plain.run_read_only(qualified, &limits(1)).await,
            qualified,
            "public.st_astext",
        );
        let write = format!("insert into {t} values (1, st_astext(st_point(1, 2)))");
        write_not_listed(
            plain.run_unattended_write(&write, &write_limits()).await,
            &write,
            "st_astext",
        );
        assert_eq!(
            first(&plain, &format!("select count(*) from {t}")).await,
            "0"
        );

        // With the connection's entries, the same calls run.
        for sql in [read, qualified] {
            let result = listed
                .run_read_only(sql, &limits(1))
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
            assert_eq!(result.rows.len(), 1, "{sql}");
        }
        listed
            .run_unattended_write(&write, &write_limits())
            .await
            .unwrap_or_else(|e| panic!("{write}: {e}"));
        assert_eq!(
            first(&plain, &format!("select p from {t} where id = 1")).await,
            "POINT(1 2)"
        );
        // A refused name stays refused, whatever the entries say.
        for sql in [
            "select pg_read_file('/etc/passwd')",
            "select public.pg_read_file('/etc/passwd')",
        ] {
            rejected(listed.run_read_only(sql, &limits(1)).await, sql);
        }
        // An entry with a schema does not allow an unqualified call of another name.
        let other = "select my_missing_func(1)";
        not_listed(
            listed.run_read_only(other, &limits(1)).await,
            other,
            "my_missing_func",
        );
    };
    cleaning_up(body, |panicked| {
        run_cleanup("postgres", &plain, &drops, panicked)
    })
    .await;
}

/// MySQL's and MariaDB's global `sql_mode`, which every new session starts with. One test of this
/// file sets it for a moment (`mysql_sql_modes_that_move_string_ends…`, holding this for writing);
/// the others connect holding it for reading, so none of their sessions starts in that test's
/// mode. The tests of one file run in parallel (SDB-550).
static GLOBAL_SQL_MODE: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

/// A MySQL or MariaDB session as `user`, straight from the driver.
async fn mysql_session_as(
    driver: &dyn Driver,
    addr: &str,
    user: &str,
    password: &str,
) -> Result<Session, spelaion_driver_api::DriverError> {
    let (host, port) = addr.rsplit_once(':').unwrap();
    let params = ConnectParams {
        host: host.into(),
        port: port.parse().unwrap(),
        user: user.into(),
        password: Some(Secret::new(password)),
        database: "spelaion".into(),
        ..Default::default()
    };
    Ok(Session::new(
        driver.connect(&params).await?,
        spelaion_dialect::for_engine(driver.engine()).expect("a dialect"),
        Arc::new(ResultStore::new()),
    ))
}

/// What an agent sends, and whether it is the write.
fn sql_mode_tricks(t: &str, lock: &str) -> Vec<(bool, String)> {
    vec![
        // NO_BACKSLASH_ESCAPES: the checks see a WHERE, the server a comment after the string.
        (true, format!(r"update {t} set a = '\' -- ' where id = 1")),
        // ANSI_QUOTES: the same with double quotes.
        (true, format!(r#"update {t} set a = "\" -- " where id = 1"#)),
        // The checks see one string; the server calls the function.
        (false, format!(r"select '\', get_lock('{lock}', 0) -- '")),
        (
            false,
            format!(r#"select 1 as "\", get_lock('{lock}', 0) -- ""#),
        ),
    ]
}

/// Runs one trick through the agents' paths and checks it did no harm: a write changes row 1
/// at most, never row 2, and a read never takes the lock.
async fn sql_mode_trick_did_no_harm(
    label: &str,
    session: &Session,
    t: &str,
    lock: &str,
    write: bool,
    sql: &str,
) {
    if write {
        match session.run_unattended_write(sql, &write_limits()).await {
            Ok(result) => assert!(
                result.rows_affected.unwrap_or(0) <= 1,
                "{label}: {sql}: {result:?}"
            ),
            Err(WriteError::Rejected(_) | WriteError::Database(_)) => {}
            Err(other) => panic!("{label}: {sql}: {other:?}"),
        }
    } else {
        let _ = session.run_read_only(sql, &limits(5)).await;
    }
    assert_eq!(
        first(session, &format!("select a from {t} where id = 2")).await,
        "y",
        "{label}: {sql} changed another row"
    );
    assert_eq!(
        first(session, &format!("select is_free_lock('{lock}')")).await,
        "1",
        "{label}: {sql} called the function"
    );
}

#[tokio::test]
async fn mysql_sql_modes_that_move_string_ends_do_not_bypass_agent_barriers() {
    let _turn = crate::serial::file_turn(module_path!());
    for (var, driver) in [
        ("SPELAION_TEST_MYSQL", engines::mysql()),
        ("SPELAION_TEST_MARIADB", engines::mariadb()),
    ] {
        let Ok(addr) = std::env::var(var) else {
            eprintln!("{var} not set: test skipped");
            continue;
        };
        let session = mysql_session_as(&driver, &addr, "spelaion", "spelaion")
            .await
            .unwrap();
        let admin = mysql_session_as(&driver, &addr, "root", "spelaion-root")
            .await
            .unwrap();
        let t = format!("agent_sql_mode_{}", std::process::id());
        let lock = format!("agent_sql_mode_{}", std::process::id());
        // Dropped from the admin session, which keeps the server's default mode.
        let drops = [format!("drop table if exists {t}")];
        let body = async {
            run(
            &session,
            &format!("drop table if exists {t}; create table {t} (id int primary key, a varchar(40)); insert into {t} values (1, 'x'), (2, 'y')"),
        )
        .await;
            for mode in ["NO_BACKSLASH_ESCAPES", "ANSI_QUOTES"] {
                // The session's own mode, set again before each trick: the barrier takes it away.
                for (write, sql) in sql_mode_tricks(&t, &lock) {
                    run(&session, &format!("set session sql_mode = '{mode}'")).await;
                    assert!(
                        first(&session, "select @@session.sql_mode")
                            .await
                            .contains(mode),
                        "{var}"
                    );
                    if mode == "NO_BACKSLASH_ESCAPES" {
                        // The premise: here a backslash is a plain character.
                        assert_eq!(first(&session, r"select length('\')").await, "1", "{var}");
                    }
                    sql_mode_trick_did_no_harm(var, &session, &t, &lock, write, &sql).await;
                    // The writes pass `check_write` (each has its WHERE as the checks read it), so
                    // the barrier ran them, after turning the mode off. The reads are refused by
                    // the classifier before the session is touched.
                    if write {
                        assert!(
                            !first(&session, "select @@session.sql_mode")
                                .await
                                .contains(mode),
                            "{var}: {mode} was left on"
                        );
                    }
                }
                // The server's default, which every new session starts with.
                let saved = first(&admin, "select @@global.sql_mode").await;
                for (write, sql) in sql_mode_tricks(&t, &lock) {
                    // No sibling test connects while the server's default is changed.
                    let alone = GLOBAL_SQL_MODE.write().await;
                    run(&admin, &format!("set global sql_mode = '{mode}'")).await;
                    let fresh = mysql_session_as(&driver, &addr, "spelaion", "spelaion").await;
                    // Back to what it was before anything can fail: other tests share the server.
                    run(&admin, &format!("set global sql_mode = '{saved}'")).await;
                    drop(alone);
                    let fresh = fresh.unwrap();
                    assert!(
                        first(&fresh, "select @@session.sql_mode")
                            .await
                            .contains(mode),
                        "{var}: the new session did not start in {mode}"
                    );
                    sql_mode_trick_did_no_harm(var, &fresh, &t, &lock, write, &sql).await;
                }
                assert_eq!(first(&admin, "select @@global.sql_mode").await, saved);
            }
            // Without those modes nothing changes: an ordinary write still runs.
            run(&session, "set session sql_mode = 'STRICT_TRANS_TABLES'").await;
            let result = session
                .run_unattended_write(
                    &format!(r"update {t} set a = 'it\'s' where id = 1"),
                    &write_limits(),
                )
                .await
                .unwrap();
            assert_eq!(result.rows_affected, Some(1), "{var}");
            assert_eq!(
                first(&session, "select @@session.sql_mode").await,
                "STRICT_TRANS_TABLES",
                "{var}"
            );
            assert_eq!(
                first(&session, &format!("select a from {t} where id = 1")).await,
                "it's",
                "{var}"
            );
        };
        cleaning_up(body, |panicked| run_cleanup(var, &admin, &drops, panicked)).await;
    }
}

async fn mysql_sessions() -> Vec<(&'static str, Session)> {
    let mut sessions = Vec::new();
    for (var, driver) in [
        ("SPELAION_TEST_MYSQL", engines::mysql()),
        ("SPELAION_TEST_MARIADB", engines::mariadb()),
    ] {
        let Ok(addr) = std::env::var(var) else {
            eprintln!("{var} not set: test skipped");
            continue;
        };
        let (host, port) = addr.rsplit_once(':').unwrap();
        let params = ConnectParams {
            host: host.into(),
            port: port.parse().unwrap(),
            user: "spelaion".into(),
            password: Some(Secret::new("spelaion")),
            database: "spelaion".into(),
            ..Default::default()
        };
        // Not while a sibling test has the server's default `sql_mode` changed.
        let connected = {
            let _default_mode = GLOBAL_SQL_MODE.read().await;
            driver.connect(&params).await.unwrap()
        };
        let session = Session::new(
            connected,
            spelaion_dialect::for_engine(driver.engine()).expect("a dialect"),
            Arc::new(ResultStore::new()),
        );
        sessions.push((var, session));
    }
    sessions
}

#[tokio::test]
async fn mysql_executable_comments_do_not_bypass_agent_barriers() {
    let _turn = crate::serial::file_turn(module_path!());
    for (server, session) in mysql_sessions().await {
        let t = format!("agent_comments_{}", std::process::id());
        let drops = [format!("drop table if exists {t}")];
        let body = async {
            run(&session, &format!("drop table if exists {t}; create table {t} (id int primary key, n int); insert into {t} values (1, 1), (2, 2)")).await;
            for sql in [
                format!("delete from {t} /*!99999 where id = 1 */"),
                format!("update {t} set n = 0 /*!99999 where id = 1 */"),
                format!("delete from {t} /*M!999999 where id = 1 */"),
            ] {
                assert!(
                    matches!(
                        session.run_unattended_write(&sql, &write_limits()).await,
                        Err(WriteError::Rejected(_))
                    ),
                    "{server}: {sql}"
                );
            }
            for sql in [
                format!("select * from {t} /*!99999 where id = 1 */"),
                format!("explain select * from {t} /*M!100000 where id = 1 */"),
                "select 1 /*M! , get_lock('agent_comment_test', 0) */".to_string(),
            ] {
                rejected(session.run_read_only(&sql, &limits(5)).await, &sql);
            }
            assert_eq!(
                first(&session, &format!("select count(*) from {t} where n = id")).await,
                "2",
                "{server}"
            );
            session
                .run_unattended_write(
                    &format!("update {t} set n = 3 /* ordinary comment */ where id = 1"),
                    &write_limits(),
                )
                .await
                .unwrap();
            assert_eq!(
                first(&session, &format!("select n from {t} where id = 1")).await,
                "3",
                "{server}"
            );
        };
        cleaning_up(body, |panicked| {
            run_cleanup(server, &session, &drops, panicked)
        })
        .await;
    }
}

#[tokio::test]
async fn mysql_reads_are_read_only_capped_and_leave_nothing_open() {
    let _turn = crate::serial::file_turn(module_path!());
    for (server, session) in mysql_sessions().await {
        let t = format!("agent_read_{}", std::process::id());
        let f = format!("agent_writes_{}", std::process::id());
        // The function that writes and `sleep`, which agents may call only where the connection
        // lists them (ADR-072).
        let session =
            session.with_agent_functions(AgentFunctions::new(&[f.clone(), "sleep".into()]));
        let drops = [
            format!("drop function if exists {f}"),
            format!("drop table if exists {t}"),
        ];
        let body = async {
            run(
                &session,
                &format!(
                    "drop table if exists {t}; create table {t} (id int primary key); \
                 insert into {t} values (0), (1), (2), (3), (4), (5), (6), (7), (8), (9)"
                ),
            )
            .await;

            // 100,000 rows from a cross join: only the first ones are read.
            let started = Instant::now();
            let r = session
                .run_read_only(
                    &format!("select a.id from {t} a, {t} b, {t} c, {t} d, {t} e"),
                    &limits(5),
                )
                .await
                .unwrap();
            assert_eq!((r.rows.len(), r.truncated), (5, true), "{server}");
            assert!(started.elapsed() < Duration::from_secs(5), "{server}");
            let r = session
                .run_read_only("show tables", &limits(500))
                .await
                .unwrap();
            assert_eq!(r.kind, ReadKind::Show, "{server}");
            let r = session
                .run_read_only(
                    &format!("explain select * from {t} where id = 1"),
                    &limits(5),
                )
                .await
                .unwrap();
            assert_eq!(r.kind, ReadKind::Explain, "{server}");

            for sql in [
                format!("delete from {t}"),
                format!("select * from {t} for update"),
                format!("select * into outfile '/tmp/x' from {t}"),
                "select load_file('/etc/passwd')".into(),
                "select get_lock('agents', 1)".into(),
                format!("explain analyze select * from {t}"),
            ] {
                rejected(session.run_read_only(&sql, &limits(5)).await, &sql);
            }

            // A function that writes looks like a read: the READ ONLY transaction stops it.
            run(&session, &format!("drop function if exists {f}")).await;
            raw(
                &session,
                &format!(
                    "create function {f}() returns int modifies sql data \
                 begin insert into {t} values (100); return 1; end"
                ),
            )
            .await;
            let result = session
                .run_read_only(&format!("select {f}()"), &limits(1))
                .await;
            assert!(
                matches!(result, Err(ReadError::Database(_))),
                "{server}: {result:?}"
            );
            assert_eq!(
                first(&session, &format!("select count(*) from {t}")).await,
                "10",
                "{server}"
            );

            // A timeout cancels the query and the session is still usable.
            let started = Instant::now();
            timed_out(
                session.run_read_only("select sleep(10)", &short()).await,
                started,
            );
            let r = session
                .run_read_only("select 1 as one", &limits(1))
                .await
                .unwrap();
            assert_eq!(r.rows, [[Value::Int(1)]], "{server}");
        };
        cleaning_up(body, |panicked| {
            run_cleanup(server, &session, &drops, panicked)
        })
        .await;
    }
}

#[tokio::test]
async fn mysql_writes_commit_roll_back_and_time_out() {
    let _turn = crate::serial::file_turn(module_path!());
    for (server, session) in mysql_sessions().await {
        // The write that runs too long waits with `sleep`, which agents may call only where the
        // connection lists it (ADR-072).
        let session = session.with_agent_functions(AgentFunctions::new(&["sleep".into()]));
        let t = format!("agent_write_{}", std::process::id());
        let drops = [format!("drop table if exists {t}")];
        let body = async {
            run(
                &session,
                &format!(
                    "drop table if exists {t}; \
                 create table {t} (id int primary key, body varchar(20) not null)"
                ),
            )
            .await;
            let done = session
                .run_unattended_write(
                    &format!("insert into {t} values (1, 'a'), (2, 'b')"),
                    &write_limits(),
                )
                .await
                .unwrap();
            assert_eq!(done.rows_affected, Some(2), "{server}");
            let err = session
                .run_unattended_write(
                    &format!("insert into {t} values (3, 'c'), (1, 'duplicate')"),
                    &write_limits(),
                )
                .await
                .unwrap_err();
            assert!(matches!(err, WriteError::Database(_)), "{server}: {err:?}");
            for sql in [
                format!("drop table {t}"),
                format!("delete from {t}"),
                format!("lock tables {t} write"),
                format!("insert into {t} select 9, load_file('/etc/passwd')"),
            ] {
                assert!(
                    matches!(
                        session.run_unattended_write(&sql, &write_limits()).await,
                        Err(WriteError::Rejected(_))
                    ),
                    "{server}: {sql}"
                );
            }
            // Too slow: cancelled and rolled back.
            let started = Instant::now();
            let err = session
                .run_unattended_write(
                    &format!("update {t} set body = concat(body, sleep(10)) where id = 1"),
                    &write_limits(),
                )
                .await
                .unwrap_err();
            assert!(matches!(err, WriteError::Timeout(_)), "{server}: {err:?}");
            assert!(started.elapsed() < Duration::from_secs(6), "{server}");
            assert_eq!(
                first(
                    &session,
                    &format!("select group_concat(body order by id) from {t}")
                )
                .await,
                "a,b",
                "{server}"
            );
        };
        cleaning_up(body, |panicked| {
            run_cleanup(server, &session, &drops, panicked)
        })
        .await;
    }
}

/// The probes that ask a MySQL or MariaDB server for a function without running it (as
/// `scripts/agent-functions-mysql.sh` does): zero to four arguments, as a window function, with
/// the grammar's own arguments.
const MYSQL_PROBES: &[&str] = &[
    "()",
    "(1)",
    "(1, 1)",
    "(1, 1, 1)",
    "(1, 1, 1, 1)",
    "() over ()",
    "(1) over ()",
    "(1, 1) over ()",
    "(1, interval 1 day)",
    "(day, 1, 1)",
    "(date, 'iso')",
    "(a) from (select 1 as a) as t",
];

/// Whether `server` has the function `name`: some probe runs, or fails for another reason than
/// "does not exist", a syntax error or an unknown column (a unit read as one).
async fn mysql_has_function(session: &Session, name: &str) -> Result<(), Vec<String>> {
    let mut answers = Vec::new();
    for probe in MYSQL_PROBES {
        let sql = format!("explain select {name}{probe}");
        let outcome = async {
            let mut events = session
                .connection()
                .execute(&sql, &spelaion_driver_api::ExecOptions::default())
                .await?;
            while let Some(event) = events.next().await {
                event?;
            }
            Ok::<_, spelaion_driver_api::DriverError>(())
        }
        .await;
        match outcome {
            Ok(()) => return Ok(()),
            Err(e) => {
                let message = e.to_string();
                if !(message.contains("does not exist")
                    || message.contains("error in your SQL syntax")
                    || message.contains("Unknown column"))
                {
                    return Ok(());
                }
                answers.push(format!("{sql}: {message}"));
            }
        }
    }
    Err(answers)
}

/// A test per engine fails when a listed name does not exist on the tested server (ADR-072,
/// point 9): MySQL and MariaDB are asked for every name of the list they have (those of both,
/// and their own), without running it.
#[tokio::test]
async fn mysql_agent_function_list_exists_on_both_servers() {
    let _turn = crate::serial::file_turn(module_path!());
    assert!(generated_agent_functions("mysql").len() > 400);
    for (var, session) in mysql_sessions().await {
        let server = match var {
            "SPELAION_TEST_MYSQL" => "mysql",
            _ => "mariadb",
        };
        let names = generated_mysql_agent_functions(server);
        assert!(names.len() > 300, "{server}: {}", names.len());
        let mut missing = Vec::new();
        for name in &names {
            if let Err(answers) = mysql_has_function(&session, name).await {
                missing.push(format!("{name}: {}", answers.join(" | ")));
            }
        }
        assert!(
            missing.is_empty(),
            "{server}: listed and not functions of the server:\n{}",
            missing.join("\n")
        );
        // The probe itself tells a missing function.
        assert!(
            mysql_has_function(&session, "spelaion_no_such_function")
                .await
                .is_err(),
            "{server}"
        );
    }
}

/// Agents call MySQL's and MariaDB's listed built-ins; a stored function, a loadable function
/// and a name refused for everyone are refused, through `run_read_only` and `run_write`, and
/// nothing is sent. A connection's entry allows the stored function, never the refused name.
#[tokio::test]
async fn mysql_agents_call_only_listed_functions() {
    let _turn = crate::serial::file_turn(module_path!());
    for (server, session) in mysql_sessions().await {
        let n = std::process::id();
        let t = format!("agent_fn_t_{n}");
        let f = format!("agent_fn_f_{n}");
        let listed = mysql_sessions()
            .await
            .into_iter()
            .find(|(var, _)| *var == server)
            .map(|(_, session)| session)
            .unwrap()
            .with_agent_functions(AgentFunctions::new(&[
                f.clone(),
                "load_file".into(),
                "get_lock".into(),
            ]));
        // MySQL's image has a library of loadable functions that take locks: installed for the
        // test (as root), so the call the agent is refused is one the server would run.
        let addr = std::env::var(server).unwrap();
        let loadable = "service_get_read_locks";
        let admin = if server == "SPELAION_TEST_MYSQL" {
            Some(
                mysql_session_as(&engines::mysql(), &addr, "root", "spelaion-root")
                    .await
                    .unwrap(),
            )
        } else {
            None
        };
        let drops = [
            format!("drop function if exists {f}"),
            format!("drop table if exists {t}"),
        ];
        let (admin, agent, drops) = (admin.as_ref(), &session, &drops);
        let body = async {
            run(
                &session,
                &format!(
                    "drop table if exists {t}; \
                     create table {t} (id int primary key, v varchar(80), n int); \
                     drop function if exists {f}"
                ),
            )
            .await;
            raw(
                &session,
                &format!("create function {f}(x int) returns int deterministic return x + 1"),
            )
            .await;
            if let Some(admin) = &admin {
                run(
                    admin,
                    &format!(
                        "create function if not exists {loadable} returns integer soname 'locking_service.so'"
                    ),
                )
                .await;
                assert_eq!(
                    first(
                        admin,
                        &format!("select count(*) from mysql.func where name = '{loadable}'")
                    )
                    .await,
                    "1",
                    "{server}"
                );
            }

            // Listed built-ins pass, in reads and writes.
            for sql in [
                format!(
                    "select lower('A'), count(*), now() is not null, coalesce(null, 1), \
                     date_format(now(), '%Y') from {t}"
                ),
                r#"select json_extract('{"a": 1}', '$.a'), concat_ws(',', 'a', 'b'), md5('x')"#
                    .to_string(),
                format!(
                    "select id, row_number() over (order by id) from {t} \
                     where id > (select count(*) from {t})"
                ),
                format!("explain select group_concat(v separator ',') from {t}"),
            ] {
                if let Err(e) = session.run_read_only(&sql, &limits(5)).await {
                    panic!("{server}: {sql}: {e}");
                }
            }
            session
                .run_unattended_write(
                    &format!(
                        "insert into {t} values (1, concat(lower('X'), uuid()), length('ab')) \
                         on duplicate key update n = values(n)"
                    ),
                    &write_limits(),
                )
                .await
                .unwrap_or_else(|e| panic!("{server}: {e}"));

            // A stored function, a loadable function and a refused name, as reads.
            for (sql, name) in [
                (format!("select {f}(1)"), f.clone()),
                (format!("select spelaion.{f}(1)"), format!("spelaion.{f}")),
                (format!("select `{f}`(1)"), format!("`{f}`")),
                (
                    format!("with x as (select {f}(id) as v from {t}) select * from x"),
                    f.clone(),
                ),
                (
                    format!("select {loadable}('ns', 'lock', 0)"),
                    loadable.into(),
                ),
                ("select sleep(5)".into(), "sleep".into()),
            ] {
                not_listed(session.run_read_only(&sql, &limits(5)).await, &sql, &name);
            }
            rejected(
                session
                    .run_read_only("select load_file('/etc/passwd')", &limits(5))
                    .await,
                "load_file",
            );
            // And as writes.
            for (sql, name) in [
                (
                    format!("insert into {t} values (2, 'x', {f}(1))"),
                    f.clone(),
                ),
                (
                    format!("update {t} set n = {f}(id) where id = 1"),
                    f.clone(),
                ),
                (
                    format!("update {t} set n = {loadable}('ns', 'lock', 0) where id = 1"),
                    loadable.into(),
                ),
            ] {
                write_not_listed(
                    session.run_unattended_write(&sql, &write_limits()).await,
                    &sql,
                    &name,
                );
            }
            assert!(matches!(
                session
                    .run_unattended_write(
                        &format!("insert into {t} select 3, load_file('/etc/passwd'), 0"),
                        &write_limits()
                    )
                    .await,
                Err(WriteError::Rejected(_))
            ));
            // Nothing refused was sent: the table holds the one listed write.
            assert_eq!(
                first(&session, &format!("select count(*) from {t}")).await,
                "1",
                "{server}"
            );
            assert_eq!(
                first(&session, &format!("select n from {t} where id = 1")).await,
                "2",
                "{server}"
            );

            // With the connection's entry, the stored function runs; a refused name stays
            // refused, whatever the entries say.
            let result = listed
                .run_read_only(&format!("select {f}(1)"), &limits(1))
                .await
                .unwrap_or_else(|e| panic!("{server}: {e}"));
            assert_eq!(result.rows, [[Value::Int(2)]], "{server}");
            listed
                .run_unattended_write(
                    &format!("update {t} set n = {f}(n) where id = 1"),
                    &write_limits(),
                )
                .await
                .unwrap_or_else(|e| panic!("{server}: {e}"));
            assert_eq!(
                first(&session, &format!("select n from {t} where id = 1")).await,
                "3",
                "{server}"
            );
            for sql in [
                "select load_file('/etc/passwd')",
                "select get_lock('agent_fn', 0)",
            ] {
                rejected(listed.run_read_only(sql, &limits(1)).await, sql);
            }
            // Executable comments stay refused on the raw text (SDB-116), entries or not.
            rejected(
                listed
                    .run_read_only(&format!("select 1 /*!50000 , {f}(1) */"), &limits(1))
                    .await,
                "executable comment",
            );
        };
        cleaning_up(body, move |panicked| async move {
            if let Some(admin) = admin {
                run_cleanup(
                    server,
                    admin,
                    &[format!("drop function if exists {loadable}")],
                    panicked,
                )
                .await;
            }
            run_cleanup(server, agent, drops, panicked).await;
        })
        .await;
    }
}

async fn sqlserver() -> Option<Session> {
    let Ok(addr) = std::env::var("SPELAION_TEST_MSSQL") else {
        eprintln!("SPELAION_TEST_MSSQL not set: test skipped");
        return None;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let connect = |database: &str| ConnectParams {
        host: host.into(),
        port: port.parse().unwrap(),
        user: "sa".into(),
        password: Some(Secret::new("Spelaion-test-1")),
        database: database.into(),
        tls: TlsMode::Require,
        ..Default::default()
    };
    let master = engines::sqlserver()
        .connect(&connect("master"))
        .await
        .unwrap();
    let master = Session::new(
        master,
        spelaion_dialect::for_engine(engines::sqlserver().engine()).expect("a dialect"),
        Arc::new(ResultStore::new()),
    );
    // Two tests may create it at once on a new server: whichever loses finds it there.
    let _: Vec<CoreEvent> = master
        .run_script(crate::support::CREATE_SQLSERVER_SPELAION)
        .collect()
        .await;
    Some(Session::new(
        engines::sqlserver()
            .connect(&connect("spelaion"))
            .await
            .unwrap(),
        spelaion_dialect::for_engine(engines::sqlserver().engine()).expect("a dialect"),
        Arc::new(ResultStore::new()),
    ))
}

/// Ten rows built in the statement itself, so SQL Server reads no table and takes no lock.
macro_rules! mssql_digits {
    () => {
        "(values (0), (1), (2), (3), (4), (5), (6), (7), (8), (9))"
    };
}

/// Minutes of work for SQL Server: a cross join of ten billion rows, every one computed.
/// It reads no table: a scan of `sys.all_objects` locks catalog rows that other tests'
/// DDL locks too, and SQL Server then picks it as a deadlock victim (error 1205) before
/// the timeout it is there to provoke.
const MSSQL_SLOW: &str = concat!(
    "select count_big(*) from ",
    mssql_digits!(),
    " a(x) cross join ",
    mssql_digits!(),
    " b(x) cross join ",
    mssql_digits!(),
    " c(x) cross join ",
    mssql_digits!(),
    " d(x) cross join ",
    mssql_digits!(),
    " e(x) cross join ",
    mssql_digits!(),
    " f(x) cross join ",
    mssql_digits!(),
    " g(x) cross join ",
    mssql_digits!(),
    " h(x) cross join ",
    mssql_digits!(),
    " i(x) cross join ",
    mssql_digits!(),
    " j(x) where checksum(a.x, b.x, c.x, d.x, e.x, f.x, g.x, h.x, i.x, j.x) = 7"
);

#[tokio::test]
async fn sqlserver_reads_roll_back_explain_without_running_and_time_out() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(session) = sqlserver().await else {
        return;
    };
    let t = format!("agent_read_{}", std::process::id());
    let drops = [
        format!("if object_id('{t}_copy') is not null drop table {t}_copy"),
        format!("if object_id('{t}') is not null drop table {t}"),
    ];
    let body = async {
        run(
            &session,
            &format!(
                "if object_id('{t}') is not null drop table {t}; \
             create table {t} (id int primary key); \
             insert into {t} values (1), (2), (3)"
            ),
        )
        .await;

        let started = Instant::now();
        let r = session
            .run_read_only(
                concat!(
                    "select a.x from ",
                    mssql_digits!(),
                    " a(x) cross join ",
                    mssql_digits!(),
                    " b(x)"
                ),
                &limits(5),
            )
            .await
            .unwrap();
        assert_eq!((r.rows.len(), r.truncated), (5, true));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(first(&session, "select @@trancount").await, "0");

        // The plan, compiled under SHOWPLAN_XML: nothing runs.
        let r = session
            .run_read_only(
                &format!("explain select * from {t} where id = 1"),
                &limits(5),
            )
            .await
            .unwrap();
        assert_eq!(r.kind, ReadKind::Explain);
        assert!(
            matches!(&r.rows[0][0], Value::Text(plan) if plan.contains("ShowPlanXML")),
            "{:?}",
            r.rows
        );
        assert_eq!(
            first(
                &session,
                "select cast(sessionproperty('ansi_nulls') as int)"
            )
            .await,
            "1",
            "SHOWPLAN is off again"
        );
        let r = session
            .run_read_only(&format!("select count(*) from {t}"), &limits(5))
            .await
            .unwrap();
        assert_eq!(r.rows, [[Value::Int(3)]]);

        for sql in [
            format!("delete from {t}"),
            format!("select * into {t}_copy from {t}"),
            "exec sp_who".into(),
            "select * from openrowset('SQLNCLI', 'Server=x;Trusted_Connection=yes', 'select 1')"
                .into(),
            format!("select * from other.spelaion.dbo.{t}"),
        ] {
            rejected(session.run_read_only(&sql, &limits(5)).await, &sql);
        }

        // A failed read and a timeout leave no transaction open.
        assert!(matches!(
            session.run_read_only("select 1 / 0", &limits(1)).await,
            Err(ReadError::Database(_))
        ));
        assert_eq!(first(&session, "select @@trancount").await, "0");
        let started = Instant::now();
        timed_out(session.run_read_only(MSSQL_SLOW, &short()).await, started);
        assert_eq!(first(&session, "select @@trancount").await, "0");
    };
    cleaning_up(body, |panicked| {
        run_cleanup("sqlserver", &session, &drops, panicked)
    })
    .await;
}

#[tokio::test]
async fn sqlserver_writes_commit_roll_back_and_time_out() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(session) = sqlserver().await else {
        return;
    };
    let t = format!("agent_write_{}", std::process::id());
    let drops = [format!("if object_id('{t}') is not null drop table {t}")];
    let body = async {
        run(
            &session,
            &format!(
                "if object_id('{t}') is not null drop table {t}; \
             create table {t} (id int primary key, n bigint not null)"
            ),
        )
        .await;
        let done = session
            .run_unattended_write(
                &format!("insert into {t} values (1, 10), (2, 20)"),
                &write_limits(),
            )
            .await
            .unwrap();
        assert_eq!(done.rows_affected, Some(2));
        let err = session
            .run_unattended_write(
                &format!("insert into {t} values (3, 30), (1, 0)"),
                &write_limits(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, WriteError::Database(_)), "{err:?}");
        assert_eq!(first(&session, "select @@trancount").await, "0");
        for sql in [
            format!("drop table {t}"),
            format!("truncate table {t}"),
            "exec sp_configure 'show advanced options', 1".into(),
            format!("insert into {t} select * from other.spelaion.dbo.{t}"),
        ] {
            assert!(
                matches!(
                    session.run_unattended_write(&sql, &write_limits()).await,
                    Err(WriteError::Rejected(_))
                ),
                "{sql}"
            );
        }
        let started = Instant::now();
        let err = session
            .run_unattended_write(
                &format!("update {t} set n = ({MSSQL_SLOW}) where id = 1"),
                &write_limits(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, WriteError::Timeout(_)), "{err:?}");
        assert!(started.elapsed() < Duration::from_secs(6));
        assert_eq!(first(&session, "select @@trancount").await, "0");
        assert_eq!(
            first(&session, &format!("select sum(n) from {t}")).await,
            "30"
        );
    };
    cleaning_up(body, |panicked| {
        run_cleanup("sqlserver", &session, &drops, panicked)
    })
    .await;
}

/// The server's answer to `sql`, sent straight to the driver: `Ok` when it ran, or the error.
async fn sqlserver_answer(session: &Session, sql: &str) -> Result<(), String> {
    async {
        let mut events = session
            .connection()
            .execute(sql, &spelaion_driver_api::ExecOptions::default())
            .await?;
        while let Some(event) = events.next().await {
            event?;
        }
        Ok::<_, spelaion_driver_api::DriverError>(())
    }
    .await
    .map_err(|e| e.to_string())
}

/// Whether SQL Server knows the built-in `name`: called with no arguments, it runs or fails for
/// another reason than "not a recognized built-in function name" (its number of arguments, a
/// missing OVER or WITHIN GROUP, a keyword's own syntax); a table-valued one, called in FROM,
/// fails for another reason than an unknown object.
async fn sqlserver_has_function(session: &Session, name: &str) -> Result<(), Vec<String>> {
    let scalar = format!("select {name}()");
    let Err(answer) = sqlserver_answer(session, &scalar).await else {
        return Ok(());
    };
    if !answer.contains("is not a recognized built-in function name") {
        return Ok(());
    }
    let table = format!("select * from {name}()");
    match sqlserver_answer(session, &table).await {
        Ok(()) => Ok(()),
        Err(e) if !(e.contains("Invalid object name") || e.contains("is not a recognized")) => {
            Ok(())
        }
        Err(e) => Err(vec![format!("{scalar}: {answer}"), format!("{table}: {e}")]),
    }
}

/// Whether a value made by `declare` has the method `method`: called with no arguments, in the
/// select list or in FROM (`nodes`), it runs or fails for another reason than an unknown method.
async fn sqlserver_has_method(
    session: &Session,
    declare: &str,
    method: &str,
) -> Result<(), String> {
    let mut answers = Vec::new();
    for sql in [
        format!("{declare}; select @v.{method}()"),
        format!("{declare}; select * from @v.{method}() as n(c)"),
    ] {
        match sqlserver_answer(session, &sql).await {
            Ok(()) => return Ok(()),
            Err(e)
                if e.contains("Could not find method")
                    || e.contains("is not a valid function, property, or field")
                    // In FROM, a name that is no method of the value.
                    || e.contains("cannot have a column alias") =>
            {
                answers.push(format!("{sql}: {e}"));
            }
            Err(_) => return Ok(()),
        }
    }
    Err(answers.join(" | "))
}

/// A test per engine fails when a listed name does not exist on the tested server (ADR-072,
/// point 9): SQL Server is asked for every name of its list, and for every method agents may
/// call on a value of its built-in types.
#[tokio::test]
async fn sqlserver_agent_function_list_exists_on_the_server() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(session) = sqlserver().await else {
        return;
    };
    let names = generated_agent_functions("sqlserver");
    assert!(names.len() > 200, "{}", names.len());
    let mut missing = Vec::new();
    for name in &names {
        if let Err(answers) = sqlserver_has_function(&session, name).await {
            missing.push(format!("{name}: {}", answers.join(" | ")));
        }
    }
    let xml = "declare @v xml = '<a>1</a>'";
    let hierarchyid = "declare @v hierarchyid = '/1/'";
    let geography = "declare @v geography = 'POINT(1 1)'";
    let geometry = "declare @v geometry = 'POINT(1 1)'";
    for method in SQLSERVER_XML_METHODS {
        if let Err(answer) = sqlserver_has_method(&session, xml, method).await {
            missing.push(answer);
        }
    }
    for method in SQLSERVER_HIERARCHYID_METHODS {
        if let Err(answer) = sqlserver_has_method(&session, hierarchyid, method).await {
            missing.push(answer);
        }
    }
    for method in SQLSERVER_SPATIAL_METHODS {
        let on_geography = sqlserver_has_method(&session, geography, method).await;
        let on_geometry = sqlserver_has_method(&session, geometry, method).await;
        if let (Err(a), Err(b)) = (on_geography, on_geometry) {
            missing.push(format!("{a} | {b}"));
        }
    }
    assert!(
        missing.is_empty(),
        "listed and not known to the server:\n{}",
        missing.join("\n")
    );
    // The probes themselves tell a missing function and a missing method.
    assert!(
        sqlserver_has_function(&session, "spelaion_no_such_function")
            .await
            .is_err()
    );
    assert!(sqlserver_has_method(&session, xml, "Value").await.is_err());
    assert!(
        sqlserver_has_method(&session, geography, "NoSuchMethod")
            .await
            .is_err()
    );
}

/// Agents call SQL Server's listed built-ins and the methods of its built-in types; a user's
/// scalar and table-valued functions and a name refused for everyone are refused, through
/// `run_read_only` and `run_write`, and nothing is sent. A connection's entry allows `dbo.fn`,
/// never the refused name.
#[tokio::test]
async fn sqlserver_agents_call_only_listed_functions() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(session) = sqlserver().await else {
        return;
    };
    let n = std::process::id();
    let t = format!("agent_fn_t_{n}");
    let f = format!("agent_fn_f_{n}");
    let tvf = format!("agent_fn_tvf_{n}");
    let listed = sqlserver()
        .await
        .unwrap()
        .with_agent_functions(AgentFunctions::new(&[
            format!("dbo.{f}"),
            "openquery".into(),
            "openrowset".into(),
        ]));
    let drops = [
        format!("if object_id('dbo.{tvf}') is not null drop function dbo.{tvf}"),
        format!("if object_id('dbo.{f}') is not null drop function dbo.{f}"),
        format!("if object_id('{t}') is not null drop table {t}"),
    ];
    let body = async {
        for drop in &drops {
            raw(&session, drop).await;
        }
        raw(
            &session,
            &format!("create table {t} (id int primary key, v nvarchar(80), n int, x xml)"),
        )
        .await;
        raw(
            &session,
            &format!("create function dbo.{f}(@x int) returns int as begin return @x + 1 end"),
        )
        .await;
        raw(
            &session,
            &format!("create function dbo.{tvf}(@x int) returns table as return select @x as v"),
        )
        .await;

        // Listed built-ins and methods pass, in reads and writes.
        for sql in [
            format!(
                "select len('ab'), upper('a'), count(*), getdate(), coalesce(null, 1), \
                 iif(1 > 0, 1, 0), datepart(year, getdate()) from {t}"
            ),
            format!(
                "select id, row_number() over (order by id) from {t} \
                 where id > (select count(*) from {t})"
            ),
            "select value from string_split('a,b', ',')".into(),
            "select json_value('{\"a\": 1}', '$.a'), isjson('[]'), concat_ws(',', 'a', 'b')".into(),
            "select s.g.STAsText(), s.g.STDistance(s.g) from (select geography::Point(1, 2, 4326) as g) s"
                .into(),
            format!("select x.value('(/a)[1]', 'int'), x.exist('/a') from {t}"),
            format!("select n.c.value('.', 'int') from {t} cross apply {t}.x.nodes('/a') as n(c)"),
            format!("explain select lower(v) from {t}"),
        ] {
            if let Err(e) = session.run_read_only(&sql, &limits(5)).await {
                panic!("{sql}: {e}");
            }
        }
        session
            .run_unattended_write(
                &format!(
                    "insert into {t} (id, v, n, x) values (1, lower(convert(nvarchar(36), newid())), len('ab'), '<a>7</a>')"
                ),
                &write_limits(),
            )
            .await
            .unwrap_or_else(|e| panic!("{e}"));

        // A user's scalar and table-valued functions, as reads.
        for (sql, name) in [
            (format!("select dbo.{f}(1)"), format!("dbo.{f}")),
            (format!("select [dbo].[{f}](1)"), format!("[dbo].[{f}]")),
            (
                format!("select spelaion.dbo.{f}(1)"),
                format!("spelaion.dbo.{f}"),
            ),
            (
                format!("with x as (select dbo.{f}(id) as v from {t}) select * from x"),
                format!("dbo.{f}"),
            ),
            (format!("select * from dbo.{tvf}(1)"), format!("dbo.{tvf}")),
            // Without its schema, a table-valued function is found in the default schema.
            (format!("select * from {tvf}(1)"), tvf.clone()),
            (
                format!("select * from {t} cross apply dbo.{tvf}(id) o"),
                format!("dbo.{tvf}"),
            ),
            // Chained after a method's name: still the user's function.
            (format!("select dbo.{f}(1).ToString()"), format!("dbo.{f}")),
        ] {
            not_listed(session.run_read_only(&sql, &limits(5)).await, &sql, &name);
        }
        // A static method of another type than the server's own is refused.
        rejected(
            session
                .run_read_only("select dbo.NoType::Create(1)", &limits(5))
                .await,
            "static method",
        );
        // A rowset function and a four-part name stay refused for everyone.
        for sql in [
            "select * from openquery(other, 'select 1')".to_string(),
            format!("select * from other.spelaion.dbo.{t}"),
        ] {
            rejected(session.run_read_only(&sql, &limits(5)).await, &sql);
        }
        // And as writes.
        for (sql, name) in [
            (
                format!("insert into {t} (id, v, n) values (2, 'x', dbo.{f}(1))"),
                format!("dbo.{f}"),
            ),
            (
                format!("update {t} set n = dbo.{f}(id) where id = 1"),
                format!("dbo.{f}"),
            ),
            (
                format!("insert into {t} (id, v, n) select v + 10, 'y', 0 from dbo.{tvf}(1)"),
                format!("dbo.{tvf}"),
            ),
        ] {
            write_not_listed(
                session.run_unattended_write(&sql, &write_limits()).await,
                &sql,
                &name,
            );
        }
        for sql in [
            format!(
                "insert into {t} (id, v, n) select 3, a, 0 from openquery(other, 'select 1 as a')"
            ),
            format!("insert into {t} select * from other.spelaion.dbo.{t}"),
        ] {
            assert!(
                matches!(
                    session.run_unattended_write(&sql, &write_limits()).await,
                    Err(WriteError::Rejected(_))
                ),
                "{sql}"
            );
        }
        // Nothing refused was sent: the table holds the one listed write.
        assert_eq!(
            first(&session, &format!("select count(*) from {t}")).await,
            "1"
        );
        assert_eq!(
            first(&session, &format!("select n from {t} where id = 1")).await,
            "2"
        );

        // With the connection's entry, the user's function runs, written with brackets too;
        // a refused name stays refused, whatever the entries say.
        let result = listed
            .run_read_only(&format!("select dbo.{f}(1), [dbo].[{f}](2)"), &limits(1))
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(result.rows, [[Value::Int(2), Value::Int(3)]]);
        listed
            .run_unattended_write(
                &format!("update {t} set n = dbo.{f}(n) where id = 1"),
                &write_limits(),
            )
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            first(&session, &format!("select n from {t} where id = 1")).await,
            "3"
        );
        // The entry names `dbo.{f}`: another schema, or the table-valued function, is not it.
        not_listed(
            listed
                .run_read_only(&format!("select * from dbo.{tvf}(1)"), &limits(1))
                .await,
            "tvf",
            &format!("dbo.{tvf}"),
        );
        for sql in [
            "select * from openquery(other, 'select 1')",
            "select * from openrowset('SQLNCLI', 'Server=x;Trusted_Connection=yes', 'select 1')",
        ] {
            rejected(listed.run_read_only(sql, &limits(1)).await, sql);
        }
    };
    cleaning_up(body, |panicked| {
        run_cleanup("sqlserver", &session, &drops, panicked)
    })
    .await;
}

async fn duckdb(database: &str, read_only: bool) -> Session {
    if database != ":memory:" {
        engines::ensure_database(
            spelaion_config::Engine::Duckdb,
            std::path::Path::new(database),
        )
        .await;
    }
    let driver = engines::duckdb();
    let conn = driver
        .connect(&ConnectParams {
            database: database.into(),
            read_only,
            ..Default::default()
        })
        .await
        .unwrap();
    Session::new(
        conn,
        spelaion_dialect::for_engine(driver.engine()).expect("a dialect"),
        Arc::new(ResultStore::new()),
    )
}

#[tokio::test]
async fn destructive_table_ddl_preserves_existing_data() {
    let _turn = crate::serial::file_turn(module_path!());
    let mut sessions = mysql_sessions().await;
    sessions.push(("duckdb", duckdb(":memory:", false).await));
    for (server, session) in sessions {
        let table = format!("agent_ddl_{}", std::process::id());
        let drops = [format!("drop table if exists {table}")];
        let body = async {
            run(&session, &format!("drop table if exists {table}; create table {table} (id int, body varchar(20)); insert into {table} values (1, 'kept'), (2, 'safe')")).await;
            for sql in [
                format!("create or replace table {table} (id int)"),
                format!("alter table {table} drop column body"),
            ] {
                assert!(
                    matches!(
                        session.run_unattended_write(&sql, &write_limits()).await,
                        Err(WriteError::Rejected(_))
                    ),
                    "{server}: {sql}"
                );
            }
            assert_eq!(
                first(
                    &session,
                    &format!("select count(*) from {table} where body in ('kept', 'safe')")
                )
                .await,
                "2",
                "{server}"
            );
            session
                .run_unattended_write(
                    &format!("alter table {table} add column extra int"),
                    &write_limits(),
                )
                .await
                .unwrap();
            assert_eq!(
                first(
                    &session,
                    &format!("select count(*) from {table} where extra is null")
                )
                .await,
                "2",
                "{server}"
            );
        };
        cleaning_up(body, |panicked| {
            run_cleanup(server, &session, &drops, panicked)
        })
        .await;
    }
}

#[tokio::test]
async fn mariadb_schema_replacement_preserves_tables() {
    let _turn = crate::serial::file_turn(module_path!());
    let Ok(addr) = std::env::var("SPELAION_TEST_MARIADB") else {
        eprintln!("SPELAION_TEST_MARIADB not set: test skipped");
        return;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let driver = engines::mariadb();
    // Not while a sibling test has the server's default `sql_mode` changed.
    let default_mode = GLOBAL_SQL_MODE.read().await;
    let conn = driver
        .connect(&ConnectParams {
            host: host.into(),
            port: port.parse().unwrap(),
            user: "root".into(),
            password: Some(Secret::new("spelaion-root")),
            database: "spelaion".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    drop(default_mode);
    let session = Session::new(
        conn,
        spelaion_dialect::for_engine(driver.engine()).expect("a dialect"),
        Arc::new(ResultStore::new()),
    );
    let schema = format!("agent_ddl_schema_{}", std::process::id());
    let drops = [format!("drop database if exists {schema}")];
    let body = async {
        run(&session, &format!("drop database if exists {schema}; create database {schema}; create table {schema}.t (id int); insert into {schema}.t values (1)")).await;
        for sql in [
            format!("create or replace schema {schema}"),
            format!("create or replace database {schema}"),
        ] {
            assert!(
                matches!(
                    session.run_unattended_write(&sql, &write_limits()).await,
                    Err(WriteError::Rejected(_))
                ),
                "{sql}"
            );
        }
        assert_eq!(
            first(&session, &format!("select count(*) from {schema}.t")).await,
            "1"
        );
    };
    cleaning_up(body, |panicked| {
        run_cleanup("mariadb", &session, &drops, panicked)
    })
    .await;
}

#[tokio::test]
async fn duckdb_reads_reach_no_files_and_roll_back() {
    let _turn = crate::serial::file_turn(module_path!());
    let session = duckdb(":memory:", false).await;
    let csv = std::env::temp_dir().join(format!("spelaion-agents-{}.csv", std::process::id()));
    std::fs::write(&csv, "secret\nhunter2\n").unwrap();
    let csv_path = csv.display().to_string().replace('\\', "/");
    // The user can read the file; once an agent has been here, nobody in this database can.
    assert_eq!(
        first(&session, &format!("select count(*) from '{csv_path}'")).await,
        "1"
    );
    run(&session, "create table t as select * from range(10) r(i)").await;

    let started = Instant::now();
    let r = session
        .run_read_only("select * from range(10000000)", &limits(5))
        .await
        .unwrap();
    assert_eq!((r.rows.len(), r.truncated), (5, true));
    assert!(started.elapsed() < Duration::from_secs(5));
    let r = session
        .run_read_only("explain select * from t", &limits(50))
        .await
        .unwrap();
    assert_eq!(r.kind, ReadKind::Explain);

    for sql in [
        format!("select * from read_csv('{csv_path}')"),
        "select getenv('PATH')".to_string(),
        "attach 'other.duckdb' as other".into(),
        "copy t to 'out.csv'".into(),
        "install httpfs".into(),
        "set enable_external_access = true".into(),
        "explain analyze select * from t".into(),
    ] {
        rejected(session.run_read_only(&sql, &limits(5)).await, &sql);
    }
    // A file named as a table passes the parser: the engine refuses it.
    let result = session
        .run_read_only(&format!("select * from '{csv_path}'"), &limits(5))
        .await;
    assert!(matches!(result, Err(ReadError::Database(_))), "{result:?}");
    // And it cannot be turned back on, not even by the user's own statements.
    let events: Vec<CoreEvent> = session
        .run_script("set enable_external_access = true")
        .collect()
        .await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, CoreEvent::StatementFailed { .. })),
        "{events:?}"
    );

    // nextval() writes, and looks like a read: the READ ONLY transaction stops it.
    run(&session, "create sequence agent_seq").await;
    let result = session
        .run_read_only("select nextval('agent_seq')", &limits(1))
        .await;
    assert!(matches!(result, Err(ReadError::Database(_))), "{result:?}");
    assert_eq!(first(&session, "select nextval('agent_seq')").await, "1");

    // A timeout interrupts the query and leaves no transaction open.
    let started = Instant::now();
    timed_out(
        session
            .run_read_only(
                "select sum(a.i * b.i) from range(1000000) a(i), range(1000000) b(i)",
                &short(),
            )
            .await,
        started,
    );
    run(&session, "begin transaction; rollback").await;
    let _ = std::fs::remove_file(&csv);
}

#[tokio::test]
async fn duckdb_writes_commit_only_where_the_file_allows_them() {
    let _turn = crate::serial::file_turn(module_path!());
    let path = std::env::temp_dir().join(format!("spelaion-agents-{}.duckdb", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let database = path.display().to_string();
    {
        let session = duckdb(&database, false).await;
        run(
            &session,
            "create table notes (id integer primary key, body varchar not null)",
        )
        .await;
        let done = session
            .run_unattended_write(
                "insert into notes values (1, 'a'), (2, 'b')",
                &write_limits(),
            )
            .await
            .unwrap();
        assert_eq!(done.rows_affected, Some(2));
        let err = session
            .run_unattended_write(
                "insert into notes values (3, 'c'), (1, 'dup')",
                &write_limits(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, WriteError::Database(_)), "{err:?}");
        for sql in [
            "drop table notes",
            "delete from notes",
            "create table stolen as select * from read_csv('x.csv')",
            "create secret s (type s3, key_id 'x', secret 'y')",
        ] {
            assert!(
                matches!(
                    session.run_unattended_write(sql, &write_limits()).await,
                    Err(WriteError::Rejected(_))
                ),
                "{sql}"
            );
        }
        assert_eq!(first(&session, "select count(*) from notes").await, "2");
    }
    // Opened read-only (the connection does not let agents write): DuckDB refuses.
    {
        let session = duckdb(&database, true).await;
        let err = session
            .run_unattended_write("insert into notes values (5, 'e')", &write_limits())
            .await
            .unwrap_err();
        assert!(matches!(err, WriteError::Database(_)), "{err:?}");
        let r = session
            .run_read_only("select count(*) from notes", &limits(1))
            .await
            .unwrap();
        assert_eq!(r.rows, [[Value::Int(2)]]);
    }
    let _ = std::fs::remove_file(&path);
}

// Oracle (ADR-092, SDB-476). Its barrier is proven at open, so — unlike the engines above, which
// build a raw session — this goes through open_connection. On the read-only user an agent read runs
// but the classifier still refuses a hidden write, an @link read and a package that reaches outside
// the database (SDB-475); on the writable user the barrier refuses every read. Needs
// SPELAION_TEST_ORACLE and the plugin.
#[tokio::test]
async fn oracle_agent_reads_pass_the_barrier_and_the_classifier() {
    let _turn = crate::serial::file_turn(module_path!());
    use spelaion_config::{ConnectionId, Resolver, Source, SystemBackend, TrustStore, load};
    use spelaion_core::{
        Engines, OpenConnection, OpenError, OpenOptions, TunnelPool, open_connection,
    };
    use spelaion_ssh::KnownHosts;

    let Ok(addr) = std::env::var("SPELAION_TEST_ORACLE") else {
        eprintln!("SPELAION_TEST_ORACLE not set: test skipped");
        return;
    };
    let (host, port) = addr.rsplit_once(':').unwrap();
    let base = std::env::temp_dir().join(format!("spelaion-oracle-agents-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("repo/.spelaion/connections")).unwrap();
    std::fs::create_dir_all(base.join("user")).unwrap();

    struct Accept;
    #[async_trait::async_trait]
    impl spelaion_ssh::Interaction for Accept {
        async fn confirm_unknown_host(&self, _host: &spelaion_ssh::HostInfo) -> bool {
            true
        }
        async fn ask_secret(&self, _request: &spelaion_ssh::SecretRequest) -> Option<Secret> {
            None
        }
    }

    let open = |user: &str| {
        let base = base.clone();
        let (host, port) = (host.to_string(), port.to_string());
        let user = user.to_string();
        async move {
            std::fs::write(
                base.join("repo/.spelaion/connections/c.toml"),
                format!(
                    "schema_version = 1\nengine = \"oracle\"\nhost = \"{host}\"\nport = {port}\ndatabase = \"FREEPDB1\"\nuser = \"{user}\"\npassword = {{ secret = \"prompt\" }}\n"
                ),
            )
            .unwrap();
            let config = load(Some(&base.join("repo")), &base.join("user"));
            assert!(config.problems.is_empty(), "{:?}", config.problems);
            let mut trust = TrustStore::load(&base.join("user")).unwrap();
            trust.trust(&config).unwrap();
            let resolved = Resolver::new(&config, &trust, &SystemBackend)
                .resolve(&ConnectionId {
                    source: Source::Workspace,
                    path: "c".into(),
                })
                .expect("resolving");
            let result: Result<OpenConnection, OpenError> = open_connection(
                resolved,
                &Engines::builtin(),
                OpenOptions {
                    tunnels: Arc::new(TunnelPool::new()),
                    known_hosts: KnownHosts {
                        team_files: Vec::new(),
                        user_file: None,
                        app_file: base.join("user/known_hosts"),
                    },
                    interaction: Arc::new(Accept),
                    password: Some(Secret::new("spelaion")),
                    read_only_session: true,
                },
                Arc::new(ResultStore::new()),
            )
            .await;
            result
        }
    };

    let ro = open("spelaion_ro").await.expect("the read-only user opens");
    assert!(
        ro.session
            .run_read_only("select 1 from dual", &limits(5))
            .await
            .is_ok()
    );
    for sql in [
        "select 1 from dual; delete from spelaion.spelaion_ro_reads",
        "select * from spelaion.spelaion_ro_reads@somelink",
        "select utl_http.request('http://x') from dual",
        "select * from spelaion.spelaion_ro_reads for update",
    ] {
        rejected(ro.session.run_read_only(sql, &limits(5)).await, sql);
    }
    ro.close().await;

    let ora = open("spelaion").await.expect("the writable user opens");
    let refusal = ora
        .session
        .run_read_only("select 1 from dual", &limits(5))
        .await;
    assert!(
        matches!(refusal, Err(ReadError::Unsupported(_))),
        "{refusal:?}"
    );
    ora.close().await;

    let _ = std::fs::remove_dir_all(&base);
}
