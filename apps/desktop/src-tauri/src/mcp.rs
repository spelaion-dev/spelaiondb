//! The MCP server page (ADR-033): a thin adapter. The core finds the clients' files, computes
//! and writes the change, and decides what agents may do; these commands only carry it.

use spelaion_desktop_macros::command;
use std::path::PathBuf;
use std::sync::Arc;

use spelaion_config::mcp_clients::{
    self, CliSource, ClientEnv, InstallState, McpClient, Os, ServerCommand,
};
use spelaion_config::{Config, TrustStore};
use tauri::State;

use crate::dto::*;
use crate::{AppState, CmdResult};

/// The `spelaiondb` the clients will run: `SPELAION_CLI`, the one installed next to the app,
/// or the first on the PATH that stays when the app closes.
fn cli() -> Option<(PathBuf, CliSource)> {
    let exe = std::env::current_exe().ok();
    let chosen = std::env::var_os(mcp_clients::CLI_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    // An AppImage's start says there where it is while the app is open. Started from a folder that
    // a person took out of one, only the first is set, and that folder stays.
    let appdir = std::env::var_os("APPDIR").map(PathBuf::from);
    let appdir = appdir.filter(|_| std::env::var_os("APPIMAGE").is_some());
    mcp_clients::find_cli(
        exe.as_deref(),
        chosen.as_deref(),
        std::env::var_os("PATH").as_deref(),
        appdir.as_deref(),
        Os::current(),
    )
}

fn env() -> CmdResult<ClientEnv> {
    ClientEnv::system().ok_or_else(|| "the home folder cannot be found".to_string())
}

fn client(id: &str) -> CmdResult<McpClient> {
    McpClient::parse(id).ok_or_else(|| format!("unknown AI client {id:?}"))
}

/// The command to install, if there is a `spelaiondb` that lasts.
fn installable() -> Option<ServerCommand> {
    cli().map(|(path, _)| ServerCommand::new(&path))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> CmdResult<T> + Send + 'static,
) -> CmdResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

/// Every AI client: its file, whether our server is there, and its manual configuration.
#[command]
pub async fn mcp_clients() -> CmdResult<McpClientsItem> {
    blocking(|| {
        let env = env()?;
        let found = cli();
        // Without the binary, the manual configuration names the bare command.
        let command = found.as_ref().map_or_else(
            || ServerCommand::new(std::path::Path::new("spelaiondb")),
            |(path, _)| ServerCommand::new(path),
        );
        let clients = McpClient::ALL
            .into_iter()
            .map(|client| {
                let path = mcp_clients::config_path(client, &env);
                let (state, problem) = match mcp_clients::install_state(client, &path, &command) {
                    InstallState::NoFile => (McpInstallStateItem::NoFile, None),
                    InstallState::NotInstalled => (McpInstallStateItem::NotInstalled, None),
                    InstallState::Installed => (McpInstallStateItem::Installed, None),
                    InstallState::Different => (McpInstallStateItem::Different, None),
                    InstallState::Fleeting => (McpInstallStateItem::Fleeting, None),
                    InstallState::Unreadable(why) => (McpInstallStateItem::Unreadable, Some(why)),
                };
                McpClientItem {
                    id: client.id().into(),
                    name: client.name().into(),
                    path: path.display().to_string(),
                    state,
                    problem,
                    manual_config: mcp_clients::manual_config(client, &command),
                    manual_language: match client {
                        McpClient::Codex => McpConfigLanguageItem::Toml,
                        McpClient::ClaudeDesktop
                        | McpClient::ClaudeCode
                        | McpClient::Cursor
                        | McpClient::Windsurf
                        | McpClient::Antigravity => McpConfigLanguageItem::Json,
                    },
                    add_command: (client == McpClient::ClaudeCode)
                        .then(|| mcp_clients::claude_code_command(&command, Os::current())),
                }
            })
            .collect();
        Ok(McpClientsItem {
            cli: found.map(|(path, source)| McpCliItem {
                path: path.display().to_string(),
                source: source.into(),
            }),
            clients,
        })
    })
    .await
}

/// The page's state at the right of its header (ADR-104): how many clients have the server and
/// when one last called it, decided by the core.
#[command]
pub async fn mcp_server_state(state: State<'_, AppState>) -> CmdResult<McpServerStateItem> {
    let env = env()?;
    let command = cli().map_or_else(
        || ServerCommand::new(std::path::Path::new("spelaiondb")),
        |(path, _)| ServerCommand::new(&path),
    );
    spelaion_core::mcp_server_state(env, command, &state.history)
        .await
        .map(McpServerStateItem::from)
        .map_err(|e| e.to_string())
}

/// The change that leaves one client well set up, to show before writing it: our server, or
/// without our entry when it cannot start and there is no command to replace it with.
#[command]
pub async fn mcp_plan_install(client_id: String) -> CmdResult<McpInstallPlanItem> {
    blocking(move || {
        let client = client(&client_id)?;
        let path = mcp_clients::config_path(client, &env()?);
        let plan = mcp_clients::plan_change(client, &path, installable().as_ref())
            .map_err(|e| e.to_string())?;
        Ok(McpInstallPlanItem {
            client: client.id().into(),
            path: path.display().to_string(),
            creates: plan.before.is_none(),
            removes: plan.removes,
            fingerprint: plan.fingerprint(),
            diff: plan.diff().into_iter().map(McpDiffLineItem::from).collect(),
        })
    })
    .await
}

/// Writes the change the user was shown, and nothing else (the core checks the fingerprint).
#[command]
pub async fn mcp_apply_install(
    client_id: String,
    fingerprint: String,
) -> CmdResult<McpInstallDoneItem> {
    blocking(move || {
        let client = client(&client_id)?;
        let path = mcp_clients::config_path(client, &env()?);
        let backup = mcp_clients::apply_shown(client, &path, installable().as_ref(), &fingerprint)
            .map_err(|e| e.to_string())?;
        Ok(McpInstallDoneItem {
            backup: backup.map(|b| b.display().to_string()),
        })
    })
    .await
}

#[command]
pub async fn mcp_settings(state: State<'_, AppState>) -> CmdResult<McpSettingsItem> {
    let (read_only, format) = state
        .history
        .mcp_settings()
        .await
        .map_err(|e| e.to_string())?;
    Ok(McpSettingsItem {
        read_only,
        output_format: format.into(),
    })
}

/// Read-only mode for every agent (ADR-033): `spelaiondb mcp` reads it on every call.
#[command]
pub async fn set_mcp_read_only(read_only: bool, state: State<'_, AppState>) -> CmdResult<()> {
    state
        .history
        .set_mcp_read_only(read_only)
        .await
        .map_err(|e| e.to_string())
}

/// The configuration that holds `connection`: its open folder's (ADR-075), or the one shown
/// for a personal connection, which every folder's configuration has.
async fn config_of(
    state: &AppState,
    connection: &crate::dto::ConnectionKeyItem,
) -> CmdResult<Arc<Config>> {
    match &connection.folder {
        None => Ok(state.config().await),
        Some(folder) => state
            .open_configs()
            .await
            .into_iter()
            .find(|config| spelaion_config::repository_scope(config) == *folder)
            .ok_or_else(|| "the folder of this connection is not open any more".to_string()),
    }
}

/// Changes only the local write restriction of one folder's connection, in the workspace that
/// the user was shown: another folder's connection of the same id keeps its own (ADR-075).
#[command]
pub async fn set_mcp_connection_read_only(
    connection: crate::dto::ConnectionKeyItem,
    workspace: String,
    read_only: bool,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let config = config_of(&state, &connection).await?;
    let id = crate::connection_in(&config, &connection)?;
    let entry = config
        .connection(&id)
        .ok_or_else(|| format!("unknown connection: {}", connection.id))?;
    if !entry.file_path.is_file()
        || spelaion_core::agent_workspace(&config, entry.id.source).as_deref()
            != Some(workspace.as_str())
    {
        return Err("the workspace has changed or cannot be read".into());
    }
    state
        .history
        .set_mcp_connection_read_only(workspace, entry.id.to_string(), read_only)
        .await
        .map_err(|e| e.to_string())
}

#[command]
pub async fn set_mcp_output_format(
    format: ToolOutputItem,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_mcp_output_format(format.into())
        .await
        .map_err(|e| e.to_string())
}

/// What agents can do on every open folder's connections, each under its folder as that
/// folder decides it, then the personal ones (ADR-033, ADR-075 point 9; decided by the core).
#[command]
pub async fn mcp_access(state: State<'_, AppState>) -> CmdResult<Vec<McpAccessGroupItem>> {
    state.reload().await;
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    let open = state.open_configs().await;
    let shown = state.config().await;
    Ok(
        spelaion_core::agents_by_folder(&open, &shown, &trust, &state.history)
            .await
            .into_iter()
            .map(McpAccessGroupItem::from)
            .collect(),
    )
}

/// The MCP activity the filter keeps, newest first (ADR-033); secrets masked by the core.
#[command]
pub async fn audit_events(
    filter: AuditFilterItem,
    offset: u32,
    limit: u32,
    state: State<'_, AppState>,
) -> CmdResult<AuditPageItem> {
    let (records, total) = state
        .history
        .audit_events(filter.into(), limit.min(1000) as usize, offset as usize)
        .await
        .map_err(|e| e.to_string())?;
    Ok(AuditPageItem {
        events: records.into_iter().map(AuditEventItem::from).collect(),
        total,
    })
}

#[command]
pub async fn audit_tools(state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    state.history.audit_tools().await.map_err(|e| e.to_string())
}

/// The folders the MCP activity records (ADR-075), for the Activity tab's filter.
#[command]
pub async fn audit_folders(state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    state
        .history
        .audit_folders()
        .await
        .map_err(|e| e.to_string())
}

/// The functions agents were refused because they are not on the list (ADR-072, point 7),
/// per connection and function, among the calls `filter` keeps: the core counts them.
#[command]
pub async fn audit_refused_functions(
    filter: AuditFilterItem,
    state: State<'_, AppState>,
) -> CmdResult<Vec<RefusedFunctionItem>> {
    state
        .history
        .audit_refused_functions(filter.into())
        .await
        .map(|counts| counts.into_iter().map(RefusedFunctionItem::from).collect())
        .map_err(|e| e.to_string())
}

/// The latest `spelaiondb mcp` processes and their calls.
#[command]
pub async fn audit_sessions(state: State<'_, AppState>) -> CmdResult<Vec<AuditSessionItem>> {
    state
        .history
        .audit_sessions(200)
        .await
        .map(|sessions| sessions.into_iter().map(AuditSessionItem::from).collect())
        .map_err(|e| e.to_string())
}

/// Writes the activity the filter keeps to a file the user chose; the core masks secrets and
/// writes it. Returns how many events were written.
#[command]
pub async fn export_audit(
    filter: AuditFilterItem,
    format: AuditFormatItem,
    path: String,
    state: State<'_, AppState>,
) -> CmdResult<u32> {
    let entries = state
        .history
        .audit_all(filter.into())
        .await
        .map_err(|e| e.to_string())?;
    let format = match format {
        AuditFormatItem::Csv => spelaion_core::audit::AuditFormat::Csv,
        AuditFormatItem::Json => spelaion_core::audit::AuditFormat::Json,
    };
    let count = entries.len();
    crate::jobs::write_listed(&state.jobs, crate::jobs::JobKind::Export, move || {
        spelaion_core::audit::export_audit(&entries, format, std::path::Path::new(&path))
            .map_err(|e| format!("could not write {path}: {e}"))
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

/// Empties the MCP activity log, leaving a record that it was cleared (done by the core).
#[command]
pub async fn clear_audit(state: State<'_, AppState>) -> CmdResult<u32> {
    state
        .history
        .clear_audit()
        .await
        .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
        .map_err(|e| e.to_string())
}
