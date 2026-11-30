//! Firebird through the core (SDB-319): scripts split by its dialect (`SET TERM`, `EXECUTE
//! BLOCK`), its tables read with OFFSET … FETCH, agents' reads in a read-only transaction the
//! core reads back, and a read-only connection.
//!
//! They need `SPELAION_TEST_FIREBIRD` (127.0.0.1:13150, `testing/docker`) and the plugin: until
//! SpelaionDB pins spelaiondb-plugin-firebird, a build of it on this machine
//! (`SPELAION_DEV_PLUGIN_FIREBIRD`). Without them the tests are skipped, which does not count as
//! tested.

use std::path::PathBuf;
use std::sync::Arc;

use futures_util::StreamExt;
use spelaion_config::{ConnectionId, Resolver, Source, SystemBackend, TrustStore, load};
use spelaion_core::{
    CoreEvent, Engines, OpenConnection, OpenOptions, ReadError, ReadLimits, ResultStore, TablePage,
    TransactionState, TunnelPool, open_connection, table_page_sql,
};
use spelaion_driver_api::Secret;
use spelaion_ssh::KnownHosts;

const DATABASE: &str = "/var/lib/firebird/data/spelaion.fdb";

fn server() -> Option<(String, u16)> {
    let Ok(addr) = std::env::var("SPELAION_TEST_FIREBIRD") else {
        eprintln!("SPELAION_TEST_FIREBIRD not set: test skipped");
        return None;
    };
    if std::env::var_os("SPELAION_DEV_PLUGIN_FIREBIRD").is_none() {
        eprintln!(
            "SPELAION_DEV_PLUGIN_FIREBIRD not set: the plugin is not pinned yet, test skipped"
        );
        return None;
    }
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

    async fn open(&self, id: &str) -> OpenConnection {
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
        let options = OpenOptions {
            tunnels: Arc::new(TunnelPool::new()),
            known_hosts: KnownHosts {
                team_files: Vec::new(),
                user_file: None,
                app_file: self.base.join("user/known_hosts"),
            },
            interaction: Arc::new(NoHosts),
            password: Some(Secret::new("spelaion")),
            read_only_session: false,
        };
        open_connection(
            resolved,
            &Engines::builtin(),
            options,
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

struct NoHosts;

#[async_trait::async_trait]
impl spelaion_ssh::Interaction for NoHosts {
    async fn confirm_unknown_host(&self, _host: &spelaion_ssh::HostInfo) -> bool {
        false
    }
    async fn ask_secret(&self, _request: &spelaion_ssh::SecretRequest) -> Option<Secret> {
        None
    }
}

fn connection((host, port): &(String, u16), read_only: bool) -> String {
    format!(
        "schema_version = 1\nengine = \"firebird\"\nhost = \"{host}\"\nport = {port}\nuser = \"spelaion\"\npassword = {{ secret = \"prompt\" }}\ndatabase = \"{DATABASE}\"\nread_only = {read_only}\n\n[tls]\nmode = \"disable\"\n"
    )
}

/// What a script run as the editor runs it gave: the first value of its last result, and the
/// first failure.
async fn run(open: &OpenConnection, sql: &str) -> (Option<String>, Option<String>) {
    let mut events = open.session.run_script(sql);
    let mut last = None;
    let mut failure = None;
    while let Some(event) = events.next().await {
        match event {
            CoreEvent::ResultStarted { result, .. } => last = Some(result),
            CoreEvent::StatementFailed { error, .. } if failure.is_none() => {
                failure = Some(error.message)
            }
            _ => {}
        }
    }
    let value = last.and_then(|id| {
        let stored = open.session.results().get(id)?;
        let cell = stored.read().unwrap().value_at(0, 0)?;
        Some(cell.to_string())
    });
    (value, failure)
}

async fn value(open: &OpenConnection, sql: &str) -> String {
    match run(open, sql).await {
        (Some(value), None) => value,
        (_, failure) => panic!("{sql}: {failure:?}"),
    }
}

/// A script with `SET TERM` and an `EXECUTE BLOCK` whose body holds `;`s runs as written; the
/// table it filled is browsed with the core's page and preview.
#[tokio::test]
async fn firebird_runs_set_term_scripts_and_pages_its_tables() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(server) = server() else { return };
    let ws = Workspace::new("firebird-script");
    ws.write(".spelaion/connections/fb.toml", &connection(&server, false));
    let open = ws.open("fb").await;
    let table = format!("FB_{}", std::process::id());
    let script = format!(
        "RECREATE TABLE {table} (ID INTEGER NOT NULL PRIMARY KEY, NAME VARCHAR(10));\n\
         SET TERM ^ ;\n\
         EXECUTE BLOCK AS\n\
         DECLARE I INTEGER = 1;\n\
         BEGIN\n  WHILE (I <= 3) DO BEGIN INSERT INTO {table} VALUES (:I, 'a;b'); I = I + 1; END\nEND^\n\
         SET TERM ; ^\n\
         SELECT COUNT(*) FROM {table} WHERE NAME = 'a;b';"
    );
    assert_eq!(value(&open, &script).await, "3");

    let dialect = open.session.dialect();
    let page = table_page_sql(
        dialect.as_ref(),
        &TablePage {
            schema: "default".into(),
            name: table.clone(),
            filter: String::new(),
            order_by: "ID DESC".into(),
            limit: 2,
            offset: 1,
        },
    )
    .expect("a page");
    assert!(
        page.contains("OFFSET 1 ROWS FETCH NEXT 2 ROWS ONLY"),
        "{page}"
    );
    assert_eq!(value(&open, &page).await, "2");

    let objects = open
        .session
        .connection()
        .list_objects("default")
        .await
        .unwrap();
    assert!(objects.iter().any(|o| o.name == table));
    let _ = run(&open, &format!("DROP TABLE {table}")).await;
    open.close().await;
}

/// Agents read in `SET TRANSACTION READ ONLY`, read back and always rolled back; what such a
/// transaction would still let through (a sequence moving on) is refused before it is sent.
#[tokio::test]
async fn agents_read_firebird_in_a_read_only_transaction() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(server) = server() else { return };
    let ws = Workspace::new("firebird-agents");
    ws.write(".spelaion/connections/fb.toml", &connection(&server, false));
    let open = ws.open("fb").await;
    let sequence = format!("FB_SEQ_{}", std::process::id());
    let _ = run(&open, &format!("RECREATE SEQUENCE {sequence}")).await;
    let limits = ReadLimits::default();

    let read = open
        .session
        .run_read_only(
            "SELECT MON$READ_ONLY FROM MON$TRANSACTIONS WHERE MON$TRANSACTION_ID = CURRENT_TRANSACTION",
            &limits,
        )
        .await
        .expect("a read");
    assert_eq!(read.rows[0][0].to_string(), "1", "the read ran read-only");
    assert_eq!(
        open.session.connection().transaction_state().await.unwrap(),
        TransactionState::Idle,
        "and was rolled back"
    );

    for refused in [
        format!("SELECT GEN_ID({sequence}, 1) FROM RDB$DATABASE"),
        format!("SELECT NEXT VALUE FOR {sequence} FROM RDB$DATABASE"),
        "INSERT INTO RDB$ROLES (RDB$ROLE_NAME) VALUES ('X')".to_string(),
        "EXECUTE BLOCK AS BEGIN END".to_string(),
    ] {
        let result = open.session.run_read_only(&refused, &limits).await;
        assert!(
            matches!(result, Err(ReadError::Rejected(_))),
            "{refused}: {result:?}"
        );
    }
    // The sequence never moved.
    assert_eq!(
        value(
            &open,
            &format!("SELECT GEN_ID({sequence}, 0) FROM RDB$DATABASE")
        )
        .await,
        "0"
    );

    // What the barrier does not stop, kept here as evidence (SDB-319: accepted and documented
    // on 2026-11-30, in the form's safety note and the connections guide): a function that
    // moves a sequence, called from a SELECT, still moves it in a read-only transaction. Writes to tables do not get through, neither in an autonomous transaction
    // nor through `EXECUTE STATEMENT … ON EXTERNAL` (checked by hand on Firebird 5.0.3).
    let function = format!("FB_NEXT_{}", std::process::id());
    let _ = run(
        &open,
        &format!(
            "SET TERM ^ ;\nCREATE OR ALTER FUNCTION {function} RETURNS BIGINT AS BEGIN RETURN GEN_ID({sequence}, 1); END^\nSET TERM ; ^"
        ),
    )
    .await;
    let moved = open
        .session
        .run_read_only(&format!("SELECT {function}() FROM RDB$DATABASE"), &limits)
        .await
        .expect("a read the classifier cannot tell from one");
    assert_eq!(moved.rows[0][0].to_string(), "1");
    let _ = run(&open, &format!("DROP FUNCTION {function}")).await;
    let _ = run(&open, &format!("DROP SEQUENCE {sequence}")).await;
    open.close().await;
}

/// A read-only connection opens only once the server says its transactions are read-only,
/// and a write never reaches it.
#[tokio::test]
async fn a_read_only_firebird_connection_is_read_back_and_refuses_writes() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(server) = server() else { return };
    let ws = Workspace::new("firebird-read-only");
    ws.write(".spelaion/connections/fb.toml", &connection(&server, true));
    let open = ws.open("fb").await;
    assert!(open.session.is_read_only());
    assert_eq!(
        value(
            &open,
            "SELECT MON$READ_ONLY FROM MON$TRANSACTIONS WHERE MON$TRANSACTION_ID = CURRENT_TRANSACTION"
        )
        .await,
        "1"
    );
    for write in [
        "CREATE TABLE FB_NEVER (ID INTEGER)",
        "SET TRANSACTION READ WRITE",
    ] {
        let (_, failure) = run(&open, write).await;
        assert!(failure.is_some(), "{write} ran");
    }
    open.close().await;
}
