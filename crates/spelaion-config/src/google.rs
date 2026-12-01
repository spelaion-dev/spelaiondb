//! What a connection file of a Google engine may say (ADR-095). Without a host it is Google's
//! own service, whose host, port and TLS the core fixes; with one it is the emulator, which takes
//! no credential. The credential itself is a secret reference, resolved and used by the core.

use crate::model::{ConnectionFile, TlsModeConfig};

/// Firestore's own host: the only one a Firestore credential is ever sent to (ADR-095, point 5).
pub const FIRESTORE_HOST: &str = "firestore.googleapis.com";

/// The port and TLS of Google's own hosts.
pub const GOOGLE_PORT: u16 = 443;

/// Whether `database` names a Firestore database as Google writes it:
/// `projects/<project>/databases/<database>`, each part plain (letters, digits and `-_.:()`,
/// as project ids, `(default)` and named databases are).
pub fn firestore_database_ok(database: &str) -> bool {
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:()".contains(&b))
    };
    matches!(
        database.split('/').collect::<Vec<_>>().as_slice(),
        ["projects", project, "databases", name] if plain(project) && plain(name)
    )
}

/// What a Firestore connection file may not say, as one line for the user.
pub(crate) fn check_firestore(file: &ConnectionFile) -> Result<(), String> {
    if let Some(database) = &file.database
        && !database.contains("${")
        && !firestore_database_ok(database)
    {
        return Err(format!(
            "a Firestore database is projects/<project>/databases/<database> (the default one is \
             projects/<project>/databases/(default)), not {database:?}"
        ));
    }
    if file
        .host
        .as_deref()
        .is_some_and(|host| host.trim().eq_ignore_ascii_case(FIRESTORE_HOST))
    {
        return Err(format!(
            "leave `host` out to reach Google's own Firestore: SpelaionDB connects to \
             {FIRESTORE_HOST} itself, and a host names the emulator"
        ));
    }
    if file.tls.mode != TlsModeConfig::default() || file.tls.ca.is_some() {
        return Err(
            "Firestore's TLS is SpelaionDB's to decide: Google's host is always verified and the \
             emulator has none. Remove `[tls]`"
                .into(),
        );
    }
    if file.user.is_some() {
        return Err(
            "Firestore has no user: its credential is a service account key or an access token in \
             `password`. Remove `user`"
                .into(),
        );
    }
    match (&file.host, &file.password) {
        // ADR-095, point 6: the emulator takes no credential, so none is ever sent to a host
        // the file chose.
        (Some(_), Some(_)) => Err(
            "the Firestore emulator (a connection with a host) takes no credential: remove \
             `password`, or remove `host` to reach Google's own Firestore"
                .into(),
        ),
        (None, None) => Err(
            "Google's Firestore needs a credential: set `password` to the secret holding a \
             service account key or an access token (for example `{ secret = \"keychain\" }`), \
             or set `host` to an emulator's"
                .into(),
        ),
        (None, Some(_)) if file.kubernetes.is_some() => Err(
            "Google's Firestore is not reached through Kubernetes: set `host` to the emulator's"
                .into(),
        ),
        (Some(_), None) | (None, Some(_)) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_is_named_as_google_names_it() {
        assert!(firestore_database_ok("projects/demo/databases/(default)"));
        assert!(firestore_database_ok("projects/my-proj-1/databases/orders"));
        assert!(!firestore_database_ok(
            "projects/demo/databases/(default)/documents"
        ));
        assert!(!firestore_database_ok("demo"));
        assert!(!firestore_database_ok("projects//databases/x"));
        assert!(!firestore_database_ok("projects/a b/databases/x"));
        assert!(!firestore_database_ok("projects/a/databases/x?y"));
    }
}
