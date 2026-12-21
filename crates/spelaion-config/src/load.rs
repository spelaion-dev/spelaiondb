//! Layered configuration loading: repository (`.spelaion/`, shared in git) and user
//! (personal configuration directory, never in git).

use std::fmt;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;

use crate::error::ConfigError;
use crate::model::{
    ConnectionFile, ConnectionTypeConfig, ConnectionTypesFile, Engine, KubernetesProfileConfig,
    ProxyType, SCHEMA_VERSION, SessionConfig, SsmConfig, TunnelFile, UserFile,
};

/// Configuration directory inside a repository.
pub const WORKSPACE_DIR: &str = ".spelaion";

/// Where a connection or tunnel comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Source {
    /// The repository's `.spelaion/`: shared with the team.
    Workspace,
    /// The user's personal directory.
    User,
}

/// Stable identifier: the file path without extension (`prod/orders`).
/// Personal connections are shown with a leading `~/`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConnectionId {
    pub source: Source,
    pub path: String,
}

impl ConnectionId {
    /// An id from its text, as `Display` writes it: `~/<path>` is a personal connection, any
    /// other text a repository one. The text never holds a folder (ADR-075).
    pub fn parse(text: &str) -> Self {
        match text.strip_prefix("~/") {
            Some(path) => Self {
                source: Source::User,
                path: path.into(),
            },
            None => Self {
                source: Source::Workspace,
                path: text.into(),
            },
        }
    }
}

impl fmt::Display for ConnectionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.source {
            Source::Workspace => f.write_str(&self.path),
            Source::User => write!(f, "~/{}", self.path),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConnectionEntry {
    pub id: ConnectionId,
    pub file_path: PathBuf,
    pub file: ConnectionFile,
}

impl ConnectionEntry {
    pub fn name(&self) -> String {
        self.file
            .name
            .clone()
            .unwrap_or_else(|| self.id.to_string())
    }

    /// Folders for the explorer tree (`prod/eu/orders` → `["prod", "eu"]`).
    pub fn folders(&self) -> Vec<&str> {
        let mut parts: Vec<&str> = self.id.path.split('/').collect();
        parts.pop();
        parts
    }
}

#[derive(Debug, Clone)]
pub struct TunnelEntry {
    pub source: Source,
    pub name: String,
    pub file_path: PathBuf,
    pub file: TunnelFile,
}

/// File name of the connection types (ADR-029), in `.spelaion/` and in the personal directory.
pub const CONNECTION_TYPES_FILE: &str = "connection-types.toml";

/// One layer's `connection-types.toml` (ADR-029).
#[derive(Debug, Clone, Default)]
pub enum TypesLayer {
    /// No file.
    #[default]
    Absent,
    Loaded {
        path: PathBuf,
        file: ConnectionTypesFile,
    },
    /// The file exists but does not load: connections with a type label are refused until it
    /// is fixed, because a missing type would loosen its safeguards.
    Broken(ConfigError),
}

impl TypesLayer {
    pub fn file(&self) -> Option<&ConnectionTypesFile> {
        match self {
            TypesLayer::Loaded { file, .. } => Some(file),
            TypesLayer::Absent | TypesLayer::Broken(_) => None,
        }
    }
}

/// All the configuration visible from a directory.
#[derive(Debug, Clone, Default)]
pub struct Config {
    /// Repository root (the directory containing `.spelaion/`), if any.
    pub workspace_root: Option<PathBuf>,
    pub user_dir: PathBuf,
    pub user: UserFile,
    pub connections: Vec<ConnectionEntry>,
    pub tunnels: Vec<TunnelEntry>,
    /// The repository's connection types (ADR-029): used only once it is trusted.
    pub team_types: TypesLayer,
    /// When present, a call loaded these pins with its other configuration.
    pub(crate) captured_known_hosts:
        Option<Result<Option<spelaion_ssh::KnownHostsFile>, ConfigError>>,
    /// The user's connection types.
    pub user_types: TypesLayer,
    /// `user.toml` exists but does not load: its masking patterns are unknown, so every
    /// connection masks every column until it is fixed (ADR-051).
    pub user_unreadable: bool,
    /// Files with problems. A broken file does not prevent loading the rest.
    pub problems: Vec<ConfigError>,
}

impl Config {
    /// Capture the team pins for a caller that uses one configuration view throughout a call.
    pub fn capture_team_known_hosts(&mut self) {
        self.captured_known_hosts = self
            .workspace_root
            .as_deref()
            .map(crate::trust::read_known_hosts);
    }

    pub(crate) fn team_known_hosts(
        &self,
    ) -> Result<Option<spelaion_ssh::KnownHostsFile>, ConfigError> {
        match &self.captured_known_hosts {
            Some(captured) => captured.clone(),
            None => self
                .workspace_root
                .as_deref()
                .map(crate::trust::read_known_hosts)
                .transpose()
                .map(Option::flatten),
        }
    }

    /// The layer a problem of [`Config::problems`] is in (SDB-530): the personal layer's
    /// files are under `user_dir`, the folder's under its repository's `.spelaion/` (or the old
    /// `.spelunk/`). Every open folder loads the same personal layer, so a page with several
    /// folders shows the personal problems once and each folder only its own. A file that is in
    /// neither stays with the folder.
    pub fn problem_source(&self, problem: &ConfigError) -> Source {
        let in_repository = self.workspace_root.as_deref().is_some_and(|root| {
            problem.file.starts_with(workspace_dir(root))
                || problem
                    .file
                    .starts_with(root.join(crate::migrate::LEGACY_WORKSPACE_DIR))
        });
        if !in_repository && problem.file.starts_with(&self.user_dir) {
            Source::User
        } else {
            Source::Workspace
        }
    }

    /// The problems of one layer ([`Config::problem_source`]), in the order they were found.
    pub fn problems_of(&self, source: Source) -> impl Iterator<Item = &ConfigError> {
        self.problems
            .iter()
            .filter(move |problem| self.problem_source(problem) == source)
    }

    pub fn connection(&self, id: &ConnectionId) -> Option<&ConnectionEntry> {
        self.connections.iter().find(|c| &c.id == id)
    }

    /// Tunnel by name: first in the same layer as the connection, then in the other one.
    pub fn tunnel_for(&self, source: Source, name: &str) -> Option<&TunnelEntry> {
        self.tunnels
            .iter()
            .find(|t| t.source == source && t.name == name)
            .or_else(|| self.tunnels.iter().find(|t| t.name == name))
    }
}

/// Default personal configuration directory (`%APPDATA%\spelaiondb` on Windows,
/// `~/Library/Application Support/spelaiondb` on macOS, `$XDG_CONFIG_HOME/spelaiondb` or
/// `~/.config/spelaiondb` on Linux).
pub fn default_user_dir() -> Option<PathBuf> {
    let absolute = |var: &str| {
        std::env::var_os(var)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    #[cfg(windows)]
    let base = absolute("APPDATA");
    #[cfg(target_os = "macos")]
    let base = crate::vars::home_dir().map(|h| h.join("Library/Application Support"));
    #[cfg(all(unix, not(target_os = "macos")))]
    let base =
        absolute("XDG_CONFIG_HOME").or_else(|| crate::vars::home_dir().map(|h| h.join(".config")));
    #[cfg(target_os = "macos")]
    let _ = absolute;
    // The brand's folder: the products of the family share it (ADR-023).
    base.map(|d| d.join("spelaion"))
}

/// Creates the personal directory if needed and keeps it private: it holds the query history,
/// the audit and the personal variables. On Unix the default umask leaves a new folder
/// readable by every local user (0755), so a folder open to its group or to others is closed
/// to 0700; with the root private, nothing inside it is reachable, whatever each file's mode.
/// Windows' per-user profile folders are already private.
pub fn ensure_private_dir(dir: &Path) -> Result<(), ConfigError> {
    std::fs::create_dir_all(dir).map_err(|e| ConfigError::new(dir, e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir)
            .map_err(|e| ConfigError::new(dir, e.to_string()))?
            .permissions()
            .mode();
        if mode & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| ConfigError::new(dir, e.to_string()))?;
        }
    }
    Ok(())
}

/// The configuration folder of the repository at `root`: `.spelaion/`, or `.spelunk/` (its
/// name before ADR-023) when only that one exists.
pub fn workspace_dir(root: &Path) -> PathBuf {
    let current = root.join(WORKSPACE_DIR);
    let legacy = root.join(crate::migrate::LEGACY_WORKSPACE_DIR);
    if !current.is_dir() && legacy.is_dir() {
        legacy
    } else {
        current
    }
}

/// Searches upwards for the directory containing `.spelaion/` (or the old `.spelunk/`), like
/// git does with `.git/`.
pub fn find_workspace(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|dir| {
            dir.join(WORKSPACE_DIR).is_dir()
                || dir.join(crate::migrate::LEGACY_WORKSPACE_DIR).is_dir()
        })
        .map(Path::to_path_buf)
}

/// Loads the configuration visible from `start` (if given) plus the user's.
pub fn load(start: Option<&Path>, user_dir: &Path) -> Config {
    let mut config = Config {
        user_dir: user_dir.to_path_buf(),
        ..Default::default()
    };

    let user_file = user_dir.join("user.toml");
    if user_file.is_file() {
        match parse_file::<UserFile>(&user_file).and_then(|user| {
            crate::masking::check_patterns("masking.always", &user.masking.always)
                .map_err(|m| ConfigError::new(&user_file, m))?;
            Ok(user)
        }) {
            Ok(mut user) => {
                // A wrong range is reported and ignored: tunnels then take any free port.
                if let Err(message) = user.tunnels.range() {
                    config.problems.push(ConfigError::new(&user_file, message));
                    user.tunnels = Default::default();
                }
                config.user = user;
            }
            Err(e) => {
                config.user_unreadable = true;
                config.problems.push(e);
            }
        }
    }
    config.workspace_root = start.and_then(find_workspace);
    config.user_types = load_types(
        &user_dir.join(CONNECTION_TYPES_FILE),
        false,
        &mut config.problems,
    );
    if let Some(root) = &config.workspace_root {
        config.team_types = load_types(
            &workspace_dir(root).join(CONNECTION_TYPES_FILE),
            true,
            &mut config.problems,
        );
    }

    let mut layers = vec![(Source::User, user_dir.to_path_buf())];
    if let Some(root) = &config.workspace_root {
        let legacy = root.join(crate::migrate::LEGACY_WORKSPACE_DIR);
        // Only informs: `workspace_dir` reads `.spelunk/` when it is the only folder, and
        // `.spelaion/` (as the app does) when both exist.
        if legacy.is_dir() {
            config.problems.push(ConfigError::notice(
                &legacy,
                if root.join(WORKSPACE_DIR).is_dir() {
                    "both .spelaion/ and .spelunk/ exist: .spelaion/ is used; move what is left in .spelunk/ into it and delete it"
                } else {
                    "the folder is now called .spelaion/: rename it with `git mv .spelunk .spelaion` (.spelunk/ is read until 0.5)"
                },
            ));
        }
        layers.insert(0, (Source::Workspace, workspace_dir(root)));
    }
    for (source, dir) in layers {
        for path in toml_files(&dir.join("connections"), &mut config.problems) {
            let id = ConnectionId {
                source,
                path: id_from_path(&dir.join("connections"), &path),
            };
            match parse_file::<ConnectionFile>(&path)
                .and_then(|file| validate_connection(&path, file))
            {
                Ok(file) => config.connections.push(ConnectionEntry {
                    id,
                    file_path: path,
                    file,
                }),
                Err(e) => config.problems.push(e),
            }
        }
        for path in toml_files(&dir.join("tunnels"), &mut config.problems) {
            let name = id_from_path(&dir.join("tunnels"), &path);
            match parse_file::<TunnelFile>(&path).and_then(|file| validate_tunnel(&path, file)) {
                Ok(file) => config.tunnels.push(TunnelEntry {
                    source,
                    name,
                    file_path: path,
                    file,
                }),
                Err(e) => config.problems.push(e),
            }
        }
    }
    config.connections.sort_by(|a, b| a.id.cmp(&b.id));
    config
}

fn load_types(path: &Path, team: bool, problems: &mut Vec<ConfigError>) -> TypesLayer {
    if !path.exists() {
        return TypesLayer::Absent;
    }
    match parse_file::<ConnectionTypesFile>(path)
        .and_then(|file| validate_types(path, file))
        .and_then(|file| {
            if team {
                refuse_team_waivers(path, file)
            } else {
                Ok(file)
            }
        }) {
        Ok(file) => TypesLayer::Loaded {
            path: path.to_path_buf(),
            file,
        },
        Err(e) => {
            problems.push(e.clone());
            TypesLayer::Broken(e)
        }
    }
}

/// A connection type's id: lowercase ASCII letters, digits, `-` and `_`, starting with a
/// letter or digit, at most 40 characters.
pub fn valid_type_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

pub(crate) fn validate_types(
    path: &Path,
    file: ConnectionTypesFile,
) -> Result<ConnectionTypesFile, ConfigError> {
    check_version(path, file.schema_version)?;
    for (id, kind) in &file.types {
        validate_type(id, kind).map_err(|m| ConfigError::new(path, m))?;
    }
    Ok(file)
}

/// A team's `connection-types.toml` may not waive a question (ADR-098) or smart commit
/// (ADR-101): only a user may, for themselves, in the personal file. A repository can never
/// loosen anyone.
fn refuse_team_waivers(
    path: &Path,
    file: ConnectionTypesFile,
) -> Result<ConnectionTypesFile, ConfigError> {
    for (id, kind) in &file.types {
        if kind.waive_confirm_data_changes
            || kind.waive_confirm_execution
            || kind.waive_smart_commit
        {
            return Err(ConfigError::new(
                path,
                format!(
                    "connection type {id:?}: waive_confirm_data_changes, waive_confirm_execution and waive_smart_commit belong in a user's own connection-types.toml, never in a team's"
                ),
            ));
        }
    }
    Ok(file)
}

/// One type of a `connection-types.toml`; the message names it.
pub(crate) fn validate_type(id: &str, kind: &ConnectionTypeConfig) -> Result<(), String> {
    if !valid_type_id(id) {
        return Err(format!(
            "connection type {id:?}: an id is lowercase letters, digits, - and _ (at most 40)"
        ));
    }
    if id == crate::types::PRODUCTION_ALIAS {
        return Err(format!(
            "connection type {id:?} is another name of Production: define [types.{}] instead",
            crate::types::PRODUCTION
        ));
    }
    if let Some(name) = &kind.name {
        let length = name.trim().chars().count();
        if length == 0 || length > ConnectionTypeConfig::MAX_NAME {
            return Err(format!(
                "connection type {id:?}: the name needs 1 to {} characters",
                ConnectionTypeConfig::MAX_NAME
            ));
        }
    }
    if kind
        .description
        .as_ref()
        .is_some_and(|d| d.chars().count() > ConnectionTypeConfig::MAX_DESCRIPTION)
    {
        return Err(format!(
            "connection type {id:?}: the description is at most {} characters",
            ConnectionTypeConfig::MAX_DESCRIPTION
        ));
    }
    if kind
        .close_idle_after
        .is_some_and(|s| s > ConnectionTypeConfig::MAX_CLOSE_IDLE_AFTER)
    {
        return Err(format!(
            "connection type {id:?}: close_idle_after is in seconds, at most {} (0 turns it off)",
            ConnectionTypeConfig::MAX_CLOSE_IDLE_AFTER
        ));
    }
    if kind.close_idle_transaction_after.is_some_and(|s| {
        s != 0
            && !(ConnectionTypeConfig::MIN_CLOSE_IDLE_TRANSACTION_AFTER
                ..=ConnectionTypeConfig::MAX_CLOSE_IDLE_AFTER)
                .contains(&s)
    }) {
        return Err(format!(
            "connection type {id:?}: close_idle_transaction_after is in seconds, from {} to {} (0 turns it off)",
            ConnectionTypeConfig::MIN_CLOSE_IDLE_TRANSACTION_AFTER,
            ConnectionTypeConfig::MAX_CLOSE_IDLE_AFTER
        ));
    }
    crate::masking::check_patterns("mask_columns", &kind.mask_columns)
        .map_err(|m| format!("connection type {id:?}: {m}"))?;
    Ok(())
}

/// `.toml` files under `dir`, recursively (subdirectories are explorer folders).
fn toml_files(dir: &Path, problems: &mut Vec<ConfigError>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        let entries = match std::fs::read_dir(&current) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                problems.push(ConfigError::new(
                    &current,
                    format!("could not read the directory: {e}"),
                ));
                continue;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|e| e == "toml") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn id_from_path(base: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(base).unwrap_or(path).with_extension("");
    relative
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// A file's text that did not come from disk (an import), read as [`parse_file`] reads one:
/// unknown keys refused, errors with their line and column against `path`.
pub(crate) fn parse_text_checked<T: DeserializeOwned>(
    path: &Path,
    text: &str,
) -> Result<T, ConfigError> {
    toml::from_str(text).map_err(|e| match e.span() {
        Some(span) => ConfigError::at(path, text, span.start, e.message()),
        None => ConfigError::new(path, e.message()),
    })
}

pub(crate) fn parse_file<T: DeserializeOwned>(path: &Path) -> Result<T, ConfigError> {
    let content = std::fs::read_to_string(path)
        .map_err(|e| ConfigError::new(path, format!("could not read: {e}")))?;
    toml::from_str(&content).map_err(|e| match e.span() {
        Some(span) => ConfigError::at(path, &content, span.start, e.message()),
        None => ConfigError::new(path, e.message()),
    })
}

fn check_version(path: &Path, version: u32) -> Result<(), ConfigError> {
    if version > SCHEMA_VERSION {
        return Err(ConfigError::new(
            path,
            format!(
                "schema_version {version} is from a newer version of SpelaionDB (this one understands up to {SCHEMA_VERSION})"
            ),
        ));
    }
    if version == 0 {
        return Err(ConfigError::new(
            path,
            "schema_version must be 1 or greater",
        ));
    }
    Ok(())
}

pub(crate) fn validate_connection(
    path: &Path,
    file: ConnectionFile,
) -> Result<ConnectionFile, ConfigError> {
    check_version(path, file.schema_version)?;
    // ADR-072, point 3: a bare `*`, which would switch agents' function list off, and any
    // entry that cannot be read are refused here, before anything uses the file.
    crate::agent_functions::check_agent_functions(&file.mcp.functions)
        .map_err(|e| ConfigError::new(path, e))?;
    if let Some(kind) = file.engine_kind.as_deref()
        && crate::engine_kind_base(kind) != Some(file.engine)
    {
        return Err(ConfigError::new(
            path,
            "engine_kind must name a kind of the connection engine",
        ));
    }
    // ADR-041, point 5: an engine of someone else's plugin is named, never the plugin.
    match (file.engine, file.external_engine.as_deref()) {
        (Engine::External, Some(name)) => {
            crate::check_external_engine(name).map_err(|e| ConfigError::new(path, e))?;
        }
        (Engine::External, None) => {
            return Err(ConfigError::new(
                path,
                "an external engine's connection names its engine: add `external_engine`",
            ));
        }
        (_, Some(_)) => {
            return Err(ConfigError::new(
                path,
                "`external_engine` goes only with `engine = \"external\"`",
            ));
        }
        (_, None) => {}
    }
    // A SQL Server LocalDB instance in place of a host (SDB-312, ADR-068): its owner logs in
    // with the Windows account when no user is given.
    let localdb = crate::localdb_instance(file.engine, file.host.as_deref());
    let missing: Vec<&str> = match file.engine {
        // Through Kubernetes the host is only a name for TLS: it may be left out. A network
        // profile may be a Kubernetes one (ADR-050): the resolver asks for the host otherwise.
        Engine::Postgres => [
            (
                "host",
                file.host.is_none() && file.kubernetes.is_none() && file.tunnel.is_none(),
            ),
            ("database", file.database.is_none()),
            ("user", file.user.is_none()),
        ]
        .into_iter()
        .filter_map(|(k, missing)| missing.then_some(k))
        .collect(),
        // A MySQL connection may have no default database: `USE` or qualified names work.
        Engine::Mysql | Engine::Mariadb | Engine::Sqlserver => [
            (
                "host",
                file.host.is_none() && file.kubernetes.is_none() && file.tunnel.is_none(),
            ),
            ("user", file.user.is_none() && localdb.is_none()),
        ]
        .into_iter()
        .filter_map(|(k, m)| m.then_some(k))
        .collect(),
        // ClickHouse logs in as `default` when no user is given; Trino and Presto take any
        // name (the plugin sends `spelaiondb`). The database is optional on all three.
        Engine::Clickhouse
        | Engine::Trino
        | Engine::Presto
        | Engine::Flightsql
        | Engine::Dremio
        | Engine::Gizmosql
        | Engine::Hive
        | Engine::Spark
        | Engine::Kyuubi
        | Engine::Impala
        | Engine::Databend => [(
            "host",
            file.host.is_none() && file.kubernetes.is_none() && file.tunnel.is_none(),
        )]
        .into_iter()
        .filter_map(|(k, m)| m.then_some(k))
        .collect(),
        // The service name is the database; the thin driver has no operating-system login,
        // so a user is always needed (ADR-059). Firebird's database is its path on the server
        // or an alias, and its plugin logs in with a user and a password (SDB-319). OrientDB's
        // HTTP API names the database in every request and logs in as one of its users (SDB-346),
        // and so does SurrealDB's, whose database is `namespace/database` (SDB-334).
        Engine::Oracle | Engine::Firebird | Engine::Orientdb | Engine::Surrealdb => [
            (
                "host",
                file.host.is_none() && file.kubernetes.is_none() && file.tunnel.is_none(),
            ),
            ("database", file.database.is_none()),
            ("user", file.user.is_none()),
        ]
        .into_iter()
        .filter_map(|(k, m)| m.then_some(k))
        .collect(),
        // A Couchbase connection logs in to the cluster as one of its users; the bucket is
        // optional (a statement names its keyspace), and narrows the explorer when given.
        Engine::Couchbase => [
            (
                "host",
                file.host.is_none() && file.kubernetes.is_none() && file.tunnel.is_none(),
            ),
            ("user", file.user.is_none()),
        ]
        .into_iter()
        .filter_map(|(k, m)| m.then_some(k))
        .collect(),
        // A Harper connection logs in as one of its users; the database is optional (a statement
        // names each table's database), and narrows the explorer when given.
        Engine::Harper => [
            (
                "host",
                file.host.is_none() && file.kubernetes.is_none() && file.tunnel.is_none(),
            ),
            ("user", file.user.is_none()),
        ]
        .into_iter()
        .filter_map(|(k, m)| m.then_some(k))
        .collect(),
        // A Spanner database is named by its path; the access token is the password.
        Engine::Spanner => [
            (
                "host",
                file.host.is_none() && file.kubernetes.is_none() && file.tunnel.is_none(),
            ),
            ("database", file.database.is_none()),
        ]
        .into_iter()
        .filter_map(|(k, m)| m.then_some(k))
        .collect(),
        // A libSQL server serves one database per address; its token is the password.
        Engine::Libsql => [(
            "host",
            file.host.is_none() && file.kubernetes.is_none() && file.tunnel.is_none(),
        )]
        .into_iter()
        .filter_map(|(k, m)| m.then_some(k))
        .collect(),
        Engine::Sqlite | Engine::Duckdb | Engine::H2 | Engine::Hsqldb => {
            [("database", file.database.is_none())]
                .into_iter()
                .filter_map(|(k, m)| m.then_some(k))
                .collect()
        }
        // MongoDB, Redis, Cassandra and Neo4j may need no login, and the database can be chosen
        // in the explorer.
        Engine::Mongodb
        | Engine::Redis
        | Engine::Cassandra
        | Engine::Tdengine
        | Engine::Neo4j
        | Engine::Elasticsearch
        | Engine::Couchdb
        | Engine::Opensearch
        | Engine::Solr
        | Engine::Meilisearch => [(
            "host",
            file.host.is_none() && file.kubernetes.is_none() && file.tunnel.is_none(),
        )]
        .into_iter()
        .filter_map(|(k, m)| m.then_some(k))
        .collect(),
        // What another person's engine needs is its plugin's to say, when it connects.
        Engine::External => Vec::new(),
        // Without a host it is Google's own Firestore, whose host the core fixes (ADR-095).
        Engine::Firestore => [("database", file.database.is_none())]
            .into_iter()
            .filter_map(|(k, m)| m.then_some(k))
            .collect(),
    };
    if !missing.is_empty() {
        return Err(ConfigError::new(
            path,
            format!(
                "a {} connection is missing: {}",
                file.engine.as_str(),
                missing.join(", ")
            ),
        ));
    }
    if file.engine == Engine::Firestore {
        crate::check_firestore(&file).map_err(|e| ConfigError::new(path, e))?;
    }
    // A LocalDB instance is reached through its pipe on this machine: no network route, no port
    // and no certificate to verify.
    if let Some(instance) = localdb {
        crate::check_localdb_name(instance).map_err(|e| ConfigError::new(path, e))?;
        let refused = if file.tunnel.is_some() {
            Some("tunnel")
        } else if file.kubernetes.is_some() {
            Some("Kubernetes")
        } else if file.port.is_some() {
            Some("port")
        } else if file.local_port.is_some() {
            Some("local_port")
        } else if matches!(
            file.tls.mode,
            crate::model::TlsModeConfig::VerifyCa | crate::model::TlsModeConfig::VerifyFull
        ) || file.tls.ca.is_some()
        {
            Some("certificate to verify")
        } else {
            None
        };
        if let Some(refused) = refused {
            return Err(ConfigError::new(
                path,
                format!(
                    "a LocalDB instance is reached through its pipe on this machine: it takes no {refused}"
                ),
            ));
        }
    }
    // A SQLite file may be on a server, reached through a tunnel (ADR-018); DuckDB may not.
    let remote_sqlite = file.engine == Engine::Sqlite && file.tunnel.is_some();
    if file.engine.is_file()
        && (file.kubernetes.is_some() || file.tunnel.is_some() && !remote_sqlite)
    {
        return Err(ConfigError::new(
            path,
            format!(
                "{} is a local file: it does not support {}",
                file.engine.label(),
                if file.kubernetes.is_some() {
                    "Kubernetes"
                } else {
                    "a tunnel"
                }
            ),
        ));
    }
    // SQLite and DuckDB have no users: a login there would be read by nothing. H2's and
    // HSQLDB's files have their own, and take one (SDB-544).
    if !file.engine.takes_login() {
        let given = match (file.user.is_some(), file.password.is_some()) {
            (true, true) => Some("`user` and `password`"),
            (true, false) => Some("`user`"),
            (false, true) => Some("`password`"),
            (false, false) => None,
        };
        if let Some(given) = given {
            return Err(ConfigError::new(
                path,
                format!(
                    "a {} file has no users: remove {given}",
                    file.engine.label()
                ),
            ));
        }
    }
    // A folder of files (SDB-316): read through DuckDB, whose session the core sets up so that
    // only that folder can be read. Nothing of the connection may change that session.
    if file.file_folder {
        if file.engine != Engine::Duckdb {
            return Err(ConfigError::new(
                path,
                "file_folder is for DuckDB: a folder of CSV, TSV and Parquet files read through DuckDB",
            ));
        }
        if file.database.as_deref().map(str::trim) == Some(":memory:") {
            return Err(ConfigError::new(
                path,
                "file_folder needs database to name a folder, not :memory:",
            ));
        }
        if !file.session.is_default() {
            return Err(ConfigError::new(
                path,
                "a folder of files takes no [session] table: its session is set up to read only that folder",
            ));
        }
    }
    // SDB-396: a pooler is PostgreSQL's, the cleartext password plugin MySQL's and MariaDB's.
    if let Some(pooler) = file.pooler {
        if file.engine != Engine::Postgres {
            return Err(ConfigError::new(
                path,
                "pooler is for PostgreSQL: a PgBouncer (or another pooler) in front of the server",
            ));
        }
        // Session state is not kept from one transaction to the next: what relies on it is
        // refused, never quietly lost.
        if pooler == crate::model::PoolerMode::Transaction {
            if !file.session.is_default() {
                return Err(ConfigError::new(
                    path,
                    "a pooler in transaction mode does not keep session settings: remove `[session]` (setup statements, schema and isolation level would apply to one transaction only)",
                ));
            }
            if file.read_only {
                return Err(ConfigError::new(
                    path,
                    "a pooler in transaction mode does not keep the session's read-only mode (ADR-053): remove `read_only`, or connect through the pooler in session mode",
                ));
            }
        }
    }
    if file.cleartext_password && !matches!(file.engine, Engine::Mysql | Engine::Mariadb) {
        return Err(ConfigError::new(
            path,
            "cleartext_password is for MySQL and MariaDB: the mysql_clear_password authentication plugin",
        ));
    }
    // ADR-074 and ADR-094: on PostgreSQL and SQL Server `databases` and `all_databases` say
    // which other databases the connection opens. One or the other, and never behind a pooler,
    // which routes by its own list of names, not the server's.
    if file.all_databases {
        if !file.engine.opens_other_databases() {
            let label = file.engine.label();
            return Err(ConfigError::new(
                path,
                format!(
                    "all_databases is for PostgreSQL and SQL Server, whose connections may open the other databases of their server; {label} has no such list: remove `all_databases`"
                ),
            ));
        }
        if file.databases.is_some() {
            return Err(ConfigError::new(
                path,
                "databases and all_databases cannot both be set: name the databases, or open all of them",
            ));
        }
    }
    if file.engine.opens_other_databases()
        && file.pooler.is_some()
        && (file.all_databases || file.databases.is_some())
    {
        return Err(ConfigError::new(
            path,
            "a connection through a pooler opens only its own database: a pooler routes by its own list of names, not the server's (remove `databases` and `all_databases`, or the `pooler`)",
        ));
    }
    if let Some(databases) = &file.databases {
        if !file.engine.chooses_databases() && !file.engine.opens_other_databases() {
            let label = file.engine.label();
            return Err(ConfigError::new(
                path,
                format!("{label} has no database list to choose from: remove `databases`"),
            ));
        }
        if databases.is_empty()
            || databases.len() > crate::model::MAX_SHOWN_DATABASES
            || databases.iter().any(|name| {
                name.trim().is_empty()
                    || name.chars().count() > crate::model::MAX_DATABASE_NAME
                    || name.chars().any(char::is_control)
            })
        {
            return Err(ConfigError::new(
                path,
                format!(
                    "databases names at most {} databases, each of 1 to {} characters on one line",
                    crate::model::MAX_SHOWN_DATABASES,
                    crate::model::MAX_DATABASE_NAME
                ),
            ));
        }
    }
    // Oracle's read-only mode is a read-only database user, checked per session at open (ADR-092):
    // `read_only = true` loads, and the session opens only if the check passes. No config refusal.
    // ADR-058, point 4: libSQL has no session barrier; a read-only token is the server's.
    if file.engine == Engine::Libsql && file.read_only {
        return Err(ConfigError::new(
            path,
            "libSQL has no read-only mode in SpelaionDB yet: use a read-only token, and remove `read_only`",
        ));
    }
    // ADR-041 and ADR-055: an engine of a plugin that is not ours never has a read-only mode,
    // not even a weaker one: its barrier is not ours to vouch for.
    if file.engine == Engine::External && file.read_only {
        return Err(ConfigError::new(
            path,
            "an engine whose plugin is not part of SpelaionDB has no read-only mode: its barrier is not SpelaionDB's to vouch for. Remove `read_only`",
        ));
    }
    // ADR-056, point 6: an engine whose language is not SQL has no read-only mode yet, and
    // its sessions run no SQL. Opening it anyway would let writes through or fail later.
    // ADR-020: no barrier of ours, no read-only mode (the Flight SQL engines too, ADR-041).
    if !file.engine.has_read_barrier() && file.read_only {
        let label = file.engine.label();
        return Err(ConfigError::new(
            path,
            format!("{label} has no read-only mode in SpelaionDB yet: remove `read_only`"),
        ));
    }
    if !file.engine.is_sql() {
        let label = file.engine.label();
        if !file.session.is_default() {
            return Err(ConfigError::new(
                path,
                format!("{label} sessions run no setup statements: remove `[session]`"),
            ));
        }
    }
    if file.tls.cert.is_some() != file.tls.key.is_some() {
        return Err(ConfigError::new(
            path,
            "tls.cert and tls.key go together: the client certificate and its private key",
        ));
    }
    if file.tls.cert.is_some() {
        match file.engine {
            // MongoDB reads both from one PEM file: the plugin says so if they differ.
            Engine::Postgres
            | Engine::Mysql
            | Engine::Mariadb
            | Engine::Mongodb
            | Engine::Redis
            | Engine::Libsql
            | Engine::Cassandra
            | Engine::Tdengine
            | Engine::Neo4j
            | Engine::Elasticsearch
            | Engine::Couchdb
            | Engine::Opensearch
            | Engine::Solr
            | Engine::Meilisearch
            | Engine::Databend
            | Engine::Spanner
            | Engine::External => {}
            Engine::Sqlserver => {
                return Err(ConfigError::new(
                    path,
                    "SQL Server does not log SQL users in with a client certificate: use a password or a token",
                ));
            }
            Engine::Sqlite | Engine::Duckdb | Engine::H2 | Engine::Hsqldb => {
                return Err(ConfigError::new(
                    path,
                    "a local file has no client certificate",
                ));
            }
            Engine::Clickhouse => {
                return Err(ConfigError::new(
                    path,
                    "ClickHouse connections log in with a password: client certificates are not supported yet",
                ));
            }
            Engine::Trino | Engine::Presto => {
                return Err(ConfigError::new(
                    path,
                    "Trino and Presto connections log in with a user and, over TLS, a password: client certificates are not supported yet",
                ));
            }
            Engine::Oracle => {
                return Err(ConfigError::new(
                    path,
                    "Oracle connections log in with a password: client certificates (wallets) are not supported yet",
                ));
            }
            Engine::Flightsql | Engine::Dremio | Engine::Gizmosql => {
                return Err(ConfigError::new(
                    path,
                    "Flight SQL connections log in with a user and a password: client certificates are not supported yet",
                ));
            }
            Engine::Hive | Engine::Spark | Engine::Kyuubi | Engine::Impala => {
                return Err(ConfigError::new(
                    path,
                    "HiveServer2 connections log in with a user and a password: client certificates are not supported",
                ));
            }
            Engine::Firebird => {
                return Err(ConfigError::new(
                    path,
                    "Firebird logs in with a user and a password: it has no client certificates",
                ));
            }
            Engine::Firestore => {
                return Err(ConfigError::new(
                    path,
                    "Firestore logs in with a service account key or an access token: it has no client certificates",
                ));
            }
            Engine::Orientdb => {
                return Err(ConfigError::new(
                    path,
                    "OrientDB connections log in with a user and a password: client certificates are not supported",
                ));
            }
            Engine::Couchbase => {
                return Err(ConfigError::new(
                    path,
                    "Couchbase connections log in with a user and a password: client certificates are not supported",
                ));
            }
            Engine::Surrealdb => {
                return Err(ConfigError::new(
                    path,
                    "SurrealDB connections log in with a user and a password: client certificates are not supported",
                ));
            }
            Engine::Harper => {
                return Err(ConfigError::new(
                    path,
                    "Harper connections log in with a user and a password: client certificates are not supported",
                ));
            }
        }
    }
    // Every SurrealDB request names a namespace and a database (SDB-334).
    if file.engine == Engine::Surrealdb
        && let Some(database) = &file.database
        && !surrealdb_place(database)
    {
        return Err(ConfigError::new(
            path,
            "a SurrealDB connection's database is written namespace/database (for example main/main)",
        ));
    }
    if let Some(seconds) = file.keepalive {
        if file.engine.is_file() && seconds > 0 {
            return Err(ConfigError::new(
                path,
                "keepalive is for database servers: a local file has no session to keep alive",
            ));
        }
        if seconds > ConnectionFile::MAX_KEEPALIVE {
            return Err(ConfigError::new(
                path,
                format!(
                    "keepalive is in seconds, at most {} (0 turns it off)",
                    ConnectionFile::MAX_KEEPALIVE
                ),
            ));
        }
    }
    if let Some(seconds) = file.connect_timeout {
        if file.engine.is_file() {
            return Err(ConfigError::new(
                path,
                "connect_timeout is for database servers: a local file is opened, not connected to",
            ));
        }
        if seconds == 0 || seconds > ConnectionFile::MAX_CONNECT_TIMEOUT {
            return Err(ConfigError::new(
                path,
                format!(
                    "connect_timeout is in seconds, from 1 to {}",
                    ConnectionFile::MAX_CONNECT_TIMEOUT
                ),
            ));
        }
    }
    if file
        .statement_timeout
        .is_some_and(|s| s > ConnectionFile::MAX_STATEMENT_TIMEOUT)
    {
        return Err(ConfigError::new(
            path,
            format!(
                "statement_timeout is in seconds, at most {} (0 turns it off)",
                ConnectionFile::MAX_STATEMENT_TIMEOUT
            ),
        ));
    }
    if let Some(port) = file.local_port {
        if file.tunnel.is_none() || remote_sqlite {
            return Err(ConfigError::new(
                path,
                "local_port is the local end of an SSH tunnel: it needs a tunnel to a database server",
            ));
        }
        if port == 0 {
            return Err(ConfigError::new(
                path,
                "local_port must be from 1 to 65535; leave it out for a free one",
            ));
        }
    }
    if file.sqlite3.is_some() && !remote_sqlite {
        return Err(ConfigError::new(
            path,
            "sqlite3 only applies to a SQLite file on a server (a connection with a tunnel)",
        ));
    }
    if let Some(description) = &file.description {
        check_description(description).map_err(|m| ConfigError::new(path, m))?;
    }
    check_tags(&file.tags).map_err(|m| ConfigError::new(path, m))?;
    crate::masking::check_masking(&file.masking).map_err(|m| ConfigError::new(path, m))?;
    check_session(file.engine, &file.session).map_err(|m| ConfigError::new(path, m))?;
    if let Some(kubernetes) = &file.kubernetes {
        // With a network profile, the profile must be a Kubernetes one and may name the
        // resource: the resolver checks both (ADR-050).
        if !(file.tunnel.is_some() && kubernetes.resource.trim().is_empty()) {
            check_kubernetes_resource(&kubernetes.resource)
                .map_err(|m| ConfigError::new(path, m))?;
        }
        if file.local_port.is_some() {
            return Err(ConfigError::new(
                path,
                "local_port is the local end of an SSH tunnel: kubectl chooses its own",
            ));
        }
    }
    Ok(file)
}

/// Whether `database` names a SurrealDB namespace and a database: two parts around one `/`. One
/// with a `${…}` variable is checked by the plugin, once the variable is expanded.
fn surrealdb_place(database: &str) -> bool {
    if database.contains("${") {
        return true;
    }
    match database.split_once('/') {
        Some((namespace, database)) => {
            !namespace.trim().is_empty() && !database.trim().is_empty() && !database.contains('/')
        }
        None => false,
    }
}

pub(crate) fn validate_tunnel(path: &Path, file: TunnelFile) -> Result<TunnelFile, ConfigError> {
    check_version(path, file.schema_version)?;
    if let Some(kubernetes) = &file.kubernetes {
        check_kubernetes_profile(&file, kubernetes).map_err(|m| ConfigError::new(path, m))?;
        return Ok(file);
    }
    if file.hops.is_empty() && file.proxy.is_none() && file.ssm.is_none() {
        return Err(ConfigError::new(
            path,
            "a tunnel needs at least one hop in [[hops]], a [proxy], [ssm] or [kubernetes]",
        ));
    }
    if let Some(ssm) = &file.ssm {
        check_ssm(&file, ssm).map_err(|m| ConfigError::new(path, m))?;
    }
    if let Some(proxy) = &file.proxy {
        if proxy.host.trim().is_empty() {
            return Err(ConfigError::new(path, "the proxy needs a host"));
        }
        if proxy.port == 0 {
            return Err(ConfigError::new(
                path,
                "the proxy's port must be from 1 to 65535",
            ));
        }
        if proxy.password.is_some() && proxy.user.is_none() {
            return Err(ConfigError::new(
                path,
                "the proxy's password goes with a user: add `user` or remove `password`",
            ));
        }
        if proxy.kind == ProxyType::Socks4 && proxy.password.is_some() {
            return Err(ConfigError::new(
                path,
                "a SOCKS4 proxy has no password, only a user id: remove the proxy's `password` \
                 or use `type = \"socks5\"`",
            ));
        }
        if file.hops.first().is_some_and(|hop| hop.command.is_some()) {
            return Err(ConfigError::new(
                path,
                "the first hop's command already is the way to it: it cannot go through the proxy too",
            ));
        }
    }
    if file
        .keepalive_interval
        .is_some_and(|s| s > TunnelFile::MAX_KEEPALIVE_INTERVAL)
    {
        return Err(ConfigError::new(
            path,
            format!(
                "keepalive_interval is in seconds, at most {} (0 turns keep-alives off)",
                TunnelFile::MAX_KEEPALIVE_INTERVAL
            ),
        ));
    }
    if file
        .keepalive_count
        .is_some_and(|n| n > TunnelFile::MAX_KEEPALIVE_COUNT)
    {
        return Err(ConfigError::new(
            path,
            format!(
                "keepalive_count is at most {} (0 never gives up)",
                TunnelFile::MAX_KEEPALIVE_COUNT
            ),
        ));
    }
    if file
        .connect_timeout
        .is_some_and(|s| s == 0 || s > TunnelFile::MAX_CONNECT_TIMEOUT)
    {
        return Err(ConfigError::new(
            path,
            format!(
                "connect_timeout is in seconds, from 1 to {}",
                TunnelFile::MAX_CONNECT_TIMEOUT
            ),
        ));
    }
    Ok(file)
}

/// Characters that change how the text around them is shown without being seen themselves:
/// control characters (terminal escapes, NUL…) and Unicode's bidirectional overrides and
/// zero-width marks. They could hide text in a terminal or in an agent's listing.
pub(crate) fn is_hidden_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// Text from a file someone else wrote, to be shown: at most `max` characters (an ellipsis when
/// cut), each hidden character (a line break, a direction mark…) written as its escape, never
/// raw.
pub(crate) fn shown_text(text: &str, max: usize) -> String {
    let mut shown = String::new();
    for (i, c) in text.chars().enumerate() {
        if i == max {
            shown.push('…');
            break;
        }
        if is_hidden_char(c) {
            shown.extend(c.escape_unicode());
        } else {
            shown.push(c);
        }
    }
    shown
}

/// Why a text is not plain text of a bounded length ([`check_plain_text`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlainTextError {
    /// More characters than allowed.
    TooLong,
    /// A hidden character other than a line break or a tab.
    Hidden,
}

/// Plain text over lines and tabs, of at most `max` characters: nothing in it changes how the
/// text around it is shown without being seen itself (control characters, bidirectional
/// overrides, zero-width marks). The rule of a connection's description, and of whatever else
/// the user types to be shown or inserted later (the editor's snippets).
pub fn check_plain_text(text: &str, max: usize) -> Result<(), PlainTextError> {
    if text.chars().count() > max {
        return Err(PlainTextError::TooLong);
    }
    if text
        .chars()
        .any(|c| is_hidden_char(c) && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(PlainTextError::Hidden);
    }
    Ok(())
}

/// A description: plain text over lines and tabs, of a bounded length.
fn check_description(description: &str) -> Result<(), String> {
    check_plain_text(description, ConnectionFile::MAX_DESCRIPTION).map_err(|e| match e {
        PlainTextError::TooLong => format!(
            "description is at most {} characters",
            ConnectionFile::MAX_DESCRIPTION
        ),
        PlainTextError::Hidden => "description can only hold text, line breaks and tabs".into(),
    })
}

/// The `[session]` table (ADR-037): bounded text without hidden characters, and only what the
/// engine can do. Whether a setup statement may run is decided by the core when the session
/// opens (it depends on the session and the connection's type).
pub(crate) fn check_session(engine: Engine, session: &SessionConfig) -> Result<(), String> {
    if let Some(setup) = &session.setup {
        if setup.trim().is_empty() {
            return Err("session.setup is empty: leave it out for none".into());
        }
        if setup.chars().count() > SessionConfig::MAX_SETUP {
            return Err(format!(
                "session.setup is at most {} characters",
                SessionConfig::MAX_SETUP
            ));
        }
        if setup
            .chars()
            .any(|c| is_hidden_char(c) && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err("session.setup can only hold text, line breaks and tabs".into());
        }
    }
    if session.ignore_setup_errors && session.setup.is_none() {
        return Err("session.ignore_setup_errors needs a session.setup".into());
    }
    if let Some(schema) = &session.schema {
        if !engine.has_session_schema() {
            return Err(format!(
                "{} has no schema per session: leave session.schema out and qualify names instead",
                engine.label()
            ));
        }
        if schema.trim().is_empty() || schema.trim() != schema {
            return Err("session.schema cannot be empty or start or end with spaces".into());
        }
        if schema.chars().count() > SessionConfig::MAX_SCHEMA {
            return Err(format!(
                "session.schema is at most {} characters",
                SessionConfig::MAX_SCHEMA
            ));
        }
        if schema.chars().any(is_hidden_char) {
            return Err("session.schema cannot hold hidden characters".into());
        }
    }
    if let Some(level) = session.isolation
        && !level.available_on(engine)
    {
        return Err(if engine.is_file() {
            format!(
                "{} has a single isolation level: leave session.isolation out",
                engine.label()
            )
        } else {
            format!(
                "{} has no {} isolation level",
                engine.label(),
                level.as_str()
            )
        });
    }
    Ok(())
}

/// One tag: what the form would have saved (trimmed, single spaces), short, without commas
/// (they separate tags when typed) and without hidden characters.
pub(crate) fn check_tag(tag: &str) -> Result<(), String> {
    if tag.is_empty() {
        return Err("a tag cannot be empty".into());
    }
    if tag.chars().count() > ConnectionFile::MAX_TAG {
        return Err(format!(
            "tag {tag:?} is longer than {} characters",
            ConnectionFile::MAX_TAG
        ));
    }
    if tag.chars().any(|c| is_hidden_char(c) || c == ',')
        || tag.trim() != tag
        || tag.contains("  ")
        || tag.chars().any(|c| c.is_whitespace() && c != ' ')
    {
        return Err(format!(
            "tag {tag:?} can only hold text separated by single spaces, without commas"
        ));
    }
    Ok(())
}

/// The tags of a connection: each valid, a bounded number, none repeated ignoring case.
fn check_tags(tags: &[String]) -> Result<(), String> {
    if tags.len() > ConnectionFile::MAX_TAGS {
        return Err(format!(
            "a connection has at most {} tags",
            ConnectionFile::MAX_TAGS
        ));
    }
    let mut seen = std::collections::HashSet::new();
    for tag in tags {
        check_tag(tag)?;
        if !seen.insert(tag.to_lowercase()) {
            return Err(format!("tag {tag:?} is repeated"));
        }
    }
    Ok(())
}

/// AWS SSM in a network profile (ADR-050): never with a proxy or a first hop command (each is
/// already the way to the first hop), and only plain values. Whether a value can be passed to
/// the AWS CLI is checked again by `spelaion-ssh` before it runs.
fn check_ssm(file: &TunnelFile, ssm: &SsmConfig) -> Result<(), String> {
    if file.proxy.is_some() {
        return Err("AWS SSM and a [proxy] cannot both lead to the first hop: keep one".into());
    }
    if file.hops.first().is_some_and(|hop| hop.command.is_some()) {
        return Err(
            "the first hop's command already is the way to it: it cannot go through AWS SSM too"
                .into(),
        );
    }
    if ssm.target.trim().is_empty() {
        return Err("ssm.target needs the managed node (i-…, mi-… or an ECS target)".into());
    }
    for (name, value) in [
        ("target", Some(&ssm.target)),
        ("region", ssm.region.as_ref()),
        ("profile", ssm.profile.as_ref()),
        ("aws", ssm.aws.as_ref()),
    ] {
        if let Some(value) = value {
            if value.trim().is_empty() {
                return Err(format!("ssm.{name} is empty: leave it out instead"));
            }
            if value.chars().any(is_hidden_char) {
                return Err(format!("ssm.{name} has hidden characters"));
            }
        }
    }
    Ok(())
}

/// A Kubernetes network profile (ADR-050): the cluster alone, never with hops, a proxy or the
/// SSH settings, and with a valid resource when it names one.
fn check_kubernetes_profile(
    file: &TunnelFile,
    kubernetes: &KubernetesProfileConfig,
) -> Result<(), String> {
    if !file.hops.is_empty() || file.proxy.is_some() || file.ssm.is_some() {
        return Err(
            "a Kubernetes profile reaches the database through kubectl: it has no [[hops]], [proxy] or [ssm]"
                .into(),
        );
    }
    if file.keepalive_interval.is_some()
        || file.keepalive_count.is_some()
        || file.connect_timeout.is_some()
    {
        return Err(
            "keepalive_interval, keepalive_count and connect_timeout are SSH settings: a Kubernetes profile has none"
                .into(),
        );
    }
    for (name, value) in [
        ("context", &kubernetes.context),
        ("namespace", &kubernetes.namespace),
        ("resource", &kubernetes.resource),
        ("kubeconfig", &kubernetes.kubeconfig),
        ("kubectl", &kubernetes.kubectl),
    ] {
        if let Some(value) = value {
            if value.trim().is_empty() {
                return Err(format!("kubernetes.{name} is empty: leave it out instead"));
            }
            if value.chars().any(is_hidden_char) {
                return Err(format!("kubernetes.{name} has hidden characters"));
            }
        }
    }
    if let Some(resource) = &kubernetes.resource {
        check_kubernetes_resource(resource)?;
    }
    Ok(())
}

/// `svc/<name>`, `pod/<name>` or `deployment/<name>` (and kubectl's other spellings).
pub(crate) fn check_kubernetes_resource(resource: &str) -> Result<(), String> {
    let (kind, name) = resource.trim().split_once('/').ok_or_else(|| {
        format!("the resource {resource:?} must be svc/<name>, pod/<name> or deployment/<name>")
    })?;
    let known = matches!(
        kind.to_ascii_lowercase().as_str(),
        "svc"
            | "service"
            | "services"
            | "pod"
            | "pods"
            | "po"
            | "deployment"
            | "deployments"
            | "deploy"
    );
    let valid_name = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.');
    if known && valid_name {
        Ok(())
    } else {
        Err(format!(
            "the resource {resource:?} must be svc/<name>, pod/<name> or deployment/<name>"
        ))
    }
}
