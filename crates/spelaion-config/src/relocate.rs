//! Moving a connection, or a whole folder of them, to another folder: drag and drop in the
//! explorer, and "Move to folder…" in its menu; and the folders themselves, created and
//! deleted from the explorer.
//!
//! A connection's folders are the directories of its file, so moving it moves the file (under
//! `.spelaion/connections/` for a repository connection, which the team then commits). The
//! file keeps its name, its layer and every byte; only its identifier changes. What hangs on
//! the identifier follows it here, in the core:
//!
//! - **The keychain password** stored under the connection's default entry goes to the new
//!   entry and leaves the old one, so a later connection of the old name never inherits it. An
//!   entry left under the new name by an older connection is never sent to this one's server.
//! - **Repository trust (ADR-022):** the pin moves with the file, as it was
//!   ([`TrustStore::move_connection`]). A move never adds trust: a connection as the user
//!   trusted it stays usable, one changed since is refused until reviewed, and a new one stays
//!   new. A move is never a review.
//!
//! A folder moves with every connection file it holds, those that did not load (broken, or added
//! since) included: they load under the new identifier later, and must find there what the user
//! had set for them, read-only for agents above all.
//!
//! A destination folder that exists is used under the name it has on disk (`Prod`, `Año 1`);
//! only the parts a move or a new folder adds are made slugs. The identifiers answered are
//! always the ones the files load under afterwards.
//!
//! A file changed on disk since it was loaded is not moved, and a move never replaces a file:
//! anything that fails puts back what was done. A folder a move leaves empty stays, as the
//! folder it is: the explorer shows it and deletes it when the user asks.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::accounts::connection_account;
use crate::draft::{connections_dir, folder_parts, remove_empty_folders, uses_default_keychain};
use crate::error::{ConfigError, ResolveError};
use crate::load::{
    Config, ConnectionEntry, ConnectionId, Source, id_from_path, toml_files, validate_connection,
};
use crate::model::ConnectionFile;
use crate::secrets::{SecretBackend, forget};
use crate::trust::TrustStore;

/// A connection moved by [`move_connection`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    /// Its identifier now (the same as before when it already was in that folder).
    pub id: ConnectionId,
    /// Its keychain password went to the new identifier's entry.
    pub password_moved: bool,
    /// The move is done, but the old identifier's entry could not be deleted: why.
    pub password_left: Option<String>,
}

/// A folder moved by [`move_folder`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedFolder {
    /// Its path now, `prod/eu`.
    pub folder: String,
    /// The connections it holds, its subfolders' included, those whose file did not load too:
    /// their identifiers before and now.
    pub connections: Vec<(ConnectionId, ConnectionId)>,
    /// The move is done, but some connection's old password entry could not be deleted: why.
    pub password_left: Option<String>,
}

/// Resolves the connection identifier a move will use, checking for a conflicting file.
pub fn connection_move_target(
    config: &Config,
    id: &ConnectionId,
    folder: &str,
) -> Result<ConnectionId, ResolveError> {
    if config.connection(id).is_none() {
        return Err(
            ConfigError::new(Path::new(&id.to_string()), "the connection does not exist").into(),
        );
    }
    let stem = id.path.rsplit('/').next().unwrap_or(&id.path);
    let mut parts = destination_parts(config, id.source, folder)?;
    parts.push(stem.to_owned());
    let to = ConnectionId {
        source: id.source,
        path: parts.join("/"),
    };
    if &to != id {
        let target = connections_dir(config, id.source)?.join(format!("{}.toml", to.path));
        if config.connection(&to).is_some() || target.exists() {
            return Err(ConfigError::new(
                &target,
                format!("that folder already has a connection file named {stem}.toml"),
            )
            .into());
        }
    }
    Ok(to)
}

/// Moves a connection to `folder` (`""` for no folder, `prod/eu` for nested folders; each part
/// that is not there yet is made a slug, as in the connection form), in the same layer. See the module
/// documentation for its password and trust.
pub fn move_connection(
    config: &Config,
    trust: &mut TrustStore,
    id: &ConnectionId,
    folder: &str,
    backend: &dyn SecretBackend,
) -> Result<Moved, ResolveError> {
    let to = connection_move_target(config, id, folder)?;
    if &to == id {
        return Ok(Moved {
            id: to,
            password_moved: false,
            password_left: None,
        });
    }
    let entry = config
        .connection(id)
        .expect("the move target checked the source");
    let stem = id.path.rsplit('/').next().unwrap_or(&id.path);
    let dir = connections_dir(config, id.source)?;
    let target = dir.join(format!("{}.toml", to.path));

    let source = &entry.file_path;
    let bytes = unchanged_bytes(entry)?;

    let parent_is_new = target.parent().is_some_and(|parent| !parent.exists());
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| ConfigError::new(parent, e.to_string()))?;
    }
    // A new file, never one over another (a move never replaces a connection), with the
    // moved file's mode.
    let undo_folders = || {
        if parent_is_new {
            remove_empty_folders(&dir, &target);
        }
    };
    if let Err(e) = crate::atomic_file::create_like(&target, &bytes, source) {
        undo_folders();
        let message = match e.kind() {
            std::io::ErrorKind::AlreadyExists => {
                format!("that folder already has a connection file named {stem}.toml")
            }
            _ => format!("could not move the connection: {e}"),
        };
        return Err(ConfigError::new(&target, message).into());
    }
    let undo_file = || {
        let _ = std::fs::remove_file(&target);
        undo_folders();
    };

    let old_account = connection_account(config, id);
    let new_account = connection_account(config, &to);
    let password_moved =
        match copy_password(config, Some(entry), &old_account, &new_account, backend) {
            Ok(moved) => moved,
            Err(e) => {
                undo_file();
                return Err(e);
            }
        };
    let undo_password = || {
        if password_moved {
            let _ = forget(backend, &new_account);
        }
    };

    if id.source == Source::Workspace
        && let Err(e) = trust.move_connection(config, id, &to)
    {
        undo_password();
        undo_file();
        return Err(e.into());
    }

    if let Err(e) = std::fs::remove_file(source) {
        if id.source == Source::Workspace {
            let _ = trust.move_connection(config, &to, id);
        }
        undo_password();
        undo_file();
        return Err(ConfigError::new(source, format!("could not move the connection: {e}")).into());
    }

    let password_left = password_moved
        .then(|| forget_moved_password(config, &old_account, backend))
        .flatten();
    Ok(Moved {
        id: to,
        password_moved,
        password_left,
    })
}

/// The file of a connection as it was loaded, byte for byte: one changed on disk since is not
/// moved.
fn unchanged_bytes(entry: &ConnectionEntry) -> Result<Vec<u8>, ResolveError> {
    let source = &entry.file_path;
    let bytes = std::fs::read(source)
        .map_err(|e| ConfigError::new(source, format!("could not read connection: {e}")))?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| ConfigError::new(source, "the connection file is not UTF-8"))?;
    let on_disk: ConnectionFile = toml::from_str(text)
        .map_err(|e| ConfigError::new(source, format!("could not read connection: {e}")))?;
    if validate_connection(source, on_disk)? != entry.file {
        return Err(
            ConfigError::new(source, "the connection changed; refresh the explorer").into(),
        );
    }
    Ok(bytes)
}

/// Copies the password stored under `old_account` to `new_account`; whether there was one. The
/// old entry stays until the move is done ([`forget_moved_password`]).
fn copy_password(
    config: &Config,
    entry: Option<&ConnectionEntry>,
    old_account: &str,
    new_account: &str,
    backend: &dyn SecretBackend,
) -> Result<bool, ResolveError> {
    // A file that did not load may name the default entry: it is taken as one that does.
    let default_entry = entry.is_none_or(|entry| uses_default_keychain(&entry.file));
    // Without a system keychain there is nothing to move: it asks, as it did.
    if !default_entry || !backend.keychain_available() {
        return Ok(false);
    }
    let mut moved = false;
    let stored = match crate::secrets::read_own(backend, config, old_account) {
        Ok(Some(secret)) => {
            moved = true;
            crate::secrets::store(backend, new_account, &secret)
        }
        // Nothing stored: an entry left under the new name (or its name before ADR-113)
        // must not reach this server.
        Ok(None) => crate::secrets::forget_own(backend, config, new_account),
        // A keychain that exists but fails (locked, refused) is an error.
        Err(message) => Err(message),
    };
    stored.map_err(|message| ResolveError::Secret {
        reference: format!("keychain:{new_account}"),
        message,
    })?;
    Ok(moved)
}

/// The move is done: a failure here only leaves the old entry behind, which is said, never an
/// error that would read as a move that did not happen.
fn forget_moved_password(
    config: &Config,
    old_account: &str,
    backend: &dyn SecretBackend,
) -> Option<String> {
    crate::secrets::forget_own(backend, config, old_account)
        .err()
        .map(|message| {
            format!(
                "the connection moved, but its old password entry keychain:{old_account} stayed: {message}"
            )
        })
}

/// The connection folders of a layer as they are on disk (`prod`, `prod/eu`), empty ones
/// included, sorted. A link is not followed: a folder is one the layer holds itself.
pub fn connection_folders(config: &Config, source: Source) -> Vec<String> {
    let Ok(root) = connections_dir(config, source) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut pending = vec![(root, String::new())];
    while let Some((dir, path)) = pending.pop() {
        // One that cannot be read is already among the configuration's problems.
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let child = if path.is_empty() {
                name
            } else {
                format!("{path}/{name}")
            };
            found.push(child.clone());
            pending.push((entry.path(), child));
        }
    }
    found.sort();
    found
}

/// The parts of the folder a move, a new folder or a new connection (typed or imported) goes
/// to. What exists keeps the name it has on
/// disk, exactly as [`connection_folders`] lists it; only a new part is made a slug. A part that
/// the disk takes for an existing folder's (`prod` for `Prod`, where case does not count) is that
/// folder, by its own name: the files will load under it.
pub(crate) fn destination_parts(
    config: &Config,
    source: Source,
    folder: &str,
) -> Result<Vec<String>, ConfigError> {
    let root = connections_dir(config, source)?;
    let listed = connection_folders(config, source);
    // The deepest listed folder it starts with, before any text of it is touched.
    let existing = listed
        .iter()
        .filter(|path| {
            folder
                .strip_prefix(path.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
        .max_by_key(|path| path.len());
    let mut parts: Vec<String> = existing
        .map(|path| path.split('/').map(str::to_owned).collect())
        .unwrap_or_default();
    let rest = &folder[existing.map_or(0, String::len)..];
    let rest = rest.trim().replace('\\', "/");
    for part in rest.split('/').filter(|part| !part.is_empty()) {
        let within = |name: &str| {
            let mut path = parts.clone();
            path.push(name.to_owned());
            path.join("/")
        };
        // As it is, or without the spaces typed around the `/` (`EU West / New`).
        let on_disk = [part, part.trim()]
            .into_iter()
            .find(|name| listed.contains(&within(name)));
        let name = if let Some(name) = on_disk {
            name.to_owned()
        } else {
            let new = folder_parts(part)?.concat();
            if root.join(within(&new)).exists() {
                name_on_disk(&root.join(parts.join("/")), &new).unwrap_or(new)
            } else {
                new
            }
        };
        parts.push(name);
    }
    Ok(parts)
}

/// The name in `dir` that the disk answers to `name` with: the same, or one that differs in case.
pub(crate) fn name_on_disk(dir: &Path, name: &str) -> Option<String> {
    let names: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names
        .iter()
        .find(|found| *found == name)
        .or_else(|| {
            names
                .iter()
                .find(|found| found.to_lowercase() == name.to_lowercase())
        })
        .cloned()
}

/// Creates the folder `folder` in a layer, with its parents: each part that is not there yet is
/// made a slug, as in the connection form, and one that is keeps its name. Returns its path. One that is there already is an error.
pub fn create_folder(config: &Config, source: Source, folder: &str) -> Result<String, ConfigError> {
    let parts = destination_parts(config, source, folder)?;
    if parts.is_empty() {
        return Err(ConfigError::new(
            Path::new(folder),
            "the folder needs a name with at least one letter or digit",
        ));
    }
    let path = parts.join("/");
    let dir = connections_dir(config, source)?.join(&path);
    if dir.exists() {
        return Err(ConfigError::new(
            &dir,
            format!("the folder {path} already exists"),
        ));
    }
    std::fs::create_dir_all(&dir)
        .map_err(|e| ConfigError::new(&dir, format!("could not create the folder: {e}")))?;
    Ok(path)
}

/// Deletes a folder that holds no file, with its empty subfolders. One that holds any file, a
/// connection or not, is refused and nothing is deleted.
pub fn delete_folder(config: &Config, source: Source, folder: &str) -> Result<(), ConfigError> {
    let dir = existing_folder(config, source, folder)?;
    let within = format!("{folder}/");
    let mut folders: Vec<PathBuf> = connection_folders(config, source)
        .iter()
        .filter(|path| path.starts_with(&within))
        .map(|path| Ok(connections_dir(config, source)?.join(path)))
        .collect::<Result<_, ConfigError>>()?;
    folders.insert(0, dir.clone());
    for current in &folders {
        let entries = std::fs::read_dir(current)
            .map_err(|e| ConfigError::new(current, format!("could not read the folder: {e}")))?;
        for entry in entries.flatten() {
            if !folders.contains(&entry.path()) {
                return Err(ConfigError::new(
                    &dir,
                    format!(
                        "the folder is not empty: it holds {}",
                        entry.file_name().to_string_lossy()
                    ),
                ));
            }
        }
    }
    // The deepest first; `remove_dir` never deletes a folder that holds something.
    for current in folders.iter().rev() {
        std::fs::remove_dir(current)
            .map_err(|e| ConfigError::new(current, format!("could not delete the folder: {e}")))?;
    }
    Ok(())
}

/// The directory of a folder the layer has: named exactly as [`connection_folders`] lists it, so
/// no text from the page can name a directory outside it.
fn existing_folder(config: &Config, source: Source, folder: &str) -> Result<PathBuf, ConfigError> {
    let root = connections_dir(config, source)?;
    if !connection_folders(config, source)
        .iter()
        .any(|path| path == folder)
    {
        return Err(ConfigError::new(
            &root,
            format!("there is no folder {folder:?}; refresh the explorer"),
        ));
    }
    Ok(root.join(folder))
}

/// What moving the folder `folder` into `parent` (`""` for none) makes of it, checking that it
/// can: its new path and its connections' identifiers before and after, for every connection file
/// on disk in it, loaded or not.
pub fn folder_move_target(
    config: &Config,
    source: Source,
    folder: &str,
    parent: &str,
) -> Result<MovedFolder, ConfigError> {
    let dir = existing_folder(config, source, folder)?;
    let name = folder.rsplit('/').next().unwrap_or(folder);
    let mut parts = destination_parts(config, source, parent)?;
    parts.push(name.to_owned());
    let to = parts.join("/");
    if to != folder {
        if to.starts_with(&format!("{folder}/")) {
            return Err(ConfigError::new(&dir, "a folder cannot go inside itself"));
        }
        let target = connections_dir(config, source)?.join(&to);
        if target.exists() {
            return Err(ConfigError::new(
                &target,
                format!("there is already a folder named {name} there"),
            ));
        }
    }
    let connections = folder_connections(config, source, folder)?
        .into_keys()
        .map(|id| {
            let moved = ConnectionId {
                source,
                path: format!("{to}{}", &id.path[folder.len()..]),
            };
            (id, moved)
        })
        .collect();
    Ok(MovedFolder {
        folder: to,
        connections,
        password_left: None,
    })
}

/// The connections of a folder and its subfolders: every one loaded from it, and every
/// connection file in it now that is not loaded (`None`), which the rename takes along. A folder
/// that cannot be read whole is an error: what it holds could not follow.
fn folder_connections<'a>(
    config: &'a Config,
    source: Source,
    folder: &str,
) -> Result<BTreeMap<ConnectionId, Option<&'a ConnectionEntry>>, ConfigError> {
    let root = connections_dir(config, source)?;
    let mut problems = Vec::new();
    let files = toml_files(&root.join(folder), &mut problems);
    if let Some(problem) = problems.into_iter().next() {
        return Err(problem);
    }
    let mut found: BTreeMap<_, _> = files
        .iter()
        .map(|file| {
            let id = ConnectionId {
                source,
                path: id_from_path(&root, file),
            };
            (id, None)
        })
        .collect();
    let within = format!("{folder}/");
    for entry in &config.connections {
        if entry.id.source == source && entry.id.path.starts_with(&within) {
            found.insert(entry.id.clone(), Some(entry));
        }
    }
    Ok(found)
}

/// Moves a folder, with everything in it, into `parent` (`""` for none) of the same layer. The
/// directory is renamed whole, so its files move together or not at all; each connection's
/// password and trust pin go with it as in [`move_connection`], and never add trust.
pub fn move_folder(
    config: &Config,
    trust: &mut TrustStore,
    source: Source,
    folder: &str,
    parent: &str,
    backend: &dyn SecretBackend,
) -> Result<MovedFolder, ResolveError> {
    let moved = folder_move_target(config, source, folder, parent)?;
    if moved.folder == folder {
        return Ok(moved);
    }
    let root = connections_dir(config, source)?;
    let from = root.join(folder);
    let target = root.join(&moved.folder);
    let entries: Vec<Option<&ConnectionEntry>> = moved
        .connections
        .iter()
        .map(|(id, _)| config.connection(id))
        .collect();
    for entry in entries.iter().flatten() {
        unchanged_bytes(entry)?;
    }

    // Copied first, forgotten last: what fails in between leaves the old entries as they were.
    let mut passwords: Vec<(String, String)> = Vec::new();
    let undo_passwords = |passwords: &[(String, String)]| {
        for (_, new) in passwords {
            let _ = forget(backend, new);
        }
    };
    for (entry, (id, to)) in entries.iter().zip(&moved.connections) {
        let accounts = (
            connection_account(config, id),
            connection_account(config, to),
        );
        match copy_password(config, *entry, &accounts.0, &accounts.1, backend) {
            Ok(true) => passwords.push(accounts),
            Ok(false) => {}
            Err(e) => {
                undo_passwords(&passwords);
                return Err(e);
            }
        }
    }

    let parent_is_new = target.parent().is_some_and(|parent| !parent.exists());
    let undo_folders = || {
        if parent_is_new {
            remove_empty_folders(&root, &target);
        }
    };
    let renamed = match target.parent() {
        Some(parent) => std::fs::create_dir_all(parent),
        None => Ok(()),
    }
    .and_then(|()| std::fs::rename(&from, &target));
    if let Err(e) = renamed {
        undo_folders();
        undo_passwords(&passwords);
        return Err(ConfigError::new(&from, format!("could not move the folder: {e}")).into());
    }

    if source == Source::Workspace {
        for (at, (id, to)) in moved.connections.iter().enumerate() {
            if let Err(e) = trust.move_connection(config, id, to) {
                for (id, to) in moved.connections[..=at].iter().rev() {
                    let _ = trust.move_connection(config, to, id);
                }
                let _ = std::fs::rename(&target, &from);
                undo_folders();
                undo_passwords(&passwords);
                return Err(e.into());
            }
        }
    }
    let left: Vec<String> = passwords
        .iter()
        .filter_map(|(old, _)| forget_moved_password(config, old, backend))
        .collect();
    Ok(MovedFolder {
        password_left: (!left.is_empty()).then(|| left.join("\n")),
        ..moved
    })
}
