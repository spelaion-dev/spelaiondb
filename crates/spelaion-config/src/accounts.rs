//! Names of the keychain entries used by `password = { secret = "keychain" }`.
//!
//! Repository entries include the repository's canonical path, so two projects with a
//! connection (or tunnel) of the same name never share a password: otherwise the password
//! of one project's server could be sent to another project's server. The path cannot be
//! chosen by the repository's content, unlike a name written in its files. Personal
//! entries start with `~/`. Moving a repository to another folder only means its passwords
//! are asked (and can be remembered) again. A repository's named reference
//! (`keychain:<name>`) is under the same path ([`named_account`], ADR-111).

use std::path::PathBuf;

use crate::identity::{ConnectionKey, canonical_folder, keychain_scope};
use crate::load::{Config, ConnectionId, Source};

fn scope(config: &Config, source: Source) -> String {
    match source {
        Source::User => keychain_scope(None),
        // Not reachable without a root for loaded repository entries; an empty folder is
        // kept distinct from personal ones.
        Source::Workspace => keychain_scope(Some(
            &config
                .workspace_root
                .as_deref()
                .map_or_else(PathBuf::new, canonical_folder),
        )),
    }
}

/// Entry of a connection's password: `~/<id>/password` or `repo:<root>/<id>/password`, from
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
/// `repo:<root>/tunnel/<name>/proxy/password`.
pub fn proxy_account(config: &Config, source: Source, tunnel: &str) -> String {
    format!("{}/tunnel/{tunnel}/proxy/password", scope(config, source))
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
/// personal files too); a repository's is `repo:<root>/<name>`, under the repository's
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
        Source::Workspace => format!("{}/{name}", scope(config, source)),
    })
}

/// Entry of a tunnel hop's password (`hop` counts from 0; the name counts from 1):
/// `~/tunnel/<name>/<n>/password` or `repo:<root>/tunnel/<name>/<n>/password`.
pub fn tunnel_account(config: &Config, source: Source, tunnel: &str, hop: usize) -> String {
    format!(
        "{}/tunnel/{tunnel}/{}/password",
        scope(config, source),
        hop + 1
    )
}
