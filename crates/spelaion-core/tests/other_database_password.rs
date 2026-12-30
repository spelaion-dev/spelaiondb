//! The password typed for a connection that opens several databases (ADR-074, ADR-094) goes
//! only to the login it was typed for (SDB-853). A session on another database goes back to the
//! connection's own as its saved file says now, which may be another login since an edit. No
//! server is needed: the driver is the test's own and keeps what it was given.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use spelaion_config::{
    Config, ConnectionId, Engine, ResolvedConnection, Resolver, Source, SystemBackend, TrustStore,
    load,
};
use spelaion_core::{
    Configuration, Engines, OpenConnection, OpenOptions, OtherDatabaseError, ResultStore,
    TunnelPool, change_session_database, open_connection, open_other_database,
};
use spelaion_driver_api::{
    CancelHandle, Capabilities, ConnectParams, Connection, Driver, DriverError, EventStream,
    ExecOptions, ObjectInfo, SchemaInfo, Secret, TableInfo,
};
use spelaion_driver_sqlite::SqliteDriver;
use spelaion_ssh::{KnownHosts, NonInteractive};

const TYPED: &str = "typed-for-db.internal";

/// `host:port user password database` of every login, as the server would see it.
type Logins = Arc<Mutex<Vec<String>>>;

/// A server of the engine that lets everyone in and lists the same databases.
struct Recorder(Engine, Logins);

#[async_trait::async_trait]
impl Driver for Recorder {
    fn engine(&self) -> &str {
        self.0.as_str()
    }

    async fn connect(&self, params: &ConnectParams) -> Result<Box<dyn Connection>, DriverError> {
        self.1.lock().unwrap().push(format!(
            "{}:{} {} {} {}",
            params.host,
            params.port,
            params.user,
            params.password.as_ref().map_or("-", |p| p.expose()),
            params.database
        ));
        let memory = ConnectParams {
            database: ":memory:".into(),
            ..params.clone()
        };
        Ok(Box::new(Listing(
            SqliteDriver::default().connect(&memory).await?,
        )))
    }
}

struct Listing(Box<dyn Connection>);

#[async_trait::async_trait]
impl Connection for Listing {
    fn capabilities(&self) -> &Capabilities {
        self.0.capabilities()
    }
    async fn execute(&self, sql: &str, opts: &ExecOptions) -> Result<EventStream, DriverError> {
        let sql = match sql {
            "select version()" => "select 'PostgreSQL 17.2 on x86_64-pc-linux-gnu'",
            sql => sql,
        };
        self.0.execute(sql, opts).await
    }
    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        self.0.cancel_handle()
    }
    async fn server_version(&self) -> Result<String, DriverError> {
        Ok("PostgreSQL 17.2".into())
    }
    async fn list_databases(&self) -> Result<Vec<String>, DriverError> {
        Ok(vec!["app".into(), "billing".into(), "reports".into()])
    }
    async fn list_schemas(&self) -> Result<Vec<SchemaInfo>, DriverError> {
        self.0.list_schemas().await
    }
    async fn list_objects(&self, schema: &str) -> Result<Vec<ObjectInfo>, DriverError> {
        self.0.list_objects(schema).await
    }
    async fn describe_table(&self, schema: &str, name: &str) -> Result<TableInfo, DriverError> {
        self.0.describe_table(schema, name).await
    }
}

/// A personal folder with one connection, `pg`, and the network profiles it may use.
struct Folder {
    base: PathBuf,
    engines: Engines,
    logins: Logins,
}

impl Folder {
    fn new(name: &str, engine: Engine) -> Self {
        let base = std::env::temp_dir().join(format!(
            "spelaion-other-db-password-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("connections")).unwrap();
        std::fs::create_dir_all(base.join("tunnels")).unwrap();
        let hop = |host: &str| {
            format!("[[hops]]\nhost = \"{host}\"\nuser = \"ops\"\nauth = [\"agent\"]\n")
        };
        let proxy =
            |host: &str| format!("[proxy]\ntype = \"socks5\"\nhost = \"{host}\"\nport = 1080\n");
        for (name, profile) in [
            ("jump", hop("jump.internal")),
            ("other-jump", hop("jump.example")),
            ("proxy", proxy("proxy.internal")),
            ("other-proxy", proxy("proxy.example")),
        ] {
            std::fs::write(
                base.join(format!("tunnels/{name}.toml")),
                format!("schema_version = 1\n{profile}"),
            )
            .unwrap();
        }
        let logins = Logins::default();
        let engines = Engines::builtin().with_driver(Arc::new(Recorder(engine, logins.clone())));
        Self {
            base,
            engines,
            logins,
        }
    }

    /// Saves the connection's file and reads the folder again.
    fn save(&self, connection: &str) -> Config {
        std::fs::write(self.base.join("connections/pg.toml"), connection).unwrap();
        let config = load(None, &self.base);
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        config
    }

    fn trust(&self) -> TrustStore {
        TrustStore::load(&self.base).unwrap()
    }

    fn resolve(&self, config: &Config) -> ResolvedConnection {
        let id = ConnectionId {
            source: Source::User,
            path: "pg".into(),
        };
        Resolver::new(config, &self.trust(), &SystemBackend)
            .resolve(&id)
            .expect("resolving")
    }

    /// The options of a new session of the tab: the password typed for it goes with them.
    fn options(&self) -> OpenOptions {
        OpenOptions {
            tunnels: Arc::new(TunnelPool::new()),
            known_hosts: KnownHosts {
                team_files: Vec::new(),
                user_file: None,
                app_file: self.base.join("known_hosts"),
            },
            interaction: Arc::new(NonInteractive),
            password: Some(Secret::new(TYPED)),
            read_only_session: false,
        }
    }

    /// The connection's own session, as `connection` says it, with the password typed for it.
    /// Its route is only noted: the test has no bastion nor proxy to go through.
    async fn open(&self, connection: &str) -> OpenConnection {
        let resolved = self.resolve(&self.save(connection));
        let direct = ResolvedConnection {
            tunnel: None,
            ..resolved.clone()
        };
        let results = Arc::new(ResultStore::new());
        let mut open = open_connection(direct, &self.engines, self.options(), results)
            .await
            .unwrap_or_else(|e| panic!("opening: {e}"));
        open.resolved = resolved;
        open
    }

    async fn change(
        &self,
        tab: &OpenConnection,
        database: &str,
        config: &Config,
    ) -> Result<OpenConnection, OtherDatabaseError> {
        let trust = self.trust();
        change_session_database(
            tab,
            database,
            &Configuration {
                config,
                trust: &trust,
                backend: &SystemBackend,
            },
            &self.engines,
            self.options(),
            Arc::new(ResultStore::new()),
        )
        .await
    }

    /// The logins since the last time it was asked.
    fn logins(&self) -> Vec<String> {
        std::mem::take(&mut self.logins.lock().unwrap())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn file(engine: Engine) -> String {
    format!(
        "schema_version = 1\nengine = \"{}\"\nhost = \"db.internal\"\nport = 5000\ndatabase = \"app\"\ndatabases = [\"billing\", \"reports\"]\nuser = \"ann\"\npassword = {{ secret = \"prompt\" }}\n",
        engine.as_str()
    )
}

#[tokio::test]
async fn going_back_to_its_own_database_takes_the_typed_password_only_to_the_same_login() {
    let _turn = crate::serial::file_turn(module_path!());
    for engine in [Engine::Postgres, Engine::Sqlserver] {
        let folder = Folder::new(engine.as_str(), engine);
        let base = file(engine);
        let jump = format!("{base}tunnel = \"jump\"\n");
        let proxy = format!("{base}tunnel = \"proxy\"\n");
        for (what, before, after) in [
            ("server", &base, base.replace("db.internal", "db.example")),
            ("port", &base, base.replace("5000", "5001")),
            ("user", &base, base.replace("\"ann\"", "\"root\"")),
            ("a hop added", &base, jump.clone()),
            ("hop", &jump, jump.replace("\"jump\"", "\"other-jump\"")),
            ("the hop removed", &jump, base.clone()),
            ("a proxy added", &base, proxy.clone()),
            (
                "proxy",
                &proxy,
                proxy.replace("\"proxy\"", "\"other-proxy\""),
            ),
        ] {
            let mut tab = folder.open(before).await;
            tab.resolved.params.database = "billing".into();
            let edited = folder.save(&after);
            folder.logins();
            let changed = folder.change(&tab, "app", &edited).await;
            // Not even a login that then failed.
            assert_eq!(folder.logins(), Vec::<String>::new(), "{engine:?}, {what}");
            match changed {
                Err(OtherDatabaseError::PasswordNeeded) => {}
                Err(other) => panic!("{engine:?}, {what}: {other}"),
                Ok(_) => panic!("{engine:?}, {what}: it opened"),
            }
            tab.close().await;
        }
    }
}

#[tokio::test]
async fn an_edit_of_anything_else_keeps_the_typed_password_and_opens_as_the_file_says() {
    let _turn = crate::serial::file_turn(module_path!());
    let folder = Folder::new("same-login", Engine::Postgres);
    let base = file(Engine::Postgres);
    let own = folder.open(&base).await;
    let config = folder.save(&base);
    let tab = folder
        .change(&own, "billing", &config)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let edited = folder.save(&format!("{base}statement_timeout = 9\n"));
    let back = folder
        .change(&tab, "app", &edited)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        back.resolved.statement_timeout,
        Some(std::time::Duration::from_secs(9)),
        "as the saved file says"
    );
    assert_eq!(
        folder.logins(),
        ["app", "billing", "app"]
            .map(|database| format!("db.internal:5000 ann {TYPED} {database}"))
    );

    // A password that no longer has to be typed is the file's, never the typed one: neither
    // there nor in the databases the tab goes to next, though the tab still holds what was typed.
    let elsewhere = base.replace("db.internal", "db.example");
    let from_env = folder.save(&elsewhere.replace("\"prompt\"", "\"env:CARGO_PKG_NAME\""));
    let own = folder
        .change(&tab, "app", &from_env)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let tab = folder
        .change(&own, "billing", &from_env)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let package = std::env::var("CARGO_PKG_NAME").unwrap();
    assert_eq!(
        folder.logins(),
        ["app", "billing"].map(|database| format!("db.example:5000 ann {package} {database}"))
    );
    // And one that has to be typed now was not typed for the session that never asked.
    let asks = folder.save(&elsewhere);
    assert!(matches!(
        folder.change(&tab, "app", &asks).await,
        Err(OtherDatabaseError::PasswordNeeded)
    ));
    assert_eq!(folder.logins(), Vec::<String>::new());
}

/// The other two ways of `open_other_database`: the database the session is on, and one its file
/// names. Both open what the session was opened from, whatever the file says since; and the
/// explorer's, which asks from the connection's own session.
#[tokio::test]
async fn every_other_change_of_database_stays_on_the_login_the_password_was_typed_for() {
    let _turn = crate::serial::file_turn(module_path!());
    let folder = Folder::new("other-ways", Engine::Postgres);
    let base = file(Engine::Postgres);
    let own = folder.open(&base).await;
    let edited = folder.save(
        &base
            .replace("db.internal", "db.example")
            .replace("\"app\"", "\"ledger\""),
    );
    folder.logins();
    for database in ["app", "billing"] {
        folder
            .change(&own, database, &edited)
            .await
            .unwrap_or_else(|e| panic!("{database}: {e}"));
        assert_eq!(
            folder.logins(),
            [format!("db.internal:5000 ann {TYPED} {database}")]
        );
    }
    let trust = folder.trust();
    let refused = open_other_database(
        &own,
        "ledger",
        &Configuration {
            config: &edited,
            trust: &trust,
            backend: &SystemBackend,
        },
        &folder.engines,
        folder.options(),
        Arc::new(ResultStore::new()),
    )
    .await;
    assert!(matches!(refused, Err(OtherDatabaseError::PasswordNeeded)));
    assert_eq!(folder.logins(), Vec::<String>::new());
}
