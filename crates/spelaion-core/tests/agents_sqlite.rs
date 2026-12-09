//! SQLite's list of the functions agents may call (ADR-072), for files on this machine (the
//! SQLite the app bundles: always run) and files on a server, through the server's `sqlite3`
//! shell in safe mode (ADR-018: needs `SPELAION_TEST_SSH`). Each list test fails when a listed
//! name does not exist where agents call it; each barrier test tries to get around the list
//! and checks that nothing refused was sent.

use crate::support::UnattendedWrite as _;
use crate::support::{cleaning_up, run_cleanup};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use spelaion_config::{ConnectionId, Engine, Resolver, Source, SystemBackend, TrustStore, load};
use spelaion_core::{
    CoreEvent, Engines, OpenConnection, OpenOptions, ReadError, ReadLimits, ResultStore, Session,
    TunnelPool, WriteError, WriteLimits, generated_agent_functions,
    generated_sqlite_agent_functions, open_connection,
};
use spelaion_driver_api::{ConnectParams, Secret, Value};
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

/// The first value of a normal query (not through the agents' paths), as text.
async fn first(session: &Session, sql: &str) -> String {
    let events: Vec<CoreEvent> = session.run_script(sql).collect().await;
    if let Some(CoreEvent::StatementFailed { error, .. }) = events
        .iter()
        .find(|e| matches!(e, CoreEvent::StatementFailed { .. }))
    {
        panic!("{sql}: {error:?}");
    }
    let result = events
        .iter()
        .rev()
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

/// A normal script that must succeed.
async fn run(session: &Session, script: &str) {
    let events: Vec<CoreEvent> = session.run_script(script).collect().await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, CoreEvent::StatementFailed { .. })),
        "{script}: {events:?}"
    );
}

/// The names of `names` that the session's SQLite does not have: neither a function of
/// `pragma function_list` nor a table-valued function (an eponymous table with hidden
/// columns, which a call's arguments fill), as a comma-separated text.
async fn missing(session: &Session, names: &[&str]) -> String {
    let values: Vec<String> = names.iter().map(|name| format!("('{name}')")).collect();
    first(
        session,
        &format!(
            "with names(name) as (values {}) \
             select coalesce(group_concat(name, ', '), '') from names \
             where name not in (select name from pragma_function_list) \
               and not exists (select 1 from pragma_table_xinfo(names.name) where hidden)",
            values.join(", ")
        ),
    )
    .await
}

/// The names of `names` that the session's SQLite has, as [`missing`] reads them.
async fn present(session: &Session, names: &[&str]) -> String {
    let values: Vec<String> = names.iter().map(|name| format!("('{name}')")).collect();
    first(
        session,
        &format!(
            "with names(name) as (values {}) \
             select coalesce(group_concat(name, ', '), '') from names \
             where name in (select name from pragma_function_list) \
               or exists (select 1 from pragma_table_xinfo(names.name) where hidden)",
            values.join(", ")
        ),
    )
    .await
}

async fn local(database: &str) -> Session {
    let driver = engines::sqlite();
    let conn = driver
        .connect(&ConnectParams {
            database: database.into(),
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

#[track_caller]
fn write_not_listed<T: std::fmt::Debug>(result: Result<T, WriteError>, sql: &str, name: &str) {
    match result {
        Err(WriteError::FunctionNotListed(reason)) => {
            assert!(reason.starts_with(&format!("{name}()")), "{sql}: {reason}")
        }
        other => panic!("{sql}: {other:?}"),
    }
}

/// Every listed name is a function or a table-valued function of the SQLite the app bundles
/// (ADR-072, point 9), and the check itself tells a missing name.
#[tokio::test]
async fn sqlite_agent_function_list_exists_in_the_bundled_sqlite() {
    let _turn = crate::serial::file_turn(module_path!());
    let session = local(":memory:").await;
    let listed = generated_agent_functions("sqlite");
    assert!(listed.len() > 100, "{}", listed.len());
    assert_eq!(
        missing(&session, &listed).await,
        "",
        "listed, and not in the bundled SQLite"
    );
    assert_eq!(
        missing(
            &session,
            &["spelaion_no_such_function", "readfile", "generate_series"]
        )
        .await,
        "spelaion_no_such_function, readfile, generate_series"
    );
    assert_eq!(
        present(&session, &["lower", "json_each", "pragma_table_info"]).await,
        "lower, json_each, pragma_table_info"
    );
}

/// Agents call the listed built-ins on a local file; what the list leaves off is refused, and
/// a name refused for everyone keeps its refusal, through `run_read_only` and `run_write`.
/// Nothing refused is sent.
#[tokio::test]
async fn sqlite_agents_call_only_listed_functions_on_a_local_file() {
    let _turn = crate::serial::file_turn(module_path!());
    let path = std::env::temp_dir().join(format!(
        "spelaion-agents-functions-{}.sqlite",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    engines::ensure_database(Engine::Sqlite, &path).await;
    let session = local(&path.display().to_string()).await;
    run(
        &session,
        "create table t (id integer primary key, v text, doc text);
         insert into t values (1, 'a', '{\"k\": [1, 2]}')",
    )
    .await;
    // Writes first: an agent's read leaves a local session read-only (`query_only`).
    session
        .run_unattended_write(
            "insert into t (id, v) values (2, lower('X') || hex(randomblob(2)))",
            &write_limits(),
        )
        .await
        .unwrap();
    for (sql, name) in [
        (
            "insert into t (id, v) values (3, sqlite_log(1, 'x'))",
            "sqlite_log",
        ),
        ("update t set v = sha3(v) where id = 1", "sha3"),
        (
            "create view v as select * from generate_series(1, 3)",
            "generate_series",
        ),
    ] {
        write_not_listed(
            session.run_unattended_write(sql, &write_limits()).await,
            sql,
            name,
        );
    }
    assert!(matches!(
        session
            .run_unattended_write(
                "insert into t (id, v) select 4, readfile('/etc/passwd')",
                &write_limits()
            )
            .await,
        Err(WriteError::Rejected(_))
    ));
    for sql in [
        "select lower(v), upper(v), count(*), coalesce(null, 1), date('now') is not null from t",
        "select \"LOWER\"(v), `upper`(v), [length](v) from t",
        "select j.value from t, json_each(t.doc, '$.k') as j",
        "select name, type from pragma_table_info('t') order by cid",
        "select * from pragma_index_list('t'), pragma_foreign_key_list('t')",
        "select doc ->> '$.k[0]', json_extract(doc, '$.k[1]') from t",
        "explain query plan select max(id) from t where v like 'a%'",
    ] {
        if let Err(e) = session.run_read_only(sql, &limits()).await {
            panic!("{sql}: {e}");
        }
    }
    for (sql, name) in [
        ("select sqlite_log(1, 'x')", "sqlite_log"),
        ("select * from pragma_optimize(65538)", "pragma_optimize"),
        (
            "select * from pragma_integrity_check('t')",
            "pragma_integrity_check",
        ),
        ("select * from dbstat('main')", "dbstat"),
        ("select * from main.json_each('[1]')", "main.json_each"),
        ("select main.lower('a')", "main.lower"),
        (
            "with x as (select sha3_query(v) as h from t) select * from x",
            "sha3_query",
        ),
        ("select * from generate_series(1, 3)", "generate_series"),
    ] {
        not_listed(session.run_read_only(sql, &limits()).await, sql, name);
    }
    for sql in [
        "select load_extension('/tmp/x.so')",
        "select readfile('/etc/passwd')",
        "select \"WriteFile\"('x', 'y')",
        "select [edit]('a', 'vi')",
        "select fts3_tokenizer('simple')",
    ] {
        reaches_outside(session.run_read_only(sql, &limits()).await, sql);
    }
    // A connection's entry allows a name off the list, never a refused one.
    let session = session.with_agent_functions(spelaion_core::AgentFunctions::new(&[
        "sqlite_log".into(),
        "load_extension".into(),
    ]));
    if let Err(e) = session
        .run_read_only("select sqlite_log(1, 'test')", &limits())
        .await
    {
        panic!("sqlite_log: {e}");
    }
    reaches_outside(
        session
            .run_read_only("select load_extension('/tmp/x.so')", &limits())
            .await,
        "load_extension",
    );
    // Nothing refused was sent: the table holds the one listed write, and the view is not there.
    assert_eq!(first(&session, "select count(*) from t").await, "2");
    assert_eq!(first(&session, "select v from t where id = 1").await, "a");
    assert_eq!(
        first(
            &session,
            "select count(*) from sqlite_master where name = 'v'"
        )
        .await,
        "0"
    );
    // The person's own statements keep today's check.
    run(&session, "select sqlite_log(1, 'person')").await;
    drop(session);
    let _ = std::fs::remove_file(&path);
}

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

/// A trusted repository with the tunnel to `testing/docker`'s `sqlitehost` and a connection to
/// `file` there, with `[mcp]` as written in `mcp`.
async fn remote(addr: &str, label: &str, file: &str, mcp: &str) -> (OpenConnection, PathBuf) {
    let base = std::env::temp_dir().join(format!(
        "spelaion-agents-sqlite-{label}-{}",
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
        format!(
            "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"{file}\"\ntunnel = \"server\"\n{mcp}"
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

/// Every listed name the test server's `sqlite3` is meant to have is a function or a
/// table-valued function of that shell, and every name marked `local` is not (ADR-072, point
/// 9): the list says which names an older server lacks. The shell's own file functions are
/// there, and off the list.
#[tokio::test]
async fn sqlite_agent_function_list_exists_on_the_servers_sqlite3() {
    let _turn = crate::serial::file_turn(module_path!());
    let Ok(addr) = std::env::var("SPELAION_TEST_SSH") else {
        eprintln!("SPELAION_TEST_SSH not set: test skipped");
        return;
    };
    let (open, base) = remote(&addr, "list", "/home/spelaion/other.db", "").await;
    let session = &open.session;
    let on_server = generated_sqlite_agent_functions(false);
    assert!(on_server.len() > 100, "{}", on_server.len());
    assert_eq!(
        missing(session, &on_server).await,
        "",
        "listed, and not in the server's sqlite3"
    );
    let local_only = generated_sqlite_agent_functions(true);
    assert_eq!(
        present(session, &local_only).await,
        "",
        "marked `local`, and in the server's sqlite3"
    );
    // The shell adds functions of its own: the file functions, SQL given as text, a wait.
    let shell = ["readfile", "writefile", "edit", "sha3_query", "usleep"];
    assert_eq!(present(session, &shell).await, shell.join(", "));
    let listed = generated_agent_functions("sqlite");
    for name in shell.iter().chain(&["load_extension"]) {
        assert!(!listed.contains(name), "{name}");
    }
    open.close().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// Through the server's `sqlite3`: the listed built-ins pass; the shell's file functions and
/// `load_extension` are refused by name, even when the connection names them; the shell's
/// other functions are refused until the connection names them. Nothing refused is sent.
#[tokio::test]
async fn sqlite_agents_call_only_listed_functions_on_a_server() {
    let _turn = crate::serial::file_turn(module_path!());
    let Ok(addr) = std::env::var("SPELAION_TEST_SSH") else {
        eprintln!("SPELAION_TEST_SSH not set: test skipped");
        return;
    };
    let (open, base) = remote(
        &addr,
        "barrier",
        "/home/spelaion/shop.db",
        "\n[mcp]\nwrites = \"allow\"\nfunctions = [\"sha3\", \"readfile\", \"writefile\", \"load_extension\"]\n",
    )
    .await;
    let session = &open.session;
    let t = format!("agent_fn_{}", std::process::id());
    run(
        session,
        &format!("drop table if exists {t}; create table {t} (id integer primary key, v text)"),
    )
    .await;
    let drops = [
        // An agent's read leaves the session read-only (`query_only`).
        "pragma query_only = off".to_string(),
        format!("drop table if exists {t}"),
    ];
    let body = async {
        // Writes first, as an agent's read leaves the session read-only: a listed call runs; the
        // rest is refused and never reaches the shell.
        session
            .run_unattended_write(
                &format!("insert into {t} values (1, lower('X') || length('ab'))"),
                &write_limits(),
            )
            .await
            .unwrap();
        let sql = format!("insert into {t} values (2, usleep(1))");
        write_not_listed(
            session.run_unattended_write(&sql, &write_limits()).await,
            &sql,
            "usleep",
        );
        assert!(matches!(
            session
                .run_unattended_write(
                    &format!("insert into {t} select 3, readfile('/etc/passwd')"),
                    &write_limits()
                )
                .await,
            Err(WriteError::Rejected(_))
        ));
        for sql in [
            "select lower(name), upper(name), count(*), coalesce(price, 0), round(price, 1) from product group by 1, 2, 4, 5".to_string(),
            "select \"LOWER\"(name), `length`(name) from product".into(),
            "select name, type from pragma_table_info('product') order by cid".into(),
            "select value from json_each('[1, 2, 3]')".into(),
            // The connection names the shell's `sha3`: the agent may call it.
            "select hex(sha3('a'))".into(),
            format!("explain query plan select max(id) from {t}"),
        ] {
            if let Err(e) = session.run_read_only(&sql, &limits()).await {
                panic!("{sql}: {e}");
            }
        }
        for (sql, name) in [
            ("select sha3_query('select 1')", "sha3_query"),
            ("select usleep(5000000)", "usleep"),
            ("select hex(sha3('a', 256)), base64(x'00')", "base64"),
            ("select * from generate_series(1, 3)", "generate_series"),
            ("select * from fsdir('/etc')", "fsdir"),
            (
                "select * from product where id in (select usleep(1))",
                "usleep",
            ),
        ] {
            not_listed(session.run_read_only(sql, &limits()).await, sql, name);
        }
        for sql in [
            "select readfile('/etc/passwd')",
            "select writefile('/tmp/spelaion-agent', 'x')",
            "select edit('a', 'vi')",
            "select load_extension('/tmp/x.so')",
            "select \"READFILE\"('/etc/passwd')",
            "with x as (select readfile('/etc/hostname') as f) select * from x",
        ] {
            reaches_outside(session.run_read_only(sql, &limits()).await, sql);
        }
        // Nothing refused was sent: safe mode would have ended `sqlite3` on `readfile`, and the
        // table holds the one listed write.
        assert_eq!(
            first(session, &format!("select count(*) from {t}")).await,
            "1"
        );
        assert_eq!(first(session, &format!("select v from {t}")).await, "x2");
    };
    cleaning_up(body, |panicked| {
        run_cleanup("sqlite on a server", session, &drops, panicked)
    })
    .await;
    let _ = std::fs::remove_dir_all(&base);
}
