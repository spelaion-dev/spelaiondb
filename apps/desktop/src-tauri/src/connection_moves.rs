//! Moving connections and their folders in the explorer (SDB-717): what the core moved on disk
//! (`spelaion_config::move_connection`, `move_folder`: the file, the password and the trust pin,
//! ADR-022) followed by everything that names a connection by its identifier while the app runs.
//!
//! A connection's identifier is its file's path, so a move changes it. Nothing is closed for
//! that: the open sessions go on under the new identifier (`OpenConnection::moved_to`), what
//! the local store keeps follows, and every other window is told ([`ConnectionsMoved`]); the
//! window that asked reads the same from the answer. No session is opened, closed or re-run.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use spelaion_config::{Config, ConnectionId, ConnectionKey, Source, SystemBackend, TrustStore};
use spelaion_desktop_macros::command;
use tauri::{Manager, State};
use tauri_specta::Event as _;

use crate::dto::ConnectionKeyItem;
use crate::{AppState, CmdResult, definition_now};

/// One connection's identity before and after a move.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionMoveItem {
    pub from: ConnectionKeyItem,
    pub to: ConnectionKeyItem,
}

/// What a move did.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MovedItem {
    /// The folder it is in now, or the moved folder's own path now.
    pub folder: String,
    /// Every connection whose identifier changed.
    pub moves: Vec<ConnectionMoveItem>,
    /// What could not follow (the move itself is done), to show.
    pub warning: Option<String>,
}

/// A folder of connections in the explorer, empty ones included.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionFolderItem {
    /// The open folder whose it is (its root); `None`: the personal connections'.
    pub repository: Option<String>,
    /// Its path, `prod/eu`.
    pub path: String,
}

/// Connections moved in another window: a window that has them open follows.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionsMoved {
    pub moves: Vec<ConnectionMoveItem>,
}

/// The moves of this run of the app, for a session that was opening when its connection moved:
/// it lands under the identifier the connection has by then.
#[derive(Debug, Default)]
pub struct MoveLog {
    moves: std::sync::Mutex<Vec<Logged>>,
}

#[derive(Debug)]
struct Logged {
    folder: Option<PathBuf>,
    from: ConnectionId,
    to: ConnectionId,
}

impl MoveLog {
    /// Where the log stands: taken before a connection's identifier is read.
    pub fn mark(&self) -> usize {
        self.moves.lock().expect("lock poisoned").len()
    }

    fn record(&self, folder: Option<&Path>, moves: &[(ConnectionId, ConnectionId)]) {
        self.moves
            .lock()
            .expect("lock poisoned")
            .extend(moves.iter().map(|(from, to)| Logged {
                folder: folder.map(Path::to_path_buf),
                from: from.clone(),
                to: to.clone(),
            }));
    }

    /// The identifier now of the connection that was `id` at `mark`.
    pub fn follow(&self, mark: usize, folder: Option<&Path>, id: &ConnectionId) -> ConnectionId {
        let mut now = id.clone();
        for logged in &self.moves.lock().expect("lock poisoned")[mark..] {
            if logged.from == now && logged.folder.as_deref() == folder {
                now = logged.to.clone();
            }
        }
        now
    }
}

/// The folders of every open folder's connections and of the personal ones, as they are on disk.
pub fn folder_items(configs: &[Arc<Config>], shown: &Config) -> Vec<ConnectionFolderItem> {
    let of = |config: &Config, source: Source, repository: Option<String>| {
        spelaion_config::connection_folders(config, source)
            .into_iter()
            .map(move |path| ConnectionFolderItem {
                repository: repository.clone(),
                path,
            })
            .collect::<Vec<_>>()
    };
    configs
        .iter()
        .filter(|config| config.workspace_root.is_some())
        .flat_map(|config| {
            let root = spelaion_config::repository_scope(config);
            of(config, Source::Workspace, Some(root))
        })
        .chain(of(shown, Source::User, None))
        .collect()
}

/// What the core did for a move, for [`relocate`] to carry on.
struct Relocated {
    folder: String,
    moves: Vec<(ConnectionId, ConnectionId)>,
    password_left: Option<String>,
}

/// Moves connections of `config`'s layer `source`: `plan` says which identifiers change (it
/// checks the move first), `act` moves them. Then the store, the open sessions, the windows and
/// the configuration follow.
async fn relocate(
    window: &tauri::Window,
    state: &AppState,
    config: &Arc<Config>,
    source: Source,
    plan: impl FnOnce() -> CmdResult<Vec<(ConnectionId, ConnectionId)>>,
    act: impl FnOnce(&mut TrustStore) -> Result<Relocated, spelaion_config::ResolveError>,
) -> CmdResult<MovedItem> {
    // Tabs waiting to be written carry the old identifier: written first, then moved with it.
    state.tabs.flush().await.map_err(|e| e.to_string())?;
    let open = state.open_configs().await;
    let trust_before = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    let done = {
        // Serialize the restriction switch with staging and moving the connections.
        let _serialized = state.folders.write().await;
        let planned = plan()?;
        for (from, to) in planned.iter().filter(|(from, to)| from != to) {
            let scope = spelaion_core::agent_workspace(config, source)
                .ok_or("the workspace for the connection's MCP restriction cannot be read")?;
            state
                .history
                .stage_mcp_connection_move(scope, from.to_string(), to.to_string())
                .await
                .map_err(|e| {
                    format!("could not carry the MCP restriction to the destination: {e}")
                })?;
        }
        state.change_trust(act)?
    };
    let moves: Vec<_> = done
        .moves
        .into_iter()
        .filter(|(from, to)| from != to)
        .collect();
    // The files are where the user put them: what could not follow is said, not undone.
    let mut warnings: Vec<String> = done.password_left.into_iter().collect();
    let store = match source {
        Source::User => None,
        Source::Workspace => Some(spelaion_config::repository_scope(config)),
    };
    for (from, to) in &moves {
        if let Err(e) = state
            .history
            .move_connection(store.clone(), from.to_string(), to.to_string())
            .await
        {
            warnings.push(format!(
                "{to} moved, but its explorer settings did not: {e}"
            ));
        }
    }
    let folder = moves.first().and_then(|(from, _)| {
        ConnectionKey::of(config, from)
            .folder()
            .map(Path::to_path_buf)
    });
    // Saved tasks name their connection by its identifier (SDB-718).
    if !moves.is_empty()
        && let Err(e) = crate::tasks::follow_moved_connections(state, folder.as_deref(), &moves)
    {
        warnings.push(format!(
            "the connections moved, but some saved tasks still name their old place: {e}"
        ));
    }
    state.reload().await;

    let now = state.open_configs().await;
    let shown = state.config().await;
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    {
        let mut sessions = state.sessions.lock().await;
        state.moves.record(folder.as_deref(), &moves);
        for session in sessions.values_mut().filter(|s| s.folder == folder) {
            let id = session.open.connection_id();
            let Some((_, to)) = moves.iter().find(|(from, _)| *from == id) else {
                continue;
            };
            session.open.moved_to(to.clone());
            // Its file is the same at another path: a session opened from it as it was is
            // still current (SDB-426), and one edited since stays edited.
            let config_now = match source {
                Source::User => Some(&shown),
                Source::Workspace => now
                    .iter()
                    .find(|c| c.workspace_root == config.workspace_root),
            };
            if session.definition.is_some()
                && session.definition == definition_now(config, &open, &trust_before, &id)
                && let Some(config_now) = config_now
            {
                session.definition = definition_now(config_now, &now, &trust, to);
            }
        }
    }
    let moves: Vec<ConnectionMoveItem> = moves
        .iter()
        .map(|(from, to)| ConnectionMoveItem {
            from: ConnectionKeyItem::from(&ConnectionKey::of(config, from)),
            to: ConnectionKeyItem::from(&ConnectionKey::of(config, to)),
        })
        .collect();
    let app = window.app_handle();
    if !moves.is_empty() {
        state.windows.connections_moved(&moves);
        for label in app.webview_windows().keys() {
            if label != window.label() {
                let event = ConnectionsMoved {
                    moves: moves.clone(),
                };
                if let Err(e) = event.emit_to(app, label.as_str()) {
                    eprintln!("a connection moved but the window {label} was not told: {e}");
                }
            }
        }
        crate::announce_recent_connections(app);
    }
    Ok(MovedItem {
        folder: done.folder,
        moves,
        warning: (!warnings.is_empty()).then(|| warnings.join("\n")),
    })
}

/// Moves a connection to another folder (`""` for none) in its layer, also while it is in use:
/// its sessions stay open. The core moves its file, its keychain password and, for a repository
/// connection, what trust pinned for it, without adding any (ADR-022); its explorer filter,
/// bookmarks, variables, history setting, saved tabs and saved tasks follow.
#[command]
pub async fn move_connection(
    connection: ConnectionKeyItem,
    folder: String,
    window: tauri::Window,
    state: State<'_, AppState>,
) -> CmdResult<MovedItem> {
    let (config, id) = state.connection_config(&connection).await?;
    let plan = || {
        let to = spelaion_config::connection_move_target(&config, &id, &folder)
            .map_err(|e| e.to_string())?;
        Ok(vec![(id.clone(), to)])
    };
    let act = |trust: &mut TrustStore| {
        let moved = spelaion_config::move_connection(&config, trust, &id, &folder, &SystemBackend)?;
        Ok(Relocated {
            folder: match moved.id.path.rsplit_once('/') {
                Some((folder, _)) => folder.to_owned(),
                None => String::new(),
            },
            moves: vec![(id.clone(), moved.id)],
            password_left: moved.password_left,
        })
    };
    relocate(&window, &state, &config, id.source, plan, act).await
}

/// Moves a folder of connections, with everything in it, into the folder `parent` (`""` for
/// none) of the same layer, as [`move_connection`] moves one. `repository` is the open folder
/// whose it is; `None`: the personal connections'.
#[command]
pub async fn move_connection_folder(
    repository: Option<String>,
    folder: String,
    parent: String,
    window: tauri::Window,
    state: State<'_, AppState>,
) -> CmdResult<MovedItem> {
    let (config, source) = layer(&state, repository.as_deref()).await?;
    let plan = || {
        spelaion_config::folder_move_target(&config, source, &folder, &parent)
            .map(|moved| moved.connections)
            .map_err(|e| e.to_string())
    };
    let act = |trust: &mut TrustStore| {
        let moved =
            spelaion_config::move_folder(&config, trust, source, &folder, &parent, &SystemBackend)?;
        Ok(Relocated {
            folder: moved.folder,
            moves: moved.connections,
            password_left: moved.password_left,
        })
    };
    relocate(&window, &state, &config, source, plan, act).await
}

/// Creates an empty folder (`prod/eu`, each part made a slug) and returns its path.
#[command]
pub async fn create_connection_folder(
    repository: Option<String>,
    folder: String,
    state: State<'_, AppState>,
) -> CmdResult<String> {
    let (config, source) = layer(&state, repository.as_deref()).await?;
    let path =
        spelaion_config::create_folder(&config, source, &folder).map_err(|e| e.to_string())?;
    state.reload().await;
    Ok(path)
}

/// Deletes a folder that holds no file; any other is refused.
#[command]
pub async fn delete_connection_folder(
    repository: Option<String>,
    folder: String,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let (config, source) = layer(&state, repository.as_deref()).await?;
    spelaion_config::delete_folder(&config, source, &folder).map_err(|e| e.to_string())
}

/// The configuration and layer a folder of the explorer belongs to.
async fn layer(state: &AppState, repository: Option<&str>) -> CmdResult<(Arc<Config>, Source)> {
    let config = state.folder_config(repository).await?;
    let source = match repository {
        Some(_) => Source::Workspace,
        None => Source::User,
    };
    Ok((config, source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_that_was_opening_lands_under_the_moved_identifier() {
        let id = ConnectionId::parse;
        let log = MoveLog::default();
        let repo = Path::new("/repo");
        log.record(Some(repo), &[(id("shop"), id("old/shop"))]);
        let mark = log.mark();
        assert_eq!(log.follow(mark, Some(repo), &id("shop")), id("shop"));
        log.record(
            Some(repo),
            &[(id("shop"), id("eu/shop")), (id("crm"), id("eu/crm"))],
        );
        log.record(Some(repo), &[(id("eu/shop"), id("prod/eu/shop"))]);
        assert_eq!(
            log.follow(mark, Some(repo), &id("shop")),
            id("prod/eu/shop")
        );
        assert_eq!(log.follow(mark, Some(repo), &id("crm")), id("eu/crm"));
        // Another folder's connection of the same identifier is someone else's.
        let other = Some(Path::new("/other"));
        assert_eq!(log.follow(mark, other, &id("shop")), id("shop"));
        assert_eq!(log.follow(mark, None, &id("~/shop")), id("~/shop"));
    }
}
