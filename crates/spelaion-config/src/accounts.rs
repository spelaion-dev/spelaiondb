//! Names of the keychain entries used by `password = { secret = "keychain" }`.
//!
//! Repository entries include the repository's canonical path, so two projects with a
//! connection (or tunnel) of the same name never share a password: otherwise the password
//! of one project's server could be sent to another project's server. The path cannot be
//! chosen by the repository's content, unlike a name written in its files. Personal
//! entries start with `~/`. Moving a repository to another folder only means its passwords
//! are asked (and can be remembered) again. A repository's named reference
//! (`keychain:<name>`) is under the same path ([`named_account`], ADR-111). The path ends in
//! `//` (ADR-113), so a repository nested in another's folder never shares a name with it; an
//! entry stored under the name before that is still read, when only its own repository could
//! have written it ([`legacy_account`]).

use std::path::{Path, PathBuf};

use crate::identity::{ConnectionKey, canonical_folder, keychain_prefix, legacy_keychain_prefix};
use crate::load::{Config, ConnectionId, Source, WORKSPACE_DIR};

/// The canonical root of the repository `config` has open; an empty path without one, kept
/// distinct from personal entries (not reachable for loaded repository entries).
fn repository_root(config: &Config) -> PathBuf {
    config
        .workspace_root
        .as_deref()
        .map_or_else(PathBuf::new, canonical_folder)
}

fn prefix(config: &Config, source: Source) -> String {
    match source {
        Source::User => keychain_prefix(None),
        Source::Workspace => keychain_prefix(Some(&repository_root(config))),
    }
}

/// The name an item's own entry of the repository `config` has open had before ADR-113
/// (`repo:<root>/…` instead of `repo:<root>//…`), if `account` is one of that repository's and
/// that name can only have been written by this repository; `None` otherwise, and for personal
/// entries, whose names did not change.
///
/// The old name of `/work/a`'s `sub/orders/password` was also `/work/a/sub`'s `orders/password`
/// and `/work`'s `a/sub/orders/password`. It is read only when none of the folders it could be
/// split at (every text before a `/` of it but this root) is a repository now (it has a
/// `.spelaion/` or `.spelunk/`, or cannot be looked at) or one the user ever trusted (the trust
/// store names it), and when it holds no `//`, so it is never another repository's new name.
pub(crate) fn legacy_account(config: &Config, account: &str) -> Option<String> {
    let root = config.workspace_root.as_deref().map(canonical_folder)?;
    let own = account.strip_prefix(&keychain_prefix(Some(&root)))?;
    let legacy = format!("{}{own}", legacy_keychain_prefix(&root));
    legacy_is_own(config, &root, &legacy).then_some(legacy)
}

fn legacy_is_own(config: &Config, root: &Path, legacy: &str) -> bool {
    let Some(body) = legacy.strip_prefix("repo:") else {
        return false;
    };
    if body.contains("//") {
        return false;
    }
    let root = root.display().to_string();
    let others: Vec<&str> = body
        .match_indices('/')
        .map(|(at, _)| &body[..at])
        .filter(|folder| could_be_a_root(folder) && *folder != root)
        .collect();
    if others.is_empty() {
        return true;
    }
    // A trust store that cannot be read cannot say which folders were repositories.
    let Ok(trust) = crate::trust::TrustStore::load(&config.user_dir) else {
        return false;
    };
    others
        .iter()
        .all(|folder| !is_repository(Path::new(folder)) && !trust.knows(Path::new(folder)))
}

/// Whether a text could be a canonical root's: a Windows path never holds `/`, so there no
/// text before one of a name's `/` is a folder (the root is followed by the first of them).
#[cfg(windows)]
fn could_be_a_root(folder: &str) -> bool {
    !folder.is_empty() && !folder.contains('/')
}

#[cfg(not(windows))]
fn could_be_a_root(folder: &str) -> bool {
    !folder.is_empty()
}

/// Whether `folder` is a repository (it has `.spelaion/` or `.spelunk/`), or might be: a folder
/// that cannot be looked at counts as one.
fn is_repository(folder: &Path) -> bool {
    [WORKSPACE_DIR, crate::migrate::LEGACY_WORKSPACE_DIR]
        .iter()
        .any(|dir| match std::fs::symlink_metadata(folder.join(dir)) {
            Ok(_) => true,
            Err(e) => !matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ),
        })
}

/// Entry of a connection's password: `~/<id>/password` or `repo:<root>//<id>/password`, from
/// its identity (ADR-075).
pub fn connection_account(config: &Config, id: &ConnectionId) -> String {
    ConnectionKey::of(config, id).keychain_account()
}

/// Entry of an SSH key file's remembered passphrase (ADR-090): `key:<canonical path>`, shared
/// by every connection, hop and folder that uses the file. The name comes from the path the
/// key was read from, canonicalized here, never from text a file writes.
pub fn key_passphrase_account(key: &std::path::Path) -> String {
    format!("key:{}", crate::identity::canonical_folder(key).display())
}

/// Entry of a tunnel proxy's password (ADR-027): `~/tunnel/<name>/proxy/password` or
/// `repo:<root>//tunnel/<name>/proxy/password`.
pub fn proxy_account(config: &Config, source: Source, tunnel: &str) -> String {
    format!("{}tunnel/{tunnel}/proxy/password", prefix(config, source))
}

/// How the names the app gives keychain entries start: another connection's or profile's
/// (`~/`, `repo:`), a key's remembered passphrase (`key:`, ADR-090), and SpelaionSSH's, which
/// shares the keychain service (`ssh~/`, `ssh-repo:`, ADR-023). A named reference
/// (`keychain:<name>`) never starts so, in any layer (ADR-111).
const APP_NAMED: [&str; 5] = ["~/", "repo:", "key:", "ssh~/", "ssh-repo:"];

/// The start of an app-given entry's name that `name` has, if it has one.
pub(crate) fn app_named_prefix(name: &str) -> Option<&'static str> {
    APP_NAMED
        .iter()
        .copied()
        .find(|prefix| name.starts_with(prefix))
}

/// Entry a named reference `keychain:<name>` reads in a file of `source` loaded in `config`
/// (ADR-111): a personal file's is `<name>` itself, shared on purpose (with SpelaionSSH's
/// personal files too); a repository's is `repo:<root>//<name>`, under the repository's
/// canonical path as its own entries are, so a repository's file can only name its own. A name
/// that starts as the app's own names do is refused in every layer: the message says what to
/// write instead.
pub fn named_account(config: &Config, source: Source, name: &str) -> Result<String, String> {
    if let Some(prefix) = app_named_prefix(name) {
        return Err(format!(
            "keychain:{name} names an entry SpelaionDB keeps for something else (names that start with {prefix} belong to another connection, network profile or key): write \"keychain\" for this one's own entry, or choose a name of your own"
        ));
    }
    Ok(match source {
        Source::User => name.to_string(),
        Source::Workspace => format!("{}{name}", prefix(config, source)),
    })
}

/// Entry of a tunnel hop's password (`hop` counts from 0; the name counts from 1):
/// `~/tunnel/<name>/<n>/password` or `repo:<root>//tunnel/<name>/<n>/password`.
pub fn tunnel_account(config: &Config, source: Source, tunnel: &str, hop: usize) -> String {
    format!(
        "{}tunnel/{tunnel}/{}/password",
        prefix(config, source),
        hop + 1
    )
}
