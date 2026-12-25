//! A server that is not there, asked for through every engine that connects over the network
//! (SDB-790): the core says why, to which host and port, and the system's own words once. No
//! server is needed; an engine whose plugin is not here (`SPELAION_DEV_PLUGIN_<ENGINE>`) is
//! named and skipped, which does not count as tested.

use std::path::PathBuf;
use std::sync::Arc;

use futures_util::future::join_all;
use spelaion_config::{ConnectionId, Engine, Resolver, Source, SystemBackend, TrustStore, load};
use spelaion_core::{
    Engines, NotReached, OpenOptions, ResultStore, RouteAddresses, TunnelPool, Unreached,
    open_connection,
};
use spelaion_driver_api::Secret;
use spelaion_ssh::{KnownHosts, NonInteractive};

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

    /// Why the connection `id`, of `engine`, did not open, as the core reads it and as it is written.
    async fn ask(&self, id: &str, engine: Engine) -> (Option<NotReached>, String) {
        let config = load(Some(&self.0.join("repo")), &self.0.join("user"));
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let mut trust = TrustStore::load(&self.0.join("user")).unwrap();
        trust.trust(&config).unwrap();
        let id = ConnectionId {
            source: Source::Workspace,
            path: id.into(),
        };
        let resolved = Resolver::new(&config, &trust, &SystemBackend)
            .resolve(&id)
            .expect("resolving");
        let route = RouteAddresses::of(&resolved);
        let options = OpenOptions {
            tunnels: Arc::new(TunnelPool::new()),
            known_hosts: KnownHosts {
                team_files: Vec::new(),
                user_file: None,
                app_file: self.0.join("user/known_hosts"),
            },
            interaction: Arc::new(NonInteractive),
            password: (engine == Engine::Oracle).then(|| Secret::new("not-to-be-sent")),
            read_only_session: false,
        };
        let results = Arc::new(ResultStore::new());
        match open_connection(resolved, &Engines::builtin(), options, results).await {
            Ok(_) => panic!("{engine:?} opened"),
            Err(error) => (error.not_reached(&route), error.to_string()),
        }
    }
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
