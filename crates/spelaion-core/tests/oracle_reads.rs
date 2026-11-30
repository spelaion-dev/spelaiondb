//! Oracle's streaming exports, column statistics, data search and "read-only for this session"
//! (SDB-478), which need a read barrier: they run only on a session that passed ADR-092's check
//! (a user the database keeps read-only, in a database with no link, no user Java, no `connect`
//! host ACE for a non-Oracle principal and no user library), with the four database-wide answers
//! asked again before each run, no `SET TRANSACTION READ ONLY`, and the run ended by the driver's
//! transaction state. Every other session is refused with the check's sentence.
//!
//! They need `SPELAION_TEST_ORACLE` (`testing/docker`, 127.0.0.1:11521) and the plugin (the pinned
//! build or `SPELAION_DEV_PLUGIN_ORACLE`); without them they are skipped, which does not count as
//! tested. `tests/oracle.rs` keeps the check's own tests (SDB-476).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use spelaion_config::{
    ConnectionId, Resolver, Safeguards, Source, SystemBackend, TrustStore, load,
};
use spelaion_core::{
    ColumnStatsRequest, CoreEvent, CsvOptions, DataSearchEvent, DataSearchOptions,
    DataSearchRequest, Engines, ExportFormat, JobCancel, OpenConnection, OpenOptions, ResultStore,
    SearchTable, SessionHealth, StreamExport, TableStatus, TextEncoding, TunnelPool, column_stats,
    data_search, export_query, open_connection, set_session_read_only,
};
use spelaion_driver_api::{LogicalType, Secret, Value};
use spelaion_ssh::KnownHosts;

fn server() -> Option<(String, u16)> {
    let Ok(addr) = std::env::var("SPELAION_TEST_ORACLE") else {
        eprintln!("SPELAION_TEST_ORACLE not set: test skipped");
        return None;
    };
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    Some((host.to_string(), port.parse().expect("a port")))
}

/// `testing/docker`'s read-only user and its administrator.
const READ_ONLY_USER: &str = "spelaion_ro";
const DBA_PASSWORD: &str = "spelaion-test-Pw1";

/// These tests read and change database-wide facts (links, Java, ACEs, libraries) and run in
/// parallel inside this file (`file_turn` orders files only, SDB-550): each takes this first.
static WORLD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A temporary, trusted repository with three connections to FREEPDB1: `ora` (the writable
/// `spelaion`), `ro` (the read-only user) and `dba` (`system`).
struct Workspace {
    base: PathBuf,
}

impl Workspace {
    fn new(label: &str, host: &str, port: u16) -> Self {
        let base = std::env::temp_dir().join(format!("spelaion-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("repo/.spelaion/connections")).unwrap();
        std::fs::create_dir_all(base.join("user")).unwrap();
        let ws = Self { base };
        for (id, user) in [
            ("ora", "spelaion"),
            ("ro", READ_ONLY_USER),
            ("dba", "system"),
        ] {
            std::fs::write(
                ws.base.join(format!("repo/.spelaion/connections/{id}.toml")),
                format!(
                    "schema_version = 1\nengine = \"oracle\"\nhost = \"{host}\"\nport = {port}\ndatabase = \"FREEPDB1\"\nuser = \"{user}\"\npassword = {{ secret = \"prompt\" }}\n"
                ),
            )
            .unwrap();
        }
        ws
    }

    fn file(&self, name: &str) -> PathBuf {
        self.base.join(name)
    }

    /// A session opened as the export, statistics and search's own are: for reads only, so the
    /// check runs at open (ADR-092).
    async fn reads(&self, id: &str) -> OpenConnection {
        self.open(id, "spelaion", true).await
    }

    /// A plain session (an editor tab's).
    async fn plain(&self, id: &str, password: &str) -> OpenConnection {
        self.open(id, password, false).await
    }

    async fn open(&self, id: &str, password: &str, read_only_session: bool) -> OpenConnection {
        let config = load(Some(&self.base.join("repo")), &self.base.join("user"));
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
                password: Some(Secret::new(password)),
                read_only_session,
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

/// Runs a script; the first failure fails the test.
async fn script(open: &OpenConnection, sql: &str) {
    let events: Vec<CoreEvent> = open.session.run_script(sql).collect().await;
    if let Some(CoreEvent::StatementFailed { error, .. }) = events
        .iter()
        .find(|e| matches!(e, CoreEvent::StatementFailed { .. }))
    {
        panic!("{sql}\n→ {error:?}");
    }
}

/// Runs a script whose failure does not matter (cleaning up).
async fn quietly(open: &OpenConnection, sql: &str) {
    let _: Vec<CoreEvent> = open.session.run_script(sql).collect().await;
}

/// The first cell of a query, as text.
async fn value(open: &OpenConnection, sql: &str) -> String {
    let events: Vec<CoreEvent> = open.session.run_script(sql).collect().await;
    let result = events
        .iter()
        .rev()
        .find_map(|e| match e {
            CoreEvent::ResultStarted { result, .. } => Some(*result),
            CoreEvent::StatementFailed { error, .. } => panic!("{sql}\n→ {error:?}"),
            _ => None,
        })
        .expect("a result");
    let stored = open.session.results().get(result).unwrap();
    let stored = stored.read().unwrap();
    stored
        .value_at(0, 0)
        .map_or_else(|| "NULL".into(), |v: Value| v.to_string())
}

/// Drops every link, user Java and user library a crashed test may have left.
async fn clean_world(ws: &Workspace) {
    let owner = ws.plain("ora", "spelaion").await;
    let dba = ws.plain("dba", DBA_PASSWORD).await;
    quietly(
        &owner,
        "begin\n\
         \x20 for o in (select object_name, object_type from user_objects where object_type in ('JAVA SOURCE', 'JAVA CLASS')) loop\n\
         \x20   begin execute immediate 'drop '||lower(o.object_type)||' \"'||o.object_name||'\"'; exception when others then null; end;\n\
         \x20 end loop;\n\
         \x20 for l in (select library_name from user_libraries) loop\n\
         \x20   begin execute immediate 'drop library '||l.library_name; exception when others then null; end;\n\
         \x20 end loop;\n\
         \x20 for d in (select db_link from user_db_links) loop\n\
         \x20   begin execute immediate 'drop database link '||d.db_link; exception when others then null; end;\n\
         \x20 end loop;\n\
         end;\n/",
    )
    .await;
    quietly(
        &dba,
        "begin\n\
         \x20 for d in (select db_link from dba_db_links where owner = 'PUBLIC') loop\n\
         \x20   begin execute immediate 'drop public database link '||d.db_link; exception when others then null; end;\n\
         \x20 end loop;\n\
         end;\n/",
    )
    .await;
    owner.close().await;
    dba.close().await;
}

/// `spelaion`'s table `name`, three rows the read-only user may read.
async fn table(owner: &OpenConnection, name: &str) {
    quietly(
        owner,
        &format!(
            "begin execute immediate 'drop table {name}'; exception when others then null; end;\n/"
        ),
    )
    .await;
    script(
        owner,
        &format!(
            "create table {name} (id number primary key, name varchar2(40), price number(10, 2));\n\
             insert into {name} values (1, 'Ana', 10.5);\n\
             insert into {name} values (2, 'Bob', null);\n\
             insert into {name} values (3, 'Ana Maria', 7);\n\
             commit;\n\
             grant select on {name} to {READ_ONLY_USER};"
        ),
    )
    .await;
}

fn csv() -> StreamExport {
    StreamExport {
        format: ExportFormat::Csv,
        header: true,
        csv: CsvOptions {
            delimiter: ';',
            null_text: "NULL".into(),
            escape_formulas: false,
        },
        encoding: TextEncoding::Utf8,
        gzip: false,
        sql: spelaion_core::SqlOptions::default(),
        json: spelaion_core::JsonOptions::default(),
        columns: None,
        batch_size: 1_000,
    }
}

/// What each of SDB-478's four reads did on `open`, over `spelaion`'s table `name`: `Ok` with a
/// word of what came back, or the refusal.
async fn the_four(
    ws: &Workspace,
    open: &OpenConnection,
    name: &str,
) -> [Result<String, String>; 4] {
    let upper = name.to_ascii_uppercase();
    let path = ws.file(&format!("{name}.csv"));
    let export = export_query(
        &open.session,
        &format!("select id, name from spelaion.{name} order by id"),
        &Safeguards::default(),
        false,
        &path,
        &csv(),
        &JobCancel::new(),
        &|_| {},
    )
    .await
    .map(|summary| format!("{} rows", summary.rows))
    .map_err(|e| e.to_string());
    let stats = column_stats(
        &open.session,
        &ColumnStatsRequest {
            schema: "SPELAION".into(),
            table: upper.clone(),
            column: "NAME".into(),
            logical: LogicalType::Text,
            filter: String::new(),
            sample_rows: 1_000,
            top: 10,
        },
        &JobCancel::new(),
    )
    .await
    .map(|s| match s.distinct {
        spelaion_core::Stat::Value(distinct) => format!("{} rows, {distinct} distinct", s.rows),
        other => format!("{} rows, distinct {other:?}", s.rows),
    })
    .map_err(|e| e.to_string());
    let outcome = Mutex::new(None);
    let searched = data_search(
        &open.session,
        &DataSearchRequest {
            value: "Ana".into(),
            tables: vec![SearchTable {
                schema: "SPELAION".into(),
                table: upper,
            }],
            options: DataSearchOptions::default(),
        },
        &JobCancel::new(),
        &|event| {
            if let DataSearchEvent::Finished(table) = event {
                *outcome.lock().unwrap() = Some(table.status);
            }
        },
    )
    .await;
    let search = match (searched, outcome.into_inner().unwrap()) {
        (Err(e), _) => Err(e.to_string()),
        (Ok(_), Some(TableStatus::Searched { hits, .. })) => Ok(format!("{} hits", hits.len())),
        (Ok(_), Some(TableStatus::Failed(reason))) => Err(reason),
        (Ok(_), other) => Err(format!("{other:?}")),
    };
    let toggle = match set_session_read_only(open, true).await {
        Ok(()) => {
            let read_only = open.session.is_session_read_only();
            set_session_read_only(open, false).await.unwrap();
            Ok(format!("read-only: {read_only}"))
        }
        Err(e) => Err(e.to_string()),
    };
    [export, stats, search, toggle]
}

const FOUR: [&str; 4] = [
    "export",
    "column statistics",
    "data search",
    "read-only toggle",
];

fn all_refused(label: &str, outcomes: &[Result<String, String>; 4], words: &str) {
    for (what, outcome) in FOUR.iter().zip(outcomes) {
        match outcome {
            Err(reason) => assert!(reason.contains(words), "{label}, {what}: {reason}"),
            Ok(done) => panic!("{label}, {what} ran: {done}"),
        }
    }
}

/// On the read-only user of a clean database, the four run: the export writes its file, the
/// statistics and the search read the table, and the session can be made read-only.
#[tokio::test]
async fn the_four_reads_run_on_a_session_that_passed() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some((host, port)) = server() else { return };
    let _world = WORLD.lock().await;
    let ws = Workspace::new("oracle-reads-pass", &host, port);
    clean_world(&ws).await;
    let owner = ws.plain("ora", "spelaion").await;
    let name = format!("ro_reads_pass_{}", std::process::id());
    table(&owner, &name).await;
    let ro = ws.reads("ro").await;
    let [export, stats, search, toggle] = the_four(&ws, &ro, &name).await;
    assert_eq!(export.as_deref(), Ok("3 rows"));
    let text = std::fs::read_to_string(ws.file(&format!("{name}.csv"))).unwrap();
    assert_eq!(text, "ID;NAME\r\n1;Ana\r\n2;Bob\r\n3;Ana Maria\r\n");
    assert_eq!(stats.as_deref(), Ok("3 rows, 3 distinct"));
    assert_eq!(search.as_deref(), Ok("2 hits"));
    assert_eq!(toggle.as_deref(), Ok("read-only: true"));
    // Each read ended by the transaction state: a SELECT left none open, so the session is reused.
    assert!(matches!(
        *ro.session.health().borrow(),
        SessionHealth::Alive
    ));
    ro.close().await;
    quietly(&owner, &format!("drop table {name}")).await;
    owner.close().await;
}

/// Every session that does not pass is refused, each of the four with the check's sentence: a
/// writable user, and the read-only user once the database has a link, user Java or a user
/// library (each made after the session opened: the database-wide answers are asked again before
/// each run), or a `connect` host ACE for a non-Oracle principal.
#[tokio::test]
async fn the_four_reads_are_refused_with_the_sentence_where_the_check_fails() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some((host, port)) = server() else { return };
    let _world = WORLD.lock().await;
    let ws = Workspace::new("oracle-reads-refused", &host, port);
    clean_world(&ws).await;
    let owner = ws.plain("ora", "spelaion").await;
    let dba = ws.plain("dba", DBA_PASSWORD).await;
    let id = std::process::id();
    let name = format!("ro_reads_refused_{id}");
    table(&owner, &name).await;

    // A writable user: its session never passes.
    let writable = ws.reads("ora").await;
    let outcomes = the_four(&ws, &writable, &name).await;
    all_refused("writable user", &outcomes, "read-only");
    writable.close().await;
    assert!(!ws.file(&format!("{name}.csv")).exists());

    // A database link.
    let ro = ws.reads("ro").await;
    let link = format!("spelaion_ro_reads_link_{id}");
    script(
        &dba,
        &format!(
            "create public database link {link} connect to spelaion identified by spelaion using '//localhost:1521/FREEPDB1'"
        ),
    )
    .await;
    all_refused("a link", &the_four(&ws, &ro, &name).await, "database link");
    script(&dba, &format!("drop public database link {link}")).await;

    // User Java.
    let class = format!("SpelaionRoReadsJava{id}");
    script(
        &owner,
        &format!(
            "begin\n  execute immediate q'[create or replace and compile java source named \"{class}\" as\n\
             public class {class} {{\n  public static int one() {{ return 1; }}\n}}]';\nend;\n/"
        ),
    )
    .await;
    all_refused("user Java", &the_four(&ws, &ro, &name).await, "Java");
    for drop in [
        format!("drop java source \"{class}\""),
        format!("drop java class \"{class}\""),
    ] {
        quietly(
            &owner,
            &format!("begin execute immediate '{drop}'; exception when others then null; end;\n/"),
        )
        .await;
    }

    // A user library.
    let lib = format!("spelaion_ro_reads_lib_{id}");
    script(&dba, "grant create library to spelaion").await;
    script(
        &owner,
        &format!("create or replace library {lib} as '/tmp/spelaion_absent.so'"),
    )
    .await;
    all_refused("a library", &the_four(&ws, &ro, &name).await, "library");
    quietly(
        &owner,
        &format!(
            "begin execute immediate 'drop library {lib}'; exception when others then null; end;\n/"
        ),
    )
    .await;
    script(&dba, "revoke create library from spelaion").await;

    // A `connect` host ACE for the writable user (a non-Oracle principal). The lite image's
    // DBMS_NETWORK_ACL_ADMIN is invalid in its root (ORA-65047), so there the entry cannot be
    // made: that answer is then only `tests/oracle.rs`'s, on the full image (SDB-476).
    let host_name = format!("spelaion-ro-reads-{id}.invalid");
    let ace = |action: &str| {
        format!(
            "begin\n  dbms_network_acl_admin.{action}(host => '{host_name}', ace => \
             xs$ace_type(privilege_list => xs$name_list('connect'), principal_name => 'SPELAION', \
             principal_type => xs_acl.ptype_db));\nend;\n/"
        )
    };
    let made: Vec<CoreEvent> = dba
        .session
        .run_script(&ace("append_host_ace"))
        .collect()
        .await;
    let failed = made.iter().find_map(|e| match e {
        CoreEvent::StatementFailed { error, .. } => Some(error.message.clone()),
        _ => None,
    });
    match failed {
        None => {
            all_refused(
                "a host ACE",
                &the_four(&ws, &ro, &name).await,
                "network access control entry",
            );
            script(&dba, &ace("remove_host_ace")).await;
        }
        Some(error) if error.contains("ORA-65047") => {
            eprintln!(
                "a host ACE cannot be made on this image ({error}): that answer not tried here"
            );
        }
        Some(error) => panic!("the host ACE could not be made: {error}"),
    }

    // Clean again, the same session runs them.
    let [export, ..] = the_four(&ws, &ro, &name).await;
    assert_eq!(export.as_deref(), Ok("3 rows"));
    ro.close().await;
    quietly(&owner, &format!("drop table {name}")).await;
    owner.close().await;
    dba.close().await;
}

/// An export whose query calls a function that writes fails with the read-only user's
/// ORA-28194, writes nothing to the table, leaves no file (ADR-034, point 7), and ends by the
/// transaction state: the session is reused when the driver says it is idle, closed otherwise.
#[tokio::test]
async fn an_export_whose_query_writes_fails_and_leaves_no_file() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some((host, port)) = server() else { return };
    let _world = WORLD.lock().await;
    let ws = Workspace::new("oracle-reads-writes", &host, port);
    clean_world(&ws).await;
    let owner = ws.plain("ora", "spelaion").await;
    let id = std::process::id();
    let notes = format!("ro_reads_notes_{id}");
    let writes = format!("ro_reads_writes_{id}");
    quietly(
        &owner,
        &format!(
            "begin execute immediate 'drop table {notes}'; exception when others then null; end;\n/"
        ),
    )
    .await;
    script(
        &owner,
        &format!(
            "create table {notes} (note varchar2(40));\n\
             create or replace function {writes} return number authid current_user is\n  pragma autonomous_transaction;\n\
             begin\n  insert into spelaion.{notes} values ('written');\n  commit;\n  return 1;\nend;\n/\n\
             grant execute on {writes} to {READ_ONLY_USER};\n\
             grant insert, select on {notes} to {READ_ONLY_USER};"
        ),
    )
    .await;
    let ro = ws.reads("ro").await;
    let path = ws.file("writes.csv");
    let error = export_query(
        &ro.session,
        &format!("select spelaion.{writes}() from dual"),
        &Safeguards::default(),
        false,
        &path,
        &csv(),
        &JobCancel::new(),
        &|_| {},
    )
    .await
    .expect_err("the write is refused");
    assert!(error.to_string().contains("ORA-28194"), "{error}");
    assert!(!path.exists(), "no file");
    assert!(!ws.file("writes.csv.part").exists(), "no part file");
    assert_eq!(
        value(&owner, &format!("select count(*) from {notes}")).await,
        "0"
    );
    let state = ro.session.connection().transaction_state().await;
    match (&*ro.session.health().borrow(), state) {
        (SessionHealth::Alive, Ok(spelaion_driver_api::TransactionState::Idle)) => {}
        (SessionHealth::Lost { .. }, _) => {}
        (health, state) => panic!("not ended by its state: {health:?}, {state:?}"),
    }
    ro.close().await;
    quietly(&owner, &format!("drop function {writes}")).await;
    quietly(&owner, &format!("drop table {notes}")).await;
    owner.close().await;
}
