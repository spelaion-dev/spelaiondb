//! Version-controlled SpelaionDB configuration (ADR-009).
//!
//! - **Repository** (`.spelaion/connections/`, `.spelaion/tunnels/`): shared in git, without
//!   secrets. One TOML file per connection or tunnel; subdirectories are folders.
//! - **User** (personal configuration directory): `user.toml` with personal variables
//!   (`${user.…}`) and personal connections that never go to git.
//!
//! Secrets are stored by reference (`keychain`, `env:`, `op://`, `cmd:`, `prompt`) and are
//! only resolved when connecting. A repository's connections require trusting it before
//! anything is resolved ([`TrustStore`]).

mod accounts;
mod agent_functions;
pub mod atomic_file;
mod beekeeper;
mod before;
mod check;
mod conn_url;
mod connection_transfer;
mod connections_file;
mod copy;
mod datagrip;
mod dbeaver;
mod definition;
mod draft;
mod edit;
mod engine_change;
pub mod engine_options;
mod error;
mod folders;
mod google;
mod heidisql;
mod identity;
mod import;
mod import_sources;
mod linux_dirs;
mod load;
mod masking;
pub mod mcp_clients;
mod migrate;
mod model;
mod name_pattern;
mod pgadmin;
mod programs;
pub mod reference;
mod relocate;
mod renewal;
mod resolve;
mod secrets;
mod settings_files;
mod tableplus;
// The smoke builds' keychain in a file (SDB-538): installable only with `test-keychain`.
#[cfg(any(test, feature = "test-keychain"))]
mod test_keychain;
mod trust;
mod tunnel_draft;
mod types;
mod types_edit;
mod vars;
mod workbench;

pub use accounts::{
    connection_account, key_passphrase_account, named_account, proxy_account, tunnel_account,
};
pub use agent_functions::{
    FunctionEntry, MAX_AGENT_FUNCTION, MAX_AGENT_FUNCTIONS, check_agent_functions,
};
pub use beekeeper::{BeekeeperError, beekeeper_dir, read_beekeeper};
pub use before::{BeforeProgram, INSIDE_REPOSITORY, ResolvedBefore, is_inside};
pub use check::{Finding, Severity, check_workspace, personal_waiver_notes};
pub use conn_url::{UrlConnection, UrlError, parse_connection_url};
pub use connection_transfer::{
    ConnectionsExported, ImportItem, ImportResult, ItemKind, ItemOutcome, ItemState, TransferError,
    export_connections, import_connections, preview_connections_import, read_connections_file,
};
pub use connections_file::{
    CONNECTIONS_FILE_MAX, CONNECTIONS_FILE_VERSION, ConnectionsFileError, EXPORT_PASSWORD_MIN,
};
pub use copy::{
    ClipboardConnection, Duplicated, MAX_CLIPBOARD_TEXT, Pasted, connection_clipboard_text,
    duplicate_connection, paste_connection,
};
pub use datagrip::{DatagripError, datagrip_dirs, jetbrains_dir, read_datagrip};
pub use dbeaver::{DbeaverError, dbeaver_workspace, read_dbeaver};
pub use definition::ConnectionDefinition;
pub use draft::{
    CloudToken, ConnectionDraft, ConnectionField, ConnectionNameCheck, FieldProblem, FieldReason,
    FunctionEntryProblem, KubernetesDraft, PasswordChoice, SessionDraft, add_connection,
    connection_name_taken, connection_password_stored, connection_revision, connections_dir,
    delete_connection, edited_connection_name_taken, function_entry_problems, normalize_tags, slug,
    update_connection, update_connection_at_revision,
};
pub use edit::{
    CONNECTION_SCHEMA_URL, create_connection, remove_value, set_tunnel_ports, set_user_masking,
    set_user_vars, set_value,
};
pub use engine_change::EngineChange;
pub use error::{ConfigError, ProblemKind, ResolveError, SecretProviderKind};
pub use folders::personal_connection_profiles;
pub use google::{FIRESTORE_HOST, GOOGLE_PORT, SPANNER_HOST, firestore_database_ok};
pub(crate) use google::{check_firestore, check_spanner, googles_own};
pub use heidisql::{HeidiSqlError, heidisql_has_registry, read_heidisql, read_heidisql_registry};
pub use identity::{ConnectionKey, canonical_folder, folder_scope, repository_scope};
pub use import::{
    DuplicateAction, ImportClient, ImportPlan, ImportedConnection, ImportedPassword, ImportedProxy,
    ImportedSsh, ImportedTls, KeychainItem, SavedSecrets, TargetFolder, find_duplicate,
    import_names, import_plan, read_stored_passwords, replacement_draft,
};
pub use import_sources::{
    IMPORT_CLIENTS, ImportPlaces, ImportRead, ImportReadError, ImportSourceState, import_source,
    read_import,
};
pub use load::{
    CONNECTION_TYPES_FILE, Config, ConnectionEntry, ConnectionId, PlainTextError, Source,
    TunnelEntry, TypesLayer, WORKSPACE_DIR, check_plain_text, default_user_dir, ensure_private_dir,
    find_workspace, is_hidden_char, load, load_to_save, valid_type_id, workspace_dir,
};
pub use masking::{MASK_EVERYTHING, MaskingRules, check_pattern, check_patterns};
pub use migrate::{LEGACY_WORKSPACE_DIR, legacy_user_dir, migrate_user_dir, state_db};
pub use model::{
    BeforeConfig, ConnectionFile, ConnectionTypeConfig, ConnectionTypesFile, Engine, HopConfig,
    IsolationLevel, KubernetesConfig, KubernetesProfileConfig, MAX_EXTERNAL_ENGINE, MaskingConfig,
    McpConfig, PoolerMode, ProxyConfig, ProxyType, SCHEMA_VERSION, SecretSpec, SessionConfig,
    SshAuth, SsmConfig, TlsConfig, TlsModeConfig, Tone, TunnelFile, TunnelPreferences, UserFile,
    UserMasking, WritePolicy, check_external_engine, check_localdb_name, engine_kind_base,
    localdb_instance,
};
pub use name_pattern::{
    DEFAULT_NAME_PATTERN, MAX_NAME_PATTERN, NAME_VARIABLES, NamePattern, NamePatternError,
    NameValues,
};
pub use pgadmin::{PgadminError, pgadmin_dir, read_pgadmin};
pub use programs::{
    PROGRAM_TEXT_SHOWN, ProgramKind, RepositoryProgram, RepositoryPrograms, UnreadFile,
    repository_programs,
};
pub use relocate::{
    Moved, MovedFolder, connection_folders, connection_move_target, create_folder, delete_folder,
    folder_move_target, move_connection, move_folder,
};
pub use renewal::{PasswordRenewal, RenewalError};
pub use resolve::{
    LocalPort, OtherDatabases, Password, ResolvedConnection, ResolvedHop, ResolvedKubernetes,
    ResolvedProxy, ResolvedSession, ResolvedSsm, ResolvedTunnel, Resolver, TunnelSettings,
};
pub use secrets::{
    CommandError, KEYCHAIN_NOT_KEPT, KEYCHAIN_SERVICE, KEYCHAIN_UNAVAILABLE, KeychainState,
    SECRET_COMMAND_LIMIT, SecretBackend, SecretRef, SystemBackend, SystemBackendWithLimit,
    forget_key_passphrase, key_passphrase_remembered, remember_key_passphrase,
    remembered_key_passphrase, stop_said,
};
pub use settings_files::{
    PERSONAL_FILE_MAX, PersonalFiles, PersonalFilesBefore, PersonalFilesPlan, apply_personal_files,
    plan_personal_files, read_personal_files,
};
pub use tableplus::{TableplusError, read_tableplus, tableplus_dir};
#[cfg(feature = "test-keychain")]
pub use test_keychain::use_test_keychain;
pub use trust::{
    CONNECTION_TYPES_ITEM, FieldChange, ItemChange, KNOWN_HOSTS_ITEM, TrustStore, connection_item,
    team_known_hosts, tunnel_item,
};
pub use tunnel_draft::{
    BeforeDraft, HopDraft, KubernetesProfileDraft, ProxyDraft, SsmDraft, StoredTunnelPasswords,
    TUNNEL_SCHEMA_URL, TunnelDraft, TunnelDraftOptions, TunnelPasswords, add_tunnel, delete_tunnel,
    hop_key_path, tunnel_passwords_stored, tunnel_revision, tunnel_users, tunnels_dir,
    update_tunnel, update_tunnel_at_revision,
};
pub use types::{ConnectionType, ConnectionTypes, PRODUCTION, Safeguards, Waivers, type_id};
pub use types_edit::{
    WaivedQuestion, remove_personal_type, set_personal_type, set_personal_waiver,
};
pub use vars::{expand as expand_variables, home_dir};
pub use workbench::{WorkbenchError, WorkbenchPasswords, read_workbench, workbench_dir};

/// JSON Schema of each file type, for validation and autocompletion in the editor.
/// They are stored in `schema/` and a test checks they are up to date.
pub fn json_schemas() -> Vec<(&'static str, serde_json::Value)> {
    let to_json = |s: schemars::Schema| serde_json::to_value(s).expect("schema serializable");
    vec![
        ("connection", to_json(schemars::schema_for!(ConnectionFile))),
        ("tunnel", to_json(schemars::schema_for!(TunnelFile))),
        ("user", to_json(schemars::schema_for!(UserFile))),
        (
            "connection-types",
            to_json(schemars::schema_for!(ConnectionTypesFile)),
        ),
    ]
}
