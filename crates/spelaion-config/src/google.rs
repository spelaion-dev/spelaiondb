//! What a connection file of a Google engine may say (ADR-095). Without a host it is Google's
//! own service, whose host, port and TLS the core fixes; with one it is the emulator, which takes
//! no credential. The credential itself is a secret reference, resolved and used by the core.

use crate::model::{ConnectionFile, Engine, TlsModeConfig};

/// Firestore's own host: the only one a Firestore credential is ever sent to (ADR-095, point 5).
pub const FIRESTORE_HOST: &str = "firestore.googleapis.com";

/// Spanner's own host, likewise.
pub const SPANNER_HOST: &str = "spanner.googleapis.com";

/// The port and TLS of Google's own hosts.
pub const GOOGLE_PORT: u16 = 443;

/// The Google host a connection reaches, when it is one of Google's own and not an emulator.
/// Spanner files written before ADR-095 name it in `host`, so naming it means the same as
/// leaving it out. An emulator always names its host, through Kubernetes too: a Kubernetes
/// network profile (ADR-050) is not in the file, so its presence cannot decide this.
pub(crate) fn googles_own(file: &ConnectionFile) -> Option<&'static str> {
    match file.engine {
        Engine::Firestore => file.host.is_none().then_some(FIRESTORE_HOST),
        Engine::Spanner => file
            .host
            .as_deref()
            .is_none_or(|host| host.trim().eq_ignore_ascii_case(SPANNER_HOST))
            .then_some(SPANNER_HOST),
        _ => None,
    }
}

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

/// What a Spanner connection file may not say, as one line for the user (SDB-557).
pub(crate) fn check_spanner(file: &ConnectionFile) -> Result<(), String> {
    let google = googles_own(file).is_some();
    if file.user.is_some() {
        return Err(
            "Spanner has no user: its credential is a service account key or an access token in \
             `password`. Remove `user`"
                .into(),
        );
    }
    let tls = &file.tls;
    let default_mode = tls.mode == TlsModeConfig::default();
    // Google's host is verified whatever the file asks for, so a file that asked for TLS keeps
    // working; only turning it off says something that would not happen.
    let mode_ok = if google {
        tls.mode != TlsModeConfig::Disable
    } else {
        default_mode || tls.mode == TlsModeConfig::Disable
    };
    if !mode_ok || tls.ca.is_some() || tls.cert.is_some() || tls.key.is_some() {
        return Err(
            "Spanner's TLS is SpelaionDB's to decide: Google's host is always verified and the \
             emulator has none. Remove `[tls]`"
                .into(),
        );
    }
    if google {
        if file.port.is_some_and(|port| port != GOOGLE_PORT) {
            return Err(format!(
                "Google's Spanner is reached on port {GOOGLE_PORT}: remove `port`"
            ));
        }
        if file.kubernetes.is_some() {
            return Err(
                "Google's Spanner is not reached through Kubernetes: for an emulator there, \
                 name its host (for example `host = \"localhost\"`)"
                    .into(),
            );
        }
        if file.password.is_none() {
            return Err(
                "Google's Spanner needs a credential: set `password` to the secret holding a \
                 service account key or an access token (for example \
                 `{ secret = \"keychain\" }`), or set `host` to an emulator's (through Kubernetes \
                 too, for example `localhost`)"
                    .into(),
            );
        }
    } else if file.password.is_some() {
        return Err(format!(
            "a Spanner connection with a host of its own is the emulator, which takes no \
             credential: remove `password`. To reach Google's Spanner, remove `host` and `port`: \
             a credential is only sent to {SPANNER_HOST}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spanner(rest: &str) -> Result<(), String> {
        let text = format!(
            "schema_version = 1\nname = \"s\"\nengine = \"spanner\"\ndatabase = \"p/i/d\"\n{rest}"
        );
        check_spanner(&toml::from_str(&text).expect("a connection file"))
    }

    #[test]
    fn a_spanner_credential_goes_to_google_only() {
        let password = "password = { secret = \"keychain\" }\n";
        // As files were written before ADR-095, and as they are written now.
        assert_eq!(spanner(password), Ok(()));
        assert_eq!(
            spanner(&format!(
                "host = \"Spanner.GoogleAPIs.com\"\nport = 443\n{password}"
            )),
            Ok(())
        );
        assert_eq!(spanner("host = \"127.0.0.1\"\nport = 9020\n"), Ok(()));
        let elsewhere = spanner(&format!("host = \"evil.example\"\n{password}")).unwrap_err();
        assert!(elsewhere.contains("remove `password`"), "{elsewhere}");
        assert!(spanner("").unwrap_err().contains("needs a credential"));
        assert!(spanner(&format!("port = 8443\n{password}")).is_err());
        assert!(spanner(&format!("user = \"u\"\n{password}")).is_err());
        assert!(spanner(&format!("{password}[tls]\nmode = \"disable\"\n")).is_err());
        for mode in ["require", "verify-ca", "verify-full"] {
            let tls = format!("{password}[tls]\nmode = \"{mode}\"\n");
            assert_eq!(spanner(&tls), Ok(()), "{mode}");
        }
        // Through Kubernetes, the emulator names its host like anywhere else.
        let cluster = "[kubernetes]\nresource = \"svc/spanner\"\n";
        let unnamed = spanner(cluster).unwrap_err();
        assert!(unnamed.contains("host = \"localhost\""), "{unnamed}");
        assert_eq!(spanner(&format!("host = \"localhost\"\n{cluster}")), Ok(()));
    }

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
