//! A server that is not there, asked for through every engine that connects over the network
//! (SDB-790): the core says why, to which host and port, and the system's own words once.
//! Through a tunnel (SDB-800) it says which end did not reach it and what that end answered,
//! when it happens. No server is needed: the SSH server and the proxy are the test's own, and an engine whose plugin is not here (`SPELAION_DEV_PLUGIN_<ENGINE>`) is
//! named and skipped, which does not count as tested.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use russh::keys::PrivateKey;
use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
use russh::{Channel, ChannelOpenFailure};
use spelaion_config::{
    ConnectionId, Engine, ResolvedConnection, Resolver, Source, SystemBackend, TrustStore, load,
};
use spelaion_core::{
    BeyondTunnel, Engines, FailureKind, NotReached, OpenError, OpenOptions, ResultStore,
    RouteAddresses, StepKind, TestOptions, TestReport, TestScope, TunnelEnd, TunnelPool, Unreached,
    open_connection, test_connection,
};
use spelaion_driver_api::{ConnectParams, Connection, Driver, DriverError, Secret};
use spelaion_ssh::{HostInfo, Interaction, KnownHosts, SecretRequest};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// A new SSH server's key is accepted, and any password it asks for given.
struct Trusting;

#[async_trait::async_trait]
impl Interaction for Trusting {
    async fn confirm_unknown_host(&self, _host: &HostInfo) -> bool {
        true
    }

    async fn ask_secret(&self, _request: &SecretRequest) -> Option<Secret> {
        Some(Secret::new("only-for-this-test"))
    }
}

/// A folder with one connection for each engine, to `host` and `port`.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str, host: &str, port: Option<u16>) -> Self {
        let base =
            std::env::temp_dir().join(format!("spelaion-unreached-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("repo/.spelaion/connections")).unwrap();
        std::fs::create_dir_all(base.join("user")).unwrap();
        for engine in network_engines() {
            let name = engine.as_str();
            let database = match name {
                "redis" => "0",
                "firestore" => "projects/p-test/databases/(default)",
                "spanner" => "projects/p-test/instances/i/databases/d",
                "surrealdb" => "main/main",
                _ => "test",
            };
            let mut file = format!(
                "schema_version = 1\nname = \"{name}\"\nengine = \"{name}\"\nhost = \"{host}\"\ndatabase = \"{database}\"\nconnect_timeout = {}\n",
                seconds(engine)
            );
            if let Some(port) = port {
                file.push_str(&format!("port = {port}\n"));
            }
            if !matches!(name, "firestore" | "spanner") {
                file.push_str("user = \"someone\"\n");
            }
            // It looks at the credentials before it dials.
            if name == "oracle" {
                file.push_str("password = { secret = \"prompt\" }\n");
            }
            let path = base.join(format!("repo/.spelaion/connections/{name}.toml"));
            std::fs::write(path, file).unwrap();
        }
        Self(base)
    }

    /// Another connection, `id`, through a network profile of its own.
    fn add_tunnel(&self, id: &str, profile: &str) {
        let repository = self.0.join("repo/.spelaion");
        std::fs::create_dir_all(repository.join("tunnels")).unwrap();
        std::fs::write(
            repository.join(format!("tunnels/{id}.toml")),
            format!("schema_version = 1\n{profile}"),
        )
        .unwrap();
        std::fs::write(
            repository.join(format!("connections/{id}.toml")),
            format!(
                "schema_version = 1\nengine = \"postgres\"\nhost = \"db.internal\"\ndatabase = \"app\"\nuser = \"app\"\ntunnel = \"{id}\"\n"
            ),
        )
        .unwrap();
    }

    /// Has every engine's connection go through `profile`, with `limit` seconds to connect.
    fn all_through(&self, profile: &str, limit: u32) {
        let repository = self.0.join("repo/.spelaion");
        std::fs::create_dir_all(repository.join("tunnels")).unwrap();
        std::fs::write(
            repository.join("tunnels/way.toml"),
            format!("schema_version = 1\n{profile}"),
        )
        .unwrap();
        for engine in network_engines() {
            let path = repository.join(format!("connections/{}.toml", engine.as_str()));
            let own = format!("connect_timeout = {}\n", seconds(engine));
            let file = std::fs::read_to_string(&path).unwrap();
            let through = format!("connect_timeout = {limit}\ntunnel = \"way\"\n");
            std::fs::write(path, file.replace(&own, &through)).unwrap();
        }
    }

    /// Why the connection `id`, of `engine`, did not open, as the core reads it and as it is written.
    async fn ask(&self, id: &str, engine: Engine) -> (Option<NotReached>, String) {
        let (error, route) = self.open(id, engine, &Engines::builtin()).await;
        (error.not_reached(&route), error.to_string())
    }

    /// Why the connection `id`, of `engine`, did not open with `engines`, and its way.
    async fn open(
        &self,
        id: &str,
        engine: Engine,
        engines: &Engines,
    ) -> (OpenError, RouteAddresses) {
        let resolved = self.resolve(id);
        let route = RouteAddresses::of(&resolved);
        let options = OpenOptions {
            tunnels: Arc::new(TunnelPool::new()),
            known_hosts: self.known_hosts(),
            interaction: Arc::new(Trusting),
            password: password(engine),
            read_only_session: false,
        };
        let results = Arc::new(ResultStore::new());
        match open_connection(resolved, engines, options, results).await {
            Ok(_) => panic!("{engine:?} opened"),
            Err(error) => (error, route),
        }
    }

    /// The connection test of `engine`'s connection with `engines`.
    async fn test(&self, engine: Engine, engines: &Engines) -> TestReport {
        let options = TestOptions {
            scope: TestScope::Full,
            known_hosts: self.known_hosts(),
            interaction: Arc::new(Trusting),
            password: password(engine),
            name: String::new(),
        };
        let resolved = Ok(self.resolve(engine.as_str()));
        test_connection(resolved, engines, options, &|_| {}, std::future::pending()).await
    }

    fn known_hosts(&self) -> KnownHosts {
        KnownHosts {
            team_files: Vec::new(),
            user_file: None,
            app_file: self.0.join("user/known_hosts"),
        }
    }

    fn resolve(&self, id: &str) -> ResolvedConnection {
        let config = load(Some(&self.0.join("repo")), &self.0.join("user"));
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let mut trust = TrustStore::load(&self.0.join("user")).unwrap();
        trust.trust(&config).unwrap();
        let id = ConnectionId {
            source: Source::Workspace,
            path: id.into(),
        };
        Resolver::new(&config, &trust, &SystemBackend)
            .resolve(&id)
            .expect("resolving")
    }
}

/// Oracle's connection asks for it: it looks at the credentials before it dials.
fn password(engine: Engine) -> Option<Secret> {
    (engine == Engine::Oracle).then(|| Secret::new("not-to-be-sent"))
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The engines whose server is reached over the network by a plugin that is on this machine.
fn network_engines() -> Vec<Engine> {
    Engine::ALL
        .into_iter()
        .filter(|engine| !engine.is_file() && *engine != Engine::External)
        .collect()
}

/// Whether this build can start `engine`'s plugin: without it the error is another.
fn here(engine: Engine) -> bool {
    let variable = format!(
        "SPELAION_DEV_PLUGIN_{}",
        engine.as_str().to_ascii_uppercase()
    );
    let here = std::env::var_os(&variable).is_some();
    if !here {
        eprintln!("skipped {}: {variable} is not set", engine.as_str());
    }
    here
}

/// The connection's limit: more than any engine needs to say why, except MongoDB, whose driver
/// goes on trying until the limit and never says it.
fn seconds(engine: Engine) -> u32 {
    if engine == Engine::Mongodb { 5 } else { 20 }
}

/// Asks every engine for `host` and checks that each one says `why`, and the system's own words
/// once.
async fn every_engine_says(name: &str, host: &str, port: Option<u16>, why: Unreached) {
    let folder = Folder::new(name, host, port);
    let engines = network_engines().into_iter().filter(|e| here(*e));
    let asked = join_all(engines.map(|engine| {
        let folder = &folder;
        async move { (engine, folder.ask(engine.as_str(), engine).await) }
    }))
    .await;
    let mut wrong = Vec::new();
    for (engine, (problem, text)) in asked {
        let port = port.or(engine.default_port());
        let right = problem.as_ref().is_some_and(|problem| {
            let said = match &problem.detail {
                Some(words) => problem.why == why && text.matches(words.as_str()).count() == 1,
                None => engine == Engine::Mongodb && problem.why == Unreached::NoAnswer,
            };
            said && problem.host == host && problem.port == port
        });
        if !right {
            wrong.push(format!("{}: {problem:?}\n    {text}", engine.as_str()));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A port of this machine that nothing listens on: taken and let go.
fn closed_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[tokio::test(flavor = "multi_thread")]
async fn every_engine_says_once_that_a_name_was_not_found() {
    let _turn = crate::serial::file_turn(module_path!());
    every_engine_says("name", "nohost.invalid", None, Unreached::NameNotFound).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_engine_says_once_that_the_connection_was_refused() {
    let _turn = crate::serial::file_turn(module_path!());
    let port = closed_port();
    every_engine_says("refused", "127.0.0.1", Some(port), Unreached::Refused).await;
}

/// The database behind them is not named: it was never asked for.
#[tokio::test(flavor = "multi_thread")]
async fn an_ssh_server_or_a_proxy_that_is_not_there_is_the_one_named() {
    let _turn = crate::serial::file_turn(module_path!());
    if !here(Engine::Postgres) {
        return;
    }
    let port = closed_port();
    let folder = Folder::new("tunnel", "db.internal", None);
    let hop = |host: &str| {
        format!(
            "[[hops]]\nhost = \"{host}\"\nport = {port}\nuser = \"someone\"\nauth = [\"agent\"]\n"
        )
    };
    let proxy =
        |host: &str| format!("[proxy]\ntype = \"socks5\"\nhost = \"{host}\"\nport = {port}\n");
    let cases = [
        (
            "ssh-name",
            hop("nohost.invalid"),
            "nohost.invalid",
            Unreached::NameNotFound,
        ),
        (
            "ssh-refused",
            hop("127.0.0.1"),
            "127.0.0.1",
            Unreached::Refused,
        ),
        (
            "proxy-name",
            proxy("nohost.invalid"),
            "nohost.invalid",
            Unreached::NameNotFound,
        ),
        (
            "proxy-refused",
            proxy("127.0.0.1"),
            "127.0.0.1",
            Unreached::Refused,
        ),
    ];
    for (id, profile, _, _) in &cases {
        folder.add_tunnel(id, profile);
    }
    for (id, _, host, why) in cases {
        let (problem, text) = folder.ask(id, Engine::Postgres).await;
        let problem = problem.unwrap_or_else(|| panic!("{id}: {text}"));
        assert_eq!(
            (problem.why, problem.host.as_str(), problem.port),
            (why, host, Some(port)),
            "{id}: {text}"
        );
        assert!(
            problem.detail.is_some_and(|words| text.ends_with(&words)),
            "{id}: {text}"
        );
    }
}

/// What the SSH server says of any host: its code for "connect failed" and words of its own.
const REFUSED: &str = "connect failed: Connection refused";

/// An SSH server that lets everyone in and reaches nothing.
struct Bastion;

impl server::Handler for Bastion {
    type Error = russh::Error;

    async fn auth_password(&mut self, _user: &str, _password: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        _channel: Channel<Msg>,
        _host: &str,
        _port: u32,
        _from: &str,
        _from_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let refused = ChannelOpenFailure::Other {
            code: ChannelOpenFailure::ConnectFailed.code(),
            reason: "Connection refused".into(),
        };
        reply.reject(refused).await;
        Ok(())
    }
}

async fn bastion() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let config = Arc::new(server::Config {
        keys: vec![PrivateKey::from(Ed25519Keypair::from_seed(&[9; 32]))],
        ..Default::default()
    });
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let config = config.clone();
            tokio::spawn(async move {
                if let Ok(session) = server::run_stream(config, stream, Bastion).await {
                    let _ = session.await;
                }
            });
        }
    });
    addr
}

/// A SOCKS5 proxy that reaches the target `reached` times and is refused from then on.
async fn proxy(reached: usize) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let asked = asked.clone();
            tokio::spawn(async move {
                let _ = socks5(stream, &asked, reached).await;
            });
        }
    });
    addr
}

async fn socks5(mut stream: TcpStream, asked: &AtomicUsize, reached: usize) -> std::io::Result<()> {
    let mut greeting = [0; 2];
    stream.read_exact(&mut greeting).await?;
    stream.read_exact(&mut vec![0; greeting[1].into()]).await?;
    stream.write_all(&[5, 0]).await?;
    let mut request = [0; 5];
    stream.read_exact(&mut request).await?;
    // The rest of a name or of an IPv4 address, and the port.
    let rest = if request[3] == 3 { request[4] + 2 } else { 5 };
    stream.read_exact(&mut vec![0; rest.into()]).await?;
    let reached = asked.fetch_add(1, Ordering::SeqCst) < reached;
    let code = if reached { 0 } else { 5 };
    stream.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    if reached {
        let _ = stream.read(&mut [0; 1]).await;
    }
    Ok(())
}

fn by_ssh(addr: SocketAddr) -> String {
    format!(
        "[[hops]]\nhost = \"127.0.0.1\"\nport = {}\nuser = \"someone\"\nauth = [\"password\"]\npassword = {{ secret = \"prompt\" }}\n",
        addr.port()
    )
}

fn by_proxy(addr: SocketAddr) -> String {
    format!(
        "[proxy]\ntype = \"socks5\"\nhost = \"127.0.0.1\"\nport = {}\n",
        addr.port()
    )
}

/// The limit of the connections below. What the tunnel's end answers must come long before.
const LIMIT: u32 = 90;
const AT_ONCE: Duration = Duration::from_secs(45);

fn told(
    engine: Engine,
    took: Duration,
    error: &OpenError,
    route: &RouteAddresses,
    from: &TunnelEnd,
    answer: &str,
) -> Result<(), String> {
    let host = match from {
        TunnelEnd::Kubernetes => "svc/db",
        TunnelEnd::Ssh { .. } | TunnelEnd::Proxy { .. } | TunnelEnd::Ssm { .. } => "db.internal",
    };
    let expected = BeyondTunnel {
        host: host.into(),
        port: Some(4000),
        from: from.clone(),
        answer: answer.into(),
    };
    let problem = error.beyond_tunnel(route);
    let text = error.to_string();
    let right = problem.as_ref() == Some(&expected)
        && error.not_reached(route).is_none()
        && text.matches(answer).count() == 1
        && took < AT_ONCE;
    if right {
        Ok(())
    } else {
        Err(format!(
            "{} in {took:?}: {problem:?}\n    {text}",
            engine.as_str()
        ))
    }
}

/// Every engine's database, not reached from the end of a tunnel.
async fn every_engine_is_told(name: &str, profile: &str, from: TunnelEnd, answer: &str) {
    let folder = Folder::new(name, "db.internal", Some(4000));
    folder.all_through(profile, LIMIT);
    let engines = network_engines().into_iter().filter(|e| here(*e));
    let asked = join_all(engines.map(|engine| {
        let (folder, from) = (&folder, &from);
        async move {
            let started = Instant::now();
            let (error, route) = folder
                .open(engine.as_str(), engine, &Engines::builtin())
                .await;
            told(engine, started.elapsed(), &error, &route, from, answer)
        }
    }))
    .await;
    let wrong: Vec<String> = asked.into_iter().filter_map(Result::err).collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn every_engine_says_what_the_ssh_server_answered() {
    let _turn = crate::serial::file_turn(module_path!());
    let addr = bastion().await;
    let from = TunnelEnd::Ssh {
        host: "127.0.0.1".into(),
        port: Some(addr.port()),
    };
    every_engine_is_told("beyond-ssh", &by_ssh(addr), from, REFUSED).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_engine_says_what_a_proxy_alone_answered() {
    let _turn = crate::serial::file_turn(module_path!());
    let addr = proxy(0).await;
    let from = TunnelEnd::Proxy {
        host: "127.0.0.1".into(),
        port: Some(addr.port()),
    };
    every_engine_is_told("beyond-proxy", &by_proxy(addr), from, "connection refused").await;
}

/// The stand-in for kubectl, whose port 4000 nothing listens on, as a profile of the connections.
fn by_kubernetes() -> String {
    format!(
        "[kubernetes]\nresource = \"svc/db\"\nkubectl = {:?}\n",
        env!("CARGO_BIN_EXE_spelaion-test-fake-kubectl")
    )
}

/// What it says, without its own numbers and quotes.
const NODE: &str = "error forwarding port 4000 to pod 0123abcd, uid : failed to connect to localhost:4000 inside namespace \"0123abcd\", IPv4: dial tcp4 127.0.0.1:4000: connect: connection refused";

/// SDB-805. Each engine has a kubectl of its own: the first connection ends it.
#[tokio::test(flavor = "multi_thread")]
async fn every_engine_says_what_kubectl_answered() {
    let _turn = crate::serial::file_turn(module_path!());
    every_engine_is_told("beyond-kube", &by_kubernetes(), TunnelEnd::Kubernetes, NODE).await;
}

/// What the connection test says of an engine's database that kubectl did not reach: at the step
/// that logs in, at once, with the resource, the port and what kubectl wrote.
fn test_told(engine: Engine, took: Duration, report: &TestReport) -> Result<(), String> {
    let right = report.failed().is_some_and(|(_, step)| {
        let failure = step.failure.as_ref().expect("a failed step says why");
        matches!(step.kind, StepKind::Database { .. })
            && failure.kind == FailureKind::HostUnreachable
            && failure.message.contains("svc/db:4000")
            && failure.message.matches(NODE).count() == 1
    });
    if right && took < AT_ONCE {
        Ok(())
    } else {
        Err(format!(
            "{} in {took:?}:\n{}",
            engine.as_str(),
            report.diagnostics
        ))
    }
}

/// SDB-807.
#[tokio::test(flavor = "multi_thread")]
async fn testing_every_engine_says_what_kubectl_answered() {
    let _turn = crate::serial::file_turn(module_path!());
    let folder = Folder::new("test-kube", "db.internal", Some(4000));
    folder.all_through(&by_kubernetes(), LIMIT);
    let engines = network_engines().into_iter().filter(|e| here(*e));
    let asked = join_all(engines.map(|engine| {
        let folder = &folder;
        async move {
            let started = Instant::now();
            let report = folder.test(engine, &Engines::builtin()).await;
            test_told(engine, started.elapsed(), &report)
        }
    }))
    .await;
    let wrong: Vec<String> = asked.into_iter().filter_map(Result::err).collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The same with drivers of the test's own, so that it is tested where no plugin is.
#[tokio::test(flavor = "multi_thread")]
async fn testing_says_what_kubectl_answered_whatever_the_driver_does() {
    let _turn = crate::serial::file_turn(module_path!());
    let folder = Folder::new("test-kube-own", "db.internal", Some(4000));
    folder.all_through(&by_kubernetes(), LIMIT);
    for (engine, goes_on) in [(Engine::Mongodb, true), (Engine::Postgres, false)] {
        let engines = Engines::builtin().with_driver(Arc::new(Closes { engine, goes_on }));
        let started = Instant::now();
        let report = folder.test(engine, &engines).await;
        if let Err(wrong) = test_told(engine, started.elapsed(), &report) {
            panic!("{wrong}");
        }
    }
}

/// A driver that sees its connection close and, as `goes_on` says, tries again until the limit,
/// as MongoDB's does, or ends with words about the tunnel's local end, as most do.
pub(crate) struct Closes {
    pub(crate) engine: Engine,
    pub(crate) goes_on: bool,
}

#[async_trait::async_trait]
impl Driver for Closes {
    fn engine(&self) -> &str {
        self.engine.as_str()
    }

    async fn connect(&self, params: &ConnectParams) -> Result<Box<dyn Connection>, DriverError> {
        let local = params.connect_addr.expect("the tunnel's local end");
        loop {
            let closed = async {
                let mut stream = TcpStream::connect(local).await?;
                stream.read_u8().await
            };
            let error = closed.await.expect_err("nothing answers there");
            if !self.goes_on {
                return Err(DriverError::Connection(format!("handshake: {error}")));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// The same with drivers of the test's own, so that it is tested where no plugin is. The proxy
/// reaches the database when the tunnel's local end opens, and no longer when the driver asks.
#[tokio::test(flavor = "multi_thread")]
async fn a_driver_that_only_sees_its_connection_close_is_not_the_one_that_says_why() {
    let _turn = crate::serial::file_turn(module_path!());
    let ssh = bastion().await;
    let host = "127.0.0.1".to_string();
    for (engine, goes_on) in [(Engine::Mongodb, true), (Engine::Postgres, false)] {
        let proxy = proxy(1).await;
        let cases = [
            (
                by_ssh(ssh),
                TunnelEnd::Ssh {
                    host: host.clone(),
                    port: Some(ssh.port()),
                },
                REFUSED,
            ),
            (
                by_proxy(proxy),
                TunnelEnd::Proxy {
                    host: host.clone(),
                    port: Some(proxy.port()),
                },
                "connection refused",
            ),
            (by_kubernetes(), TunnelEnd::Kubernetes, NODE),
        ];
        for (profile, from, answer) in cases {
            let folder = Folder::new("beyond-own", "db.internal", Some(4000));
            folder.all_through(&profile, LIMIT);
            let engines = Engines::builtin().with_driver(Arc::new(Closes { engine, goes_on }));
            let started = Instant::now();
            let (error, route) = folder.open(engine.as_str(), engine, &engines).await;
            if let Err(wrong) = told(engine, started.elapsed(), &error, &route, &from, answer) {
                panic!("{wrong}");
            }
        }
    }
}
