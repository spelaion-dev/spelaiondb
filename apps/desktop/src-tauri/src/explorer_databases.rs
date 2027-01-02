//! The explorer's database level for a PostgreSQL or SQL Server connection that opens several
//! (ADR-074, SDB-504, ADR-094). Which databases there are, which one has a connection of its own and why the list
//! could not be read are the core's answers (`spelaion_core::connection_databases`,
//! `database_owner`); opening one is the core's `open_other_database`, with its refusals. This
//! file only passes them on and keeps the session it opens, as every session is kept.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use specta::Type;
use spelaion_config::{Config, ConnectionKey, SystemBackend, TrustStore};
use spelaion_core::session_source::carried_password;
use spelaion_core::{
    ConnectionDatabases, OpenError, OpenOptions, OtherDatabaseError, RouteAddresses,
};
use spelaion_desktop_macros::command;
use spelaion_ssh::KnownHosts;
use tauri::{Manager, State};

use crate::dto::{ConnectErrorItem, ConnectionKeyItem, FromSessionOutcome};
use crate::interaction::AppInteraction;
use crate::{AppState, CmdResult, DesktopSession, config_refs, session_config, watch_session};

/// A connection that a database opens only as (ADR-074 point 3).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseOwnerItem {
    pub connection: ConnectionKeyItem,
    pub name: String,
}

/// One database of the connection, its own first.
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ExplorerDatabaseItem {
    pub name: String,
    /// The connection's own database (`database` in its file).
    pub own: bool,
    /// Another connection has it as its own: its row leads there instead of opening.
    pub owned_by: Option<DatabaseOwnerItem>,
}

/// The databases a connection's explorer shows (`spelaion_core::ConnectionDatabases`).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ConnectionDatabasesItem {
    /// Only its own: the tree has no database level.
    Own,
    /// Several: a database level, its own first.
    Several {
        databases: Vec<ExplorerDatabaseItem>,
    },
    /// Its own only, because the others could not be listed: a database level with its own,
    /// and why.
    OwnOnly {
        databases: Vec<ExplorerDatabaseItem>,
        reason: String,
    },
}

/// The configuration of the open folder a session's connection belongs to (ADR-075): its
/// folder's, or the one shown for a personal connection ([`session_config`]). With it, every open
/// folder's, which a personal connection reads too.
async fn folder_config(
    state: &AppState,
    folder: Option<&Path>,
) -> CmdResult<(Arc<Config>, Vec<Arc<Config>>)> {
    let folders = state.folders.read().await;
    let open = folders.configs();
    let config = session_config(&open, &folders.shown(), folder)?;
    Ok((config, open))
}

/// The folder of the session `session`'s connection.
async fn session_folder(state: &AppState, session: &str) -> CmdResult<Option<PathBuf>> {
    let sessions = state.sessions.lock().await;
    sessions
        .get(session)
        .map(|s| s.folder.clone())
        .ok_or_else(|| "the connection's explorer session is closed".to_string())
}

/// The databases the explorer shows under the connection whose explorer session is `session`.
#[command]
pub async fn connection_databases(
    session: String,
    state: State<'_, AppState>,
) -> CmdResult<ConnectionDatabasesItem> {
    let open = state.session(&session).await?;
    let own = |name: String| ExplorerDatabaseItem {
        name,
        own: true,
        owned_by: None,
    };
    Ok(match spelaion_core::connection_databases(&open).await {
        ConnectionDatabases::Own(_) => ConnectionDatabasesItem::Own,
        ConnectionDatabases::OwnOnly { database, reason } => ConnectionDatabasesItem::OwnOnly {
            databases: vec![own(database)],
            reason,
        },
        ConnectionDatabases::Several(names) => {
            let folder = session_folder(&state, &session).await?;
            let (config, open_folders) = folder_config(&state, folder.as_deref()).await?;
            let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
            let open_folders = config_refs(&open_folders);
            let configuration = spelaion_core::Configuration {
                config: &config,
                open: &open_folders,
                trust: &trust,
                backend: &SystemBackend,
            };
            // The connection's own database is its saved file's: a tab on another database
            // lists it too, so the tab's picker can go back to it (SDB-505).
            let own_name = config
                .connection(&open.connection_id())
                .and_then(|entry| entry.file.database.clone())
                .unwrap_or_else(|| open.resolved.params.database.clone());
            let mut names = names;
            if !names.contains(&own_name) {
                names.insert(0, own_name.clone());
            } else if let Some(at) = names.iter().position(|n| *n == own_name) {
                let own = names.remove(at);
                names.insert(0, own);
            }
            let databases = names
                .into_iter()
                .map(|name| {
                    let owned_by = spelaion_core::database_owner(&open, &name, &configuration).map(
                        |(id, name)| DatabaseOwnerItem {
                            connection: ConnectionKeyItem::from(&ConnectionKey::of(&config, &id)),
                            name,
                        },
                    );
                    ExplorerDatabaseItem {
                        own: name == own_name,
                        name,
                        owned_by,
                    }
                })
                .collect();
            ConnectionDatabasesItem::Several { databases }
        }
    })
}

/// Moves the editor tab `session` to `database` of its connection (ADR-074 point 4, SDB-505,
/// ADR-094 point 4): a session the core opened never changes database (on SQL Server never with
/// `USE`), so this is a new session on that database,
/// opened through the core (`open_other_database`, with its refusals) with the password typed
/// for the tab, which then takes the tab's place; the old one is closed (its transaction, which
/// the page asked about, rolls back). Refused while a run goes on. Nothing the user ran is run
/// again; results the old session read stay, and are no longer editable (ADR-061: they are of
/// that session). Answers the new session's server version, or that the connection's file now asks
/// for a password that was not typed (SDB-853), or cannot be used before the user reviews its
/// change or fills in a variable (SDB-865): the page then connects as a new tab does, which asks,
/// and the old session stays until it has.
#[command]
pub async fn change_tab_database(
    session: String,
    database: String,
    window: tauri::Window,
    state: State<'_, AppState>,
) -> Result<FromSessionOutcome, ConnectErrorItem> {
    let app = window.app_handle().clone();
    let Some(folder) = state.folder.settled() else {
        return Err("the folder is changing; select a connection again".into());
    };
    let (old, password, history_workspace, connection_folder, definition) = {
        let sessions = state.sessions.lock().await;
        let tab = sessions.get(&session).ok_or("this tab is not connected")?;
        (
            tab.open.clone(),
            tab.password.clone(),
            tab.history_workspace.clone(),
            tab.folder.clone(),
            tab.definition.clone(),
        )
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
    // Its own folder's configuration, an `Arc` so no lock is held while the session opens (a
    // tunnel may ask the user).
    let (config, open_folders) = folder_config(&state, connection_folder.as_deref()).await?;
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    let open_folders = config_refs(&open_folders);
    let configuration = spelaion_core::Configuration {
        config: &config,
        open: &open_folders,
        trust: &trust,
        backend: &SystemBackend,
    };
    let opened = spelaion_core::change_session_database(
        &old,
        &database,
        &configuration,
        &state.engines(),
        options,
        state.results.clone(),
    )
    .await;
    let opened = match opened {
        Ok(opened) => opened,
        Err(
            OtherDatabaseError::Open(OpenError::PasswordRequired { .. })
            | OtherDatabaseError::Unusable(_),
        ) => return Ok(FromSessionOutcome::ConnectAgain),
        Err(e) => {
            return Err(ConnectErrorItem::opening_other(
                &e,
                &RouteAddresses::of(&old.resolved),
            ));
        }
    };
    // Kept with the session only if it is the one it was opened with.
    let password = carried_password(&old.resolved, &opened.resolved, password.as_ref());
    let server_version = match opened.session.connection().server_version().await {
        Ok(version) => version,
        Err(error) => {
            let message = opened.hide_secrets(&error.to_string());
            opened.close().await;
            return Err(message.into());
        }
    };
    // The editor's safeguards, with this user's smart commit waiver (ADR-101).
    opened
        .session
        .follow_transactions(&opened.resolved.editor_safeguards(&config))
        .await;
    // Whether it is on another database than the connection's own, as its saved file says.
    let other_database = config
        .connection(&opened.connection_id())
        .and_then(|entry| entry.file.database.as_deref())
        != Some(opened.resolved.params.database.as_str());
    let replaced = {
        let mut sessions = state.sessions.lock().await;
        if !state.folder.still(folder)
            || !sessions
                .get(&session)
                .is_some_and(|s| Arc::ptr_eq(&s.open, &old))
        {
            drop(sessions);
            opened.close().await;
            return Err("the tab or the folder changed while connecting".into());
        }
        opened.moved_to(old.connection_id());
        let opened = Arc::new(opened);
        watch_session(&app, session.clone(), &opened);
        sessions.insert(
            session,
            DesktopSession {
                window: window.label().to_owned(),
                open: opened,
                password,
                history_workspace,
                folder: connection_folder,
                definition,
                other_database,
                explorer_parent: None,
            },
        )
    };
    drop(old);
    if let Some(replaced) = replaced {
        replaced.open.session.stop_paused_run();
        if let Ok(open) = Arc::try_unwrap(replaced.open) {
            open.close().await;
        }
    }
    Ok(FromSessionOutcome::Connected { server_version })
}

/// Why the explorer does not open a connection's own database once its file asks for something.
const FILE_CHANGED: &str = "this connection's file changed since it was connected: disconnect it and connect again to open this database";

/// Opens `database` of the connection whose explorer session is `source` as the session
/// `session` (ADR-074 point 4): a new session, never a switch, with the connection's settings and
/// the password typed for `source`. What the core refuses comes back as its reason.
#[command]
pub async fn connect_database(
    source: String,
    session: String,
    database: String,
    window: tauri::Window,
    state: State<'_, AppState>,
) -> Result<(), ConnectErrorItem> {
    let app = window.app_handle().clone();
    if source == session {
        return Err("the source and target sessions must differ".into());
    }
    let Some(folder) = state.folder.settled() else {
        return Err("the folder is changing; select a connection again".into());
    };
    let (own, password, history_workspace, connection_folder, definition) = {
        let sessions = state.sessions.lock().await;
        // Already open on that database from this explorer session: nothing to do.
        if sessions.get(&session).is_some_and(|open| {
            open.explorer_parent.as_deref() == Some(source.as_str())
                && open.open.resolved.params.database == database
        }) {
            return Ok(());
        }
        let source = sessions
            .get(&source)
            .ok_or("the connection's explorer session is closed")?;
        (
            source.open.clone(),
            source.password.clone(),
            source.history_workspace.clone(),
            source.folder.clone(),
            source.definition.clone(),
        )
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
    // Its own folder's configuration, an `Arc` so no lock is held while the session opens (a
    // tunnel may ask the user).
    let (config, open_folders) = folder_config(&state, connection_folder.as_deref()).await?;
    let trust = TrustStore::load(&state.user_dir).map_err(|e| e.to_string())?;
    let open_folders = config_refs(&open_folders);
    let configuration = spelaion_core::Configuration {
        config: &config,
        open: &open_folders,
        trust: &trust,
        backend: &SystemBackend,
    };
    let opened = spelaion_core::open_other_database(
        &own,
        &database,
        &configuration,
        &state.engines(),
        options,
        state.results.clone(),
    )
    .await
    .map_err(|e| match e {
        // Here nothing asks: the connection itself has to connect again (SDB-865).
        OtherDatabaseError::Open(OpenError::PasswordRequired { .. })
        | OtherDatabaseError::Unusable(_) => FILE_CHANGED.into(),
        e => ConnectErrorItem::opening_other(&e, &RouteAddresses::of(&own.resolved)),
    })?;
    // Kept with the session only if it is the one it was opened with.
    let password = carried_password(&own.resolved, &opened.resolved, password.as_ref());
    let mut sessions = state.sessions.lock().await;
    if !state.folder.still(folder)
        || !sessions
            .get(&source)
            .is_some_and(|s| Arc::ptr_eq(&s.open, &own))
        || sessions.contains_key(&session)
    {
        drop(sessions);
        opened.close().await;
        return Err("the connection or the folder changed while connecting".into());
    }
    opened.moved_to(own.connection_id());
    let opened = Arc::new(opened);
    watch_session(&app, session.clone(), &opened);
    sessions.insert(
        session,
        DesktopSession {
            window: window.label().to_owned(),
            open: opened,
            password,
            history_workspace,
            folder: connection_folder,
            definition,
            other_database: true,
            explorer_parent: Some(source),
        },
    );
    Ok(())
}

/// The database a connection's new query tabs open on (SDB-636).
#[derive(Debug, Clone, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LastDatabaseItem {
    /// None chosen, or its own: the tab opens on the connection's own database.
    Own,
    /// The last one chosen in a tab's picker, which its file still opens.
    Database { database: String },
    /// The last one chosen, which its file no longer opens (ADR-074): forgotten, and the tab
    /// opens on its own database with a note.
    Missing { database: String },
}

/// Keeps the database chosen in a tab's picker as the one the connection's new query tabs open
/// on (SDB-636); `None`, its own, forgets it. Local data only, never in the connection's file.
#[command]
pub async fn remember_tab_database(
    connection: ConnectionKeyItem,
    database: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let (config, id) = state.connection_config(&connection).await?;
    let own = config
        .connection(&id)
        .and_then(|entry| entry.file.database.clone());
    let database = database.filter(|name| Some(name) != own.as_ref());
    state
        .history
        .set_last_database(
            ConnectionKey::of(&config, &id).store_scope(),
            id.to_string(),
            database,
        )
        .await
        .map_err(|e| e.to_string())
}

/// The database a new query tab on the connection opens on (SDB-636). One its file no longer
/// opens is the core's rule (`file_opens_database`, ADR-074) and is forgotten; under
/// `all_databases` the server decides when the tab connects.
#[command]
pub async fn last_tab_database(
    connection: ConnectionKeyItem,
    state: State<'_, AppState>,
) -> CmdResult<LastDatabaseItem> {
    let (config, id) = state.connection_config(&connection).await?;
    let scope = ConnectionKey::of(&config, &id).store_scope();
    let Some(database) = state
        .history
        .last_database(scope.clone(), id.to_string())
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(LastDatabaseItem::Own);
    };
    let file = config.connection(&id).map(|entry| &entry.file);
    if file.is_some_and(|file| file.database.as_deref() == Some(database.as_str())) {
        return Ok(LastDatabaseItem::Own);
    }
    if file.is_some_and(|file| spelaion_core::file_opens_database(file, &database)) {
        return Ok(LastDatabaseItem::Database { database });
    }
    let _ = state
        .history
        .forget_last_database(scope, id.to_string())
        .await;
    Ok(LastDatabaseItem::Missing { database })
}
