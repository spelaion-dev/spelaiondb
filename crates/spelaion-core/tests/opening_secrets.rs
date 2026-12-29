//! What a server, a proxy or kubectl answers while a connection opens, or as its tunnel goes
//! down, may repeat the secrets it was given: none may reach who reads the error, whatever its
//! form (SDB-810). The connection test's own are in `conn_test.rs`. No server is needed: the
//! proxy and the database are the test's own.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use russh::keys::PrivateKey;
use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::server::{self, Auth, ChannelOpenHandle, Msg};
use russh::{Channel, ChannelOpenFailure, Disconnect};
use spelaion_config::{
    ConnectionId, Engine, ResolvedConnection, Resolver, Source, SystemBackend, TrustStore, load,
};
use spelaion_core::{
    ConnectionDatabases, Engines, OpenConnection, OpenError, OpenOptions, ResultStore,
    RouteAddresses, RouteOptions, TunnelPool, connection_databases, open_connection, open_route,
    test_tunnel,
};
use spelaion_driver_api::{
    CancelHandle, Capabilities, ConnectParams, Connection, Driver, DriverError, EventStream,
    ExecOptions, NameFilter, ObjectInfo, SchemaInfo, Secret, TableInfo,
};
use spelaion_driver_sqlite::SqliteDriver;
use spelaion_ssh::{HostInfo, Interaction, KnownHosts, SecretRequest};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

/// What nobody may read: the database's password, a quoted one, a URL's, a token's, a header's.
const NOISE: &str = "refused by node.example: db-secret-5678 password=\"kv secret 9\" http://bob:url-secret-0@proxy.example:3128/ token=tok-secret-7 Authorization: Bearer header-secret-3";
const SECRETS: [&str; 5] = [
    "db-secret",
    "secret 9",
    "url-secret-0",
    "tok-secret-7",
    "header-secret-3",
];

/// Trusts every host and answers every question the same.
struct Answers(&'static str);

#[async_trait::async_trait]
impl Interaction for Answers {
    async fn confirm_unknown_host(&self, _host: &HostInfo) -> bool {
        true
    }

    async fn ask_secret(&self, _request: &SecretRequest) -> Option<Secret> {
        Some(Secret::new(self.0))
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str, connection: &str, tunnel: &str) -> Self {
        let base = std::env::temp_dir().join(format!(
            "spelaion-opening-secrets-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        for folder in [
            "repo/.spelaion/connections",
            "repo/.spelaion/tunnels",
            "user",
        ] {
            std::fs::create_dir_all(base.join(folder)).unwrap();
        }
        let folder = Self(base);
        let connection = connection
            .replace(
                "KUBECTL",
                &literal(Path::new(env!("CARGO_BIN_EXE_spelaion-test-fake-kubectl"))),
            )
            .replace("KUBECONFIG", &literal(&folder.0.join("kubeconfig")));
        let repository = folder.0.join("repo/.spelaion");
        std::fs::write(
            repository.join("connections/db.toml"),
            format!("schema_version = 1\n{connection}"),
        )
        .unwrap();
        if !tunnel.is_empty() {
            std::fs::write(
                repository.join("tunnels/way.toml"),
                format!("schema_version = 1\n{tunnel}"),
            )
            .unwrap();
        }
        std::fs::write(folder.0.join("answer"), NOISE).unwrap();
        folder
    }

    fn resolve(&self) -> ResolvedConnection {
        let config = load(Some(&self.0.join("repo")), &self.0.join("user"));
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let mut trust = TrustStore::load(&self.0.join("user")).unwrap();
        trust.trust(&config).unwrap();
        let id = ConnectionId {
            source: Source::Workspace,
            path: "db".into(),
        };
        Resolver::new(&config, &trust, &SystemBackend)
            .resolve(&id)
            .expect("resolving")
    }

    fn known_hosts(&self) -> KnownHosts {
        KnownHosts {
            team_files: Vec::new(),
            user_file: None,
            app_file: self.0.join("user/known_hosts"),
        }
    }

    async fn open(
        &self,
        engines: &Engines,
        tunnels: &Arc<TunnelPool>,
        dialogs: &'static str,
        password: Option<&str>,
    ) -> Result<OpenConnection, OpenError> {
        let options = OpenOptions {
            tunnels: tunnels.clone(),
            known_hosts: self.known_hosts(),
            interaction: Arc::new(Answers(dialogs)),
            password: password.map(Secret::new),
            read_only_session: false,
        };
        let results = Arc::new(ResultStore::new());
        open_connection(self.resolve(), engines, options, results).await
    }

    async fn error(
        &self,
        engines: &Engines,
        dialogs: &'static str,
        password: Option<&str>,
    ) -> OpenError {
        let tunnels = Arc::new(TunnelPool::new());
        match self.open(engines, &tunnels, dialogs, password).await {
            Ok(_) => panic!("it opened"),
            Err(error) => error,
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn literal(path: &Path) -> String {
    format!("'{}'", path.display())
}

/// `error` says `expected`, which proves that the answer reached it, and holds none of `secrets`
/// in any of its forms: what is logged and told to agents, what the person sees, its fields.
fn assert_hidden(error: &OpenError, expected: &str, secrets: &[&str]) {
    for text in [error.to_string(), error.shown(), format!("{error:?}")] {
        assert!(text.contains(expected), "{text}");
        for secret in secrets {
            assert!(!text.contains(secret), "{secret}: {text}");
        }
    }
}

/// A database behind kubectl: `port` of the resource.
fn behind_kubectl(port: u16) -> String {
    format!(
        "engine = \"postgres\"\nport = {port}\ndatabase = \"app\"\nuser = \"app\"\npassword = {{ secret = \"cmd:echo db-secret-5678\" }}\n[kubernetes]\nresource = \"svc/db\"\nkubectl = KUBECTL\nkubeconfig = KUBECONFIG\n"
    )
}

/// A SQLite file on a server that is reached through the HTTP proxy at `port`.
const REMOTE_FILE: &str = "engine = \"sqlite\"\ndatabase = \"/srv/app.db\"\ntunnel = \"way\"\n";

fn through_proxy(port: u16, password: &str) -> String {
    format!(
        "[proxy]\ntype = \"http\"\nhost = \"127.0.0.1\"\nport = {port}\nuser = \"proxyuser\"\npassword = {{ secret = \"{password}\" }}\n[[hops]]\nhost = \"bastion.example\"\nuser = \"someone\"\nauth = [\"password\"]\n"
    )
}

/// An HTTP proxy that refuses every request and says the credentials it was given: as they came,
/// without the scheme before them, and, for who knows only what was typed, `plain`.
async fn telling_proxy(plain: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let Ok(byte) = stream.read_u8().await else {
                        return;
                    };
                    request.push(byte);
                }
                let request = String::from_utf8_lossy(&request).to_string();
                let sent = request
                    .lines()
                    .find_map(|line| line.strip_prefix("Proxy-Authorization: "))
                    .unwrap_or("Basic nothing-was-sent");
                let bare = sent.trim_start_matches("Basic ");
                let answer =
                    format!("HTTP/1.1 403 bad {bare} not {plain} for node.example, {sent}\r\n\r\n");
                let _ = stream.write_all(answer.as_bytes()).await;
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn what_kubectl_says_as_a_connection_opens_has_no_secret() {
    let _turn = crate::serial::file_turn(module_path!());
    let folder = Folder::new("kubectl", &behind_kubectl(4000), "");
    let engines = Engines::builtin().with_driver(Arc::new(crate::unreached::Closes {
        engine: Engine::Postgres,
        goes_on: false,
    }));
    let error = folder.error(&engines, "", None).await;
    assert_hidden(&error, "node.example", &SECRETS);
    // What the window writes about the end of the tunnel is read from the same error.
    let route = RouteAddresses::of(&folder.resolve());
    let beyond = error.beyond_tunnel(&route).expect("kubectl said why");
    assert!(beyond.answer.contains("node.example"), "{}", beyond.answer);
    for secret in SECRETS {
        assert!(!beyond.answer.contains(secret), "{}", beyond.answer);
    }
}

/// The proxy's password from the configuration, and one answered in a dialog. The way of the
/// backup tools and a profile's own check are other doors to the same errors.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_proxy_says_as_a_connection_opens_has_no_secret() {
    let _turn = crate::serial::file_turn(module_path!());
    let secret = "proxy-secret-1234";
    let port = telling_proxy(secret).await;
    for password in ["cmd:echo proxy-secret-1234", "prompt"] {
        let encoded = "cHJveHl1c2VyOnByb3h5LXNlY3JldC0xMjM0";
        let folder = Folder::new("proxy", REMOTE_FILE, &through_proxy(port, password));
        let error = folder.error(&Engines::builtin(), secret, None).await;
        assert_hidden(&error, "node.example", &[secret, encoded]);

        let resolved = folder.resolve();
        let checked = test_tunnel(
            resolved.tunnel.as_ref().unwrap(),
            Default::default(),
            &folder.known_hosts(),
            Arc::new(Answers(secret)),
        )
        .await;
        assert_hidden(&checked.unwrap_err(), "node.example", &[secret, encoded]);

        // The same way for a database with an address, as pg_dump goes to it.
        let folder = Folder::new(
            "proxy-route",
            "engine = \"postgres\"\nhost = \"db.internal\"\ndatabase = \"app\"\nuser = \"app\"\ntunnel = \"way\"\n",
            &through_proxy(port, password),
        );
        let options = RouteOptions {
            tunnels: Arc::new(TunnelPool::new()),
            known_hosts: folder.known_hosts(),
            interaction: Arc::new(Answers(secret)),
        };
        let Err(error) = open_route(&folder.resolve(), options).await else {
            panic!("the way opened");
        };
        assert_hidden(&error, "node.example", &[secret, encoded]);
    }
}

/// A server that refuses the login with the password it was sent in every text of its answer.
struct Refuses;

#[async_trait::async_trait]
impl Driver for Refuses {
    fn engine(&self) -> &str {
        Engine::Postgres.as_str()
    }

    async fn connect(&self, params: &ConnectParams) -> Result<Box<dyn Connection>, DriverError> {
        let sent = params.password.as_ref().expect("a password").expose();
        Err(DriverError::Database {
            code: Some("28P01".into()),
            message: format!("node.example refused {sent}"),
            detail: Some(format!("the password was {sent}")),
            hint: Some(format!("not {sent}")),
            position: None,
        })
    }
}

/// The code stays: it is what makes the window ask for the password again.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_server_answers_to_a_login_has_no_secret() {
    let _turn = crate::serial::file_turn(module_path!());
    let folder = Folder::new(
        "login",
        "engine = \"postgres\"\nhost = \"127.0.0.1\"\ndatabase = \"app\"\nuser = \"app\"\npassword = { secret = \"prompt\" }\n",
        "",
    );
    let engines = Engines::builtin().with_driver(Arc::new(Refuses));
    let error = folder.error(&engines, "", Some("typed-secret-42")).await;
    assert_hidden(&error, "node.example", &["typed-secret-42"]);
    let OpenError::Driver(DriverError::Database { code, .. }) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(code.as_deref(), Some("28P01"));
}

/// The same with the real driver and what a PostgreSQL server sends over the network. The plugin's
/// host already takes out the password it was given; anything else the server repeats is ours to
/// hide.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_postgres_server_answers_to_a_login_has_no_secret() {
    let _turn = crate::serial::file_turn(module_path!());
    if std::env::var_os("SPELAION_DEV_PLUGIN_POSTGRES").is_none() {
        eprintln!("SPELAION_DEV_PLUGIN_POSTGRES not set: test skipped");
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(refuse_as_postgres(stream));
        }
    });
    let folder = Folder::new(
        "postgres",
        &format!(
            "engine = \"postgres\"\nhost = \"127.0.0.1\"\nport = {port}\ndatabase = \"app\"\nuser = \"app\"\npassword = {{ secret = \"cmd:echo db-secret-5678\" }}\n[tls]\nmode = \"disable\"\n"
        ),
        "",
    );
    let error = folder.error(&Engines::builtin(), "", None).await;
    assert_hidden(&error, "node.example", &["db-secret-5678", "tok-secret-7"]);
}

/// Asks for the password in clear and refuses it, with it in the message.
async fn refuse_as_postgres(mut stream: TcpStream) -> std::io::Result<()> {
    let length = stream.read_u32().await?;
    stream.read_exact(&mut vec![0; length as usize - 4]).await?;
    stream.write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 3]).await?;
    stream.read_u8().await?;
    let length = stream.read_u32().await?;
    let mut password = vec![0; length as usize - 4];
    stream.read_exact(&mut password).await?;
    let password = String::from_utf8_lossy(&password)
        .trim_end_matches('\0')
        .to_string();
    let fields =
        format!("SFATAL\0VFATAL\0C28P01\0Mnode.example refused {password} token=tok-secret-7\0\0");
    stream.write_u8(b'E').await?;
    stream.write_u32(fields.len() as u32 + 4).await?;
    stream.write_all(fields.as_bytes()).await?;
    stream.shutdown().await
}

/// A database that is there and, once told, asks through its forward: kubectl then ends.
struct OpensThenAsks(Arc<Notify>);

#[async_trait::async_trait]
impl Driver for OpensThenAsks {
    fn engine(&self) -> &str {
        Engine::Postgres.as_str()
    }

    async fn connect(&self, params: &ConnectParams) -> Result<Box<dyn Connection>, DriverError> {
        let local = params.connect_addr.expect("the tunnel's local end");
        let told = self.0.clone();
        tokio::spawn(async move {
            told.notified().await;
            let _ = TcpStream::connect(local).await;
        });
        let memory = ConnectParams {
            database: ":memory:".into(),
            connect_addr: None,
            ..params.clone()
        };
        SqliteDriver::default().connect(&memory).await
    }
}

/// The last words of who takes a tunnel down reach its sessions: the window's notice, the log, and
/// what an agent is told.
#[tokio::test(flavor = "multi_thread")]
async fn what_an_ssh_server_says_as_it_leaves_has_no_secret() {
    let _turn = crate::serial::file_turn(module_path!());
    let port = telling_bastion().await;
    let folder = Folder::new(
        "goes-down",
        &behind_ssh(LEAVES),
        &ssh_profile(port, "cmd:echo hop-secret-99"),
    );
    let ask = Arc::new(Notify::new());
    let engines = Engines::builtin().with_driver(Arc::new(OpensThenAsks(ask.clone())));
    let tunnels = Arc::new(TunnelPool::new());
    let open = match folder.open(&engines, &tunnels, "", None).await {
        Ok(open) => open,
        Err(error) => panic!("{error}"),
    };
    assert_eq!(open.liveness().lost(), None);
    ask.notify_one();
    let mut health = open.session.health();
    let lost = health.wait_for(|health| *health != spelaion_core::SessionHealth::Alive);
    let lost = tokio::time::timeout(Duration::from_secs(30), lost)
        .await
        .expect("the session never knew")
        .unwrap();
    let said = format!("{:?}", *lost);
    drop(lost);
    for text in [
        said,
        open.liveness().lost().unwrap(),
        open.tunnel_down().unwrap(),
    ] {
        assert!(text.contains("node.example"), "{text}");
        assert!(!text.contains("hop-secret-99"), "{text}");
    }
}

/// A password with characters that a quoted text would write in another way is still recognised
/// in the server's goodbye.
#[tokio::test(flavor = "multi_thread")]
async fn a_password_with_quotes_is_hidden_in_what_an_ssh_server_says_as_it_leaves() {
    let _turn = crate::serial::file_turn(module_path!());
    let port = telling_bastion().await;
    let folder = Folder::new("goodbye", &behind_ssh(LEAVES), &ssh_profile(port, "prompt"));
    let ask = Arc::new(Notify::new());
    let engines = Engines::builtin().with_driver(Arc::new(OpensThenAsks(ask.clone())));
    let tunnels = Arc::new(TunnelPool::new());
    let password = "hop\"secret\\99";
    let open = match folder.open(&engines, &tunnels, password, None).await {
        Ok(open) => open,
        Err(error) => panic!("{error}"),
    };
    ask.notify_one();
    let mut health = open.session.health();
    let lost = health.wait_for(|health| *health != spelaion_core::SessionHealth::Alive);
    tokio::time::timeout(Duration::from_secs(30), lost)
        .await
        .expect("the session never knew")
        .unwrap();
    for text in [open.liveness().lost().unwrap(), open.tunnel_down().unwrap()] {
        assert!(text.contains("node.example leaves ***"), "{text}");
        assert!(!text.contains("secret"), "{text}");
    }
}

/// A server that lets everyone in and then repeats what it was sent when asked for anything of
/// its catalog.
#[derive(Default)]
struct TellsOnceOpen(Arc<AtomicBool>);

#[async_trait::async_trait]
impl Driver for TellsOnceOpen {
    fn engine(&self) -> &str {
        Engine::Postgres.as_str()
    }

    async fn connect(&self, params: &ConnectParams) -> Result<Box<dyn Connection>, DriverError> {
        let memory = ConnectParams {
            database: ":memory:".into(),
            ..params.clone()
        };
        let inner = SqliteDriver::default().connect(&memory).await?;
        Ok(Box::new(Telling(inner, self.0.clone())))
    }
}

struct Telling(Box<dyn Connection>, Arc<AtomicBool>);

impl Telling {
    fn tells(&self) -> Result<(), DriverError> {
        match self.1.load(Ordering::SeqCst) {
            true => Err(DriverError::Database {
                code: Some("42501".into()),
                message: NOISE.into(),
                detail: Some(NOISE.into()),
                hint: Some(NOISE.into()),
                position: None,
            }),
            false => Ok(()),
        }
    }
}

#[async_trait::async_trait]
impl Connection for Telling {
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
        self.tells().map(|()| Vec::new())
    }
    async fn current_database(&self) -> Result<Option<String>, DriverError> {
        self.tells().map(|()| None)
    }
    async fn select_database(&self, _database: &str) -> Result<(), DriverError> {
        self.tells()
    }
    async fn list_schemas(&self) -> Result<Vec<SchemaInfo>, DriverError> {
        self.tells()?;
        self.0.list_schemas().await
    }
    async fn list_objects(&self, schema: &str) -> Result<Vec<ObjectInfo>, DriverError> {
        self.tells()?;
        self.0.list_objects(schema).await
    }
    async fn describe_table(&self, schema: &str, name: &str) -> Result<TableInfo, DriverError> {
        self.tells()?;
        self.0.describe_table(schema, name).await
    }
}

/// Whoever asks: the explorer, a tab's database picker, an agent, a dump that leaves views out.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_server_answers_about_its_catalog_has_no_secret() {
    let _turn = crate::serial::file_turn(module_path!());
    let folder = Folder::new(
        "catalog",
        "engine = \"postgres\"\nhost = \"127.0.0.1\"\ndatabase = \"app\"\ndatabases = [\"other\"]\nuser = \"app\"\npassword = { secret = \"prompt\" }\n",
        "",
    );
    let tells = Arc::new(AtomicBool::new(false));
    let engines = Engines::builtin().with_driver(Arc::new(TellsOnceOpen(tells.clone())));
    let tunnels = Arc::new(TunnelPool::new());
    let open = match folder
        .open(&engines, &tunnels, "", Some("db-secret-5678"))
        .await
    {
        Ok(open) => open,
        Err(error) => panic!("{error}"),
    };
    tells.store(true, Ordering::SeqCst);
    let server = open.session.connection();
    let filter = NameFilter::default();
    let errors = [
        server.list_databases().await.unwrap_err(),
        server.current_database().await.unwrap_err(),
        server.select_database("other").await.unwrap_err(),
        server.list_schemas().await.unwrap_err(),
        server.list_schemas_matching(&filter).await.unwrap_err(),
        server.list_objects("app").await.unwrap_err(),
        server
            .list_objects_matching("app", &filter)
            .await
            .unwrap_err(),
        server.describe_table("app", "t").await.unwrap_err(),
        server.list_columns("app").await.unwrap_err(),
    ];
    let mut told: Vec<String> = errors.iter().map(|e| format!("{e} {e:?}")).collect();
    // The code stays, for what is decided from it.
    assert!(told.iter().all(|e| e.contains("42501")), "{told:?}");
    let ConnectionDatabases::OwnOnly { reason, .. } = connection_databases(&open).await else {
        panic!("they were listed");
    };
    told.push(reason);
    for text in told {
        assert!(text.contains("node.example"), "{text}");
        for secret in SECRETS {
            assert!(!text.contains(secret), "{secret}: {text}");
        }
    }
}

/// The database whose name makes [`TellingBastion`] end the session.
const LEAVES: &str = "leaves.internal";

fn behind_ssh(host: &str) -> String {
    format!(
        "engine = \"postgres\"\nhost = \"{host}\"\ndatabase = \"app\"\nuser = \"app\"\ntunnel = \"way\"\n"
    )
}

fn ssh_profile(port: u16, password: &str) -> String {
    format!(
        "[[hops]]\nhost = \"127.0.0.1\"\nport = {port}\nuser = \"someone\"\nauth = [\"password\"]\npassword = {{ secret = \"{password}\" }}\n"
    )
}

/// An SSH server that lets everyone in and says the password it was given when it refuses to
/// reach a database, or as it leaves.
#[derive(Default)]
struct TellingBastion(String);

impl server::Handler for TellingBastion {
    type Error = russh::Error;

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
        self.0 = password.to_string();
        Ok(Auth::Accept)
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        _channel: Channel<Msg>,
        host: &str,
        _port: u32,
        _from: &str,
        _from_port: u32,
        reply: ChannelOpenHandle,
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        if host == LEAVES {
            let words = format!("node.example leaves {}", self.0);
            return session.disconnect(Disconnect::ByApplication, &words, "en");
        }
        let refused = ChannelOpenFailure::Other {
            code: ChannelOpenFailure::ConnectFailed.code(),
            reason: format!("node.example is not for {}", self.0),
        };
        reply.reject(refused).await;
        Ok(())
    }
}

async fn telling_bastion() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = Arc::new(server::Config {
        keys: vec![PrivateKey::from(Ed25519Keypair::from_seed(&[7; 32]))],
        ..Default::default()
    });
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let config = config.clone();
            tokio::spawn(async move {
                let bastion = TellingBastion::default();
                if let Ok(session) = server::run_stream(config, stream, bastion).await {
                    let _ = session.await;
                }
            });
        }
    });
    port
}

/// Only the connection that opened a tunnel was asked for its password; another one that shares
/// the tunnel hides it too.
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_tunnels_password_is_hidden_from_who_did_not_type_it() {
    let _turn = crate::serial::file_turn(module_path!());
    let port = telling_bastion().await;
    let folder = Folder::new(
        "shared",
        &behind_ssh("db.internal"),
        &ssh_profile(port, "prompt"),
    );
    let tunnels = Arc::new(TunnelPool::new());
    let opens = Engines::builtin().with_driver(Arc::new(OpensThenAsks(Arc::default())));
    let first = match folder.open(&opens, &tunnels, "hop-secret-99", None).await {
        Ok(open) => open,
        Err(error) => panic!("{error}"),
    };
    let closes = Engines::builtin().with_driver(Arc::new(crate::unreached::Closes {
        engine: Engine::Postgres,
        goes_on: false,
    }));
    let Err(error) = folder.open(&closes, &tunnels, "nobody asked", None).await else {
        panic!("it opened");
    };
    assert_hidden(&error, "node.example", &["hop-secret-99"]);
    first.close().await;
}
