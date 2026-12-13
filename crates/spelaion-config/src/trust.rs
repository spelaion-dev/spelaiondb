//! Repository trust, like VS Code's "workspace trust", pinned to content (ADR-022).
//!
//! The configuration of a cloned repository was written by someone else. If it could
//! resolve secrets without permission, a connection with `host = "attacker.com"` and
//! `password = { secret = "env:AWS_SECRET_ACCESS_KEY" }` would be enough to steal them. So,
//! until the user trusts the repository, its connections neither resolve secrets nor run
//! commands. Personal configuration does not need this: the user wrote it.
//!
//! Trusting is not forever: it records a snapshot of every connection and tunnel in the
//! repository (every field but the display name), of the team's SSH server keys
//! (`.spelaion/known_hosts`) and of the team's connection types (ADR-029: every type and its
//! name and safeguards, not its badge's tone or description). A `git pull` that changes one, or adds a new one, stops it from
//! being used until the user has seen the change and accepted it.
//!
//! Moving a repository connection to another folder through the app takes its pin to the new
//! identifier as it was ([`TrustStore::move_connection`]): a move is never a review.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::ConfigError;
use crate::load::{Config, ConnectionEntry, ConnectionId, Source, TunnelEntry, TypesLayer};
use crate::model::{ConnectionFile, ConnectionTypesFile, TunnelFile};

/// Format of `trusted-workspaces.toml` with snapshots.
const VERSION: u32 = 2;

#[derive(Debug, Default, Serialize, Deserialize)]
struct TrustFile {
    /// Missing (0) in files written before ADR-022, which trusted by path only.
    #[serde(default)]
    version: u32,
    #[serde(default)]
    trusted: BTreeSet<PathBuf>,
    /// Trusted before ADR-022 and not loaded since: their snapshots are taken the next time
    /// the app or `spelaiondb trust` loads them ([`TrustStore::adopt`]).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    legacy: BTreeSet<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pinned: Vec<Pinned>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pinned {
    root: PathBuf,
    item: String,
    fields: BTreeMap<String, String>,
}

type Snapshot = BTreeMap<String, String>;

/// Repositories the user trusts, and what each of their items looked like when trusted.
/// Stored in the user's configuration directory: a repository cannot write it.
#[derive(Debug, Clone)]
pub struct TrustStore {
    path: PathBuf,
    trusted: BTreeSet<PathBuf>,
    legacy: BTreeSet<PathBuf>,
    pins: BTreeMap<(PathBuf, String), Snapshot>,
}

/// One field of a repository item, before (as trusted) and after (as it is now). `None`:
/// the field is not set. Repository files hold secret references, never secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldChange {
    pub field: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// A repository connection or tunnel that is not as the user trusted it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemChange {
    /// `connection:<id>` or `tunnel:<name>`: what [`TrustStore::accept`] takes.
    pub item: String,
    /// It did not exist when the repository was trusted.
    pub new: bool,
    pub fields: Vec<FieldChange>,
}

impl fmt::Display for ItemChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, name) = match self.item.split_once(':') {
            Some(parts) => parts,
            None if self.item == KNOWN_HOSTS_ITEM => ("file", ".spelaion/known_hosts"),
            None if self.item == CONNECTION_TYPES_ITEM => {
                ("file", ".spelaion/connection-types.toml")
            }
            None => ("item", self.item.as_str()),
        };
        if self.new {
            return write!(
                f,
                "the {kind} {name} is new in the repository since you trusted it"
            );
        }
        write!(
            f,
            "the {kind} {name} changed in the repository since you trusted it: "
        )?;
        for (i, change) in self.fields.iter().enumerate() {
            if i > 0 {
                f.write_str("; ")?;
            }
            let shown = |value: &Option<String>| value.clone().unwrap_or_else(|| "(none)".into());
            write!(
                f,
                "{} {} → {}",
                change.field,
                shown(&change.before),
                shown(&change.after)
            )?;
        }
        Ok(())
    }
}

/// The key of the team's SSH server keys in the trust file.
pub const KNOWN_HOSTS_ITEM: &str = "known_hosts";

/// The key of the team's connection types in the trust file (ADR-029).
pub const CONNECTION_TYPES_ITEM: &str = "connection_types";

/// The team's SSH server keys, reviewed in git (ADR-022).
pub fn team_known_hosts(root: &Path) -> PathBuf {
    crate::load::workspace_dir(root).join("known_hosts")
}

/// The key of a repository connection in the trust file.
pub fn connection_item(id: &ConnectionId) -> String {
    format!("connection:{id}")
}

/// The key of a repository tunnel in the trust file.
pub fn tunnel_item(name: &str) -> String {
    format!("tunnel:{name}")
}

/// What is compared: every field but the display name, flattened (`tls.mode`,
/// `hops.0.host`…). Comments and formatting are not part of it.
fn connection_snapshot(file: &ConnectionFile) -> Snapshot {
    let mut file = file.clone();
    file.name = None;
    flatten(toml::Value::try_from(file).unwrap_or(toml::Value::Table(Default::default())))
}

/// The team's connection types: one field per type and setting that decides something (its
/// name, which the user reads to tell environments apart, and every safeguard, written even
/// when off so a type that appears or disappears is a change). The badge's tone and the
/// description are left out: changing them needs no review (ADR-029).
fn connection_types_snapshot(file: &ConnectionTypesFile) -> Snapshot {
    let mut out = Snapshot::new();
    for (id, kind) in &file.types {
        let field = |name: &str| format!("types.{id}.{name}");
        if let Some(name) = &kind.name {
            out.insert(field("name"), name.clone());
        }
        out.insert(
            field("confirm_execution"),
            kind.confirm_execution.to_string(),
        );
        out.insert(
            field("confirm_data_changes"),
            kind.confirm_data_changes.to_string(),
        );
        out.insert(
            field("close_idle_after"),
            kind.close_idle_after.unwrap_or(0).to_string(),
        );
        // ADR-031's settings and ADR-071's, only when on: snapshots trusted before them stay
        // unchanged, and switching one on or off is still a change to review.
        for (name, on) in [
            ("manual_commit", kind.manual_commit),
            ("smart_commit", kind.smart_commit),
            ("confirm_agent_writes", kind.confirm_agent_writes),
        ] {
            if on {
                out.insert(field(name), "true".into());
            }
        }
        // ADR-081's idle transaction rollback, only when set: older snapshots stay unchanged,
        // and setting, changing or removing it is a change to review.
        if let Some(seconds) = kind.close_idle_transaction_after.filter(|s| *s > 0) {
            out.insert(field("close_idle_transaction_after"), seconds.to_string());
        }
        // ADR-051's masked columns, only when there are some: older snapshots stay unchanged,
        // and adding, changing or removing one is a change to review.
        if !kind.mask_columns.is_empty() {
            out.insert(field("mask_columns"), kind.mask_columns.join("\n"));
        }
    }
    out
}

/// The team's connection types as they are now: `None` without a file. A file that does not
/// load is one field with its error (no type of it is used then).
fn team_types_snapshot(config: &Config) -> Option<Snapshot> {
    match &config.team_types {
        TypesLayer::Absent => None,
        TypesLayer::Loaded { file, .. } => Some(connection_types_snapshot(file)),
        TypesLayer::Broken(e) => Some(Snapshot::from([("error".to_string(), e.message.clone())])),
    }
}

fn tunnel_snapshot(file: &TunnelFile) -> Snapshot {
    flatten(toml::Value::try_from(file).unwrap_or(toml::Value::Table(Default::default())))
}

/// One field per entry: `<hosts> <type>` (with `@cert-authority`/`@revoked` if present)
/// mapped to the key. Comments and blank lines do not count.
pub(crate) fn read_known_hosts(
    root: &Path,
) -> Result<Option<spelaion_ssh::KnownHostsFile>, ConfigError> {
    let path = team_known_hosts(root);
    spelaion_ssh::KnownHostsFile::read(path.clone())
        .map_err(|error| ConfigError::new(&path, format!("could not read team host keys: {error}")))
}

fn known_hosts_snapshot(file: &spelaion_ssh::KnownHostsFile) -> Snapshot {
    let mut out = Snapshot::new();
    for (base, key) in file.pin_fields() {
        let mut name = base.clone();
        let mut n = 2;
        while out.contains_key(&name) {
            name = format!("{base} #{n}");
            n += 1;
        }
        out.insert(name, key);
    }
    out
}

/// What trusting a repository pins of its team file. One that cannot be read or parsed pins
/// nothing: trusting the repository still works (broken lines are warnings, ADR-022), its SSH
/// connections fail until the file parses, and the file is then new, reviewed before use.
fn pinnable_known_hosts(
    read: &Result<Option<spelaion_ssh::KnownHostsFile>, ConfigError>,
) -> Option<Snapshot> {
    match read {
        Ok(file) => file.as_ref().map(known_hosts_snapshot),
        Err(_) => None,
    }
}

/// The missing file needs a distinct review, including when its pinned copy was empty.
fn missing_known_hosts() -> Snapshot {
    Snapshot::from([("file".into(), "removed".into())])
}

fn flatten(value: toml::Value) -> Snapshot {
    fn walk(prefix: &str, value: toml::Value, out: &mut Snapshot) {
        let key = |name: &str| {
            if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}.{name}")
            }
        };
        match value {
            toml::Value::Table(table) => {
                for (name, value) in table {
                    walk(&key(&name), value, out);
                }
            }
            toml::Value::Array(items) => {
                for (i, value) in items.into_iter().enumerate() {
                    walk(&key(&i.to_string()), value, out);
                }
            }
            toml::Value::String(text) => {
                out.insert(prefix.to_string(), text);
            }
            other => {
                out.insert(prefix.to_string(), other.to_string());
            }
        }
    }
    let mut out = Snapshot::new();
    walk("", value, &mut out);
    out
}

fn diff(item: String, before: Option<&Snapshot>, after: &Snapshot) -> Option<ItemChange> {
    let Some(before) = before else {
        let fields = after
            .iter()
            .map(|(field, value)| FieldChange {
                field: field.clone(),
                before: None,
                after: Some(value.clone()),
            })
            .collect();
        return Some(ItemChange {
            item,
            new: true,
            fields,
        });
    };
    let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let fields: Vec<FieldChange> = names
        .into_iter()
        .filter(|name| before.get(*name) != after.get(*name))
        .map(|name| FieldChange {
            field: name.clone(),
            before: before.get(name).cloned(),
            after: after.get(name).cloned(),
        })
        .collect();
    (!fields.is_empty()).then_some(ItemChange {
        item,
        new: false,
        fields,
    })
}

/// Held by [`TrustStore::update`] from its load to its save. Every change saves the whole
/// store, so two that overlap in this process would otherwise lose the first one: the second
/// writes back what it loaded before the first saved (SDB-276: trusting the repository right
/// before moving a connection lost the trust; a stale save after a revoke would undo it).
static UPDATES: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl TrustStore {
    /// Loads the store in `user_dir`, applies `change` (whose changes save it) and returns its
    /// result, with no other `update` of this process in between: each change starts from
    /// what every earlier one saved. Every change to the store goes through here; reading can
    /// use [`TrustStore::load`], since the file is always replaced whole.
    pub fn update<T, E: From<ConfigError>>(
        user_dir: &Path,
        change: impl FnOnce(&mut TrustStore) -> Result<T, E>,
    ) -> Result<T, E> {
        let _one_at_a_time = UPDATES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut trust = Self::load(user_dir)?;
        change(&mut trust)
    }

    pub fn load(user_dir: &Path) -> Result<Self, ConfigError> {
        let path = user_dir.join("trusted-workspaces.toml");
        let file = if path.is_file() {
            crate::load::parse_file::<TrustFile>(&path)?
        } else {
            TrustFile::default()
        };
        let legacy = if file.version < VERSION {
            // Trusted by path only: their content is taken as it is on the next load.
            file.trusted.clone()
        } else {
            file.legacy
        };
        let pins = file
            .pinned
            .into_iter()
            .map(|p| ((p.root, p.item), p.fields))
            .collect();
        Ok(Self {
            path,
            trusted: file.trusted,
            legacy,
            pins,
        })
    }

    /// The folder the store was loaded from, to load it again ([`TrustStore::load`]).
    pub(crate) fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new(""))
    }

    pub fn is_trusted(&self, root: &Path) -> bool {
        self.trusted.contains(&canonical(root))
    }

    /// Whether the store names `root` at all, exactly as written: trusted, trusted before
    /// ADR-022, or with an item pinned. A repository that is no longer on disk is still known
    /// here until its trust is revoked (ADR-113 reads an old keychain name only when no other
    /// known repository could have written it).
    pub(crate) fn knows(&self, root: &Path) -> bool {
        self.trusted.contains(root)
            || self.legacy.contains(root)
            || self.pins.keys().any(|(pinned, _)| pinned == root)
    }

    /// Trusts the repository open in `config` and records each of its items as it is now.
    /// Returns what changed since it was last trusted, if it was (for `spelaiondb trust`).
    pub fn trust(&mut self, config: &Config) -> Result<Vec<ItemChange>, ConfigError> {
        let root = workspace_root(config)?;
        let read = read_known_hosts(&root);
        let known_hosts = pinnable_known_hosts(&read);
        let changes = if self.trusted.contains(&root) && !self.legacy.contains(&root) {
            self.changes_with_hosts(config, &root, read.as_ref().map(|_| known_hosts.as_ref()))
        } else {
            Vec::new()
        };
        self.trusted.insert(root.clone());
        self.legacy.remove(&root);
        self.pin_all(&root, config, known_hosts);
        self.save()?;
        Ok(changes)
    }

    /// An initial trust prompt must not re-approve changes if trust was already granted.
    pub fn trust_if_untrusted(&mut self, config: &Config) -> Result<(), ConfigError> {
        let root = workspace_root(config)?;
        if !self.is_trusted(&root) {
            self.trust(config)?;
        }
        Ok(())
    }

    pub fn revoke(&mut self, root: &Path) -> Result<(), ConfigError> {
        let root = canonical(root);
        self.trusted.remove(&root);
        self.legacy.remove(&root);
        self.pins.retain(|(pinned, _), _| pinned != &root);
        self.save()
    }

    /// A repository trusted before ADR-022 gets its snapshots from its current content, as
    /// trust worked then. Returns whether anything was recorded.
    pub fn adopt(&mut self, config: &Config) -> Result<bool, ConfigError> {
        let Some(root) = config.workspace_root.as_deref().map(canonical) else {
            return Ok(false);
        };
        if !self.legacy.contains(&root) {
            return Ok(false);
        }
        let known_hosts = pinnable_known_hosts(&read_known_hosts(&root));
        self.legacy.remove(&root);
        self.pin_all(&root, config, known_hosts);
        self.save()?;
        Ok(true)
    }

    /// Records one item of the repository open in `config` as it is now: the user accepted
    /// its change, or wrote it through the app. An item that no longer exists is forgotten.
    pub fn accept(&mut self, config: &Config, item: &str) -> Result<(), ConfigError> {
        let root = workspace_root(config)?;
        match self.current(&root, config, item)? {
            Some(snapshot) => {
                self.pins.insert((root, item.to_string()), snapshot);
            }
            None => {
                self.pins.remove(&(root, item.to_string()));
            }
        }
        self.save()
    }

    /// Accept exactly the change presented to the user, in the same workspace.
    pub fn accept_reviewed(
        &mut self,
        config: &Config,
        reviewed_root: &Path,
        reviewed: &ItemChange,
    ) -> Result<(), ConfigError> {
        let root = workspace_root(config)?;
        if root != canonical(reviewed_root) || !self.is_trusted(&root) {
            return Err(ConfigError::new(
                &root,
                "the workspace changed; review again",
            ));
        }
        let key = (root.clone(), reviewed.item.clone());
        let current = self.current(&root, config, &reviewed.item)?;
        let snapshot = match current.as_ref() {
            Some(snapshot) => snapshot.clone(),
            None if reviewed.item == KNOWN_HOSTS_ITEM && self.pins.contains_key(&key) => {
                missing_known_hosts()
            }
            None => return Err(ConfigError::new(&root, "the item changed; review again")),
        };
        if diff(reviewed.item.clone(), self.pins.get(&key), &snapshot).as_ref() != Some(reviewed) {
            return Err(ConfigError::new(&root, "the item changed; review again"));
        }
        if let Some(snapshot) = current {
            self.pins.insert(key, snapshot);
        } else {
            self.pins.remove(&key);
        }
        self.save()
    }

    /// Pin the exact connection written by the user, not a subsequent disk revision.
    pub fn accept_connection_write(
        &mut self,
        config: &Config,
        id: &ConnectionId,
        file: &ConnectionFile,
    ) -> Result<(), ConfigError> {
        let root = workspace_root(config)?;
        if self.is_trusted(&root) {
            self.pins
                .insert((root, connection_item(id)), connection_snapshot(file));
            self.save()?;
        }
        Ok(())
    }

    /// Pin the exact tunnel written by the user, not a subsequent disk revision.
    pub fn accept_tunnel_write(
        &mut self,
        config: &Config,
        name: &str,
        file: &TunnelFile,
    ) -> Result<(), ConfigError> {
        let root = workspace_root(config)?;
        if self.is_trusted(&root) {
            self.pins
                .insert((root, tunnel_item(name)), tunnel_snapshot(file));
            self.save()?;
        }
        Ok(())
    }

    /// A repository connection the user moved to another folder through the app: what was
    /// pinned for it now belongs to its new identifier, as it was. Nothing is pinned from the
    /// file, so a move never adds trust: a connection as trusted stays usable, a changed one
    /// stays refused with the same difference to review, and a new one stays new. A pin left
    /// at the new identifier by an older connection is dropped, never inherited.
    pub fn move_connection(
        &mut self,
        config: &Config,
        from: &ConnectionId,
        to: &ConnectionId,
    ) -> Result<(), ConfigError> {
        let root = workspace_root(config)?;
        if from.source != Source::Workspace || to.source != Source::Workspace {
            return Err(ConfigError::new(
                &root,
                "only repository connections are pinned",
            ));
        }
        let old = (root.clone(), connection_item(from));
        let new = (root, connection_item(to));
        match self.pins.remove(&old) {
            Some(snapshot) => {
                self.pins.insert(new, snapshot);
            }
            None => {
                self.pins.remove(&new);
            }
        }
        self.save()
    }

    /// Record an edit only when its original connection was already trusted.
    pub fn accept_connection_edit(
        &mut self,
        config: &Config,
        id: &ConnectionId,
        file: &ConnectionFile,
    ) -> Result<(), ConfigError> {
        let root = workspace_root(config)?;
        let entry = config
            .connection(id)
            .ok_or_else(|| ConfigError::new(&root, "the connection no longer exists"))?;
        if self.is_trusted(&root) && self.check_connection(&root, entry).is_ok() {
            self.accept_connection_write(config, id, file)?;
        }
        Ok(())
    }

    /// Record an edit only when its original tunnel was already trusted.
    pub fn accept_tunnel_edit(
        &mut self,
        config: &Config,
        name: &str,
        file: &TunnelFile,
    ) -> Result<(), ConfigError> {
        let root = workspace_root(config)?;
        let entry = config
            .tunnels
            .iter()
            .find(|t| t.source == Source::Workspace && t.name == name)
            .ok_or_else(|| ConfigError::new(&root, "the tunnel no longer exists"))?;
        if self.is_trusted(&root) && self.check_tunnel(&root, entry).is_ok() {
            self.accept_tunnel_write(config, name, file)?;
        }
        Ok(())
    }

    /// Every repository item that is new or changed since the repository was trusted.
    pub fn changes(&self, config: &Config) -> Vec<ItemChange> {
        let Some(root) = config.workspace_root.as_deref().map(canonical) else {
            return Vec::new();
        };
        if !self.trusted.contains(&root) || self.legacy.contains(&root) {
            return Vec::new();
        }
        let known_hosts =
            read_known_hosts(&root).map(|file| file.as_ref().map(known_hosts_snapshot));
        self.changes_with_hosts(config, &root, known_hosts.as_ref().map(Option::as_ref))
    }

    fn changes_with_hosts(
        &self,
        config: &Config,
        root: &Path,
        known_hosts: Result<Option<&Snapshot>, &ConfigError>,
    ) -> Vec<ItemChange> {
        let mut items = self.items(root, config);
        let key = (root.to_path_buf(), KNOWN_HOSTS_ITEM.to_string());
        match known_hosts {
            Ok(Some(snapshot)) => items.push((key.1, snapshot.clone())),
            Ok(None) if self.pins.contains_key(&key) => items.push((key.1, missing_known_hosts())),
            Ok(None) => {}
            Err(error) => items.push((
                key.1,
                Snapshot::from([("file".into(), error.message.clone())]),
            )),
        }
        items
            .into_iter()
            .filter_map(|(item, snapshot)| {
                let pinned = self.pins.get(&(root.to_path_buf(), item.clone()));
                diff(item, pinned, &snapshot)
            })
            .collect()
    }

    /// Is this repository connection as the user trusted it? `Err` says what changed.
    pub(crate) fn check_connection(
        &self,
        root: &Path,
        entry: &ConnectionEntry,
    ) -> Result<(), ItemChange> {
        self.check(
            root,
            connection_item(&entry.id),
            connection_snapshot(&entry.file),
        )
    }

    /// Compare the exact team file the caller will use against the user's review.
    pub(crate) fn check_known_hosts(
        &self,
        root: &Path,
        file: Option<&spelaion_ssh::KnownHostsFile>,
    ) -> Result<(), ItemChange> {
        let key = (canonical(root), KNOWN_HOSTS_ITEM.to_string());
        let snapshot = match file {
            Some(file) => known_hosts_snapshot(file),
            None if self.pins.contains_key(&key) => missing_known_hosts(),
            None => return Ok(()),
        };
        self.check(root, key.1, snapshot)
    }

    /// Are the team's connection types as the user trusted them (ADR-029)? `Err` says what
    /// changed; a file that disappeared is a change too, since its types no longer apply.
    pub(crate) fn check_connection_types(
        &self,
        root: &Path,
        config: &Config,
    ) -> Result<(), ItemChange> {
        let root = canonical(root);
        let pinned = self
            .pins
            .contains_key(&(root.clone(), CONNECTION_TYPES_ITEM.to_string()));
        match team_types_snapshot(config) {
            Some(snapshot) => self.check(&root, CONNECTION_TYPES_ITEM.into(), snapshot),
            None if pinned => self.check(&root, CONNECTION_TYPES_ITEM.into(), Snapshot::new()),
            None => Ok(()),
        }
    }

    /// Is this repository tunnel as the user trusted it? `Err` says what changed.
    pub(crate) fn check_tunnel(&self, root: &Path, entry: &TunnelEntry) -> Result<(), ItemChange> {
        self.check(root, tunnel_item(&entry.name), tunnel_snapshot(&entry.file))
    }

    fn check(&self, root: &Path, item: String, snapshot: Snapshot) -> Result<(), ItemChange> {
        let root = canonical(root);
        // Not adopted yet: trusted by path, as before ADR-022.
        if self.legacy.contains(&root) {
            return Ok(());
        }
        let pinned = self.pins.get(&(root, item.clone()));
        match diff(item, pinned, &snapshot) {
            Some(change) => Err(change),
            None => Ok(()),
        }
    }

    /// The repository's items with their snapshots, plus the team's connection types as empty
    /// when the file was trusted and is gone now, so that removing it is a change too.
    fn items(&self, root: &Path, config: &Config) -> Vec<(String, Snapshot)> {
        let mut items = repository_items(config);
        let types_pinned = self
            .pins
            .contains_key(&(root.to_path_buf(), CONNECTION_TYPES_ITEM.to_string()));
        if types_pinned && !items.iter().any(|(item, _)| item == CONNECTION_TYPES_ITEM) {
            items.push((CONNECTION_TYPES_ITEM.to_string(), Snapshot::new()));
        }
        items
    }

    fn current(
        &self,
        root: &Path,
        config: &Config,
        item: &str,
    ) -> Result<Option<Snapshot>, ConfigError> {
        if item == KNOWN_HOSTS_ITEM {
            return Ok(read_known_hosts(root)?.as_ref().map(known_hosts_snapshot));
        }
        Ok(self
            .items(root, config)
            .into_iter()
            .find(|(key, _)| key == item)
            .map(|(_, snapshot)| snapshot))
    }

    fn pin_all(&mut self, root: &Path, config: &Config, known_hosts: Option<Snapshot>) {
        self.pins.retain(|(pinned, _), _| pinned != root);
        let known_hosts = known_hosts.map(|snapshot| (KNOWN_HOSTS_ITEM.to_string(), snapshot));
        for (item, snapshot) in repository_items(config).into_iter().chain(known_hosts) {
            self.pins.insert((root.to_path_buf(), item), snapshot);
        }
    }

    fn save(&self) -> Result<(), ConfigError> {
        let file = TrustFile {
            version: VERSION,
            trusted: self.trusted.clone(),
            legacy: self.legacy.clone(),
            pinned: self
                .pins
                .iter()
                .map(|((root, item), fields)| Pinned {
                    root: root.clone(),
                    item: item.clone(),
                    fields: fields.clone(),
                })
                .collect(),
        };
        let content = toml::to_string_pretty(&file)
            .map_err(|e| ConfigError::new(&self.path, e.to_string()))?;
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ConfigError::new(parent, e.to_string()))?;
        }
        // Atomic, so an interruption never leaves a half-written store (which would fail to
        // load); owner-only when new, and an existing store keeps its mode and its link.
        crate::atomic_file::replace(
            &self.path,
            content.as_bytes(),
            crate::atomic_file::NewFileMode::OwnerOnly,
        )
        .map_err(|e| ConfigError::new(&self.path, e.to_string()))
    }
}

fn workspace_root(config: &Config) -> Result<PathBuf, ConfigError> {
    config
        .workspace_root
        .as_deref()
        .map(canonical)
        .ok_or_else(|| ConfigError::new(&config.user_dir, "no repository is open"))
}

/// The repository's connections and tunnels, with their snapshots.
fn repository_items(config: &Config) -> Vec<(String, Snapshot)> {
    let connections = config
        .connections
        .iter()
        .filter(|c| c.id.source == Source::Workspace)
        .map(|c| (connection_item(&c.id), connection_snapshot(&c.file)));
    let tunnels = config
        .tunnels
        .iter()
        .filter(|t| t.source == Source::Workspace)
        .map(|t| (tunnel_item(&t.name), tunnel_snapshot(&t.file)));
    let types =
        team_types_snapshot(config).map(|snapshot| (CONNECTION_TYPES_ITEM.to_string(), snapshot));
    connections.chain(tunnels).chain(types).collect()
}

/// Canonical path, so that `C:\repo` and `c:/repo/./` are the same repository.
pub(crate) fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}
