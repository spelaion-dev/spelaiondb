//! Opening a connection from the configuration: tunnel (if any) + driver + session.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use futures_util::future::{FutureExt, join_all};
use spelaion_config::{
    ConnectionId, Engine, Password, ProxyType, ResolvedBefore, ResolvedConnection, ResolvedHop,
    ResolvedProxy, ResolvedSsm, ResolvedTunnel, SshAuth, TunnelPasswords,
};
use spelaion_driver_api::{
    ConnectParams, Connection, Dialect, Driver, DriverError, Remote, RemoteCommand, RemoteControl,
    RemoteProcess, Secret,
};
use spelaion_driver_sqlite::SqliteDriver;
use spelaion_ssh::{
    AuthMethod, ForwardFailures, HopSpec, Interaction, KnownHosts, LocalPort, ProcessTree,
    ProxyKind, ProxySpec, RemoteSignals, SshError, SsmSpec, Target, Tunnel, TunnelOptions,
    TunnelSpec, TunnelState,
};
use tokio::sync::watch;

use crate::before::{BeforeError, BeforeRuns, run_before};
use crate::conn_test::Redactor;
use crate::kube::{KubeError, KubeTunnel};
use crate::open_secrets;
use crate::session_setup::{SetupError, SetupReport, apply_session_setup, setup_is_restricted};
use crate::{ResultStore, Session};

/// Available engines, by the name the configuration uses (`engine = "postgres"`).
pub struct Engines {
    drivers: HashMap<String, Arc<dyn Driver>>,
    /// Engines whose driver only says why their plugin is not started (missing or refused,
    /// `with_plugin_states`), so that agents are told "plugin missing" rather than a connection
    /// failure (SDB-374).
    unavailable: std::collections::HashSet<String>,
    /// The engines of other people's plugins the user added (ADR-055, point 5), by the name a
    /// connection's `external_engine` gives. Apart from ours: no name here is ever one of ours.
    external: HashMap<String, crate::plugins::external::ExternalEngine>,
}

impl Engines {
    /// The engines that ship with SpelaionDB: the driver compiled in (SQLite) and the pinned
    /// plugins next to this program (ADR-041, ADR-042). What has no personal folder to read
    /// uses this.
    pub fn builtin() -> Self {
        Self::compiled_in()
            .with_our_plugins(None)
            .with_dev_plugins()
    }

    /// [`Engines::builtin`], and the plugins the user installed from the Plugins page
    /// (ADR-055): for each plugin of ours, the newest build next to this program or in `store`
    /// that the pins or the catalogue this SpelaionDB accepted name
    /// ([`crate::plugins::choice::states`]). What the app and `spelaiondb mcp` use; neither
    /// downloads anything here.
    ///
    /// The pinned builds that came inside the installer as archives are installed into
    /// `store` first (ADR-057, [`crate::plugins::install_bundled`]).
    pub fn builtin_with(store: &crate::plugins::installed::PluginStore) -> Self {
        Self::builtin_for_agents(store).with_their_plugins(&store.theirs())
    }

    /// [`Engines::builtin_with`] without the plugins of other people's the user added: what
    /// `spelaiondb mcp` uses. Agents get nothing on an engine that is not ours (ADR-041), so
    /// the program that serves them never starts one.
    pub fn builtin_for_agents(store: &crate::plugins::installed::PluginStore) -> Self {
        crate::plugins::install_bundled(store);
        Self::compiled_in()
            .with_our_plugins(Some(store))
            .with_dev_plugins()
    }

    /// These engines with the plugins of other people's in `theirs` (ADR-055, point 5): each
    /// started only while its program has the hash the user trusted, or saying why not.
    pub fn with_their_plugins(mut self, theirs: &crate::plugins::external::TheirPlugins) -> Self {
        for engine in theirs.engines(&crate::plugins::installed::AppBuild::this()) {
            let name = engine
                .plugin
                .manifest
                .as_ref()
                .map(|manifest| manifest.engine.clone());
            if let Some(name) = name {
                self.external.insert(name, engine);
            }
        }
        self
    }

    /// The engines of other people's plugins the user added, by name.
    pub fn external_engines(
        &self,
    ) -> impl Iterator<Item = &crate::plugins::external::ExternalEngine> {
        self.external.values()
    }

    /// The engine of someone else's plugin a connection's `external_engine` names.
    pub fn external(&self, name: &str) -> Option<&crate::plugins::external::ExternalEngine> {
        self.external.get(name)
    }

    /// The driver a connection opens with: for an engine of someone else's plugin, the one its
    /// `external_engine` names, which the user must have added (ADR-055, point 9: a connection
    /// that needs one the user does not have says so and stops).
    pub fn driver_for(&self, resolved: &ResolvedConnection) -> Result<Arc<dyn Driver>, OpenError> {
        match resolved.engine {
            Engine::External => {
                let name = resolved.external_engine.clone().unwrap_or_default();
                self.external
                    .get(&name)
                    .map(|engine| engine.driver.clone())
                    .ok_or(OpenError::ExternalEngineMissing { engine: name })
            }
            engine => self
                .get(engine)
                .ok_or_else(|| OpenError::UnknownEngine(engine.as_str().into())),
        }
    }

    /// The dialect a connection's scripts are read with: the core's own for each engine, and
    /// for an engine of someone else's plugin the one its manifest names, under the name
    /// `external` (ADR-041).
    pub fn dialect_for(
        &self,
        resolved: &ResolvedConnection,
    ) -> Result<Arc<dyn Dialect>, OpenError> {
        match resolved.engine {
            Engine::External => {
                let name = resolved.external_engine.clone().unwrap_or_default();
                self.external
                    .get(&name)
                    .map(|engine| engine.dialect.clone())
                    .ok_or(OpenError::ExternalEngineMissing { engine: name })
            }
            engine => {
                dialect_of(engine).ok_or_else(|| OpenError::UnknownEngine(engine.as_str().into()))
            }
        }
    }

    /// The name `resolved`'s engine goes by when the core reads its SQL as standard SQL (ADR-079),
    /// or `None` when it has a dialect of its own. An engine of someone else's plugin is read
    /// so unless its manifest names one of the core's dialects (ADR-041).
    pub(crate) fn standard_reading_of(&self, resolved: &ResolvedConnection) -> Option<String> {
        match resolved.engine {
            Engine::External => {
                let name = resolved.external_engine.clone().unwrap_or_default();
                let named = self
                    .external
                    .get(&name)
                    .and_then(|engine| engine.plugin.manifest.as_ref())
                    .and_then(|manifest| manifest.dialect.as_deref())
                    .and_then(Engine::parse);
                named
                    .is_none_or(Engine::reads_as_standard_sql)
                    .then_some(name)
            }
            engine => engine
                .reads_as_standard_sql()
                .then(|| engine.label().to_string()),
        }
    }

    /// What goes before the connection test's diagnostics of a connection whose engine is
    /// someone else's: whose plugin serves it, and that it is not part of SpelaionDB.
    pub fn engine_note(&self, resolved: &ResolvedConnection) -> Option<String> {
        if resolved.engine != Engine::External {
            return None;
        }
        let name = resolved.external_engine.as_deref().unwrap_or_default();
        Some(match self.external.get(name) {
            Some(engine) => format!("Engine: {name}, from the {}", engine.plugin.attribution()),
            None => format!(
                "Engine: {name}, which is not part of SpelaionDB, and none of the plugins you added serves it"
            ),
        })
    }

    /// The drivers compiled into the core.
    fn compiled_in() -> Self {
        let drivers: Vec<Arc<dyn Driver>> = vec![Arc::new(SqliteDriver::default())];
        Self {
            drivers: drivers
                .into_iter()
                .map(|d| (d.engine().to_string(), d))
                .collect(),
            unavailable: Default::default(),
            external: HashMap::new(),
        }
    }

    /// Whether `engine`'s plugin is missing or refused here: its driver only says why.
    pub fn plugin_unavailable(&self, engine: &str) -> bool {
        self.unavailable.contains(engine)
    }

    /// These engines with our plugins that are on this machine: next to this program and, with
    /// a store, the ones installed there, under the catalogue it keeps.
    fn with_our_plugins(self, store: Option<&crate::plugins::installed::PluginStore>) -> Self {
        let shipped = crate::plugins::shipped_folder();
        let catalogue = store.and_then(|store| store.catalogue());
        let states = crate::plugins::choice::states(
            crate::plugins::pins::Pins::shipped(),
            shipped.as_deref(),
            store,
            catalogue.as_ref(),
            &crate::plugins::installed::AppBuild::this(),
        );
        self.with_plugin_states(&states)
    }

    /// A development build can be pointed at a plugin built on this machine, engine by engine,
    /// in place of anything else; a release build cannot (ADR-042).
    fn with_dev_plugins(self) -> Self {
        let mut engines = self;
        // Every engine: one added to the configuration is pointed at here without a list to
        // keep in step (`Engine::ALL` is checked to be complete in spelaion-config).
        for engine in Engine::ALL {
            // An engine of someone else's plugin is found by its own name, never by this one.
            if engine == Engine::External {
                continue;
            }
            let variable = crate::plugins::dev_plugin_variable(engine.as_str());
            let pointed = std::env::var_os(variable);
            if let Some(program) =
                crate::plugins::dev_plugin(crate::plugins::RELEASE_BUILD, pointed)
            {
                let plugin = crate::plugins::plugin_at(&program).driver(engine.as_str());
                engines = engines.with_plugin(Arc::new(plugin));
            }
        }
        engines
    }

    /// These engines with `driver` as the one for its engine, in place of any other: how a
    /// driver that is not compiled in (a plugin, ADR-041) is used. It brings the wire only:
    /// the dialect is the core's ([`dialect_of`]).
    pub fn with_driver(mut self, driver: Arc<dyn Driver>) -> Self {
        self.unavailable.remove(driver.engine());
        self.drivers.insert(driver.engine().to_string(), driver);
        self
    }

    /// These engines with a plugin's driver for its engine. What only the core can reach (a
    /// database on another machine, ADR-018) stays with the driver compiled in, if there is
    /// one.
    fn with_plugin(self, plugin: Arc<dyn Driver>) -> Self {
        let driver = match self.driver(plugin.engine()) {
            Some(own) => Arc::new(ThroughPlugin { plugin, own }),
            None => plugin,
        };
        self.with_driver(driver)
    }

    /// These engines with the plugins `pins` names for this platform whose program is in
    /// `folder` (ADR-042). **Only a pinned program is ever a plugin**: no other file of the
    /// folder is looked at. A pinned program is started only while its file has the pinned
    /// hash, checked at every start; one that does not is refused there, and its engines do not
    /// fall back to anything else.
    pub fn with_pinned_plugins(self, pins: &crate::plugins::pins::Pins, folder: &Path) -> Self {
        let states = crate::plugins::choice::states(
            pins,
            Some(folder),
            None,
            None,
            &crate::plugins::installed::AppBuild::this(),
        );
        self.with_plugin_states(&states)
    }

    /// These engines with what [`crate::plugins::choice::states`] decided for each plugin of
    /// ours: the build it chose, started only while its file has the hash that names it; or,
    /// when a plugin has builds here and none may be started (withdrawn, another protocol),
    /// engines that say why. Neither falls back to anything else.
    pub fn with_plugin_states(mut self, states: &[crate::plugins::choice::PluginState]) -> Self {
        for state in states {
            if let Some(chosen) = &state.chosen {
                let plugin = crate::plugins::pinned_plugin(&chosen.program, &chosen.sha256);
                for engine in &chosen.engines {
                    self = self.with_plugin(Arc::new(plugin.driver(engine)));
                }
            } else if let Some(why) = state.message() {
                let says_why = |engine: &String| {
                    Arc::new(crate::plugins::choice::RefusedPlugin {
                        engine: engine.clone(),
                        why: why.clone(),
                    })
                };
                if let Some(refused) = state.refused.first() {
                    for engine in &refused.engines {
                        let alone = self.driver(engine).is_none();
                        self = self.with_plugin(says_why(engine));
                        if alone {
                            self.unavailable.insert(engine.clone());
                        }
                    }
                } else if let Some(missing) = &state.missing {
                    // Not installed is not refused: an engine whose driver is compiled in is
                    // still served by it. One served only by its plugin says which file is
                    // missing, instead of "engine not available".
                    for engine in &missing.engines {
                        if self.driver(engine).is_none() {
                            self = self.with_driver(says_why(engine));
                            self.unavailable.insert(engine.clone());
                        }
                    }
                }
            }
        }
        self
    }

    pub fn get(&self, engine: Engine) -> Option<Arc<dyn Driver>> {
        self.driver(engine.as_str())
    }

    /// The driver of an engine by the name the configuration uses. An engine served only by a
    /// plugin has no other name here.
    pub fn driver(&self, engine: &str) -> Option<Arc<dyn Driver>> {
        self.drivers.get(engine).cloned()
    }

    /// Creates an empty database file for an embedded engine (SQLite, DuckDB, and H2 and HSQLDB
    /// through the JDBC bridge, given the URL the core builds), through that engine's driver. An
    /// existing file is never touched.
    pub async fn create_file_database(
        &self,
        engine: Engine,
        path: &std::path::Path,
    ) -> Result<(), DriverError> {
        let not_a_file = || DriverError::Other(format!("{} is not a file", engine.as_str()));
        match engine {
            Engine::Sqlite | Engine::Duckdb | Engine::H2 | Engine::Hsqldb => {}
            Engine::Postgres
            | Engine::Mysql
            | Engine::Mariadb
            | Engine::Sqlserver
            | Engine::Mongodb
            | Engine::Clickhouse
            | Engine::Redis
            | Engine::Trino
            | Engine::Presto
            | Engine::Oracle
            | Engine::Firebird
            | Engine::Libsql
            | Engine::Cassandra
            | Engine::Tdengine
            | Engine::Orientdb
            | Engine::Couchbase
            | Engine::Surrealdb
            | Engine::Harper
            | Engine::Flightsql
            | Engine::Dremio
            | Engine::Gizmosql
            | Engine::Neo4j
            | Engine::Elasticsearch
            | Engine::Couchdb
            | Engine::Opensearch
            | Engine::Solr
            | Engine::Meilisearch
            | Engine::Databend
            | Engine::Spanner
            | Engine::Firestore
            | Engine::Hive
            | Engine::Spark
            | Engine::Kyuubi
            | Engine::Impala
            | Engine::External => {
                return Err(not_a_file());
            }
        }
        let driver = self.get(engine).ok_or_else(not_a_file)?;
        let Some(database) = path.to_str() else {
            return Err(DriverError::Other(format!(
                "{} is not a path this engine can be given",
                path.display()
            )));
        };
        if crate::jdbc::is_bridged(engine) {
            // The bridge creates the database its URL names (ADR-059).
            let url = crate::jdbc::file_url(engine, database).map_err(DriverError::Other)?;
            return driver.create_database(&url).await;
        }
        driver.create_database(database).await
    }
}

/// An engine served by a plugin, next to the driver compiled in for what a plugin cannot do:
/// a database on another machine (ADR-018) runs through the core's own tunnel, which cannot be
/// handed to another process (ADR-041).
struct ThroughPlugin {
    plugin: Arc<dyn Driver>,
    own: Arc<dyn Driver>,
}

#[async_trait::async_trait]
impl Driver for ThroughPlugin {
    fn engine(&self) -> &str {
        self.plugin.engine()
    }

    async fn connect(&self, params: &ConnectParams) -> Result<Box<dyn Connection>, DriverError> {
        if params.remote.is_some() {
            self.own.connect(params).await
        } else {
            self.plugin.connect(params).await
        }
    }

    async fn create_database(&self, database: &str) -> Result<(), DriverError> {
        self.plugin.create_database(database).await
    }
}

/// An engine's dialect: the core's own, found by the engine's name and never asked of its
/// driver (ADR-041). What splits, classifies and guards a statement reads SQL with it.
pub fn dialect_of(engine: Engine) -> Option<Arc<dyn Dialect>> {
    spelaion_dialect::for_engine(engine.as_str())
}

/// Creates an empty database file for an embedded engine (SQLite, DuckDB) with the engines
/// that ship with SpelaionDB. An existing file is never touched.
pub async fn create_file_database(
    engine: Engine,
    path: &std::path::Path,
) -> Result<(), DriverError> {
    Engines::builtin().create_file_database(engine, path).await
}

/// A built-in engine's driver, for this crate's own tests: they name no driver crate.
#[cfg(test)]
pub(crate) fn test_driver(engine: Engine) -> Arc<dyn Driver> {
    Engines::builtin()
        .get(engine)
        .expect("every engine of the configuration is built in")
}

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    /// The database password must be asked for. If `save_to` has a value, it is the keychain
    /// entry to store it in if the user wants to remember it.
    #[error("the database password is required")]
    PasswordRequired { save_to: Option<String> },

    #[error("engine not available: {0}")]
    UnknownEngine(String),

    /// The connection's engine is served by a plugin that is not part of SpelaionDB, and the
    /// user added none that serves it (ADR-055, point 9): nothing is offered, it stops here.
    #[error(
        "this connection needs the engine {engine:?}, which is not part of SpelaionDB, and none of the plugins you added serves it: it was not opened"
    )]
    ExternalEngineMissing { engine: String },

    #[error("{0}")]
    Tunnel(#[from] SshError),

    #[error("{0}")]
    Kube(#[from] KubeError),

    /// The network profile's program did not let the route open (ADR-076). This text never has
    /// what the program wrote: [`OpenError::shown`] does.
    #[error("{0}")]
    Before(#[from] BeforeError),

    #[error("{0}")]
    Driver(#[from] DriverError),

    /// The database did not finish connecting within the connection's `connect_timeout`.
    #[error("the database did not answer in {} s", after.as_secs())]
    Timeout { after: Duration },

    /// The session opened but could not be set up as its connection says (ADR-037); it was
    /// closed again.
    #[error("{0}")]
    Setup(#[from] SetupError),

    /// The connection is read-only, or the session only reads, and its server does not enforce
    /// the barrier that relies on (SDB-169); it was closed again.
    #[error("{0}")]
    NoReadOnlyBarrier(String),

    /// A folder of files could not be set up to be read alone (SDB-316); it was closed again.
    #[error("{0}")]
    FileFolder(String),

    /// The connection allows MySQL's cleartext password plugin on a route the password could be
    /// read on (SDB-396); the driver was never called.
    #[error("{0}")]
    Cleartext(String),

    /// The server is one SpelaionDB does not use, as it says right after connecting: GizmoSQL's
    /// SQLite backend, which runs every statement twice (SDB-473). The connection was closed
    /// before anything ran on it.
    #[error("{0}")]
    RefusedServer(String),
}

impl OpenError {
    /// The error for the person who connects, with what a network profile's program wrote
    /// (ADR-076, point 6). Never for a log, a history, an audit or an agent: `to_string` is
    /// what goes there.
    pub fn shown(&self) -> String {
        match self {
            OpenError::Before(e) => e.shown(),
            OpenError::PasswordRequired { .. }
            | OpenError::UnknownEngine(_)
            | OpenError::ExternalEngineMissing { .. }
            | OpenError::Tunnel(_)
            | OpenError::Kube(_)
            | OpenError::Driver(_)
            | OpenError::Timeout { .. }
            | OpenError::Setup(_)
            | OpenError::NoReadOnlyBarrier(_)
            | OpenError::FileFolder(_)
            | OpenError::Cleartext(_)
            | OpenError::RefusedServer(_) => self.to_string(),
        }
    }
}

/// A direct route a network profile's program prepared (ADR-076): nothing of ours is open. It
/// is pooled like a tunnel, so the program does not run again while a session uses the route.
struct PreparedRoute;

/// An SSH tunnel in the pool, with the secrets of the opening that made it: who shares it was not
/// asked for them and must hide them all the same (SDB-810). Both live as long as a connection
/// uses the tunnel.
struct PooledTunnel {
    tunnel: Weak<Tunnel>,
    secrets: Weak<Redactor>,
}

/// An open SSH tunnel as a connection holds it.
struct SharedTunnel {
    tunnel: Arc<Tunnel>,
    /// Held for whoever shares the tunnel later ([`PooledTunnel::share`]).
    #[allow(dead_code)]
    opened_with: Arc<Redactor>,
}

/// Open tunnels, shared between connections (ADR-004): two tabs against the same database,
/// or two databases behind the same bastion, use a single SSH chain. It only keeps weak
/// references: the tunnel closes when its last connection closes.
#[derive(Default)]
pub struct TunnelPool {
    tunnels: tokio::sync::Mutex<HashMap<TunnelPoolKey, PooledTunnel>>,
    /// Kubernetes tunnels (ADR-015), shared the same way.
    kube: tokio::sync::Mutex<HashMap<String, Weak<KubeTunnel>>>,
    /// Direct routes a profile's program prepared (ADR-076), shared the same way.
    prepared: tokio::sync::Mutex<HashMap<String, Weak<PreparedRoute>>>,
    /// One opening at a time of each route with a `[before]`, by its key: its program may take
    /// minutes, and the pool's own locks are not held meanwhile.
    openings: Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
    before: BeforeRuns,
    /// Whether the app is ending: what was opening is given up and nothing more opens (SDB-826).
    ended: watch::Sender<bool>,
}

impl TunnelPool {
    pub fn new() -> Self {
        Self::default()
    }

    /// Live tunnels that are up.
    pub async fn active(&self) -> usize {
        let ssh = self
            .tunnels
            .lock()
            .await
            .values()
            .filter_map(|t| t.tunnel.upgrade())
            .filter(|t| is_up(&t.state().borrow()))
            .count();
        let kube = self
            .kube
            .lock()
            .await
            .values()
            .filter_map(Weak::upgrade)
            .filter(|t| is_up(&t.state().borrow()))
            .count();
        ssh + kube
    }

    /// Closes every tunnel: stops each `kubectl port-forward`, each hop's command and each AWS
    /// SSM session, with every process they started, and waits for them to exit. Processes
    /// outlive a program that exits without dropping its pool (Tauri ends with
    /// `process::exit`), so the app calls this when it is about to exit. A route that is still
    /// opening is given up, whatever it waits for, and none opens after this.
    pub async fn close_all(&self) {
        // Before the openings are given up: each one forgets its program without waiting for it.
        let programs = self.before.take();
        // An opening holds the pool while it connects, and it may be waiting for the answer to a
        // question whose window is gone (SDB-826).
        self.ended.send_replace(true);
        let ssh: Vec<Arc<Tunnel>> = self
            .tunnels
            .lock()
            .await
            .drain()
            .filter_map(|(_, t)| t.tunnel.upgrade())
            .collect();
        let kube: Vec<Arc<KubeTunnel>> = self
            .kube
            .lock()
            .await
            .drain()
            .filter_map(|(_, t)| t.upgrade())
            .collect();
        // All at once: a program that cannot be ended is waited for some seconds, and the app
        // closes after this (SDB-825).
        let programs = programs.iter().map(|program| {
            program.kill();
            program.wait_gone(ProcessTree::STOP_WAIT).boxed()
        });
        let ssh = ssh.iter().map(|tunnel| tunnel.close().boxed());
        let kube = kube.iter().map(|tunnel| tunnel.close().boxed());
        join_all(programs.chain(ssh).chain(kube)).await;
    }

    /// What `opening` gives, unless the app ends first: it is dropped then, which stops what it
    /// had started.
    async fn until_ended<T>(
        &self,
        opening: impl Future<Output = Result<T, OpenError>>,
    ) -> Result<T, OpenError> {
        let mut pool = self.ended.subscribe();
        let ended = async {
            let _ = pool.wait_for(|ended| *ended).await;
        };
        tokio::select! {
            biased;
            () = ended => Err(SshError::Cancelled.into()),
            opened = opening => opened,
        }
    }

    /// The turn to open the route `key`, kept until it is dropped.
    async fn opening(&self, key: String) -> tokio::sync::OwnedMutexGuard<()> {
        let turn = {
            let mut openings = self.openings.lock().expect("lock poisoned");
            openings.retain(|_, turn| turn.strong_count() > 0);
            match openings.get(&key).and_then(Weak::upgrade) {
                Some(turn) => turn,
                None => {
                    let turn = Arc::new(tokio::sync::Mutex::new(()));
                    openings.insert(key, Arc::downgrade(&turn));
                    turn
                }
            }
        };
        turn.lock_owned().await
    }

    /// A direct route: `before` runs unless a session already uses it.
    async fn get_or_prepare(
        &self,
        key: String,
        before: &ResolvedBefore,
        redactor: &Redactor,
    ) -> Result<Arc<PreparedRoute>, BeforeError> {
        let _turn = self.opening(key.clone()).await;
        {
            let mut prepared = self.prepared.lock().await;
            prepared.retain(|_, route| route.strong_count() > 0);
            if let Some(route) = prepared.get(&key).and_then(Weak::upgrade) {
                return Ok(route);
            }
        }
        run_before(before, redactor, &self.before).await?;
        let route = Arc::new(PreparedRoute);
        self.prepared
            .lock()
            .await
            .insert(key, Arc::downgrade(&route));
        Ok(route)
    }

    /// A Kubernetes tunnel, running `before` first when a new one is started.
    async fn get_or_prepare_kube(
        &self,
        key: String,
        spec: &spelaion_config::ResolvedKubernetes,
        before: Option<&ResolvedBefore>,
        redactor: &Redactor,
    ) -> Result<Arc<KubeTunnel>, BeforeError> {
        let Some(before) = before else {
            return Ok(self.get_or_start_kube(key, spec).await);
        };
        let _turn = self.opening(key.clone()).await;
        let open = self.kube.lock().await.get(&key).and_then(Weak::upgrade);
        if let Some(tunnel) = open
            && reusable(&tunnel.state().borrow())
        {
            return Ok(tunnel);
        }
        run_before(before, redactor, &self.before).await?;
        Ok(self.get_or_start_kube(key, spec).await)
    }

    async fn get_or_start_kube(
        &self,
        key: String,
        spec: &spelaion_config::ResolvedKubernetes,
    ) -> Arc<KubeTunnel> {
        let mut tunnels = self.kube.lock().await;
        tunnels.retain(|_, t| t.strong_count() > 0);
        if let Some(tunnel) = tunnels.get(&key).and_then(Weak::upgrade)
            && reusable(&tunnel.state().borrow())
        {
            return tunnel;
        }
        // Down, closed or missing: a new one (a downed tunnel is never restarted on its own).
        let tunnel = Arc::new(KubeTunnel::new(spec.clone()));
        tunnels.insert(key, Arc::downgrade(&tunnel));
        tunnel
    }

    /// An SSH tunnel, running `before` first when a new one is opened.
    async fn get_or_prepare_ssh(
        &self,
        key: TunnelPoolKey,
        spec: &TunnelSpec,
        known_hosts: &KnownHosts,
        ui: Arc<dyn Interaction>,
        before: Option<&ResolvedBefore>,
        secrets: &Arc<Redactor>,
    ) -> Result<SharedTunnel, OpenError> {
        let Some(before) = before else {
            return Ok(self
                .get_or_connect(key, spec, known_hosts, ui, secrets)
                .await?);
        };
        let _turn = self.opening(format!("{key:?}")).await;
        if let Some(open) = self
            .tunnels
            .lock()
            .await
            .get(&key)
            .and_then(|t| t.share(secrets))
        {
            return Ok(open);
        }
        run_before(before, secrets, &self.before).await?;
        Ok(self
            .get_or_connect(key, spec, known_hosts, ui, secrets)
            .await?)
    }

    async fn get_or_connect(
        &self,
        key: TunnelPoolKey,
        spec: &TunnelSpec,
        known_hosts: &KnownHosts,
        ui: Arc<dyn Interaction>,
        secrets: &Arc<Redactor>,
    ) -> Result<SharedTunnel, SshError> {
        let mut tunnels = self.tunnels.lock().await;
        tunnels.retain(|_, t| t.tunnel.strong_count() > 0);
        if let Some(open) = tunnels.get(&key).and_then(|t| t.share(secrets)) {
            return Ok(open);
        }
        // Down, closed or missing: a new one (a downed tunnel is never reopened on its own).
        let tunnel = Arc::new(Tunnel::connect(spec, known_hosts, ui).await?);
        let pooled = PooledTunnel {
            tunnel: Arc::downgrade(&tunnel),
            secrets: Arc::downgrade(secrets),
        };
        tunnels.insert(key, pooled);
        Ok(SharedTunnel {
            tunnel,
            opened_with: secrets.clone(),
        })
    }
}

impl PooledTunnel {
    /// This tunnel for another opening, whose `secrets` learn its own; `None` when it can serve
    /// no more.
    fn share(&self, secrets: &Redactor) -> Option<SharedTunnel> {
        let tunnel = self.tunnel.upgrade()?;
        let opened_with = self.secrets.upgrade()?;
        if !reusable(&tunnel.state().borrow()) {
            return None;
        }
        secrets.learn(&opened_with);
        Some(SharedTunnel {
            tunnel,
            opened_with,
        })
    }
}

fn is_up(state: &TunnelState) -> bool {
    match state {
        TunnelState::Up => true,
        TunnelState::Opening | TunnelState::Down { .. } | TunnelState::Closed => false,
    }
}

/// Whether a pooled tunnel can serve another connection: one still opening ends up or fails
/// on its own (a Kubernetes tunnel is pooled before its first kubectl listens); one down or
/// closed is never reused, nor reopened (ADR-007).
fn reusable(state: &TunnelState) -> bool {
    match state {
        TunnelState::Opening | TunnelState::Up => true,
        TunnelState::Down { .. } | TunnelState::Closed => false,
    }
}

/// Programs run on a tunnel's last hop, for drivers that talk to a program there (SQLite
/// on a server, ADR-018). The tunnel stays open while the program runs.
struct TunnelCommand(Arc<Tunnel>);

#[async_trait::async_trait]
impl RemoteCommand for TunnelCommand {
    async fn start(&self, command: &str) -> Result<RemoteProcess, DriverError> {
        let exec = self
            .0
            .exec(command)
            .await
            .map_err(|e| DriverError::Connection(e.to_string()))?;
        Ok(RemoteProcess {
            stdin: exec.stdin,
            stdout: exec.stdout,
            control: Arc::new(TunnelSignals(exec.control)),
        })
    }
}

struct TunnelSignals(RemoteSignals);

#[async_trait::async_trait]
impl RemoteControl for TunnelSignals {
    async fn interrupt(&self) -> Result<(), DriverError> {
        self.0
            .interrupt()
            .await
            .map_err(|e| DriverError::Connection(e.to_string()))
    }
}

/// What is needed besides the resolved configuration.
pub struct OpenOptions {
    /// Shared tunnels (one per process: the app, the MCP…).
    pub tunnels: Arc<TunnelPool>,
    pub known_hosts: KnownHosts,
    /// Tunnel dialogs (unknown host, passphrase, 2FA).
    pub interaction: Arc<dyn Interaction>,
    /// Password typed by the user, if `ResolvedConnection::password` is `Prompt`.
    pub password: Option<Secret>,
    /// The session only reads (agents' reads, streaming exports): its session setup goes
    /// through the read-only barrier, as on a read-only connection (ADR-037).
    pub read_only_session: bool,
}

/// The tunnel a connection goes through.
enum ActiveTunnel {
    Ssh(SharedTunnel),
    Kube(Arc<KubeTunnel>),
    /// None: a direct route its network profile's program prepared (ADR-076). Held so that the
    /// program does not run again while the route is in use.
    Direct(#[allow(dead_code)] Arc<PreparedRoute>),
}

impl ActiveTunnel {
    /// The tunnel's state; a direct route has none.
    fn state(&self) -> Option<watch::Receiver<TunnelState>> {
        match self {
            ActiveTunnel::Ssh(ssh) => Some(ssh.tunnel.state()),
            ActiveTunnel::Kube(tunnel) => Some(tunnel.state()),
            ActiveTunnel::Direct(_) => None,
        }
    }

    /// Why the end of the tunnel does not reach the database through `local`, from now on.
    async fn failures(&self, local: std::net::SocketAddr) -> Option<ForwardFailures> {
        match self {
            ActiveTunnel::Ssh(ssh) => ssh.tunnel.failures(local),
            ActiveTunnel::Kube(tunnel) => tunnel.failures(local).await,
            ActiveTunnel::Direct(_) => None,
        }
    }

    /// Closes the tunnel if nothing else uses it.
    async fn close_if_last(self) {
        match self {
            ActiveTunnel::Ssh(ssh) if Arc::strong_count(&ssh.tunnel) == 1 => {
                ssh.tunnel.close().await
            }
            ActiveTunnel::Kube(tunnel) if Arc::strong_count(&tunnel) == 1 => tunnel.close().await,
            ActiveTunnel::Ssh(_) | ActiveTunnel::Kube(_) | ActiveTunnel::Direct(_) => {}
        }
    }
}

/// An open connection. The tunnel lives as long as the session.
pub struct OpenConnection {
    // Field order = drop order: first the session, then the tunnel.
    pub session: Session,
    /// What it was opened from. Its `id` is the one it had then: a connection moved to another
    /// folder keeps its open sessions, so who needs its identity asks [`Self::connection_id`],
    /// and who opens or resolves again takes [`Self::resolved_now`].
    pub resolved: ResolvedConnection,
    /// Its identifier since it moved to another folder; `None` if it has not.
    moved: std::sync::RwLock<Option<ConnectionId>>,
    /// What the connection's session setup did (ADR-037).
    pub setup: SetupReport,
    /// For a folder of files (SDB-316), the views made of it and the files left out.
    pub folder: Option<crate::file_folder::FolderReport>,
    tunnel: Option<ActiveTunnel>,
    /// The secrets it was opened with.
    secrets: Arc<Redactor>,
}

/// Whether an open connection can still be used, readable without locking it while a call uses
/// it (SDB-374): its session's health, then its tunnel, then its driver connection. The one
/// place that asks; the first reason found wins, as in `SessionHealth`.
#[derive(Clone)]
pub struct Liveness {
    health: watch::Receiver<crate::SessionHealth>,
    tunnel: Option<watch::Receiver<TunnelState>>,
    connection: Arc<dyn Connection>,
    secrets: Arc<Redactor>,
}

impl Liveness {
    /// Why the connection can no longer be used (ADR-028: it is never used again, and nothing
    /// that ran on it is run again), or `None` while it can.
    pub fn lost(&self) -> Option<String> {
        match &*self.health.borrow() {
            crate::SessionHealth::Alive => {}
            crate::SessionHealth::Lost { reason } => return Some(reason.clone()),
            crate::SessionHealth::IdleClosed { after } => {
                return Some(format!("closed after {} s without use", after.as_secs()));
            }
        }
        if let Some(tunnel) = &self.tunnel {
            match &*tunnel.borrow() {
                TunnelState::Up => {}
                TunnelState::Opening => return Some("its tunnel is not open".into()),
                TunnelState::Down { reason } => {
                    let reason = self.secrets.redact(reason);
                    return Some(format!("its tunnel went down: {reason}"));
                }
                TunnelState::Closed => return Some("its tunnel was closed".into()),
            }
        }
        if self.connection.is_closed() {
            return Some("the connection was closed".into());
        }
        None
    }
}

impl OpenConnection {
    /// The connection's identifier now, which a move to another folder changes.
    pub fn connection_id(&self) -> ConnectionId {
        self.moved
            .read()
            .expect("lock poisoned")
            .clone()
            .unwrap_or_else(|| self.resolved.id.clone())
    }

    /// Its connection moved to `id`: the session goes on as it is, under the new identifier.
    pub fn moved_to(&self, id: ConnectionId) {
        *self.moved.write().expect("lock poisoned") = Some(id);
    }

    /// What it was opened from, under its identifier now.
    pub fn resolved_now(&self) -> ResolvedConnection {
        ResolvedConnection {
            id: self.connection_id(),
            ..self.resolved.clone()
        }
    }

    /// `text`, which its server just said, without the secrets the connection was opened with:
    /// for an answer read right after opening, outside of [`open_connection`] (SDB-810).
    pub fn hide_secrets(&self, text: &str) -> String {
        self.secrets.redact(text)
    }

    /// Why its tunnel went down, if it did, without the secrets it was opened with.
    pub fn tunnel_down(&self) -> Option<String> {
        match &*self.tunnel_state()?.borrow() {
            TunnelState::Down { reason } => Some(self.hide_secrets(reason)),
            TunnelState::Opening | TunnelState::Up | TunnelState::Closed => None,
        }
    }

    /// Tunnel state, if the connection goes through one. The reason it went down is as its end
    /// said it: [`Self::tunnel_down`] is the one to show or log.
    pub fn tunnel_state(&self) -> Option<watch::Receiver<TunnelState>> {
        self.tunnel.as_ref().and_then(ActiveTunnel::state)
    }

    /// What says whether this connection can still be used, to read while a call holds it.
    pub fn liveness(&self) -> Liveness {
        Liveness {
            health: self.session.health(),
            tunnel: self.tunnel_state(),
            connection: self.session.connection().clone(),
            secrets: self.secrets.clone(),
        }
    }

    /// Closes the session and, if it was the last one using the tunnel, the tunnel too.
    pub async fn close(self) {
        let OpenConnection {
            session, tunnel, ..
        } = self;
        drop(session);
        if let Some(tunnel) = tunnel {
            tunnel.close_if_last().await;
        }
    }
}

/// What the sessions opened with [`OpenOptions::read_only_session`] run, which decides what the
/// server must hold for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadsFor {
    /// What a user or an agent wrote: the engine's read-only transaction must stop its writes.
    AnyRead,
    /// Only [`crate::data_search`], whose statements the core writes (ADR-091).
    DataSearch,
}

/// Opens the connection: if it has a tunnel, opens it first and connects the driver to its
/// local end, keeping the real host name to verify TLS.
pub async fn open_connection(
    resolved: ResolvedConnection,
    engines: &Engines,
    options: OpenOptions,
    results: Arc<ResultStore>,
) -> Result<OpenConnection, OpenError> {
    open_for(resolved, engines, options, results, ReadsFor::AnyRead).await
}

/// Opens the session of its own a data search runs in, for reads only whatever `options` says.
/// It also opens on a server whose read-only transaction holds nothing where the search was
/// checked to need none ([`crate::ServerFamily::searches_without_read_only_transaction`]); any
/// other read is still refused on that session. A read-only connection is refused there as
/// always.
pub async fn open_data_search_connection(
    resolved: ResolvedConnection,
    engines: &Engines,
    options: OpenOptions,
    results: Arc<ResultStore>,
) -> Result<OpenConnection, OpenError> {
    let options = OpenOptions {
        read_only_session: true,
        ..options
    };
    open_for(resolved, engines, options, results, ReadsFor::DataSearch).await
}

/// Whatever way a session opens it passes by here, so why it did not open, and what its setup
/// skipped, never hold a secret (SDB-810).
async fn open_for(
    resolved: ResolvedConnection,
    engines: &Engines,
    options: OpenOptions,
    results: Arc<ResultStore>,
    reads_for: ReadsFor,
) -> Result<OpenConnection, OpenError> {
    let secrets = open_secrets::of_opening(&resolved, options.password.as_ref());
    let options = OpenOptions {
        interaction: open_secrets::recording(options.interaction, &secrets),
        ..options
    };
    match open_with(resolved, engines, options, results, reads_for, &secrets).await {
        Ok(mut open) => {
            open.setup.skipped = std::mem::take(&mut open.setup.skipped)
                .into_iter()
                .map(|skipped| open_secrets::skipped(skipped, &secrets))
                .collect();
            Ok(open)
        }
        Err(error) => Err(open_secrets::hidden(error, &secrets)),
    }
}

async fn open_with(
    resolved: ResolvedConnection,
    engines: &Engines,
    options: OpenOptions,
    results: Arc<ResultStore>,
    reads_for: ReadsFor,
    secrets: &Arc<Redactor>,
) -> Result<OpenConnection, OpenError> {
    let driver = engines.driver_for(&resolved)?;
    let dialect = engines.dialect_for(&resolved)?;
    if let Password::Prompt { save_to } = &resolved.password
        && options.password.is_none()
    {
        return Err(OpenError::PasswordRequired {
            save_to: save_to.clone(),
        });
    }
    let mut params = resolved.connect_params(options.password);
    // Said before a tunnel or a port-forward is started for nothing; `connect_through` asks
    // again, the one gate every connection goes through (SDB-396).
    if let Some(reason) = crate::cleartext::refusal(&resolved, &params) {
        return Err(OpenError::Cleartext(reason));
    }
    crate::mongodb_srv::resolve(&resolved, &mut params).await?;
    let tunnel = start_tunnel(
        &resolved,
        &mut params,
        &options.tunnels,
        &options.known_hosts,
        options.interaction,
        secrets,
    )
    .await?;

    let failures = match (&tunnel, params.connect_addr) {
        (Some(tunnel), Some(local)) => tunnel.failures(local).await,
        (Some(_), None) | (None, _) => None,
    };
    let connection = connect_through(driver.as_ref(), &resolved, &params, failures).await?;
    // ADR-079, point 5: an engine read as standard SQL gets none of the data changes the core
    // would write or bind, whatever its plugin declares (SDB-548).
    let standard_reading = engines.standard_reading_of(&resolved);
    let connection = match &standard_reading {
        Some(engine) => crate::standard_reading::limit(engine.clone(), connection),
        None => connection,
    };
    // A folder of files: before anything else runs, its session is set up to read that folder
    // alone, and locked (SDB-316). Only on the in-memory, read-only database the resolver made.
    let folder = match &resolved.file_folder {
        None => None,
        Some(path) => {
            if !(params.read_only && params.database == ":memory:") {
                return Err(OpenError::FileFolder(
                    "a folder of files is opened only as a read-only in-memory database".into(),
                ));
            }
            let report = crate::file_folder::prepare(connection.as_ref(), dialect.as_ref(), path)
                .await
                .map_err(OpenError::FileFolder)?;
            Some(report)
        }
    };
    // Which server of PostgreSQL's or MySQL's protocol this is decides which of its barriers
    // can be relied on (SDB-169, SDB-170): it is asked to the server, never taken from the file
    // or the plugin.
    let family = crate::server_family::read_family(connection.as_ref(), dialect.name()).await;
    // Oracle's barrier is the database's (ADR-092): a user it keeps read-only, in a database with
    // no way for that user's code to reach a writable session. It is read here, right after connect
    // and before the session setup (the ROLLBACK probe of ADR-037), only for a session that will
    // be used read-only — a read-only connection or an agent's read. A plain writable editing
    // session needs no barrier. `Some` names why the session is not safely read-only.
    let oracle_barrier = if resolved.engine == Engine::Oracle
        && (resolved.params.read_only || options.read_only_session)
    {
        crate::readonly::OracleBarrier::Checked(
            crate::readonly::oracle_read_only(connection.as_ref()).await,
        )
    } else {
        crate::readonly::OracleBarrier::NotChecked
    };
    // Every result of the session is masked as its connection says (ADR-051).
    let mut session = Session::new(connection, dialect, results)
        .with_masking(crate::masking::MaskPolicy::new(&resolved.masking))
        // What an agent sends may call only listed functions, and these (ADR-072).
        .with_agent_functions(crate::AgentFunctions::new(&resolved.mcp.functions))
        // A read-only connection runs only reads, settings and transaction control (ADR-053).
        .with_read_only(resolved.params.read_only)
        .with_oracle_barrier(oracle_barrier.clone())
        // ...and an engine read as standard SQL edits no rows (ADR-079, point 5).
        .with_standard_reading(standard_reading);
    session = session.with_transaction_pooler(
        resolved
            .params
            .options
            .get(spelaion_config::engine_options::POOLER)
            .map(String::as_str)
            == Some("transaction"),
    );
    if let Some(names) = &resolved.databases {
        session = session.with_shown_databases(
            names,
            &resolved.params.database,
            matches!(resolved.engine, Engine::Mysql | Engine::Mariadb),
        );
    }
    let refusal = family
        .as_ref()
        .and_then(|family| {
            let read_only = resolved
                .params
                .read_only
                .then(|| family.read_only_sessions_refusal())
                .flatten();
            let reads = options
                .read_only_session
                .then(|| match reads_for {
                    ReadsFor::AnyRead => family.read_only_transactions_refusal(),
                    ReadsFor::DataSearch => family.data_search_refusal(),
                })
                .flatten();
            read_only.or(reads)
        })
        // A read-only Oracle connection that does not pass the barrier does not open. An agent's
        // read session instead opens and is refused at its gate (by the session's barrier state),
        // so the agent layer reports a code of its own with retry: false and audits it. Only
        // Oracle has this barrier: for every other engine `oracle_barrier` stays `NotChecked`, and
        // a read-only connection or an agent read must not be refused by it (SDB-476).
        .or_else(|| {
            (resolved.engine == Engine::Oracle && resolved.params.read_only)
                .then(|| oracle_barrier.refusal())
                .flatten()
        });
    if let Some(family) = family {
        session = session.with_server_family(family);
    }
    if let Some(file) = database_file(&resolved).await {
        session = session.with_database_file(file);
    }
    session.health_handle().hide(secrets.clone());
    // A tunnel that goes down takes its sessions with it (ADR-028).
    if let Some(state) = tunnel.as_ref().and_then(ActiveTunnel::state) {
        session.health_handle().watch_tunnel(state);
    }
    // The session starts as its connection says, every time it opens (ADR-037).
    let restricted = options.read_only_session || setup_is_restricted(&resolved);
    let mut open = OpenConnection {
        session,
        resolved,
        moved: std::sync::RwLock::new(None),
        setup: SetupReport::default(),
        folder,
        tunnel,
        secrets: secrets.clone(),
    };
    // A read-only connection, or a session that only reads, on a server that would not keep
    // it from writing: refused before anything of the connection's runs.
    if let Some(reason) = refusal {
        open.close().await;
        return Err(OpenError::NoReadOnlyBarrier(reason));
    }
    match finish_session_setup(&open.session, &open.resolved, restricted).await {
        Ok(report) => open.setup = report,
        Err(error) => {
            open.close().await;
            return Err(error);
        }
    }
    // Scripts split as the session reads text: its sql_mode, setup included (SDB-161).
    open.session.refresh_sql_mode().await;
    Ok(open)
}

/// Applies the setup and verifies the server's read-only mode for opening and testing.
pub(crate) async fn finish_session_setup(
    session: &Session,
    resolved: &ResolvedConnection,
    restricted: bool,
) -> Result<SetupReport, OpenError> {
    let report = apply_session_setup(session, resolved, restricted).await?;
    stays_in_its_database(session, resolved).await?;
    // The server must say the session is read-only now (SDB-170): one that accepted the
    // statement and stayed writable gets no read-only connection, whatever it calls itself.
    let engine = session.dialect().name();
    if resolved.params.read_only
        && crate::session_setup::read_only_is_read_back(engine)
        && !crate::server_family::read_only_confirmed(session.connection().as_ref(), engine).await
    {
        return Err(OpenError::NoReadOnlyBarrier(
            "read-only mode is not available on this server: it accepted the session's              read-only mode and its session is still writable"
                .into(),
        ));
    }
    Ok(report)
}

/// A SQL Server connection that opens several databases opens each in a session of its own,
/// logged into it (ADR-094 point 4): a setup that moved the session (`USE`, also from dynamic
/// SQL) fails it. Asked to the server, never read from the setup's text. Nothing to ask when
/// the connection has no setup or opens only its own database, or off SQL Server.
async fn stays_in_its_database(
    session: &Session,
    resolved: &ResolvedConnection,
) -> Result<(), OpenError> {
    if resolved.engine != spelaion_config::Engine::Sqlserver
        || matches!(
            resolved.other_databases,
            spelaion_config::OtherDatabases::None
        )
        || resolved.session.setup.is_none()
    {
        return Ok(());
    }
    let expected = resolved.params.database.clone();
    let found = session.connection().current_database().await?;
    match found {
        // SQL Server's names, as the server compares them by default (ADR-094 point 2).
        Some(found) if found.eq_ignore_ascii_case(&expected) => Ok(()),
        Some(found) => Err(SetupError::MovedDatabase { expected, found }.into()),
        None => Err(SetupError::MovedDatabase {
            expected,
            found: "no database".into(),
        }
        .into()),
    }
}

/// Opens the tunnel a connection goes through, if any, after the program its network profile
/// runs first (ADR-076), and points `params` at its local end:
/// `connect_addr` for a database reached through a forward, `remote` for a SQLite file on the
/// last hop (ADR-018). Tunnels come from the shared pool.
async fn start_tunnel(
    resolved: &ResolvedConnection,
    params: &mut ConnectParams,
    tunnels: &TunnelPool,
    known_hosts: &KnownHosts,
    interaction: Arc<dyn Interaction>,
    // What the program writes is redacted as the connection test's texts are.
    redactor: &Arc<Redactor>,
) -> Result<Option<ActiveTunnel>, OpenError> {
    let before = resolved.before.as_ref();
    let opening = async {
        let tunnel = match (&resolved.tunnel, &resolved.kubernetes) {
            (None, None) => match before {
                None => None,
                Some(before) => {
                    let key = format!("{:?}|{before:?}", resolved.id.source);
                    let route = tunnels.get_or_prepare(key, before, redactor).await?;
                    Some(ActiveTunnel::Direct(route))
                }
            },
            // Kubernetes: the connection's port is the remote port of the resource (ADR-015).
            // The configuration never has both: an SSH tunnel would be ignored here.
            (_, Some(kubernetes)) => {
                let key = format!("{:?}|{kubernetes:?}|{before:?}", resolved.id.source);
                let tunnel = tunnels
                    .get_or_prepare_kube(key, kubernetes, before, redactor)
                    .await?;
                params.connect_addr = Some(tunnel.forward(params.port).await?);
                Some(ActiveTunnel::Kube(tunnel))
            }
            (Some(resolved_tunnel), None) => {
                let spec = tunnel_spec(resolved_tunnel);
                let key = tunnel_pool_key(resolved.id.source, resolved_tunnel, before);
                let known_hosts = team_known_hosts(resolved_tunnel, known_hosts);
                let shared = tunnels
                    .get_or_prepare_ssh(key, &spec, &known_hosts, interaction, before, redactor)
                    .await?;
                let tunnel = &shared.tunnel;
                if resolved.engine == Engine::Sqlite {
                    // The file is on the last hop: its sqlite3 is run there (ADR-018).
                    params.remote = Some(remote_sqlite(tunnel, resolved));
                } else {
                    let port = match resolved.local_port {
                        spelaion_config::LocalPort::Any => LocalPort::Any,
                        spelaion_config::LocalPort::Fixed(port) => LocalPort::Fixed(port),
                        spelaion_config::LocalPort::Range { min, max } => {
                            LocalPort::Range { min, max }
                        }
                    };
                    params.connect_addr = Some(tunnel.forward_on(target(params), port).await?);
                }
                Some(ActiveTunnel::Ssh(shared))
            }
        };
        Ok(tunnel)
    };
    tunnels.until_ended(opening).await
}

/// What [`open_route`] needs: the shared tunnels and their dialogs.
pub struct RouteOptions {
    pub tunnels: Arc<TunnelPool>,
    pub known_hosts: KnownHosts,
    pub interaction: Arc<dyn Interaction>,
}

/// The way to a connection's database without a session of ours: the address a program of the
/// user's machine connects to (the native backup tools, ADR-049). The tunnel stays open while
/// the route lives.
pub struct Route {
    /// Where to connect: the tunnel's local end, or the connection's own host and port.
    pub host: String,
    pub port: u16,
    /// The tunnel's local end is used: `host` is `127.0.0.1` and the server's certificate
    /// carries the connection's host name, not this one.
    pub forwarded: bool,
    tunnel: Option<ActiveTunnel>,
}

impl Route {
    /// Closes the tunnel too if nothing else uses it.
    pub async fn close(self) {
        if let Some(tunnel) = self.tunnel {
            tunnel.close_if_last().await;
        }
    }
}

/// Opens a connection's route: its SSH tunnel (hops, a proxy, or a proxy alone), its Kubernetes
/// forward, or nothing, after its network profile's program, from the same pool as its sessions,
/// so an open connection's tunnel is reused. A SQLite file on a server has no address to give.
pub async fn open_route(
    resolved: &ResolvedConnection,
    options: RouteOptions,
) -> Result<Route, OpenError> {
    let secrets = open_secrets::of_opening(resolved, None);
    let options = RouteOptions {
        interaction: open_secrets::recording(options.interaction, &secrets),
        ..options
    };
    route_with(resolved, options, &secrets)
        .await
        .map_err(|error| open_secrets::hidden(error, &secrets))
}

async fn route_with(
    resolved: &ResolvedConnection,
    options: RouteOptions,
    secrets: &Arc<Redactor>,
) -> Result<Route, OpenError> {
    if resolved.engine.is_file() {
        return Err(OpenError::UnknownEngine(format!(
            "{} has no network address",
            resolved.engine.as_str()
        )));
    }
    let mut params = resolved.params.clone();
    crate::mongodb_srv::resolve(resolved, &mut params).await?;
    let tunnel = start_tunnel(
        resolved,
        &mut params,
        &options.tunnels,
        &options.known_hosts,
        options.interaction,
        secrets,
    )
    .await?;
    Ok(match params.connect_addr {
        Some(addr) => Route {
            host: addr.ip().to_string(),
            port: addr.port(),
            forwarded: true,
            tunnel,
        },
        None => Route {
            host: params.host,
            port: params.port,
            forwarded: false,
            tunnel,
        },
    })
}

/// Opens a tunnel and closes it again, to check it from the UI before saving. A typed
/// password (`passwords.hops[i]` for hop `i`, `passwords.proxy`) is used when it would
/// otherwise be asked; unknown hosts and other questions go through `interaction` as usual.
/// Nothing is reused or kept. The profile's `[before]` is not run here:
/// [`crate::test_network_profile`] does.
pub async fn test_tunnel(
    tunnel: &ResolvedTunnel,
    passwords: TunnelPasswords,
    known_hosts: &KnownHosts,
    interaction: Arc<dyn Interaction>,
) -> Result<(), OpenError> {
    let secrets = open_secrets::of_tunnel(tunnel, &passwords);
    let interaction = open_secrets::recording(interaction, &secrets);
    let spec = typed_tunnel_spec(tunnel, passwords);
    let known_hosts = team_known_hosts(tunnel, known_hosts);
    let opened = Tunnel::connect(&spec, &known_hosts, interaction)
        .await
        .map_err(|error| open_secrets::hidden(error.into(), &secrets))?;
    opened.close().await;
    Ok(())
}

/// A tunnel's spec with the passwords typed in a form (`passwords.hops[i]` for hop `i`,
/// `passwords.proxy`) where the file has none to give.
pub(crate) fn typed_tunnel_spec(tunnel: &ResolvedTunnel, passwords: TunnelPasswords) -> TunnelSpec {
    let TunnelPasswords {
        hops: typed_hops,
        proxy: typed_proxy,
    } = passwords;
    let mut typed = typed_hops.into_iter();
    let proxy = tunnel.proxy.as_ref().map(|proxy| {
        let mut spec = proxy_spec(proxy);
        if spec.password.is_none() {
            spec.password = typed_proxy.filter(|s| !s.expose().is_empty());
        }
        spec
    });
    TunnelSpec {
        hops: tunnel
            .hops
            .iter()
            .map(|hop| {
                let mut spec = hop_spec(hop);
                let typed = typed.next().flatten();
                if spec.password.is_none() {
                    spec.password = typed;
                }
                spec
            })
            .collect(),
        proxy,
        ssm: tunnel.ssm.as_ref().map(ssm_spec),
        options: tunnel_options(tunnel),
    }
}

/// What a tunnel file asks of `spelaion-ssh`; passwords to be asked stay `None`.
pub(crate) fn tunnel_spec(tunnel: &ResolvedTunnel) -> TunnelSpec {
    TunnelSpec {
        hops: tunnel.hops.iter().map(hop_spec).collect(),
        proxy: tunnel.proxy.as_ref().map(proxy_spec),
        ssm: tunnel.ssm.as_ref().map(ssm_spec),
        options: tunnel_options(tunnel),
    }
}

/// The teams' reviewed server keys come first (ADR-022): every folder's the resolver gave the
/// tunnel (ADR-075).
pub(crate) fn team_known_hosts(tunnel: &ResolvedTunnel, base: &KnownHosts) -> KnownHosts {
    KnownHosts {
        team_files: tunnel.known_hosts.clone(),
        ..base.clone()
    }
}

/// What tells one pooled SSH tunnel from another: the connection's layer, the folder whose
/// profile it is, the teams' `known_hosts` it is verified against (ADR-075), and its name,
/// settings, proxy, SSM, hops and `[before]`. Two folders' profiles of the same name and
/// settings, or one profile checked against different folders' host keys, are never one chain. Secrets are not
/// part of the key (their Debug is `***`).
#[derive(Debug, PartialEq, Eq, Hash)]
struct TunnelPoolKey {
    profile: String,
    team_hosts: Vec<spelaion_ssh::KnownHostsFile>,
}

fn tunnel_pool_key(
    source: spelaion_config::Source,
    tunnel: &ResolvedTunnel,
    before: Option<&ResolvedBefore>,
) -> TunnelPoolKey {
    let profile = format!(
        "{:?}|{:?}|{}|{:?}|{:?}|{:?}|{:?}|{:?}",
        source,
        tunnel.folder,
        tunnel.name,
        tunnel.options,
        tunnel.proxy,
        tunnel.ssm,
        tunnel.hops,
        before
    );
    TunnelPoolKey {
        profile,
        team_hosts: tunnel.known_hosts.clone(),
    }
}

/// The database's address, as the tunnel's last hop must reach it.
pub(crate) fn target(params: &ConnectParams) -> Target {
    Target {
        host: params.host.clone(),
        port: params.port,
    }
}

/// The file of an embedded database, named so that two connections that open one file name it
/// the same (ADR-069): a local file by its canonical path, whatever spelling the connection
/// used; a SQLite file on a tunnel's last hop by that hop and its path there. `None` for
/// servers, in-memory databases and folders of files.
async fn database_file(resolved: &ResolvedConnection) -> Option<String> {
    if !resolved.engine.is_file() || resolved.file_folder.is_some() {
        return None;
    }
    let path = resolved.params.database.trim();
    if path.is_empty() || path == ":memory:" || path.starts_with("file::memory:") {
        return None;
    }
    match &resolved.tunnel {
        Some(tunnel) => Some(match tunnel.hops.last() {
            Some(hop) => format!("{}@{}:{}:{path}", hop.user, hop.host, hop.port),
            None => format!("{}:{path}", tunnel.name),
        }),
        None => Some(match tokio::fs::canonicalize(path).await {
            Ok(canonical) => canonical.to_string_lossy().into_owned(),
            Err(_) => path.to_string(),
        }),
    }
}

/// SQLite on the tunnel's last hop (ADR-018): its sqlite3 is run there.
pub(crate) fn remote_sqlite(tunnel: &Arc<Tunnel>, resolved: &ResolvedConnection) -> Remote {
    Remote {
        command: Arc::new(TunnelCommand(tunnel.clone())),
        program: resolved.sqlite3.clone(),
    }
}

/// A driver's error as it is shown: one about reaching the server says the system's words once,
/// whichever engine it is (SDB-790); what the server answered stays as it arrived.
fn readable(error: DriverError) -> DriverError {
    match error {
        DriverError::Connection(text) => DriverError::Connection(crate::unreached::said_once(text)),
        DriverError::Database { .. }
        | DriverError::Cancelled
        | DriverError::Decode { .. }
        | DriverError::Other(_) => error,
    }
}

/// How long a driver's error waits for what the end of the tunnel said. An SSH server's and a
/// proxy's answer are there before the driver's connection closes; AWS SSM's plugin and kubectl
/// write theirs on their output, which is read a moment later: up to 0.7 s was measured with the
/// computer busy. Only an opening that already failed waits.
const REASON_WAIT: Duration = Duration::from_secs(2);

/// Connects the driver within the connection's `connect_timeout` (ADR-032). A local file is
/// opened, not connected to: no limit there (DuckDB waits for another process's lock itself).
///
/// `failures` is of the tunnel's forward the driver connects to. The driver only sees its local
/// end close, and some go on trying until the limit, so the first one ends the opening with what
/// the end of the tunnel answered (SDB-800).
pub(crate) async fn connect_through(
    driver: &dyn Driver,
    resolved: &ResolvedConnection,
    params: &ConnectParams,
    mut failures: Option<ForwardFailures>,
) -> Result<Box<dyn Connection>, OpenError> {
    // Before anything reaches the driver: the password is never let out in clear (SDB-396).
    if let Some(reason) = crate::cleartext::refusal(resolved, params) {
        return Err(OpenError::Cleartext(reason));
    }
    // The JDBC bridge's engines get the URL the core builds from the file's path (ADR-059).
    let bridged = crate::jdbc::bridged_params(resolved.engine, params)?;
    let params = bridged.as_ref().unwrap_or(params);
    // A Google engine's credential becomes a token the core signs or holds, sent only to
    // Google's own host; an emulator gets none (ADR-095).
    let google =
        crate::google::prepare(resolved.engine, params, resolved.password_renewal.as_ref())
            .transpose()
            .map_err(|reason| OpenError::Driver(crate::google::refused(reason)))?;
    let (params, renewal) = match google {
        Some(prepared) => (std::borrow::Cow::Owned(prepared.params), prepared.renewal),
        None => (std::borrow::Cow::Borrowed(params), None),
    };
    let params = params.as_ref();
    let connection = if resolved.engine.is_file() && params.remote.is_none() {
        driver.connect(params).await.map_err(readable)?
    } else {
        let after = params.connect_timeout();
        let connecting = async {
            let unreached = async {
                match &mut failures {
                    Some(failures) => failures.next().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                connected = driver.connect(params) => Ok(connected),
                error = unreached => Err(OpenError::Tunnel(error)),
            }
        };
        match tokio::time::timeout(after, connecting).await {
            Ok(connected) => match (connected?, &mut failures) {
                (Ok(connection), _) => connection,
                // The driver's own words are about the local end, which closed.
                (Err(error @ (DriverError::Connection(_) | DriverError::Other(_))), Some(why)) => {
                    return Err(match tokio::time::timeout(REASON_WAIT, why.next()).await {
                        Ok(unreached) => OpenError::Tunnel(unreached),
                        Err(_) => OpenError::Driver(readable(error)),
                    });
                }
                (Err(error), _) => return Err(OpenError::Driver(readable(error))),
            },
            Err(_) => return Err(OpenError::Timeout { after }),
        }
    };
    // A server SpelaionDB does not use, as it says itself: closed before anything runs on it,
    // for opening and for the connection test alike (SDB-473).
    if let Some(reason) = crate::gizmosql::refusal(resolved.engine, connection.as_ref()).await {
        drop(connection);
        return Err(OpenError::RefusedServer(reason));
    }
    // A token the core signed, or read from a reference it reads again, is renewed by the core
    // for as long as the session lives; a plugin that cannot take a renewed one is refused now,
    // not an hour later (ADR-095, point 4).
    let connection = match (renewal, params.password.clone()) {
        (Some(renewal), Some(token)) => crate::google::renewable(connection, renewal, token)
            .await
            .map_err(|reason| OpenError::Driver(crate::google::refused(reason)))?,
        (Some(_), None) | (None, _) => connection,
    };
    Ok(connection)
}

fn proxy_spec(proxy: &ResolvedProxy) -> ProxySpec {
    ProxySpec {
        kind: match proxy.kind {
            ProxyType::Socks5 => ProxyKind::Socks5,
            ProxyType::Socks4 => ProxyKind::Socks4,
            ProxyType::Http => ProxyKind::Http,
        },
        host: proxy.host.clone(),
        port: proxy.port,
        user: proxy.user.clone(),
        // `Prompt`: the tunnel asks through `Interaction` when the proxy needs it.
        password: match &proxy.password {
            Password::Value(secret) => Some(secret.clone()),
            Password::Prompt { .. } | Password::None => None,
        },
    }
}

/// AWS SSM holds no secret: what the profile says, for the AWS CLI (ADR-050).
fn ssm_spec(ssm: &ResolvedSsm) -> SsmSpec {
    SsmSpec {
        target: ssm.target.clone(),
        region: ssm.region.clone(),
        profile: ssm.profile.clone(),
        aws: ssm.aws.clone(),
    }
}

fn tunnel_options(tunnel: &ResolvedTunnel) -> TunnelOptions {
    TunnelOptions {
        keepalive_interval: tunnel.options.keepalive_interval,
        keepalive_count: tunnel.options.keepalive_count,
        connect_timeout: tunnel.options.connect_timeout,
    }
}

fn hop_spec(hop: &ResolvedHop) -> HopSpec {
    HopSpec {
        host: hop.host.clone(),
        port: hop.port,
        user: hop.user.clone(),
        auth: hop
            .auth
            .iter()
            .map(|a| match a {
                SshAuth::Agent => AuthMethod::Agent,
                SshAuth::Key => AuthMethod::Key,
                SshAuth::Password => AuthMethod::Password,
                SshAuth::KeyboardInteractive => AuthMethod::KeyboardInteractive,
            })
            .collect(),
        identity_file: hop.identity_file.clone(),
        // `Prompt`: the tunnel will ask for the password through `Interaction` when needed.
        password: match &hop.password {
            Password::Value(secret) => Some(secret.clone()),
            Password::Prompt { .. } | Password::None => None,
        },
        command: hop.command.clone(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use std::sync::Arc;

    use spelaion_config::{Password, ResolvedHop, ResolvedTunnel, Source, SshAuth, TunnelSettings};

    use super::{TunnelPool, tunnel_pool_key};
    use crate::kube::KubeTunnel;

    /// None ends until all of them are being stopped, so one after another they never would
    /// (SDB-825).
    #[tokio::test]
    async fn the_apps_exit_stops_everything_at_once() {
        let together = Arc::new(tokio::sync::Barrier::new(4));
        let pool = TunnelPool::new();
        let mut open = Vec::new();
        for name in ["one", "another"] {
            let tunnel = Arc::new(KubeTunnel::slow_to_stop(&[5432, 6379], &together).await);
            let pooled = Arc::downgrade(&tunnel);
            pool.kube.lock().await.insert(name.into(), pooled);
            open.push(tunnel);
        }
        let exit = tokio::time::timeout(Duration::from_secs(5), pool.close_all()).await;
        assert!(exit.is_ok(), "one waited for another to stop");
        for tunnel in open {
            assert_eq!(*tunnel.state().borrow(), spelaion_ssh::TunnelState::Closed);
        }
    }

    /// The same profile, `bastion` to `bastion.internal`, from `folder` (none: personal),
    /// checked against these teams' `known_hosts`.
    fn bastion(
        folder: Option<&str>,
        known_hosts: Vec<spelaion_ssh::KnownHostsFile>,
    ) -> ResolvedTunnel {
        ResolvedTunnel {
            before: None,
            name: "bastion".into(),
            hops: vec![ResolvedHop {
                host: "bastion.internal".into(),
                port: 22,
                user: "ops".into(),
                auth: vec![SshAuth::Agent],
                identity_file: None,
                password: Password::None,
                command: None,
            }],
            known_hosts,
            folder: folder.map(PathBuf::from),
            options: TunnelSettings {
                keepalive_interval: Some(Duration::from_secs(30)),
                keepalive_count: 3,
                connect_timeout: Duration::from_secs(10),
            },
            proxy: None,
            ssm: None,
        }
    }

    /// Several folders open (ADR-075): two folders' tunnels of the same name and settings are
    /// two pool entries, and so is one tunnel checked against different folders' host keys,
    /// so no chain is ever verified against another folder's `known_hosts`. One folder: the
    /// same profile is one entry, as before.
    #[test]
    fn two_folders_identical_tunnels_are_two_pool_entries() {
        let key = |source, tunnel: &ResolvedTunnel| tunnel_pool_key(source, tunnel, None);
        let dir =
            std::env::temp_dir().join(format!("spelaion-tunnel-pool-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, host: &str| {
            let path = dir.join(name);
            std::fs::write(&path, format!("{host} ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIC0Cx5aAdFPmIIPx6ZxdIYFKbARZbBbB5NV0QIO3Qdp2\n")).unwrap();
            spelaion_ssh::KnownHostsFile::read(path).unwrap().unwrap()
        };
        let a_hosts = file("a", "bastion.internal");
        let b_hosts = file("b", "bastion.internal");
        let a = bastion(Some("/work/a"), vec![a_hosts.clone()]);
        let b = bastion(Some("/work/b"), vec![b_hosts.clone()]);
        assert_eq!(
            key(Source::Workspace, &a),
            key(Source::Workspace, &a.clone())
        );
        assert_ne!(key(Source::Workspace, &a), key(Source::Workspace, &b));
        // The same reviewed file, another folder's profile: still two.
        let b_with_a_hosts = bastion(Some("/work/b"), vec![a_hosts.clone()]);
        assert_ne!(
            key(Source::Workspace, &a),
            key(Source::Workspace, &b_with_a_hosts)
        );
        // The same file path, different reviewed contents: a new chain is required.
        let updated = bastion(Some("/work/a"), vec![file("a", "another.internal")]);
        assert_ne!(key(Source::Workspace, &a), key(Source::Workspace, &updated));
        let for_a = bastion(None, vec![a_hosts.clone()]);
        let for_personal = bastion(None, vec![a_hosts, b_hosts]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_ne!(
            key(Source::Workspace, &for_a),
            key(Source::User, &for_personal)
        );
        assert_ne!(key(Source::User, &for_a), key(Source::User, &for_personal));
        // The connection's layer still tells them apart, as before.
        assert_ne!(key(Source::Workspace, &for_a), key(Source::User, &for_a));
    }
}
