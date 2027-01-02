//! From configuration to parameters ready to connect: variables substituted, paths
//! resolved and secrets read.
//!
//! Each open folder is one `Config`, loaded alone with the personal layer (ADR-075): no
//! resolver ever reads two repositories for a folder's connection, which sees its own folder
//! and the personal layer. Only a personal connection reads every open folder
//! ([`Resolver::with_open_folders`]), and only to tighten: their types' safeguards add up,
//! every folder's `known_hosts` is checked, and a network profile it names is a personal one,
//! else the one open folder's that has it (two folders that have it refuse it). With one
//! folder open, this is the resolver of that folder, as before several could be open.

use std::path::{Path, PathBuf};
use std::time::Duration;

use spelaion_driver_api::{ConnectParams, Secret, TlsMode};

use crate::accounts::{connection_account, named_account, proxy_account, tunnel_account};
use crate::before::{ResolvedBefore, is_inside, resolve_before};
use crate::draft::ConnectionDraft;
use crate::error::{ConfigError, ResolveError, SecretProviderKind};
use crate::load::{Config, ConnectionEntry, ConnectionId, Source, TunnelEntry};
use crate::masking::MaskingRules;
use crate::model::{
    ConnectionFile, Engine, IsolationLevel, KubernetesConfig, KubernetesProfileConfig, McpConfig,
    ProxyType, SecretSpec, SshAuth, TlsModeConfig, TunnelFile,
};
use crate::renewal::PasswordRenewal;
use crate::secrets::{CommandError, SecretBackend, SecretRef};
use crate::trust::TrustStore;
use crate::tunnel_draft::TunnelDraft;
use crate::types::{ConnectionType, ConnectionTypes, Safeguards, Waivers};
use crate::vars::{expand, resolve_path};

/// State of a password after resolving.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Password {
    None,
    Value(Secret),
    /// It must be asked for. If `save_to` has a value, it is the keychain entry to store it
    /// in if the user asks to remember it.
    Prompt {
        save_to: Option<String>,
    },
}

/// Which other databases of its server a connection opens, each in a session of its own
/// (ADR-074, ADR-094): only a PostgreSQL or SQL Server connection opens any, and only what its
/// file names. The connection's own `database` always opens, whatever this says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OtherDatabases {
    /// Only its own database: every connection whose file names no others, and every engine
    /// but PostgreSQL and SQL Server. A SQL Server connection with no others keeps its tab
    /// picker's `USE` (ADR-094 point 2).
    None,
    /// These, as the file's `databases` names them (matched exactly on PostgreSQL, without
    /// regard to case on SQL Server: `Engine::database_names_ignore_case`).
    Named(Vec<String>),
    /// Every database the server lists (`all_databases`).
    All,
}

impl OtherDatabases {
    fn of(file: &ConnectionFile) -> Self {
        if !file.engine.opens_other_databases() {
            return Self::None;
        }
        match (&file.databases, file.all_databases) {
            (_, true) => Self::All,
            (Some(names), false) => Self::Named(names.clone()),
            (None, false) => Self::None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedConnection {
    pub id: ConnectionId,
    pub name: String,
    pub engine: Engine,
    /// With `Engine::External`: the engine of someone else's plugin it uses (ADR-055).
    pub external_engine: Option<String>,
    pub env: Option<String>,
    /// The connection type `env` names (ADR-029), with every layer applied; `None` for no
    /// label or a plain one.
    pub kind: Option<ConnectionType>,
    /// Driver parameters, without the password (it goes in `password`).
    pub params: ConnectParams,
    pub password: Password,
    /// How `password` is read again while a session is open: only a Google access token given
    /// as an `env:`, `op://` or `cmd:` reference, which the core renews (ADR-095, point 4).
    pub password_renewal: Option<PasswordRenewal>,
    pub tunnel: Option<ResolvedTunnel>,
    /// `kubectl port-forward` to this resource (ADR-015); `params.port` is its port.
    pub kubernetes: Option<ResolvedKubernetes>,
    /// What its network profile runs before that route opens, or before a direct one when the
    /// profile opens none (ADR-076).
    pub before: Option<ResolvedBefore>,
    /// A SQLite file on the tunnel's last hop (ADR-018): the program that opens it there.
    /// `params.database` is then its path on that machine.
    pub sqlite3: Option<String>,
    /// A DuckDB connection to a folder of CSV, TSV and Parquet files (SDB-316): the folder.
    /// `params.database` is then `:memory:` and `params.read_only` is always set.
    pub file_folder: Option<PathBuf>,
    /// The databases the explorer and the database picker show (SDB-396); all when `None`.
    pub databases: Option<Vec<String>>,
    /// The other databases of its server it opens (ADR-074, ADR-094): PostgreSQL and SQL
    /// Server only.
    pub other_databases: OtherDatabases,
    /// Where the SSH tunnel's local end listens for this connection.
    pub local_port: LocalPort,
    /// Keep the session alive after this long idle (ADR-028); `None`: off.
    pub keepalive: Option<Duration>,
    /// Statements run from the editor are cancelled after this long (ADR-035); `None`: never.
    pub statement_timeout: Option<Duration>,
    /// How every new session starts (ADR-037); the core applies it when a session opens.
    pub session: ResolvedSession,
    pub mcp: McpConfig,
    /// Which result columns are masked (ADR-051); the core applies it to every result.
    pub masking: MaskingRules,
}

/// A connection's `[session]` table, ready to apply (ADR-037).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedSession {
    /// The setup script, as written (never expanded).
    pub setup: Option<String>,
    pub ignore_setup_errors: bool,
    /// The default schema, with `${…}` variables expanded.
    pub schema: Option<String>,
    pub isolation: Option<IsolationLevel>,
}

/// The local port of a tunnel's forward, on 127.0.0.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocalPort {
    /// Any free port.
    Any,
    /// This one (`local_port`); it fails if it is taken.
    Fixed(u16),
    /// A free one in this range, both ends included (the personal `[tunnels]` setting).
    Range { min: u16, max: u16 },
}

impl ResolvedConnection {
    /// Final parameters. `prompted` is the password typed by the user, if one was asked for.
    pub fn connect_params(&self, prompted: Option<Secret>) -> ConnectParams {
        let mut params = self.params.clone();
        params.password = match &self.password {
            Password::Value(secret) => Some(secret.clone()),
            Password::Prompt { .. } => prompted,
            Password::None => None,
        };
        params
    }

    /// Its type is Production (`env = "prod"` or `"production"`, any case).
    pub fn is_production(&self) -> bool {
        self.kind
            .as_ref()
            .is_some_and(ConnectionType::is_production)
    }

    /// What its type asks for (ADR-029), with no waiver taken off: session setup, tasks,
    /// imports and everything that is not the editor's own run or table edit apply it.
    pub fn safeguards(&self) -> Safeguards {
        self.kind
            .as_ref()
            .map(|kind| kind.safeguards)
            .unwrap_or_default()
    }

    /// What the editor's run and table edits ask for: [`Resolved::safeguards`] with the
    /// questions this user waived for themselves taken off (ADR-098), and smart commit when
    /// they waived it (ADR-101), as `config`'s personal `connection-types.toml` says now, so a
    /// question waived or asked again applies to connections already open. Smart commit is
    /// read when an editor session starts following its transaction, so its waiver applies to
    /// the sessions opened after it changes. Nothing is waived on a type a team defined when
    /// the connection was resolved. Never for anything that runs by itself.
    pub fn editor_safeguards(&self, config: &Config) -> Safeguards {
        let Some(kind) = &self.kind else {
            return Safeguards::default();
        };
        if !kind.waivable() {
            return kind.safeguards;
        }
        let waivers = config
            .user_types
            .file()
            .and_then(|file| file.types.get(&kind.id))
            .map(|personal| Waivers {
                data_changes: personal.waive_confirm_data_changes,
                execution: personal.waive_confirm_execution,
                smart_commit: personal.waive_smart_commit,
            })
            .unwrap_or_default();
        kind.safeguards.without(waivers)
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedTunnel {
    pub name: String,
    pub hops: Vec<ResolvedHop>,
    /// The teams' `.spelaion/known_hosts` (ADR-022), checked before the user's own files:
    /// only from a trusted repository and only as the user trusted it. A folder's connection
    /// gets its own folder's; a personal one every open, trusted folder's (ADR-075), and a
    /// key any of them pins differently blocks.
    pub known_hosts: Vec<spelaion_ssh::KnownHostsFile>,
    /// The folder whose network profile it is (its root, as loaded); `None` for a personal
    /// one. Two folders' profiles of the same name and settings are two tunnels.
    pub folder: Option<PathBuf>,
    pub options: TunnelSettings,
    /// The first hop is reached through it; with no hops, it reaches the database (ADR-027).
    pub proxy: Option<ResolvedProxy>,
    /// AWS SSM, like the proxy: to the first hop, or to the database (ADR-050).
    pub ssm: Option<ResolvedSsm>,
    /// What the profile runs before it opens (ADR-076), only for a profile tested on its own:
    /// a connection has it in [`ResolvedConnection::before`], whatever its route is.
    pub before: Option<ResolvedBefore>,
}

/// A network profile's AWS SSM, variables substituted (ADR-050). It holds no secret.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResolvedSsm {
    pub target: String,
    pub region: Option<String>,
    pub profile: Option<String>,
    /// `None`: the AWS CLI found on the PATH or in its installer's folder.
    pub aws: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedProxy {
    pub kind: ProxyType,
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    /// `Prompt`: asked when the tunnel opens, if the proxy needs it.
    pub password: Password,
}

/// How a tunnel's sessions behave on the network, with the defaults applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TunnelSettings {
    /// `None`: no keep-alives.
    pub keepalive_interval: Option<Duration>,
    /// 0 never gives up.
    pub keepalive_count: u32,
    pub connect_timeout: Duration,
}

impl TunnelSettings {
    pub fn of(file: &TunnelFile) -> Self {
        let interval = file
            .keepalive_interval
            .unwrap_or(TunnelFile::DEFAULT_KEEPALIVE_INTERVAL);
        Self {
            keepalive_interval: (interval > 0).then(|| Duration::from_secs(interval.into())),
            keepalive_count: file
                .keepalive_count
                .unwrap_or(TunnelFile::DEFAULT_KEEPALIVE_COUNT),
            connect_timeout: Duration::from_secs(
                file.connect_timeout
                    .unwrap_or(TunnelFile::DEFAULT_CONNECT_TIMEOUT)
                    .into(),
            ),
        }
    }
}

/// A connection's Kubernetes resource, ready for `kubectl port-forward` (ADR-015), from its
/// `[kubernetes]` section, its Kubernetes network profile (ADR-050), or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedKubernetes {
    pub context: Option<String>,
    pub namespace: Option<String>,
    pub resource: String,
    pub kubeconfig: Option<PathBuf>,
    /// `kubectl` unless the connection or its profile names another executable.
    pub kubectl: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedHop {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: Vec<SshAuth>,
    pub identity_file: Option<PathBuf>,
    pub password: Password,
    pub command: Option<String>,
}

/// A connection's own Kubernetes fields, ready, before a profile's are added (ADR-050).
#[derive(Default)]
struct KubeFields {
    context: Option<String>,
    namespace: Option<String>,
    resource: Option<String>,
    kubeconfig: Option<PathBuf>,
    kubectl: Option<String>,
}

pub struct Resolver<'a> {
    config: &'a Config,
    trust: &'a TrustStore,
    backend: &'a dyn SecretBackend,
    /// Every folder the window holds open, in the order they were opened (ADR-075); empty:
    /// `config`'s alone.
    open: Vec<&'a Config>,
}

impl<'a> Resolver<'a> {
    pub fn new(config: &'a Config, trust: &'a TrustStore, backend: &'a dyn SecretBackend) -> Self {
        Self {
            config,
            trust,
            backend,
            open: Vec::new(),
        }
    }

    /// The folders the window holds open, in the order they were opened, each loaded alone
    /// with the personal layer (ADR-075): what a personal connection reads, only to tighten.
    /// A folder's connection still reads only `config`, its own. Without this (or with one
    /// folder) a personal connection reads `config`'s folder, as with one folder open.
    pub fn with_open_folders(mut self, open: &[&'a Config]) -> Self {
        self.open = open.to_vec();
        self
    }

    /// The folders a connection from `source` reads beyond its own file (`folders.rs`).
    fn folders_for(&self, source: Source) -> Vec<&'a Config> {
        crate::folders::folders_for(self.config, &self.open, source)
    }

    /// The network profile `name` that `entry` uses, and the folder's configuration it comes
    /// from (whose root its paths, its trust and its keychain names belong to), as
    /// `folders::profile` finds it; two folders that have a personal connection's profile
    /// refuse it, naming them, rather than pick one (ADR-075).
    fn network_profile(
        &self,
        entry: &ConnectionEntry,
        name: &str,
    ) -> Result<(&'a Config, &'a TunnelEntry), ResolveError> {
        match crate::folders::profile(self.config, &self.open, entry.id.source, name) {
            crate::folders::Profile::Found(config, tunnel) => Ok((config, tunnel)),
            crate::folders::Profile::Missing => Err(ConfigError::new(
                &entry.file_path,
                format!("tunnel {name:?} does not exist in .spelaion/tunnels/"),
            )
            .into()),
            crate::folders::Profile::Several(several) => {
                let folders = several
                    .iter()
                    .filter_map(|config| config.workspace_root.as_deref())
                    .map(|root| root.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                Err(ConfigError::new(
                    &entry.file_path,
                    format!(
                        "the network profile {name:?} is in several open folders ({folders}): a personal connection uses a folder's only when one folder has it; give it a personal one, or close the others"
                    ),
                )
                .into())
            }
        }
    }

    /// Resolves a connection. Repository connections require trusting the repository: even
    /// `${env:…}` in the host would be enough to leak a secret through DNS.
    pub fn resolve(&self, id: &ConnectionId) -> Result<ResolvedConnection, ResolveError> {
        self.resolve_entry(self.saved_entry(id)?)
    }

    /// Recheck trust for a session or plan even when its configuration definition compares
    /// equal. The user may have changed what the trust store approves without editing these
    /// files. This check reads no secrets and runs no commands.
    pub fn check_saved_trust(&self, id: &ConnectionId) -> Result<(), ResolveError> {
        let entry = self.saved_entry(id)?;
        self.connection_type(entry)?;
        self.profile_host_keys(entry.id.source, self.checked_profile(entry)?)?;
        Ok(())
    }

    fn saved_entry(&self, id: &ConnectionId) -> Result<&'a ConnectionEntry, ResolveError> {
        let entry = self.config.connection(id).ok_or_else(|| {
            ConfigError::new(Path::new(&id.to_string()), "the connection does not exist")
        })?;
        // Drafts are what the user is typing. Saved repository entries require review.
        if entry.id.source == Source::Workspace {
            let root = self.base_dir(Source::Workspace)?;
            self.trust
                .check_connection(&root, entry)
                .map_err(|change| ResolveError::Changed { root, change })?;
        }
        Ok(entry)
    }

    fn connection_type(
        &self,
        entry: &ConnectionEntry,
    ) -> Result<Option<crate::ConnectionType>, ResolveError> {
        ConnectionTypes::load_open(&self.folders_for(entry.id.source), self.config, self.trust)
            .resolve(entry.file.env.as_deref())
    }

    fn checked_profile(
        &self,
        entry: &ConnectionEntry,
    ) -> Result<Option<(&'a Config, &'a TunnelEntry)>, ResolveError> {
        let Some(name) = &entry.file.tunnel else {
            return Ok(None);
        };
        let (owner, tunnel) = self.network_profile(entry, name)?;
        if tunnel.source == Source::Workspace {
            let root = self.base_dir_in(owner, Source::Workspace)?;
            self.trust
                .check_tunnel(&root, tunnel)
                .map_err(|change| ResolveError::Changed { root, change })?;
        }
        Ok(Some((owner, tunnel)))
    }

    fn profile_host_keys(
        &self,
        source: Source,
        profile: Option<(&Config, &TunnelEntry)>,
    ) -> Result<Vec<spelaion_ssh::KnownHostsFile>, ResolveError> {
        if profile.is_some_and(|(_, tunnel)| tunnel.file.kubernetes.is_none()) {
            self.team_known_hosts(source, true)
        } else {
            Ok(Vec::new())
        }
    }

    /// Checks the provenance of a connection editor before using its command fields.
    /// Existing entries must still match the snapshot; a new draft is the user's input.
    pub fn check_editor_access(
        &self,
        source: Source,
        editing: Option<&ConnectionId>,
    ) -> Result<(), ResolveError> {
        let source = editing.map_or(source, |id| id.source);
        if source == Source::Workspace && self.config.workspace_root.is_none() {
            return Err(ConfigError::new(&self.config.user_dir, "no repository is open").into());
        }
        let base = self.base_dir(source)?;
        if let Some(id) = editing {
            let entry = self.config.connection(id).ok_or_else(|| {
                ConfigError::new(Path::new(&id.to_string()), "the connection does not exist")
            })?;
            if source == Source::Workspace {
                self.trust
                    .check_connection(&base, entry)
                    .map_err(|change| ResolveError::Changed { root: base, change })?;
            }
        }
        Ok(())
    }

    /// Checks the provenance of a network profile editor before its `kubectl` and kubeconfig
    /// are used (ADR-050): an existing repository profile must still match its snapshot; a
    /// new one is the user's input.
    pub fn check_tunnel_editor_access(
        &self,
        source: Source,
        editing: Option<&str>,
    ) -> Result<(), ResolveError> {
        if source == Source::Workspace && self.config.workspace_root.is_none() {
            return Err(ConfigError::new(&self.config.user_dir, "no repository is open").into());
        }
        let base = self.base_dir(source)?;
        if let Some(name) = editing {
            let entry = self
                .config
                .tunnels
                .iter()
                .find(|t| t.source == source && t.name == name)
                .ok_or_else(|| {
                    ConfigError::new(Path::new(name), format!("tunnel {name:?} does not exist"))
                })?;
            if source == Source::Workspace {
                self.trust
                    .check_tunnel(&base, entry)
                    .map_err(|change| ResolveError::Changed { root: base, change })?;
            }
        }
        Ok(())
    }

    /// What `kubectl` is asked with from a connection form that uses the Kubernetes network
    /// profile `name` (ADR-050): the profile, found from the form's layer and checked against
    /// trust like when connecting, with what the form sets (as typed) where the profile leaves
    /// a field out. A field set in both is an error, as in a saved connection.
    pub fn kubernetes_profile_for_editor(
        &self,
        source: Source,
        name: &str,
        form: &KubernetesConfig,
    ) -> Result<ResolvedKubernetes, ResolveError> {
        let profile = self.config.tunnel_for(source, name).ok_or_else(|| {
            ConfigError::new(
                Path::new(name),
                format!("tunnel {name:?} does not exist in .spelaion/tunnels/"),
            )
        })?;
        let base = self.base_dir(profile.source)?;
        if profile.source == Source::Workspace {
            self.trust
                .check_tunnel(&base, profile)
                .map_err(|change| ResolveError::Changed { root: base, change })?;
        }
        let settings = profile.file.kubernetes.as_ref().ok_or_else(|| {
            ConfigError::new(
                &profile.file_path,
                format!("the network profile {name:?} is not a Kubernetes one"),
            )
        })?;
        let typed = |v: &Option<String>| v.clone().filter(|v| !v.trim().is_empty());
        let own = KubeFields {
            context: typed(&form.context),
            namespace: typed(&form.namespace),
            resource: typed(&Some(form.resource.clone())),
            kubeconfig: typed(&form.kubeconfig).map(PathBuf::from),
            kubectl: typed(&form.kubectl),
        };
        // An editor lists before a resource is chosen: an empty one is not an error here.
        self.kubernetes_fields(self.config, profile, settings, own, &profile.file_path)
    }

    /// Resolves a connection that has not been saved yet (to test it from the UI). The same
    /// trust rules apply: a repository draft can use the repository's tunnels.
    pub fn resolve_draft(
        &self,
        draft: &ConnectionDraft,
    ) -> Result<ResolvedConnection, ResolveError> {
        self.resolve_entry(&draft.entry(self.config)?)
    }

    /// Resolves the edited form of an existing connection (to test it before saving): same
    /// identifier, so a password stored in the keychain is found even if the name changed.
    pub fn resolve_edit(
        &self,
        id: &ConnectionId,
        draft: &ConnectionDraft,
    ) -> Result<ResolvedConnection, ResolveError> {
        self.check_editor_access(id.source, Some(id))?;
        let entry = self.config.connection(id).ok_or_else(|| {
            ConfigError::new(Path::new(&id.to_string()), "the connection does not exist")
        })?;
        self.resolve_entry(&draft.edited_entry(self.config, entry)?)
    }

    fn resolve_entry(&self, entry: &ConnectionEntry) -> Result<ResolvedConnection, ResolveError> {
        let base = self.base_dir(entry.id.source)?;
        self.check_variables(entry)?;
        let file = &entry.file;
        // Before any secret is read: a type the team changed waits for the user's review, and
        // a file that does not load stops every typed connection (ADR-029).
        // A personal connection's type tightens with every open folder's (ADR-075).
        let kind = self.connection_type(entry)?;
        let text = |value: &Option<String>| -> Result<Option<String>, ResolveError> {
            value
                .as_deref()
                .map(|v| self.expand(&entry.file_path, v))
                .transpose()
        };

        let database = text(&file.database)?.unwrap_or_default();
        // The network profile, before anything of it is used: a repository one must be as the
        // user trusted it, even under a draft (ADR-022).
        let profile = self.checked_profile(entry)?;
        // Review the team pins before reading secrets, and keep the reviewed files for SSH.
        let known_hosts = self.profile_host_keys(entry.id.source, profile)?;
        let kube_profile = profile.and_then(|(owner, t)| {
            t.file
                .kubernetes
                .as_ref()
                .map(|settings| (owner, t, settings))
        });
        let field = |v: &Option<String>| text(v).map(|v| v.filter(|v| !v.trim().is_empty()));
        let kubernetes = match (kube_profile, &file.kubernetes) {
            (None, None) => None,
            (None, Some(k)) => {
                if let Some(name) = &file.tunnel {
                    return Err(ConfigError::new(
                        &entry.file_path,
                        format!(
                            "the network profile {name:?} is not a Kubernetes one: a connection goes through an SSH tunnel or Kubernetes, not both"
                        ),
                    )
                    .into());
                }
                Some(ResolvedKubernetes {
                    context: field(&k.context)?,
                    namespace: field(&k.namespace)?,
                    resource: self.expand(&entry.file_path, &k.resource)?,
                    kubeconfig: field(&k.kubeconfig)?.map(|f| resolve_path(&f, &base)),
                    kubectl: field(&k.kubectl)?.unwrap_or_else(|| "kubectl".into()),
                })
            }
            (Some((owner, profile, settings)), own) => {
                if file.engine.is_file() {
                    return Err(ConfigError::new(
                        &entry.file_path,
                        "a local file does not support Kubernetes",
                    )
                    .into());
                }
                if file.local_port.is_some() {
                    return Err(ConfigError::new(
                        &entry.file_path,
                        "local_port is the local end of an SSH tunnel: kubectl chooses its own",
                    )
                    .into());
                }
                let own = match own {
                    Some(k) => KubeFields {
                        context: field(&k.context)?,
                        namespace: field(&k.namespace)?,
                        resource: field(&Some(k.resource.clone()))?,
                        kubeconfig: field(&k.kubeconfig)?.map(|f| resolve_path(&f, &base)),
                        kubectl: field(&k.kubectl)?,
                    },
                    None => KubeFields::default(),
                };
                Some(self.kubernetes_with_profile(
                    owner,
                    profile,
                    settings,
                    own,
                    &entry.file_path,
                )?)
            }
        };
        // A profile with only a `[before]` prepares a direct route: there is no tunnel to put a
        // local end on, nor a server to find a file on.
        let direct = profile.filter(|(_, t)| !t.file.opens_route());
        if let Some((_, tunnel)) = direct
            && let Some(needs) = if file.engine.is_file() {
                Some("a SQLite file on a server")
            } else if file.local_port.is_some() {
                Some("local_port")
            } else {
                None
            }
        {
            return Err(ConfigError::new(
                &entry.file_path,
                format!(
                    "{needs} needs a tunnel, and the network profile {:?} opens none: it only runs a program",
                    tunnel.name
                ),
            )
            .into());
        }
        // A Google engine reaches Google's own host, whose name, port and TLS are the core's,
        // or an emulator, which speaks plain HTTP (ADR-095, points 5 and 6).
        let googles = crate::googles_own(file);
        let google = googles.is_some();
        // The file's own rules cannot see a network profile: a credential never goes through one.
        if google && kubernetes.is_some() {
            return Err(ConfigError::new(
                &entry.file_path,
                format!(
                    "Google's {} is not reached through Kubernetes: for an emulator there, name \
                     its host (for example `host = \"localhost\"`)",
                    file.engine.as_str()
                ),
            )
            .into());
        }
        let host = match googles
            .map(str::to_string)
            .map_or_else(|| text(&file.host), |host| Ok(Some(host)))?
        {
            Some(host) => host,
            // Through Kubernetes the host only names the server for TLS.
            None if kubernetes.is_some() => "localhost".into(),
            None if file.tunnel.is_some() && !file.engine.is_file() => {
                return Err(ConfigError::new(
                    &entry.file_path,
                    format!(
                        "a {} connection is missing: host{}",
                        file.engine.as_str(),
                        if direct.is_some() {
                            ""
                        } else {
                            " (the server the tunnel's last hop reaches)"
                        }
                    ),
                )
                .into());
            }
            None => String::new(),
        };
        let mut params = ConnectParams {
            // Set by the core from the tunnel (ADR-018).
            remote: None,
            host,
            port: file.port.or(file.engine.default_port()).unwrap_or(0),
            user: text(&file.user)?.unwrap_or_default(),
            password: None,
            database: match file.engine {
                // On a server (with a tunnel), the path is the server's: kept as written.
                engine if engine.is_file() && database != ":memory:" && file.tunnel.is_none() => {
                    resolve_path(&database, &base).display().to_string()
                }
                _ => database,
            },
            application_name: Some("SpelaionDB".into()),
            tls: match file.tls.mode {
                TlsModeConfig::Disable => TlsMode::Disable,
                TlsModeConfig::Prefer => TlsMode::Prefer,
                TlsModeConfig::Require => TlsMode::Require,
                TlsModeConfig::VerifyCa => TlsMode::VerifyCa,
                TlsModeConfig::VerifyFull => TlsMode::VerifyFull,
            },
            ca_certificate: text(&file.tls.ca)?.map(|ca| resolve_path(&ca, &base)),
            client_certificate: text(&file.tls.cert)?.map(|cert| resolve_path(&cert, &base)),
            client_key: match text(&file.tls.key)? {
                None => None,
                Some(key) => Some(self.private_key(entry, &key, &base)?),
            },
            read_only: file.read_only,
            connect_addr: None,
            connect_timeout: file
                .connect_timeout
                .filter(|s| *s > 0)
                .map(|s| Duration::from_secs(s.into())),
            // The engine's own settings the file asks for (ADR-056, SDB-396).
            options: crate::engine_options::of(file),
        };
        if google {
            params.port = crate::GOOGLE_PORT;
            params.tls = TlsMode::VerifyFull;
        } else if matches!(file.engine, Engine::Firestore | Engine::Spanner) {
            params.tls = TlsMode::Disable;
        }
        // A folder of files is an in-memory DuckDB database that the core fills with a view of
        // each file, and it only reads (SDB-316): whatever the file says, it is read-only.
        let file_folder = file
            .file_folder
            .then(|| PathBuf::from(std::mem::replace(&mut params.database, ":memory:".into())));
        if file_folder.is_some() {
            params.read_only = true;
        }
        let password = self.password(
            &entry.file_path,
            file.password.as_ref(),
            &connection_account(self.config, &entry.id),
            (self.config, entry.id.source),
        )?;
        // Google's own host only: a token from a reference lasts an hour, and the core reads the
        // reference again before it ends, if trust and the file still allow it then (ADR-095,
        // point 4). An emulator has no credential.
        let password_renewal = match (&password, google) {
            (Password::Value(_), true) => PasswordRenewal::of(
                entry,
                (entry.id.source == Source::Workspace).then(|| base.clone()),
                self.trust,
                self.backend,
            ),
            (Password::Value(_) | Password::None | Password::Prompt { .. }, _) => None,
        };

        let before = match profile {
            None => None,
            Some((owner, tunnel)) => self.before(
                owner,
                &tunnel.name,
                tunnel.source,
                &tunnel.file,
                &tunnel.file_path,
            )?,
        };
        // A Kubernetes profile is not an SSH tunnel: it became `kubernetes` above.
        let tunnel =
            match profile.filter(|(_, t)| t.file.kubernetes.is_none() && t.file.opens_route()) {
                None => None,
                Some((owner, tunnel)) => {
                    // The tunnel's relative paths belong to its own layer: a personal connection
                    // may use a repository tunnel and the reverse (`network_profile`). Its trust
                    // was checked above, before anything of it was used.
                    let tunnel_base = self.base_dir_in(owner, tunnel.source)?;
                    let mut resolved = self.resolve_tunnel(
                        owner,
                        &tunnel.name,
                        tunnel.source,
                        &tunnel.file,
                        &tunnel_base,
                        &tunnel.file_path,
                    )?;
                    resolved.known_hosts = known_hosts;
                    Some(resolved)
                }
            };

        let masking = MaskingRules::combine(
            (!self.config.user_unreadable).then_some(self.config.user.masking.always.as_slice()),
            &file.masking,
            entry.id.source == Source::User,
            kind.as_ref().map_or(&[][..], |k| k.mask_columns.as_slice()),
        );
        Ok(ResolvedConnection {
            id: entry.id.clone(),
            name: entry.name(),
            engine: file.engine,
            external_engine: file.external_engine.clone(),
            env: file.env.clone(),
            kind,
            params,
            password,
            password_renewal,
            tunnel,
            kubernetes,
            before,
            sqlite3: match &file.sqlite3 {
                Some(program) => Some(self.expand(&entry.file_path, program)?),
                None => None,
            },
            file_folder,
            databases: file.databases.clone(),
            other_databases: OtherDatabases::of(file),
            local_port: match (file.local_port, self.config.user.tunnels.range()) {
                (Some(port), _) => LocalPort::Fixed(port),
                (None, Ok(Some((min, max)))) => LocalPort::Range { min, max },
                // An invalid range was already reported when loading.
                (None, Ok(None) | Err(_)) => LocalPort::Any,
            },
            keepalive: file
                .keepalive
                .filter(|s| *s > 0)
                .map(|s| Duration::from_secs(s.into())),
            statement_timeout: file
                .statement_timeout
                .filter(|s| *s > 0)
                .map(|s| Duration::from_secs(s.into())),
            session: ResolvedSession {
                setup: file.session.setup.clone(),
                ignore_setup_errors: file.session.ignore_setup_errors,
                schema: text(&file.session.schema)?,
                isolation: file.session.isolation,
            },
            mcp: file.mcp.clone(),
            masking,
        })
    }

    /// A Kubernetes network profile's settings with the connection's own (ADR-050): each field
    /// comes from one of them, never both, and the resource from one of them.
    fn kubernetes_with_profile(
        &self,
        owner: &Config,
        profile: &TunnelEntry,
        settings: &KubernetesProfileConfig,
        own: KubeFields,
        connection_path: &Path,
    ) -> Result<ResolvedKubernetes, ResolveError> {
        let resolved = self.kubernetes_fields(owner, profile, settings, own, connection_path)?;
        if resolved.resource.is_empty() {
            return Err(ConfigError::new(
                connection_path,
                format!(
                    "choose the Kubernetes resource: the network profile {:?} leaves it to each connection",
                    profile.name
                ),
            )
            .into());
        }
        crate::load::check_kubernetes_resource(&resolved.resource)
            .map_err(|m| ConfigError::new(connection_path, m))?;
        Ok(resolved)
    }

    /// The profile's values are expanded where the profile lives, and its kubeconfig resolved
    /// against the profile's layer (in `owner`, the folder it comes from); a field both set is
    /// refused.
    fn kubernetes_fields(
        &self,
        owner: &Config,
        profile: &TunnelEntry,
        settings: &KubernetesProfileConfig,
        own: KubeFields,
        connection_path: &Path,
    ) -> Result<ResolvedKubernetes, ResolveError> {
        let base = self.base_dir_in(owner, profile.source)?;
        let shared = |v: &Option<String>| -> Result<Option<String>, ResolveError> {
            v.as_deref()
                .filter(|v| !v.trim().is_empty())
                .map(|v| self.expand(&profile.file_path, v))
                .transpose()
        };
        let both = |field: &str| -> ResolveError {
            ConfigError::new(
                connection_path,
                format!(
                    "kubernetes.{field} is set by the network profile {:?}: set it in one place",
                    profile.name
                ),
            )
            .into()
        };
        let one = |field: &str,
                   shared: Option<String>,
                   own: Option<String>|
         -> Result<Option<String>, ResolveError> {
            match (shared, own) {
                (Some(_), Some(_)) => Err(both(field)),
                (shared, own) => Ok(shared.or(own)),
            }
        };
        let kubeconfig = match (shared(&settings.kubeconfig)?, own.kubeconfig) {
            (Some(_), Some(_)) => return Err(both("kubeconfig")),
            (Some(path), None) => Some(resolve_path(&path, &base)),
            (None, own) => own,
        };
        Ok(ResolvedKubernetes {
            context: one("context", shared(&settings.context)?, own.context)?,
            namespace: one("namespace", shared(&settings.namespace)?, own.namespace)?,
            resource: one("resource", shared(&settings.resource)?, own.resource)?
                .unwrap_or_default(),
            kubeconfig,
            kubectl: one("kubectl", shared(&settings.kubectl)?, own.kubectl)?
                .unwrap_or_else(|| "kubectl".into()),
        })
    }

    /// Stores a password typed by the user in the keychain (`Password::Prompt::save_to`).
    pub fn remember_password(&self, account: &str, secret: &Secret) -> Result<(), ResolveError> {
        crate::secrets::store(self.backend, account, secret.expose()).map_err(|message| {
            ResolveError::Secret {
                reference: format!("keychain:{account}"),
                message,
            }
        })
    }

    /// Every `${user.…}` variable the connection and its tunnel use must be defined; the
    /// missing ones are reported together, for the app to ask for them at once (ADR-022).
    fn check_variables(&self, entry: &ConnectionEntry) -> Result<(), ResolveError> {
        // The setup is SQL sent as written (ADR-037): a `${…}` in it is not a variable.
        let mut file = entry.file.clone();
        file.session.setup = None;
        let mut texts = crate::vars::text_values(&file);
        // A profile that cannot be chosen is reported when it is looked up, after this.
        if let Some(name) = &entry.file.tunnel
            && let Ok((_, tunnel)) = self.network_profile(entry, name)
        {
            texts.extend(crate::vars::text_values(&tunnel.file));
        }
        self.check_texts(&texts)
    }

    /// The `${user.…}` variables in `texts` that are not defined, all in one error.
    fn check_texts(&self, texts: &[String]) -> Result<(), ResolveError> {
        let vars = &self.config.user.vars;
        let mut names: Vec<String> = Vec::new();
        for text in texts {
            for name in crate::vars::missing_user_vars(text, vars) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        if names.is_empty() {
            Ok(())
        } else {
            Err(ResolveError::MissingVariables { names })
        }
    }

    /// A client certificate's private key: a repository connection may not keep it inside the
    /// repository, where it would be committed and shared (ADR-022).
    fn private_key(
        &self,
        entry: &ConnectionEntry,
        key: &str,
        base: &Path,
    ) -> Result<PathBuf, ResolveError> {
        let path = resolve_path(key, base);
        if entry.id.source == Source::Workspace {
            // A key that does not exist yet is refused by how its path is written.
            if is_inside(&path, base) {
                return Err(ConfigError::new(
                    &entry.file_path,
                    "tls.key is inside the repository, where it would be shared: keep private keys in your personal folder (~/…) or name them with a ${user.…} variable",
                )
                .into());
            }
        }
        Ok(path)
    }

    /// Directory relative paths are resolved against; checks trust.
    fn base_dir(&self, source: Source) -> Result<PathBuf, ResolveError> {
        self.base_dir_in(self.config, source)
    }

    /// The same, in the folder `config` was loaded for.
    fn base_dir_in(&self, config: &Config, source: Source) -> Result<PathBuf, ResolveError> {
        match source {
            Source::User => Ok(config.user_dir.clone()),
            Source::Workspace => {
                let root = config
                    .workspace_root
                    .clone()
                    .expect("repository connection without a root");
                if !self.trust.is_trusted(&root) {
                    return Err(ResolveError::Untrusted { root });
                }
                Ok(root)
            }
        }
    }

    /// Resolves a tunnel that has not been saved yet (to test it from the UI). Repository
    /// tunnels require trusting the repository, like their connections.
    pub fn resolve_tunnel_draft(
        &self,
        draft: &TunnelDraft,
    ) -> Result<ResolvedTunnel, ResolveError> {
        let base = self.base_dir(draft.source)?;
        let path = draft.path(self.config)?;
        let file = draft.to_file(self.config)?;
        let name = draft.file_name()?;
        // The form of a saved profile brings the file's program with it: it runs only while the
        // file is as the user reviewed it (ADR-076, point 7).
        if file.before.is_some() || file.ssm.is_some() {
            let saved = self
                .config
                .tunnels
                .iter()
                .find(|t| t.source == draft.source && (t.name == draft.name || t.name == name))
                .map(|t| t.name.as_str());
            self.check_tunnel_editor_access(draft.source, saved)?;
        }
        // As a connection's: asked for together, before any password is read (SDB-890).
        self.check_texts(&crate::vars::text_values(&file))?;
        let mut resolved =
            self.resolve_tunnel(self.config, &name, draft.source, &file, &base, &path)?;
        resolved.before = self.before(self.config, &name, draft.source, &file, &path)?;
        // Testing a tunnel from its editor: an unreviewed shared file is left out (the hosts
        // are then asked about, as without one), not an error.
        resolved.known_hosts = self.team_known_hosts(draft.source, false)?;
        Ok(resolved)
    }

    /// The teams' `.spelaion/known_hosts` a tunnel of a connection from `source` is checked
    /// against: each folder it reads (`folders_for`) that has one, is trusted and has it as
    /// the user trusted it. `strict`: a changed file is an error to review; otherwise it is
    /// just not used.
    fn team_known_hosts(
        &self,
        source: Source,
        strict: bool,
    ) -> Result<Vec<spelaion_ssh::KnownHostsFile>, ResolveError> {
        let mut files = Vec::new();
        for config in self.folders_for(source) {
            let Some(root) = config.workspace_root.as_deref() else {
                continue;
            };
            if !self.trust.is_trusted(root) {
                continue;
            }
            let file = config.team_known_hosts()?;
            match self.trust.check_known_hosts(root, file.as_ref()) {
                Ok(()) => files.extend(file),
                Err(change) if strict => {
                    return Err(ResolveError::Changed {
                        root: root.to_path_buf(),
                        change,
                    });
                }
                Err(_) => {}
            }
        }
        Ok(files)
    }

    /// Hops ready to open: variables substituted, key paths resolved against `base` and
    /// passwords read (keychain entries named by [`tunnel_account`]).
    fn resolve_tunnel(
        &self,
        owner: &Config,
        name: &str,
        source: Source,
        file: &TunnelFile,
        base: &Path,
        errors_at: &Path,
    ) -> Result<ResolvedTunnel, ResolveError> {
        let mut hops = Vec::with_capacity(file.hops.len());
        for (i, hop) in file.hops.iter().enumerate() {
            hops.push(ResolvedHop {
                host: self.expand(errors_at, &hop.host)?,
                port: hop.port.unwrap_or(22),
                user: self.expand(errors_at, &hop.user)?,
                auth: hop.auth.clone(),
                identity_file: hop
                    .identity_file
                    .as_deref()
                    .map(|f| self.expand(errors_at, f))
                    .transpose()?
                    // Empty, as the editor's field, names no key.
                    .filter(|f| !f.trim().is_empty())
                    .map(|f| resolve_path(&f, base)),
                password: self.password(
                    errors_at,
                    hop.password.as_ref(),
                    &tunnel_account(owner, source, name, i),
                    (owner, source),
                )?,
                command: hop.command.clone(),
            });
        }
        let proxy = match &file.proxy {
            None => None,
            Some(proxy) => Some(ResolvedProxy {
                kind: proxy.kind,
                host: self.expand(errors_at, &proxy.host)?,
                port: proxy.port,
                user: proxy
                    .user
                    .as_deref()
                    .map(|user| self.expand(errors_at, user))
                    .transpose()?,
                password: self.password(
                    errors_at,
                    proxy.password.as_ref(),
                    &proxy_account(owner, source, name),
                    (owner, source),
                )?,
            }),
        };
        let ssm = match &file.ssm {
            None => None,
            Some(ssm) => {
                let text = |v: &Option<String>| -> Result<Option<String>, ResolveError> {
                    v.as_deref()
                        .map(|v| self.expand(errors_at, v))
                        .transpose()
                        .map(|v| v.filter(|v| !v.trim().is_empty()))
                };
                Some(ResolvedSsm {
                    target: self.expand(errors_at, &ssm.target)?,
                    region: text(&ssm.region)?,
                    profile: text(&ssm.profile)?,
                    aws: text(&ssm.aws)?,
                })
            }
        };
        Ok(ResolvedTunnel {
            name: name.to_string(),
            hops,
            known_hosts: Vec::new(),
            folder: match source {
                Source::Workspace => owner.workspace_root.clone(),
                Source::User => None,
            },
            options: TunnelSettings::of(file),
            proxy,
            ssm,
            before: None,
        })
    }

    /// What a profile runs before its route opens (ADR-076). A repository profile's program is
    /// refused when it is a file of `owner`'s folder.
    fn before(
        &self,
        owner: &Config,
        name: &str,
        source: Source,
        file: &TunnelFile,
        errors_at: &Path,
    ) -> Result<Option<ResolvedBefore>, ResolveError> {
        let folder = match source {
            Source::Workspace => owner.workspace_root.as_deref(),
            Source::User => None,
        };
        file.before
            .as_ref()
            .map(|before| {
                resolve_before(before, name, folder, &self.config.user.vars)
                    .map_err(|message| ConfigError::new(errors_at, message).into())
            })
            .transpose()
    }

    /// Substitutes variables; errors point at `file`.
    fn expand(&self, file: &Path, value: &str) -> Result<String, ResolveError> {
        expand(value, &self.config.user.vars, &|name| {
            self.backend.env(name)
        })
        .map_err(|message| ConfigError::new(file, message).into())
    }

    /// The password `spec` gives. `layer` is the folder's configuration and the layer the file
    /// belongs to: a named keychain reference reads the entry [`named_account`] gives for it,
    /// never a name the file chose outside its own layer (ADR-111).
    fn password(
        &self,
        file: &Path,
        spec: Option<&SecretSpec>,
        default_account: &str,
        layer: (&Config, Source),
    ) -> Result<Password, ResolveError> {
        let Some(spec) = spec else {
            return Ok(Password::None);
        };
        let reference: SecretRef = spec
            .secret
            .parse()
            .map_err(|message: String| ConfigError::new(file, message))?;
        let value = match &reference {
            SecretRef::Prompt => return Ok(Password::Prompt { save_to: None }),
            SecretRef::Keychain(name) => {
                let account = match name {
                    None => default_account.to_string(),
                    Some(name) => named_account(layer.0, layer.1, name)
                        .map_err(|message| ConfigError::new(file, message))?,
                };
                // Its own name, or the one before ADR-113 when only this folder could have
                // written that one.
                match crate::secrets::read_own(self.backend, layer.0, &account) {
                    Ok(Some(secret)) => secret,
                    // First time: ask and offer to store it.
                    Ok(None) => {
                        return Ok(Password::Prompt {
                            save_to: Some(account),
                        });
                    }
                    // No keychain at all (Linux without a Secret Service): asked like
                    // "prompt", with nowhere to remember it. A keychain that is there but
                    // fails (locked, refused) stays an error.
                    Err(_) if !self.backend.keychain_available() => {
                        return Ok(Password::Prompt { save_to: None });
                    }
                    Err(_) => {
                        return Err(ResolveError::SecretProvider {
                            provider: SecretProviderKind::Keychain,
                        });
                    }
                }
            }
            SecretRef::Env(var) => self.backend.env(var).ok_or(ResolveError::SecretProvider {
                provider: SecretProviderKind::Environment,
            })?,
            SecretRef::OnePassword(uri) => self
                .backend
                .run("op", &["read", uri])
                .map_err(|e| provider_failed(SecretProviderKind::OnePassword, &e))?,
            SecretRef::Command(command) => self
                .backend
                .run_shell(command)
                .map_err(|e| provider_failed(SecretProviderKind::Command, &e))?,
        };
        Ok(Password::Value(Secret::new(value)))
    }
}

/// A secret's command that gave no secret, as told to the user and to agents: only the kind
/// of provider, and whether it ran out of time, never its reference, diagnostic or output.
pub(crate) fn provider_failed(provider: SecretProviderKind, error: &CommandError) -> ResolveError {
    match error {
        CommandError::Failed(_) => ResolveError::SecretProvider { provider },
        CommandError::TimedOut { limit, stopped } => ResolveError::SecretProviderTimedOut {
            provider,
            limit: *limit,
            stopped: *stopped,
        },
    }
}
