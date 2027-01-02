//! New connections created from the UI: a draft (what the user typed) is validated, turned
//! into a [`ConnectionFile`] and written next to the others. Secrets never reach the file:
//! a password typed for `keychain` goes to the system keychain.

use std::path::{Path, PathBuf};

use spelaion_driver_api::Secret;

use crate::accounts::connection_account;
use crate::edit::create_connection;
use crate::edit::{new_file_mode, read_doc, write_doc};
use crate::error::{ConfigError, ResolveError};
use crate::load::{
    Config, ConnectionEntry, ConnectionId, Source, validate_connection, workspace_dir,
};
use crate::model::{
    ConnectionFile, Engine, IsolationLevel, KubernetesConfig, MaskingConfig, McpConfig, PoolerMode,
    SCHEMA_VERSION, SecretSpec, SessionConfig, TlsConfig, TlsModeConfig, WritePolicy,
};
use crate::relocate::destination_parts;
use crate::secrets::{SecretBackend, SecretRef};
use crate::vars::home_dir;

/// Where the password of a new connection comes from. It is never written to the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasswordChoice {
    /// The engine does not need one (SQLite) or the server does not ask for it.
    None,
    /// Stored in the system keychain (see [`connection_account`]).
    Keychain,
    /// Asked every time the connection opens.
    Prompt,
    /// Read from an environment variable when connecting.
    Env(String),
    /// Any other reference already in the file (`keychain:<name>`, `op://…`, `cmd:…`): the
    /// form shows it and editing keeps it as is.
    Other(String),
    /// A short-lived token from a cloud provider's CLI, run on every connection (ADR-022).
    CloudToken(CloudToken),
}

/// Cloud providers whose databases take a short-lived token instead of a password (ADR-022).
/// The token comes from the provider's CLI, signed in on the user's computer, through a
/// `cmd:` reference the form writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudToken {
    /// `aws rds generate-db-auth-token` (IAM database authentication).
    AwsRds,
    /// `az account get-access-token` for Azure Database for PostgreSQL and MySQL.
    AzureAd,
    /// `gcloud sql generate-login-token` (Cloud SQL IAM database authentication).
    GoogleCloudSql,
}

impl CloudToken {
    pub const ALL: [CloudToken; 3] = [
        CloudToken::AwsRds,
        CloudToken::AzureAd,
        CloudToken::GoogleCloudSql,
    ];

    /// The `cmd:` reference that gets a token for `user` on `host:port`. Only letters,
    /// digits, `.`, `-`, `_` and `@` reach the command, so nothing can be injected into the
    /// shell that runs it.
    pub fn reference(self, host: &str, port: u16, user: &str) -> Result<String, String> {
        let safe = |what: &str, value: &str| {
            if !value.is_empty()
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@'))
            {
                Ok(())
            } else {
                Err(format!(
                    "the {what} of a connection with a cloud token can only contain letters, digits, '.', '-', '_' and '@'"
                ))
            }
        };
        match self {
            CloudToken::AwsRds => {
                safe("host", host)?;
                safe("user", user)?;
                // `<name>.<id>.<region>.rds.amazonaws.com`: the region the token is for.
                let labels: Vec<&str> = host.split('.').collect();
                let region = match labels.as_slice() {
                    [.., region, "rds", "amazonaws", "com"] => format!(" --region {region}"),
                    _ => String::new(),
                };
                Ok(format!(
                    "cmd:aws rds generate-db-auth-token --hostname {host} --port {port} --username {user}{region}"
                ))
            }
            CloudToken::AzureAd => Ok(
                "cmd:az account get-access-token --resource-type oss-rdbms --query accessToken --output tsv"
                    .into(),
            ),
            CloudToken::GoogleCloudSql => Ok("cmd:gcloud sql generate-login-token".into()),
        }
    }
}

/// What the user filled in to create a connection. Empty strings mean "not set".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionDraft {
    /// `Workspace` writes to the repository's `.spelaion/` (shared through git); `User`, to
    /// the personal directory.
    pub source: Source,
    /// Optional folders, such as `prod/eu`: one that exists by its name on disk, a new one as typed.
    pub folder: String,
    pub name: String,
    /// Free text, over lines if needed; empty for none.
    pub description: String,
    /// As typed: [`normalize_tags`] cleans them up before they are validated.
    pub tags: Vec<String>,
    pub engine: Engine,
    pub engine_kind: Option<String>,
    /// With `Engine::External`: the engine of someone else's plugin it uses (ADR-055).
    pub external_engine: Option<String>,
    pub env: String,
    pub host: String,
    pub port: Option<u16>,
    /// Database name; for SQLite and DuckDB, the file path.
    pub database: String,
    /// DuckDB: `database` is a folder of CSV, TSV and Parquet files (SDB-316).
    pub file_folder: bool,
    /// PostgreSQL behind a pooler (SDB-396); `None` for a direct connection.
    pub pooler: Option<PoolerMode>,
    /// MySQL and MariaDB: allow the cleartext password plugin (SDB-396).
    pub cleartext_password: bool,
    /// MySQL and MariaDB: the databases the connection shows (SDB-396); empty for all of
    /// them. PostgreSQL: the other databases it opens (ADR-074); empty for only its own. SQL
    /// Server: both (ADR-094): empty keeps the picker over every database, with no database
    /// level in the explorer.
    pub databases: Vec<String>,
    /// PostgreSQL and SQL Server: it opens every database the server lists (ADR-074, ADR-094);
    /// `databases` is then left out of the file.
    pub all_databases: bool,
    pub user: String,
    pub password: PasswordChoice,
    pub tls_mode: TlsModeConfig,
    pub tls_ca: String,
    /// Client certificate and its private key (ADR-022); empty for none.
    pub tls_cert: String,
    pub tls_key: String,
    /// A network profile (ADR-027): an SSH one, or a Kubernetes one used with `kubernetes`
    /// for what the profile leaves out (ADR-050).
    pub tunnel: String,
    /// Fixed local port of the SSH tunnel; `None` for a free one.
    pub local_port: Option<u16>,
    /// Through `kubectl port-forward` instead of an SSH tunnel (ADR-015).
    pub kubernetes: Option<KubernetesDraft>,
    /// SQLite on a server: the program that opens the file there; empty for `sqlite3`.
    pub sqlite3: String,
    pub read_only: bool,
    /// Seconds; `None` or 0 for off (ADR-028).
    pub keepalive: Option<u32>,
    /// Seconds the database may take to connect (ADR-032); `None` for the default.
    pub connect_timeout: Option<u32>,
    /// Seconds a statement may run from the editor (ADR-035); `None` or 0 for no limit.
    pub statement_timeout: Option<u32>,
    pub mcp_exposed: bool,
    /// What agents may do (ADR-019, ADR-071): only read (`deny`), write after a person
    /// approves each write in the app (`confirm`) or write unattended (`allow`).
    pub mcp_writes: WritePolicy,
    /// Functions agents may call besides the engine's own (ADR-072, point 3): entries as typed,
    /// one per line. Kept whether or not agents see the connection; the core checks each one.
    pub mcp_functions: Vec<String>,
    /// How every new session starts (ADR-037).
    pub session: SessionDraft,
    /// Columns masked on this connection (ADR-051): patterns as typed, one per entry.
    pub masking: MaskingConfig,
}

/// The databases a connection names, as typed: trimmed, blank ones left out, each once;
/// `None` for none. `ignore_case` where the engine matches them so (MySQL, MariaDB, SQL
/// Server); PostgreSQL's names are case-sensitive (ADR-074).
fn tidy_databases(names: &[String], ignore_case: bool) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for name in names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
        let same = |n: &String| {
            if ignore_case {
                n.eq_ignore_ascii_case(name)
            } else {
                n == name
            }
        };
        if !out.iter().any(same) {
            out.push(name.to_string());
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Masking patterns as typed: trimmed, blank ones left out, each once.
fn tidy_patterns(patterns: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for pattern in patterns.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        if !out.iter().any(|p| p == pattern) {
            out.push(pattern.to_string());
        }
    }
    out
}

/// An entry of the form's `[mcp] functions` the core refuses (ADR-072, point 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionEntryProblem {
    /// Its line in the form, from 0, blank lines counted.
    pub line: usize,
    /// Why, for the person who typed it.
    pub message: String,
}

/// What the core refuses in the functions the form holds, one entry per line, before it is
/// saved: each entry [`crate::FunctionEntry::parse`] refuses, with its reason, and, past
/// [`crate::MAX_AGENT_FUNCTIONS`] entries, the first one over. Blank lines are not entries;
/// a repeated entry is saved once. Saving checks the same again, so the file never holds what
/// this refuses.
pub fn function_entry_problems(lines: &[String]) -> Vec<FunctionEntryProblem> {
    let mut problems = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for (line, entry) in lines.iter().enumerate() {
        let entry = entry.trim();
        if entry.is_empty() || seen.contains(&entry) {
            continue;
        }
        seen.push(entry);
        if let Err(message) = crate::FunctionEntry::parse(entry) {
            problems.push(FunctionEntryProblem { line, message });
        } else if seen.len() > crate::MAX_AGENT_FUNCTIONS {
            problems.push(FunctionEntryProblem {
                line,
                message: format!(
                    "a connection names at most {} functions",
                    crate::MAX_AGENT_FUNCTIONS
                ),
            });
            break;
        }
    }
    problems
}

/// The Session tab of the connection form (ADR-037); empty fields mean "not set".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionDraft {
    /// SQL run on every new session.
    pub setup: String,
    pub ignore_setup_errors: bool,
    pub schema: String,
    pub isolation: Option<IsolationLevel>,
}

impl SessionDraft {
    /// The `[session]` table: the setup with `\n` line breaks and without blank lines around
    /// it, the schema trimmed, and "ignore errors" only with a setup.
    fn to_config(&self) -> SessionConfig {
        let setup = self.setup.replace("\r\n", "\n").replace('\r', "\n");
        let setup = setup.trim();
        let setup = (!setup.is_empty()).then(|| setup.to_string());
        SessionConfig {
            ignore_setup_errors: self.ignore_setup_errors && setup.is_some(),
            setup,
            schema: non_empty(&self.schema),
            isolation: self.isolation,
        }
    }

    fn from_config(session: &SessionConfig) -> Self {
        Self {
            setup: session.setup.clone().unwrap_or_default(),
            ignore_setup_errors: session.ignore_setup_errors,
            schema: session.schema.clone().unwrap_or_default(),
            isolation: session.isolation,
        }
    }
}

/// The Kubernetes tab of the connection form; empty fields mean the defaults, or what the
/// connection's Kubernetes network profile sets (ADR-050).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KubernetesDraft {
    pub context: String,
    pub namespace: String,
    pub resource: String,
    pub kubeconfig: String,
    pub kubectl: String,
}

/// Common Latin accents to their base letter, so `Análisis` becomes `analisis`.
fn fold_accent(c: char) -> char {
    match c {
        'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        other => other,
    }
}

/// File name for a connection name: lowercase ASCII letters, digits, `-` and `_`.
/// `"Orders (prod)"` → `"orders-prod"`, `"Análisis"` → `"analisis"`.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars().flat_map(char::to_lowercase) {
        let c = fold_accent(c);
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

fn non_empty(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// The description as stored: trimmed, with `\n` line breaks; `None` when empty.
fn normalize_description(description: &str) -> Option<String> {
    non_empty(&description.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Tags as stored: each trimmed with single spaces inside, empty ones dropped, and only the
/// first of those that differ in case kept. Limits are checked when the file is validated.
pub fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.split_whitespace().collect::<Vec<_>>().join(" ");
        if !tag.is_empty() && !out.iter().any(|t| t.to_lowercase() == tag.to_lowercase()) {
            out.push(tag);
        }
    }
    out
}

fn valid_env_var(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Directory holding the connections of a layer.
pub fn connections_dir(config: &Config, source: Source) -> Result<PathBuf, ConfigError> {
    match source {
        Source::User => Ok(config.user_dir.join("connections")),
        Source::Workspace => config
            .workspace_root
            .as_ref()
            .map(|root| workspace_dir(root).join("connections"))
            .ok_or_else(|| {
                ConfigError::new(&config.user_dir, "no repository is open to save it in")
            }),
    }
}

/// Paths shared through git must work on every machine: a path inside the repository is
/// stored relative to its root and one inside the home directory as `~/…` (both with `/`).
/// Anything else, and every personal path (`root` is `None`), is kept as typed.
pub(crate) fn portable_path(path: &str, root: Option<&Path>) -> String {
    let Some(root) = root else {
        return path.to_string();
    };
    let absolute = Path::new(path);
    if !absolute.is_absolute() {
        return path.to_string();
    }
    let joined = |relative: &Path| {
        relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/")
    };
    if let Ok(relative) = absolute.strip_prefix(root) {
        return joined(relative);
    }
    if let Some(home) = home_dir()
        && let Ok(relative) = absolute.strip_prefix(&home)
    {
        return format!("~/{}", joined(relative));
    }
    path.to_string()
}

/// The folders a typed folder path makes when none of it exists (`Prod / EU` → `["prod",
/// "eu"]`): each part made a slug, empty parts dropped (`""` is no folder). A part with nothing
/// left of it is an error. Where something is saved is [`destination_parts`], which looks at the
/// disk first: never this alone.
pub(crate) fn folder_parts(folder: &str) -> Result<Vec<String>, ConfigError> {
    let normalized = folder.trim().trim_matches('/').replace('\\', "/");
    let mut parts = Vec::new();
    for part in normalized.split('/').filter(|p| !p.is_empty()) {
        let part = slug(part);
        if part.is_empty() {
            return Err(ConfigError::new(
                Path::new(folder),
                format!("invalid folder: {folder:?}"),
            ));
        }
        parts.push(part);
    }
    Ok(parts)
}

/// A field of the connection form that can keep it from being saved or tested (SDB-741).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionField {
    Name,
    Host,
    Database,
    User,
    /// The environment variable the password comes from.
    PasswordVariable,
    KubernetesResource,
}

impl ConnectionField {
    /// Its key in a connection file, as the errors about a file name it.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Host => "host",
            Self::Database => "database",
            Self::User => "user",
            Self::PasswordVariable => "password",
            Self::KubernetesResource => "resource",
        }
    }
}

/// Why a field keeps the form from being saved or tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldReason {
    /// It is empty and the connection needs it.
    Missing,
    /// What it says cannot be used: a name with no letter or digit, a variable's name that is
    /// not one.
    Unusable,
}

/// One field of the form to fill in or to correct, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldProblem {
    pub field: ConnectionField,
    pub reason: FieldReason,
}

impl ConnectionDraft {
    /// The fields to fill in or to correct before the form can be saved or tested, all of them
    /// and in the form's order (SDB-741). It says which and why, never a sentence: the form
    /// marks each one in the user's language. Saving and testing check the same again, with
    /// everything that belongs to no field. `editing`: the connection keeps its file, so its
    /// name only has to be there.
    pub fn field_problems(&self, config: &Config, editing: bool) -> Vec<FieldProblem> {
        let missing = |field| FieldProblem {
            field,
            reason: FieldReason::Missing,
        };
        let unusable = |field| FieldProblem {
            field,
            reason: FieldReason::Unusable,
        };
        let mut problems = Vec::new();
        if non_empty(&self.name).is_none() {
            problems.push(missing(ConnectionField::Name));
        } else if !editing && slug(&self.name).is_empty() {
            problems.push(unusable(ConnectionField::Name));
        }
        let network = !self.engine.is_file();
        let profile = non_empty(&self.tunnel)
            .filter(|_| network)
            .and_then(|name| config.tunnel_for(self.source, &name));
        let kube_profile = profile.is_some_and(|t| t.file.kubernetes.is_some());
        let kubernetes = self.kubernetes.as_ref().filter(|_| network);
        problems.extend(
            crate::load::missing_fields(
                self.engine,
                non_empty(&self.host).filter(|_| network).as_deref(),
                non_empty(&self.database).is_some(),
                non_empty(&self.user).is_some(),
                // An SSH profile leads to a host, which has to be named: only opening the
                // connection would find it missing.
                kubernetes.is_some() || kube_profile,
            )
            .into_iter()
            .map(missing),
        );
        if self.engine.takes_login()
            && let PasswordChoice::Env(variable) = &self.password
        {
            let variable = variable.trim();
            if variable.is_empty() {
                problems.push(missing(ConnectionField::PasswordVariable));
            } else if !valid_env_var(variable) {
                problems.push(unusable(ConnectionField::PasswordVariable));
            }
        }
        if !kube_profile && kubernetes.is_some_and(|k| non_empty(&k.resource).is_none()) {
            problems.push(missing(ConnectionField::KubernetesResource));
        }
        problems
    }

    /// Identifier (and file path without `.toml`) it is saved under in `config`:
    /// `folder/slug(name)`, where a folder that exists keeps the name it has on disk (`Prod`)
    /// and only a new one is made a slug, as a move does ([`destination_parts`]).
    pub fn id(&self, config: &Config) -> Result<ConnectionId, ConfigError> {
        let file = slug(&self.name);
        if file.is_empty() {
            return Err(ConfigError::new(
                Path::new(&self.name),
                "the name needs at least one letter or digit",
            ));
        }
        let mut parts = destination_parts(config, self.source, &self.folder)?;
        parts.push(file);
        Ok(ConnectionId {
            source: self.source,
            path: parts.join("/"),
        })
    }

    /// The file this draft will be saved as, validated like the ones loaded from disk.
    pub fn to_file(&self, config: &Config) -> Result<ConnectionFile, ConfigError> {
        let id = self.id(config)?;
        let path = connections_dir(config, self.source)?.join(format!("{}.toml", id.path));
        self.build_file(config, &path)
    }

    /// Like [`Self::to_file`], for a file whose path is already decided (when editing).
    fn build_file(&self, config: &Config, path: &Path) -> Result<ConnectionFile, ConfigError> {
        if non_empty(&self.name).is_none() {
            return Err(ConfigError::new(path, "the name cannot be empty"));
        }
        let network = !self.engine.is_file();
        // A server's login, and an H2 or HSQLDB file's (SDB-544); SQLite and DuckDB have none.
        let login = self.engine.takes_login();
        let password = match &self.password {
            PasswordChoice::None => None,
            PasswordChoice::Keychain => Some("keychain".to_string()),
            PasswordChoice::Prompt => Some("prompt".to_string()),
            PasswordChoice::Env(var) => {
                let var = var.trim();
                if !valid_env_var(var) {
                    return Err(ConfigError::new(
                        path,
                        format!("invalid environment variable name: {var:?}"),
                    ));
                }
                Some(format!("env:{var}"))
            }
            PasswordChoice::Other(reference) => {
                reference
                    .parse::<SecretRef>()
                    .map_err(|message| ConfigError::new(path, message))?;
                Some(reference.clone())
            }
            PasswordChoice::CloudToken(token) => {
                match self.engine {
                    Engine::Postgres | Engine::Mysql | Engine::Mariadb => {}
                    Engine::Sqlserver
                    | Engine::Sqlite
                    | Engine::Duckdb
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
                    | Engine::H2
                    | Engine::Hsqldb
                    | Engine::External => {
                        return Err(ConfigError::new(
                            path,
                            format!(
                                "cloud tokens are for PostgreSQL, MySQL and MariaDB, not {}",
                                self.engine.as_str()
                            ),
                        ));
                    }
                }
                let port = self.port.or(self.engine.default_port()).unwrap_or_default();
                Some(
                    token
                        .reference(self.host.trim(), port, self.user.trim())
                        .map_err(|message| ConfigError::new(path, message))?,
                )
            }
        };
        let root = match self.source {
            Source::Workspace => config.workspace_root.as_deref(),
            Source::User => None,
        };
        // A Kubernetes network profile (ADR-050): the form sets only what it leaves out, and
        // the resolver checks that nothing is set in both.
        let kube_profile = network
            && non_empty(&self.tunnel)
                .and_then(|name| config.tunnel_for(self.source, &name))
                .is_some_and(|t| t.file.kubernetes.is_some());
        let kubernetes = self
            .kubernetes
            .as_ref()
            .filter(|_| network)
            .map(|k| -> Result<KubernetesConfig, ConfigError> {
                Ok(KubernetesConfig {
                    context: non_empty(&k.context),
                    namespace: non_empty(&k.namespace),
                    resource: match non_empty(&k.resource) {
                        Some(resource) => resource,
                        None if kube_profile => String::new(),
                        None => {
                            return Err(ConfigError::new(path, "choose the Kubernetes resource"));
                        }
                    },
                    kubeconfig: non_empty(&k.kubeconfig).map(|f| portable_path(&f, root)),
                    kubectl: non_empty(&k.kubectl),
                })
            })
            .transpose()?
            // With a profile, a section that sets nothing is left out.
            .filter(|k| {
                !kube_profile
                    || k.context.is_some()
                    || k.namespace.is_some()
                    || !k.resource.is_empty()
                    || k.kubeconfig.is_some()
                    || k.kubectl.is_some()
            });
        // SQLite through a tunnel: the file is on the server (ADR-018).
        let remote_sqlite = self.engine == Engine::Sqlite && non_empty(&self.tunnel).is_some();
        let tunnel = non_empty(&self.tunnel)
            .filter(|_| (network || remote_sqlite) && (kubernetes.is_none() || kube_profile));
        if let Some(name) = &tunnel
            && config.tunnel_for(self.source, name).is_none()
        {
            return Err(ConfigError::new(
                path,
                format!("tunnel {name:?} does not exist"),
            ));
        }
        let file = ConnectionFile {
            schema_version: SCHEMA_VERSION,
            name: non_empty(&self.name),
            description: normalize_description(&self.description),
            tags: normalize_tags(&self.tags),
            engine: self.engine,
            engine_kind: self.engine_kind.clone(),
            // Only an external engine names one: switching to one of ours drops it.
            external_engine: self
                .external_engine
                .clone()
                .filter(|_| self.engine == Engine::External),
            env: non_empty(&self.env),
            host: non_empty(&self.host).filter(|_| network),
            // The engine's default port is implied: the file only says what differs.
            port: self
                .port
                .filter(|p| network && Some(*p) != self.engine.default_port()),
            database: non_empty(&self.database).map(|d| match self.engine {
                // A path on the server is the server's: as typed.
                Engine::Sqlite if remote_sqlite => d,
                Engine::Sqlite | Engine::Duckdb | Engine::H2 | Engine::Hsqldb => {
                    portable_path(&d, root)
                }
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
                | Engine::External => d,
            }),
            file_folder: self.file_folder && self.engine == Engine::Duckdb,
            pooler: self.pooler.filter(|_| self.engine == Engine::Postgres),
            cleartext_password: self.cleartext_password
                && matches!(self.engine, Engine::Mysql | Engine::Mariadb),
            // `all_databases` and `databases` are one or the other (ADR-074, ADR-094).
            databases: tidy_databases(&self.databases, self.engine.database_names_ignore_case())
                .filter(|_| {
                    if self.engine.opens_other_databases() {
                        !self.all_databases
                    } else {
                        self.engine.chooses_databases()
                    }
                }),
            all_databases: self.all_databases && self.engine.opens_other_databases(),
            user: non_empty(&self.user).filter(|_| login),
            password: password
                .filter(|_| login)
                .map(|secret| SecretSpec { secret }),
            local_port: self
                .local_port
                .filter(|_| tunnel.is_some() && !remote_sqlite && !kube_profile),
            tunnel,
            kubernetes,
            sqlite3: non_empty(&self.sqlite3).filter(|_| remote_sqlite),
            read_only: self.read_only,
            keepalive: self.keepalive.filter(|s| network && *s > 0),
            connect_timeout: self.connect_timeout.filter(|s| network && *s > 0),
            statement_timeout: self.statement_timeout.filter(|s| *s > 0),
            tls: if network {
                TlsConfig {
                    mode: self.tls_mode,
                    ca: non_empty(&self.tls_ca).map(|ca| portable_path(&ca, root)),
                    cert: non_empty(&self.tls_cert).map(|cert| portable_path(&cert, root)),
                    // `~/…` like other paths, but a key inside the repository stays absolute,
                    // so resolving refuses it instead of sharing it as a relative path.
                    key: non_empty(&self.tls_key).map(|key| {
                        let portable = portable_path(&key, root);
                        if Path::new(&portable).is_relative() && !portable.starts_with("~/") {
                            key
                        } else {
                            portable
                        }
                    }),
                }
            } else {
                TlsConfig::default()
            },
            session: self.session.to_config(),
            mcp: McpConfig {
                exposed: self.mcp_exposed,
                writes: self.mcp_writes,
                functions: tidy_patterns(&self.mcp_functions),
                ..McpConfig::default()
            },
            masking: MaskingConfig {
                always: tidy_patterns(&self.masking.always),
                never: tidy_patterns(&self.masking.never),
            },
        };
        validate_connection(path, file)
    }

    /// An in-memory entry, as if the draft had been saved (to resolve and test it).
    pub(crate) fn entry(&self, config: &Config) -> Result<ConnectionEntry, ConfigError> {
        let id = self.id(config)?;
        let file_path = connections_dir(config, self.source)?.join(format!("{}.toml", id.path));
        Ok(ConnectionEntry {
            file: self.to_file(config)?,
            id,
            file_path,
        })
    }
}

/// Whether a connection's name is free where it would be saved (ADR-116).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionNameCheck {
    /// No other connection there has it (an empty name, or one without a letter or digit, is
    /// left to saving's own errors).
    Free,
    /// Another connection there has it: `name` is that connection's name.
    Taken { name: String },
}

/// Whether `name` is taken in the `source` layer's `folder` (ADR-116), the rule saving applies:
/// another connection's file there is the name's file name ([`slug`]: case, accents and
/// punctuation aside), or another connection there has a name with that file name. `except`
/// is the connection being edited, which never collides with itself.
pub fn connection_name_taken(
    config: &Config,
    source: Source,
    folder: &str,
    name: &str,
    except: Option<&ConnectionId>,
) -> ConnectionNameCheck {
    let stem = slug(name);
    if stem.is_empty() {
        return ConnectionNameCheck::Free;
    }
    // A folder saving would refuse is left to saving's own error.
    let Ok(mut parts) = destination_parts(config, source, folder) else {
        return ConnectionNameCheck::Free;
    };
    let folder = parts.join("/");
    parts.push(stem.clone());
    let path = parts.join("/");
    let others = config
        .connections
        .iter()
        .filter(|c| c.id.source == source && Some(&c.id) != except);
    for other in others {
        let (other_folder, other_stem) = match other.id.path.rsplit_once('/') {
            Some((folder, stem)) => (folder, stem),
            None => ("", other.id.path.as_str()),
        };
        if other_folder != folder {
            continue;
        }
        let other_name = other
            .file
            .name
            .clone()
            .unwrap_or_else(|| other_stem.to_string());
        if other_stem == stem || slug(&other_name) == stem {
            return ConnectionNameCheck::Taken { name: other_name };
        }
    }
    // A file there that did not load (it has an error) is still taken: saving never
    // overwrites it.
    let own = except.is_some_and(|id| id.source == source && id.path == path);
    let file_there = connections_dir(config, source)
        .map(|dir| dir.join(format!("{path}.toml")).exists())
        .unwrap_or(false);
    if file_there && !own {
        return ConnectionNameCheck::Taken { name: stem };
    }
    ConnectionNameCheck::Free
}

/// Whether the edited connection `id` would be saved under `name` without renaming it: saving
/// checks a name only when it changes it (ADR-116), so a pair of names that already clash can
/// still be edited. The form and [`update_connection`] decide it here, so they cannot drift.
fn keeps_name(entry: &ConnectionEntry, name: &str) -> bool {
    entry.file.name == non_empty(name)
}

/// Whether `name` is free for the edited connection `id`, as saving the edit decides (ADR-116):
/// a name it keeps is always free; a new one is checked in the connection's own layer and
/// folder, where it never collides with itself. A connection that no longer exists is left to
/// saving's own error.
pub fn edited_connection_name_taken(
    config: &Config,
    id: &ConnectionId,
    name: &str,
) -> ConnectionNameCheck {
    let Some(entry) = config.connection(id) else {
        return ConnectionNameCheck::Free;
    };
    if keeps_name(entry, name) {
        return ConnectionNameCheck::Free;
    }
    connection_name_taken(
        config,
        id.source,
        &entry.folders().join("/"),
        name,
        Some(id),
    )
}

/// Saving's refusal of a name in use (ADR-116). Says "already exists", as creating the file
/// does, so a caller that tries the next name on that answer keeps doing so.
fn refuse_taken_name(
    config: &Config,
    source: Source,
    folder: &str,
    name: &str,
    except: Option<&ConnectionId>,
) -> Result<(), ConfigError> {
    match connection_name_taken(config, source, folder, name, except) {
        ConnectionNameCheck::Free => Ok(()),
        ConnectionNameCheck::Taken { name: other } => Err(ConfigError::new(
            &connections_dir(config, source)?,
            format!("a connection named {other:?} already exists here: choose another name"),
        )),
    }
}

/// Writes the draft as a new connection file and, for `keychain`, stores `password` in the
/// system keychain. With none typed, an entry left under its name is forgotten: it was another
/// connection's (SDB-847). Never overwrites an existing connection (nor its keychain entry), and
/// refuses a name another connection there has (ADR-116).
pub fn add_connection(
    config: &Config,
    draft: &ConnectionDraft,
    password: Option<&Secret>,
    backend: &dyn SecretBackend,
) -> Result<ConnectionId, ResolveError> {
    let entry = draft.entry(config)?;
    refuse_taken_name(config, draft.source, &draft.folder, &draft.name, None)?;
    let dir = connections_dir(config, draft.source)?;
    let path = create_connection(&dir, draft.source, &entry.id.path, &entry.file)?;
    if draft.password == PasswordChoice::Keychain && draft.engine.takes_login() {
        let account = connection_account(config, &entry.id);
        let saved = match password.filter(|s| !s.expose().is_empty()) {
            Some(secret) => crate::secrets::store(backend, &account, secret.expose()),
            None => crate::secrets::forget_own(backend, config, &account),
        };
        if let Err(message) = saved {
            // Without its password the new file would ask for it on first use, which is
            // confusing right after typing it, and with another's it would send that one: undo
            // the whole operation instead. It may have been saved and not read back.
            let _ = std::fs::remove_file(&path);
            let _ = crate::secrets::forget_own(backend, config, &account);
            return Err(ResolveError::Secret {
                reference: format!("keychain:{account}"),
                message,
            });
        }
    }
    Ok(entry.id)
}

impl ConnectionDraft {
    /// The form for an existing connection, to edit it.
    pub fn from_entry(entry: &ConnectionEntry) -> Self {
        let file = &entry.file;
        let password = match file.password.as_ref().map(|p| p.secret.as_str()) {
            None => PasswordChoice::None,
            Some("keychain") => PasswordChoice::Keychain,
            Some("prompt") => PasswordChoice::Prompt,
            Some(other) => match other.strip_prefix("env:") {
                Some(var) => PasswordChoice::Env(var.to_string()),
                // A command the form wrote for a cloud token is shown as that token again.
                None => {
                    let port = file.port.or(file.engine.default_port()).unwrap_or_default();
                    let host = file.host.clone().unwrap_or_default();
                    let user = file.user.clone().unwrap_or_default();
                    CloudToken::ALL
                        .into_iter()
                        .find(|token| token.reference(&host, port, &user).as_deref() == Ok(other))
                        .map(PasswordChoice::CloudToken)
                        .unwrap_or_else(|| PasswordChoice::Other(other.to_string()))
                }
            },
        };
        let file_name = entry.id.path.rsplit('/').next().unwrap_or_default();
        Self {
            source: entry.id.source,
            folder: entry.folders().join("/"),
            name: file.name.clone().unwrap_or_else(|| file_name.to_string()),
            description: file.description.clone().unwrap_or_default(),
            tags: file.tags.clone(),
            engine: file.engine,
            env: file.env.clone().unwrap_or_default(),
            host: file.host.clone().unwrap_or_default(),
            port: file.port,
            database: file.database.clone().unwrap_or_default(),
            engine_kind: file.engine_kind.clone(),
            external_engine: file.external_engine.clone(),
            file_folder: file.file_folder,
            pooler: file.pooler,
            cleartext_password: file.cleartext_password,
            databases: file.databases.clone().unwrap_or_default(),
            all_databases: file.all_databases,
            user: file.user.clone().unwrap_or_default(),
            password,
            tls_mode: file.tls.mode,
            tls_ca: file.tls.ca.clone().unwrap_or_default(),
            tls_cert: file.tls.cert.clone().unwrap_or_default(),
            tls_key: file.tls.key.clone().unwrap_or_default(),
            tunnel: file.tunnel.clone().unwrap_or_default(),
            local_port: file.local_port,
            keepalive: file.keepalive,
            connect_timeout: file.connect_timeout,
            statement_timeout: file.statement_timeout,
            sqlite3: file.sqlite3.clone().unwrap_or_default(),
            kubernetes: file.kubernetes.as_ref().map(|k| KubernetesDraft {
                context: k.context.clone().unwrap_or_default(),
                namespace: k.namespace.clone().unwrap_or_default(),
                resource: k.resource.clone(),
                kubeconfig: k.kubeconfig.clone().unwrap_or_default(),
                kubectl: k.kubectl.clone().unwrap_or_default(),
            }),
            read_only: file.read_only,
            mcp_exposed: file.mcp.exposed,
            mcp_writes: file.mcp.writes,
            mcp_functions: file.mcp.functions.clone(),
            session: SessionDraft::from_config(&file.session),
            masking: file.masking.clone(),
        }
    }
}

impl ConnectionDraft {
    /// The entry an edit would produce: same identifier, file and layer as `entry`. The
    /// engine may change (ADR-030): the form maps the settings first with [`Self::with_engine`].
    pub(crate) fn edited_entry(
        &self,
        config: &Config,
        entry: &ConnectionEntry,
    ) -> Result<ConnectionEntry, ConfigError> {
        let draft = ConnectionDraft {
            source: entry.id.source,
            ..self.clone()
        };
        Ok(ConnectionEntry {
            id: entry.id.clone(),
            file_path: entry.file_path.clone(),
            file: draft.build_file(config, &entry.file_path)?,
        })
    }
}

/// Added to the keychain's error when a connection stays saved without its password.
const CONNECTION_KEPT: &str = "the connection was saved with its new server, and its password is asked when connecting if it could not be saved";

pub(crate) fn uses_default_keychain(file: &ConnectionFile) -> bool {
    file.password
        .as_ref()
        .is_some_and(|p| p.secret == "keychain")
}

/// Whether both files log in to the same place as the same user, so a password saved for one is
/// the other's too. When in doubt it is not: the password is then asked for.
fn same_server(a: &ConnectionFile, b: &ConnectionFile) -> bool {
    let port = |file: &ConnectionFile| file.port.or(file.engine.default_port());
    a.engine == b.engine
        && a.external_engine == b.external_engine
        && a.host == b.host
        && port(a) == port(b)
        && a.user == b.user
        && a.tunnel == b.tunnel
        && a.kubernetes == b.kubernetes
        // A file has no server: the password is of the file.
        && (a.host.is_some() || a.database == b.database)
}

/// Whether the keychain holds the password of a connection whose password is `keychain`,
/// never the value: the editor offers to keep a saved password only when there is one.
pub fn connection_password_stored(
    config: &Config,
    entry: &ConnectionEntry,
    backend: &dyn SecretBackend,
) -> bool {
    uses_default_keychain(&entry.file)
        && crate::secrets::is_stored_own(backend, config, &connection_account(config, &entry.id))
}

/// Sets (or removes, with `None`) one key of the document, creating parent tables as needed
/// and dropping tables left empty. The comment on an existing value is kept.
pub(crate) fn put(doc: &mut toml_edit::DocumentMut, key: &[&str], value: Option<toml_edit::Value>) {
    use toml_edit::{Item, Table};
    let Some((last, parents)) = key.split_last() else {
        return;
    };
    let mut table: &mut Table = doc.as_table_mut();
    for part in parents {
        if value.is_none() && table.get(part).and_then(Item::as_table).is_none() {
            return;
        }
        table = table
            .entry(part)
            .or_insert_with(|| Item::Table(Table::new()))
            .as_table_mut()
            .expect("checked or just created as a table");
    }
    match value {
        Some(value) => match table.get_mut(last).and_then(Item::as_value_mut) {
            Some(existing) => {
                let decor = existing.decor().clone();
                *existing = value;
                *existing.decor_mut() = decor;
            }
            None => {
                table.insert(last, Item::Value(value));
            }
        },
        None => {
            table.remove(last);
        }
    }
    if let Some(parent) = parents.first()
        && doc
            .get(parent)
            .and_then(Item::as_table)
            .is_some_and(Table::is_empty)
    {
        doc.remove(parent);
    }
}

/// Moves `key` right after `anchor` among the root table's values, when both are there.
fn move_after(doc: &mut toml_edit::DocumentMut, key: &str, anchor: &str) {
    let table = doc.as_table_mut();
    if !table.contains_key(key) || !table.contains_key(anchor) {
        return;
    }
    let mut order: Vec<String> = table
        .iter()
        .map(|(k, _)| k.to_string())
        .filter(|k| k != key)
        .collect();
    let after = order.iter().position(|k| k == anchor).map_or(0, |i| i + 1);
    order.insert(after, key.to_string());
    let rank = |k: &toml_edit::Key| order.iter().position(|o| o == k.get());
    table.sort_values_by(|a, _, b, _| rank(a).cmp(&rank(b)));
}

/// A revision identifies the complete connection and the file it was loaded from.
pub fn connection_revision(entry: &ConnectionEntry) -> Result<String, ConfigError> {
    crate::edit::revision(&entry.file_path, &entry.file)
}

/// Saves only if the item still matches the revision used to open the form.
pub fn update_connection_at_revision(
    config: &Config,
    id: &ConnectionId,
    draft: &ConnectionDraft,
    password: Option<&Secret>,
    backend: &dyn SecretBackend,
    revision: &str,
) -> Result<ConnectionFile, ResolveError> {
    let entry = config.connection(id).ok_or_else(|| {
        ConfigError::new(Path::new(&id.to_string()), "the connection does not exist")
    })?;
    if connection_revision(entry)? != revision {
        return Err(ConfigError::new(
            &entry.file_path,
            "the connection changed; reopen the editor",
        )
        .into());
    }
    update_connection(config, id, draft, password, backend)
}

/// Saves the edited form over an existing connection, preserving unmanaged keys and comments.
/// A typed keychain password replaces the stored one; with none typed, one that did not use the
/// keychain starts without any (SDB-847). A failure restores the file, unless the password typed
/// for another server cannot be taken back: then the file keeps that server, and the error says so.
pub fn update_connection(
    config: &Config,
    id: &ConnectionId,
    draft: &ConnectionDraft,
    password: Option<&Secret>,
    backend: &dyn SecretBackend,
) -> Result<ConnectionFile, ResolveError> {
    use toml_edit::{InlineTable, Value};
    let entry = config.connection(id).ok_or_else(|| {
        ConfigError::new(Path::new(&id.to_string()), "the connection does not exist")
    })?;
    let path = &entry.file_path;
    let new = draft.edited_entry(config, entry)?.file;
    let old = &entry.file;
    // Renaming it to a name another connection there has is refused (ADR-116); keeping its
    // name is not checked, so connections whose names already clash can still be edited.
    if !keeps_name(entry, &draft.name) {
        refuse_taken_name(
            config,
            id.source,
            &entry.folders().join("/"),
            &draft.name,
            Some(id),
        )?;
    }

    let (original, mut doc) = read_doc(path)?;
    let on_disk: ConnectionFile = toml::from_str(&original)
        .map_err(|e| ConfigError::new(path, format!("could not read connection: {e}")))?;
    if &validate_connection(path, on_disk)? != old {
        return Err(ConfigError::new(path, "the connection changed; reopen the editor").into());
    }
    let text = |v: &Option<String>| v.clone().map(Value::from);
    if old.engine != new.engine {
        put(
            &mut doc,
            &["engine"],
            Some(Value::from(new.engine.as_str())),
        );
    }
    if old.name != new.name {
        put(&mut doc, &["name"], text(&new.name));
    }
    if old.description != new.description {
        // Next to the name, where a reader of the file looks for it.
        let value = new.description.as_deref().map(Value::from);
        put(&mut doc, &["description"], value);
        if old.description.is_none() {
            move_after(&mut doc, "description", "name");
        }
    }
    if old.tags != new.tags {
        let value = (!new.tags.is_empty())
            .then(|| Value::Array(new.tags.iter().map(String::as_str).collect()));
        put(&mut doc, &["tags"], value);
        if old.tags.is_empty() {
            let anchor = if new.description.is_some() {
                "description"
            } else {
                "name"
            };
            move_after(&mut doc, "tags", anchor);
        }
    }
    if old.env != new.env {
        put(&mut doc, &["env"], text(&new.env));
    }
    if old.host != new.host {
        put(&mut doc, &["host"], text(&new.host));
    }
    // `None` and the engine's default port mean the same: only a real change is written.
    let port = |p: Option<u16>| p.filter(|p| Some(*p) != new.engine.default_port());
    if port(old.port) != port(new.port) {
        put(
            &mut doc,
            &["port"],
            new.port.map(|p| Value::from(i64::from(p))),
        );
    }
    if old.database != new.database {
        put(&mut doc, &["database"], text(&new.database));
    }
    if old.user != new.user {
        put(&mut doc, &["user"], text(&new.user));
    }
    if old.password != new.password {
        let value = new.password.as_ref().map(|p| {
            let mut table = InlineTable::new();
            table.insert("secret", Value::from(p.secret.as_str()));
            Value::InlineTable(table)
        });
        put(&mut doc, &["password"], value);
    }
    if old.tunnel != new.tunnel {
        put(&mut doc, &["tunnel"], text(&new.tunnel));
    }
    if old.connect_timeout != new.connect_timeout {
        put(
            &mut doc,
            &["connect_timeout"],
            new.connect_timeout
                .map(|s| toml_edit::Value::from(i64::from(s))),
        );
    }
    if old.statement_timeout != new.statement_timeout {
        put(
            &mut doc,
            &["statement_timeout"],
            new.statement_timeout
                .map(|s| toml_edit::Value::from(i64::from(s))),
        );
    }
    if old.keepalive != new.keepalive {
        put(
            &mut doc,
            &["keepalive"],
            new.keepalive.map(|s| toml_edit::Value::from(i64::from(s))),
        );
    }
    if old.local_port != new.local_port {
        put(
            &mut doc,
            &["local_port"],
            new.local_port.map(|p| toml_edit::Value::from(i64::from(p))),
        );
    }
    if old.sqlite3 != new.sqlite3 {
        put(&mut doc, &["sqlite3"], text(&new.sqlite3));
    }
    if old.kubernetes != new.kubernetes {
        match &new.kubernetes {
            None => {
                doc.as_table_mut().remove("kubernetes");
            }
            Some(k) => {
                put(&mut doc, &["kubernetes", "context"], text(&k.context));
                put(&mut doc, &["kubernetes", "namespace"], text(&k.namespace));
                put(
                    &mut doc,
                    &["kubernetes", "resource"],
                    Some(k.resource.as_str())
                        .filter(|r| !r.is_empty())
                        .map(Value::from),
                );
                put(&mut doc, &["kubernetes", "kubeconfig"], text(&k.kubeconfig));
                put(&mut doc, &["kubernetes", "kubectl"], text(&k.kubectl));
            }
        }
    }
    if old.read_only != new.read_only {
        put(
            &mut doc,
            &["read_only"],
            new.read_only.then(|| Value::from(true)),
        );
    }
    if old.pooler != new.pooler {
        put(
            &mut doc,
            &["pooler"],
            new.pooler.map(|mode| Value::from(mode.as_str())),
        );
    }
    if old.cleartext_password != new.cleartext_password {
        put(
            &mut doc,
            &["cleartext_password"],
            new.cleartext_password.then(|| Value::from(true)),
        );
    }
    if old.databases != new.databases {
        put(
            &mut doc,
            &["databases"],
            new.databases
                .as_ref()
                .map(|names| Value::Array(names.iter().map(|name| name.as_str()).collect())),
        );
    }
    if old.all_databases != new.all_databases {
        put(
            &mut doc,
            &["all_databases"],
            new.all_databases.then(|| Value::from(true)),
        );
    }
    if old.external_engine != new.external_engine {
        put(&mut doc, &["external_engine"], text(&new.external_engine));
    }
    if old.engine_kind != new.engine_kind {
        put(&mut doc, &["engine_kind"], text(&new.engine_kind));
    }
    if old.file_folder != new.file_folder {
        put(
            &mut doc,
            &["file_folder"],
            new.file_folder.then(|| Value::from(true)),
        );
    }
    if old.session.setup != new.session.setup {
        put(&mut doc, &["session", "setup"], text(&new.session.setup));
    }
    if old.session.ignore_setup_errors != new.session.ignore_setup_errors {
        put(
            &mut doc,
            &["session", "ignore_setup_errors"],
            new.session.ignore_setup_errors.then(|| Value::from(true)),
        );
    }
    if old.session.schema != new.session.schema {
        put(&mut doc, &["session", "schema"], text(&new.session.schema));
    }
    if old.session.isolation != new.session.isolation {
        put(
            &mut doc,
            &["session", "isolation"],
            new.session
                .isolation
                .map(|level| Value::from(level.as_str())),
        );
    }
    if old.tls.mode != new.tls.mode {
        let mode = (new.tls.mode != TlsModeConfig::default()).then(|| {
            Value::from(match new.tls.mode {
                TlsModeConfig::Disable => "disable",
                TlsModeConfig::Prefer => "prefer",
                TlsModeConfig::Require => "require",
                TlsModeConfig::VerifyCa => "verify-ca",
                TlsModeConfig::VerifyFull => "verify-full",
            })
        });
        put(&mut doc, &["tls", "mode"], mode);
    }
    if old.tls.ca != new.tls.ca {
        put(&mut doc, &["tls", "ca"], text(&new.tls.ca));
    }
    if old.tls.cert != new.tls.cert {
        put(&mut doc, &["tls", "cert"], text(&new.tls.cert));
    }
    if old.tls.key != new.tls.key {
        put(&mut doc, &["tls", "key"], text(&new.tls.key));
    }
    if old.mcp.exposed != new.mcp.exposed {
        put(
            &mut doc,
            &["mcp", "exposed"],
            new.mcp.exposed.then(|| Value::from(true)),
        );
    }
    // Reading only is the default, so choosing it takes the key away.
    if old.mcp.writes != new.mcp.writes {
        let value = match new.mcp.writes {
            WritePolicy::Deny => None,
            WritePolicy::Confirm => Some(Value::from("confirm")),
            WritePolicy::Allow => Some(Value::from("allow")),
        };
        put(&mut doc, &["mcp", "writes"], value);
    }
    // ADR-072, point 3: the list as the form left it, removed when empty.
    if old.mcp.functions != new.mcp.functions {
        let value = (!new.mcp.functions.is_empty())
            .then(|| Value::Array(new.mcp.functions.iter().map(String::as_str).collect()));
        put(&mut doc, &["mcp", "functions"], value);
    }

    // Column masking (ADR-051): each list as the form left it, removed when empty.
    for (name, before, after) in [
        ("always", &old.masking.always, &new.masking.always),
        ("never", &old.masking.never, &new.masking.never),
    ] {
        if before != after {
            let value = (!after.is_empty())
                .then(|| Value::Array(after.iter().map(String::as_str).collect()));
            put(&mut doc, &["masking", name], value);
        }
    }

    // The result must still be a valid connection before it replaces the file.
    let edited = doc.to_string();
    let parsed: ConnectionFile = toml::from_str(&edited)
        .map_err(|e| ConfigError::new(path, format!("the edited file is not valid: {e}")))?;
    let parsed = validate_connection(path, parsed)?;
    write_doc(path, &doc, new_file_mode(id.source))?;

    // The keychain can fail at any of these steps, and what stays must never send a password to a
    // server it was not typed for (SDB-885): another server's is forgotten before the typed one is
    // saved.
    let account = connection_account(config, &entry.id);
    let failed = |message| ResolveError::Secret {
        reference: format!("keychain:{account}"),
        message,
    };
    let (had, has) = (uses_default_keychain(old), uses_default_keychain(&new));
    let typed = password.filter(|s| has && !s.expose().is_empty());
    let same_server = had && has && same_server(old, &new);
    // With none typed, the form says that the saved one stays, whatever else changes.
    let keeps = had && has && typed.is_none();
    let mut result = if (had || has) && !same_server && !keeps {
        crate::secrets::forget_own(backend, config, &account)
    } else {
        Ok(())
    };
    if let (Ok(()), Some(secret)) = (&result, typed) {
        result = crate::secrets::store(backend, &account, secret.expose());
        if let Err(message) = &result
            && !same_server
            && crate::secrets::forget_own(backend, config, &account).is_err()
        {
            // The new server's password may have stayed, so its address does too.
            return Err(failed(format!("{message}; {CONNECTION_KEPT}")));
        }
    }
    if let Err(message) = result {
        // Put the file back as it was, the same way it was written.
        let _ = crate::atomic_file::replace(path, original.as_bytes(), new_file_mode(id.source));
        return Err(failed(message));
    }
    Ok(parsed)
}

/// Removes the folders a deleted or moved file at `file_path` left empty, up to (never
/// including) `root`.
pub(crate) fn remove_empty_folders(root: &Path, file_path: &Path) {
    let mut dir = file_path.parent();
    while let Some(current) = dir {
        // `remove_dir` only removes empty directories: it stops at the first one in use.
        if current == root || !current.starts_with(root) || std::fs::remove_dir(current).is_err() {
            break;
        }
        dir = current.parent();
    }
}

/// Deletes a connection file, its default keychain entry and the folders it leaves empty.
pub fn delete_connection(
    config: &Config,
    id: &ConnectionId,
    backend: &dyn SecretBackend,
) -> Result<(), ResolveError> {
    let entry = config.connection(id).ok_or_else(|| {
        ConfigError::new(Path::new(&id.to_string()), "the connection does not exist")
    })?;
    std::fs::remove_file(&entry.file_path)
        .map_err(|e| ConfigError::new(&entry.file_path, format!("could not delete: {e}")))?;
    remove_empty_folders(&connections_dir(config, id.source)?, &entry.file_path);
    if uses_default_keychain(&entry.file) {
        let account = connection_account(config, &entry.id);
        crate::secrets::forget_own(backend, config, &account).map_err(|message| {
            ResolveError::Secret {
                reference: format!("keychain:{account}"),
                message,
            }
        })?;
    }
    Ok(())
}
