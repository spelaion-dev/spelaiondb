//! Another database of a SQL Server connection (ADR-094, extending ADR-074), against the real
//! SQL Server of `testing/docker`: the databases a connection opens, a session on one of them
//! logged into it through the connection's own tunnel, the read-only barrier there, and every
//! refusal tried from the outside. Needs `SPELAION_TEST_MSSQL`, and `SPELAION_TEST_SSH` for the
//! tunnel; without them the tests are skipped, which does not count as tested. The two
//! databases are created by the test.

use crate::engines;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::StreamExt;
use spelaion_config::{Config, ConnectionId, Resolver, Source, SystemBackend, TrustStore, load};
use spelaion_core::{
    Configuration, ConnectionDatabases, CoreEvent, Engines, OpenConnection, OpenError, OpenOptions,
    OtherDatabaseError, ResultStore, Session, SetupError, TunnelPool, change_session_database,
    connection_databases, database_owner, open_connection, open_other_database,
    opens_databases_as_sessions,
};
use spelaion_driver_api::{ConnectParams, Driver, Secret, TlsMode, Value};
use spelaion_ssh::{HostInfo, Interaction, KnownHosts, SecretRequest};

/// This file's databases, apart from every other test's.
const SALES: &str = "core_mssql_other_sales";
const REPORTS: &str = "core_mssql_other_reports";
const OWNED: &str = "core_mssql_other_owned";
const PASSWORD: &str = "Spelaion-test-1";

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

/// A trusted repository of connection files, its configuration and its tunnels.
struct Workspace {
    base: PathBuf,
    tunnels: Arc<TunnelPool>,
    config: Config,
    trust: TrustStore,
}

impl Workspace {
    fn new(name: &str, files: &[(&str, String)]) -> Self {
        let base = std::env::temp_dir().join(format!(
            "spelaion-mssql-other-db-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("repo/.spelaion")).unwrap();
        std::fs::create_dir_all(base.join("user")).unwrap();
        for (relative, content) in files {
            let path = base.join("repo/.spelaion").join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let config = load(Some(&base.join("repo")), &base.join("user"));
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        // Trusted as the test wrote it (ADR-022 pins its content).
        let mut trust = TrustStore::load(&base.join("user")).unwrap();
        trust.trust(&config).unwrap();
        Self {
            base,
            tunnels: Arc::new(TunnelPool::new()),
            config,
            trust,
        }
    }

    fn options(&self) -> OpenOptions {
        OpenOptions {
            tunnels: self.tunnels.clone(),
            known_hosts: KnownHosts {
                team_files: Vec::new(),
                user_file: None,
                app_file: self.base.join("user/known_hosts"),
            },
            interaction: Arc::new(AcceptHosts),
            password: None,
            read_only_session: false,
        }
    }

    fn configuration(&self) -> Configuration<'_> {
        Configuration {
            config: &self.config,
            open: &[],
            trust: &self.trust,
            backend: &SystemBackend,
        }
    }

    async fn try_open(&self, id: &str) -> Result<OpenConnection, OpenError> {
        let id = ConnectionId {
            source: Source::Workspace,
            path: id.into(),
        };
        let resolved = Resolver::new(&self.config, &self.trust, &SystemBackend)
            .resolve(&id)
            .expect("resolving");
        open_connection(
            resolved,
            &Engines::builtin(),
            self.options(),
            Arc::new(ResultStore::new()),
        )
        .await
    }

    async fn open(&self, id: &str) -> OpenConnection {
        self.try_open(id)
            .await
            .unwrap_or_else(|e| panic!("opening {id}: {e}"))
    }

    /// A tab's change of database, from the session `current`.
    async fn change(
        &self,
        current: &OpenConnection,
        database: &str,
    ) -> Result<OpenConnection, OtherDatabaseError> {
        change_session_database(
            current,
            database,
            &self.configuration(),
            &Engines::builtin(),
            self.options(),
            Arc::new(ResultStore::new()),
        )
        .await
    }

    async fn other(
        &self,
        own: &OpenConnection,
        database: &str,
    ) -> Result<OpenConnection, OtherDatabaseError> {
        open_other_database(
            own,
            database,
            &self.configuration(),
            &Engines::builtin(),
            self.options(),
            Arc::new(ResultStore::new()),
        )
        .await
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn keys() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testing/docker/keys")
}

/// Path as a TOML literal (single quotes: no escapes, works for Windows paths).
fn toml_path(path: &Path) -> String {
    format!("'{}'", path.display())
}

fn server(var: &str) -> Option<(String, u16)> {
    let Ok(addr) = std::env::var(var) else {
        eprintln!("{var} not set: test skipped");
        return None;
    };
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    Some((host.to_string(), port.parse().expect("port")))
}

/// The first column of the first row of `sql`, or the server's refusal.
async fn value(session: &Session, sql: &str) -> Result<String, String> {
    let events: Vec<CoreEvent> = session.run_script(sql).collect().await;
    if let Some(CoreEvent::StatementFailed { error, .. }) = events
        .iter()
        .find(|e| matches!(e, CoreEvent::StatementFailed { .. }))
    {
        return Err(error.message.clone());
    }
    let result = events
        .iter()
        .rev()
        .find_map(|e| match e {
            CoreEvent::ResultStarted { result, .. } => Some(*result),
            _ => None,
        })
        .ok_or("no result")?;
    let stored = session.results().get(result).unwrap();
    let stored = stored.read().unwrap();
    let batch = &stored.window(0, 1)[0];
    let logical = stored.schema().columns[0].logical;
    Ok(Value::from_array(batch.column(0).as_ref(), 0, logical)
        .unwrap()
        .to_string())
}

/// Runs a script on `session`, failing on any error.
async fn run_on(session: &Session, script: &str) {
    let events: Vec<CoreEvent> = session.run_script(script).collect().await;
    for event in &events {
        if let CoreEvent::StatementFailed { error, .. } = event {
            panic!("{script}: {}", error.message)
        }
    }
}

/// A session as `sa` on `database`, straight to the server.
async fn admin(host: &str, port: u16, database: &str) -> Session {
    let driver = engines::sqlserver();
    let conn = driver
        .connect(&ConnectParams {
            host: host.into(),
            port,
            user: "sa".into(),
            password: Some(Secret::new(PASSWORD)),
            database: database.into(),
            tls: TlsMode::Require,
            ..Default::default()
        })
        .await
        .expect("connecting as sa");
    Session::new(
        conn,
        spelaion_dialect::for_engine(driver.engine()).expect("a dialect"),
        Arc::new(ResultStore::new()),
    )
}

/// The test's databases, each with a table that says which one it is, made once for the file's
/// tests (which run together).
async fn prepare(host: &str, port: u16) {
    static PREPARED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    PREPARED.get_or_init(|| make(host, port)).await;
}

async fn make(host: &str, port: u16) {
    let master = admin(host, port, "master").await;
    for database in [SALES, REPORTS, OWNED] {
        run_on(
            &master,
            &format!("IF DB_ID(N'{database}') IS NULL CREATE DATABASE [{database}]"),
        )
        .await;
        let session = admin(host, port, database).await;
        run_on(
            &session,
            &format!(
                "IF OBJECT_ID(N'dbo.core_mssql_marker') IS NULL CREATE TABLE dbo.core_mssql_marker (name nvarchar(128));
                 DELETE FROM dbo.core_mssql_marker;
                 INSERT INTO dbo.core_mssql_marker VALUES (N'{database}')"
            ),
        )
        .await;
    }
}

/// What `connection_databases` answers, as names.
async fn opened(own: &OpenConnection) -> Vec<String> {
    match connection_databases(own).await {
        ConnectionDatabases::Several(names) => names,
        other => panic!("not several databases: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sqlserver_other_database_opens_through_the_connections_tunnel_as_that_connection() {
    let _turn = crate::serial::file_turn(module_path!());
    let (Some((host, port)), Some((ssh_host, ssh_port))) =
        (server("SPELAION_TEST_MSSQL"), server("SPELAION_TEST_SSH"))
    else {
        return;
    };
    prepare(&host, port).await;
    let identity = toml_path(&keys().join("id_ed25519"));
    let tunnel = format!(
        "schema_version = 1\n\n[[hops]]\nhost = \"{ssh_host}\"\nport = {ssh_port}\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n\n[[hops]]\nhost = \"bastion2\"\nuser = \"spelaion\"\nauth = [\"key\"]\nidentity_file = {identity}\n"
    );
    // Read-only, landing in `master` as Pablo's login did, with a list of the others it opens.
    // `owned` is another connection, same login, whose database is one of them.
    let connection = |database: &str, extra: &str| {
        format!(
            "schema_version = 1\nengine = \"sqlserver\"\nhost = \"sqlserver\"\nport = 1433\ndatabase = \"{database}\"\nuser = \"sa\"\npassword = {{ secret = \"cmd:echo {PASSWORD}\" }}\ntunnel = \"bastions\"\n{extra}\n[tls]\nmode = \"require\"\n"
        )
    };
    let ws = Workspace::new(
        "tunnel",
        &[
            ("tunnels/bastions.toml", tunnel),
            (
                "connections/certs.toml",
                connection(
                    "master",
                    &format!("read_only = true\ndatabases = [\"{SALES}\", \"{OWNED}\"]\n"),
                ),
            ),
            ("connections/owned.toml", connection(OWNED, "")),
        ],
    );
    let own = ws.open("certs").await;
    // Its tabs never change database with `USE` (the desktop's `select_database` refuses).
    assert!(opens_databases_as_sessions(&own.resolved));
    // Its own first, then what the file names, in the server's order.
    assert_eq!(opened(&own).await, ["master", OWNED, SALES]);
    let owner = database_owner(&own, OWNED, &ws.configuration()).map(|(_, name)| name);
    assert!(
        owner.is_some_and(|n| n.contains("owned")),
        "{OWNED} belongs to `owned`"
    );
    assert_eq!(database_owner(&own, SALES, &ws.configuration()), None);

    // A session logged into sales: no USE, the login's database.
    let sales = ws.other(&own, SALES).await.expect("opening sales");
    assert_eq!(
        value(&sales.session, "select db_name()").await.unwrap(),
        SALES
    );
    assert_eq!(
        value(&sales.session, "select name from dbo.core_mssql_marker")
            .await
            .unwrap(),
        SALES
    );
    assert_eq!(
        ws.tunnels.active().await,
        1,
        "the other database goes through the connection's own tunnel"
    );
    // SQL Server's barrier holds there, as on every session of a read-only connection.
    for write in [
        "create table dbo.core_mssql_written (id int)",
        "insert into dbo.core_mssql_marker values (N'written')",
        "delete from dbo.core_mssql_marker",
    ] {
        assert!(
            value(&sales.session, write).await.is_err(),
            "a read-only connection stays read-only in another database: {write}"
        );
    }
    assert_eq!(
        value(&sales.session, "select count(*) from dbo.core_mssql_marker")
            .await
            .unwrap(),
        "1"
    );

    // SQL Server's names are matched without regard to case (ADR-094 point 2); the session
    // logs into the name as the server lists it.
    let upper = ws
        .other(&own, &SALES.to_uppercase())
        .await
        .expect("the same database in another case");
    assert_eq!(
        value(&upper.session, "select db_name()").await.unwrap(),
        SALES
    );
    upper.close().await;

    // Trying to get around the list: a database it does not name, one that has a connection
    // of its own (in any case).
    assert!(matches!(
        ws.other(&own, REPORTS).await,
        Err(OtherDatabaseError::NotNamed { .. })
    ));
    for name in [OWNED.to_string(), OWNED.to_uppercase()] {
        match ws.other(&own, &name).await {
            Err(OtherDatabaseError::HasOwnConnection { name, .. }) => {
                assert!(name.contains("owned"), "the connection to use: {name}")
            }
            other => panic!(
                "{OWNED} opens only as its own connection: {:?}",
                other.err()
            ),
        }
    }
    // A tab on sales goes back to the connection's own, and to sales again.
    let back = ws.change(&sales, "master").await.expect("back to its own");
    assert_eq!(
        value(&back.session, "select db_name()").await.unwrap(),
        "master"
    );
    let forth = ws.change(&back, SALES).await.expect("to sales again");
    assert_eq!(
        value(&forth.session, "select db_name()").await.unwrap(),
        SALES
    );
    back.close().await;
    forth.close().await;

    for open in [sales, own] {
        open.close().await;
    }
    assert_eq!(ws.tunnels.active().await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn sqlserver_all_databases_are_what_the_server_lists_and_setup_cannot_move_a_session() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some((host, port)) = server("SPELAION_TEST_MSSQL") else {
        return;
    };
    prepare(&host, port).await;
    let file = |database: &str, extra: &str| {
        format!(
            "schema_version = 1\nengine = \"sqlserver\"\nhost = \"{host}\"\nport = {port}\ndatabase = \"{database}\"\nuser = \"sa\"\npassword = {{ secret = \"cmd:echo {PASSWORD}\" }}\n{extra}\n[tls]\nmode = \"require\"\n"
        )
    };
    let ws = Workspace::new(
        "all",
        &[
            (
                "connections/all.toml",
                file(SALES, "all_databases = true\n"),
            ),
            ("connections/plain.toml", file(SALES, "")),
            (
                "connections/moved.toml",
                file(
                    SALES,
                    &format!(
                        "databases = [\"{REPORTS}\"]\n\n[session]\nsetup = \"USE [master]\"\n"
                    ),
                ),
            ),
            (
                "connections/moved-dynamically.toml",
                file(
                    SALES,
                    "all_databases = true\n\n[session]\nsetup = \"EXEC (N'USE [master]')\"\n",
                ),
            ),
            (
                "connections/kept.toml",
                file(
                    SALES,
                    "all_databases = true\n\n[session]\nsetup = \"SET LANGUAGE us_english\"\n",
                ),
            ),
            (
                "connections/plain-use.toml",
                file(SALES, "\n[session]\nsetup = \"USE [master]\"\n"),
            ),
        ],
    );
    let all = ws.open("all").await;
    let names = opened(&all).await;
    assert_eq!(names[0], SALES, "its own first");
    for name in [REPORTS, OWNED, "master"] {
        assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
    }
    let reports = ws.other(&all, REPORTS).await.expect("opening reports");
    assert_eq!(
        value(&reports.session, "select name from dbo.core_mssql_marker")
            .await
            .unwrap(),
        REPORTS
    );
    // Not one the server lists for this login, even under `all_databases`.
    assert!(matches!(
        ws.other(&all, "core_mssql_other_missing").await,
        Err(OtherDatabaseError::NotListed { .. })
    ));
    // `USE` typed by the user still runs, as the server allows (ADR-094 point 4).
    run_on(&reports.session, &format!("USE [{OWNED}]")).await;
    assert_eq!(
        value(&reports.session, "select db_name()").await.unwrap(),
        OWNED
    );
    reports.close().await;
    all.close().await;

    // A connection that opens only its own database keeps its picker's list and its `USE`:
    // nothing opens under it (ADR-094 point 2).
    let plain = ws.open("plain").await;
    assert!(!opens_databases_as_sessions(&plain.resolved));
    assert!(matches!(
        connection_databases(&plain).await,
        ConnectionDatabases::Own(_)
    ));
    assert!(matches!(
        ws.other(&plain, REPORTS).await,
        Err(OtherDatabaseError::NoneNamed)
    ));
    plain.close().await;

    // A setup that moves a session of a connection with several databases fails it (ADR-094
    // point 4).
    match ws.try_open("moved").await {
        Err(OpenError::Setup(SetupError::MovedDatabase { expected, found })) => {
            assert_eq!((expected.as_str(), found.as_str()), (SALES, "master"));
        }
        Ok(open) => {
            open.close().await;
            panic!("a setup that moved the session was accepted")
        }
        Err(other) => panic!("{other}"),
    }
    // A `USE` in dynamic SQL lasts only for that batch: the session stays where it logged in,
    // which is what the check asks the server.
    let dynamic = ws.open("moved-dynamically").await;
    assert_eq!(
        value(&dynamic.session, "select db_name()").await.unwrap(),
        SALES
    );
    dynamic.close().await;
    // A setup that does not move it is fine; one on a connection with no other databases keeps
    // working as before.
    ws.open("kept").await.close().await;
    let plain_use = ws.open("plain-use").await;
    assert_eq!(
        value(&plain_use.session, "select db_name()").await.unwrap(),
        "master"
    );
    plain_use.close().await;
}
