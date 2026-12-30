//! `.sql` files and the open tabs that survive a restart (ADR-036): a thin adapter. The core
//! reads and writes files (encodings, atomic writes, the changed-on-disk check), decides how
//! often the tabs are written and checks them before they come back; these commands carry it.

use spelaion_desktop_macros::command;
use std::collections::HashMap;
use std::path::Path;

use spelaion_config::{ConnectionFile, Source};
use spelaion_core::{
    FileError, FileFormat, SaveCheck, read_sql_file, restore_window_tabs, tab_scope, window_sets,
    write_sql_file,
};
use tauri::State;

use crate::dto::*;
use crate::{AppState, CmdResult};

/// The last part of a path, for a tab's title.
fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned())
}

/// Reads a `.sql` file the user picked (or one from the recent files or a kept tab) and puts
/// it first in the recent files.
#[command]
pub(crate) async fn open_sql_file(
    path: String,
    state: State<'_, AppState>,
) -> CmdResult<SqlFileItem> {
    let read = {
        let path = path.clone();
        tokio::task::spawn_blocking(move || read_sql_file(Path::new(&path)))
            .await
            .map_err(|e| e.to_string())?
    }
    .map_err(|e| format!("{}: {e}", file_name(&path)))?;
    // A file that opened is worth listing even if the list cannot be written now.
    let _ = state.history.add_recent_file(path.clone()).await;
    Ok(SqlFileItem {
        name: file_name(&path),
        path,
        text: read.text,
        format: read.format.into(),
        hash: read.hash,
    })
}

/// Saves a tab's text to `path`. `format` is the file's (`None`: a new file, UTF-8 and the
/// platform's line break); `expected_hash` is what the tab last read or saved (`None`: write
/// whatever is there, after a "save as" dialog or the user's "overwrite").
#[command]
pub(crate) async fn save_sql_file(
    path: String,
    text: String,
    format: Option<FileFormatItem>,
    expected_hash: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<SaveFileOutcome> {
    let format = format.map_or_else(FileFormat::new_file, Into::into);
    let check = expected_hash.map_or(SaveCheck::Overwrite, SaveCheck::Unchanged);
    let written = {
        let path = path.clone();
        tokio::task::spawn_blocking(move || write_sql_file(Path::new(&path), &text, format, &check))
            .await
            .map_err(|e| e.to_string())?
    };
    match written {
        Ok(hash) => {
            let _ = state.history.add_recent_file(path.clone()).await;
            Ok(SaveFileOutcome::Saved {
                name: file_name(&path),
                path,
                hash,
                format: format.into(),
            })
        }
        Err(FileError::ChangedOnDisk) => Ok(SaveFileOutcome::ChangedOnDisk),
        Err(FileError::DeletedOnDisk) => Ok(SaveFileOutcome::DeletedOnDisk),
        Err(FileError::Unrepresentable {
            character,
            encoding,
        }) => Ok(SaveFileOutcome::Unrepresentable {
            character: character.to_string(),
            encoding: encoding.into(),
        }),
        Err(
            e @ (FileError::NotFound
            | FileError::TooLarge { .. }
            | FileError::Binary
            | FileError::Io(_)),
        ) => Err(format!("{}: {e}", file_name(&path))),
    }
}

/// The recent files, newest first, each saying whether it is still there.
#[command]
pub(crate) async fn recent_files(state: State<'_, AppState>) -> CmdResult<Vec<RecentFileItem>> {
    let recent = state
        .history
        .recent_files()
        .await
        .map_err(|e| e.to_string())?;
    let paths: Vec<String> = recent.into_iter().map(|r| r.path).collect();
    let there = crate::disk::still_there(&paths, Path::is_file).await;
    Ok(paths
        .into_iter()
        .zip(there)
        .map(|(path, exists)| RecentFileItem {
            name: file_name(&path),
            exists,
            path,
        })
        .collect())
}

#[command]
pub(crate) async fn forget_recent_file(path: String, state: State<'_, AppState>) -> CmdResult<()> {
    state
        .history
        .remove_recent_file(path)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// What the window keeps tabs under (ADR-075): each open folder's key, in the order they were
/// opened, then the window's empty key (personal connections and none). Each key once, with
/// the identifiers of the connections a tab kept under it may come back on: that folder's own
/// for a folder's key, the personal ones for the window's.
async fn tab_scopes(state: &AppState) -> Vec<(String, HashMap<String, ConnectionFile>)> {
    let mut scopes: Vec<(String, HashMap<String, ConnectionFile>)> = Vec::new();
    let connections_of = |config: &spelaion_config::Config, source| {
        config
            .connections
            .iter()
            .filter(|c| c.id.source == source)
            .map(|c| (c.id.to_string(), c.file.clone()))
            .collect::<HashMap<_, _>>()
    };
    state.first_reading().await;
    // Without asking their disks: what is written in a tab is kept also when one does not answer.
    let folders = state.folders.read().await;
    for folder in folders.folders() {
        if folder.config.workspace_root.is_some() {
            let scope = folder.root.display().to_string();
            scopes.push((scope, connections_of(&folder.config, Source::Workspace)));
        }
    }
    scopes.push((
        String::new(),
        connections_of(&folders.shown(), Source::User),
    ));
    scopes
}

/// The file of connection `id` as a tab kept under `scope` finds it: in that folder, or among
/// the personal connections, since tabs kept before ADR-075 under the folder that was open may
/// be on a personal one (they are kept in the window from now). Never in another folder.
fn connection_file<'a>(
    scopes: &'a [(String, HashMap<String, ConnectionFile>)],
    personal: &'a HashMap<String, ConnectionFile>,
    scope: &str,
    id: &str,
) -> Option<&'a ConnectionFile> {
    personal.get(id).or_else(|| {
        scopes
            .iter()
            .find(|(s, _)| s == scope)
            .and_then(|(_, connections)| connections.get(id))
    })
}

/// The kept tabs of the window and of every open folder (ADR-075), checked by the core: every
/// one comes back disconnected, in the window's order, with its text and a note when its
/// connection or file is gone. A connection is looked up in the folder the tab was kept under
/// (and personal ones among the personal connections), never in another folder. Nothing is run.
/// With `folder` (an open folder's root, as listed), only that folder's tabs, and none if the
/// window has them already: the others' are on screen. Without it, the page starts with no tabs.
#[command]
pub(crate) async fn restore_tabs_for_workspace(
    folder: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<RestoredTabsItem> {
    let only = match &folder {
        Some(root) => Some(folder_tab_scope(&state, root).await?),
        None => {
            state.window_tabs.started();
            None
        }
    };
    // What the tabs were written under before anything else is (a reload may run).
    state.tabs.flush().await.map_err(|e| e.to_string())?;
    let mut scopes = tab_scopes(&state).await;
    let personal: HashMap<String, ConnectionFile> = scopes
        .last()
        .map(|(_, connections)| connections.clone())
        .unwrap_or_default();
    if let Some(only) = &only {
        scopes.retain(|(scope, _)| {
            scope == only && !scope.is_empty() && !state.window_tabs.has(scope)
        });
    }
    let read: Vec<String> = scopes.iter().map(|(scope, _)| scope.clone()).collect();
    let mut sets = Vec::with_capacity(scopes.len());
    for scope in &read {
        let saved = state
            .history
            .open_tabs(scope.clone())
            .await
            .map_err(|e| e.to_string())?;
        sets.push((scope.clone(), saved));
    }
    let reconnect = state
        .history
        .reconnect_on_start()
        .await
        .map_err(|e| e.to_string())?;
    let (tabs, active) = tokio::task::spawn_blocking(move || {
        restore_window_tabs(
            sets,
            |scope, id| connection_file(&scopes, &personal, scope, id).is_some(),
            // Which database a connection still opens is the core's rule (ADR-074).
            |scope, id, database| {
                connection_file(&scopes, &personal, scope, id)
                    .is_some_and(|file| spelaion_core::file_opens_database(file, database))
            },
        )
    })
    .await
    .map_err(|e| e.to_string())?;
    for scope in &read {
        state.window_tabs.settled(scope);
    }
    Ok(RestoredTabsItem {
        tabs: tabs
            .into_iter()
            .map(|(scope, t)| {
                let position = t.tab.window_position;
                let mut tab: OpenTabItem = t.tab.into();
                // A folder's connection is that folder's; a personal one (kept under the
                // folder that was open before ADR-075) has none.
                let folder = tab_scope(tab.connection.as_deref(), Some(&scope));
                tab.folder = (!folder.is_empty()).then_some(folder);
                RestoredTabItem {
                    tab,
                    notes: t.notes.into_iter().map(Into::into).collect(),
                    position,
                }
            })
            .collect(),
        active: active.and_then(|i| u32::try_from(i).ok()),
        reconnect,
    })
}

/// The window's tabs as they are now, in the tab bar's order (ADR-075): the core keeps each
/// under its connection's folder, or under the window's key, and writes them within a second
/// (ADR-036). Closed folders keep the tabs they had, and so does an open one whose kept tabs the
/// page does not have (SDB-827, SDB-829): the ones of these with new tabs, which are not kept, are
/// returned as `OpenTabItem::folder` names them.
#[command]
pub(crate) async fn save_tabs(
    tabs: Vec<OpenTabItem>,
    active: Option<u32>,
    state: State<'_, AppState>,
) -> CmdResult<Vec<String>> {
    let mut open: Vec<String> = tab_scopes(&state)
        .await
        .into_iter()
        .map(|(scope, _)| scope)
        .collect();
    // Also a folder on a branch without its `.spelaion`, whose tabs the window may still have: that
    // the last of them was closed is written too (SDB-835).
    for folder in state.folders.read().await.folders() {
        let root = folder.root.display().to_string();
        if !open.contains(&root) {
            open.push(root);
        }
    }
    let tabs = tabs
        .into_iter()
        .map(|tab| {
            let scope = tab_scope(tab.connection.as_deref(), tab.folder.as_deref());
            (scope, tab.into())
        })
        .collect();
    let mut sets = window_sets(&open, tabs, active.map(|i| i as usize));
    let not_kept = state.window_tabs.take_out_unread(&mut sets);
    state.tabs.update_window(sets);
    Ok(not_kept)
}

/// The person gave up the kept tabs of `folder` (of every open folder with `None`) that could not
/// be read: the window's replace them from now on (SDB-827).
#[command]
pub(crate) async fn discard_kept_tabs(
    folder: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    let given_up = match folder {
        Some(root) => {
            let scope = folder_tab_scope(&state, &root).await?;
            if scope.is_empty() {
                vec![]
            } else {
                vec![scope]
            }
        }
        None => tab_scopes(&state)
            .await
            .into_iter()
            .map(|(scope, _)| scope)
            .collect(),
    };
    for scope in &given_up {
        state.window_tabs.settled(scope);
    }
    Ok(())
}

/// The open folders (their roots, as listed) with kept tabs that the window has not read, to read
/// them with `restore_tabs_for_workspace`: just opened, or a repository only since then, as when
/// its branch with `.spelaion` comes back (SDB-829).
#[command]
pub(crate) async fn folders_with_unread_tabs(state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    let folders = state.folders.read().await;
    Ok(folders
        .folders()
        .iter()
        .map(|folder| folder.root.display().to_string())
        .filter(|root| {
            folders
                .tab_scope(root)
                .is_some_and(|scope| !scope.is_empty() && !state.window_tabs.has(&scope))
        })
        .collect())
}

/// What the tabs of the open folder `root` (as listed) are kept under; empty while it is not a
/// repository.
async fn folder_tab_scope(state: &AppState, root: &str) -> CmdResult<String> {
    let folders = state.folders.read().await;
    folders
        .tab_scope(root)
        .ok_or_else(|| format!("{root} is not open"))
}

/// Writes the tabs waiting now (before switching folders).
#[command]
pub(crate) async fn flush_tabs(state: State<'_, AppState>) -> CmdResult<()> {
    state.tabs.flush().await.map_err(|e| e.to_string())
}

/// How long a disk may take to say whether some files are there.
const LOOK_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Which of `paths` are not on the disk, and those whose disk does not answer in time: before the
/// app ends without its tabs, the text of those is nowhere else (SDB-824). Each is looked at on its
/// own, so a network drive that does not answer says nothing of the others (SDB-827).
#[command]
pub(crate) async fn files_missing(paths: Vec<String>) -> CmdResult<Vec<String>> {
    Ok(missing(
        paths,
        |path| std::path::Path::new(path).is_file(),
        LOOK_WAIT,
    )
    .await)
}

async fn missing(
    paths: Vec<String>,
    is_there: fn(&str) -> bool,
    wait: std::time::Duration,
) -> Vec<String> {
    let until = tokio::time::Instant::now() + wait;
    let looks: Vec<_> = paths
        .into_iter()
        .map(|path| {
            let looked = path.clone();
            (path, tokio::task::spawn_blocking(move || is_there(&looked)))
        })
        .collect();
    let mut missing = Vec::new();
    for (path, look) in looks {
        if !matches!(tokio::time::timeout_at(until, look).await, Ok(Ok(true))) {
            missing.push(path);
        }
    }
    missing
}

#[command]
pub(crate) async fn get_reconnect_on_start(state: State<'_, AppState>) -> CmdResult<bool> {
    state
        .history
        .reconnect_on_start()
        .await
        .map_err(|e| e.to_string())
}

#[command]
pub(crate) async fn set_reconnect_on_start(
    enabled: bool,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    state
        .history
        .set_reconnect_on_start(enabled)
        .await
        .map_err(|e| e.to_string())?;
    crate::preferences_sync::announce(
        &app,
        &[crate::preferences_sync::PreferenceKind::ReconnectOnStart],
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_file_deleted_from_the_disk_is_missing() {
        let kept = file!().replace('\\', "/");
        let kept = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join(kept.rsplit('/').next().unwrap());
        let kept = kept.to_string_lossy().into_owned();
        let gone = format!("{kept}.gone");
        let there = |path: &str| std::path::Path::new(path).is_file();
        assert_eq!(
            missing(vec![kept, gone.clone()], there, LOOK_WAIT).await,
            vec![gone]
        );
    }

    #[tokio::test]
    async fn a_disk_that_does_not_answer_says_nothing_of_the_other_files() {
        let there = |path: &str| {
            if path == "slow" {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            true
        };
        let wait = std::time::Duration::from_millis(200);
        let paths = vec!["slow".to_owned(), "here".to_owned()];
        assert_eq!(missing(paths, there, wait).await, vec!["slow"]);
    }
}
