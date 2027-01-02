//! A person approves an agent's write in the app (ADR-071, points 5, 10 and 11): a thin adapter
//! over the core's `Approvals`. The core holds the pending requests, in memory only, decides
//! whether one still waits and what an answer means; these commands list them, pass a click on
//! and tell the page when one arrives or stops waiting. The statement is never written here.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use spelaion_config::{Config, TrustStore};
use spelaion_core::approval::{
    AnswerError, ApprovalDecision, ApprovalEnd, ApprovalEvent, ApprovalId, ApprovalState,
    Approvals, PendingApproval,
};
use spelaion_desktop_macros::command;
use tauri::{Manager as _, State};
use tauri_specta::Event as _;
use tokio::sync::broadcast::error::RecvError;

use crate::dto::ToneItem;
use crate::{AppState, CmdResult};

/// The badge of the connection's type, as this app's configuration knows a type of that name.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalTypeItem {
    pub id: String,
    pub name: String,
    pub tone: ToneItem,
    pub production: bool,
    pub description: Option<String>,
}

/// A request waiting for a person, as the dialog and the Activity tab show it.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PendingApprovalItem {
    #[specta(type = specta_typescript::Number)]
    pub id: u64,
    /// The whole statement, as it will run: an agent's text, drawn as text.
    pub statement: String,
    pub connection_id: String,
    pub connection_name: String,
    /// The connection type's name as the server sent it; empty when it has none.
    pub connection_type_name: String,
    /// Its badge, when this app knows a type of that name.
    pub connection_type: Option<ApprovalTypeItem>,
    /// The workspace folder the server runs for.
    pub workspace: Option<String>,
    /// The client's name, as the client says it about itself.
    pub client_name: String,
    /// The kind of statement and its target, as the core's parser read them; `None` when it
    /// could not read them.
    pub kind: Option<String>,
    pub target: Option<String>,
    /// How many rows the write would change, as the engine's estimated plan says (ADR-071,
    /// point 9's note): an estimate, never a count. Only PostgreSQL and SQL Server have it; `None`
    /// when the server could not get it in time.
    #[specta(type = Option<specta_typescript::Number>)]
    pub estimated_rows: Option<u64>,
    /// When the server stops waiting, in milliseconds since the Unix epoch.
    #[specta(type = specta_typescript::Number)]
    pub deadline_ms: u64,
}

/// How a request stopped waiting (the core's `ApprovalEnd`).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ApprovalEndItem {
    Approved,
    Denied {
        note: Option<String>,
    },
    /// Its time ran out: the agent stopped waiting, nothing ran.
    Expired,
    /// The agent stopped waiting (its call was cancelled, or its server ended): nothing ran.
    Withdrawn,
}

impl From<ApprovalEnd> for ApprovalEndItem {
    fn from(end: ApprovalEnd) -> Self {
        match end {
            ApprovalEnd::Approved => Self::Approved,
            ApprovalEnd::Denied { note } => Self::Denied { note },
            ApprovalEnd::Expired => Self::Expired,
            ApprovalEnd::Withdrawn => Self::Withdrawn,
        }
    }
}

/// Where a request stands, as the core says (ADR-060).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ApprovalStateItem {
    Pending,
    Ended { end: ApprovalEndItem },
}

/// What changed on the core's board of requests.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ApprovalChangeItem {
    Arrived {
        #[specta(type = specta_typescript::Number)]
        id: u64,
    },
    Ended {
        #[specta(type = specta_typescript::Number)]
        id: u64,
        end: ApprovalEndItem,
    },
    /// Changes were missed: read the list again.
    Missed,
}

/// A request arrived or stopped waiting; sent to the main window only.
#[derive(Debug, Clone, Serialize, Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalsChanged {
    pub change: ApprovalChangeItem,
}

/// A person's answer, as the page passes on the click.
#[derive(Debug, Clone, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ApprovalAnswerItem {
    Approve,
    Deny {
        note: Option<String>,
    },
    /// Deny, and make every agent read-only (ADR-033's switch).
    DenyAndMakeReadOnly {
        note: Option<String>,
    },
}

/// What an answer did, as the core says.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ApprovalAnsweredItem {
    /// The answer was sent to the agent's server.
    Answered,
    /// The request no longer waits: answered elsewhere, or the agent stopped waiting.
    NotPending,
    /// Its time ran out before the answer.
    Expired,
    /// The request was denied, but every agent could not be made read-only.
    ReadOnlyFailed { message: String },
}

/// The settings of the Security tab's approval panel (ADR-071, points 2, 6 and 10).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct McpApprovalSettingsItem {
    /// `mcp.approval`: every agent's write waits for the user's approval.
    pub ask: bool,
    /// Seconds the server waits, from 10 to 600.
    pub wait_seconds: u32,
    /// A system notification when a request arrives.
    pub notify: bool,
    /// Bring the window to the front when a request arrives.
    pub raise_window: bool,
}

impl From<spelaion_core::McpApprovalSettings> for McpApprovalSettingsItem {
    fn from(s: spelaion_core::McpApprovalSettings) -> Self {
        Self {
            ask: s.ask,
            wait_seconds: s.wait_seconds,
            notify: s.notify,
            raise_window: s.raise_window,
        }
    }
}

impl From<McpApprovalSettingsItem> for spelaion_core::McpApprovalSettings {
    fn from(s: McpApprovalSettingsItem) -> Self {
        Self {
            ask: s.ask,
            wait_seconds: s.wait_seconds,
            notify: s.notify,
            raise_window: s.raise_window,
        }
    }
}

/// Tells the main window's page what changes on the board, for as long as the app runs.
pub fn forward(approvals: &Approvals, app: tauri::AppHandle) {
    let mut events = approvals.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            let change = match events.recv().await {
                Ok(ApprovalEvent::Arrived(pending)) => {
                    ApprovalChangeItem::Arrived { id: pending.id.0 }
                }
                Ok(ApprovalEvent::Ended { id, end }) => ApprovalChangeItem::Ended {
                    id: id.0,
                    end: end.into(),
                },
                Err(RecvError::Lagged(_)) => ApprovalChangeItem::Missed,
                Err(RecvError::Closed) => break,
            };
            let _ = ApprovalsChanged { change }.emit_to(&app, crate::windows::MAIN);
        }
    });
}

/// The badge of the type the request names, from the configuration of the folder the server runs
/// for. When that one is not open here there is none, only the type's name: another folder may give
/// that name another colour, or not call it production (SDB-851). A server that runs for no folder
/// has the user's own types and the built-in ones.
pub(crate) fn type_badge(
    open: &[Arc<Config>],
    shown: &Config,
    trust: Option<&TrustStore>,
    workspace: Option<&str>,
    name: &str,
) -> Option<ApprovalTypeItem> {
    let trust = trust?;
    if name.trim().is_empty() {
        return None;
    }
    let types = match workspace {
        Some(workspace) => {
            let config = open.iter().find(|config| {
                config
                    .workspace_root
                    .as_ref()
                    .is_some_and(|root| root.display().to_string() == workspace)
            })?;
            spelaion_config::ConnectionTypes::load(config, trust)
        }
        None => spelaion_config::ConnectionTypes::load_open(&[], shown, trust),
    };
    let found = types
        .get(name)
        .or_else(|| types.all().iter().find(|kind| kind.name == name))?;
    Some(ApprovalTypeItem {
        id: found.id.clone(),
        name: found.name.clone(),
        tone: found.tone.into(),
        production: found.is_production(),
        description: found.description.clone(),
    })
}

async fn item(
    state: &AppState,
    trust: Option<&TrustStore>,
    pending: PendingApproval,
) -> PendingApprovalItem {
    let request = pending.request;
    let connection_type = type_badge(
        &state.open_configs().await,
        &*state.config().await,
        trust,
        request.workspace.as_deref(),
        &request.connection_type,
    );
    PendingApprovalItem {
        id: pending.id.0,
        statement: request.statement,
        connection_id: request.connection_id,
        connection_name: request.connection_name,
        connection_type_name: request.connection_type,
        connection_type,
        workspace: request.workspace,
        client_name: request.client_name,
        kind: pending.summary.kind,
        target: pending.summary.target,
        estimated_rows: request.estimated_rows,
        deadline_ms: pending.deadline_unix_ms,
    }
}

/// The requests waiting, oldest first.
#[command]
pub async fn pending_approvals(state: State<'_, AppState>) -> CmdResult<Vec<PendingApprovalItem>> {
    let pending = state.approvals.list();
    if pending.is_empty() {
        return Ok(Vec::new());
    }
    // A trust store that cannot be read shows every badge as a plain name: it decides nothing.
    let trust = TrustStore::load(&state.user_dir).ok();
    let mut items = Vec::with_capacity(pending.len());
    for request in pending {
        items.push(item(&state, trust.as_ref(), request).await);
    }
    Ok(items)
}

/// Where request `id` stands: pending, how it ended, or `None` for one the core no longer
/// remembers.
#[command]
pub fn approval_state(id: u32, state: State<'_, AppState>) -> Option<ApprovalStateItem> {
    state
        .approvals
        .state(ApprovalId(u64::from(id)))
        .map(|state| match state {
            ApprovalState::Pending => ApprovalStateItem::Pending,
            ApprovalState::Ended(end) => ApprovalStateItem::Ended { end: end.into() },
        })
}

/// A person's answer to request `id`. The core decides whether it still waits and what the
/// answer means. "Deny and make every agent read-only" turns the switch on first, so another
/// request that is approved meanwhile still runs nothing; the request is denied either way.
#[command]
pub async fn answer_approval(
    id: u32,
    answer: ApprovalAnswerItem,
    state: State<'_, AppState>,
) -> CmdResult<ApprovalAnsweredItem> {
    let (decision, read_only) = match answer {
        ApprovalAnswerItem::Approve => (ApprovalDecision::Approve, Ok(())),
        ApprovalAnswerItem::Deny { note } => (ApprovalDecision::Deny { note }, Ok(())),
        ApprovalAnswerItem::DenyAndMakeReadOnly { note } => (
            ApprovalDecision::Deny { note },
            state
                .history
                .set_mcp_read_only(true)
                .await
                .map_err(|e| e.to_string()),
        ),
    };
    Ok(
        match (
            state.approvals.answer(ApprovalId(u64::from(id)), decision),
            read_only,
        ) {
            (Err(AnswerError::NotPending), _) => ApprovalAnsweredItem::NotPending,
            (Err(AnswerError::Expired), _) => ApprovalAnsweredItem::Expired,
            (Ok(()), Err(message)) => ApprovalAnsweredItem::ReadOnlyFailed { message },
            (Ok(()), Ok(())) => ApprovalAnsweredItem::Answered,
        },
    )
}

/// A request arrived: the system notification (when the user wants it and the window is not
/// in front), a request for attention in the taskbar or dock, and the window brought forward
/// when the user asked for it. The page gives the words, which never carry the statement.
/// None of this changes what is approved.
#[command]
pub async fn announce_approval(
    title: String,
    body: String,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    // The smoke test's window never reaches the user's screen or taskbar (SDB-274).
    if std::env::var_os(crate::OFFSCREEN_SWITCH).is_some() {
        return Ok(());
    }
    let settings = state
        .history
        .mcp_approval_settings()
        .await
        .unwrap_or_default();
    let Some(window) = app.get_webview_window(crate::windows::MAIN) else {
        return Ok(());
    };
    let in_front = window.is_focused().unwrap_or(false) && !window.is_minimized().unwrap_or(false);
    if settings.raise_window {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    } else if !in_front {
        let _ = window.request_user_attention(Some(tauri::UserAttentionType::Informational));
    }
    if settings.notify && !in_front {
        use tauri_plugin_notification::NotificationExt;
        app.notification()
            .builder()
            .title(title)
            .body(body)
            .show()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The approval settings of the Security tab.
#[command]
pub async fn mcp_approval_settings(
    state: State<'_, AppState>,
) -> CmdResult<McpApprovalSettingsItem> {
    state
        .history
        .mcp_approval_settings()
        .await
        .map(McpApprovalSettingsItem::from)
        .map_err(|e| e.to_string())
}

/// Saves them together; the core refuses a wait out of bounds.
#[command]
pub async fn set_mcp_approval_settings(
    settings: McpApprovalSettingsItem,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_mcp_approval_settings(settings.into())
        .await
        .map_err(|e| e.to_string())
}
