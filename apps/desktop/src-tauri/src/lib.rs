//! SpelaionDB desktop app: a thin Tauri adapter over `spelaion-core` (ADR-002). There is no
//! database or security logic here: only translation between UI commands and the core.

mod app_lifecycle;
mod approvals;
mod backup;
mod browser;
mod clipboard_text;
mod connection_import;
mod connection_transfer;
mod dashboard;
mod diagnostics;
mod diagram;
mod docs_site;
mod dto;
// The smoke builds' keychain in a file (SDB-538), only with the `e2e` feature.
mod connection_moves;
#[cfg(feature = "e2e")]
mod e2e_keychain;
mod explorer_databases;
mod file_dialog;
mod files;
mod import;
mod interaction;
mod jobs;
mod launch;
mod library;
mod log_viewer;
// Its rule is tested on every system: no pull request's CI builds the app on macOS.
#[cfg(any(target_os = "macos", test))]
mod mac_menu;
mod mcp;
mod notebook;
mod open_folders;
mod panics;
mod plans;
mod plugins;
mod preferences_sync;
mod schema_compare;
mod settings_transfer;
mod startup;
mod table_copy;
mod tasks;
mod tiles;
mod update;
mod update_state;
mod webview_args;
mod windows;

use spelaion_desktop_macros::command;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt;
use spelaion_config::{
    Config, ConnectionDefinition, ConnectionDraft, ConnectionId, ResolvedConnection, Resolver,
    SecretBackend, Source, SystemBackend, TrustStore, default_user_dir, load,
};
use spelaion_core::{
    AppLog, Engines, ExportFormat, ExportOptions, FindQuery, GenericDialect, JobCancel, LogLevel,
    OpenConnection, OpenError, OpenOptions, QueryHistory, ResultId, ResultStore, SessionHealth,
    StartupAction, StartupFailure, StreamExport, TabKeeper, TunnelPool, copy_text, open_connection,
    start_over,
};
use spelaion_driver_api::{Dialect, DriverError, Secret, Value};
use spelaion_ssh::KnownHosts;
use tauri::ipc::{Channel, Response};
use tauri::{AppHandle, Manager, State};
use tauri_specta::Event as _;
use tokio::sync::{Mutex, RwLock};

use crate::dto::*;
use crate::interaction::{AppInteraction, Pending};
use spelaion_driver_api::NameFilter;

/// App state. Sessions are identified by a key the UI chooses: one per editor tab and one
/// for metadata per connection (ADR-004).
struct AppState {
    user_dir: PathBuf,
    /// The app log (SDB-283), which Settings › Logs shows (SDB-31): what the app chooses to
    /// write, scrubbed by the core, never SQL, data or secrets.
    log: AppLog,
    /// The folders the window holds open, each with its own configuration (ADR-075, SDB-500).
    /// The page shows one at a time (`config()`): the last one opened.
    folders: RwLock<open_folders::OpenFolders>,
    /// The shown folder's generation, and whether the page is switching it (SDB-377). Adding
    /// or closing a folder counts as a switch: what a personal connection reads changes.
    folder: app_lifecycle::Folder,
    /// The engines the next connection uses. Swapped whole when the plugins change (ADR-055):
    /// a connection already open keeps the plugin process it has. Read with `engines()`.
    engines: std::sync::RwLock<Arc<Engines>>,
    /// The Plugins page's operations (`plugins.rs`).
    plugins: plugins::PluginOps,
    tunnels: Arc<TunnelPool>,
    results: Arc<ResultStore>,
    /// Each editor tab's result tabs over `results` (SDB-378): what a run replaces, the pins
    /// and the names are the core's.
    result_tabs: Arc<spelaion_core::ResultTabs>,
    /// How the grid shows values (SDB-385), checked and ready: read as each window is served.
    /// Swapped whole when the user changes it.
    display: std::sync::RwLock<Arc<spelaion_core::Display>>,
    plans: Arc<spelaion_core::plan::PlanStore>,
    startup_plan: std::sync::Mutex<Option<String>>,
    /// What this app's own command line asked to open (SDB-397), until the page takes it.
    launch: std::sync::Mutex<launch::LaunchSlot>,
    sessions: Mutex<HashMap<String, DesktopSession>>,
    /// The connections moved to another folder, for sessions that were opening meanwhile.
    moves: connection_moves::MoveLog,
    history: QueryHistory,
    /// Writes the open tabs to the local store on a deadline (ADR-036).
    tabs: TabKeeper,
    /// Whose kept tabs the main window has: nothing is written over any other's (SDB-829).
    window_tabs: spelaion_core::WindowTabs,
    pending: Pending,
    /// Where quitting stands (ADR-031, SDB-377): one phase, changed only by `Quit`'s methods.
    quit: app_lifecycle::Quit,
    /// Every job running (exports, imports, backups, tests, row loads, plugin installs…),
    /// under ids the registry makes, each listed while its command runs (SDB-369, `jobs.rs`).
    jobs: jobs::Jobs,
    /// ER diagrams open in tabs, by the id the UI gave them (ADR-046).
    diagrams: std::sync::Mutex<HashMap<u32, Arc<spelaion_core::ErModel>>>,
    /// Map tiles, fetched and cached by the core under the tile servers' policy (ADR-085).
    tiles: Arc<spelaion_core::tiles::TileCache>,
    /// Schema comparisons, by their job's id, until the page forgets them (ADR-070).
    comparisons: std::sync::Mutex<HashMap<u32, schema_compare::StoredComparison>>,
    /// The process monitor's live dashboards, by monitor session (SDB-192).
    dashboards: dashboard::Dashboards,
    /// The open windows and what each shows (SDB-30, ADR-083): views over this one state.
    windows: windows::Windows,
    /// Agents' writes waiting for the person's approval (ADR-071), in memory only: the core's
    /// board, served on this personal folder's instance port.
    approvals: spelaion_core::approval::Approvals,
}

struct DesktopSession {
    /// The label of the window whose page opened it (SDB-30): closing that window closes it,
    /// and no other window's closing does.
    window: String,
    open: Arc<OpenConnection>,
    /// A prompted password stays in memory only for the lifetime of this session.
    password: Option<Secret>,
    /// Captured when connecting: changing folders must not reattribute an existing tab.
    history_workspace: String,
    /// The folder its connection belongs to (its canonical root; `None` for a personal one,
    /// ADR-075): closing that folder closes it, and closing another folder never does.
    folder: Option<PathBuf>,
    /// What the session was opened from (SDB-426), without secrets: a session made from this
    /// one reuses its connection only while the configuration still says the same.
    definition: Option<ConnectionDefinition>,
    /// Opened on another database of its connection (ADR-074), or made from such a session: the
    /// saved file alone would open the connection's own database instead.
    other_database: bool,
    /// The connection's explorer session it was opened from as one of its other databases
    /// (ADR-074, SDB-504): it closes with that session.
    explorer_parent: Option<String>,
}

/// The definition `id` has in `config` now (SDB-426), as a session records it: with every
/// open folder (`open`), which a personal connection reads (ADR-075, SDB-526).
fn definition_now(
    config: &Config,
    open: &[Arc<Config>],
    trust: &TrustStore,
    id: &ConnectionId,
) -> Option<ConnectionDefinition> {
    let trusted = |config: &Config| {
        config
            .workspace_root
            .as_deref()
            .is_some_and(|root| trust.is_trusted(root))
    };
    let open: Vec<(&Config, bool)> = open.iter().map(|c| (&**c, trusted(c))).collect();
    config.connection_definition_open(id, trusted(config), &open)
}

/// `configs` as the resolver and the definitions take them.
fn config_refs(configs: &[Arc<Config>]) -> Vec<&Config> {
    configs.iter().map(|config| &**config).collect()
}

/// The open folder (of `open`) whose repository is `root`, as a connection's identity names it.
fn open_folder_config(open: &[Arc<Config>], root: &str) -> CmdResult<Arc<Config>> {
    open.iter()
        .find(|config| spelaion_config::repository_scope(config) == root)
        .cloned()
        .ok_or_else(|| format!("the folder {root} is not open"))
}

/// The connection something of the local store was kept with (a bookmark, a saved diagram), by the
/// `scope` it was kept under and its id: one of the open folder that scope names, or a personal
/// one. `None` when that folder is not open, or has no such connection now: never another folder's
/// connection of the same id (SDB-851).
fn kept_connection(
    open: &[Arc<Config>],
    shown: &Arc<Config>,
    scope: &str,
    id: &str,
) -> Option<spelaion_config::ConnectionKey> {
    let config = if scope == spelaion_config::folder_scope(None) {
        shown.clone()
    } else {
        open_folder_config(open, scope).ok()?
    };
    let id = ConnectionId::parse(id);
    config.connection(&id)?;
    Some(spelaion_config::ConnectionKey::of(&config, &id)).filter(|key| key.store_scope() == scope)
}

/// The type `id` as the connection of a session on `folder` has it now, for turning one of its
/// questions off (ADR-098): with its own folder's team types, or every open folder's for a personal
/// connection (ADR-075), whichever is shown (SDB-851).
fn session_type(
    open: &[Arc<Config>],
    shown: &Arc<Config>,
    folder: Option<&Path>,
    trust: &TrustStore,
    id: &str,
) -> CmdResult<spelaion_config::ConnectionType> {
    let types = match folder {
        None => spelaion_config::ConnectionTypes::load_open(&config_refs(open), shown, trust),
        Some(_) => {
            spelaion_config::ConnectionTypes::load(&*session_config(open, shown, folder)?, trust)
        }
    };
    types
        .get(id)
        .cloned()
        .ok_or_else(|| format!("there is no connection type {id:?}"))
}

/// Refuses to turn a question off on the type a session was `opened` with, which is what its runs
/// read, when the dialog `named` another: its connection was given that one since, and the session
/// goes on with the old one until it connects again (SDB-851).
fn named_as_opened(opened: &spelaion_config::ConnectionType, named: &str) -> CmdResult<()> {
    if opened.id == named {
        return Ok(());
    }
    Err(format!(
        "the connection's type changed after it was opened as {}: connect it again to turn the question off, or run without turning it off",
        opened.name
    ))
}

/// The configuration a new connection's Kubernetes tab reads (ADR-015, ADR-075, SDB-851): the open
/// folder chosen in "Save in" (`repository`, its root; `None`: the shown one). A personal one's is
/// the folder its network `profile` comes from, as connecting finds it.
fn new_kube_config(
    open: &[Arc<Config>],
    shown: &Arc<Config>,
    personal: bool,
    repository: Option<&str>,
    profile: Option<&str>,
) -> CmdResult<Arc<Config>> {
    if !personal {
        return form_config(open, shown, repository);
    }
    let refs = config_refs(open);
    let from = profile.and_then(|name| {
        spelaion_config::personal_connection_profiles(shown, &refs)
            .into_iter()
            .find(|(_, profile)| profile.name == name)
            .map(|(config, _)| spelaion_config::repository_scope(config))
    });
    match from {
        Some(root) if !root.is_empty() => open_folder_config(open, &root),
        Some(_) | None => Ok(shown.clone()),
    }
}

/// The configuration the connection of a session is read from (ADR-075): that of its own folder
/// (`DesktopSession::folder`) among the `open` ones, or `shown` for a personal connection, which
/// every folder's configuration has. A folder that is not open any more is an error, never another
/// folder's configuration, which may have a connection of the same id (SDB-846).
fn session_config(
    open: &[Arc<Config>],
    shown: &Arc<Config>,
    folder: Option<&Path>,
) -> CmdResult<Arc<Config>> {
    let Some(folder) = folder else {
        return Ok(shown.clone());
    };
    open.iter()
        .find(|config| {
            config
                .workspace_root
                .as_deref()
                .is_some_and(|root| spelaion_config::canonical_folder(root) == folder)
        })
        .cloned()
        .ok_or_else(|| "the connection's folder is not open any more".to_string())
}

/// The session another one is made from, as [`from_source`] reads it.
struct SourceParts {
    /// What it was opened from, under its identifier now.
    resolved: ResolvedConnection,
    /// The password the user typed for it.
    typed: Option<Secret>,
    /// Its connection's folder (`DesktopSession::folder`).
    folder: Option<PathBuf>,
    /// The definition it was opened from.
    definition: Option<ConnectionDefinition>,
    /// Is it on another database than its connection's own (ADR-074)?
    other_database: bool,
}

/// What a session made from another one is opened with.
struct FromSource {
    resolved: ResolvedConnection,
    password: Option<Secret>,
    definition: Option<ConnectionDefinition>,
}

/// What a new session on `source`'s connection is opened with (SDB-426, the core decides): the
/// source's own resolution while the configuration still says the same, or the saved file resolved
/// again, with the typed password only for the same login. `None`: it needs the user (trust, a
/// change, variables, a password for another login), as a new connection does.
///
/// Both are read in the connection's own folder ([`session_config`]), whichever is shown: another
/// open folder may have a connection of the same id, on another database (SDB-846).
fn from_source(
    source: SourceParts,
    open: &[Arc<Config>],
    shown: &Arc<Config>,
    trust: &TrustStore,
    backend: &dyn SecretBackend,
) -> CmdResult<Option<FromSource>> {
    let config = session_config(open, shown, source.folder.as_deref())?;
    let id = source.resolved.id.clone();
    let definition = definition_now(&config, open, trust, &id);
    let current = source
        .definition
        .as_ref()
        .map(|opened| spelaion_core::session_source::source_session(opened, definition.as_ref()));
    match current {
        Some(spelaion_core::session_source::SourceSession::Current) => Ok(Some(FromSource {
            resolved: source.resolved,
            password: source.typed,
            definition,
        })),
        Some(spelaion_core::session_source::SourceSession::Changed) | None => {
            // Edited since the source opened: the saved file, resolved as `connect` does.
            let Ok(fresh) = Resolver::new(&config, trust, backend)
                .with_open_folders(&config_refs(open))
                .resolve(&id)
            else {
                return Ok(None);
            };
            // A session on another database of the connection (ADR-074): the saved file would
            // open its own database instead, so nothing is opened in its place.
            if source.other_database {
                return Err("the connection was edited since this database was opened: collapse its row in the explorer and expand it again".into());
            }
            let carried = spelaion_core::session_source::carried_password(
                &source.resolved,
                &fresh,
                source.typed.as_ref(),
            );
            if matches!(fresh.password, spelaion_config::Password::Prompt { .. })
                && carried.is_none()
            {
                return Ok(None);
            }
            Ok(Some(FromSource {
                resolved: fresh,
                password: carried,
                definition,
            }))
        }
    }
}

/// The configuration the add / edit connection form reads (ADR-075 point 4, SDB-529): the open
/// folder whose repository is `root` (the folder chosen in "Save in", or the edited
/// connection's), alone with the personal layer; `None`: `shown`, the folder the page shows.
/// Refused when that folder is not open.
fn form_config(
    open: &[Arc<Config>],
    shown: &Arc<Config>,
    root: Option<&str>,
) -> CmdResult<Arc<Config>> {
    match root {
        None => Ok(shown.clone()),
        Some(root) => open_folder_config(open, root),
    }
}

/// The network profiles the form offers for `config`: its folder's and the personal ones.
fn tunnel_items(config: &Config) -> Vec<TunnelItem> {
    config
        .tunnels
        .iter()
        .map(|t| TunnelItem::of(config, t))
        .collect()
}

/// The network profiles the form offers a personal connection (ADR-075, SDB-659): the ones the
/// resolver would use with the `open` folders, as the core lists them
/// (`personal_connection_profiles`), each naming the folder it comes from.
fn personal_tunnel_items(shown: &Config, open: &[&Config]) -> Vec<TunnelItem> {
    spelaion_config::personal_connection_profiles(shown, open)
        .into_iter()
        .map(|(config, t)| TunnelItem::of(config, t))
        .collect()
}

/// The connection types the form offers for `config`: built-in, its folder's when that folder
/// is trusted (ADR-022, ADR-029) and the user's, with every layer applied.
fn connection_type_items(config: &Config, trust: &TrustStore) -> Vec<ConnectionTypeItem> {
    spelaion_config::ConnectionTypes::load(config, trust)
        .all()
        .iter()
        .map(ConnectionTypeItem::from)
        .collect()
}

/// The connection types the form offers a personal connection (ADR-075, SDB-659): the ones it
/// sees with the `open` folders, every trusted folder's and the user's, as resolving reads them.
fn personal_connection_type_items(
    shown: &Config,
    open: &[&Config],
    trust: &TrustStore,
) -> Vec<ConnectionTypeItem> {
    let folders: Vec<&Config> = if open.is_empty() {
        vec![shown]
    } else {
        open.to_vec()
    };
    spelaion_config::ConnectionTypes::load_open(&folders, shown, trust)
        .all()
        .iter()
        .map(ConnectionTypeItem::from)
        .collect()
}

/// Every network profile Settings → Network lists (ADR-027, ADR-075, SDB-659): each open
/// folder's own, each with its folder's configuration (once per repository), then the personal
/// ones once, from `shown` (every folder loads the same personal layer).
fn network_profile_items(open: &[Arc<Config>], shown: &Config) -> Vec<NetworkProfileItem> {
    let mut seen: Vec<String> = Vec::new();
    let mut items = Vec::new();
    let folders: Vec<&Config> = if open.is_empty() {
        vec![shown]
    } else {
        open.iter().map(|c| c.as_ref()).collect()
    };
    for config in folders {
        let root = spelaion_config::repository_scope(config);
        if root.is_empty() || seen.contains(&root) {
            continue;
        }
        seen.push(root);
        items.extend(
            config
                .tunnels
                .iter()
                .filter(|t| t.source == Source::Workspace)
                .map(|t| NetworkProfileItem::of(config, t)),
        );
    }
    items.extend(
        shown
            .tunnels
            .iter()
            .filter(|t| t.source == Source::User)
            .map(|t| NetworkProfileItem::of(shown, t)),
    );
    items
}

/// Resolves the form's draft to test it, in `config` (the form's folder, `form_config`), as
/// connecting would: a personal connection also takes from every `open` folder what tightens
/// (ADR-075). `edited` is the connection being edited, if any.
fn resolve_form_draft(
    config: &Config,
    open: &[&Config],
    trust: &TrustStore,
    edited: Option<&ConnectionId>,
    draft: &ConnectionDraft,
) -> Result<spelaion_config::ResolvedConnection, spelaion_config::ResolveError> {
    let resolver = Resolver::new(config, trust, &SystemBackend).with_open_folders(open);
    match edited {
        Some(id) => resolver.resolve_edit(id, draft),
        None => resolver.resolve_draft(draft),
    }
}

/// The connections the explorer lists (ADR-075): every open folder's own, each with its
/// folder's configuration, then the personal ones once, from `shown` (every folder loads the
/// same personal layer).
fn listed_connections(
    open: &[Arc<Config>],
    shown: &Arc<Config>,
) -> Vec<(Arc<Config>, spelaion_config::ConnectionEntry)> {
    let mut connections = Vec::new();
    for config in open {
        for entry in config
            .connections
            .iter()
            .filter(|c| c.id.source == Source::Workspace)
        {
            connections.push((config.clone(), entry.clone()));
        }
    }
    for entry in shown
        .connections
        .iter()
        .filter(|c| c.id.source == Source::User)
    {
        connections.push((shown.clone(), entry.clone()));
    }
    connections
}

/// A compatible kind recognized by the core when opening the session.
fn detected_engine_mark(open: &OpenConnection) -> Option<String> {
    open.session.server_family().and_then(|family| {
        use spelaion_core::ServerFamily;
        let mark = match family {
            ServerFamily::CockroachDb => "cockroachdb",
            ServerFamily::YugabyteDb => "yugabytedb",
            ServerFamily::OceanBase => "oceanbase",
            ServerFamily::TiDb => "tidb",
            ServerFamily::SingleStore => "singlestore",
            ServerFamily::GreptimeDb => "greptimedb",
            ServerFamily::StarRocks => "starrocks",
            ServerFamily::PostgreSql
            | ServerFamily::RisingWave
            | ServerFamily::Materialize
            | ServerFamily::CrateDb
            | ServerFamily::Unchecked(_)
            | ServerFamily::MySql
            | ServerFamily::MariaDb
            | ServerFamily::Doris
            | ServerFamily::Databend
            | ServerFamily::Babelfish => return None,
        };
        (spelaion_config::engine_kind_base(mark) == Some(open.resolved.engine))
            .then(|| mark.to_owned())
    })
}

type CmdResult<T> = Result<T, String>;

impl AppState {
    /// Adds an entry to the app log; a log that cannot be written is not the user's problem
    /// here (the console says so).
    fn log(&self, level: LogLevel, message: &str) {
        if let Err(e) = self.log.append(level, message) {
            eprintln!("could not write the log {}: {e}", self.log.path().display());
        }
    }

    /// The engines a connection opened now uses (ADR-055: they change when the plugins do).
    fn engines(&self) -> Arc<Engines> {
        self.engines.read().expect("lock poisoned").clone()
    }

    /// Every change to the trust store goes through `TrustStore::update`, one at a time, so
    /// none saves over another it did not see (SDB-276).
    fn change_trust<T, E: From<spelaion_config::ConfigError> + ToString>(
        &self,
        change: impl FnOnce(&mut TrustStore) -> Result<T, E>,
    ) -> CmdResult<T> {
        TrustStore::update(&self.user_dir, change).map_err(|e| e.to_string())
    }

    /// Starts placing the results of a run the core accepted in the editor tab `editor`
    /// (SDB-378): the core frees what the run replaces, within the user's limit of kept
    /// result tabs, and refuses when that would lose unsaved edits.
    async fn begin_results(
        &self,
        editor: &str,
        placement: spelaion_core::Placement,
        open: &OpenConnection,
        sql: &str,
        original: Option<&str>,
    ) -> CmdResult<spelaion_core::RunResults> {
        // A store that cannot be read keeps the default number of tabs.
        let limit = self
            .history
            .grid_preferences()
            .await
            .map(|preferences| preferences.result_tabs as usize)
            .unwrap_or(spelaion_core::DEFAULT_RESULT_TABS);
        self.result_tabs
            .begin_run(
                editor,
                placement,
                open.session.dialect(),
                sql,
                original,
                limit,
            )
            .map_err(|e| e.to_string())
    }

    /// Loads every open folder again, each alone with the personal layer (ADR-075): a folder's
    /// new configuration lands only in the same opening of that folder, and never in another.
    async fn reload(&self) {
        let moment = self.folder.moment();
        let pending = self.folders.read().await.to_reload();
        let loaded: Vec<open_folders::ReadAgain> = pending
            .iter()
            .map(|(path, opened)| open_folders::ReadAgain::read(path, *opened, &self.user_dir))
            .collect();
        for read in &loaded {
            let _ = self.change_trust(|trust| trust.adopt(&read.config));
        }
        let personal = load(None, &self.user_dir);
        let mut folders = self.folders.write().await;
        // A reload started before the page switched folder must not overwrite the new one.
        if self.folder.still(moment) {
            folders.install(loaded, personal);
        }
    }

    /// The configuration the page shows: the last folder opened, or the personal layer alone.
    async fn config(&self) -> Arc<Config> {
        self.folders.read().await.shown()
    }

    /// Every open folder's configuration, in the order they were opened: what a personal
    /// connection reads (ADR-075, `Resolver::with_open_folders`).
    async fn open_configs(&self) -> Vec<Arc<Config>> {
        self.folders.read().await.configs()
    }

    /// The connection the page named by its identity (ADR-075), in the configuration of the
    /// open folder it names: a folder's connection in that folder's, a personal one in the
    /// shown one (every folder loads the same personal layer). Refused when its folder is not
    /// open, or when that folder has no such connection (`connection_in`).
    async fn connection_config(
        &self,
        key: &ConnectionKeyItem,
    ) -> CmdResult<(Arc<Config>, ConnectionId)> {
        let config = self.folder_config(key.folder.as_deref()).await?;
        let id = connection_in(&config, key)?;
        Ok((config, id))
    }

    /// The configuration of the open folder whose repository is `root` (as a connection's
    /// identity and `OpenFolderItem::root` name it), where a new or imported repository
    /// connection goes (ADR-075); `None`: the shown folder's. Refused when it is not open.
    async fn folder_config(&self, root: Option<&str>) -> CmdResult<Arc<Config>> {
        let folders = self.folders.read().await;
        form_config(&folders.configs(), &folders.shown(), root)
    }

    /// Closes the sessions of the folder of `root` (canonical). Personal connections' sessions
    /// and other folders' stay.
    async fn close_folder_sessions(&self, root: &Path) {
        let closing: Vec<DesktopSession> = {
            let mut sessions = self.sessions.lock().await;
            let keys = open_folders::sessions_of(
                sessions.iter().map(|(key, s)| (key, s.folder.as_deref())),
                root,
            );
            keys.iter().filter_map(|key| sessions.remove(key)).collect()
        };
        for session in closing {
            if let Ok(open) = Arc::try_unwrap(session.open) {
                open.close().await;
            }
        }
    }

    /// The open folders as the page lists them.
    async fn open_folders_item(&self) -> CmdResult<OpenFoldersItem> {
        let trust = TrustStore::load(&self.user_dir).map_err(|e| e.to_string())?;
        let folders = self.folders.read().await;
        let open = folders.folders();
        Ok(OpenFoldersItem {
            connection_folders: connection_moves::folder_items(
                &folders.configs(),
                &folders.shown(),
            ),
            folders: open
                .iter()
                .map(|folder| OpenFolderItem {
                    path: folder.path.display().to_string(),
                    root: folder.root.display().to_string(),
                    repository: folder.config.workspace_root.is_some(),
                    trusted: folder
                        .config
                        .workspace_root
                        .as_deref()
                        .is_some_and(|root| trust.is_trusted(root)),
                    problems: folder
                        .config
                        .problems_of(Source::Workspace)
                        .map(ToString::to_string)
                        .collect(),
                })
                .collect(),
            // The shown configuration's: every folder loads the same personal layer.
            personal_problems: folders
                .shown()
                .problems_of(Source::User)
                .map(ToString::to_string)
                .collect(),
        })
    }

    async fn info(&self) -> CmdResult<WorkspaceInfo> {
        let config = self.config().await;
        let trust = TrustStore::load(&self.user_dir).map_err(|e| e.to_string())?;
        Ok(WorkspaceInfo {
            workspace: config
                .workspace_root
                .as_ref()
                .map(|p| p.display().to_string()),
            trusted: config
                .workspace_root
                .as_deref()
                .is_some_and(|r| trust.is_trusted(r)),
            has_workspace_connections: config
                .connections
                .iter()
                .any(|c| c.id.source == Source::Workspace),
            user_dir: self.user_dir.display().to_string(),
            problems: config.problems.iter().map(ToString::to_string).collect(),
        })
    }

    async fn session(&self, key: &str) -> CmdResult<Arc<OpenConnection>> {
        self.sessions
            .lock()
            .await
            .get(key)
            .map(|session| session.open.clone())
            .ok_or_else(|| format!("there is no open connection for {key}"))
    }
}

/// The connection the page named by its identity (ADR-075, SDB-495), as `config` defines it
/// now: refused when it is not defined, or when it belongs to another folder than the one its
/// identity names. The one place a connection's id is read from the page: no command takes a
/// bare id. Where its things are kept comes from the same identity
/// (`spelaion_config::ConnectionKey`): personal connections share them across folders, and
/// repository ones are kept under their canonical root, so identical ids in different projects
/// never collide.
fn connection_in(config: &Config, key: &ConnectionKeyItem) -> CmdResult<ConnectionId> {
    let id = ConnectionId::parse(&key.id);
    if config.connection(&id).is_none() {
        return Err(format!("unknown connection: {}", key.id));
    }
    let folder = spelaion_config::ConnectionKey::of(config, &id)
        .folder()
        .map(|folder| folder.display().to_string());
    if folder != key.folder {
        return Err(format!(
            "the connection {} belongs to another folder than the one open",
            key.id
        ));
    }
    Ok(id)
}

#[command]
async fn workspace_info(state: State<'_, AppState>) -> CmdResult<WorkspaceInfo> {
    state.info().await
}

#[command]
async fn get_language(state: State<'_, AppState>) -> CmdResult<String> {
    state.history.language().await.map_err(|e| e.to_string())
}

#[command]
async fn set_language(
    language: String,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_language(language)
        .await
        .map_err(|e| e.to_string())?;
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::Language]);
    Ok(())
}

#[command]
async fn get_theme(state: State<'_, AppState>) -> CmdResult<String> {
    state.history.theme().await.map_err(|e| e.to_string())
}

#[command]
async fn set_theme(
    theme: String,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_theme(theme)
        .await
        .map_err(|e| e.to_string())?;
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::Theme]);
    Ok(())
}

/// The interface size in percent (SDB-389).
#[command]
async fn get_interface_size(state: State<'_, AppState>) -> CmdResult<u16> {
    state
        .history
        .interface_size()
        .await
        .map_err(|e| e.to_string())
}

/// Saves the interface size, then draws the window at it: the webview's own zoom, so every
/// size on the page and every canvas scales together. The core refuses a size that is not
/// one of its steps, and then nothing changes.
#[command]
async fn set_interface_size(
    size: u16,
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_interface_size(size)
        .await
        .map_err(|e| e.to_string())?;
    // Every window is drawn at it (SDB-535); the one that asked must succeed.
    for (label, other) in app.webview_windows() {
        if label != window.label() {
            let _ = other.set_zoom(interface_scale(size));
        }
    }
    window
        .set_zoom(interface_scale(size))
        .map_err(|e| e.to_string())?;
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::InterfaceSize]);
    Ok(())
}

/// The steps the interface size and the editor's zoom move through, as the core lists them.
#[command]
fn size_steps() -> SizeStepsItem {
    SizeStepsItem {
        interface_sizes: spelaion_core::INTERFACE_SIZES.to_vec(),
        default_interface_size: spelaion_core::DEFAULT_INTERFACE_SIZE,
        editor_zooms: spelaion_core::EDITOR_ZOOMS.to_vec(),
        default_editor_zoom: spelaion_core::DEFAULT_EDITOR_ZOOM,
    }
}

/// The webview's zoom factor for an interface size in percent.
pub(crate) fn interface_scale(size: u16) -> f64 {
    f64::from(size) / 100.0
}

#[command]
async fn get_explorer_preferences(
    state: State<'_, AppState>,
) -> CmdResult<ExplorerPreferencesItem> {
    state
        .history
        .explorer_preferences()
        .await
        .map(ExplorerPreferencesItem::from)
        .map_err(|e| e.to_string())
}

#[command]
async fn set_explorer_preferences(
    preferences: ExplorerPreferencesItem,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_explorer_preferences(preferences.into())
        .await
        .map_err(|e| e.to_string())?;
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::Explorer]);
    Ok(())
}

#[command]
async fn get_editor_preferences(state: State<'_, AppState>) -> CmdResult<EditorPreferencesItem> {
    state
        .history
        .editor_preferences()
        .await
        .map(Into::into)
        .map_err(|e| e.to_string())
}
#[command]
async fn set_editor_preferences(
    preferences: EditorPreferencesItem,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_editor_preferences(preferences.into())
        .await
        .map_err(|e| e.to_string())?;
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::Editor]);
    Ok(())
}

/// The user's own editor snippets (SDB-384), by name.
#[command]
async fn editor_snippets(state: State<'_, AppState>) -> CmdResult<Vec<EditorSnippetItem>> {
    state
        .history
        .editor_snippets()
        .await
        .map(|snippets| snippets.into_iter().map(Into::into).collect())
        .map_err(|e| e.to_string())
}

/// The user's changes to the keyboard shortcuts (SDB-447): only the differences from the
/// registry's defaults.
#[command]
async fn shortcut_overrides(state: State<'_, AppState>) -> CmdResult<Vec<ShortcutOverrideItem>> {
    state
        .history
        .shortcut_overrides()
        .await
        .map(|overrides| overrides.into_iter().map(Into::into).collect())
        .map_err(|e| e.to_string())
}

/// Replaces the user's changes to the keyboard shortcuts, all of them or none. The core
/// refuses keys a command may not take (ADR-064).
#[command]
async fn set_shortcut_overrides(
    overrides: Vec<ShortcutOverrideItem>,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_shortcut_overrides(overrides.into_iter().map(Into::into).collect())
        .await
        .map_err(|e| e.to_string())?;
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::Shortcuts]);
    Ok(())
}

/// Why some keys cannot be a command's shortcut, or `None` when they can (ADR-064): the
/// dialog that takes new keys says it as they are pressed.
#[command]
fn check_shortcut(keys: String) -> Option<String> {
    spelaion_core::check_shortcut(&keys)
        .err()
        .map(|e| e.to_string())
}

/// Saves an editor snippet, replacing the one of the same name. The core refuses one that is
/// too long, holds hidden characters or has a name that is not an identifier.
#[command]
async fn save_editor_snippet(
    snippet: EditorSnippetItem,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .save_editor_snippet(snippet.into())
        .await
        .map_err(|e| e.to_string())?;
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::Snippets]);
    Ok(())
}

/// Deletes the editor snippet of that name; whether there was one.
#[command]
async fn delete_editor_snippet(
    name: String,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<bool> {
    let saved = state
        .history
        .delete_editor_snippet(name)
        .await
        .map_err(|e| e.to_string())?;
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::Snippets]);
    Ok(saved)
}

/// The text a new script starts with; empty when there is none.
#[command]
async fn new_script_template(state: State<'_, AppState>) -> CmdResult<String> {
    state
        .history
        .new_script_template()
        .await
        .map_err(|e| e.to_string())
}

/// Saves the text a new script starts with (empty: none), checked by the core.
#[command]
async fn set_new_script_template(
    template: String,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_new_script_template(template)
        .await
        .map_err(|e| e.to_string())?;
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::Snippets]);
    Ok(())
}

/// The core's limits for editor snippets and the template, for the settings page.
#[command]
async fn editor_snippet_limits() -> CmdResult<EditorSnippetLimits> {
    let limit = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    Ok(EditorSnippetLimits {
        name: limit(spelaion_core::MAX_SNIPPET_NAME),
        description: limit(spelaion_core::MAX_SNIPPET_DESCRIPTION),
        body: limit(spelaion_core::MAX_SNIPPET_BODY),
        snippets: limit(spelaion_core::MAX_SNIPPETS),
        template: limit(spelaion_core::MAX_SCRIPT_TEMPLATE),
    })
}

#[command]
async fn get_grid_preferences(state: State<'_, AppState>) -> CmdResult<GridPreferencesItem> {
    state
        .history
        .grid_preferences()
        .await
        .map(GridPreferencesItem::from)
        .map_err(|e| e.to_string())
}

/// How the grid shows values (SDB-385): the user's formats, zone and binary display.
#[command]
async fn get_display_format(state: State<'_, AppState>) -> CmdResult<DisplayFormatItem> {
    let display = state.display.read().map_err(|_| "lock poisoned")?.clone();
    Ok(DisplayFormatItem::from(display.format()))
}

/// Saves how the grid shows values. The core checks it first (a pattern that cannot format
/// its kind of value, a zone that does not exist) and nothing changes when it refuses. The
/// windows served from now on use it.
#[command]
async fn set_display_format(
    format: DisplayFormatItem,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let display = state
        .history
        .set_display_format(format.into_format()?)
        .await
        .map_err(|e| e.to_string())?;
    *state.display.write().map_err(|_| "lock poisoned")? = Arc::new(display);
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::DisplayFormat]);
    Ok(())
}

/// The time zones the display zone can be, by name.
#[command]
async fn time_zones() -> CmdResult<Vec<String>> {
    Ok(spelaion_core::time_zones())
}

#[command]
async fn set_grid_preferences(
    preferences: GridPreferencesItem,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_grid_preferences(preferences.into())
        .await
        .map_err(|e| e.to_string())?;
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::Grid]);
    Ok(())
}

/// The map view's background (ADR-045): tiles from the user's tile server, off by default.
#[command]
async fn get_map_preferences(state: State<'_, AppState>) -> CmdResult<MapPreferencesItem> {
    state
        .history
        .map_preferences()
        .await
        .map(MapPreferencesItem::from)
        .map_err(|e| e.to_string())
}

/// The side panel as the user left it (SDB-451): hidden or not, its width, and the widths the
/// core allows.
#[command]
async fn get_side_panel(state: State<'_, AppState>) -> CmdResult<SidePanelItem> {
    state
        .history
        .side_panel_preferences()
        .await
        .map(SidePanelItem::from)
        .map_err(|e| e.to_string())
}

/// Saves the side panel's state; the core refuses a width out of range.
#[command]
async fn set_side_panel(hidden: bool, width: u32, state: State<'_, AppState>) -> CmdResult<()> {
    state
        .history
        .set_side_panel_preferences(spelaion_core::SidePanelPreferences { hidden, width })
        .await
        .map_err(|e| e.to_string())
}

/// Saves the map's preferences; the core checks the tile server first. Answers what the core
/// stored, and tells every window (`PreferencesChanged`, SDB-533): a window opened before the
/// change would otherwise keep the old value, draw tiles that were turned off and save them on
/// again with its next change.
#[command]
async fn set_map_preferences(
    preferences: MapPreferencesItem,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<MapPreferencesItem> {
    state
        .history
        .set_map_preferences(preferences.into())
        .await
        .map_err(|e| e.to_string())?;
    let stored = MapPreferencesItem::from(
        state
            .history
            .map_preferences()
            .await
            .map_err(|e| e.to_string())?,
    );
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::Map]);
    Ok(stored)
}

/// Every geometry of a result's column, in the current view, for one map (ADR-045): GeoJSON
/// from the core, at most `MAP_MAX_SHAPES` shapes.
#[command]
async fn column_map(
    result: u32,
    column: u32,
    state: State<'_, AppState>,
) -> CmdResult<ColumnMapItem> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        let stored = stored
            .read()
            .map_err(|_| "result lock poisoned".to_string())?;
        spelaion_core::column_map(&stored, column as usize)
            .map(ColumnMapItem::from)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A system notification that a long run finished in the background (ADR-035). The app sends
/// it only when the user turned it on; its text names the tab and counts statements, never SQL,
/// data or error text.
#[command]
async fn notify_run_finished(title: String, body: String, app: tauri::AppHandle) -> CmdResult<()> {
    use tauri_plugin_notification::NotificationExt;
    app.notification()
        .builder()
        .title(title)
        .body(body)
        .show()
        .map_err(|e| e.to_string())
}

/// How scripts run from the editor: the default error mode and the opt-in notification
/// (ADR-035).
#[command]
async fn get_script_preferences(state: State<'_, AppState>) -> CmdResult<ScriptPreferencesItem> {
    state
        .history
        .script_preferences()
        .await
        .map(ScriptPreferencesItem::from)
        .map_err(|e| e.to_string())
}

#[command]
async fn set_script_preferences(
    preferences: ScriptPreferencesItem,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_script_preferences(preferences.into())
        .await
        .map_err(|e| e.to_string())?;
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::Script]);
    Ok(())
}

#[command]
async fn get_update_check(state: State<'_, AppState>) -> CmdResult<bool> {
    state
        .history
        .update_check()
        .await
        .map_err(|e| e.to_string())
}

#[command]
async fn set_update_check(
    enabled: bool,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_update_check(enabled)
        .await
        .map_err(|e| e.to_string())?;
    preferences_sync::announce(&app, &[preferences_sync::PreferenceKind::UpdateCheck]);
    Ok(())
}

/// Opens `path` beside the folders already open (ADR-075): nothing closes. The same root again
/// is the folder already open; an eleventh is refused. The page shows the last one opened.
#[command]
async fn add_folder(
    path: String,
    state: State<'_, AppState>,
) -> Result<AddedFolderItem, AddFolderErrorItem> {
    let switch = state.folder.begin_switch().map_err(|e| e.to_string())?;
    let read =
        open_folders::ReadFolder::read_in_time(path.clone().into(), state.user_dir.clone()).await?;
    let root = {
        let mut folders = state.folders.write().await;
        let before = folders.folders().len();
        let index = folders.add_read(read)?;
        let root = folders.folders()[index].root.display().to_string();
        if folders.folders().len() > before {
            // What a personal connection reads changed: work started before is stale.
            switch.path_changed();
            let _ = open_folders::remember(&state.user_dir, &folders.paths());
        }
        root
    };
    let _ = state.history.add_recent_folder(path).await;
    drop(switch);
    Ok(AddedFolderItem {
        root,
        folders: state.open_folders_item().await?.folders,
    })
}

/// Closes the open folder of `root` (as listed) and its sessions (ADR-075). Personal
/// connections' sessions and other folders' stay.
#[command]
async fn close_folder(root: String, state: State<'_, AppState>) -> CmdResult<OpenFoldersItem> {
    let switch = state.folder.begin_switch().map_err(|e| e.to_string())?;
    let closed = {
        let mut folders = state.folders.write().await;
        let closed = folders.close(Path::new(&root)).map_err(|e| e.to_string())?;
        switch.path_changed();
        let _ = open_folders::remember(&state.user_dir, &folders.paths());
        closed
    };
    state.close_folder_sessions(&closed.root).await;
    drop(switch);
    let open = state.open_folders_item().await?;
    // The page lets go of its tabs once this answers; if it fails, it still has them.
    state.window_tabs.closed(&closed.root.display().to_string());
    Ok(open)
}

/// The open folders, in the order they were opened, each with its trust.
#[command]
async fn list_folders(state: State<'_, AppState>) -> CmdResult<OpenFoldersItem> {
    state.open_folders_item().await
}

/// Trusts the open repository `root` (ADR-009), one of the open folders (ADR-075). The UI asks
/// for it after showing what it implies.
#[command]
async fn trust_workspace(root: String, state: State<'_, AppState>) -> CmdResult<WorkspaceInfo> {
    let config = state
        .open_configs()
        .await
        .into_iter()
        // Named by its root as opened, or canonical as the open folders list it (ADR-075).
        .find(|config| {
            config.workspace_root.as_deref() == Some(Path::new(&root))
                || (config.workspace_root.is_some()
                    && spelaion_config::repository_scope(config) == root)
        })
        .ok_or("the folder changed; trust it again")?;
    state.change_trust(|trust| trust.trust_if_untrusted(&config))?;
    drop(config);
    state.info().await
}

/// What the open repository `root`'s connection and tunnel files can start (ADR-022, ADR-076
/// point 7), for the trust dialog to show before the user trusts it. Read from the files as
/// loaded: nothing is resolved, read or run to build it.
#[command]
async fn repository_programs(
    root: String,
    state: State<'_, AppState>,
) -> CmdResult<RepositoryProgramsItem> {
    let config = state
        .open_configs()
        .await
        .into_iter()
        // Named as `trust_workspace` names it.
        .find(|config| {
            config.workspace_root.as_deref() == Some(Path::new(&root))
                || (config.workspace_root.is_some()
                    && spelaion_config::repository_scope(config) == root)
        })
        .ok_or("the folder is no longer open")?;
    let list = spelaion_config::repository_programs(&config).ok_or("no repository is open")?;
    Ok(list.into())
}

/// Saves values for `${user.…}` variables in the user's `user.toml` (ADR-022) and reloads
/// the configuration. Only those entries change; the rest of the file stays as it was.
#[command]
async fn set_user_vars(
    values: HashMap<String, String>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let values = values.into_iter().collect();
    spelaion_config::set_user_vars(&state.user_dir, &values).map_err(|e| e.to_string())?;
    state.reload().await;
    Ok(())
}

/// Every connection type (ADR-029): built-in, the team's (from a trusted repository) and the
/// user's, with every layer applied. `repository` is the open folder whose types to list (its
/// root: the folder the connection form saves into, SDB-529); `None`, the shown folder's.
/// `personal`: the types a personal connection sees with every open folder (ADR-075, SDB-659),
/// whatever `repository` says.
#[command]
async fn list_connection_types(
    repository: Option<String>,
    personal: bool,
    state: State<'_, AppState>,
) -> CmdResult<Vec<ConnectionTypeItem>> {
    state.reload().await;
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    if personal {
        let shown = state.config().await;
        let open = state.open_configs().await;
        return Ok(personal_connection_type_items(
            &shown,
            &config_refs(&open),
            &trust,
        ));
    }
    let config = state.folder_config(repository.as_deref()).await?;
    Ok(connection_type_items(&config, &trust))
}

/// Saves the user's definition of a connection type (a new one, or their changes to a
/// built-in or team type) in their `connection-types.toml`. Safeguards only add up: the core
/// keeps what other layers turn on.
#[command]
async fn save_connection_type(
    id: String,
    draft: ConnectionTypeDraft,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    spelaion_config::set_personal_type(&state.user_dir, id.trim(), &draft.into())
        .map_err(|e| e.to_string())?;
    state.reload().await;
    Ok(())
}

/// Removes the user's definition of a connection type: a type of their own goes, and a
/// built-in or team one goes back to how the others define it.
#[command]
async fn delete_connection_type(id: String, state: State<'_, AppState>) -> CmdResult<()> {
    spelaion_config::remove_personal_type(&state.user_dir, &id).map_err(|e| e.to_string())?;
    state.reload().await;
    Ok(())
}

/// Turns one of the editor's questions off (`waived`) or back on for this user on a type
/// (ADR-098), in their own `connection-types.toml`: from the run dialog's "Don't ask again". The
/// type is the one of the connection of `session`, and `type_id` the one the dialog named: a yes
/// about one never turns the question off on another. Refused on a type a team defines for that
/// connection, which stays as strict as the team set it: another open folder's team says nothing of
/// it (SDB-851).
#[command]
async fn set_connection_type_waiver(
    session: String,
    type_id: String,
    question: WaivedQuestionItem,
    waived: bool,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state.reload().await;
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    let (opened, folder) = {
        let sessions = state.sessions.lock().await;
        let session = sessions
            .get(&session)
            .ok_or_else(|| format!("there is no open connection for {session}"))?;
        let kind = session.open.resolved.kind.clone();
        (
            kind.ok_or("this connection has no type")?,
            session.folder.clone(),
        )
    };
    named_as_opened(&opened, &type_id)?;
    let kind = session_type(
        &state.open_configs().await,
        &state.config().await,
        folder.as_deref(),
        &trust,
        &opened.id,
    )?;
    // Both as it is now and as the session was opened with it, which is what its runs read.
    if waived && !(kind.waivable() && opened.waivable()) {
        return Err(format!(
            "{} is defined by the team's .spelaion/connection-types.toml: its questions stay as the team set them",
            kind.name
        ));
    }
    spelaion_config::set_personal_waiver(&state.user_dir, &kind.id, question.into(), waived)
        .map_err(|e| e.to_string())?;
    state.reload().await;
    Ok(())
}

/// The personal range of local ports for SSH tunnels (`[tunnels]` in `user.toml`), if set.
#[command]
async fn tunnel_ports(state: State<'_, AppState>) -> CmdResult<Option<TunnelPortsItem>> {
    let config = state.config().await;
    Ok(config
        .user
        .tunnels
        .range()
        .ok()
        .flatten()
        .map(|(min, max)| TunnelPortsItem { min, max }))
}

/// Sets (or clears, with null) the personal range of local ports for SSH tunnels. It applies
/// to tunnels opened from then on.
#[command]
async fn set_tunnel_ports(
    range: Option<TunnelPortsItem>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    spelaion_config::set_tunnel_ports(&state.user_dir, range.map(|r| (r.min, r.max)))
        .map_err(|e| e.to_string())?;
    state.reload().await;
    Ok(())
}

/// The user's own column masking patterns (`[masking] always` in `user.toml`, ADR-051).
#[command]
async fn user_masking(state: State<'_, AppState>) -> CmdResult<UserMaskingItem> {
    let config = state.config().await;
    Ok(UserMaskingItem {
        patterns: config.user.masking.always.clone(),
        unreadable: config.user_unreadable,
    })
}

/// Sets the user's own column masking patterns. They apply to sessions opened from then on.
#[command]
async fn set_user_masking(patterns: Vec<String>, state: State<'_, AppState>) -> CmdResult<()> {
    spelaion_config::set_user_masking(&state.user_dir, &patterns).map_err(|e| e.to_string())?;
    state.reload().await;
    Ok(())
}

/// Accepts a reviewed change to a repository connection or tunnel (ADR-022): it is recorded
/// as it is now, and connecting can go on.
#[command]
async fn accept_change(
    root: String,
    item: String,
    is_new: bool,
    fields: Vec<FieldChangeItem>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state.reload().await;
    // The open folder the change is for (ADR-075): a personal connection may wait for another
    // folder's review than the one the page shows.
    let config = state
        .open_configs()
        .await
        .into_iter()
        .find(|config| config.workspace_root.as_deref() == Some(Path::new(&root)))
        .unwrap_or(state.config().await);
    let change = spelaion_config::ItemChange {
        item,
        new: is_new,
        fields: fields
            .into_iter()
            .map(|field| spelaion_config::FieldChange {
                field: field.field,
                before: field.before,
                after: field.after,
            })
            .collect(),
    };
    state.change_trust(|trust| trust.accept_reviewed(&config, Path::new(&root), &change))
}

#[command]
async fn list_connections(state: State<'_, AppState>) -> CmdResult<Vec<ConnectionItem>> {
    state.reload().await;
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    let shown = state.config().await;
    let open = state.open_configs().await;
    let connections = listed_connections(&open, &shown);
    let marks: Vec<_> = {
        let sessions = state.sessions.lock().await;
        connections
            .iter()
            .map(|(config, entry)| {
                let saved = entry.file.engine_mark();
                if saved != entry.file.engine.as_str() {
                    return saved.to_owned();
                }
                let key = spelaion_config::ConnectionKey::of(config, &entry.id);
                sessions
                    .values()
                    .filter(|session| {
                        session.open.connection_id() == entry.id
                            && session.folder.as_deref() == key.folder()
                    })
                    .find_map(|session| {
                        let mark = detected_engine_mark(&session.open)?;
                        let opened = session.definition.as_ref()?;
                        (definition_now(config, &open, &trust, &entry.id).as_ref() == Some(opened))
                            .then_some(mark)
                    })
                    .unwrap_or_else(|| saved.to_owned())
            })
            .collect()
    };
    let tls_warnings: Vec<Option<TlsWarningItem>> = connections
        .iter()
        .map(|(config, c)| spelaion_core::file_tls_warning(config, c).map(TlsWarningItem::from))
        .collect();
    // A folder's connection takes its folder's types; a personal one every open folder's.
    let personal_types =
        spelaion_config::ConnectionTypes::load_open(&config_refs(&open), &shown, &trust);
    drop(shown);
    let mut items = Vec::with_capacity(connections.len());
    for (((config, c), tls_warning), engine_mark) in
        connections.into_iter().zip(tls_warnings).zip(marks)
    {
        let workspace = spelaion_config::repository_scope(&config);
        let folder_types;
        let types = match c.id.source {
            Source::User => &personal_types,
            Source::Workspace => {
                folder_types = spelaion_config::ConnectionTypes::load(&config, &trust);
                &folder_types
            }
        };
        let scope = match c.id.source {
            Source::User => String::new(),
            Source::Workspace => workspace.clone(),
        };
        let history_enabled = state
            .history
            .enabled(scope, c.id.to_string())
            .await
            .map_err(|e| e.to_string())?;
        items.push(ConnectionItem {
            id: c.id.to_string(),
            // Its identity's folder (ADR-075): the open repository's canonical root, as
            // `ConnectionKey` writes it, or none for a personal connection.
            folder: match c.id.source {
                Source::User => None,
                Source::Workspace => Some(workspace.clone()),
            },
            name: c.name(),
            description: c.file.description.clone(),
            tags: c.file.tags.clone(),
            engine: c.file.engine.as_str().into(),
            external_engine: c.file.external_engine.clone(),
            engine_mark,
            env: c.file.env.clone(),
            kind: c
                .file
                .env
                .as_deref()
                .and_then(|env| types.get(env))
                .map(ConnectionTypeItem::from),
            folders: c.folders().into_iter().map(String::from).collect(),
            personal: c.id.source == Source::User,
            host: c.file.host.clone(),
            tunnel: c.file.tunnel.clone(),
            mcp_exposed: c.file.mcp.exposed,
            history_enabled,
            read_only: c.file.read_only,
            sql: c.file.engine.is_sql(),
            tls_warning,
            pooler: c.file.pooler.map(Into::into),
        });
    }
    Ok(items)
}

/// The connections the user used recently (SDB-603), newest first: the welcome screen's list.
/// One kept under a folder that is not open is still given; the page shows only those it lists.
#[command]
async fn recent_connections(state: State<'_, AppState>) -> CmdResult<Vec<RecentConnectionItem>> {
    let recent = state
        .history
        .recent_connections()
        .await
        .map_err(|e| e.to_string())?;
    Ok(recent
        .into_iter()
        .filter_map(|r| {
            Some(RecentConnectionItem {
                connection: ConnectionKeyItem::stored(&r.workspace, &r.connection)?,
                used_ms: r.used_ms,
            })
        })
        .collect())
}

/// Takes a connection out of the recent ones (SDB-708): the explorer's "Remove from recent".
/// The connection itself stays.
#[command]
async fn forget_recent_connection(
    connection: ConnectionKeyItem,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let (scope, id) = {
        let (config, id) = state.connection_config(&connection).await?;
        (
            spelaion_config::ConnectionKey::of(&config, &id).store_scope(),
            id.to_string(),
        )
    };
    state
        .history
        .forget_recent_connection(scope, id)
        .await
        .map_err(|e| e.to_string())?;
    announce_recent_connections(&app);
    Ok(())
}

/// The core changed the recent connections: every window reads them again.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
pub struct RecentConnectionsChanged;

fn announce_recent_connections(app: &AppHandle) {
    if let Err(e) = RecentConnectionsChanged.emit(app) {
        eprintln!("the recent connections changed but not every window was told: {e}");
    }
}

#[command]
async fn list_history(
    search: String,
    offset: u32,
    limit: u32,
    state: State<'_, AppState>,
) -> CmdResult<Vec<HistoryItem>> {
    let workspace = spelaion_config::repository_scope(&*state.config().await);
    state
        .history
        .list(workspace, search, limit as usize, offset as usize)
        .await
        .map(|entries| entries.into_iter().map(HistoryItem::from).collect())
        .map_err(|e| e.to_string())
}

/// Saves the query under `name` in the folder of its tab's connection (ADR-075 point 7), so it
/// opens again on that connection and never on another folder's of the same id (SDB-846); on a
/// personal connection or with none, in the shown folder (or personally outside one). It replaces a
/// saved query with that name there. Returns its identifier.
#[command]
async fn save_snippet(
    name: String,
    sql: String,
    connection: Option<ConnectionKeyItem>,
    state: State<'_, AppState>,
) -> CmdResult<u32> {
    let folder = connection.as_ref().and_then(|key| key.folder.as_deref());
    let workspace = spelaion_config::repository_scope(&*state.folder_config(folder).await?);
    let id = state
        .history
        .save_snippet(
            workspace,
            name,
            sql,
            connection.map(|key| key.id).unwrap_or_default(),
        )
        .await
        .map_err(|e| e.to_string())?;
    u32::try_from(id).map_err(|_| format!("saved query id out of range: {id}"))
}

/// Saved queries of the open workspace and the personal ones, by name.
#[command]
async fn list_snippets(search: String, state: State<'_, AppState>) -> CmdResult<Vec<SnippetItem>> {
    let workspace = spelaion_config::repository_scope(&*state.config().await);
    state
        .history
        .snippets(workspace, search)
        .await
        .map(|items| items.into_iter().map(SnippetItem::from).collect())
        .map_err(|e| e.to_string())
}

#[command]
async fn delete_snippet(id: u32, state: State<'_, AppState>) -> CmdResult<bool> {
    let workspaces = library::open_scopes(&state).await;
    state
        .history
        .delete_visible_snippet(workspaces, id.into())
        .await
        .map_err(|e| e.to_string())
}

#[command]
async fn set_history_enabled(
    connection: ConnectionKeyItem,
    enabled: bool,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let (config, id) = state.connection_config(&connection).await?;
    if config.connection(&id).is_none() {
        return Err(format!("unknown connection: {}", connection.id));
    }
    let workspace = spelaion_config::ConnectionKey::of(&config, &id).store_scope();
    drop(config);
    state
        .history
        .set_enabled(workspace, id.to_string(), enabled)
        .await
        .map_err(|e| e.to_string())
}

/// A connection's explorer filter (ADR-025), personal and per workspace.
#[command]
async fn get_explorer_filter(
    connection: ConnectionKeyItem,
    state: State<'_, AppState>,
) -> CmdResult<ExplorerFilterItem> {
    let (workspace, connection) = connection_scope(&state, &connection).await?;
    state
        .history
        .explorer_filter(workspace, connection)
        .await
        .map(ExplorerFilterItem::from)
        .map_err(|e| e.to_string())
}

#[command]
async fn set_explorer_filter(
    connection: ConnectionKeyItem,
    filter: ExplorerFilterItem,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let (workspace, connection) = connection_scope(&state, &connection).await?;
    state
        .history
        .set_explorer_filter(workspace, connection, filter.into())
        .await
        .map_err(|e| e.to_string())
}

/// "Hide" or "Show only" on the schemas, objects or columns chosen in the explorer: their
/// names, with their wildcard characters escaped, go into the connection's filter. Returns the
/// new filter.
#[command]
async fn filter_explorer_name(
    connection: ConnectionKeyItem,
    kind: FilterKindItem,
    names: Vec<String>,
    action: FilterActionItem,
    state: State<'_, AppState>,
) -> CmdResult<ExplorerFilterItem> {
    let (workspace, connection) = connection_scope(&state, &connection).await?;
    let mut filter = state
        .history
        .explorer_filter(workspace.clone(), connection.clone())
        .await
        .map_err(|e| e.to_string())?;
    let patterns: Vec<String> = names
        .iter()
        .map(|name| spelaion_driver_api::literal_pattern(name))
        .collect();
    match action {
        FilterActionItem::Hide => {
            for pattern in &patterns {
                filter.hide(kind.into(), pattern);
            }
        }
        FilterActionItem::ShowOnly => filter.show_only(kind.into(), &patterns),
    }
    state
        .history
        .set_explorer_filter(workspace, connection, filter.clone())
        .await
        .map_err(|e| e.to_string())?;
    Ok(ExplorerFilterItem::from(filter))
}

/// The explorer's bookmarks (ADR-026) of the personal connections and of every open folder's
/// (ADR-075), for the connections that exist now.
#[command]
async fn list_bookmarks(state: State<'_, AppState>) -> CmdResult<Vec<BookmarkItem>> {
    let mut workspaces = vec![spelaion_config::folder_scope(None)];
    workspaces.extend(library::open_scopes(&state).await);
    let open = state.open_configs().await;
    let shown = state.config().await;
    let mut all = Vec::new();
    for workspace in workspaces {
        let bookmarks = state
            .history
            .bookmarks(workspace.clone())
            .await
            .map_err(|e| e.to_string())?;
        for bookmark in bookmarks {
            if let Some(key) = kept_connection(&open, &shown, &workspace, &bookmark.connection) {
                all.push(BookmarkItem::stored(
                    bookmark,
                    ConnectionKeyItem::from(&key),
                ));
            }
        }
    }
    Ok(all)
}

#[command]
async fn add_bookmark(bookmark: BookmarkItem, state: State<'_, AppState>) -> CmdResult<()> {
    let (workspace, _) = connection_scope(&state, &bookmark.connection).await?;
    state
        .history
        .add_bookmark(workspace, bookmark.into())
        .await
        .map_err(|e| e.to_string())
}

/// Whether the bookmark was there.
#[command]
async fn remove_bookmark(bookmark: BookmarkItem, state: State<'_, AppState>) -> CmdResult<bool> {
    let (workspace, _) = connection_scope(&state, &bookmark.connection).await?;
    state
        .history
        .remove_bookmark(workspace, bookmark.into())
        .await
        .map_err(|e| e.to_string())
}

/// Where a connection's personal preferences are kept (its identity's store scope), and its id
/// as the store keys them, once `connection_in` accepted it.
async fn connection_scope(
    state: &AppState,
    connection: &ConnectionKeyItem,
) -> CmdResult<(String, String)> {
    let (config, id) = state.connection_config(connection).await?;
    Ok((
        spelaion_config::ConnectionKey::of(&config, &id).store_scope(),
        id.to_string(),
    ))
}

/// Whether there is a system keychain and it keeps what is saved. Without one (Linux with no
/// Secret Service running) the forms cannot offer to save a password: it is asked when connecting.
#[command]
async fn keychain_state() -> CmdResult<KeychainStateItem> {
    // Over D-Bus on Linux: kept off the async runtime.
    Ok(tokio::task::spawn_blocking(|| {
        spelaion_config::SecretBackend::keychain_state(&SystemBackend).into()
    })
    .await
    .unwrap_or(KeychainStateItem::Missing))
}

/// Engines shown when adding a connection, including the ones not supported yet, and after
/// them the engines of plugins the user added, which are not part of SpelaionDB (ADR-055).
#[command]
fn engine_catalog(state: State<'_, AppState>) -> Vec<EngineItem> {
    let engines = state.engines();
    let mut theirs: Vec<EngineItem> = engines
        .external_engines()
        .filter_map(EngineItem::of_external)
        .collect();
    theirs.sort_by(|a, b| a.name.cmp(&b.name));
    spelaion_core::engine_catalog()
        .into_iter()
        .map(EngineItem::from)
        .chain(theirs)
        .collect()
}

/// Tunnels a connection can use (from the repository and the personal directory).
/// `repository` is the open folder the connection form reads (its root: the one it saves
/// into, or the edited connection's, SDB-529); `None`, the shown folder. `personal`: the
/// profiles a personal connection may use with every open folder (ADR-075, SDB-659), whatever
/// `repository` says.
#[command]
async fn list_tunnels(
    repository: Option<String>,
    personal: bool,
    state: State<'_, AppState>,
) -> CmdResult<Vec<TunnelItem>> {
    if personal {
        let folders = state.folders.read().await;
        let open = folders.configs();
        return Ok(personal_tunnel_items(&folders.shown(), &config_refs(&open)));
    }
    let config = state.folder_config(repository.as_deref()).await?;
    Ok(tunnel_items(&config))
}

/// Every tunnel file of every open folder and the personal ones, as network profiles
/// (ADR-027, ADR-075), for Settings → Network.
#[command]
async fn network_profiles(state: State<'_, AppState>) -> CmdResult<Vec<NetworkProfileItem>> {
    let folders = state.folders.read().await;
    Ok(network_profile_items(&folders.configs(), &folders.shown()))
}

/// Tests a connection that may not be saved yet, step by step (ADR-032): every change to its
/// steps goes through `on_step`, its ticket to `job`, and `cancel_job` stops it. Nothing is
/// written: neither the file nor the keychain. `editing` is the connection being edited, if
/// any: its stored password is used when none is typed. `repository` is the open folder a
/// new connection would be saved into (its root, SDB-529); `None`, the shown folder.
/// `network_only` stops before logging in. The steps, their errors and the diagnostics come
/// from the core, redacted.
#[command]
#[allow(clippy::too_many_arguments)]
async fn test_connection(
    draft: ConnectionDraftItem,
    password: Option<String>,
    editing: Option<ConnectionKeyItem>,
    repository: Option<String>,
    network_only: bool,
    job: Channel<jobs::JobTicket>,
    on_step: Channel<Vec<TestStepItem>>,
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<ConnectionTestOutcome> {
    let draft = ConnectionDraft::try_from(draft)?;
    let name = draft.name.clone();
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    let resolved = {
        // An edited connection in its own folder's configuration (ADR-075); a new one in the
        // folder it would be saved into (SDB-529).
        let (config, edited) = match &editing {
            Some(key) => {
                let (config, id) = state.connection_config(key).await?;
                (config, Some(id))
            }
            None => (state.folder_config(repository.as_deref()).await?, None),
        };
        let open = state.open_configs().await;
        let resolved = resolve_form_draft(
            &config,
            &config_refs(&open),
            &trust,
            edited.as_ref(),
            &draft,
        );
        match resolved {
            Err(spelaion_config::ResolveError::Untrusted { root }) => {
                return Ok(ConnectionTestOutcome::Untrusted {
                    root: root.display().to_string(),
                });
            }
            Err(spelaion_config::ResolveError::Changed { root, change }) => {
                return Ok(ConnectionTestOutcome::changed(root, change));
            }
            Err(spelaion_config::ResolveError::MissingVariables { names }) => {
                return Ok(ConnectionTestOutcome::MissingVariables { names });
            }
            // Any other error is the test's first step.
            other => other,
        }
    };
    let tls_warning = resolved
        .as_ref()
        .ok()
        .and_then(spelaion_core::connection_tls_warning)
        .map(TlsWarningItem::from);
    let options = spelaion_core::TestOptions {
        scope: if network_only {
            spelaion_core::TestScope::Network
        } else {
            spelaion_core::TestScope::Full
        },
        known_hosts: KnownHosts::for_user(&state.user_dir),
        interaction: Arc::new(AppInteraction::for_window(
            app,
            state.pending.clone(),
            window.label(),
        )),
        password: password.filter(|p| !p.is_empty()).map(Secret::new),
        name,
    };
    let running = jobs::start(&state, jobs::JobKind::ConnectionTest, &job);
    let stop = {
        let cancel = running.cancel().clone();
        async move { cancel.cancelled().await }
    };
    let observer = |steps: &[spelaion_core::TestStep]| {
        let _ = on_step.send(steps.iter().map(TestStepItem::from).collect());
    };
    let report =
        spelaion_core::test_connection(resolved, &state.engines(), options, &observer, stop).await;
    drop(running);
    Ok(ConnectionTestOutcome::Tested {
        report: report.into(),
        tls_warning,
    })
}

/// The warning the add / edit connection form shows while it is filled in (SDB-395): the core
/// decides it from what is typed, and the network profile named, in the open folder the form
/// reads (`repository`, its root, SDB-529; `None`, the shown folder).
#[command]
async fn draft_tls_warning(
    draft: ConnectionDraftItem,
    repository: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<Option<TlsWarningItem>> {
    let draft = ConnectionDraft::try_from(draft)?;
    let config = state.folder_config(repository.as_deref()).await?;
    Ok(spelaion_core::connection_draft_tls_warning(&config, &draft).map(TlsWarningItem::from))
}

/// What the core refuses in the functions the connection form holds (ADR-072, point 3), one
/// entry per line, with why: the form shows each message beside its entry. Saving checks the
/// same again.
#[command]
fn connection_function_problems(lines: Vec<String>) -> Vec<FunctionEntryProblemItem> {
    spelaion_config::function_entry_problems(&lines)
        .into_iter()
        .map(FunctionEntryProblemItem::from)
        .collect()
}

/// The fields to fill in or to correct before the form can be saved or tested (SDB-741): the
/// core says which and why, and the form marks each one. For `editing`, in its own folder's
/// configuration; for a new one, in the folder it would be saved into.
#[command]
async fn connection_field_problems(
    draft: ConnectionDraftItem,
    editing: Option<ConnectionKeyItem>,
    repository: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<Vec<FieldProblemItem>> {
    let draft = ConnectionDraft::try_from(draft)?;
    let config = match &editing {
        Some(key) => state.connection_config(key).await?.0,
        None => state.folder_config(repository.as_deref()).await?,
    };
    Ok(draft
        .field_problems(&config, editing.is_some())
        .into_iter()
        .map(FieldProblemItem::from)
        .collect())
}

/// Whether the form's name is free where the connection would be saved (ADR-116), with the
/// rule saving applies: for a new connection, `personal`'s layer (else the open folder
/// `repository`, or the shown one) and `folder`; for `editing`, the core's
/// `edited_connection_name_taken` (a name it keeps is free). The form asks as the name is
/// typed; saving checks again.
#[command]
async fn connection_name_check(
    name: String,
    personal: bool,
    folder: String,
    editing: Option<ConnectionKeyItem>,
    repository: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<ConnectionNameCheckItem> {
    let check = match editing {
        Some(key) => {
            let (config, id) = state.connection_config(&key).await?;
            spelaion_config::edited_connection_name_taken(&config, &id, &name)
        }
        None => {
            let source = if personal {
                Source::User
            } else {
                Source::Workspace
            };
            let config = state.folder_config(repository.as_deref()).await?;
            spelaion_config::connection_name_taken(&config, source, &folder, &name, None)
        }
    };
    Ok(check.into())
}

/// Saves a new connection file (and, for `keychain`, its password) and reloads the
/// configuration. Returns the new connection's identity (its folder and id). A repository
/// connection goes into the open folder `repository` (its root, ADR-075), or the shown one.
#[command]
async fn add_connection(
    draft: ConnectionDraftItem,
    password: Option<String>,
    repository: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<ConnectionKeyItem> {
    let draft = ConnectionDraft::try_from(draft)?;
    // A Google engine's key is kept as its four fields, or refused (ADR-095).
    let password = password
        .map(|p| spelaion_core::secret_to_keep(draft.engine, Secret::new(p)))
        .transpose()?;
    let key = {
        let config = state.folder_config(repository.as_deref()).await?;
        let file = draft.to_file(&config).map_err(|e| e.to_string())?;
        check_setup_before_saving(&state, &config, &file)?;
        let id =
            spelaion_config::add_connection(&config, &draft, password.as_ref(), &SystemBackend)
                .map_err(|e| e.to_string())?;
        if id.source == Source::Workspace {
            state.change_trust(|trust| trust.accept_connection_write(&config, &id, &file))?;
        }
        spelaion_config::ConnectionKey::of(&config, &id)
    };
    state.reload().await;
    Ok(ConnectionKeyItem::from(&key))
}

/// A session setup the connection's sessions would refuse (ADR-037: a write on a read-only or
/// Production connection) is refused before it is saved, with the core's message.
fn check_setup_before_saving(
    state: &AppState,
    config: &spelaion_config::Config,
    file: &spelaion_config::ConnectionFile,
) -> CmdResult<()> {
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    let safeguards = spelaion_config::ConnectionTypes::load(config, &trust)
        .resolve(file.env.as_deref())
        .ok()
        .flatten()
        .map(|kind| kind.safeguards)
        .unwrap_or_default();
    spelaion_core::check_file_setup(file, &safeguards).map_err(|e| e.to_string())
}

/// Checks whether an existing connection can be opened in the editor.
#[command]
async fn connection_editor_access(
    connection: ConnectionKeyItem,
    state: State<'_, AppState>,
) -> CmdResult<EditorAccessOutcome> {
    let (config, id) = state.connection_config(&connection).await?;
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    match Resolver::new(&config, &trust, &SystemBackend).check_editor_access(id.source, Some(&id)) {
        Ok(()) => Ok(EditorAccessOutcome::Ready),
        Err(spelaion_config::ResolveError::Untrusted { root }) => {
            Ok(EditorAccessOutcome::Untrusted {
                root: root.display().to_string(),
            })
        }
        Err(spelaion_config::ResolveError::Changed { root, change }) => {
            Ok(EditorAccessOutcome::Changed {
                root: root.to_string_lossy().into_owned(),
                item: change.item,
                new: change.new,
                fields: change
                    .fields
                    .into_iter()
                    .map(|f| FieldChangeItem {
                        field: f.field,
                        before: f.before,
                        after: f.after,
                    })
                    .collect(),
            })
        }
        Err(e) => Err(e.to_string()),
    }
}

/// The form of an existing connection, to edit it.
#[command]
async fn connection_draft(
    connection: ConnectionKeyItem,
    state: State<'_, AppState>,
) -> CmdResult<EditedConnectionItem> {
    let (config, id) = state.connection_config(&connection).await?;
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    Resolver::new(&config, &trust, &SystemBackend)
        .check_editor_access(id.source, Some(&id))
        .map_err(|e| e.to_string())?;
    let entry = config
        .connection(&id)
        .ok_or_else(|| format!("connection {} does not exist", connection.id))?;
    let revision = spelaion_config::connection_revision(entry).map_err(|e| e.to_string())?;
    Ok(EditedConnectionItem {
        draft: ConnectionDraft::from_entry(entry).into(),
        revision,
        password_stored: spelaion_config::connection_password_stored(
            &config,
            entry,
            &SystemBackend,
        ),
    })
}

/// Saves an edited connection (same file; for `keychain`, a typed password replaces the
/// stored one) and reloads the configuration.
#[command]
async fn update_connection(
    connection: ConnectionKeyItem,
    draft: ConnectionDraftItem,
    password: Option<String>,
    revision: String,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let draft = ConnectionDraft::try_from(draft)?;
    // A Google engine's key is kept as its four fields, or refused (ADR-095).
    let password = password
        .map(|p| spelaion_core::secret_to_keep(draft.engine, Secret::new(p)))
        .transpose()?;
    {
        let (config, id) = state.connection_config(&connection).await?;
        let file = draft.to_file(&config).map_err(|e| e.to_string())?;
        check_setup_before_saving(&state, &config, &file)?;
        let written = spelaion_config::update_connection_at_revision(
            &config,
            &id,
            &draft,
            password.as_ref(),
            &SystemBackend,
            &revision,
        )
        .map_err(|e| e.to_string())?;
        if id.source == Source::Workspace {
            state.change_trust(|trust| trust.accept_connection_edit(&config, &id, &written))?;
        }
    }
    state.reload().await;
    Ok(())
}

/// The form mapped to another engine (ADR-030): what still applies is kept, the rest is
/// changed or dropped by the core; nothing is saved until the form is.
#[command]
fn change_connection_engine(
    draft: ConnectionDraftItem,
    engine: String,
) -> CmdResult<MappedConnectionItem> {
    let draft = ConnectionDraft::try_from(draft)?;
    let (mapped, change) = draft.with_engine(engine_named(&engine)?);
    Ok(MappedConnectionItem {
        draft: mapped.into(),
        change: change.into(),
    })
}

/// Duplicates a connection next to the original (ADR-030). A stored password is copied to the
/// copy's own keychain entry by the core; a repository connection must be as trusted.
#[command]
async fn duplicate_connection(
    connection: ConnectionKeyItem,
    state: State<'_, AppState>,
) -> CmdResult<DuplicatedItem> {
    let duplicated = {
        let (config, id) = state.connection_config(&connection).await?;
        state.change_trust(|trust| {
            spelaion_config::duplicate_connection(&config, trust, &id, &SystemBackend)
        })?
    };
    state.reload().await;
    Ok(DuplicatedItem {
        id: duplicated.id.to_string(),
        name: duplicated.name,
        password_copied: duplicated.password_copied,
    })
}

/// The text Ctrl+C puts on the clipboard for a connection: without secrets or programs.
#[command]
async fn copy_connection(
    connection: ConnectionKeyItem,
    state: State<'_, AppState>,
) -> CmdResult<ClipboardConnectionItem> {
    let (config, id) = state.connection_config(&connection).await?;
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    let copied = spelaion_config::connection_clipboard_text(&config, &trust, &id, &SystemBackend)
        .map_err(|e| e.to_string())?;
    Ok(ClipboardConnectionItem {
        text: copied.text,
        left_out: copied.left_out,
    })
}

/// A personal connection from clipboard text, checked by the core as untrusted input.
#[command]
async fn paste_connection(text: String, state: State<'_, AppState>) -> CmdResult<PastedItem> {
    let pasted = {
        let config = state.config().await;
        spelaion_config::paste_connection(&config, &text, &SystemBackend)
            .map_err(|e| e.to_string())?
    };
    state.reload().await;
    Ok(PastedItem {
        id: pasted.id.to_string(),
        name: pasted.name,
        left_out: pasted.left_out,
    })
}

/// The display name of an engine, as the catalog shows it.
fn engine_display_name(engine: spelaion_config::Engine) -> String {
    spelaion_core::engine_catalog()
        .into_iter()
        .find(|info| info.engine == Some(engine) && !info.is_kind())
        .map_or_else(|| engine.as_str().to_string(), |info| info.name.to_string())
}

/// The pattern new connections are named with (ADR-030).
#[command]
async fn get_connection_name_pattern(state: State<'_, AppState>) -> CmdResult<String> {
    state
        .history
        .connection_name_pattern()
        .await
        .map_err(|e| e.to_string())
}

/// Sets the pattern (checked by the core) or, with null, goes back to the default.
#[command]
async fn set_connection_name_pattern(
    pattern: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_connection_name_pattern(pattern)
        .await
        .map_err(|e| e.to_string())
}

/// Checks a pattern and shows what it gives for two sample connections, for Settings.
#[command]
fn preview_connection_name_pattern(pattern: String) -> NamePatternPreview {
    use spelaion_config::{Engine, NamePattern, NamePatternError, NameValues};
    let variables = spelaion_config::NAME_VARIABLES.map(String::from).to_vec();
    match NamePattern::parse(&pattern) {
        Ok(parsed) => {
            let server = NameValues {
                host: "db.example.com".into(),
                port: "5432".into(),
                database: "orders".into(),
                user: "app".into(),
                engine: engine_display_name(Engine::Postgres),
                env: "prod".into(),
                file: String::new(),
            };
            let file = NameValues {
                database: "shop".into(),
                file: "shop.sqlite".into(),
                engine: engine_display_name(Engine::Sqlite),
                env: "dev".into(),
                ..NameValues::default()
            };
            NamePatternPreview {
                server: parsed.render(&server),
                file: parsed.render(&file),
                error: None,
                unknown: Vec::new(),
                variables,
            }
        }
        Err(error) => NamePatternPreview {
            server: String::new(),
            file: String::new(),
            unknown: match &error {
                NamePatternError::Unknown(names) => names.clone(),
                NamePatternError::Unclosed
                | NamePatternError::Unopened
                | NamePatternError::Empty
                | NamePatternError::TooLong => Vec::new(),
            },
            error: Some(error.to_string()),
            variables,
        },
    }
}

/// The name the user's pattern gives the connection being added, as the form is now; null
/// when the pattern is empty (no suggestions).
#[command]
async fn suggest_connection_name(
    draft: ConnectionDraftItem,
    state: State<'_, AppState>,
) -> CmdResult<Option<String>> {
    let draft = ConnectionDraft::try_from(draft)?;
    let pattern = state
        .history
        .connection_name_pattern()
        .await
        .map_err(|e| e.to_string())?;
    if pattern.trim().is_empty() {
        return Ok(None);
    }
    // A pattern stored by an older version that no longer parses suggests nothing.
    Ok(spelaion_config::NamePattern::parse(&pattern).ok().map(|p| {
        p.render(&spelaion_config::NameValues::of_draft(
            &draft,
            &engine_display_name(draft.engine),
        ))
    }))
}

/// Deletes a connection file and its stored password. The UI closes its sessions first.
#[command]
async fn delete_connection(
    connection: ConnectionKeyItem,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let (scope, id) = {
        let (config, id) = state.connection_config(&connection).await?;
        spelaion_config::delete_connection(&config, &id, &SystemBackend)
            .map_err(|e| e.to_string())?;
        (
            spelaion_config::ConnectionKey::of(&config, &id).store_scope(),
            id.to_string(),
        )
    };
    // It is no longer a recent connection; a new one with its id starts without its past.
    let _ = state
        .history
        .forget_last_database(scope.clone(), id.clone())
        .await;
    let _ = state.history.forget_recent_connection(scope, id).await;
    announce_recent_connections(&app);
    state.reload().await;
    Ok(())
}

fn source_of(personal: bool) -> Source {
    if personal {
        Source::User
    } else {
        Source::Workspace
    }
}

fn secrets(passwords: Vec<Option<String>>) -> Vec<Option<Secret>> {
    passwords
        .into_iter()
        .map(|p| p.filter(|p| !p.is_empty()).map(Secret::new))
        .collect()
}

/// Passwords typed in the tunnel editor: one per hop, and the proxy's (ADR-027).
fn tunnel_passwords(
    hops: Vec<Option<String>>,
    proxy: Option<String>,
) -> spelaion_config::TunnelPasswords {
    spelaion_config::TunnelPasswords {
        hops: secrets(hops),
        proxy: proxy.filter(|p| !p.is_empty()).map(Secret::new),
    }
}

/// The form of an existing tunnel, to edit it. `repository` is the open folder whose profile
/// it is (its root, `TunnelItem::repository`; `None`: the shown folder, ADR-075, SDB-659).
#[command]
async fn tunnel_draft(
    name: String,
    personal: bool,
    repository: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<EditedTunnelItem> {
    let config = state.folder_config(repository.as_deref()).await?;
    let entry = config
        .tunnels
        .iter()
        .find(|t| t.source == source_of(personal) && t.name == name)
        .ok_or_else(|| format!("tunnel {name} does not exist"))?;
    let revision = spelaion_config::tunnel_revision(entry).map_err(|e| e.to_string())?;
    let stored = spelaion_config::tunnel_passwords_stored(&config, entry, &SystemBackend);
    Ok(EditedTunnelItem {
        draft: spelaion_config::TunnelDraft::from_entry(entry).into(),
        revision,
        hop_passwords_stored: stored.hops,
        proxy_password_stored: stored.proxy,
    })
}

/// Tests a network profile step by step (ADR-032): its proxy and each hop, opened and closed
/// again. Nothing is written. `passwords[i]` is the password typed for hop `i`; stored ones
/// are used when none is typed. Steps go through `on_step`, its ticket to `job`; `cancel_job`
/// stops it. `repository` is the open folder the profile belongs to (its root; `None`: the
/// shown folder, ADR-075, SDB-659): its paths and its trust are that folder's.
#[command]
#[allow(clippy::too_many_arguments)]
async fn test_tunnel(
    draft: TunnelDraftItem,
    passwords: Vec<Option<String>>,
    proxy_password: Option<String>,
    repository: Option<String>,
    job: Channel<jobs::JobTicket>,
    on_step: Channel<Vec<TestStepItem>>,
    window: tauri::Window,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<TunnelTestOutcome> {
    let draft = spelaion_config::TunnelDraft::from(draft);
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    let resolved = {
        let config = state.folder_config(repository.as_deref()).await?;
        match Resolver::new(&config, &trust, &SystemBackend).resolve_tunnel_draft(&draft) {
            Err(spelaion_config::ResolveError::Untrusted { .. }) => {
                return Ok(TunnelTestOutcome::Untrusted);
            }
            other => other,
        }
    };
    let running = jobs::start(&state, jobs::JobKind::ConnectionTest, &job);
    let stop = {
        let cancel = running.cancel().clone();
        async move { cancel.cancelled().await }
    };
    let observer = |steps: &[spelaion_core::TestStep]| {
        let _ = on_step.send(steps.iter().map(TestStepItem::from).collect());
    };
    let report = spelaion_core::test_network_profile(
        resolved,
        tunnel_passwords(passwords, proxy_password),
        &KnownHosts::for_user(&state.user_dir),
        Arc::new(AppInteraction::for_window(
            app,
            state.pending.clone(),
            window.label(),
        )),
        &observer,
        stop,
    )
    .await;
    drop(running);
    Ok(TunnelTestOutcome::Tested {
        report: report.into(),
    })
}

/// What `kubectl` is asked with, from the Kubernetes tab: empty fields mean the defaults.
fn kube_spec(k: KubernetesDraftItem) -> spelaion_config::ResolvedKubernetes {
    let text = |v: String| Some(v.trim().to_string()).filter(|v| !v.is_empty());
    spelaion_config::ResolvedKubernetes {
        context: text(k.context),
        namespace: text(k.namespace),
        resource: k.resource,
        kubeconfig: text(k.kubeconfig).map(PathBuf::from),
        kubectl: text(k.kubectl).unwrap_or_else(|| "kubectl".into()),
    }
}

async fn check_kube_editor(
    form: KubernetesDraftItem,
    editor: KubeEditor,
    state: &AppState,
) -> CmdResult<spelaion_config::ResolvedKubernetes> {
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    let open = state.open_configs().await;
    let shown = state.config().await;
    match editor {
        KubeEditor::Connection {
            personal,
            editing,
            repository,
            profile: Some(profile),
        } => {
            // An edited connection in its own folder (ADR-075); a new one in the one it goes to. A
            // personal one, in its profile's.
            let id = match &editing {
                Some(key) => Some(state.connection_config(key).await?.1),
                None => None,
            };
            let config = match &editing {
                Some(key) if key.folder.is_some() => state.connection_config(key).await?.0,
                Some(_) => new_kube_config(&open, &shown, true, None, Some(&profile))?,
                None => new_kube_config(
                    &open,
                    &shown,
                    personal,
                    repository.as_deref(),
                    Some(&profile),
                )?,
            };
            let resolver = spelaion_config::Resolver::new(&config, &trust, &SystemBackend);
            resolver
                .check_editor_access(source_of(personal), id.as_ref())
                .map_err(|e| e.to_string())?;
            let source = id.as_ref().map_or(source_of(personal), |id| id.source);
            let draft = spelaion_config::KubernetesDraft::from(form);
            let text = |v: String| Some(v).filter(|v| !v.trim().is_empty());
            resolver
                .kubernetes_profile_for_editor(
                    source,
                    &profile,
                    &spelaion_config::KubernetesConfig {
                        context: text(draft.context),
                        namespace: text(draft.namespace),
                        resource: draft.resource,
                        kubeconfig: text(draft.kubeconfig),
                        kubectl: text(draft.kubectl),
                    },
                )
                .map_err(|e| e.to_string())
        }
        KubeEditor::Connection {
            personal,
            editing,
            repository,
            profile: None,
        } => {
            // An edited connection in its own folder (ADR-075); a new one in the one it goes to.
            let (config, id) = match &editing {
                Some(key) => {
                    let (config, id) = state.connection_config(key).await?;
                    (config, Some(id))
                }
                None => (
                    new_kube_config(&open, &shown, personal, repository.as_deref(), None)?,
                    None,
                ),
            };
            spelaion_core::kube::editor_spec(
                &config,
                &trust,
                source_of(personal),
                id.as_ref(),
                kube_spec(form),
            )
            .map_err(|e| e.to_string())
        }
        KubeEditor::Profile {
            personal,
            editing,
            repository,
        } => {
            // The profile's own open folder (ADR-075, SDB-659), checked as the shown one is.
            let config = state.folder_config(repository.as_deref()).await?;
            spelaion_config::Resolver::new(&config, &trust, &SystemBackend)
                .check_tunnel_editor_access(source_of(personal), editing.as_deref())
                .map_err(|e| e.to_string())?;
            Ok(kube_spec(form))
        }
    }
}

/// The contexts of the kubeconfig, for the Kubernetes tab of the connection form (ADR-015).
#[command]
async fn kube_contexts(
    form: KubernetesDraftItem,
    editor: KubeEditor,
    state: State<'_, AppState>,
) -> CmdResult<Vec<String>> {
    let spec = check_kube_editor(form, editor, &state).await?;
    spelaion_core::kube::contexts(&spec)
        .await
        .map_err(|e| e.to_string())
}

/// The namespaces of the chosen context.
#[command]
async fn kube_namespaces(
    form: KubernetesDraftItem,
    editor: KubeEditor,
    state: State<'_, AppState>,
) -> CmdResult<Vec<String>> {
    let spec = check_kube_editor(form, editor, &state).await?;
    spelaion_core::kube::namespaces(&spec)
        .await
        .map_err(|e| e.to_string())
}

/// Names of one kind of resource (`svc`, `pod`, `deployment`) in the chosen namespace.
#[command]
async fn kube_names(
    form: KubernetesDraftItem,
    kind: String,
    editor: KubeEditor,
    state: State<'_, AppState>,
) -> CmdResult<Vec<String>> {
    let spec = check_kube_editor(form, editor, &state).await?;
    spelaion_core::kube::names(&spec, &kind)
        .await
        .map_err(|e| e.to_string())
}

/// The ports of the chosen resource: a service's ports or its containers' ports.
#[command]
async fn kube_ports(
    form: KubernetesDraftItem,
    editor: KubeEditor,
    state: State<'_, AppState>,
) -> CmdResult<Vec<KubePortItem>> {
    let spec = check_kube_editor(form, editor, &state).await?;
    spelaion_core::kube::ports(&spec)
        .await
        .map(|ports| ports.into_iter().map(Into::into).collect())
        .map_err(|e| e.to_string())
}

/// Saves a new tunnel (and its `keychain` passwords) and reloads the configuration.
/// `repository` is the open folder a repository profile is saved into (its root; `None`: the
/// shown folder, ADR-075, SDB-659), whose trust it is pinned in.
#[command]
async fn add_tunnel(
    draft: TunnelDraftItem,
    passwords: Vec<Option<String>>,
    proxy_password: Option<String>,
    repository: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<TunnelItem> {
    let personal = draft.personal;
    let draft = spelaion_config::TunnelDraft::from(draft);
    let name = {
        let config = state.folder_config(repository.as_deref()).await?;
        let file = draft.to_file(&config).map_err(|e| e.to_string())?;
        let name = spelaion_config::add_tunnel(
            &config,
            &draft,
            &tunnel_passwords(passwords, proxy_password),
            &SystemBackend,
        )
        .map_err(|e| e.to_string())?;
        if !personal {
            state.change_trust(|trust| trust.accept_tunnel_write(&config, &name, &file))?;
        }
        name
    };
    state.reload().await;
    let config = state.folder_config(repository.as_deref()).await?;
    let source = source_of(personal);
    config
        .tunnels
        .iter()
        .find(|t| t.source == source && t.name == name)
        .map(|t| TunnelItem::of(&config, t))
        .ok_or_else(|| format!("the network profile {name:?} was not found after saving"))
}

/// Saves an edited tunnel (same file and name) and reloads the configuration. `repository` is
/// the open folder whose profile it is (its root; `None`: the shown folder, ADR-075, SDB-659).
#[command]
#[allow(clippy::too_many_arguments)]
async fn update_tunnel(
    name: String,
    personal: bool,
    draft: TunnelDraftItem,
    passwords: Vec<Option<String>>,
    proxy_password: Option<String>,
    revision: String,
    repository: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let draft = spelaion_config::TunnelDraft::from(draft);
    {
        let config = state.folder_config(repository.as_deref()).await?;
        let written = spelaion_config::update_tunnel_at_revision(
            &config,
            source_of(personal),
            &name,
            &draft,
            &tunnel_passwords(passwords, proxy_password),
            &SystemBackend,
            &revision,
        )
        .map_err(|e| e.to_string())?;
        if !personal {
            state.change_trust(|trust| trust.accept_tunnel_edit(&config, &name, &written))?;
        }
    }
    state.reload().await;
    Ok(())
}

/// Deletes a tunnel that no connection uses, with its stored passwords. `repository` is the
/// open folder whose profile it is (its root; `None`: the shown folder, ADR-075, SDB-659).
#[command]
async fn delete_tunnel(
    name: String,
    personal: bool,
    repository: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    {
        let config = state.folder_config(repository.as_deref()).await?;
        spelaion_config::delete_tunnel(&config, source_of(personal), &name, &SystemBackend)
            .map_err(|e| e.to_string())?;
    }
    state.reload().await;
    Ok(())
}

/// Opens a session (`session` is chosen by the UI). If a password is needed, it says so
/// instead of failing, so the UI can ask for it.
#[command]
async fn connect(
    session: String,
    connection: ConnectionKeyItem,
    password: Option<String>,
    remember: bool,
    editor: bool,
    window: tauri::Window,
    state: State<'_, AppState>,
) -> Result<ConnectOutcome, ConnectErrorItem> {
    let app = window.app_handle().clone();
    let Some(folder) = state.folder.settled() else {
        return Err("the folder is changing; select a connection again".into());
    };
    let page = state.windows.page(window.label());
    let moves = state.moves.mark();
    let (config, id) = state.connection_config(&connection).await?;
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    let (resolved, history_workspace, connection_folder, definition) = {
        // A personal connection takes from every open folder only what tightens (ADR-075).
        let open = state.open_configs().await;
        let resolved = match Resolver::new(&config, &trust, &SystemBackend)
            .with_open_folders(&config_refs(&open))
            .resolve(&id)
        {
            Ok(resolved) => resolved,
            Err(spelaion_config::ResolveError::Untrusted { root }) => {
                return Ok(ConnectOutcome::Untrusted {
                    root: root.display().to_string(),
                });
            }
            Err(spelaion_config::ResolveError::Changed { root, change }) => {
                return Ok(ConnectOutcome::changed(root, change));
            }
            Err(spelaion_config::ResolveError::MissingVariables { names }) => {
                return Ok(ConnectOutcome::MissingVariables { names });
            }
            Err(e) => return Err(e.to_string().into()),
        };
        let key = spelaion_config::ConnectionKey::of(&config, &id);
        (
            resolved,
            key.store_scope(),
            key.folder().map(Path::to_path_buf),
            definition_now(&config, &open, &trust, &id),
        )
    };
    let save_to = match &resolved.password {
        spelaion_config::Password::Prompt { save_to } => save_to.clone(),
        spelaion_config::Password::None | spelaion_config::Password::Value(_) => None,
    };
    let engine = resolved.engine;
    let route = spelaion_core::RouteAddresses::of(&resolved);
    let password = password.map(Secret::new);
    let options = OpenOptions {
        tunnels: state.tunnels.clone(),
        known_hosts: KnownHosts::for_user(&state.user_dir),
        interaction: Arc::new(AppInteraction::for_window(
            app.clone(),
            state.pending.clone(),
            window.label(),
        )),
        password: password.clone(),
        read_only_session: false,
    };
    let open =
        match open_connection(resolved, &state.engines(), options, state.results.clone()).await {
            Ok(open) => open,
            Err(OpenError::PasswordRequired { save_to }) => {
                return Ok(ConnectOutcome::PasswordRequired {
                    can_remember: save_to.is_some(),
                });
            }
            Err(OpenError::Tunnel(
                spelaion_ssh::SshError::Cancelled | spelaion_ssh::SshError::HostKeyRejected { .. },
            )) => {
                return Ok(ConnectOutcome::Cancelled);
            }
            // SQLSTATE 28xxx: authorization rejected (password or user). Only then does it make
            // sense to ask for the password again; any other failure is shown as is.
            Err(OpenError::Driver(DriverError::Database {
                code: Some(code),
                message,
                ..
            })) if code.starts_with("28") => {
                state.log(
                    LogLevel::Warning,
                    &format!("the server refused the login of {id}: {message}"),
                );
                return Ok(ConnectOutcome::AuthFailed {
                    message,
                    can_remember: save_to.is_some(),
                });
            }
            Err(e) => {
                let message = e.to_string();
                state.log(
                    LogLevel::Warning,
                    &format!("could not connect to {id}: {message}"),
                );
                // What a network profile's program wrote is shown, never logged (ADR-076).
                return Err(ConnectErrorItem::opening(&e, &route));
            }
        };
    // Remember in the keychain only if it was asked for and the connection worked.
    if remember && let (Some(account), Some(secret)) = (save_to, &password) {
        // A Google engine's key is kept as its four fields (ADR-095).
        let secret = spelaion_core::secret_to_keep(engine, secret.clone())?;
        let config = state.config().await;
        let resolver = Resolver::new(&config, &trust, &SystemBackend);
        resolver
            .remember_password(&account, &secret)
            .map_err(|e| e.to_string())?;
    }
    let server_version = open
        .session
        .connection()
        .server_version()
        .await
        .map_err(|e| open.hide_secrets(&e.to_string()))?;
    let setup_skipped = open
        .setup
        .skipped
        .iter()
        .cloned()
        .map(SkippedSetupItem::from)
        .collect();
    // Editor tabs follow their transaction under their type's safeguards (ADR-031), with
    // smart commit as this user's waiver leaves it (ADR-101): the editor's own safeguards. The
    // explorer's and table data tabs' sessions stay in auto-commit.
    if editor {
        let safeguards = open.resolved.editor_safeguards(&*state.config().await);
        open.session.follow_transactions(&safeguards).await;
    }
    let mut sessions = state.sessions.lock().await;
    if !state.folder.still(folder) {
        drop(sessions);
        open.close().await;
        return Err("the folder changed while connecting; select a connection again".into());
    }
    // The page that asked is gone (SDB-791): the one that took its place numbers its tabs from
    // the first again, so this connection would take the place of another tab's. The commands
    // that connect from an open session need no such check: they look for that session again.
    if !state.windows.still(&page) {
        drop(sessions);
        open.close().await;
        return Err("the window loaded its page again while connecting".into());
    }
    let engine_mark = detected_engine_mark(&open);
    // Moved to another folder while it was opening: it lands under its identifier now.
    let id = state.moves.follow(moves, connection_folder.as_deref(), &id);
    open.moved_to(id.clone());
    let open = Arc::new(open);
    watch_session(&app, session.clone(), &open);
    let old = sessions.insert(
        session,
        DesktopSession {
            window: window.label().to_owned(),
            open,
            password,
            history_workspace: history_workspace.clone(),
            folder: connection_folder,
            definition,
            other_database: false,
            explorer_parent: None,
        },
    );
    drop(sessions);
    // A tab whose session was lost connects again here (nothing reconnects on its own,
    // ADR-007): the log says so, and whether its tunnel was the one that went down (SDB-537).
    let lost_tunnel = old.as_ref().map(|old| old.open.tunnel_down().is_some());
    let was_lost = old
        .as_ref()
        .is_some_and(|old| old.open.liveness().lost().is_some());
    if let Some(old) = old.and_then(|o| Arc::try_unwrap(o.open).ok()) {
        old.close().await;
    }
    // The user opened a session on it: it goes first in the recent connections (SDB-603). A
    // list that cannot be written now does not undo a connection that worked.
    let _ = state
        .history
        .use_recent_connection(history_workspace, id.to_string())
        .await;
    announce_recent_connections(window.app_handle());
    let connected = match (was_lost, lost_tunnel) {
        (true, Some(true)) => format!("reconnected to {id} through a new tunnel"),
        (true, _) => format!("reconnected to {id}"),
        (false, _) => format!("connected to {id}"),
    };
    state.log(LogLevel::Info, &connected);
    Ok(ConnectOutcome::Connected {
        server_version,
        engine_mark,
        setup_skipped,
    })
}

/// Open an independent tab from an existing explorer session, reusing its in-memory
/// credentials and exact resolved connection while the configuration still says the same
/// (SDB-426, the core decides): after a saved edit the saved file is resolved again, and the
/// typed password goes with it only to the same login, or the tab is told to connect as a new
/// one does. Passwords never cross back into the UI.
#[command]
async fn connect_from_session(
    source: String,
    session: String,
    database: Option<String>,
    editor: bool,
    window: tauri::Window,
    state: State<'_, AppState>,
) -> Result<FromSessionOutcome, ConnectErrorItem> {
    let app = window.app_handle().clone();
    if source == session {
        return Err("the source and target sessions must differ".into());
    }
    let Some(folder) = state.folder.settled() else {
        return Err("the folder is changing; select a connection again".into());
    };
    let (source_open, parts, history_workspace) = {
        let sessions = state.sessions.lock().await;
        let source = sessions
            .get(&source)
            .ok_or("the source connection is closed")?;
        let parts = SourceParts {
            resolved: source.open.resolved_now(),
            typed: source.password.clone(),
            folder: source.folder.clone(),
            definition: source.definition.clone(),
            other_database: source.other_database,
        };
        (source.open.clone(), parts, source.history_workspace.clone())
    };
    let connection_folder = parts.folder.clone();
    let other_database = parts.other_database;
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    let (open, shown) = {
        let folders = state.folders.read().await;
        (folders.configs(), folders.shown())
    };
    let Some(FromSource {
        resolved,
        password,
        definition,
    }) = from_source(parts, &open, &shown, &trust, &SystemBackend)?
    else {
        return Ok(FromSessionOutcome::ConnectAgain);
    };
    let options = OpenOptions {
        tunnels: state.tunnels.clone(),
        known_hosts: KnownHosts::for_user(&state.user_dir),
        interaction: Arc::new(AppInteraction::for_window(
            app.clone(),
            state.pending.clone(),
            window.label(),
        )),
        password: password.clone(),
        read_only_session: false,
    };
    let route = spelaion_core::RouteAddresses::of(&resolved);
    let open = open_connection(resolved, &state.engines(), options, state.results.clone())
        .await
        .map_err(|e| ConnectErrorItem::opening(&e, &route))?;
    // A connection that opens its databases as sessions never moves one with `USE` (ADR-094
    // point 4): the tab opens on the connection's own database, as a PostgreSQL one does.
    if let Some(database) =
        database.filter(|_| !spelaion_core::opens_databases_as_sessions(&open.resolved))
        && let Err(error) = open.session.connection().select_database(&database).await
    {
        let message = open.hide_secrets(&error.to_string());
        open.close().await;
        return Err(message.into());
    }
    let server_version = match open.session.connection().server_version().await {
        Ok(version) => version,
        Err(error) => {
            let message = open.hide_secrets(&error.to_string());
            open.close().await;
            return Err(message.into());
        }
    };
    if editor {
        // The editor's safeguards, with this user's smart commit waiver (ADR-101).
        let safeguards = open.resolved.editor_safeguards(&*state.config().await);
        open.session.follow_transactions(&safeguards).await;
    }
    let mut sessions = state.sessions.lock().await;
    if !state.folder.still(folder)
        || !sessions
            .get(&source)
            .is_some_and(|s| Arc::ptr_eq(&s.open, &source_open))
        || sessions.contains_key(&session)
    {
        drop(sessions);
        open.close().await;
        return Err("the source connection or folder changed while connecting".into());
    }
    open.moved_to(source_open.connection_id());
    let open = Arc::new(open);
    let used = open.connection_id().to_string();
    watch_session(&app, session.clone(), &open);
    sessions.insert(
        session,
        DesktopSession {
            window: window.label().to_owned(),
            open,
            password,
            history_workspace: history_workspace.clone(),
            folder: connection_folder,
            definition,
            other_database,
            explorer_parent: None,
        },
    );
    drop(sessions);
    // A tab opened from the explorer's session uses the connection too (SDB-603).
    let _ = state
        .history
        .use_recent_connection(history_workspace, used)
        .await;
    announce_recent_connections(&app);
    Ok(FromSessionOutcome::Connected { server_version })
}

/// Keeps a session alive if its connection asks for it, closes it when its type says it has
/// been idle too long (ADR-029), and tells the UI when it is lost or closed (ADR-028). Nothing
/// is reconnected or re-run here: the tab shows it and the user reconnects. A session
/// replaced in the meantime says nothing.
fn watch_session(app: &AppHandle, session: String, open: &Arc<OpenConnection>) {
    if let Some(interval) = open.resolved.keepalive {
        open.session.start_keep_alive(interval);
    }
    if let Some(seconds) = open.resolved.safeguards().close_idle_after {
        open.session
            .close_when_idle(std::time::Duration::from_secs(seconds.into()));
    }
    // An idle open transaction is warned about, then rolled back (ADR-081); the warning
    // travels with the transaction status, the rollback is told once.
    if let Some(seconds) = open.resolved.safeguards().close_idle_transaction_after
        && open.session.transaction_lifecycle().is_followed()
    {
        let app = app.clone();
        let tab = session.clone();
        open.session.roll_back_idle_transactions(
            std::time::Duration::from_secs(seconds.into()),
            move |done| {
                let _ = IdleTransactionRolledBack {
                    session: tab.clone(),
                    after_seconds: u32::try_from(done.after.as_secs()).unwrap_or(u32::MAX),
                    statements: done.statements,
                }
                .emit(&app);
            },
        );
    }
    forward_transaction(app, session.clone(), open);
    forward_run(app, session.clone(), open);
    let mut health = open.session.health();
    let watched = Arc::downgrade(open);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let (reason, idle) = match health
            .wait_for(|h| !matches!(h, SessionHealth::Alive))
            .await
        {
            Ok(health) => match &*health {
                SessionHealth::Lost { reason } => (reason.clone(), None),
                SessionHealth::IdleClosed { after } => (
                    format!(
                        "closed after {} s without use, as its connection type asks",
                        after.as_secs()
                    ),
                    Some(u32::try_from(after.as_secs()).unwrap_or(u32::MAX)),
                ),
                SessionHealth::Alive => return,
            },
            // The session was closed.
            Err(_) => return,
        };
        let Some(watched) = watched.upgrade() else {
            return;
        };
        // The last state read before the loss (ADR-031).
        let open_transaction = idle.is_none() && watched.session.transaction_lifecycle().is_open();
        let state = app.state::<AppState>();
        let mut sessions = state.sessions.lock().await;
        let current = sessions
            .get(&session)
            .is_some_and(|s| Arc::ptr_eq(&s.open, &watched));
        if !current {
            return;
        }
        // Into the app log by connection (SDB-537): an idle close is routine, a loss is not,
        // and a tunnel that went down is named as such.
        let id = watched.connection_id();
        let tunnel_down = watched.tunnel_down();
        match (idle, tunnel_down) {
            (Some(after), _) => state.log(
                LogLevel::Info,
                &format!("closed the idle session of {id} after {after} s without use"),
            ),
            (None, Some(why)) => state.log(
                LogLevel::Warning,
                &format!("the tunnel of {id} went down: {why}"),
            ),
            (None, None) => state.log(
                LogLevel::Warning,
                &format!("lost the session of {id}: {reason}"),
            ),
        }
        // An idle session is closed for real, freeing it on the server; the next use
        // reconnects only when the user asks.
        let closed = if idle.is_some() {
            sessions.remove(&session)
        } else {
            None
        };
        drop(sessions);
        drop(watched);
        let _ = SessionLost {
            session,
            reason,
            idle_seconds: idle,
            open_transaction,
        }
        .emit(&app);
        if let Some(open) = closed.and_then(|s| Arc::try_unwrap(s.open).ok()) {
            open.close().await;
        }
    });
}

/// Tells the UI every change of an editor tab's transaction (ADR-031), while that session is
/// still the tab's.
fn forward_transaction(app: &AppHandle, session: String, open: &Arc<OpenConnection>) {
    if !open.session.transaction_lifecycle().is_followed() {
        return;
    }
    let mut changes = open.session.transaction();
    let watched = Arc::downgrade(open);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while changes.changed().await.is_ok() {
            let status = *changes.borrow_and_update();
            // Compared by address, without holding the session: `disconnect` must still be
            // able to close it.
            let still_the_tabs = app
                .state::<AppState>()
                .sessions
                .lock()
                .await
                .get(&session)
                .is_some_and(|s| std::ptr::eq(Arc::as_ptr(&s.open), watched.as_ptr()));
            if !still_the_tabs {
                return;
            }
            let _ = TransactionChanged {
                session: session.clone(),
                status: status.into(),
            }
            .emit(&app);
        }
    });
}

/// Tells the UI every change of an editor tab's run state (SDB-370): running a statement,
/// paused after an error, cancelling, idle. The core sends it only when it changes, so this
/// adds no re-render (SDB-110). Stops once the session is no longer the tab's.
fn forward_run(app: &AppHandle, session: String, open: &Arc<OpenConnection>) {
    let mut changes = open.session.run_state();
    let watched = Arc::downgrade(open);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while changes.changed().await.is_ok() {
            let state = *changes.borrow_and_update();
            // Compared by address, without holding the session: `disconnect` must still be
            // able to close it.
            let still_the_tabs = app
                .state::<AppState>()
                .sessions
                .lock()
                .await
                .get(&session)
                .is_some_and(|s| std::ptr::eq(Arc::as_ptr(&s.open), watched.as_ptr()));
            if !still_the_tabs {
                return;
            }
            let _ = RunChanged {
                session: session.clone(),
                state: state.into(),
            }
            .emit(&app);
        }
    });
}

/// An editor tab's transaction, as the core last read it (ADR-031).
#[command]
async fn transaction_status(
    session: String,
    state: State<'_, AppState>,
) -> CmdResult<TransactionStatusItem> {
    let open = state.session(&session).await?;
    Ok(open.session.transaction_status().into())
}

/// Turns an editor tab's auto-commit on or off; the core refuses to turn it on while a
/// transaction is open (ADR-031).
#[command]
async fn set_auto_commit(
    session: String,
    on: bool,
    state: State<'_, AppState>,
) -> CmdResult<TransactionStatusItem> {
    let open = state.session(&session).await?;
    open.session
        .set_auto_commit(on)
        .await
        .map(Into::into)
        .map_err(|e| open.session.transaction_refusal(&e))
}

#[command]
async fn commit_transaction(
    session: String,
    state: State<'_, AppState>,
) -> CmdResult<TransactionOutcomeItem> {
    let open = state.session(&session).await?;
    open.session
        .commit()
        .await
        .map(Into::into)
        .map_err(|e| open.session.transaction_refusal(&e))
}

#[command]
async fn rollback_transaction(
    session: String,
    state: State<'_, AppState>,
) -> CmdResult<TransactionOutcomeItem> {
    let open = state.session(&session).await?;
    open.session
        .rollback()
        .await
        .map(Into::into)
        .map_err(|e| open.session.transaction_refusal(&e))
}

/// Of these sessions, the ones whose closing must be confirmed: a transaction with work in it
/// is open (ADR-031). The UI asks before closing a tab, switching its connection or
/// disconnecting; the core decides who needs the question.
#[command]
async fn sessions_to_confirm(
    sessions: Vec<String>,
    state: State<'_, AppState>,
) -> CmdResult<Vec<String>> {
    let opened: Vec<(String, Arc<OpenConnection>)> = {
        let map = state.sessions.lock().await;
        sessions
            .into_iter()
            .filter_map(|key| map.get(&key).map(|s| (key, s.open.clone())))
            .collect()
    };
    let mut out = Vec::new();
    for (key, open) in opened {
        if open.session.close_needs_confirmation().await {
            out.push(key);
        }
    }
    Ok(out)
}

/// Quits: the UI found nothing to ask, or the user confirmed (`QuitRequested`). Nothing is
/// committed, applied or saved; the servers roll back open transactions.
#[command]
async fn quit_app(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    if !state.quit.quit() {
        return Err(update::INSTALLING.into());
    }
    app.exit(0);
    Ok(())
}

/// The UI got `QuitRequested` and is deciding: a later close request asks it again instead of
/// quitting.
#[command]
async fn quit_asking(state: State<'_, AppState>) -> CmdResult<()> {
    state.quit.asking();
    Ok(())
}

/// The user went back from the quit question: the next close request asks again.
#[command]
async fn quit_cancelled(state: State<'_, AppState>) -> CmdResult<()> {
    state.quit.cancelled();
    Ok(())
}

/// The editor tabs whose closing must ask, for the quit question: from what each session
/// last read, with no round trip, so a server that does not answer cannot hold quitting. A lost
/// session is left out: its server already rolled its transaction back (SDB-372).
#[command]
async fn quit_open_transactions(state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    Ok(open_transactions(&*state.sessions.lock().await))
}

/// The editor tabs whose closing must ask, from what each session last read
/// (`Session::closing_asks_from_last_state`, the core's one rule).
fn open_transactions(sessions: &HashMap<String, DesktopSession>) -> Vec<String> {
    let mut open: Vec<String> = sessions
        .iter()
        .filter(|(_, s)| s.open.session.closing_asks_from_last_state())
        .map(|(key, _)| key.clone())
        .collect();
    open.sort();
    open
}

/// The window was asked to close (ADR-031). The UI decides, as it does before closing tabs: it
/// looks for row edits not applied, queries running and open transactions, asks if there are any,
/// and calls `quit_app` (at once when there is nothing to ask) or `quit_cancelled`. Nothing is
/// committed or rolled back here. Also without sessions, since the open tabs may be impossible to
/// save, which only the UI asks about (SDB-820). A page that does not listen yet, or is loading
/// again, is asked once it does, unless nothing can be lost ([`nothing_to_lose`]): then it closes.
///
/// The event loop never waits, not even for the sessions' lock. If a request was sent and the
/// UI never said it got it (it is frozen), the next close request quits.
fn on_close_requested(window: &tauri::Window, api: &tauri::CloseRequestApi) {
    let state = window.state::<AppState>();
    match state.quit.phase() {
        app_lifecycle::QuitPhase::Quitting => return,
        // No window closes in the middle of an update, whatever is open in it (SDB-806).
        app_lifecycle::QuitPhase::Installing => {
            api.prevent_close();
            return;
        }
        app_lifecycle::QuitPhase::Idle
        | app_lifecycle::QuitPhase::Sent
        | app_lifecycle::QuitPhase::Asking => {}
    }
    // Another window (SDB-30): its own page asks, about its own tabs only; quitting is the main
    // window's alone.
    if window.label() != windows::MAIN {
        let label = window.label();
        match state.windows.close_requested(label) {
            windows::CloseDecision::Close => return,
            windows::CloseDecision::AskThePage => {}
        }
        api.prevent_close();
        let _ =
            windows::WindowCloseRequested { install: false }.emit_to(window.app_handle(), label);
        return;
    }
    match ask_to_quit(window.app_handle()) {
        app_lifecycle::CloseDecision::Close => {}
        app_lifecycle::CloseDecision::Stay | app_lifecycle::CloseDecision::AskTheUi => {
            api.prevent_close();
        }
    }
}

/// The main window's close button, or ⌘Q, was pressed: whether the app ends now. When its page
/// must decide, it has been asked.
fn ask_to_quit(app: &AppHandle) -> app_lifecycle::CloseDecision {
    let state = app.state::<AppState>();
    // A command holding the sessions means there are some: the UI decides. A lost session
    // counts here too: its tab may hold row edits not applied, which only the UI knows, and the
    // UI asks about those (its transaction is gone with its connection: `open_transactions`).
    let no_sessions = state
        .sessions
        .try_lock()
        .map(|sessions| sessions.is_empty())
        .unwrap_or(false);
    let decision = state.quit.close_requested(nothing_to_lose(
        no_sessions,
        state.windows.listens(windows::MAIN),
        !state.windows.connection_windows().is_empty(),
        &state.jobs,
    ));
    if decision == app_lifecycle::CloseDecision::AskTheUi {
        // To the main window only: another window's page never answers for quitting.
        let _ = QuitRequested {}.emit_to(app, windows::MAIN);
    }
    decision
}

/// Whether the app may end without asking its page. Not while the page listens: only it knows
/// whether the open tabs can be kept. Nor with a connection's window, which may hold work its own
/// page knows about (SDB-30), nor while work runs that ending the app would cut (ADR-121).
fn nothing_to_lose(
    no_sessions: bool,
    page_listens: bool,
    connection_windows: bool,
    jobs: &jobs::Jobs,
) -> bool {
    no_sessions && !page_listens && !connection_windows && jobs::cut_by_ending(jobs).is_empty()
}

/// A window is gone (SDB-30): a quit that waited for it hears so, the results windows it owned
/// go with it, the sessions it opened close (none if its page already closed them), and the tab
/// whose results it showed shows them again. The main window going is the app quitting.
fn on_window_destroyed(window: &tauri::Window) {
    let label = window.label().to_owned();
    let app = window.app_handle().clone();
    if label == windows::MAIN {
        // The app quits with its main window: a results window left alone never keeps it.
        app.exit(0);
        return;
    }
    let state = app.state::<AppState>();
    let kind = state.windows.kind(&label);
    for owned in state.windows.closed(&label) {
        if let Some(results) = app.get_webview_window(&owned) {
            let _ = results.destroy();
        }
    }
    if let Some(windows::WindowKind::Results { owner, tab }) = kind {
        let _ = windows::ResultsWindowClosed { tab }.emit_to(&app, owner.as_str());
    }
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        close_window_sessions(&state, &label).await;
    });
}

/// Closes every session the window `label` opened, and only those, as `disconnect` closes one,
/// and frees the results of its tabs (SDB-30).
async fn close_window_sessions(state: &AppState, label: &str) {
    let removed = take_window_sessions(state, label).await;
    close_taken_sessions(removed).await;
}

/// Takes every session the window `label` opened, and only those, out of the open ones: from
/// here no command finds them. Their results are freed; closing them is left to the caller.
async fn take_window_sessions(state: &AppState, label: &str) -> Vec<DesktopSession> {
    let removed: Vec<(String, DesktopSession)> = {
        let mut sessions = state.sessions.lock().await;
        let keys: Vec<String> = sessions
            .iter()
            .filter(|(_, session)| session.window == label)
            .map(|(key, _)| key.clone())
            .collect();
        keys.into_iter()
            .filter_map(|key| sessions.remove(&key).map(|session| (key, session)))
            .collect()
    };
    removed
        .into_iter()
        .map(|(key, session)| {
            state.dashboards.stop(&key);
            state.result_tabs.close_editor(&key);
            session
        })
        .collect()
}

/// Closes sessions already taken out of the open ones. A run waiting for an answer after an
/// error stops (ADR-035); one that is executing goes on to its end, as when its tab closes.
async fn close_taken_sessions(sessions: Vec<DesktopSession>) {
    for session in sessions {
        session.open.session.stop_paused_run();
        if let Ok(open) = Arc::try_unwrap(session.open) {
            open.close().await;
        }
    }
}

/// Closes what the page before left open in the window `label`, whose page starts again
/// (SDB-791), and says which transactions that ends. `None` when it left no session, as on the
/// window's first page. Only the last state each session read is asked for, and the closing goes
/// on behind: a server that does not answer never keeps the new page from its first render.
async fn end_page(app: &AppHandle, label: &str) -> Option<windows::EndedPageItem> {
    let state = app.state::<AppState>();
    let sessions = take_window_sessions(&state, label).await;
    if sessions.is_empty() {
        return None;
    }
    let mut transactions: Vec<String> = sessions
        .iter()
        .filter(|session| session.open.session.closing_asks_from_last_state())
        .map(|session| session.open.resolved.name.clone())
        .collect();
    transactions.sort();
    state.log(
        LogLevel::Warning,
        &format!(
            "the page of the window {label} loaded again: closing its sessions ({}), with a transaction open in {}",
            sessions.len(),
            transactions.len()
        ),
    );
    tauri::async_runtime::spawn(close_taken_sessions(sessions));
    Some(windows::EndedPageItem { transactions })
}

#[command]
async fn disconnect(session: String, state: State<'_, AppState>) -> CmdResult<()> {
    // Its dashboard stops with it (SDB-192).
    state.dashboards.stop(&session);
    let (removed, children) = {
        let mut sessions = state.sessions.lock().await;
        let removed = sessions.remove(&session);
        // The other databases its explorer opened close with it (ADR-074, SDB-504).
        let children: Vec<String> = sessions
            .iter()
            .filter(|(_, s)| s.explorer_parent.as_deref() == Some(session.as_str()))
            .map(|(key, _)| key.clone())
            .collect();
        let children: Vec<DesktopSession> = children
            .iter()
            .filter_map(|key| sessions.remove(key))
            .collect();
        (removed, children)
    };
    for open in removed.into_iter().chain(children) {
        // A run waiting for an answer after an error stops: its tab is gone (ADR-035). A run
        // that is executing goes on to its end, as before.
        open.open.session.stop_paused_run();
        if let Ok(open) = Arc::try_unwrap(open.open) {
            open.close().await;
        }
    }
    Ok(())
}

#[command]
async fn list_processes(
    session: String,
    state: State<'_, AppState>,
) -> CmdResult<ProcessSnapshotItem> {
    let open = state.session(&session).await?;
    let snapshot = spelaion_core::list_processes(&open.session).await?;
    Ok(ProcessSnapshotItem {
        own_id: snapshot.own_id,
        limited: snapshot.limited,
        processes: snapshot
            .processes
            .into_iter()
            .map(|p| ProcessItem {
                id: p.id,
                user: p.user,
                host: p.host,
                database: p.database,
                command: p.command,
                seconds: p.seconds,
                state: p.state,
                sql: p.sql,
                sql_truncated: p.sql_truncated,
                identity: p.identity,
                activity: p.activity,
            })
            .collect(),
    })
}

#[command]
async fn control_process(
    session: String,
    target: ProcessTargetItem,
    terminate: bool,
    confirmed: bool,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let open = state.session(&session).await?;
    let target = spelaion_core::ProcessTarget {
        id: target.id,
        user: target.user,
        host: target.host,
        command: target.command,
        sql: target.sql,
        identity: target.identity,
    };
    spelaion_core::control_process(
        &open.session,
        &target,
        terminate,
        // The connection's read-only, or the session's (SDB-395).
        open.session.is_read_only(),
        confirmed,
    )
    .await
}

/// The server's locks, waits and blocking tree, read once on the monitor's session.
#[command]
async fn list_locks(session: String, state: State<'_, AppState>) -> CmdResult<LockSnapshotItem> {
    let open = state.session(&session).await?;
    let snapshot = spelaion_core::list_locks(&open.session).await?;
    Ok(LockSnapshotItem {
        own_id: snapshot.own_id,
        truncated: snapshot.truncated,
        locks: snapshot
            .locks
            .into_iter()
            .map(|l| LockItem {
                session: l.session,
                object: l.object,
                lock_type: l.lock_type,
                mode: l.mode,
                granted: l.granted,
                seconds: l.seconds,
                detail: l.detail,
            })
            .collect(),
        waits: snapshot
            .waits
            .into_iter()
            .map(|w| LockWaitItem {
                waiting: w.waiting,
                blocking: w.blocking,
            })
            .collect(),
        tree: snapshot
            .tree
            .into_iter()
            .map(|n| BlockingNodeItem {
                session: n.session,
                depth: n.depth,
                cycle: n.cycle,
            })
            .collect(),
    })
}

/// Every setting, variable, status counter or property the server exposes.
#[command]
async fn server_settings(
    session: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<ServerSettingItem>> {
    let open = state.session(&session).await?;
    let settings = spelaion_core::server_settings(&open.session).await?;
    Ok(settings
        .into_iter()
        .map(|s| ServerSettingItem {
            name: s.name,
            value: s.value,
            kind: match s.kind {
                spelaion_core::SettingKind::Setting => "setting",
                spelaion_core::SettingKind::Variable => "variable",
                spelaion_core::SettingKind::Status => "status",
                spelaion_core::SettingKind::Property => "property",
            }
            .into(),
            category: s.category,
            description: s.description,
            source: s.source,
        })
        .collect())
}

/// A table's size on disk, index size and row estimate, from the catalog's statistics;
/// `None` when the engine keeps none or the object is not a table.
#[command]
async fn table_stats(
    session: String,
    schema: String,
    table: String,
    state: State<'_, AppState>,
) -> CmdResult<Option<TableStatsItem>> {
    let open = state.session(&session).await?;
    let stats = spelaion_core::table_stats(&open.session, &schema, &table).await?;
    Ok(stats.map(|s| TableStatsItem {
        total_bytes: s.total_bytes,
        table_bytes: s.table_bytes,
        index_bytes: s.index_bytes,
        row_estimate: s.row_estimate,
    }))
}

/// Runs a script and keeps sending events through the channel. Returns as soon as it starts.
#[command]
async fn run_script(
    session: String,
    sql: String,
    confirmed: bool,
    options: RunOptionsItem,
    placement: ResultPlacementItem,
    on_event: Channel<ScriptEvent>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    start_script(
        &state, &session, sql, confirmed, options, placement, on_event, None, None,
    )
    .await
}

/// Answers a run paused after an error (ADR-035). The core refuses a ticket that is not the
/// pause it is waiting on.
#[command]
async fn answer_script_error(
    session: String,
    ticket: u32,
    answer: ErrorAnswerItem,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let open = state.session(&session).await?;
    open.session
        .answer_error(spelaion_core::ErrorTicket(ticket.into()), answer.into())
        .map_err(|e| e.to_string())
}

/// `results`: the key the run's results are kept under, when it is not the session's own (a
/// notebook cell's, ADR-087).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn start_script(
    state: &AppState,
    session: &str,
    sql: String,
    confirmed: bool,
    mut options: RunOptionsItem,
    placement: ResultPlacementItem,
    on_event: Channel<ScriptEvent>,
    page: Option<(String, Vec<SortKeyItem>)>,
    results: Option<String>,
) -> CmdResult<()> {
    let echoes = std::mem::take(&mut options.echoes);
    let included = std::mem::take(&mut options.files);
    let (original, page_sort) = match page {
        Some((original, sort)) => (Some(original), Some(sort)),
        None => (None, None),
    };
    let editor = results.as_deref().unwrap_or(session);
    let (open, workspace) = {
        let sessions = state.sessions.lock().await;
        let session = sessions
            .get(session)
            .ok_or_else(|| format!("there is no open connection for {session}"))?;
        (session.open.clone(), session.history_workspace.clone())
    };
    // The core decides what may run: a read-only connection refuses anything but reads,
    // settings and transaction control (ADR-053), whatever was confirmed; then what needs
    // confirmation, which the UI asks first (`script_risks`): a run that skipped the question
    // is refused by the core, whatever its error mode.
    spelaion_core::check_run(
        &open.session,
        &sql,
        &open.resolved.editor_safeguards(&*state.config().await),
        confirmed,
    )
    .map_err(|e| e.to_string())?;
    // What runs is what was checked: a file the run included that changed since the guard's
    // question refuses it before anything runs (ADR-078, point 4). Only hashed, never read again.
    if !included.is_empty() {
        let files: Vec<spelaion_core::IncludedFile> =
            included.into_iter().map(Into::into).collect();
        tokio::task::spawn_blocking(move || spelaion_core::check_included_files(&files))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
    }
    // Only a run the core accepted replaces results, and the core decides which (SDB-378).
    let mut placed = RunEvents::new(
        state
            .begin_results(editor, placement.into(), &open, &sql, original.as_deref())
            .await?,
    );
    let _ = on_event.send(placed.started(page_sort));
    // Whether to roll back only failed statements in a transaction (ADR-086): the user's
    // setting, read by the core for every run; one that cannot be read is off.
    let statement_savepoints = state
        .history
        .script_preferences()
        .await
        .is_ok_and(|p| p.statement_savepoints);
    let events = state.history.run_script_in_context(
        &open.session,
        &sql,
        spelaion_core::HistoryScope {
            workspace,
            connection: open.connection_id().to_string(),
            database: (!open.resolved.params.database.is_empty())
                .then(|| open.resolved.params.database.clone()),
            switchable_database: spelaion_core::statement_database::switches_database(
                open.resolved.engine,
            ),
        },
        original,
        spelaion_core::ScriptOptions {
            on_error: options.on_error.into(),
            // The run's own timeout wins over the connection's; 0 is none.
            statement_timeout: match options.timeout_seconds {
                Some(0) => None,
                Some(seconds) => Some(std::time::Duration::from_secs(seconds.into())),
                None => open.resolved.statement_timeout,
            },
            statement_savepoints,
        },
    );
    // A big result streams hundreds of batches a second: the window gets its row count a few
    // times a second, so redrawing it never keeps Cancel from answering.
    let events = spelaion_core::coalesce_rows(events, spelaion_core::ROWS_PROGRESS_INTERVAL);
    // The script's `@echo` lines, each when the run reaches it (ADR-078).
    let mut events =
        spelaion_core::with_echoes(events, echoes.into_iter().map(Into::into).collect());
    tauri::async_runtime::spawn(async move {
        // `open` lives while the script runs, even if the UI closes the tab halfway.
        let _keep = open;
        while let Some(item) = events.next().await {
            // Keep consuming after the tab closes: executed statements still need their
            // completion/error recorded, and later statements must not be silently aborted.
            let event = match item {
                spelaion_core::RunItem::Event(event) => placed.event(event),
                spelaion_core::RunItem::Echo(spelaion_core::EchoLine::Echo(text)) => {
                    ScriptEvent::Echo { text }
                }
                spelaion_core::RunItem::Echo(spelaion_core::EchoLine::Included(file)) => {
                    ScriptEvent::Included { file }
                }
                spelaion_core::RunItem::Echo(spelaion_core::EchoLine::SetHoldsSemicolon(name)) => {
                    ScriptEvent::SetHoldsSemicolon { name }
                }
            };
            let _ = on_event.send(event);
        }
    });
    Ok(())
}

/// Whether a SELECT matches the conservative rules for fetching pages, ordered by the grid's
/// `sort` first (result columns by position; none for the query's own order).
#[command]
async fn query_page_supported(
    session: String,
    sql: String,
    sort: Vec<SortKeyItem>,
    state: State<'_, AppState>,
) -> CmdResult<bool> {
    let open = state.session(&session).await?;
    Ok(spelaion_core::query_pages_exactly(&open.session, &sql, &sort_keys(sort)).await)
}

/// Run an editor query, using the first page when the core can page it exactly. A grid
/// sort the page cannot follow falls back to the query's order, then to running as written.
#[allow(clippy::too_many_arguments)]
#[command]
async fn run_query_page(
    session: String,
    sql: String,
    limit: u32,
    sort: Vec<SortKeyItem>,
    confirmed: bool,
    options: RunOptionsItem,
    placement: ResultPlacementItem,
    on_event: Channel<ScriptEvent>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let (sql, page) = first_query_page(&state, &session, sql, limit, sort).await?;
    start_script(
        &state, &session, sql, confirmed, options, placement, on_event, page, None,
    )
    .await
}

/// What a run of `sql` sends: its first page of `limit` rows when the core can page it exactly
/// (ADR-054), with the original text and the grid's sort it used; else `sql` as written. An
/// editor query's and a notebook cell's (SDB-536).
pub(crate) async fn first_query_page(
    state: &AppState,
    session: &str,
    sql: String,
    limit: u32,
    sort: Vec<SortKeyItem>,
) -> CmdResult<(String, Option<(String, Vec<SortKeyItem>)>)> {
    if !(1..=spelaion_core::MAX_PAGE_ROWS).contains(&u64::from(limit)) {
        return Err(format!(
            "a page holds from 1 to {} rows",
            spelaion_core::MAX_PAGE_ROWS
        ));
    }
    let open = state.session(session).await?;
    Ok(
        match spelaion_core::editor_query_page_sql(
            &open.session,
            &sql,
            limit.into(),
            &sort_keys(sort.clone()),
        )
        .await
        {
            Some((paged, used_sort)) => (
                paged,
                Some((sql, if used_sort { sort } else { Vec::new() })),
            ),
            None => (sql, None),
        },
    )
}

/// The UI requests subsequent pages of the read it already confirmed. The core only permits
/// eligible read queries to be paged, and appends each page at the expected offset.
#[command]
async fn append_query_page(
    session: String,
    result: u32,
    sql: String,
    limit: u32,
    offset: u32,
    sort: Vec<SortKeyItem>,
    state: State<'_, AppState>,
) -> CmdResult<u32> {
    let open = state.session(&session).await?;
    let added = spelaion_core::append_query_page(
        &open.session,
        ResultId(result.into()),
        &sql,
        limit.into(),
        offset.into(),
        &sort_keys(sort),
    )
    .await?;
    Ok(u32::try_from(added).unwrap_or(u32::MAX))
}

#[command]
async fn count_query_rows(
    session: String,
    sql: String,
    state: State<'_, AppState>,
) -> CmdResult<f64> {
    let open = state.session(&session).await?;
    Ok(spelaion_core::count_query_rows(&open.session, &sql).await? as f64)
}

/// The transposed view of `rows` of a result (SDB-386): positions of its current view, shown
/// as columns, one row per column of the result, numbered from `first_number` as the grid
/// numbers them. A result of its own in the core, freed with `release_result`; the labels head
/// its first two columns in the user's language.
#[command]
async fn transpose_rows(
    result: u32,
    rows: Vec<u32>,
    first_number: u32,
    column_label: String,
    type_label: String,
    state: State<'_, AppState>,
) -> CmdResult<TransposedItem> {
    let rows: Vec<usize> = rows.into_iter().map(|row| row as usize).collect();
    spelaion_core::transpose(
        &state.results,
        ResultId(result.into()),
        &rows,
        first_number.into(),
        &column_label,
        &type_label,
    )
    .map(TransposedItem::from)
    .map_err(|e| e.to_string())
}

/// How many rows "Load every row" would load and roughly how much memory they take: the rows
/// counted on the server, the memory from what a loaded row of `result` takes now.
#[command]
async fn load_estimate(
    session: String,
    result: u32,
    source: LoadSourceItem,
    state: State<'_, AppState>,
) -> CmdResult<LoadEstimateItem> {
    let open = state.session(&session).await?;
    let target = ResultId(result.into());
    let estimate = match source {
        LoadSourceItem::Query { sql } => {
            spelaion_core::estimate_query_load(&open.session, target, &sql).await?
        }
        LoadSourceItem::Table {
            schema,
            name,
            filter,
        } => {
            spelaion_core::estimate_table_load(&open.session, target, &schema, &name, &filter)
                .await?
        }
    };
    Ok(estimate.into())
}

/// Loads keyset pages of a paged query (ADR-054) into `result`, which holds `offset` rows,
/// until it holds `until` rows (every row without it) or the query has no more. The rows held
/// go to `on_progress` after each page; its ticket goes to `job` at once, and `cancel_job` with
/// it stops the load, keeping the pages loaded before.
#[allow(clippy::too_many_arguments)]
#[command]
async fn load_query_rows(
    session: String,
    job: Channel<jobs::JobTicket>,
    result: u32,
    sql: String,
    offset: u32,
    sort: Vec<SortKeyItem>,
    until: Option<u32>,
    on_progress: Channel<u32>,
    state: State<'_, AppState>,
) -> CmdResult<LoadedRowsItem> {
    let open = state.session(&session).await?;
    let running = jobs::start(&state, jobs::JobKind::RowLoad, &job);
    let cancel = Arc::new(spelaion_core::LoadCancel::new());
    let progress = move |rows: u64| {
        let _ = on_progress.send(u32::try_from(rows).unwrap_or(u32::MAX));
    };
    let sort = sort_keys(sort);
    let load = spelaion_core::load_query_rows(
        &open.session,
        ResultId(result.into()),
        &sql,
        offset.into(),
        &sort,
        until.map(u64::from),
        spelaion_core::LOAD_PAGE_ROWS,
        &cancel,
        &progress,
    );
    // A cancel of the job stops the load as the core does: no page after it, the one being
    // read through the session (SDB-266). The load then ends as cancelled, with its pages.
    let stop = async {
        running.cancel().cancelled().await;
        cancel.cancel(&open.session).await;
        std::future::pending::<()>().await
    };
    let outcome = tokio::select! {
        biased;
        outcome = load => outcome,
        () = stop => unreachable!("the stop never ends"),
    };
    drop(running);
    Ok(outcome?.into())
}

/// Every row of a table data tab's table that its filter keeps, in its pages' order: "Load
/// every row" (SDB-386). Written and checked by the core like a page.
#[command]
async fn table_rows_sql(
    session: String,
    schema: String,
    name: String,
    filter: String,
    order_by: String,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    spelaion_core::table_rows_sql_by_key(&open.session, &schema, &name, &filter, &order_by).await
}

/// The last page of a table data tab: its rows counted now, and the page that holds the last.
#[command]
async fn last_table_page(
    session: String,
    schema: String,
    name: String,
    filter: String,
    page_size: u32,
    state: State<'_, AppState>,
) -> CmdResult<LastPageItem> {
    let open = state.session(&session).await?;
    spelaion_core::last_table_page(&open.session, &schema, &name, &filter, page_size.into())
        .await
        .map(LastPageItem::from)
}

/// The `:name` placeholders of a script, in order, so the UI can ask for their values.
#[command]
async fn script_params(
    session: String,
    sql: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<String>> {
    let open = state.session(&session).await?;
    Ok(spelaion_core::script_params(
        open.session.dialect().as_ref(),
        &sql,
    ))
}

/// The script with its placeholders replaced by the values as literals, written by the core
/// with the engine's quoting.
#[command]
async fn bind_params(
    session: String,
    sql: String,
    values: HashMap<String, String>,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    spelaion_core::bind_params(open.session.dialect().as_ref(), &sql, &values)
        .map_err(|e| e.to_string())
}

/// The values a tab's `${name}` variables take (SDB-383): its connection's, from the local
/// store, under the tab's own (`tab`), which win. Nothing else is ever read for a name.
async fn variable_values(
    state: &AppState,
    session: &str,
    tab: HashMap<String, String>,
) -> CmdResult<(Arc<OpenConnection>, HashMap<String, String>)> {
    let (open, workspace) = {
        let sessions = state.sessions.lock().await;
        let entry = sessions
            .get(session)
            .ok_or_else(|| format!("there is no open connection for {session}"))?;
        (entry.open.clone(), entry.history_workspace.clone())
    };
    let mut values: HashMap<String, String> = state
        .history
        .connection_variables(workspace, open.connection_id().to_string())
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .collect();
    values.extend(tab);
    Ok((open, values))
}

/// The folder tree a file tab's `@include` lines may read (ADR-078, point 7): the innermost
/// open folder holding `file`, else its own folder; `None` for a console (no file).
async fn script_tree(
    state: &AppState,
    file: Option<String>,
) -> CmdResult<Option<spelaion_core::ScriptTree>> {
    let Some(file) = file else {
        return Ok(None);
    };
    let folders = state.folders.read().await.paths();
    tokio::task::spawn_blocking(move || {
        spelaion_core::ScriptTree::for_file(Path::new(&file), &folders)
    })
    .await
    .map_err(|e| e.to_string())?
    .map(Some)
    .map_err(|e| e.to_string())
}

/// The `${name}` variables of a script's statements, in order, and which of them have no
/// value yet (neither the tab's nor its connection's, nor an earlier `@set`'s, in the script or
/// a file it includes), so the UI can ask for those. `file`: the tab's `.sql` file, `null` for
/// a console.
#[command]
async fn script_variables(
    session: String,
    sql: String,
    tab: HashMap<String, String>,
    file: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<ScriptVariablesItem> {
    let (open, values) = variable_values(&state, &session, tab).await?;
    let dialect = open.session.dialect();
    let names = spelaion_core::script_variables(dialect.as_ref(), &sql);
    let tree = script_tree(&state, file).await?;
    // A name an earlier `@set` gives is not asked for, nor one an `@unset` removed (ADR-078);
    // included files are read for it, on a blocking thread.
    let missing = tokio::task::spawn_blocking(move || {
        spelaion_core::missing_variables(dialect.as_ref(), &sql, &values, tree.as_ref())
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(ScriptVariablesItem { names, missing })
}

/// The script with its client commands resolved and its variables' values written in, by the
/// core, before anything else reads it (ADR-078): `@set` and `@unset` change the values from
/// their line on for this run only (never the tab's or the connection's), `@echo` lines and
/// included files' names come back to be shown when the run reaches them, and `@include` puts
/// a `.sql` file of the tab's folder tree in place, read here once. The run sends the text, and
/// its guard and read-only check read it. `file`: the tab's `.sql` file, `null` for a console,
/// which refuses `@include`. Refused as `substitute_variables` refuses a value, and for what
/// `@include` refuses.
#[command]
async fn resolve_script(
    session: String,
    sql: String,
    tab: HashMap<String, String>,
    file: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<ResolvedScriptItem> {
    let (open, values) = variable_values(&state, &session, tab).await?;
    let dialect = open.session.dialect();
    let tree = script_tree(&state, file).await?;
    let resolved = tokio::task::spawn_blocking(move || {
        spelaion_core::resolve_script(dialect.as_ref(), &sql, &values, tree.as_ref())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    Ok(ResolvedScriptItem {
        text: resolved.text,
        echoes: resolved.echoes.into_iter().map(Into::into).collect(),
        origins: resolved.origins.into_iter().map(Into::into).collect(),
        files: resolved.files.into_iter().map(Into::into).collect(),
    })
}

/// The script with its variables' values written in, by the core, before anything else reads
/// it: the guard, the read-only checks and the run are given this text. Refused when a value
/// would change how the script is split or read.
#[command]
async fn substitute_variables(
    session: String,
    sql: String,
    tab: HashMap<String, String>,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let (open, values) = variable_values(&state, &session, tab).await?;
    spelaion_core::substitute_variables(open.session.dialect().as_ref(), &sql, &values)
        .map_err(|e| e.to_string())
}

/// A connection's variables, by name (SDB-383): local values, kept in the local store.
#[command]
async fn connection_variables(
    connection: ConnectionKeyItem,
    state: State<'_, AppState>,
) -> CmdResult<Vec<VariableItem>> {
    let (workspace, connection) = connection_scope(&state, &connection).await?;
    Ok(state
        .history
        .connection_variables(workspace, connection)
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|(name, value)| VariableItem { name, value })
        .collect())
}

/// Sets one of a connection's variables, or removes it (`null`). The store refuses a name or
/// a value that cannot be one.
#[command]
async fn set_connection_variable(
    connection: ConnectionKeyItem,
    name: String,
    value: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let (workspace, connection) = connection_scope(&state, &connection).await?;
    state
        .history
        .set_connection_variable(workspace, connection, name, value)
        .await
        .map_err(|e| e.to_string())
}

/// Whether a name and a value can be a variable's, as the core decides it (for a tab's own
/// variables, which never leave the page's memory).
#[command]
async fn variable_is_valid(name: String, value: String) -> CmdResult<bool> {
    Ok(spelaion_core::is_variable_name(&name) && spelaion_core::is_variable_value(&value))
}

/// The editor's questions before a run: the type's safeguards with this user's waivers, as
/// the personal file says now (ADR-098).
fn risks_of(
    open: &OpenConnection,
    sql: &str,
    config: &Config,
) -> Vec<spelaion_core::RiskyStatement> {
    spelaion_core::run_risks(&open.session, sql, &open.resolved.editor_safeguards(config))
}

/// Statements of a script that need confirmation before `run_script`: a DELETE or UPDATE
/// without WHERE, DROP, TRUNCATE, and whatever the connection's type asks for (ADR-029).
#[command]
async fn script_risks(
    session: String,
    sql: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<RiskyItem>> {
    let open = state.session(&session).await?;
    Ok(risks_of(&open, &sql, &*state.config().await)
        .into_iter()
        .map(RiskyItem::from)
        .collect())
}

#[command]
async fn cancel(session: String, state: State<'_, AppState>) -> CmdResult<()> {
    let open = state.session(&session).await?;
    open.session.cancel().await.map_err(|e| e.to_string())
}

/// "Read-only for this session" (SDB-395): the tab's session refuses every write, as a
/// read-only connection's does, until it reconnects or this turns it off. Turning it off never
/// makes a read-only connection writable; the core refuses with a transaction open.
#[command]
async fn set_session_read_only(
    session: String,
    read_only: bool,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let open = state.session(&session).await?;
    spelaion_core::set_session_read_only(&open, read_only)
        .await
        .map_err(|e| e.to_string())
}

/// Most rows copied to the clipboard at once; bigger selections are exported to a file.
const MAX_COPY_ROWS: u32 = 100_000;

/// Name used in `INSERT` statements when the source table is unknown.
pub(crate) const INSERT_TABLE: &str = "table_name";

fn export_format(format: TextFormat) -> ExportFormat {
    match format {
        TextFormat::Tsv => ExportFormat::Tsv,
        TextFormat::Csv => ExportFormat::Csv,
        TextFormat::Json => ExportFormat::Json,
        TextFormat::Markdown => ExportFormat::Markdown,
        TextFormat::InList => ExportFormat::InList,
        TextFormat::Html => ExportFormat::Html,
        TextFormat::SqlInsert => ExportFormat::SqlInsert {
            table: INSERT_TABLE.into(),
        },
        TextFormat::Ndjson => ExportFormat::Ndjson,
        TextFormat::Parquet => ExportFormat::Parquet,
        TextFormat::ArrowIpc => ExportFormat::ArrowIpc,
        TextFormat::Xlsx => ExportFormat::Xlsx,
    }
}

/// The dialect of the session that produced a result, for SQL literals and quoting.
async fn dialect_for(state: &AppState, session: &str) -> Arc<dyn Dialect> {
    match state.sessions.lock().await.get(session) {
        Some(open) => open.open.session.dialect().clone(),
        None => Arc::new(GenericDialect),
    }
}

/// A selection of a result as text (TSV, CSV, JSON or INSERT), formatted by the core from
/// the typed data, for the clipboard. One cell copied as plain text is its value alone,
/// without a line break after it.
#[command]
#[allow(clippy::too_many_arguments)]
async fn copy_rows(
    result: u32,
    session: String,
    range: CellRange,
    format: TextFormat,
    header: bool,
    displayed: bool,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let selected_count = range
        .selected_rows
        .as_ref()
        .map_or(range.rows as usize, Vec::len);
    if selected_count > MAX_COPY_ROWS as usize {
        return Err(format!(
            "{} rows are too many to copy (at most {MAX_COPY_ROWS}): export them to a file",
            selected_count
        ));
    }
    // "Copy as displayed" (SDB-385): the cells as the grid shows them, only when the user
    // picks it. Every other copy keeps the database's own text.
    if displayed {
        let display = state.display.read().map_err(|_| "lock poisoned")?.clone();
        let stored = state
            .results
            .stored(ResultId(result.into()))
            .map_err(|e| e.to_string())?;
        let stored = stored.read().map_err(|_| "result lock poisoned")?;
        let columns: Vec<usize> = range.columns.iter().map(|&c| c as usize).collect();
        // The rows chosen one by one, or the block (#315's selection).
        let rows: Vec<usize> = match &range.selected_rows {
            Some(rows) => rows.iter().map(|&row| row as usize).collect(),
            None => {
                (range.first_row as usize..range.first_row as usize + range.rows as usize).collect()
            }
        };
        return Ok(spelaion_core::displayed_text(
            &stored, &rows, &columns, header, &display,
        ));
    }
    if matches!(
        format,
        TextFormat::Ndjson | TextFormat::Parquet | TextFormat::ArrowIpc | TextFormat::Xlsx
    ) {
        return Err("that format is for files, not for the clipboard".into());
    }
    let dialect = dialect_for(&state, &session).await;
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let stored = stored.read().map_err(|_| "result lock poisoned")?;
    let options = ExportOptions {
        format: match format {
            TextFormat::SqlInsert => ExportFormat::SqlInsertBatch {
                table: INSERT_TABLE.into(),
            },
            other => export_format(other),
        },
        rows: range.first_row as usize..range.first_row as usize + range.rows as usize,
        columns: range.columns.iter().map(|&c| c as usize).collect(),
        header,
        csv: spelaion_core::CsvOptions::default(),
    };
    if let Some(rows) = range.selected_rows {
        let rows: Vec<usize> = rows.into_iter().map(|row| row as usize).collect();
        spelaion_core::copy_selected_rows(&stored, &options, &rows, dialect.as_ref())
            .map_err(|e| e.to_string())
    } else {
        copy_text(&stored, &options, dialect.as_ref()).map_err(|e| e.to_string())
    }
}

/// The rows a range selects, by position in the view: the rows chosen one by one, or the
/// block (#315's selection). Refused past [`MAX_COPY_ROWS`].
fn copied_rows(range: &CellRange) -> CmdResult<Vec<usize>> {
    let rows: Vec<usize> = match &range.selected_rows {
        Some(rows) => rows.iter().map(|&row| row as usize).collect(),
        None => {
            (range.first_row as usize..range.first_row as usize + range.rows as usize).collect()
        }
    };
    if rows.len() > MAX_COPY_ROWS as usize {
        return Err(format!(
            "{} rows are too many to copy (at most {MAX_COPY_ROWS}): export them to a file",
            rows.len()
        ));
    }
    Ok(rows)
}

/// The copy defaults (SDB-388): what "Copy special…" chose last.
#[command]
async fn copy_defaults(state: State<'_, AppState>) -> CmdResult<CopySpecialItem> {
    state
        .history
        .copy_defaults()
        .await
        .map(CopySpecialItem::from)
        .map_err(|e| e.to_string())
}

/// The export dialog's defaults (SDB-66): what the last export chose.
#[command]
async fn export_defaults(state: State<'_, AppState>) -> CmdResult<ExportDefaultsItem> {
    state
        .history
        .export_defaults()
        .await
        .map(ExportDefaultsItem::from)
        .map_err(|e| e.to_string())
}

/// Keeps the export dialog's choices as its next defaults, once the core has checked them.
#[command]
async fn set_export_defaults(
    defaults: ExportDefaultsItem,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let defaults = defaults.into_defaults()?;
    state
        .history
        .set_export_defaults(defaults)
        .await
        .map_err(|e| e.to_string())
}

/// "Copy special…" (SDB-388): a selection as delimited text, written by the core with the
/// options given, which become the copy defaults once checked. The values are the database's
/// own text, never the grid's display formats (a masked column's is the mask, ADR-051).
#[command]
async fn copy_special(
    result: u32,
    range: CellRange,
    options: CopySpecialItem,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let rows = copied_rows(&range)?;
    let options = options.into_options()?;
    state
        .history
        .set_copy_defaults(options.clone())
        .await
        .map_err(|e| e.to_string())?;
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let stored = stored.read().map_err(|_| "result lock poisoned")?;
    let columns: Vec<usize> = range.columns.iter().map(|&c| c as usize).collect();
    spelaion_core::copy_special(&stored, &rows, &columns, &options).map_err(|e| e.to_string())
}

/// The selected rows as UPDATE statements, one per row by the table's primary key (SDB-388).
/// The core decides the table and its key from the catalog, as it does for edits, and refuses
/// anything else with the reason: a join, rows without the whole key, a masked column, rows
/// read through another session.
#[command]
async fn copy_updates(
    result: u32,
    session: String,
    range: CellRange,
    source: UpdateSourceItem,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let rows = copied_rows(&range)?;
    let open = state.session(&session).await?;
    let update =
        spelaion_core::update_copy_table(&open.session, ResultId(result.into()), source.into())
            .await
            .map_err(|e| e.to_string())?;
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let stored = stored.read().map_err(|_| "result lock poisoned")?;
    let columns: Vec<usize> = range.columns.iter().map(|&c| c as usize).collect();
    spelaion_core::copy_updates(&update, &stored, &rows, &columns).map_err(|e| e.to_string())
}

/// Writes a loaded result to a file the user chose (in a blocking task: it may be millions of
/// rows): all of it, or the rows of `range` (a selection). `options.columns` (or the range's)
/// are the shown columns, in order.
#[command]
async fn export_result(
    result: u32,
    session: String,
    path: String,
    options: ExportFileOptions,
    range: Option<CellRange>,
    state: State<'_, AppState>,
) -> CmdResult<ExportSummaryItem> {
    if range
        .as_ref()
        .is_some_and(|range| range.selected_rows.is_some())
    {
        return Err("export requires a contiguous selection".into());
    }
    let dialect = dialect_for(&state, &session).await;
    let csv = options.csv()?;
    let file_options = options.file_options()?;
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let summary = jobs::write_listed(&state.jobs, jobs::JobKind::Export, move || {
        let stored = stored
            .read()
            .map_err(|_| "result lock poisoned".to_string())?;
        // A partial result exports the rows it has; the export dialog says they are partial
        // (SDB-367).
        match stored.end() {
            spelaion_core::ResultEnd::Loading => {
                return Err(
                    "the result is still loading: export it when every row has arrived".into(),
                );
            }
            spelaion_core::ResultEnd::Whole | spelaion_core::ResultEnd::Partial(_) => {}
        }
        let all = (0..stored.schema().columns.len()).collect::<Vec<_>>();
        let (rows, columns) = match range {
            Some(range) => (
                range.first_row as usize..range.first_row as usize + range.rows as usize,
                range.columns.iter().map(|&c| c as usize).collect(),
            ),
            None => (
                0..stored.rows(),
                options
                    .columns
                    .as_ref()
                    .map(|c| c.iter().map(|&c| c as usize).collect())
                    .unwrap_or(all),
            ),
        };
        let export = ExportOptions {
            format: export_format(options.format),
            rows,
            columns,
            header: options.header,
            csv,
        };
        spelaion_core::export_to_file(
            &stored,
            &export,
            &file_options,
            dialect.as_ref(),
            Path::new(&path),
        )
        .map_err(|e| format!("could not write {path}: {e}"))
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(summary.into())
}

/// Before offering to run a query (or a table data tab) again for an export: whether it may
/// be (only a single read), and whether the tab has an open transaction whose uncommitted
/// changes the export will not see (ADR-034).
#[command]
async fn export_rerun_check(
    session: String,
    sql: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<RerunCheckItem> {
    let open = state.session(&session).await?;
    let check = spelaion_core::rerun_check(&open.session, sql.as_deref());
    Ok(RerunCheckItem {
        refused: check.refused,
        open_transaction: check.open_transaction,
    })
}

/// A streaming export's file options, for the core.
pub(crate) fn stream_export(options: &ExportFileOptions, table: &str) -> CmdResult<StreamExport> {
    Ok(StreamExport {
        format: match options.format {
            TextFormat::SqlInsert => ExportFormat::SqlInsert {
                table: table.into(),
            },
            other => export_format(other),
        },
        header: options.header,
        csv: options.csv()?,
        encoding: options.encoding.into(),
        gzip: options.gzip,
        sql: options.sql.options()?,
        json: options.json.into(),
        columns: options
            .columns
            .as_ref()
            .map(|c| c.iter().map(|&c| c as usize).collect()),
        batch_size: spelaion_core::DEFAULT_BATCH_ROWS,
    })
}

/// The file name an export suggests (SDB-391): `names` rendered by the core for `table` (or
/// `result` for a query), with the format's extension. Never a path: the save dialog picks
/// the folder.
#[command]
async fn export_file_name(
    session: String,
    names: FileNamePatternItem,
    format: TextFormat,
    gzip: bool,
    table: Option<RelationRefItem>,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let names: spelaion_core::FileNamePattern = names.into();
    let database = match state.session(&session).await {
        Ok(open) => open
            .session
            .connection()
            .current_database()
            .await
            .ok()
            .flatten()
            .unwrap_or_default(),
        Err(_) => String::new(),
    };
    let (schema, name) = match &table {
        Some(table) => (table.schema.as_str(), table.name.as_str()),
        None => ("", "result"),
    };
    let base = names.render_now(&spelaion_core::NameParts {
        table: name,
        schema,
        database: &database,
    })?;
    Ok(format!("{base}.{}", export_format(format).extension(gzip)))
}

/// A new session for an export (ADR-034), opened like `connect_from_session` from the
/// `source` session's resolved connection and in-memory password, for a job of `kind` whose
/// ticket goes to `job` at once, so `cancel_job` can stop it while the session still opens.
/// Never the tab's own session.
async fn open_export_session(
    state: &AppState,
    app: &AppHandle,
    source: &str,
    kind: jobs::JobKind,
    job: &Channel<jobs::JobTicket>,
) -> CmdResult<(
    Arc<OpenConnection>,
    Arc<OpenConnection>,
    Arc<JobCancel>,
    jobs::Job,
)> {
    let running = jobs::start(state, kind, job);
    let cancel = running.cancel().clone();
    let (source_open, open) = open_read_session(state, app, source, kind).await?;
    Ok((source_open, open, cancel, running))
}

/// A new session opened for reads only from the `source` session's resolved connection and
/// in-memory password, as an export's is (ADR-034), with the source session itself. A data
/// search's (`kind`) also opens where the search needs no read-only transaction (ADR-091).
async fn open_read_session(
    state: &AppState,
    app: &AppHandle,
    source: &str,
    kind: jobs::JobKind,
) -> CmdResult<(Arc<OpenConnection>, Arc<OpenConnection>)> {
    let (source_open, password, window) = {
        let sessions = state.sessions.lock().await;
        let source = sessions
            .get(source)
            .ok_or("the connection of this export is closed")?;
        (
            source.open.clone(),
            source.password.clone(),
            source.window.clone(),
        )
    };
    let options = OpenOptions {
        tunnels: state.tunnels.clone(),
        known_hosts: KnownHosts::for_user(&state.user_dir),
        // Its SSH questions go to the source session's window (SDB-522, ADR-083).
        interaction: Arc::new(AppInteraction::for_window(
            app.clone(),
            state.pending.clone(),
            &window,
        )),
        password,
        // Only reads are ever run there (ADR-034).
        read_only_session: true,
    };
    let resolved = source_open.resolved_now();
    let engines = state.engines();
    let results = state.results.clone();
    let opened = if kind == jobs::JobKind::DataSearch {
        spelaion_core::open_data_search_connection(resolved, &engines, options, results).await
    } else {
        open_connection(resolved, &engines, options, results).await
    };
    match opened {
        Ok(open) => Ok((source_open, Arc::new(open))),
        Err(e) => Err(e.shown()),
    }
}

/// Ends an export's job and closes its session.
async fn close_export_session(running: jobs::Job, open: Arc<OpenConnection>) {
    drop(running);
    if let Ok(open) = Arc::try_unwrap(open) {
        open.close().await;
    }
}

fn progress_sender(
    channel: Channel<ExportProgressItem>,
    table: Option<u32>,
) -> impl Fn(spelaion_core::ExportProgress) + Send + Sync {
    move |p| {
        let _ = channel.send(ExportProgressItem {
            table,
            rows: p.rows as f64,
            bytes: p.bytes as f64,
        });
    }
}

/// Runs a query again in a new session and streams every row to `path` (ADR-034). Only a single
/// read is run; a connection type that confirms execution needs `confirmed`.
#[command]
#[allow(clippy::too_many_arguments)]
async fn export_query(
    source: String,
    job: Channel<jobs::JobTicket>,
    sql: String,
    path: String,
    options: ExportFileOptions,
    confirmed: bool,
    on_progress: Channel<ExportProgressItem>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<ExportOutcome> {
    let settings = stream_export(&options, INSERT_TABLE)?;
    // Refused before connecting: nothing that is not a read reaches a new session either.
    {
        let tab = state.session(&source).await?;
        let check = spelaion_core::rerun_check(&tab.session, Some(&sql));
        if let Some(message) = check.refused {
            return Ok(ExportOutcome::NotARead { message });
        }
    }
    let (tab, open, cancel, running) =
        open_export_session(&state, &app, &source, jobs::JobKind::Export, &job).await?;
    // The tab is only asked where it finds unqualified names; it is not held during the export.
    let context = spelaion_core::follow_session_context(&tab.session, &open.session).await;
    let safeguards = tab.resolved.safeguards();
    drop(tab);
    let outcome = match context {
        Err(message) => Err(spelaion_core::ExportError::Invalid(message)),
        Ok(()) => {
            spelaion_core::export_query(
                &open.session,
                &sql,
                &safeguards,
                confirmed,
                Path::new(&path),
                &settings,
                &cancel,
                &progress_sender(on_progress, None),
            )
            .await
        }
    };
    close_export_session(running, open).await;
    Ok(outcome.into())
}

/// Streams every row of a table data tab's view (its filter and order, not just the loaded
/// page) to `path`, through the core's own SELECT.
#[command]
#[allow(clippy::too_many_arguments)]
async fn export_table_data(
    source: String,
    job: Channel<jobs::JobTicket>,
    view: TableExportItem,
    path: String,
    options: ExportFileOptions,
    on_progress: Channel<ExportProgressItem>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<ExportOutcome> {
    let settings = stream_export(&options, &view.name)?;
    let (tab, open, cancel, running) =
        open_export_session(&state, &app, &source, jobs::JobKind::Export, &job).await?;
    drop(tab);
    let table = spelaion_core::TableSource {
        schema: view.schema,
        name: view.name,
        filter: view.filter,
        order_by: view.order_by,
    };
    let outcome = spelaion_core::export_table(
        &open.session,
        &table,
        Path::new(&path),
        &settings,
        &cancel,
        &progress_sender(on_progress, None),
    )
    .await;
    close_export_session(running, open).await;
    Ok(outcome.into())
}

/// Streams explorer tables and views, one file each, into `folder`, never over an existing
/// file. Stops at a cancel or an error; the files written before stay.
#[command]
#[allow(clippy::too_many_arguments)]
async fn export_tables(
    source: String,
    job: Channel<jobs::JobTicket>,
    tables: Vec<RelationRefItem>,
    folder: String,
    names: FileNamePatternItem,
    options: ExportFileOptions,
    on_progress: Channel<ExportProgressItem>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<ExportTablesOutcome> {
    let names: spelaion_core::FileNamePattern = names.into();
    names.check()?;
    let settings = stream_export(&options, "")?;
    let (tab, open, cancel, running) =
        open_export_session(&state, &app, &source, jobs::JobKind::Export, &job).await?;
    drop(tab);
    // `{database}` in the names: the export session's, which follows the tab's connection.
    let database = open
        .session
        .connection()
        .current_database()
        .await
        .ok()
        .flatten();
    let list: Vec<(String, String)> = tables.into_iter().map(|t| (t.schema, t.name)).collect();
    let progress = move |table: usize, p: spelaion_core::ExportProgress| {
        let _ = on_progress.send(ExportProgressItem {
            table: Some(u32::try_from(table).unwrap_or(u32::MAX)),
            rows: p.rows as f64,
            bytes: p.bytes as f64,
        });
    };
    let result = spelaion_core::export_tables(
        &open.session,
        &list,
        Path::new(&folder),
        &names,
        database.as_deref(),
        &settings,
        &cancel,
        &progress,
    )
    .await;
    close_export_session(running, open).await;
    Ok(ExportTablesOutcome::from_end(
        result.into(),
        |files| files.into_iter().map(ExportedFileItem::from).collect(),
        TablesStoppedItem::from,
    ))
}

/// Reads a connection URL (`postgres://…`, `mysql://…`, `jdbc:…`, `sqlite:…`) for the form.
#[command]
fn parse_connection_url(url: String) -> CmdResult<UrlFields> {
    spelaion_config::parse_connection_url(&url)
        .map(UrlFields::from)
        .map_err(|e| e.to_string())
}

/// Creates an empty database file (SQLite or DuckDB) for a new connection. The core never
/// overwrites an existing file.
#[command]
async fn create_database(
    state: State<'_, AppState>,
    engine: String,
    path: String,
) -> CmdResult<()> {
    let engine = engine_named(&engine)?;
    state
        .engines()
        .create_file_database(engine, Path::new(&path))
        .await
        .map_err(|e| e.to_string())
}

/// The statement under the editor's cursor (`offset` in UTF-8 bytes), split by the
/// engine's dialect in the core like a script run, for Ctrl+Enter.
#[command]
async fn statement_at(engine: String, sql: String, offset: u32) -> CmdResult<Option<TextSpan>> {
    let dialect =
        spelaion_core::dialect_of(engine_named(&engine)?).ok_or("no driver for this engine")?;
    Ok(
        spelaion_core::statement_at(dialect.as_ref(), &sql, offset as usize).map(|span| TextSpan {
            start: u32::try_from(span.start).unwrap_or(u32::MAX),
            end: u32::try_from(span.end).unwrap_or(u32::MAX),
        }),
    )
}

/// What the editor's Run will send for this cursor and selection (UTF-8 bytes), for its
/// label and for the statement picker: the core decides and splits, the page only asks.
/// `engine` is `None` for a tab with no connection.
#[command]
async fn run_target(
    engine: Option<String>,
    sql: String,
    cursor: u32,
    selection_start: Option<u32>,
    selection_end: Option<u32>,
) -> CmdResult<RunTargetItem> {
    let dialect = match engine {
        Some(engine) => Some(
            spelaion_core::dialect_of(engine_named(&engine)?).ok_or("no driver for this engine")?,
        ),
        None => None,
    };
    let selection = selection_start
        .zip(selection_end)
        .map(|(start, end)| start as usize..end as usize);
    Ok(spelaion_core::run_target(dialect.as_deref(), &sql, cursor as usize, selection).into())
}

/// The statements `picked` of a script (positions among its statements) as text to run,
/// written by the core, which refuses when they would not run as they read in the script.
#[command]
async fn pick_statements(
    engine: String,
    sql: String,
    picked: Vec<u32>,
) -> CmdResult<PickedTextItem> {
    let dialect =
        spelaion_core::dialect_of(engine_named(&engine)?).ok_or("no driver for this engine")?;
    let picked: Vec<usize> = picked.into_iter().map(|index| index as usize).collect();
    spelaion_core::pick_statements(dialect.as_ref(), &sql, &picked)
        .map(PickedTextItem::from)
        .map_err(|e| e.to_string())
}

/// The statement under the cursor (`offset` in UTF-8 bytes) as text to run, for Ctrl+Enter:
/// written by the core so the run reads it as that one statement (a MySQL `DELIMITER` line
/// before it still applies); `None` when there is no statement there.
#[command]
async fn statement_to_run(
    engine: String,
    sql: String,
    offset: u32,
) -> CmdResult<Option<StatementToRunItem>> {
    let dialect =
        spelaion_core::dialect_of(engine_named(&engine)?).ok_or("no driver for this engine")?;
    spelaion_core::statement_to_run(dialect.as_ref(), &sql, offset as usize)
        .map(|found| {
            found.map(|(picked, statement)| StatementToRunItem {
                picked: picked.into(),
                statement: text_span(statement),
            })
        })
        .map_err(|e| e.to_string())
}

/// From the statement under the cursor (`offset` in UTF-8 bytes) to the end of the script,
/// as text to run; `None` when the script has no statement.
#[command]
async fn statements_from_cursor(
    engine: String,
    sql: String,
    offset: u32,
) -> CmdResult<Option<PickedTextItem>> {
    let dialect =
        spelaion_core::dialect_of(engine_named(&engine)?).ok_or("no driver for this engine")?;
    spelaion_core::from_cursor(dialect.as_ref(), &sql, offset as usize)
        .map(|picked| picked.map(PickedTextItem::from))
        .map_err(|e| e.to_string())
}

/// The statements of a script for the editor's outline panel: the core's splitter for the
/// engine, the one that runs the script, with each statement's line and how it starts.
#[command]
async fn script_outline(engine: String, sql: String) -> CmdResult<OutlineItem> {
    let dialect =
        spelaion_core::dialect_of(engine_named(&engine)?).ok_or("no driver for this engine")?;
    tokio::task::spawn_blocking(move || spelaion_core::outline(dialect.as_ref(), &sql).into())
        .await
        .map_err(|e| e.to_string())
}

/// The statement after (`forward`) or before the one at the cursor (`offset` in UTF-8
/// bytes), for the editor's "next / previous statement"; `None` at the last or first one.
#[command]
async fn neighbour_statement(
    engine: String,
    sql: String,
    offset: u32,
    forward: bool,
) -> CmdResult<Option<TextSpan>> {
    let dialect =
        spelaion_core::dialect_of(engine_named(&engine)?).ok_or("no driver for this engine")?;
    Ok(
        spelaion_core::neighbour_statement(dialect.as_ref(), &sql, offset as usize, forward)
            .map(TextSpan::from),
    )
}

/// The functions the SQL editor suggests on `engine`, from the core's lists (SDB-753); none for
/// an engine without one. They never change while the app runs: the editor asks once.
#[command]
fn suggested_functions(engine: String) -> CmdResult<Vec<spelaion_core::SuggestedFunction>> {
    Ok(spelaion_core::suggested_functions(engine_named(&engine)?))
}

/// Sorts a result by columns in the core, the first key being the most significant (no keys
/// restore the server's order). The grid then asks for its windows again.
#[command]
async fn sort_result(
    result: u32,
    keys: Vec<SortKeyItem>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let keys = sort_keys(keys);
    tokio::task::spawn_blocking(move || {
        stored
            .write()
            .map_err(|_| "result lock poisoned".to_string())?
            .sort(&keys)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Filters a result by column conditions in the core (an empty list removes them), on top
/// of the text filter: all of them must hold, or any when `mode` says so, and text tells
/// upper case from lower case only when it asks. The grid then asks for its windows again.
#[command]
async fn filter_columns(
    result: u32,
    filters: Vec<ColumnFilterItem>,
    mode: Option<FilterModeItem>,
    state: State<'_, AppState>,
) -> CmdResult<FilterOutcome> {
    let mode = spelaion_core::FilterMode::from(mode.unwrap_or_default());
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let filters: Vec<spelaion_core::ColumnFilter> = filters.into_iter().map(Into::into).collect();
    tokio::task::spawn_blocking(move || {
        let mut stored = stored
            .write()
            .map_err(|_| "result lock poisoned".to_string())?;
        let rows = stored
            .filter_columns_as(filters, mode)
            .map_err(|e| e.to_string())?;
        let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
        Ok(FilterOutcome {
            rows: n(rows),
            total: n(stored.total_rows()),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Searches a result's loaded rows in the core (Ctrl+F) and keeps the matches for
/// `find_matches` and `find_step`. A newer search on the same result stops this one (`None`).
#[command]
async fn find_in_result(
    result: u32,
    text: String,
    match_case: bool,
    columns: Vec<u32>,
    state: State<'_, AppState>,
) -> CmdResult<Option<FindOutcome>> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let query = FindQuery {
        text,
        match_case,
        columns: columns.into_iter().map(|c| c as usize).collect(),
    };
    tokio::task::spawn_blocking(move || {
        let (ticket, found) = {
            let read = stored
                .read()
                .map_err(|_| "result lock poisoned".to_string())?;
            let ticket = read.find_ticket();
            let found = read
                .find_matches(&query, &ticket)
                .map_err(|e| e.to_string())?;
            (ticket, found)
        };
        let Some(found) = found else {
            return Ok(None);
        };
        let outcome = FindOutcome {
            count: u32::try_from(found.len()).unwrap_or(u32::MAX),
            truncated: found.is_truncated(),
        };
        let kept = stored
            .write()
            .map_err(|_| "result lock poisoned".to_string())?
            .keep_find(found, &ticket);
        Ok(kept.then_some(outcome))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The matches of the last search in rows `[first_row, first_row + rows)`, to highlight
/// what the grid shows.
#[command]
async fn find_matches(
    result: u32,
    first_row: u32,
    rows: u32,
    state: State<'_, AppState>,
) -> CmdResult<Vec<FindMatchItem>> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let stored = stored.read().map_err(|_| "result lock poisoned")?;
    let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    Ok(stored.find().map_or_else(Vec::new, |found| {
        found
            .window(first_row as usize, rows as usize)
            .into_iter()
            .map(|m| FindMatchItem {
                row: n(m.row),
                column: n(m.column),
            })
            .collect()
    }))
}

/// The next match after the cell (`row`, `column`), or the previous one with `backwards`,
/// going round; `None` without matches (or once the rows moved).
#[command]
async fn find_step(
    result: u32,
    row: u32,
    column: u32,
    backwards: bool,
    state: State<'_, AppState>,
) -> CmdResult<Option<FindStepItem>> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let stored = stored.read().map_err(|_| "result lock poisoned")?;
    let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    Ok(stored.find().and_then(|found| {
        let index = found.step(row as usize, column as usize, backwards)?;
        let m = found.get(index)?;
        Some(FindStepItem {
            index: n(index),
            row: n(m.row),
            column: n(m.column),
        })
    }))
}

/// Forgets a result's search (the find bar closed).
#[command]
async fn clear_find(result: u32, state: State<'_, AppState>) -> CmdResult<()> {
    if let Some(stored) = state.results.get(ResultId(result.into())) {
        stored
            .write()
            .map_err(|_| "result lock poisoned")?
            .clear_find();
    }
    Ok(())
}

/// The numbers about a selection of a result (the calc panel): the UI sends the selection's
/// bounds (rows of the current view and the columns it shows), never cell values, and the
/// core computes over the stored result. A newer calculation on the same result, or
/// `cancel_selection_stats`, stops this one (`None`).
#[command]
async fn selection_stats(
    result: u32,
    range: CellRange,
    state: State<'_, AppState>,
) -> CmdResult<Option<SelectionStatsItem>> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let selected_rows = range
        .selected_rows
        .map(|rows| rows.into_iter().map(|row| row as usize).collect::<Vec<_>>());
    let block = spelaion_core::CellBlock {
        first_row: range.first_row as usize,
        rows: range.rows as usize,
        columns: range.columns.into_iter().map(|c| c as usize).collect(),
    };
    tokio::task::spawn_blocking(move || {
        let read = stored
            .read()
            .map_err(|_| "result lock poisoned".to_string())?;
        let ticket = read.stats_ticket();
        if let Some(rows) = selected_rows {
            read.selection_stats_rows(&block.columns, &rows, &ticket)
        } else {
            read.selection_stats(&block, &ticket)
        }
        .map(|stats| stats.map(SelectionStatsItem::from))
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The groups of a result's current view by some of its columns, with each group's count
/// (the grouping panel). Only the columns travel: the core counts over the stored result and
/// returns the largest groups. A newer grouping on the same result, or `cancel_grouping`,
/// stops this one (`None`).
#[command]
async fn group_result(
    result: u32,
    columns: Vec<u32>,
    duplicates_only: bool,
    state: State<'_, AppState>,
) -> CmdResult<Option<GroupingItem>> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let request = spelaion_core::GroupRequest {
        columns: columns.into_iter().map(|c| c as usize).collect(),
        duplicates_only,
    };
    // The ticket is taken before the work is queued: a grouping asked for later always
    // stops this one, even if this one has not started yet.
    let ticket = stored
        .read()
        .map_err(|_| "result lock poisoned".to_string())?
        .group_ticket();
    tokio::task::spawn_blocking(move || {
        let read = stored
            .read()
            .map_err(|_| "result lock poisoned".to_string())?;
        read.grouping(&request, &ticket)
            .map(|grouping| grouping.map(GroupingItem::from))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Stops the grouping running on a result (the grouping panel's Cancel, or its closing).
#[command]
async fn cancel_grouping(result: u32, state: State<'_, AppState>) -> CmdResult<()> {
    if let Some(stored) = state.results.get(ResultId(result.into())) {
        stored
            .read()
            .map_err(|_| "result lock poisoned")?
            .cancel_group();
    }
    Ok(())
}

/// Filters a result to one group of a grouping: the core adds to the column filters in force
/// one condition per grouped column, written from the group's first row (`first_row` of the
/// view the grouping was made over, `generation`). The page sends no value; a grouping made
/// over rows that changed since is refused.
#[command]
async fn filter_to_group(
    result: u32,
    columns: Vec<u32>,
    first_row: f64,
    generation: f64,
    state: State<'_, AppState>,
) -> CmdResult<GroupFilterOutcome> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let columns: Vec<usize> = columns.into_iter().map(|c| c as usize).collect();
    if !(first_row >= 0.0 && generation >= 0.0) {
        return Err("no such group".into());
    }
    tokio::task::spawn_blocking(move || {
        let mut stored = stored
            .write()
            .map_err(|_| "result lock poisoned".to_string())?;
        let filtered = stored
            .filter_to_group(&columns, first_row as usize, generation as u64)
            .map_err(|e| e.to_string())?;
        let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
        Ok(GroupFilterOutcome {
            filters: filtered
                .filters
                .into_iter()
                .map(ColumnFilterItem::from)
                .collect(),
            mode: stored.filter_mode().into(),
            rows: n(filtered.rows),
            total: n(stored.total_rows()),
            case_switched: filtered.case_switched,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Stops the selection calculation running on a result (the calc panel's Cancel).
#[command]
async fn cancel_selection_stats(result: u32, state: State<'_, AppState>) -> CmdResult<()> {
    if let Some(stored) = state.results.get(ResultId(result.into())) {
        stored
            .read()
            .map_err(|_| "result lock poisoned")?
            .cancel_stats();
    }
    Ok(())
}

/// The points of a chart over a result (ADR-040): the UI names the X and Y columns, the core
/// reads the current view of the stored result and sends at most `MAX_CHART_POINTS` points,
/// never rows. A newer chart on the same result, or `cancel_chart`, stops this one (`None`).
#[command]
async fn result_chart(
    result: u32,
    request: ChartRequestItem,
    state: State<'_, AppState>,
) -> CmdResult<Option<ChartPointsItem>> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let request = spelaion_core::ChartRequest::from(request);
    tokio::task::spawn_blocking(move || {
        let read = stored
            .read()
            .map_err(|_| "result lock poisoned".to_string())?;
        let ticket = read.chart_ticket();
        read.chart(&request, &ticket)
            .map(|data| data.map(ChartPointsItem::from))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Stops the chart being prepared on a result (the chart view closed or changed result).
#[command]
async fn cancel_chart(result: u32, state: State<'_, AppState>) -> CmdResult<()> {
    if let Some(stored) = state.results.get(ResultId(result.into())) {
        stored
            .read()
            .map_err(|_| "result lock poisoned")?
            .cancel_chart();
    }
    Ok(())
}

/// Writes a chart image the UI drew to the file the user chose: an SVG's text, or a PNG in
/// base64. The core refuses anything that is not such an image.
#[command]
async fn save_chart_image(
    path: String,
    format: ChartImageFormatItem,
    data: String,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    jobs::write_listed(&state.jobs, jobs::JobKind::Export, move || {
        spelaion_core::save_chart_image(std::path::Path::new(&path), format.into(), &data)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// A table data tab column's statistics (the column header's "Column statistics"): counted by
/// the server in a new session of the tab's connection, every statement a read inside the
/// engine's read-only transaction, sampled past `STATS_SAMPLE_ROWS` rows. The column's name and
/// type come from the tab's page (`result`, `column`). Its ticket goes to `job`; `cancel_job`
/// stops it.
#[command]
#[allow(clippy::too_many_arguments)]
async fn column_stats(
    source: String,
    job: Channel<jobs::JobTicket>,
    table: ColumnStatsTarget,
    result: u32,
    column: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<ColumnStatsOutcome> {
    let (name, logical) = {
        let stored = state
            .results
            .stored(ResultId(result.into()))
            .map_err(|e| e.to_string())?;
        let stored = stored.read().map_err(|_| "result lock poisoned")?;
        let meta = stored
            .schema()
            .columns
            .get(column as usize)
            .ok_or("no such column")?;
        (meta.name.clone(), meta.logical)
    };
    let request = spelaion_core::ColumnStatsRequest {
        schema: table.schema,
        table: table.name,
        column: name,
        logical,
        filter: table.filter,
        sample_rows: spelaion_core::STATS_SAMPLE_ROWS,
        top: spelaion_core::TOP_VALUES,
    };
    // Checked before connecting: a filter that would change the statements never reaches a
    // new session.
    {
        let tab = state.session(&source).await?;
        spelaion_core::column_stats_sql(tab.session.dialect().as_ref(), &request, false)
            .map_err(|e| e.to_string())?;
    }
    let (tab, open, cancel, running) =
        open_export_session(&state, &app, &source, jobs::JobKind::ColumnStats, &job).await?;
    // The tab's database (MySQL, SQL Server) or schema, as for exports.
    let context = spelaion_core::follow_session_context(&tab.session, &open.session).await;
    drop(tab);
    let outcome = match context {
        Err(message) => ColumnStatsOutcome::failed(message),
        Ok(()) => ColumnStatsOutcome::from_end(
            spelaion_core::column_stats(&open.session, &request, &cancel)
                .await
                .into(),
            |stats| Box::new(ColumnStatsItem::new(stats, request.sample_rows)),
            |()| (),
        ),
    };
    close_export_session(running, open).await;
    Ok(outcome)
}

/// A table data tab column's most frequent values, to pick a filter's value from: counted by
/// the server like `column_stats` (a new session of the tab's connection, every statement a
/// read), with the tab's filter. The core refuses a masked column before anything is read
/// (ADR-051). Its ticket goes to `job`; `cancel_job` stops it.
#[command]
#[allow(clippy::too_many_arguments)]
async fn column_top_values(
    source: String,
    job: Channel<jobs::JobTicket>,
    table: ColumnStatsTarget,
    result: u32,
    column: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<TopValuesOutcome> {
    let (name, logical) = {
        let stored = state
            .results
            .stored(ResultId(result.into()))
            .map_err(|e| e.to_string())?;
        let stored = stored.read().map_err(|_| "result lock poisoned")?;
        let meta = stored
            .schema()
            .columns
            .get(column as usize)
            .ok_or("no such column")?;
        (meta.name.clone(), meta.logical)
    };
    let request = spelaion_core::ColumnStatsRequest {
        schema: table.schema,
        table: table.name,
        column: name,
        logical,
        filter: table.filter,
        sample_rows: spelaion_core::STATS_SAMPLE_ROWS,
        top: spelaion_core::TOP_VALUES,
    };
    // Checked before connecting: a masked column or a filter that would change the
    // statements never opens a session.
    {
        let tab = state.session(&source).await?;
        if tab
            .session
            .masking()
            .masks_table_column(&request.table, &request.column)
        {
            return Ok(TopValuesOutcome::Masked);
        }
        spelaion_core::column_stats_sql(tab.session.dialect().as_ref(), &request, false)
            .map_err(|e| e.to_string())?;
    }
    let (tab, open, cancel, running) =
        open_export_session(&state, &app, &source, jobs::JobKind::ColumnStats, &job).await?;
    let context = spelaion_core::follow_session_context(&tab.session, &open.session).await;
    drop(tab);
    let outcome = match context {
        Err(message) => Err(message),
        Ok(()) => match spelaion_core::column_top_values(&open.session, &request, &cancel).await {
            Ok(top) => Ok(TopValuesOutcome::Done {
                values: top
                    .values
                    .into_iter()
                    .map(|value| PickableValueItem {
                        value: value.value,
                        count: value.count as f64,
                    })
                    .collect(),
                sampled: top.sampled,
                sample_rows: request.sample_rows as f64,
            }),
            Err(spelaion_core::ColumnStatsError::Cancelled) => Ok(TopValuesOutcome::Cancelled),
            Err(spelaion_core::ColumnStatsError::Masked) => Ok(TopValuesOutcome::Masked),
            Err(e) => Err(e.to_string()),
        },
    };
    close_export_session(running, open).await;
    outcome
}

/// The store's name for a table of a connection, and the dialect its filters are checked
/// with (the connection's engine: the tab may not be connected yet).
async fn filtered_table(
    state: &AppState,
    connection: ConnectionKeyItem,
    database: Option<String>,
    schema: String,
    name: String,
) -> CmdResult<(spelaion_core::FilteredTable, Arc<dyn Dialect>)> {
    let (config, id) = state.connection_config(&connection).await?;
    let entry = config
        .connection(&id)
        .ok_or_else(|| format!("unknown connection: {}", connection.id))?;
    let dialect =
        spelaion_core::dialect_of(entry.file.engine).ok_or("no driver for this engine")?;
    let workspace = spelaion_config::ConnectionKey::of(&config, &id).store_scope();
    Ok((
        spelaion_core::FilteredTable {
            workspace,
            connection: id.to_string(),
            // The other database of the connection the table is in (ADR-074, SDB-505).
            database: database.filter(|d| !d.is_empty()),
            schema,
            name,
        },
        dialect,
    ))
}

/// What a table data tab remembers of its table's filters (SDB-381): the history, newest
/// first, and the default the tab opens with. Local data; the core checks each filter again
/// as it reads it, and a default that no longer passes comes back as refused, never as a
/// filter.
#[command]
async fn table_filters(
    connection: ConnectionKeyItem,
    database: Option<String>,
    schema: String,
    name: String,
    state: State<'_, AppState>,
) -> CmdResult<TableFiltersItem> {
    let (table, dialect) = filtered_table(&state, connection, database, schema, name).await?;
    state
        .history
        .table_filters(dialect.as_ref(), table)
        .await
        .map(TableFiltersItem::from)
        .map_err(|e| e.to_string())
}

/// Remembers a filter the tab just used, checked by the core first.
#[command]
async fn record_table_filter(
    connection: ConnectionKeyItem,
    database: Option<String>,
    schema: String,
    name: String,
    filter: String,
    state: State<'_, AppState>,
) -> CmdResult<TableFiltersItem> {
    let (table, dialect) = filtered_table(&state, connection, database, schema, name).await?;
    state
        .history
        .record_table_filter(dialect.as_ref(), table, &filter)
        .await
        .map(TableFiltersItem::from)
        .map_err(|e| e.to_string())
}

/// Takes one filter out of a table's history.
#[command]
async fn forget_table_filter(
    connection: ConnectionKeyItem,
    database: Option<String>,
    schema: String,
    name: String,
    filter: String,
    state: State<'_, AppState>,
) -> CmdResult<TableFiltersItem> {
    let (table, dialect) = filtered_table(&state, connection, database, schema, name).await?;
    state
        .history
        .forget_table_filter(dialect.as_ref(), table, &filter)
        .await
        .map(TableFiltersItem::from)
        .map_err(|e| e.to_string())
}

/// Saves the filter a table's tab opens with (checked by the core), or drops it (`None`).
#[command]
async fn set_table_default_filter(
    connection: ConnectionKeyItem,
    database: Option<String>,
    schema: String,
    name: String,
    filter: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<TableFiltersItem> {
    let (table, dialect) = filtered_table(&state, connection, database, schema, name).await?;
    state
        .history
        .set_table_default_filter(dialect.as_ref(), table, filter.as_deref())
        .await
        .map(TableFiltersItem::from)
        .map_err(|e| e.to_string())
}

/// Every column of a schema's relations, read with one catalog query on the explorer's
/// session: metadata search keeps them with the schema (ADR-043).
#[command]
async fn list_columns(
    session: String,
    schema: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<SchemaColumnItem>> {
    let open = state.session(&session).await?;
    let columns = open
        .session
        .connection()
        .list_columns(&schema)
        .await
        .map_err(|e| e.to_string())?;
    Ok(columns.into_iter().map(SchemaColumnItem::from).collect())
}

/// The data search's limits, for its form.
#[command]
fn data_search_limits() -> DataSearchLimitsItem {
    let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    DataSearchLimitsItem {
        max_tables: n(spelaion_core::MAX_SEARCH_TABLES),
        max_rows_per_table: spelaion_core::MAX_ROWS_PER_TABLE,
        default_rows_per_table: spelaion_core::DEFAULT_ROWS_PER_TABLE,
        max_hits: n(spelaion_core::MAX_SEARCH_HITS),
        max_value_chars: n(spelaion_core::MAX_SEARCH_VALUE_CHARS),
    }
}

/// Searches a value in the chosen tables of `source`'s connection (ADR-043): the core writes
/// one read per table with the value bound as a parameter, in a new session opened for reads
/// only, each table inside the engine's read-only transaction (or, on a server that has none
/// that holds and was checked, base tables only: ADR-091). Each table's start and end go to
/// `on_event`, its ticket to `job`; `cancel_job` stops it.
#[command]
async fn data_search(
    source: String,
    job: Channel<jobs::JobTicket>,
    request: DataSearchRequestItem,
    on_event: Channel<DataSearchEventItem>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<DataSearchOutcome> {
    let request = spelaion_core::DataSearchRequest::from(request);
    // Checked before connecting: a request out of bounds never opens a session.
    request.check().map_err(|e| e.to_string())?;
    {
        let tab = state.session(&source).await?;
        if !tab.session.connection().capabilities().bound_params {
            return Err(spelaion_core::DataSearchError::Unsupported.to_string());
        }
    }
    let (tab, open, cancel, running) =
        open_export_session(&state, &app, &source, jobs::JobKind::DataSearch, &job).await?;
    let context = spelaion_core::follow_session_context(&tab.session, &open.session).await;
    drop(tab);
    let progress = move |event: spelaion_core::DataSearchEvent| {
        let _ = on_event.send(DataSearchEventItem::from(event));
    };
    let outcome = match context {
        Err(message) => Err(message),
        Ok(()) => spelaion_core::data_search(&open.session, &request, &cancel, &progress)
            .await
            .map(|summary| {
                DataSearchOutcome::from_end(
                    summary.into(),
                    DataSearchSummaryItem::from,
                    DataSearchSummaryItem::from,
                )
            })
            .map_err(|e| e.to_string()),
    };
    close_export_session(running, open).await;
    outcome
}

/// A table data tab's filter with a condition the core wrote (one of the column statistics'
/// most frequent values) added with AND. The page's SELECT is checked when it loads.
#[command]
async fn add_table_condition(
    session: String,
    filter: String,
    condition: String,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let dialect = dialect_for(&state, &session).await;
    spelaion_core::add_condition(dialect.as_ref(), &filter, &condition).map_err(|e| e.to_string())
}

/// "Filter by this value" in a table data tab: the core writes the condition from the typed
/// value (the cell at `row` of the page, or `value` typed for the column) and returns the
/// tab's filter with it added. The page's SELECT is checked when it loads.
#[command]
#[allow(clippy::too_many_arguments)]
async fn table_filter_condition(
    session: String,
    result: u32,
    column: u32,
    op: FilterOpItem,
    row: Option<u32>,
    value: String,
    filter: String,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let dialect = dialect_for(&state, &session).await;
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let (name, logical, typed) = {
        let stored = stored.read().map_err(|_| "result lock poisoned")?;
        let meta = stored
            .schema()
            .columns
            .get(column as usize)
            .ok_or("no such column")?;
        let typed = match row {
            Some(row) => spelaion_core::cell_filter_value(&stored, row as usize, column as usize)?,
            None => spelaion_core::typed_value(&value, meta.logical),
        };
        (meta.name.clone(), meta.logical, typed)
    };
    let condition =
        spelaion_core::value_condition(dialect.as_ref(), &name, logical, op.into(), &typed)
            .map_err(|e| e.to_string())?;
    spelaion_core::add_condition(dialect.as_ref(), &filter, &condition).map_err(|e| e.to_string())
}

/// Column names for the clipboard: plain, quoted for the engine, qualified with the table
/// (a table data tab's) or one per line; written by the core.
#[command]
async fn copy_column_names(
    result: u32,
    session: String,
    columns: Vec<u32>,
    style: NameStyleItem,
    table: Option<TableRefItem>,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let dialect = dialect_for(&state, &session).await;
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let stored = stored.read().map_err(|_| "result lock poisoned")?;
    let columns: Vec<usize> = columns.into_iter().map(|c| c as usize).collect();
    spelaion_core::column_names(
        &stored,
        &columns,
        style.into(),
        dialect.as_ref(),
        table.as_ref().map(|t| (t.schema.as_str(), t.name.as_str())),
    )
    .map_err(|e| e.to_string())
}

/// Every different value of a column (all its rows, in the current view) as an SQL `IN`
/// list with the engine's literals; refused beyond the core's limit rather than cut.
#[command]
async fn copy_column_in_list(
    result: u32,
    session: String,
    column: u32,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let dialect = dialect_for(&state, &session).await;
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        let stored = stored
            .read()
            .map_err(|_| "result lock poisoned".to_string())?;
        spelaion_core::column_in_list(&stored, column as usize, dialect.as_ref())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Every cell of one row as text (`None` for NULL), for the viewer's row view.
#[command]
async fn row_values(
    result: u32,
    row: u32,
    state: State<'_, AppState>,
) -> CmdResult<Vec<Option<String>>> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let stored = stored.read().map_err(|_| "result lock poisoned")?;
    let batch = stored
        .window(row as usize, 1)
        .into_iter()
        .next()
        .ok_or("no such row")?;
    Ok(stored
        .schema()
        .columns
        .iter()
        .enumerate()
        .map(
            |(i, meta)| match Value::from_array(batch.column(i).as_ref(), 0, meta.logical) {
                Some(Value::Null) | None => None,
                Some(value) => Some(value.to_string()),
            },
        )
        .collect())
}

/// Filters a result in the core: rows where some cell contains `text` (ignoring case);
/// `None` shows every row again. The grid then asks for its windows again.
#[command]
async fn filter_result(
    result: u32,
    text: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<FilterOutcome> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        let mut stored = stored
            .write()
            .map_err(|_| "result lock poisoned".to_string())?;
        let rows = stored.filter(text.as_deref()).map_err(|e| e.to_string())?;
        let n = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
        Ok(FilterOutcome {
            rows: n(rows),
            total: n(stored.total_rows()),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The full text of one cell (`None` for NULL), for the cell viewer: the grid only paints
/// what fits, and the row may not be in its cache.
#[command]
async fn cell_value(
    result: u32,
    row: u32,
    column: u32,
    state: State<'_, AppState>,
) -> CmdResult<Option<String>> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let stored = stored.read().map_err(|_| "result lock poisoned")?;
    let column = column as usize;
    let meta = stored
        .schema()
        .columns
        .get(column)
        .ok_or("no such column")?
        .clone();
    let batch = stored
        .window(row as usize, 1)
        .into_iter()
        .next()
        .ok_or("no such row")?;
    Ok(
        match Value::from_array(batch.column(column).as_ref(), 0, meta.logical) {
            Some(Value::Null) | None => None,
            Some(value) => Some(value.to_string()),
        },
    )
}

/// The cell viewer's value, read from the stored result when the viewer opens: whole up to
/// the core's limit, past it only with `load_anyway`. Images are recognised by their bytes.
#[command]
async fn view_cell(
    result: u32,
    row: u32,
    column: u32,
    load_anyway: bool,
    state: State<'_, AppState>,
) -> CmdResult<CellViewItem> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        let stored = stored
            .read()
            .map_err(|_| "result lock poisoned".to_string())?;
        spelaion_core::view_cell(&stored, row as usize, column as usize, load_anyway)
            .map(CellViewItem::from)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// One masked cell's value, on the user's explicit request (ADR-051): read by the core from
/// what it keeps aside, without running anything. Shown in a popover, never in the grid.
#[command]
async fn reveal_cell(
    result: u32,
    row: u32,
    column: u32,
    state: State<'_, AppState>,
) -> CmdResult<RevealedCellItem> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let stored = stored.read().map_err(|_| "result lock poisoned")?;
    stored
        .reveal(row as usize, column as usize)
        .map(RevealedCellItem::from)
        .map_err(|e| e.to_string())
}

/// Saves a cell's value to `path` (bytes as stored, other values as UTF-8 text); returns the
/// bytes written.
#[command]
async fn save_cell_value(
    result: u32,
    row: u32,
    column: u32,
    path: String,
    state: State<'_, AppState>,
) -> CmdResult<f64> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    jobs::write_listed(&state.jobs, jobs::JobKind::Export, move || {
        let stored = stored
            .read()
            .map_err(|_| "result lock poisoned".to_string())?;
        spelaion_core::save_cell(&stored, row as usize, column as usize, Path::new(&path))
            .map(|written| written as f64)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The value picker the cell panel offers for `column` of `schema.table` in an editable result
/// (a date and time, the allowed values, a foreign key's search), read from the catalog now.
#[command]
async fn value_picker(
    session: String,
    schema: String,
    table: String,
    column: String,
    state: State<'_, AppState>,
) -> CmdResult<Option<ValuePickerItem>> {
    let open = state.session(&session).await?;
    spelaion_core::value_picker(&open.session, &schema, &table, &column)
        .await
        .map(|picker| picker.map(ValuePickerItem::from))
        .map_err(|e| e.to_string())
}

/// The text a picked date and time is written as (and shown as once saved).
#[command]
fn pick_time(picker: TemporalPickerItem, picked: PickedTimeItem) -> CmdResult<String> {
    spelaion_core::picked_time_text(&picker.into(), &picked.into()).map_err(|e| e.to_string())
}

/// The text of the values picked from a column's allowed values.
#[command]
fn pick_choices(picker: ChoicePickerItem, chosen: Vec<String>) -> CmdResult<String> {
    spelaion_core::picked_choice_text(&picker.into(), &chosen).map_err(|e| e.to_string())
}

/// A page of the table `column`'s foreign key references, keeping the rows that contain
/// `search`: the key is read from the catalog again and the core writes the page's filter.
#[command]
async fn search_referenced(
    session: String,
    schema: String,
    table: String,
    column: String,
    search: String,
    offset: u32,
    state: State<'_, AppState>,
) -> CmdResult<ReferencedRowsItem> {
    let open = state.session(&session).await?;
    let offset = u64::from(offset);
    spelaion_core::search_referenced(&open.session, &schema, &table, &column, &search, offset)
        .await
        .map(ReferencedRowsItem::from)
        .map_err(|e| e.to_string())
}

/// Frees a result the UI no longer shows: closing a result tab, pinned or not, frees it.
#[command]
async fn release_result(result: u32, state: State<'_, AppState>) -> CmdResult<()> {
    state.result_tabs.close(ResultId(result.into()));
    Ok(())
}

/// Frees every result of an editor tab that was closed; a result that a run still going
/// there starts later is freed by the core as it starts.
#[command]
async fn release_results(session: String, state: State<'_, AppState>) -> CmdResult<()> {
    state.result_tabs.close_editor(&session);
    Ok(())
}

/// Pins a result tab, so no run replaces it, or unpins it (SDB-378).
#[command]
async fn pin_result(
    session: String,
    result: u32,
    pinned: bool,
    state: State<'_, AppState>,
) -> CmdResult<ResultTabItem> {
    state
        .result_tabs
        .pin(&session, ResultId(result.into()), pinned)
        .map(ResultTabItem::from)
        .map_err(|e| e.to_string())
}

/// Names a result tab; an empty name gives back the one its statement's comment gave it.
/// The core cleans the name and answers what the tab is called now.
#[command]
async fn rename_result(
    session: String,
    result: u32,
    name: String,
    state: State<'_, AppState>,
) -> CmdResult<ResultTabItem> {
    state
        .result_tabs
        .rename(&session, ResultId(result.into()), &name)
        .map(ResultTabItem::from)
        .map_err(|e| e.to_string())
}

#[command]
async fn current_database(
    session: String,
    state: State<'_, AppState>,
) -> CmdResult<Option<String>> {
    let open = state.session(&session).await?;
    open.session
        .connection()
        .current_database()
        .await
        .map_err(|e| e.to_string())
}

/// The databases this tab's session can switch to (MySQL, MariaDB, SQL Server).
#[command]
async fn list_databases(session: String, state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    let open = state.session(&session).await?;
    open.session
        .connection()
        .list_databases()
        .await
        .map_err(|e| e.to_string())
}

#[command]
async fn select_database(
    session: String,
    database: String,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let open = state.session(&session).await?;
    // ADR-094 point 4: such a connection's picker opens a session (`change_tab_database`).
    if spelaion_core::opens_databases_as_sessions(&open.resolved) {
        return Err(spelaion_core::OPENS_DATABASES_AS_SESSIONS.into());
    }
    open.session
        .connection()
        .select_database(&database)
        .await
        .map_err(|e| e.to_string())
}

#[command]
async fn list_schemas(
    session: String,
    filter: Option<NameFilterItem>,
    server_side: bool,
    state: State<'_, AppState>,
) -> CmdResult<Vec<SchemaItem>> {
    let open = state.session(&session).await?;
    let connection = open.session.connection();
    // The explorer's filter, narrowed in the catalog query or only here (ADR-025).
    let schemas = match filter.map(NameFilter::from) {
        Some(filter) if server_side => connection.list_schemas_matching(&filter).await,
        Some(filter) => connection.list_schemas().await.map(|mut all| {
            all.retain(|s| filter.matches(&s.name));
            all
        }),
        None => connection.list_schemas().await,
    }
    .map_err(|e| e.to_string())?;
    Ok(schemas
        .into_iter()
        .map(|s| SchemaItem {
            name: s.name,
            system: s.system,
        })
        .collect())
}

#[command]
async fn list_objects(
    session: String,
    schema: String,
    filter: Option<NameFilterItem>,
    server_side: bool,
    state: State<'_, AppState>,
) -> CmdResult<Vec<ObjectItem>> {
    let open = state.session(&session).await?;
    let connection = open.session.connection();
    let objects = match filter.map(NameFilter::from) {
        Some(filter) if server_side => connection.list_objects_matching(&schema, &filter).await,
        Some(filter) => connection.list_objects(&schema).await.map(|mut all| {
            all.retain(|o| filter.matches(&o.name));
            all
        }),
        None => connection.list_objects(&schema).await,
    }
    .map_err(|e| e.to_string())?;
    Ok(objects.into_iter().map(ObjectItem::from).collect())
}

#[command]
async fn describe_table(
    session: String,
    schema: String,
    name: String,
    columns: Option<NameFilterItem>,
    state: State<'_, AppState>,
) -> CmdResult<TableDetails> {
    let open = state.session(&session).await?;
    let mut table = open
        .session
        .connection()
        .describe_table(&schema, &name)
        .await
        .map_err(|e| e.to_string())?;
    // The explorer's column filter (ADR-025); editing asks without one, for every column.
    if let Some(columns) = columns {
        let columns = spelaion_driver_api::NameFilter::from(columns);
        table.columns.retain(|c| columns.matches(&c.name));
    }
    Ok(TableDetails::from(table))
}

/// Functions, sequences, triggers, types… of a schema, for its folders (ADR-024).
#[command]
async fn list_schema_objects(
    session: String,
    schema: String,
    filter: Option<NameFilterItem>,
    server_side: bool,
    state: State<'_, AppState>,
) -> CmdResult<Vec<SchemaObjectItem>> {
    let open = state.session(&session).await?;
    let connection = open.session.connection();
    let objects = match filter.map(NameFilter::from) {
        Some(filter) if server_side => {
            connection
                .list_schema_objects_matching(&schema, &filter)
                .await
        }
        Some(filter) => connection
            .list_schema_objects(&schema)
            .await
            .map(|mut all| {
                all.retain(|o| filter.matches(&o.name));
                all
            }),
        None => connection.list_schema_objects(&schema).await,
    }
    .map_err(|e| e.to_string())?;
    Ok(objects.into_iter().map(SchemaObjectItem::from).collect())
}

/// Roles, logins, tablespaces and extensions, for the connection's folders (ADR-024).
#[command]
async fn list_server_objects(
    session: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<ServerObjectItem>> {
    let open = state.session(&session).await?;
    let objects = open
        .session
        .connection()
        .list_server_objects()
        .await
        .map_err(|e| e.to_string())?;
    Ok(objects.into_iter().map(ServerObjectItem::from).collect())
}

/// The DDL of a table or view (`CREATE TABLE` with its constraints, indexes and comments),
/// to open in a new tab (nothing runs).
#[command]
async fn relation_definition(
    session: String,
    schema: String,
    name: String,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    open.session
        .connection()
        .relation_definition(&schema, &name)
        .await
        .map_err(|e| e.to_string())
}

/// The SQL that calls a procedure (inputs as `:name`, outputs collected), to open in a new tab.
#[command]
async fn procedure_call(
    session: String,
    object: SchemaObjectItem,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    open.session
        .connection()
        .procedure_call(&object.into())
        .await
        .map_err(|e| e.to_string())
}

/// The DDL of an object, to open in a new tab (nothing runs).
#[command]
async fn object_definition(
    session: String,
    object: SchemaObjectItem,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    open.session
        .connection()
        .object_definition(&object.into())
        .await
        .map_err(|e| e.to_string())
}

/// The DDL of an object outside every schema (a Materialize cluster, ADR-082), to open in a
/// new tab (nothing runs). The explorer asks only for kinds the core says may have one.
#[command]
async fn server_object_definition(
    session: String,
    object: ServerObjectItem,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    open.session
        .connection()
        .server_object_definition(&object.into())
        .await
        .map_err(|e| e.to_string())
}

/// The table whose foreign keys a query's result follows like a table data tab (SDB-93), or
/// none: the core matches the rows to one table, on a read-only connection too. The same
/// answer says whether the result can be edited and why not (ADR-099, point 8), so both
/// share the catalog read. `sql` is the statement that produced the result, or none when the
/// page cannot name it alone (its run produced several results): the core still says why such
/// a result is read-only, the session's reason first (SDB-600).
#[command]
async fn query_key_table(
    session: String,
    result: u32,
    sql: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<QueryTableItem> {
    let open = state.session(&session).await?;
    let matched =
        spelaion_core::query_editability(&open.session, ResultId(result.into()), sql.as_deref())
            .await?;
    Ok(QueryTableItem {
        table: matched.table.map(|table| KeyTableItem {
            schema: table.object.schema,
            name: table.object.name,
            primary_key: table.primary_key,
        }),
        editability: matched.editability.into(),
    })
}

/// Whether a table data tab of `schema.name` can be edited and why not (ADR-099, point 8),
/// with the table described again from the catalog.
#[command]
async fn table_editability(
    session: String,
    schema: String,
    name: String,
    state: State<'_, AppState>,
) -> CmdResult<EditabilityItem> {
    let open = state.session(&session).await?;
    let table = open
        .session
        .connection()
        .describe_table(&schema, &name)
        .await
        .map_err(|e| e.to_string())?;
    Ok(spelaion_core::table_editability(&open.session, &table).into())
}

/// SQL for a table written by the core with the engine's quoting (preview, SELECT, INSERT,
/// UPDATE or DELETE with `:named` placeholders), to open in a new tab.
#[command]
async fn table_sql(
    session: String,
    schema: String,
    name: String,
    template: SqlTemplateItem,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    let table = open
        .session
        .connection()
        .describe_table(&schema, &name)
        .await
        .map_err(|e| e.to_string())?;
    Ok(spelaion_core::table_sql(
        open.session.dialect().as_ref(),
        &table,
        template.into(),
    ))
}

/// A SELECT joining the tables chosen in the explorer on the foreign keys between them
/// (`INNER JOIN … ON`, or the simple `FROM a, b WHERE`), to open in a new tab.
#[command]
async fn join_sql(
    session: String,
    tables: Vec<TableRefItem>,
    inner: bool,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    let mut described = Vec::new();
    for table in &tables {
        described.push(
            open.session
                .connection()
                .describe_table(&table.schema, &table.name)
                .await
                .map_err(|e| e.to_string())?,
        );
    }
    if described.len() < 2 {
        return Err("choose two tables or more to join".into());
    }
    Ok(spelaion_core::join_sql(
        open.session.dialect().as_ref(),
        &described,
        inner,
    ))
}

/// The SQL a table's menu can generate on this connection's engine (the core decides: an
/// upsert or MERGE only where the engine has them).
#[command]
async fn table_templates(
    session: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<SqlTemplateItem>> {
    let open = state.session(&session).await?;
    Ok(
        spelaion_core::table_templates(open.session.dialect().as_ref())
            .into_iter()
            .map(SqlTemplateItem::from)
            .collect(),
    )
}

/// The exact row count of a table or view, counted by the core on the explorer's session.
#[command]
async fn count_rows(
    session: String,
    schema: String,
    name: String,
    state: State<'_, AppState>,
) -> CmdResult<f64> {
    let open = state.session(&session).await?;
    // f64 holds every count up to 2^53 exactly, and TypeScript numbers are f64.
    Ok(spelaion_core::count_rows(&open.session, &schema, &name).await? as f64)
}

/// The SELECT of one page of a table, written and checked by the core: the filter and the
/// order cannot turn it into another query.
#[command]
async fn table_page_sql(
    session: String,
    page: TablePageItem,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    // Ordered by the primary key after the user's order (ADR-054).
    spelaion_core::table_page_sql_by_key(&open.session, &page.into()).await
}

/// How many rows of a table the filter keeps (the table data tab's "Count").
#[command]
async fn count_table_rows(
    session: String,
    schema: String,
    name: String,
    filter: String,
    state: State<'_, AppState>,
) -> CmdResult<f64> {
    let open = state.session(&session).await?;
    // f64 holds every count up to 2^53 exactly, and TypeScript numbers are f64.
    Ok(spelaion_core::count_table_rows(&open.session, &schema, &name, &filter).await? as f64)
}

/// The foreign keys a table data tab can follow: the table's own, then those of other tables
/// that point to it, from the catalog.
#[command]
async fn table_keys(
    session: String,
    schema: String,
    table: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<TableKeyItem>> {
    let open = state.session(&session).await?;
    let keys = spelaion_core::table_keys(open.session.connection().as_ref(), &schema, &table)
        .await
        .map_err(|e| e.to_string())?;
    Ok(keys.into_iter().map(TableKeyItem::from).collect())
}

/// A relation's comment and its properties from the catalog: owner, tablespace, storage
/// engine… (SDB-393).
#[command]
async fn object_properties(
    session: String,
    schema: String,
    table: String,
    state: State<'_, AppState>,
) -> CmdResult<ObjectPropertiesItem> {
    let open = state.session(&session).await?;
    let connection = open.session.connection();
    let described = connection
        .describe_table(&schema, &table)
        .await
        .map_err(|e| e.to_string())?;
    let properties = connection
        .object_properties(&schema, &table)
        .await
        .map_err(|e| e.to_string())?;
    Ok(ObjectPropertiesItem {
        comment: described.object.comment.filter(|c| !c.is_empty()),
        properties: properties.into_iter().map(Into::into).collect(),
    })
}

/// How a table is partitioned and its partitions; `None` for a table that is not, or an engine
/// that does not tell (SDB-393).
#[command]
async fn table_partitions(
    session: String,
    schema: String,
    table: String,
    state: State<'_, AppState>,
) -> CmdResult<Option<PartitioningItem>> {
    let open = state.session(&session).await?;
    let partitioning = open
        .session
        .connection()
        .table_partitions(&schema, &table)
        .await
        .map_err(|e| e.to_string())?;
    Ok(partitioning.map(Into::into))
}

/// What a relation uses and what uses it; `None` when the engine cannot tell (SDB-393).
#[command]
async fn object_dependencies(
    session: String,
    schema: String,
    table: String,
    state: State<'_, AppState>,
) -> CmdResult<Option<DependenciesItem>> {
    let open = state.session(&session).await?;
    let dependencies = open
        .session
        .connection()
        .object_dependencies(&schema, &table)
        .await
        .map_err(|e| e.to_string())?;
    Ok(dependencies.map(Into::into))
}

/// The foreign keys of other tables that point to `schema.table` (the explorer's and the table
/// details' "References"), from the catalog.
#[command]
async fn referencing_keys(
    session: String,
    schema: String,
    table: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<TableKeyItem>> {
    let open = state.session(&session).await?;
    let keys = open
        .session
        .connection()
        .list_referencing_keys(&schema, &table)
        .await
        .map_err(|e| e.to_string())?;
    Ok(keys
        .into_iter()
        .map(|key| TableKeyItem {
            direction: KeyDirectionItem::Incoming,
            name: key.name,
            schema: key.schema,
            table: key.table,
            columns: key.referenced_columns,
            other_columns: key.columns,
        })
        .collect())
}

/// Follows a foreign key from the row at `row` of `result`: a table data tab's page of
/// `schema.table`, or a query's result the core matched to that table (SDB-93). The core
/// checks the result's table, finds the key in the catalog again, reads the row's typed values
/// and writes the filter of the table data tab it leads to.
#[command]
#[allow(clippy::too_many_arguments)]
async fn follow_key(
    session: String,
    result: u32,
    row: u32,
    schema: String,
    table: String,
    key: KeyRefItem,
    state: State<'_, AppState>,
) -> CmdResult<KeyTargetItem> {
    let open = state.session(&session).await?;
    spelaion_core::check_key_table(&open.session, ResultId(result.into()), &schema, &table)
        .await
        .map_err(|e| e.to_string())?;
    let key = spelaion_core::find_key(
        open.session.connection().as_ref(),
        &schema,
        &table,
        &key.into(),
    )
    .await
    .map_err(|e| e.to_string())?;
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let stored = stored.read().map_err(|_| "result lock poisoned")?;
    spelaion_core::follow(open.session.dialect().as_ref(), &stored, row as usize, &key)
        .map(KeyTargetItem::from)
        .map_err(|e| e.to_string())
}

/// The references panel of a table data tab, or of a query's result matched to one table
/// (SDB-93): every foreign key of the row at `row` (the table's own and those that point to
/// it), each with up to `limit` of the rows it leads to, read in turn on the tab's session.
#[command]
#[allow(clippy::too_many_arguments)]
async fn row_references(
    session: String,
    result: u32,
    row: u32,
    schema: String,
    table: String,
    limit: u32,
    state: State<'_, AppState>,
) -> CmdResult<Vec<RowReferenceItem>> {
    let open = state.session(&session).await?;
    spelaion_core::check_key_table(&open.session, ResultId(result.into()), &schema, &table)
        .await
        .map_err(|e| e.to_string())?;
    let keys = spelaion_core::table_keys(open.session.connection().as_ref(), &schema, &table)
        .await
        .map_err(|e| e.to_string())?;
    let targets = {
        let stored = state
            .results
            .stored(ResultId(result.into()))
            .map_err(|e| e.to_string())?;
        let stored = stored.read().map_err(|_| "result lock poisoned")?;
        spelaion_core::reference_targets(
            open.session.dialect().as_ref(),
            &stored,
            row as usize,
            keys,
        )
    };
    let references = spelaion_core::read_references(&open.session, targets, u64::from(limit)).await;
    Ok(references.into_iter().map(RowReferenceItem::from).collect())
}

/// The ORDER BY of a table data tab sorted by its headers, written by the core from the
/// table's own columns (read from the catalog now): the UI names columns, never writes SQL.
#[command]
async fn table_order_by(
    session: String,
    schema: String,
    name: String,
    sort: Vec<ColumnSortItem>,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    let sort: Vec<spelaion_core::ColumnSort> = sort.into_iter().map(Into::into).collect();
    spelaion_core::table_order_by(&open.session, &schema, &name, &sort).await
}

/// Objects' names as the engine writes them (`schema.table`, quoted where it needs to be),
/// for the explorer's "Copy qualified name".
#[command]
async fn qualified_names(
    session: String,
    paths: Vec<ObjectPathItem>,
    state: State<'_, AppState>,
) -> CmdResult<Vec<String>> {
    let open = state.session(&session).await?;
    let dialect = open.session.dialect();
    Ok(paths
        .iter()
        .map(|path| spelaion_core::qualified_name(dialect.as_ref(), &path.schema, &path.names))
        .collect())
}

/// The statement that shows an object of an engine whose language is not SQL, written by the
/// core (ADR-056): the explorer opens it in an editor tab and runs it. `None` for SQL, whose
/// objects open in a table data tab.
#[command]
async fn browse_statement(
    session: String,
    schema: String,
    name: String,
    kind: String,
    comment: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<Option<String>> {
    // The dialect decides: an engine queried with SQL browses nothing this way (its objects
    // open in a table data tab), one whose language is not SQL browses any of its objects (CQL's
    // tables too).
    let Some(kind) = dto::object_kind_named(&kind) else {
        return Err(format!("unknown kind of object: {kind}"));
    };
    let object = spelaion_driver_api::ObjectInfo {
        schema,
        name,
        kind,
        estimated_rows: None,
        comment,
    };
    let open = state.session(&session).await?;
    Ok(open.session.dialect().browse_statement(&object))
}

/// What the explorer may offer on this session's engine: the core decides (ADR-026).
#[command]
async fn object_actions(
    session: String,
    state: State<'_, AppState>,
) -> CmdResult<ObjectActionsItem> {
    let open = state.session(&session).await?;
    let dialect = open.session.dialect();
    let mut actions = spelaion_core::object_actions(dialect.as_ref());
    if dialect.name() == "mysql" {
        let version = open
            .session
            .connection()
            .server_version()
            .await
            .unwrap_or_default();
        actions.add_check_constraints =
            spelaion_core::supports_added_checks(dialect.as_ref(), &version);
    }
    let mut item = ObjectActionsItem::from(actions);
    item.import_rows = open.session.connection().capabilities().insert_rows;
    Ok(item)
}

/// The SQL of a change to an object (rename, drop…), written by the core, to show before it
/// runs or to open in the editor, and whether its object can be dropped in cascade.
#[command]
async fn preview_object_change(
    session: String,
    change: ObjectChangeItem,
    state: State<'_, AppState>,
) -> CmdResult<ObjectChangePreview> {
    let open = state.session(&session).await?;
    let change = spelaion_core::ObjectChange::try_from(change)?;
    let dialect = open.session.dialect();
    let (spelaion_core::ObjectChange::Rename { target, .. }
    | spelaion_core::ObjectChange::Drop { target, .. }) = &change;
    Ok(ObjectChangePreview {
        sql: spelaion_core::change_script(dialect.as_ref(), &change).map_err(|e| e.to_string())?,
        cascade: matches!(change, spelaion_core::ObjectChange::Drop { .. })
            && spelaion_core::can_cascade(dialect.as_ref(), target),
    })
}

/// The statement that starts a new object (table, view, schema…), written by the core in the
/// engine's types, to finish in a new tab: nothing runs (ADR-026).
#[command]
async fn create_sql(
    session: String,
    kind: CreateKindItem,
    schema: String,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    Ok(spelaion_core::create_sql(
        open.session.dialect().as_ref(),
        kind.into(),
        &schema,
    ))
}

/// What the new schema form offers on this session's server: its character sets and
/// collations (MySQL, MariaDB) or its roles (PostgreSQL), read by the core (SDB-698).
#[command]
async fn new_schema_choices(
    session: String,
    state: State<'_, AppState>,
) -> CmdResult<NewSchemaChoicesItem> {
    let open = state.session(&session).await?;
    spelaion_core::new_schema_choices(&open.session)
        .await
        .map(Into::into)
        .map_err(|e| e.to_string())
}

/// The statement the new schema form would run, written by the core from the server's lists,
/// and what the connection's safeguards ask to confirm. Nothing runs.
#[command]
async fn preview_new_schema(
    session: String,
    request: NewSchemaItem,
    state: State<'_, AppState>,
) -> CmdResult<AlterationPreviewItem> {
    let open = state.session(&session).await?;
    let dialect = open.session.dialect();
    let plan = spelaion_core::preview_new_schema(&open.session, &request.into())
        .await
        .map_err(|e| e.to_string())?;
    Ok(AlterationPreviewItem::new(
        &plan,
        dialect.as_ref(),
        &open.resolved.safeguards(),
    ))
}

/// Creates the schema of the form, only as the script `sql` the user was shown: refused on a
/// read-only connection or session, confirmed where the connection's type asks, and recorded in
/// the connection's history (SDB-698).
#[command]
async fn apply_new_schema(
    session: String,
    request: NewSchemaItem,
    sql: String,
    confirmed: bool,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let _running = state.jobs.start(jobs::JobKind::DatabaseChange);
    let (open, workspace) = {
        let sessions = state.sessions.lock().await;
        let entry = sessions
            .get(&session)
            .ok_or_else(|| format!("there is no open connection for {session}"))?;
        (entry.open.clone(), entry.history_workspace.clone())
    };
    let scope = spelaion_core::HistoryScope {
        workspace,
        connection: open.connection_id().to_string(),
        database: (!open.resolved.params.database.is_empty())
            .then(|| open.resolved.params.database.clone()),
        switchable_database: spelaion_core::statement_database::switches_database(
            open.resolved.engine,
        ),
    };
    spelaion_core::apply_new_schema(
        &open.session,
        &request.into(),
        &sql,
        // The connection's read-only, or the session's (SDB-395).
        open.session.is_read_only(),
        &open.resolved.safeguards(),
        confirmed,
        Some((&state.history, scope)),
    )
    .await
    .map_err(|e| e.to_string())
}

/// An index or constraint on the columns chosen in the explorer, in their order, written by
/// the core, to finish in a new tab: nothing runs (ADR-026).
#[command]
async fn new_index_sql(
    session: String,
    schema: String,
    table: String,
    columns: Vec<String>,
    kind: NewIndexKindItem,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    spelaion_core::new_index_sql(
        open.session.dialect().as_ref(),
        &schema,
        &table,
        &columns,
        kind.into(),
    )
    .map_err(|e| e.to_string())
}

/// Prepares a table element in the editor without executing it (ADR-026).
#[command]
async fn new_table_element_sql(
    session: String,
    schema: String,
    table: String,
    element: NewTableElementItem,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    let version = open
        .session
        .connection()
        .server_version()
        .await
        .unwrap_or_default();
    spelaion_core::new_table_element_sql(
        open.session.dialect().as_ref(),
        &version,
        &schema,
        &table,
        &element.into(),
    )
    .map_err(|e| e.to_string())
}

/// "Open object by name": the objects whose name contains `text`, in the schemas and among the
/// objects the explorer shows (its filter, and system schemas only with `show_system`).
#[command]
async fn search_objects(
    session: String,
    text: String,
    schema_filter: Option<NameFilterItem>,
    object_filter: Option<NameFilterItem>,
    show_system: bool,
    state: State<'_, AppState>,
) -> CmdResult<Vec<FoundObjectItem>> {
    let open = state.session(&session).await?;
    let found = spelaion_core::search_objects(
        open.session.connection().as_ref(),
        &text,
        &schema_filter.map(NameFilter::from).unwrap_or_default(),
        &object_filter.map(NameFilter::from).unwrap_or_default(),
        show_system,
        spelaion_core::SEARCH_LIMIT,
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(found.into_iter().map(FoundObjectItem::from).collect())
}

/// "Set as the editor's schema": where this tab's own session finds unqualified names from now
/// on (the saved connection does not change).
#[command]
async fn set_active_schema(
    session: String,
    schema: String,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let open = state.session(&session).await?;
    spelaion_core::set_active_schema(&open.session, &schema)
        .await
        .map_err(|e| e.to_string())
}

/// The schema where a session finds unqualified names ("Link with editor").
#[command]
async fn active_schema(session: String, state: State<'_, AppState>) -> CmdResult<Option<String>> {
    let open = state.session(&session).await?;
    spelaion_core::active_schema(&open.session).await
}

/// The maintenance actions the explorer offers on `target` on this session's engine (SDB-392):
/// the core decides.
#[command]
async fn maintenance_kinds(
    session: String,
    target: ObjectTargetItem,
    state: State<'_, AppState>,
) -> CmdResult<Vec<MaintenanceKindItem>> {
    let open = state.session(&session).await?;
    let target = spelaion_core::ObjectTarget::try_from(target)?;
    Ok(
        spelaion_core::maintenance_kinds(open.session.dialect().as_ref(), &target)
            .into_iter()
            .map(MaintenanceKindItem::from)
            .collect(),
    )
}

/// A maintenance action's statement, written by the core from the action and its options, with
/// what the app says about it before it runs (SDB-392). Refused on a read-only connection or session. It
/// runs, as shown, in an editor tab of its own: through the guard, as any run.
#[command]
async fn maintenance_plan(
    session: String,
    target: ObjectTargetItem,
    kind: MaintenanceKindItem,
    options: MaintenanceOptionsItem,
    state: State<'_, AppState>,
) -> CmdResult<MaintenancePlanItem> {
    let open = state.session(&session).await?;
    let request = spelaion_core::MaintenanceRequest {
        target: spelaion_core::ObjectTarget::try_from(target)?,
        kind: kind.into(),
        options: options.into(),
    };
    spelaion_core::maintenance_plan(&open.session, &request, open.session.is_read_only())
        .await
        .map(MaintenancePlanItem::from)
        .map_err(|e| e.to_string())
}

/// "Duplicate table…" (SDB-394): the statements of a copy, written by the core from the
/// catalog read now, with what it keeps and what it does not. Refused on a read-only
/// connection or session. They run, as shown, in an editor tab of their own: through the guard and the
/// connection type's confirmation, as any run.
#[command]
async fn duplicate_table_plan(
    session: String,
    request: DuplicateTableItem,
    state: State<'_, AppState>,
) -> CmdResult<DuplicatePlanItem> {
    let open = state.session(&session).await?;
    let engine = open.session.dialect().name().to_string();
    let plan =
        spelaion_core::duplicate_plan(&open.session, &request.into(), open.session.is_read_only())
            .await
            .map_err(|e| e.to_string())?;
    Ok(DuplicatePlanItem {
        sql: plan.sql,
        kept: plan.kept.into_iter().map(TablePartItem::from).collect(),
        not_kept: plan.not_kept.into_iter().map(TablePartItem::from).collect(),
        indexes_optional: spelaion_core::duplicate_options(&engine).indexes_optional,
    })
}

/// Runs a change to an object on the explorer's session, once the user confirmed the SQL it
/// was shown. The core writes the statements again from the change, and refuses read-only
/// connections (ADR-026). Returns how many statements ran.
#[command]
async fn apply_object_change(
    session: String,
    change: ObjectChangeItem,
    confirmed: bool,
    state: State<'_, AppState>,
) -> CmdResult<u32> {
    let _running = state.jobs.start(jobs::JobKind::DatabaseChange);
    let open = state.session(&session).await?;
    let change = spelaion_core::ObjectChange::try_from(change)?;
    let ran = spelaion_core::apply_change(
        &open.session,
        &change,
        // The connection's read-only, or the session's (SDB-395).
        open.session.is_read_only(),
        confirmed,
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(u32::try_from(ran).unwrap_or(u32::MAX))
}

/// Which accounts the explorer may create, give a password, lock or drop on this session's
/// engine (ADR-048): the core decides.
#[command]
async fn principal_actions(
    session: String,
    state: State<'_, AppState>,
) -> CmdResult<PrincipalActionsItem> {
    let open = state.session(&session).await?;
    Ok(spelaion_core::principal_actions(open.session.dialect().as_ref()).into())
}

/// The script an account change would run, written by the core with the password masked
/// (ADR-048), and the statements the connection's safeguards ask to confirm. Nothing runs.
#[command]
async fn preview_principal_change(
    session: String,
    change: PrincipalChangeItem,
    state: State<'_, AppState>,
) -> CmdResult<AlterationPreviewItem> {
    let open = state.session(&session).await?;
    let dialect = open.session.dialect();
    let plan = spelaion_core::principal_plan(dialect.as_ref(), &change.into())
        .map_err(|e| e.to_string())?;
    Ok(AlterationPreviewItem::new(
        &plan,
        dialect.as_ref(),
        &open.resolved.safeguards(),
    ))
}

/// Runs an account change on the explorer's session, only as the masked script `sql` the user
/// was shown (ADR-048). `password` is the new password when the change sets one: held as a
/// secret, written only into the statement that runs, never recorded or returned.
#[command]
async fn apply_principal_change(
    session: String,
    change: PrincipalChangeItem,
    password: Option<String>,
    sql: String,
    confirmed: bool,
    state: State<'_, AppState>,
) -> CmdResult<u32> {
    let _running = state.jobs.start(jobs::JobKind::DatabaseChange);
    let password = password.map(Secret::new);
    let open = state.session(&session).await?;
    let ran = spelaion_core::apply_principal_change(
        &open.session,
        &change.into(),
        password.as_ref(),
        &sql,
        // The connection's read-only, or the session's (SDB-395).
        open.session.is_read_only(),
        &open.resolved.safeguards(),
        confirmed,
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(u32::try_from(ran).unwrap_or(u32::MAX))
}

/// The scopes an account can be granted on this session's engine, each with the names it asks
/// and its privileges (ADR-048): the core decides.
#[command]
async fn privilege_scopes(
    session: String,
    kind: PrincipalKindItem,
    state: State<'_, AppState>,
) -> CmdResult<Vec<PrivilegeScopeInfoItem>> {
    let open = state.session(&session).await?;
    let dialect = open.session.dialect();
    Ok(
        spelaion_core::privilege_scopes(dialect.as_ref(), kind.into())
            .into_iter()
            .map(|scope| {
                let fields = spelaion_core::privilege_scope_fields(dialect.as_ref(), scope);
                PrivilegeScopeInfoItem {
                    scope: scope.into(),
                    needs_database: fields.database,
                    needs_schema: fields.schema,
                    needs_name: fields.name,
                    schema_optional: fields.schema_optional,
                    name_optional: fields.name_optional,
                    needs_columns: fields.columns,
                    privileges: spelaion_core::privilege_options(dialect.as_ref(), scope)
                        .iter()
                        .map(|p| (*p).to_string())
                        .collect(),
                }
            })
            .collect(),
    )
}

/// What an account has: its privileges on each scope and its roles, read from the catalog.
#[command]
async fn principal_privileges(
    session: String,
    target: PrincipalTargetItem,
    state: State<'_, AppState>,
) -> CmdResult<Vec<GrantedPrivilegeItem>> {
    let open = state.session(&session).await?;
    spelaion_core::principal_privileges(&open.session, &target.into())
        .await
        .map(|granted| {
            granted
                .into_iter()
                .filter_map(GrantedPrivilegeItem::from_core)
                .collect()
        })
        .map_err(|e| e.to_string())
}

/// The `GRANT` or `REVOKE` a privilege form would run, written by the core. Nothing runs.
#[command]
async fn preview_privilege_change(
    session: String,
    change: PrivilegeChangeItem,
    state: State<'_, AppState>,
) -> CmdResult<AlterationPreviewItem> {
    let open = state.session(&session).await?;
    let dialect = open.session.dialect();
    let plan = spelaion_core::privilege_plan(dialect.as_ref(), &change.into())
        .map_err(|e| e.to_string())?;
    Ok(AlterationPreviewItem::new(
        &plan,
        dialect.as_ref(),
        &open.resolved.safeguards(),
    ))
}

/// Grants or revokes on the explorer's session, only as the script `sql` the user was shown
/// (ADR-048); refused on a read-only connection. Returns how many statements ran.
#[command]
async fn apply_privilege_change(
    session: String,
    change: PrivilegeChangeItem,
    sql: String,
    confirmed: bool,
    state: State<'_, AppState>,
) -> CmdResult<u32> {
    let _running = state.jobs.start(jobs::JobKind::DatabaseChange);
    let open = state.session(&session).await?;
    let ran = spelaion_core::apply_privilege_change(
        &open.session,
        &change.into(),
        &sql,
        // The connection's read-only, or the session's (SDB-395).
        open.session.is_read_only(),
        &open.resolved.safeguards(),
        confirmed,
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(u32::try_from(ran).unwrap_or(u32::MAX))
}

/// Whether an account is locked now, for the lock dialog (ADR-048); `None` when unknown.
#[command]
async fn principal_locked(
    session: String,
    target: PrincipalTargetItem,
    state: State<'_, AppState>,
) -> CmdResult<Option<bool>> {
    let open = state.session(&session).await?;
    spelaion_core::principal_locked(&open.session, &target.into())
        .await
        .map_err(|e| e.to_string())
}

/// A table's columns for its structure form (ADR-047), read from the catalog on the tab's
/// session: each field as SQL the engine writes.
#[command]
async fn table_structure(
    session: String,
    schema: String,
    table: String,
    state: State<'_, AppState>,
) -> CmdResult<TableStructureItem> {
    let open = state.session(&session).await?;
    spelaion_core::table_structure(&open.session, &schema, &table)
        .await
        .map(TableStructureItem::from)
        .map_err(|e| e.to_string())
}

/// The script a structure form's changes would run, written by the core from the catalog as
/// it is now, with the statements the connection's safeguards ask to confirm. Nothing runs.
#[command]
async fn preview_table_alteration(
    session: String,
    alteration: TableAlterationItem,
    state: State<'_, AppState>,
) -> CmdResult<AlterationPreviewItem> {
    let open = state.session(&session).await?;
    let alteration = spelaion_core::TableAlteration::from(alteration);
    let plan = spelaion_core::alteration_plan(&open.session, &alteration)
        .await
        .map_err(|e| e.to_string())?;
    Ok(AlterationPreviewItem::new(
        &plan,
        open.session.dialect().as_ref(),
        &open.resolved.safeguards(),
    ))
}

/// Runs a structure form's changes on the tab's session, only as the script `sql` the user was
/// shown: the core writes it again and refuses a table that changed, a read-only connection,
/// and risky statements the user did not confirm (ADR-047). Returns how many statements ran.
#[command]
async fn apply_table_alteration(
    session: String,
    alteration: TableAlterationItem,
    sql: String,
    confirmed: bool,
    state: State<'_, AppState>,
) -> CmdResult<u32> {
    let _running = state.jobs.start(jobs::JobKind::DatabaseChange);
    let open = state.session(&session).await?;
    let ran = spelaion_core::apply_alteration(
        &open.session,
        &alteration.into(),
        &sql,
        // The connection's read-only, or the session's (SDB-395).
        open.session.is_read_only(),
        &open.resolved.safeguards(),
        confirmed,
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(u32::try_from(ran).unwrap_or(u32::MAX))
}

/// The script the create table form would run, written by the core (ADR-047). Nothing runs.
#[command]
async fn preview_create_table(
    session: String,
    table: NewTableItem,
    state: State<'_, AppState>,
) -> CmdResult<AlterationPreviewItem> {
    let open = state.session(&session).await?;
    let dialect = open.session.dialect();
    let plan = spelaion_core::create_table_plan(dialect.as_ref(), &table.into())
        .map_err(|e| e.to_string())?;
    Ok(AlterationPreviewItem::new(
        &plan,
        dialect.as_ref(),
        &open.resolved.safeguards(),
    ))
}

/// Creates the table of the form, only as the script `sql` the user was shown: refused on a
/// read-only connection, and risky statements run only confirmed (ADR-047).
#[command]
async fn apply_create_table(
    session: String,
    table: NewTableItem,
    sql: String,
    confirmed: bool,
    state: State<'_, AppState>,
) -> CmdResult<u32> {
    let _running = state.jobs.start(jobs::JobKind::DatabaseChange);
    let open = state.session(&session).await?;
    let ran = spelaion_core::apply_create_table(
        &open.session,
        &table.into(),
        &sql,
        // The connection's read-only, or the session's (SDB-395).
        open.session.is_read_only(),
        &open.resolved.safeguards(),
        confirmed,
    )
    .await
    .map_err(|e| e.to_string())?;
    Ok(u32::try_from(ran).unwrap_or(u32::MAX))
}

/// "Edit source": a view's, function's or procedure's definition written by the core as the
/// statement that replaces it, to change and run in a new tab: nothing runs here (ADR-047).
#[command]
async fn editable_source(
    session: String,
    target: SourceTargetItem,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let open = state.session(&session).await?;
    spelaion_core::editable_source(&open.session, &target.into())
        .await
        .map_err(|e| e.to_string())
}

/// The pending edits of a table data page, as the core holds them (ADR-044).
#[command]
async fn pending_edits(result: u32, state: State<'_, AppState>) -> CmdResult<PendingEditsItem> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let stored = stored.read().map_err(|_| "result lock poisoned")?;
    Ok(PendingEditsItem::new(
        stored.pending(),
        spelaion_core::EditOutcome::default(),
    ))
}

/// Does one thing to a table data page's pending edits: a cell typed, rows deleted or
/// reverted, a new row, a bulk edit of the selection, a paste, Discard, undo or redo
/// (ADR-044). Returns the edits now pending; nothing is written to the database.
#[command]
async fn edit_pending(
    result: u32,
    edit: PendingEditItem,
    state: State<'_, AppState>,
) -> CmdResult<PendingEditsItem> {
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let mut stored = stored.write().map_err(|_| "result lock poisoned")?;
    let outcome = stored
        .edit_pending(edit.into())
        .map_err(|e| e.to_string())?;
    Ok(PendingEditsItem::new(stored.pending(), outcome))
}

/// The statements the core would run for the pending edits of a table data page, to show
/// before applying them (production asks for confirmation).
#[command]
async fn preview_table_edits(
    session: String,
    result: u32,
    schema: String,
    name: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<String>> {
    let open = state.session(&session).await?;
    table_edit_statements(&state, &open, result, &schema, &name).await
}

/// Applies the page's pending edits in one transaction (ADR-014): refused on read-only
/// connections, and on production unless the user confirmed the statements. Once applied
/// they are forgotten, with their undo history.
#[command]
async fn apply_table_edits(
    session: String,
    result: u32,
    schema: String,
    name: String,
    confirmed: bool,
    state: State<'_, AppState>,
) -> CmdResult<u32> {
    let open = state.session(&session).await?;
    spelaion_core::check_edit_policy(
        // The connection's read-only, or the session's (SDB-395).
        open.session.is_read_only(),
        open.resolved
            .editor_safeguards(&*state.config().await)
            .confirm_data_changes,
        confirmed,
    )
    .map_err(|e| e.to_string())?;
    let statements = table_edit_statements(&state, &open, result, &schema, &name).await?;
    let applied = spelaion_core::apply_edits(&open.session, &statements)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(stored) = state.results.get(ResultId(result.into()))
        && let Ok(mut stored) = stored.write()
    {
        stored.clear_pending();
    }
    Ok(u32::try_from(applied).unwrap_or(u32::MAX))
}

async fn table_edit_statements(
    state: &AppState,
    open: &OpenConnection,
    result: u32,
    schema: &str,
    name: &str,
) -> CmdResult<Vec<String>> {
    // The core decides the session and table (SDB-137, SDB-433); the primary key comes from
    // the database, never from the UI.
    let (target, table) =
        spelaion_core::result_edit_table(&open.session, ResultId(result.into()), schema, name)
            .await
            .map_err(|e| e.to_string())?;
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    let stored = stored.read().map_err(|_| "result lock poisoned")?;
    let changes = stored.pending().changes();
    spelaion_core::edit_statements(&target, &table, &stored, &changes).map_err(|e| e.to_string())
}

/// The statement that loading the file at `path` into one cell of a table data page would
/// run, shortened for the confirmation dialog (production asks before data changes).
#[command]
#[allow(clippy::too_many_arguments)]
async fn preview_load_value_file(
    session: String,
    result: u32,
    schema: String,
    name: String,
    row: u32,
    column: u32,
    path: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<String>> {
    let open = state.session(&session).await?;
    let statements =
        load_file_statements(&state, &open, result, &schema, &name, row, column, path).await?;
    Ok(statements
        .iter()
        .map(|sql| spelaion_core::statement_for_display(sql))
        .collect())
}

/// Loads the file at `path` into one cell of a table data page: one UPDATE by primary key,
/// applied like any edit (ADR-014): refused on read-only connections, and on production
/// unless the user confirmed it.
#[command]
#[allow(clippy::too_many_arguments)]
async fn load_value_file(
    session: String,
    result: u32,
    schema: String,
    name: String,
    row: u32,
    column: u32,
    path: String,
    confirmed: bool,
    state: State<'_, AppState>,
) -> CmdResult<u32> {
    let open = state.session(&session).await?;
    spelaion_core::check_edit_policy(
        // The connection's read-only, or the session's (SDB-395).
        open.session.is_read_only(),
        open.resolved
            .editor_safeguards(&*state.config().await)
            .confirm_data_changes,
        confirmed,
    )
    .map_err(|e| e.to_string())?;
    let statements =
        load_file_statements(&state, &open, result, &schema, &name, row, column, path).await?;
    let applied = spelaion_core::apply_edits(&open.session, &statements)
        .await
        .map_err(|e| e.to_string())?;
    Ok(u32::try_from(applied).unwrap_or(u32::MAX))
}

#[allow(clippy::too_many_arguments)]
async fn load_file_statements(
    state: &AppState,
    open: &OpenConnection,
    result: u32,
    schema: &str,
    name: &str,
    row: u32,
    column: u32,
    path: String,
) -> CmdResult<Vec<String>> {
    // The core decides the session and table (SDB-137, SDB-433); the primary key comes from
    // the database, never from the UI.
    let (target, table) =
        spelaion_core::result_edit_table(&open.session, ResultId(result.into()), schema, name)
            .await
            .map_err(|e| e.to_string())?;
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        let stored = stored
            .read()
            .map_err(|_| "result lock poisoned".to_string())?;
        target.check(&stored).map_err(|e| e.to_string())?;
        let change =
            spelaion_core::file_change(&stored, row as usize, column as usize, Path::new(&path))
                .map_err(|e| e.to_string())?;
        spelaion_core::edit_statements(&target, &table, &stored, &[change])
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The UI's answer to a tunnel dialog (unknown host, passphrase…).
#[command]
async fn answer_interaction(
    id: u32,
    accept: bool,
    secret: Option<String>,
    remember: bool,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .pending
        .answer(id, accept, secret.map(Secret::new), remember);
    Ok(())
}

/// The key file a hop's `identity_file` names, as the core reads it, in the personal layer or
/// the repository of the open folder `repository` (its root; `None`: the shown folder, ADR-075,
/// SDB-659) (ADR-090).
async fn hop_key(
    state: &AppState,
    personal: bool,
    repository: Option<&str>,
    identity_file: &str,
) -> CmdResult<Option<PathBuf>> {
    let config = state.folder_config(repository).await?;
    let source = if personal {
        Source::User
    } else {
        Source::Workspace
    };
    Ok(spelaion_config::hop_key_path(
        &config,
        source,
        identity_file,
    ))
}

/// Whether a passphrase is remembered for the key file a hop names (ADR-090): only whether,
/// never the passphrase.
#[command]
async fn key_passphrase_remembered(
    personal: bool,
    repository: Option<String>,
    identity_file: String,
    state: State<'_, AppState>,
) -> CmdResult<bool> {
    Ok(
        hop_key(&state, personal, repository.as_deref(), &identity_file)
            .await?
            .is_some_and(|key| spelaion_config::key_passphrase_remembered(&SystemBackend, &key)),
    )
}

/// Forgets the passphrase remembered for the key file a hop names (ADR-090): it is asked the
/// next time the key is used.
#[command]
async fn forget_key_passphrase(
    personal: bool,
    repository: Option<String>,
    identity_file: String,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    match hop_key(&state, personal, repository.as_deref(), &identity_file).await? {
        Some(key) => spelaion_config::forget_key_passphrase(&SystemBackend, &key),
        None => Ok(()),
    }
}

/// Window of rows as binary Arrow IPC (no JSON), with every cell already converted to the
/// text the engine's console shows (`Value`, verified by the type zoo): the UI does not
/// reimplement formats. Nulls stay null.
///
/// It is the only command outside `tauri-specta`, which does not type binary responses; its
/// TS wrapper is in `src/api.ts`.
///
/// Its error is a [`WindowErrorItem`] (SDB-367): the grid tells a freed result, which it shows
/// with Run again, from a window that could not be read.
#[tauri::command]
fn fetch_window(
    result: u32,
    start: u32,
    len: u32,
    state: State<'_, AppState>,
) -> Result<Response, WindowErrorItem> {
    let failed = |message: String| WindowErrorItem::Failed { message };
    let stored = state
        .results
        .stored(ResultId(result.into()))
        .map_err(WindowErrorItem::from)?;
    let stored = stored
        .read()
        .map_err(|_| failed("result lock poisoned".into()))?;
    // Each cell as the database prints it and, where the user's display settings show it
    // otherwise, as they show it (SDB-385): the core writes both.
    let display = state
        .display
        .read()
        .map_err(|_| failed("lock poisoned".into()))?
        .clone();
    let out = spelaion_core::window_ipc(&stored, start as usize, len as usize, &display)
        .map_err(|e| failed(e.to_string()))?;
    Ok(Response::new(out))
}

/// Handler for the commands that do not go through `tauri-specta` (only `fetch_window`).
fn raw_handler(invoke: tauri::ipc::Invoke<tauri::Wry>) -> bool {
    let handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool =
        tauri::generate_handler![fetch_window];
    handler(invoke)
}

fn specta_builder() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new()
        .commands(tauri_specta::collect_commands![
            diagram::read_diagram,
            diagram::diagram_layout,
            diagram::save_diagram_text,
            diagram::close_diagram,
            diagram::saved_diagrams,
            diagram::open_saved_diagram,
            diagram::save_diagram,
            diagram::rename_saved_diagram,
            diagram::delete_saved_diagram,
            schema_compare::schema_compare_support,
            schema_compare::compare_schemas,
            schema_compare::schema_compare_script,
            schema_compare::forget_schema_comparison,
            plans::explain_preflight,
            plans::plan_capabilities,
            plans::explain_query,
            plans::open_plan_file,
            plans::startup_plan_path,
            launch::take_launch_request,
            launch::recent_folders,
            launch::forget_recent_folder,
            plans::plan_page,
            plans::plan_statistics,
            plans::plan_raw_window,
            plans::plan_assistant_text,
            plans::release_plan,
            plans::export_plan,
            workspace_info,
            mcp::mcp_clients,
            mcp::mcp_server_state,
            mcp::mcp_plan_install,
            mcp::mcp_apply_install,
            mcp::mcp_settings,
            mcp::set_mcp_read_only,
            mcp::set_mcp_connection_read_only,
            mcp::set_mcp_output_format,
            mcp::mcp_access,
            mcp::audit_events,
            mcp::audit_tools,
            mcp::audit_folders,
            mcp::audit_refused_functions,
            mcp::audit_sessions,
            mcp::export_audit,
            mcp::clear_audit,
            approvals::pending_approvals,
            approvals::approval_state,
            approvals::answer_approval,
            approvals::announce_approval,
            approvals::mcp_approval_settings,
            approvals::set_mcp_approval_settings,
            import::import_preview,
            import::import_plan,
            import::run_import,
            table_copy::copy_targets,
            table_copy::copy_plan,
            table_copy::run_copy,
            jobs::cancel_job,
            jobs::work_cut_by_ending,
            backup::backup_preferences,
            backup::set_backup_preferences,
            backup::backup_tools,
            backup::preview_backup,
            backup::run_backup,
            backup::preview_restore,
            backup::run_restore,
            backup::preview_embedded_backup,
            backup::run_embedded_backup,
            backup::run_duckdb_import,
            backup::plan_sql_file,
            backup::run_sql_file,
            tasks::tasks,
            tasks::task_runs,
            tasks::task_run_log,
            tasks::save_task,
            tasks::edit_task,
            tasks::duplicate_task,
            tasks::delete_task,
            tasks::run_task,
            get_language,
            set_language,
            get_theme,
            set_theme,
            get_interface_size,
            set_interface_size,
            size_steps,
            get_update_check,
            set_update_check,
            get_explorer_preferences,
            set_explorer_preferences,
            get_editor_preferences,
            set_editor_preferences,
            editor_snippets,
            shortcut_overrides,
            set_shortcut_overrides,
            check_shortcut,
            save_editor_snippet,
            delete_editor_snippet,
            new_script_template,
            set_new_script_template,
            editor_snippet_limits,
            get_grid_preferences,
            set_grid_preferences,
            get_display_format,
            set_display_format,
            time_zones,
            get_map_preferences,
            set_map_preferences,
            tiles::map_tile,
            tiles::openstreetmap_tiles,
            tiles::open_tile_attribution,
            get_side_panel,
            set_side_panel,
            column_map,
            get_script_preferences,
            set_script_preferences,
            file_dialog::choose_path,
            clipboard_text::read_clipboard_text,
            files::open_sql_file,
            notebook::parse_notebook,
            notebook::notebook_text,
            notebook::notebook_markdown,
            notebook::new_notebook_cell_name,
            notebook::check_notebook_cell_name,
            notebook::expand_notebook_cell,
            notebook::run_notebook_cell,
            notebook::release_notebook_cell,
            notebook::export_notebook_html,
            files::save_sql_file,
            files::recent_files,
            files::forget_recent_file,
            recent_connections,
            forget_recent_connection,
            files::restore_tabs_for_workspace,
            files::save_tabs,
            files::discard_kept_tabs,
            files::folders_with_unread_tabs,
            files::flush_tabs,
            files::files_missing,
            files::get_reconnect_on_start,
            files::set_reconnect_on_start,
            notify_run_finished,
            update::update_check,
            update::update_install,
            update::update_answer,
            update::update_status,
            update::update_open_releases_page,
            plugins::plugins_overview,
            diagnostics::diagnostic_info,
            diagnostics::open_issue_page,
            docs_site::open_docs_page,
            plugins::plugins_refresh_catalogue,
            plugins::plugins_install,
            plugins::plugins_install_file,
            plugins::plugins_inspect_file,
            plugins::plugins_inspect_address,
            plugins::plugins_add_theirs,
            plugins::plugins_discard_theirs,
            plugins::plugins_trust_again,
            plugins::plugins_remove_theirs,
            plugins::plugins_remove,
            plugins::plugin_processes,
            plugins::plugin_restart,
            engine_catalog,
            keychain_state,
            list_tunnels,
            test_connection,
            add_connection,
            connection_editor_access,
            connection_draft,
            update_connection,
            delete_connection,
            change_connection_engine,
            duplicate_connection,
            connection_moves::move_connection,
            connection_moves::move_connection_folder,
            connection_moves::create_connection_folder,
            connection_moves::delete_connection_folder,
            copy_connection,
            paste_connection,
            get_connection_name_pattern,
            set_connection_name_pattern,
            preview_connection_name_pattern,
            suggest_connection_name,
            tunnel_draft,
            test_tunnel,
            add_tunnel,
            update_tunnel,
            delete_tunnel,
            copy_rows,
            export_file_name,
            export_defaults,
            set_export_defaults,
            copy_defaults,
            copy_special,
            copy_updates,
            copy_column_names,
            copy_column_in_list,
            find_in_result,
            find_matches,
            find_step,
            clear_find,
            selection_stats,
            cancel_selection_stats,
            group_result,
            cancel_grouping,
            filter_to_group,
            result_chart,
            cancel_chart,
            save_chart_image,
            column_stats,
            column_top_values,
            table_filters,
            record_table_filter,
            forget_table_filter,
            set_table_default_filter,
            list_columns,
            data_search_limits,
            data_search,
            add_table_condition,
            table_filter_condition,
            table_keys,
            referencing_keys,
            object_properties,
            table_partitions,
            object_dependencies,
            follow_key,
            row_references,
            export_result,
            export_rerun_check,
            export_query,
            export_table_data,
            export_tables,
            cell_value,
            view_cell,
            reveal_cell,
            save_cell_value,
            value_picker,
            pick_time,
            pick_choices,
            search_referenced,
            preview_load_value_file,
            load_value_file,
            sort_result,
            filter_result,
            filter_columns,
            row_values,
            table_sql,
            count_rows,
            table_page_sql,
            count_table_rows,
            table_order_by,
            qualified_names,
            browse_statement,
            object_actions,
            preview_object_change,
            apply_object_change,
            maintenance_kinds,
            maintenance_plan,
            duplicate_table_plan,
            principal_actions,
            preview_principal_change,
            apply_principal_change,
            principal_locked,
            privilege_scopes,
            principal_privileges,
            preview_privilege_change,
            apply_privilege_change,
            table_structure,
            preview_table_alteration,
            apply_table_alteration,
            preview_create_table,
            apply_create_table,
            editable_source,
            create_sql,
            new_schema_choices,
            preview_new_schema,
            apply_new_schema,
            new_index_sql,
            new_table_element_sql,
            search_objects,
            set_active_schema,
            active_schema,
            pending_edits,
            edit_pending,
            preview_table_edits,
            apply_table_edits,
            save_snippet,
            list_snippets,
            delete_snippet,
            statement_at,
            run_target,
            pick_statements,
            statements_from_cursor,
            statement_to_run,
            script_outline,
            suggested_functions,
            neighbour_statement,
            create_database,
            script_risks,
            script_params,
            bind_params,
            script_variables,
            substitute_variables,
            resolve_script,
            connection_variables,
            set_connection_variable,
            variable_is_valid,
            parse_connection_url,
            connection_import::scan_connections,
            connection_import::client_import_source,
            kube_contexts,
            kube_namespaces,
            kube_names,
            kube_ports,
            connection_import::import_connections,
            add_folder,
            close_folder,
            list_folders,
            trust_workspace,
            repository_programs,
            accept_change,
            set_user_vars,
            list_connection_types,
            save_connection_type,
            set_connection_type_waiver,
            delete_connection_type,
            tunnel_ports,
            network_profiles,
            set_tunnel_ports,
            user_masking,
            set_user_masking,
            settings_transfer::export_settings,
            settings_transfer::preview_settings_import,
            settings_transfer::import_settings,
            log_viewer::read_log,
            log_viewer::export_log,
            connection_transfer::export_personal_connections,
            connection_transfer::preview_connections_file,
            connection_transfer::import_connections_file,
            list_connections,
            list_history,
            library::history_page,
            library::history_databases,
            library::pin_history,
            library::export_history,
            library::snippet_page,
            library::snippet_folders,
            library::create_snippet_folder,
            library::move_snippet,
            set_history_enabled,
            connect,
            connect_from_session,
            explorer_databases::connection_databases,
            explorer_databases::connect_database,
            explorer_databases::change_tab_database,
            explorer_databases::remember_tab_database,
            explorer_databases::last_tab_database,
            disconnect,
            list_processes,
            control_process,
            list_locks,
            server_settings,
            dashboard::start_dashboard,
            dashboard::set_dashboard_visible,
            dashboard::stop_dashboard,
            table_stats,
            run_script,
            answer_script_error,
            query_page_supported,
            run_query_page,
            append_query_page,
            count_query_rows,
            transpose_rows,
            draft_tls_warning,
            connection_function_problems,
            connection_field_problems,
            connection_name_check,
            set_session_read_only,
            load_estimate,
            load_query_rows,
            table_rows_sql,
            last_table_page,
            cancel,
            release_result,
            release_results,
            pin_result,
            rename_result,
            current_database,
            list_databases,
            select_database,
            list_schemas,
            list_objects,
            describe_table,
            list_schema_objects,
            list_server_objects,
            get_explorer_filter,
            set_explorer_filter,
            list_bookmarks,
            add_bookmark,
            remove_bookmark,
            filter_explorer_name,
            object_definition,
            server_object_definition,
            relation_definition,
            procedure_call,
            table_templates,
            join_sql,
            query_key_table,
            table_editability,
            answer_interaction,
            key_passphrase_remembered,
            forget_key_passphrase,
            transaction_status,
            set_auto_commit,
            commit_transaction,
            rollback_transaction,
            sessions_to_confirm,
            quit_open_transactions,
            quit_asking,
            quit_cancelled,
            quit_app,
            windows::start_page,
            windows::window_listens,
            windows::show_closing_question,
            windows::open_connection_window,
            windows::open_results_window,
            windows::close_results_window,
            windows::close_window,
            windows::window_stays_open,
            windows::close_other_windows,
        ])
        .typ::<WindowErrorItem>()
        .events(tauri_specta::collect_events![
            InteractionRequest,
            InteractionClosed,
            SessionLost,
            TransactionChanged,
            IdleTransactionRolledBack,
            RunChanged,
            QuitRequested,
            plugins::PluginInstallChanged,
            plugins::PluginsChanged,
            preferences_sync::PreferencesChanged,
            RecentConnectionsChanged,
            connection_moves::ConnectionsMoved,
            launch::LaunchRequested,
            approvals::ApprovalsChanged,
            update_state::UpdateChanged,
            update::InstallRequested,
            windows::WindowCloseRequested,
            windows::ResultsWindowClosed
        ])
}

/// Generates `src/bindings.ts`. Run by `cargo run -p spelaion-desktop --features bindings --bin export-bindings`
/// and, in development, on every app start.
pub fn export_bindings(path: &std::path::Path) -> Result<(), String> {
    specta_builder()
        .export(
            specta_typescript::Typescript::default()
                .header("// @ts-nocheck\n// Generated by tauri-specta: do not edit by hand."),
            path,
        )
        .map_err(|e| e.to_string())
}

/// The main window, from `tauri.conf.json` (where `create` is false so it is built here).
///
/// On Linux, WebKitGTK refuses the page's clipboard API for text another program copied
/// unless the page may access the clipboard. The app reads the clipboard's text there through
/// `read_clipboard_text` (`clipboard_text.rs`: WebKitGTK's `readText()` misses text offered
/// only as X11's `UTF8_STRING`); with access on, `navigator.clipboard.readText()` still reads
/// only while handling a click or a key. The text stays untrusted input that the core checks
/// (ADR-030, ADR-038). WebView2 and WKWebView keep their own behaviour: on Windows this switch
/// would also grant every read without asking.
fn open_main_window(
    app: &tauri::App,
    interface_size: u16,
) -> Result<(), Box<dyn std::error::Error>> {
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == windows::MAIN)
        .ok_or("tauri.conf.json has no \"main\" window")?;
    build_window(app.handle(), config, interface_size)
}

/// Opens another window (SDB-30, ADR-083), registered as `label`: the main window's
/// configuration with its own label and title. It loads the same page, which asks the core
/// what it shows (`start_page`).
pub(crate) fn open_window(
    app: &AppHandle,
    label: &str,
    title: &str,
    interface_size: u16,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == windows::MAIN)
        .ok_or("tauri.conf.json has no \"main\" window")?
        .clone();
    config.label = label.to_owned();
    config.title = title.to_owned();
    config.x = None;
    config.y = None;
    build_window(app, &config, interface_size)
}

/// Builds a window from `config`: every window of the app is built here, so each one gets the
/// same webview switches (WebView2 refuses a second webview with other options over the same
/// data folder), the clipboard access on Linux, the smoke test's place, and the interface size.
fn build_window(
    app: &AppHandle,
    config: &tauri::utils::config::WindowConfig,
    interface_size: u16,
) -> Result<(), Box<dyn std::error::Error>> {
    let window = tauri::WebviewWindowBuilder::from_config(app, config)?;
    #[cfg(target_os = "linux")]
    let window = window.enable_clipboard_access();
    // The smoke test's WebView2 switches (its debugging port), only in a build with the `e2e`
    // feature and only from an allowlist; without the variable wry keeps its own
    // (`webview_args.rs`).
    #[cfg(feature = "e2e")]
    let window = match webview_args::from_env()? {
        Some(arguments) => window.additional_browser_args(&arguments),
        None => window,
    };
    let offscreen = std::env::var_os(OFFSCREEN_SWITCH).is_some();
    // Without the switch the builder keeps the configuration's visibility and focus.
    let window = if offscreen {
        window.visible(false).focused(false).focusable(false)
    } else {
        window
    }
    .build()?;
    // The saved interface size (SDB-389) applies before the page shows, so it never opens at
    // the normal size first.
    if interface_size != spelaion_core::DEFAULT_INTERFACE_SIZE {
        window.set_zoom(interface_scale(interface_size))?;
    }
    if offscreen {
        move_offscreen(&window)?;
        window.show()?;
    }
    Ok(())
}

/// The Windows smoke test (`e2e/smoke.mjs`) sets this so its app stays out of reach of the
/// user's real mouse and keyboard while they use the computer (SDB-274): the main window is
/// built hidden, moved left of every monitor at its usual size, and only then shown; it can
/// never be activated, so it never takes the foreground. The test drives the page over
/// WebView2's debugging port, which needs neither. Without it nothing changes.
pub(crate) const OFFSCREEN_SWITCH: &str = "SPELAION_E2E_OFFSCREEN";

/// Moves `window` entirely left of every monitor, keeping its size.
///
/// It is moved once built, while still hidden: the window system ignores a starting position
/// outside every monitor and would open the window at its default place instead.
fn move_offscreen(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    let left = window
        .available_monitors()?
        .iter()
        .map(|m| m.position().x)
        .min()
        .unwrap_or(0);
    let top = window
        .available_monitors()?
        .iter()
        .map(|m| m.position().y)
        .min()
        .unwrap_or(0);
    let width = i32::try_from(window.outer_size()?.width).unwrap_or(i32::MAX / 2);
    window.set_position(tauri::PhysicalPosition::new(
        left.saturating_sub(width).saturating_sub(200),
        top,
    ))
}

/// Opens the local store, asking the user what to do while it cannot be opened (SDB-283): quit,
/// or start with a new store, the old file moved aside and never deleted.
fn open_history(user_dir: &Path, log: &AppLog) -> QueryHistory {
    let path = spelaion_config::state_db(user_dir);
    loop {
        let error = match QueryHistory::open(path.clone()) {
            Ok(history) => return history,
            Err(error) => error,
        };
        let failure = StartupFailure::store(path.clone(), &error);
        match startup::ask(&failure, log) {
            StartupAction::StartOver => match start_over(&failure, std::time::SystemTime::now()) {
                Ok(moved) => startup::note(
                    log,
                    LogLevel::Info,
                    &format!(
                        "moved the local store to {}; starting with a new one",
                        moved.display()
                    ),
                ),
                Err(e) => {
                    startup::fail(log, &format!("Could not start with a new local store: {e}"))
                }
            },
            StartupAction::Quit | StartupAction::OpenFolder => std::process::exit(1),
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // A smoke build keeps its passwords in the smoke's own file, never the user's keychain
    // (SDB-538): chosen before anything reads a keychain, and only with the `e2e` feature.
    #[cfg(feature = "e2e")]
    if let Err(e) = e2e_keychain::from_env() {
        eprintln!("{e}");
        std::process::exit(1);
    }
    let builder = specta_builder();
    #[cfg(debug_assertions)]
    if let Err(e) =
        export_bindings(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../src/bindings.ts"))
    {
        eprintln!("could not generate the TS types: {e}");
    }

    // Nothing on the way to the window panics: what stops the start is shown in a native dialog
    // and written to the log (SDB-283); what does not is only logged.
    // SPELAION_USER_DIR allows another personal directory (tests, profiles), as in the CLI.
    let mut copy_failed = None;
    let user_dir = match std::env::var_os("SPELAION_USER_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => {
            let Some(dir) = default_user_dir() else {
                startup::ask(&StartupFailure::NoUserDir, &AppLog::without_user_dir());
                std::process::exit(1);
            };
            // First start after the rename (ADR-023): the old personal folder is copied,
            // never moved, so nothing is lost if this version is uninstalled. Before anything
            // is written to the new folder (the log included): an existing one is not copied to.
            if let Some(old) = spelaion_config::legacy_user_dir()
                && let Err(e) = spelaion_config::migrate_user_dir(&old, &dir)
            {
                copy_failed = Some(format!(
                    "could not copy the old personal folder {}: {e}",
                    old.display()
                ));
            }
            dir
        }
    };
    let log = AppLog::in_user_dir(&user_dir);
    // From here on, where any panic happens goes to the log (SDB-163), and so does a plugin
    // that fails to start or dies (SDB-537).
    panics::install(log.clone());
    spelaion_core::plugins::log_plugin_events(log.clone());
    if let Some(message) = copy_failed {
        startup::note(&log, LogLevel::Warning, &message);
    }
    // Query history and audit live there: other local users must not read them.
    if let Err(e) = spelaion_config::ensure_private_dir(&user_dir) {
        startup::note(
            &log,
            LogLevel::Warning,
            &format!("could not make the personal folder private: {e}"),
        );
    }
    // What the command line asks for (SDB-397), read by the core: a folder, `.sql` files, a
    // connection to select, a plan. A launch while this personal folder's app is open hands
    // its arguments to that window and ends here.
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let cwd = std::env::current_dir().unwrap_or_else(|_| user_dir.clone());
    let instance = match spelaion_core::instance::claim(&user_dir, &arguments, &cwd) {
        spelaion_core::instance::Claim::HandedOver => std::process::exit(0),
        spelaion_core::instance::Claim::First(server) => Some(server),
        spelaion_core::instance::Claim::Alone(why) => {
            startup::note(
                &log,
                LogLevel::Info,
                &format!("a second launch will open another window: {why}"),
            );
            None
        }
    };
    let launch_request = spelaion_core::launch::parse(&arguments, &cwd);
    let startup_plan = launch_request
        .plan
        .as_ref()
        .map(|plan| plan.display().to_string());
    // Initial folders: the ones open when the app last ran (ADR-075), each trusted or not as it
    // was, and the command line's added to them (it closes nothing, so nothing is asked); it is
    // the one shown.
    let mut initial = open_folders::remembered(&user_dir);
    if let Some(folder) = &launch_request.folder {
        initial.push(folder.clone());
    }
    let folders = open_folders::OpenFolders::open(&user_dir, &initial);
    let workspace = folders.folders().last().map(|folder| folder.path.clone());
    // The folder is open already and the plan has its own way: the rest goes to the page.
    let launch_slot = {
        let mut item = launch::LaunchRequestItem::from(&launch_request);
        item.folder = None;
        item.plan = None;
        launch::LaunchSlot {
            request: (item.connection.is_some()
                || !item.files.is_empty()
                || !item.refused.is_empty())
            .then_some(item),
            taken: false,
        }
    };
    let history = open_history(&user_dir, &log);
    // The folder opened at start is the most recent one (SDB-397).
    if let Some(folder) = &workspace {
        let _ =
            tauri::async_runtime::block_on(history.add_recent_folder(folder.display().to_string()));
    }
    // Its writer runs on Tauri's runtime, which `block_on` starts here.
    let tabs = tauri::async_runtime::block_on(async { TabKeeper::spawn(history.clone()) });
    // The plugins installed from the Plugins page, under the last catalogue accepted (ADR-055).
    let engines = plugins::engines_for(&user_dir);
    let results = Arc::new(ResultStore::new());
    // The display settings as they were saved; what can no longer be used is its default.
    let display = tauri::async_runtime::block_on(history.display_format())
        .ok()
        .and_then(|format| format.compile().ok())
        .unwrap_or_default();
    // The interface size the window opens at (SDB-389); one that cannot be read is the
    // normal size.
    let interface_size = tauri::async_runtime::block_on(history.interface_size())
        .unwrap_or(spelaion_core::DEFAULT_INTERFACE_SIZE);
    let tile_cache = Arc::new(tiles::cache(&user_dir));
    let approvals = spelaion_core::approval::Approvals::new();
    let state = AppState {
        log: log.clone(),
        user_dir,
        folders: RwLock::new(folders),
        folder: app_lifecycle::Folder::default(),
        engines: std::sync::RwLock::new(engines),
        plugins: plugins::PluginOps::default(),
        tunnels: Arc::new(TunnelPool::new()),
        result_tabs: Arc::new(spelaion_core::ResultTabs::new(results.clone())),
        display: std::sync::RwLock::new(Arc::new(display)),
        results,
        plans: Arc::new(spelaion_core::plan::PlanStore::new()),
        startup_plan: std::sync::Mutex::new(startup_plan),
        launch: std::sync::Mutex::new(launch_slot),
        sessions: Mutex::new(HashMap::new()),
        moves: connection_moves::MoveLog::default(),
        history,
        tabs,
        window_tabs: spelaion_core::WindowTabs::default(),
        pending: Pending::default(),
        quit: app_lifecycle::Quit::default(),
        jobs: jobs::Jobs::new(),
        diagrams: std::sync::Mutex::new(HashMap::new()),
        tiles: tile_cache,
        comparisons: std::sync::Mutex::new(HashMap::new()),
        dashboards: dashboard::Dashboards::default(),
        windows: windows::Windows::new(),
        approvals: approvals.clone(),
    };

    let typed = builder.invoke_handler();
    let setup_log = log.clone();
    let app_builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let app_builder = app_builder
        .menu(mac_menu::menu)
        .on_menu_event(|app, event| mac_menu::on_event(app, &event));
    let built = app_builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(state)
        .manage(update::PendingUpdate::default())
        .manage(update::InstallQuestion::default())
        .invoke_handler(move |invoke| {
            panics::catch_sync(invoke, |invoke| match invoke.message.command() {
                "fetch_window" => raw_handler(invoke),
                _ => typed(invoke),
            })
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => on_close_requested(window, api),
            tauri::WindowEvent::Destroyed => on_window_destroyed(window),
            _ => {}
        })
        .setup(move |app| {
            builder.mount_events(app);
            // The window and its webview (WebView2 on Windows, WebKitGTK on Linux) open here:
            // when they cannot, there is no page to tell it in. An error returned from `setup`
            // would only be Tauri's panic.
            // Later launches of this personal folder's app hand their arguments to this one.
            // Agents' writes that wait for the person arrive on the same port (ADR-071).
            approvals::forward(&approvals, app.handle().clone());
            // Before the window: from here on, an update of another copy would close this one.
            app.manage(update::ThisCopy::new(app.handle(), &setup_log));
            if let Some(server) = instance {
                launch::serve(server, approvals.clone(), app.handle().clone());
            }
            if let Err(e) = open_main_window(app, interface_size) {
                startup::ask(&StartupFailure::window(&e), &setup_log);
                std::process::exit(1);
            }
            // Where each session of the log starts, with what was running (SDB-31).
            let _ = setup_log.append(
                LogLevel::Info,
                &format!(
                    "SpelaionDB {} started on {} {}",
                    app.package_info().version,
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
            );
            Ok(())
        })
        .build(tauri::generate_context!());
    let app = match built {
        Ok(app) => app,
        Err(e) => {
            startup::ask(&StartupFailure::window(&e), &log);
            std::process::exit(1);
        }
    };
    app.run(|app, event| {
        // Files opened from Finder (SDB-397): macOS sends them as an event, not as arguments.
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Opened { urls } = &event {
            launch::opened(app, urls);
        }
        // Tauri exits without dropping the state: stop the vendors' tools and the plugins that
        // run (SDB-830) and close every tunnel first, or a `pg_dump`, a plugin busy with a
        // statement, a `kubectl port-forward` (ADR-015), a hop's command, a secret's command or
        // what they started would outlive the app.
        if let tauri::RunEvent::Exit = event {
            let state = app.state::<AppState>();
            // The open tabs the core already has are written now, not in a second
            // (ADR-036).
            let tabs = state.tabs.clone();
            update::keep_before_end(tabs.flush());
            let tunnels = state.tunnels.clone();
            tauri::async_runtime::block_on(futures_util::future::join4(
                spelaion_core::backup::stop_running_tools(),
                spelaion_core::plugins::stop_all(),
                tunnels.close_all(),
                spelaion_ssh::ProcessTree::end_waited(),
            ));
        }
    });
}

#[cfg(test)]
mod connection_identity_tests {
    use super::*;

    /// Two repositories that both have a connection `orders`, and the personal layer.
    fn two_folders(name: &str) -> (Arc<Config>, Arc<Config>, PathBuf) {
        let base = std::env::temp_dir().join(format!("spelaion-two-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let user = base.join("user");
        for (dir, file, database) in [
            (base.join("a/.spelaion/connections"), "orders.toml", "a.db"),
            (base.join("b/.spelaion/connections"), "orders.toml", "b.db"),
            (user.join("connections"), "local.toml", "local.db"),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(file),
                format!("schema_version = 1\nengine = \"sqlite\"\ndatabase = '{database}'\n"),
            )
            .unwrap();
        }
        let a = Arc::new(load(Some(&base.join("a")), &user));
        let b = Arc::new(load(Some(&base.join("b")), &user));
        (a, b, base)
    }

    /// ADR-075 (SDB-502): with two folders open that both have `orders`, each identity reaches
    /// its own folder's connection, a folder that is not open is refused, and the explorer lists
    /// both `orders` (each with its folder) and the personal connection once.
    #[test]
    fn two_folders_with_the_same_id_each_reach_their_own_connection() {
        let (a, b, base) = two_folders("same-id");
        let open = vec![a.clone(), b.clone()];
        let root = |config: &Config| spelaion_config::repository_scope(config);
        for config in [&a, &b] {
            let found = open_folder_config(&open, &root(config)).unwrap();
            assert!(Arc::ptr_eq(&found, config));
            let id = connection_in(&found, &key(Some(&root(config)), "orders")).unwrap();
            // Its own file: its own database.
            let file = &found.connection(&id).unwrap().file_path;
            assert!(
                file.starts_with(config.workspace_root.as_ref().unwrap()),
                "{}",
                file.display()
            );
        }
        let refused = open_folder_config(&open[..1], &root(&b)).unwrap_err();
        assert!(refused.contains("is not open"), "{refused}");

        let listed = listed_connections(&open, &a);
        let ids: Vec<(String, String)> = listed
            .iter()
            .map(|(config, entry)| (root(config), entry.id.to_string()))
            .filter(|(_, id)| id == "orders")
            .collect();
        assert_eq!(
            ids,
            [(root(&a), "orders".into()), (root(&b), "orders".into())]
        );
        let personal = listed
            .iter()
            .filter(|(_, e)| e.id.source == Source::User)
            .count();
        assert_eq!(personal, 1, "the personal connection once");
        // One folder open: what it lists is today's list.
        assert_eq!(
            listed_connections(&open[..1], &a).len(),
            a.connections.len()
        );
        let _ = std::fs::remove_dir_all(base);
    }

    /// SDB-846: with two folders open that both have `orders`, on the same server and user, a
    /// session made from one's is on that one's database whichever folder is shown, and the
    /// password typed for it never goes to the other's; with its folder closed, it is refused.
    #[test]
    fn a_session_made_from_another_stays_on_its_folders_connection() {
        let base = std::env::temp_dir().join(format!("spelaion-from-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let user = base.join("user");
        std::fs::create_dir_all(&user).unwrap();
        let write = |folder: &str, database: &str| {
            let dir = base.join(folder).join(".spelaion/connections");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("orders.toml"),
                format!(
                    "schema_version = 1\nengine = \"postgres\"\nhost = \"db.internal\"\nuser = \"app\"\ndatabase = \"{database}\"\npassword = {{ secret = \"prompt\" }}\n"
                ),
            )
            .unwrap();
        };
        write("a", "orders_a");
        write("b", "orders_b");
        let read = |folder: &str| Arc::new(load(Some(&base.join(folder)), &user));
        let (a, b) = (read("a"), read("b"));
        let mut trust = TrustStore::load(&user).unwrap();
        trust.trust(&a).unwrap();
        trust.trust(&b).unwrap();
        let backend = NoSecrets;
        let id = ConnectionId::parse("orders");
        // A session of `config`'s `orders`, with a typed password, as `connect` keeps it.
        let session =
            |config: &Arc<Config>, open: &[Arc<Config>], trust: &TrustStore| SourceParts {
                resolved: Resolver::new(config, trust, &backend)
                    .with_open_folders(&config_refs(open))
                    .resolve(&id)
                    .unwrap(),
                typed: Some(Secret::new("typed for this one")),
                folder: spelaion_config::ConnectionKey::of(config, &id)
                    .folder()
                    .map(Path::to_path_buf),
                definition: definition_now(config, open, trust, &id),
                other_database: false,
            };
        let both = [a.clone(), b.clone()];
        for (own, database) in [(&a, "orders_a"), (&b, "orders_b")] {
            for shown in [&a, &b] {
                let made = from_source(session(own, &both, &trust), &both, shown, &trust, &backend)
                    .unwrap()
                    .expect("nothing to ask");
                assert_eq!(made.resolved.params.database, database);
                assert!(made.password.is_some(), "nothing is asked again");
            }
        }

        // Edited since: its own saved file, still never the other folder's.
        let before = session(&a, &both, &trust);
        write("a", "orders_a2");
        let a = read("a");
        trust.trust(&a).unwrap();
        let both = [a.clone(), b.clone()];
        let made = from_source(before, &both, &b, &trust, &backend)
            .unwrap()
            .expect("the same login");
        assert_eq!(made.resolved.params.database, "orders_a2");
        assert!(made.password.is_some());

        // Its folder closed: refused, though the other has an `orders`.
        let refused = from_source(session(&a, &both, &trust), &both[1..], &b, &trust, &backend)
            .err()
            .expect("never opened from another folder");
        assert!(refused.contains("not open any more"), "{refused}");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A repository with a connection `orders`, and a personal `local` beside it.
    fn folders(name: &str) -> (PathBuf, PathBuf) {
        let base =
            std::env::temp_dir().join(format!("spelaion-identity-{name}-{}", std::process::id()));
        let repo = base.join("repo");
        let user = base.join("user");
        for (dir, file) in [
            (repo.join(".spelaion/connections"), "orders.toml"),
            (user.join("connections"), "local.toml"),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(file),
                "schema_version = 1\nname = \"N\"\nengine = \"sqlite\"\ndatabase = 'n.db'\n",
            )
            .unwrap();
        }
        (repo, user)
    }

    fn key(folder: Option<&str>, id: &str) -> ConnectionKeyItem {
        ConnectionKeyItem {
            folder: folder.map(str::to_owned),
            id: id.to_owned(),
        }
    }

    /// ADR-075 (SDB-495): a command takes a connection by its folder and its id, and a pair
    /// that names another folder, or no connection, is refused.
    #[test]
    fn a_command_takes_a_connection_by_its_folder_and_its_id() {
        let (repo, user) = folders("commands");
        let config = load(Some(&repo), &user);
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let root = std::fs::canonicalize(&repo).unwrap().display().to_string();
        let orders = connection_in(&config, &key(Some(&root), "orders")).unwrap();
        assert_eq!(orders.to_string(), "orders");
        let local = connection_in(&config, &key(None, "~/local")).unwrap();
        assert_eq!(local.to_string(), "~/local");
        // The same id in another folder, a repository connection without its folder, and a
        // personal one given a folder are not this connection.
        for wrong in [
            key(Some("/elsewhere/service-b"), "orders"),
            key(None, "orders"),
            key(Some(&root), "~/local"),
        ] {
            let error = connection_in(&config, &wrong).unwrap_err();
            assert!(error.contains("another folder"), "{error}");
        }
        assert!(
            connection_in(&config, &key(Some(&root), "missing"))
                .unwrap_err()
                .contains("unknown connection")
        );
        let _ = std::fs::remove_dir_all(repo.parent().unwrap());
    }

    /// Two repositories, `a` with a network profile `only-a` and a type `staging_a`, `b` with a
    /// profile `only-b`, and a personal profile `mine`.
    fn form_folders(name: &str) -> (Arc<Config>, Arc<Config>, PathBuf) {
        let base =
            std::env::temp_dir().join(format!("spelaion-form-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let hop = |host: &str| {
            format!(
                "schema_version = 1\n\n[[hops]]\nhost = \"{host}\"\nuser = \"ops\"\nauth = [\"agent\"]\n"
            )
        };
        for (file, content) in [
            ("a/.spelaion/tunnels/only-a.toml", hop("a.internal")),
            ("b/.spelaion/tunnels/only-b.toml", hop("b.internal")),
            ("user/tunnels/mine.toml", hop("mine.internal")),
            (
                "a/.spelaion/connection-types.toml",
                "schema_version = 1\n\n[types.staging_a]\nname = \"Staging A\"\nconfirm_execution = true\n".into(),
            ),
        ] {
            let path = base.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let user = base.join("user");
        let a = Arc::new(load(Some(&base.join("a")), &user));
        let b = Arc::new(load(Some(&base.join("b")), &user));
        assert!(a.problems.is_empty(), "{:?}", a.problems);
        assert!(b.problems.is_empty(), "{:?}", b.problems);
        (a, b, base)
    }

    /// SDB-851: a bookmark or a saved diagram is of the folder it was kept with, whichever is
    /// shown, though both folders have a connection of its id; and a personal one of none.
    #[test]
    fn what_was_kept_with_a_folder_finds_that_folders_connection() {
        let (_, _, base) = form_folders("kept");
        let user = base.join("user");
        for (file, name) in [
            ("a/.spelaion/connections/notes.toml", "Notes of a"),
            ("b/.spelaion/connections/notes.toml", "Notes of b"),
            ("a/.spelaion/connections/only-a.toml", "Only a"),
            ("user/connections/mine.toml", "Mine"),
        ] {
            let path = base.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let text = format!(
                "schema_version = 1\nname = \"{name}\"\nengine = \"sqlite\"\ndatabase = \"n.db\"\n"
            );
            std::fs::write(path, text).unwrap();
        }
        let a = Arc::new(load(Some(&base.join("a")), &user));
        let b = Arc::new(load(Some(&base.join("b")), &user));
        let root = |config: &Config| spelaion_config::repository_scope(config);
        let id = |config: &Config, name: &str| {
            let entry = config
                .connections
                .iter()
                .find(|c| c.file.name.as_deref() == Some(name));
            entry.expect(name).id.to_string()
        };
        let (notes, only_a, mine) = (id(&a, "Notes of a"), id(&a, "Only a"), id(&a, "Mine"));
        assert_eq!(notes, id(&b, "Notes of b"));

        // `b` is shown.
        let open = [a.clone(), b.clone()];
        let folder = |scope: &str, id: &str| {
            kept_connection(&open, &b, scope, id).map(|key| key.store_scope())
        };
        assert_eq!(folder(&root(&a), &notes), Some(root(&a)));
        assert_eq!(folder(&root(&b), &notes), Some(root(&b)));
        assert_eq!(folder(&root(&a), &only_a), Some(root(&a)));
        assert_eq!(folder(&root(&b), &only_a), None);
        assert_eq!(folder("", &mine), Some(String::new()));
        assert_eq!(folder(&root(&a), &mine), None, "kept under another scope");
        assert_eq!(folder("", &notes), None);
        // Closed, its things are kept and not shown.
        assert!(kept_connection(std::slice::from_ref(&b), &b, &root(&a), &notes).is_none());
        assert!(kept_connection(&[], &b, "", &mine).is_some());
        let _ = std::fs::remove_dir_all(base);
    }

    /// SDB-851: a question is turned off on the type as the connection's own folder has it. A team
    /// of another open folder does not refuse it, and its own team does, whichever is shown.
    #[test]
    fn the_type_of_a_session_is_its_own_folders() {
        let (a, b, base) = form_folders("waiver");
        let mut trust = TrustStore::load(&base.join("user")).unwrap();
        trust.trust(&a).unwrap();
        trust.trust(&b).unwrap();
        let open = [a.clone(), b.clone()];
        let root = |config: &Config| {
            spelaion_config::canonical_folder(config.workspace_root.as_deref().unwrap())
        };
        for shown in [&a, &b] {
            let of =
                |folder: Option<&Path>| session_type(&open, shown, folder, &trust, "staging_a");
            assert!(!of(Some(&root(&a))).unwrap().waivable());
            assert!(of(Some(&root(&b))).is_err(), "b has no such type");
            assert!(
                !of(None).unwrap().waivable(),
                "a personal one reads every folder"
            );
        }
        // The personal type of that id is the user's own on `b`, though `a`'s team defines it.
        std::fs::write(
            base.join("user/connection-types.toml"),
            "schema_version = 1\n\n[types.staging_a]\nconfirm_data_changes = true\n",
        )
        .unwrap();
        let user = base.join("user");
        let a = Arc::new(load(Some(&base.join("a")), &user));
        let b = Arc::new(load(Some(&base.join("b")), &user));
        let open = [a.clone(), b.clone()];
        let of = |config: &Config| {
            session_type(&open, &a, Some(&root(config)), &trust, "staging_a").unwrap()
        };
        assert!(of(&b).waivable());
        assert!(!of(&a).waivable());
        let _ = std::fs::remove_dir_all(base);
    }

    /// SDB-851: a connection opened as Production and given another type since still asks as
    /// Production, and a yes to "don't ask again" on the new one turns nothing off on Production.
    #[test]
    fn a_question_is_turned_off_only_on_the_type_the_dialog_named() {
        let (_, b, base) = form_folders("named");
        let trust = TrustStore::load(&base.join("user")).unwrap();
        let types = spelaion_config::ConnectionTypes::load(&b, &trust);
        let opened = types.get("prod").unwrap();
        assert!(named_as_opened(opened, "prod").is_ok());
        let refused = named_as_opened(opened, "staging").unwrap_err();
        assert!(refused.contains(&opened.name), "{refused}");
        let _ = std::fs::remove_dir_all(base);
    }

    /// SDB-851: a new connection's Kubernetes tab reads the folder chosen in "Save in", and a
    /// personal one's the folder its profile comes from.
    #[test]
    fn a_new_connections_kubernetes_tab_reads_the_folder_it_goes_into() {
        let (a, b, base) = form_folders("kube");
        let open = [a.clone(), b.clone()];
        let root = |config: &Config| spelaion_config::repository_scope(config);
        let of = |personal, repository: Option<&str>, profile| {
            new_kube_config(&open, &b, personal, repository, profile).map(|config| root(&config))
        };
        assert_eq!(of(false, Some(&root(&a)), None).unwrap(), root(&a));
        assert_eq!(
            of(false, Some(&root(&a)), Some("only-b")).unwrap(),
            root(&a)
        );
        assert_eq!(of(false, None, None).unwrap(), root(&b), "the shown one");
        assert!(of(false, Some("not open"), None).is_err());
        assert_eq!(of(true, None, Some("only-a")).unwrap(), root(&a));
        assert_eq!(of(true, None, Some("mine")).unwrap(), root(&b));
        assert_eq!(of(true, None, None).unwrap(), root(&b));
        let _ = std::fs::remove_dir_all(base);
    }

    /// SDB-851: an agent's request shows its type's badge as the folder of its server has it, and
    /// none when that folder is not open here.
    #[test]
    fn the_badge_of_a_request_is_never_another_folders() {
        let (a, b, base) = form_folders("badge");
        let mut trust = TrustStore::load(&base.join("user")).unwrap();
        trust.trust(&a).unwrap();
        trust.trust(&b).unwrap();
        let path = |config: &Config| {
            let root = config.workspace_root.as_deref().unwrap();
            root.display().to_string()
        };
        let badge = |open: &[Arc<Config>], shown: &Config, workspace: Option<&str>, name: &str| {
            approvals::type_badge(open, shown, Some(&trust), workspace, name).map(|kind| kind.id)
        };
        let both = [a.clone(), b.clone()];
        let only_a = std::slice::from_ref(&a);
        let staging = Some("staging_a".to_string());
        assert_eq!(badge(&both, &b, Some(&path(&a)), "Staging A"), staging);
        assert_eq!(badge(&both, &a, Some(&path(&b)), "Staging A"), None);
        // `b`'s server, with only `a` open; and a server that runs for no folder.
        assert_eq!(badge(only_a, &a, Some(&path(&b)), "Staging A"), None);
        assert_eq!(badge(only_a, &a, Some(&path(&b)), "prod"), None);
        assert_eq!(badge(only_a, &a, None, "Staging A"), None);
        assert_eq!(badge(only_a, &a, None, "prod"), Some("prod".into()));
        let _ = std::fs::remove_dir_all(base);
    }

    /// A new repository connection through the network profile `tunnel`.
    fn draft_through(tunnel: &str) -> ConnectionDraft {
        ConnectionDraft {
            source: Source::Workspace,
            folder: String::new(),
            name: "Orders".into(),
            description: String::new(),
            tags: Vec::new(),
            engine: spelaion_config::Engine::Postgres,
            env: String::new(),
            host: "db.internal".into(),
            port: Some(5432),
            database: "orders".into(),
            engine_kind: None,
            external_engine: None,
            file_folder: false,
            pooler: None,
            cleartext_password: false,
            databases: Vec::new(),
            all_databases: false,
            user: "app".into(),
            password: spelaion_config::PasswordChoice::Prompt,
            tls_mode: spelaion_config::TlsModeConfig::Disable,
            tls_ca: String::new(),
            tls_cert: String::new(),
            tls_key: String::new(),
            tunnel: tunnel.into(),
            local_port: None,
            sqlite3: String::new(),
            kubernetes: None,
            read_only: false,
            keepalive: None,
            connect_timeout: None,
            statement_timeout: None,
            mcp_exposed: false,
            mcp_writes: spelaion_config::WritePolicy::Deny,
            mcp_functions: Vec::new(),
            session: Default::default(),
            masking: Default::default(),
        }
    }

    /// ADR-075 point 4 (SDB-529): with two folders open, the connection form reads the folder
    /// chosen in "Save in", not the shown one: its network profiles (with the personal ones),
    /// its types only once it is trusted, and its test resolves in that folder, asking to
    /// trust that folder first. Nothing of the other folder is offered or reached.
    #[test]
    fn the_connection_form_reads_the_folder_chosen_in_save_in() {
        let (a, b, base) = form_folders("save-in");
        let open = vec![a.clone(), b.clone()];
        let root = |config: &Config| spelaion_config::repository_scope(config);
        // `b` is shown (opened last); the form chose `a`.
        let chosen = form_config(&open, &b, Some(&root(&a))).unwrap();
        assert!(Arc::ptr_eq(&chosen, &a));
        assert!(Arc::ptr_eq(&form_config(&open, &b, None).unwrap(), &b));
        assert!(
            form_config(&open[1..], &b, Some(&root(&a)))
                .unwrap_err()
                .contains("is not open")
        );

        let names = |config: &Config| {
            let mut names: Vec<String> = tunnel_items(config).into_iter().map(|t| t.name).collect();
            names.sort();
            names
        };
        assert_eq!(names(&chosen), ["mine", "only-a"]);
        assert_eq!(names(&b), ["mine", "only-b"]);

        // The folder's own type only from a trusted folder; never another folder's.
        let has_type = |config: &Config, trust: &TrustStore| {
            connection_type_items(config, trust)
                .iter()
                .any(|t| t.id == "staging_a")
        };
        let mut trust = TrustStore::load(&base.join("user")).unwrap();
        assert!(
            !has_type(&chosen, &trust),
            "an untrusted folder's types are not offered"
        );
        assert!(!has_type(&b, &trust));

        // The test: in the chosen folder, which must be trusted first; the shown folder has no
        // such profile.
        let refs = config_refs(&open);
        let draft = draft_through("only-a");
        match resolve_form_draft(&chosen, &refs, &trust, None, &draft) {
            Err(spelaion_config::ResolveError::Untrusted { root: asked }) => {
                assert_eq!(
                    std::fs::canonicalize(asked).unwrap(),
                    std::fs::canonicalize(base.join("a")).unwrap(),
                    "the trust asked for is the chosen folder's"
                );
            }
            other => panic!("expected the chosen folder to need trust, got {other:?}"),
        }
        trust.trust(&a).unwrap();
        trust.trust(&b).unwrap();
        assert!(has_type(&chosen, &trust));
        assert!(!has_type(&b, &trust));
        let resolved = resolve_form_draft(&chosen, &refs, &trust, None, &draft).unwrap();
        let tunnel = resolved.tunnel.expect("through only-a");
        assert_eq!(tunnel.name, "only-a");
        assert_eq!(tunnel.hops[0].host, "a.internal");
        assert!(
            resolve_form_draft(&b, &refs, &trust, None, &draft).is_err(),
            "the shown folder has no only-a"
        );
        assert!(
            resolve_form_draft(&chosen, &refs, &trust, None, &draft_through("only-b")).is_err(),
            "another folder's profile is never reached"
        );
        let _ = std::fs::remove_dir_all(base);
    }

    /// A secret backend with nothing in it: the profiles here authenticate with the agent, so
    /// nothing is read or stored, and the real keychain is never touched.
    struct NoSecrets;

    impl spelaion_config::SecretBackend for NoSecrets {
        fn keychain_get(&self, _: &str) -> Result<Option<String>, String> {
            Ok(None)
        }
        fn keychain_set(&self, _: &str, _: &str) -> Result<(), String> {
            Err("no keychain in this test".into())
        }
        fn keychain_delete(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn env(&self, _: &str) -> Option<String> {
            None
        }
        fn run(&self, _: &str, _: &[&str]) -> Result<String, spelaion_config::CommandError> {
            panic!("nothing runs in this test")
        }
        fn run_shell(&self, _: &str) -> Result<String, spelaion_config::CommandError> {
            panic!("nothing runs in this test")
        }
    }

    /// ADR-075, SDB-659: with two folders open, a folder's network profile is read, tested,
    /// written and deleted in that folder's configuration (the editor commands' `repository`,
    /// `folder_config`), not the shown folder's, and with that folder's trust: its test asks to
    /// trust that folder, and an edit is pinned there only once it is trusted. Settings →
    /// Network lists every open folder's profiles, each naming its folder, and the personal ones
    /// once; a personal connection's pickers offer what connecting would use with every folder.
    #[test]
    fn another_open_folders_profiles_are_edited_in_that_folder() {
        let (a, b, base) = form_folders("other-profile");
        let user = base.join("user");
        let open = vec![a.clone(), b.clone()];
        let root = |config: &Config| spelaion_config::repository_scope(config);

        // Settings → Network: each folder's own, with its folder, then the personal one once.
        let listed: Vec<(String, Option<String>)> = network_profile_items(&open, &b)
            .into_iter()
            .map(|p| (p.name, p.repository))
            .collect();
        assert_eq!(
            listed,
            [
                ("only-a".to_string(), Some(root(&a))),
                ("only-b".to_string(), Some(root(&b))),
                ("mine".to_string(), None),
            ]
        );

        // A personal connection's pickers: every folder's profile and type, as resolving reads.
        let mut offered: Vec<(String, Option<String>)> =
            personal_tunnel_items(&b, &config_refs(&open))
                .into_iter()
                .map(|t| (t.name, t.repository))
                .collect();
        offered.sort();
        assert_eq!(
            offered,
            [
                ("mine".to_string(), None),
                ("only-a".to_string(), Some(root(&a))),
                ("only-b".to_string(), Some(root(&b))),
            ]
        );
        let mut trust = TrustStore::load(&user).unwrap();

        // `b` is shown; the editor names `a`'s profile.
        let chosen = form_config(&open, &b, Some(&root(&a))).unwrap();
        assert!(!b.tunnels.iter().any(|t| t.name == "only-a"));
        let entry = chosen
            .tunnels
            .iter()
            .find(|t| t.source == Source::Workspace && t.name == "only-a")
            .expect("a's profile in a's configuration");
        let draft = spelaion_config::TunnelDraft::from_entry(entry);
        // Its test asks to trust `a`, as the shown folder's would.
        assert!(matches!(
            Resolver::new(&chosen, &trust, &NoSecrets).resolve_tunnel_draft(&draft),
            Err(spelaion_config::ResolveError::Untrusted { .. })
        ));
        // The shown folder has no such profile to delete.
        assert!(
            spelaion_config::delete_tunnel(&b, Source::Workspace, "only-a", &NoSecrets).is_err()
        );

        // An edit while `a` is untrusted is written to `a`'s file but pins nothing.
        let mut edited = draft.clone();
        edited.hops[0].host = "a2.internal".into();
        let revision = spelaion_config::tunnel_revision(entry).unwrap();
        let written = spelaion_config::update_tunnel_at_revision(
            &chosen,
            Source::Workspace,
            "only-a",
            &edited,
            &spelaion_config::TunnelPasswords::default(),
            &NoSecrets,
            &revision,
        )
        .unwrap();
        trust
            .accept_tunnel_edit(&chosen, "only-a", &written)
            .unwrap();
        let a_file = base.join("a/.spelaion/tunnels/only-a.toml");
        assert!(
            std::fs::read_to_string(&a_file)
                .unwrap()
                .contains("a2.internal")
        );
        assert!(!base.join("b/.spelaion/tunnels/only-a.toml").exists());
        let a = Arc::new(load(Some(&base.join("a")), &user));
        assert!(matches!(
            Resolver::new(&a, &trust, &NoSecrets).resolve_tunnel_draft(&edited),
            Err(spelaion_config::ResolveError::Untrusted { .. })
        ));
        // Trusted, it resolves from `a`'s folder.
        trust.trust(&a).unwrap();
        let resolved = Resolver::new(&a, &trust, &NoSecrets)
            .resolve_tunnel_draft(&edited)
            .unwrap();
        assert_eq!(resolved.hops[0].host, "a2.internal");
        // A personal connection sees the trusted folder's types too; `b`'s own connection not.
        let has_type = |items: Vec<ConnectionTypeItem>| items.iter().any(|t| t.id == "staging_a");
        assert!(has_type(personal_connection_type_items(
            &b,
            &[&*a, &*b],
            &trust
        )));
        assert!(!has_type(connection_type_items(&b, &trust)));

        // A new repository profile goes into `a`, and is deleted from there.
        let mut added = edited.clone();
        added.name = "new-a".into();
        spelaion_config::add_tunnel(
            &a,
            &added,
            &spelaion_config::TunnelPasswords::default(),
            &NoSecrets,
        )
        .unwrap();
        assert!(base.join("a/.spelaion/tunnels/new-a.toml").exists());
        assert!(!base.join("b/.spelaion/tunnels/new-a.toml").exists());
        let a = Arc::new(load(Some(&base.join("a")), &user));
        spelaion_config::delete_tunnel(&a, Source::Workspace, "new-a", &NoSecrets).unwrap();
        assert!(!base.join("a/.spelaion/tunnels/new-a.toml").exists());
        let _ = std::fs::remove_dir_all(base);
    }
}

#[cfg(test)]
mod ending_tests {
    use super::*;

    /// Read in the code, since no test here can end the app: on Windows the smoke test sees only
    /// the plugins, because a tool's job ends it there whatever the app does.
    #[test]
    fn the_exit_stops_every_program_the_app_started() {
        // Without the tests, which have the same words.
        let (code, _) = include_str!("lib.rs")
            .split_once("mod ending_tests {")
            .expect("these tests");
        let (_, exit) = code
            .split_once("if let tauri::RunEvent::Exit = event {")
            .expect("the app's exit");
        let (exit, _) = exit.split_once("\n}").expect("the end of `run`");
        for stops in [
            "backup::stop_running_tools()",
            "plugins::stop_all()",
            "tunnels.close_all()",
            "ProcessTree::end_waited()",
        ] {
            assert!(exit.contains(stops), "the exit does not call {stops}");
        }
    }

    #[test]
    fn a_page_that_does_not_listen_is_not_a_reason_to_cut_work() {
        let jobs = jobs::Jobs::new();
        assert!(nothing_to_lose(true, false, false, &jobs));
        assert!(!nothing_to_lose(false, false, false, &jobs), "a session");
        assert!(!nothing_to_lose(true, true, false, &jobs), "its tabs");
        assert!(!nothing_to_lose(true, false, true, &jobs), "another window");
        // While the page loads again (SDB-830).
        let import = jobs.start(jobs::JobKind::Import);
        assert!(!nothing_to_lose(true, false, false, &jobs));
        drop(import);
        let _reading = jobs.start(jobs::JobKind::DataSearch);
        assert!(nothing_to_lose(true, false, false, &jobs));
    }
}
