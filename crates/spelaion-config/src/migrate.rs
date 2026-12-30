//! Moving to the Spelaion names (ADR-023) without losing anything. The old personal folder
//! is copied (never moved) on the first start, keychain entries are copied the first time
//! they are read, and a repository's `.spelunk/` is still read during the 0.4 versions.

use std::path::{Path, PathBuf};

use crate::error::ConfigError;

/// The repository folder's name before ADR-023: still read in 0.4, with a notice.
pub const LEGACY_WORKSPACE_DIR: &str = ".spelunk";

/// The keychain service before ADR-023: entries are copied from it the first time they are
/// read, and deleted with today's.
pub(crate) const LEGACY_KEYCHAIN_SERVICE: &str = "SpelunkDB";

/// The personal folder's name before ADR-023, next to the new one.
const LEGACY_USER_DIR: &str = "spelunkdb";

/// The product's own local database (history, audit, settings) in the personal folder:
/// under `db/`, so the folder can be shared with the brand's other products (ADR-023).
pub fn state_db(user_dir: &Path) -> PathBuf {
    user_dir.join("db").join("state.db")
}

/// The personal folder before ADR-023, for the default one (`…/spelaion` → `…/spelunkdb`).
pub fn legacy_user_dir() -> Option<PathBuf> {
    crate::load::default_user_dir()
        .and_then(|dir| dir.parent().map(|parent| parent.join(LEGACY_USER_DIR)))
}

/// On the first start after the rename: copies the old personal folder to the new one, with
/// the local database under `db/`. The old folder stays as it was, as a backup. Nothing is
/// done if the new folder already exists or there is no old one. Returns whether it copied.
pub fn migrate_user_dir(old: &Path, new: &Path) -> Result<bool, ConfigError> {
    if new.exists() || !old.is_dir() {
        return Ok(false);
    }
    // Copied next to its final place and renamed at the end: an interruption never leaves
    // a half-copied folder that would stop the next start from copying again.
    let staging = new.with_extension("migrating");
    if staging.exists() {
        std::fs::remove_dir_all(&staging).map_err(|e| ConfigError::new(&staging, e.to_string()))?;
    }
    copy_dir(old, &staging)?;
    let db = staging.join("db");
    for name in ["state.db", "state.db-wal", "state.db-shm"] {
        let from = staging.join(name);
        if from.is_file() {
            std::fs::create_dir_all(&db).map_err(|e| ConfigError::new(&db, e.to_string()))?;
            std::fs::rename(&from, db.join(name))
                .map_err(|e| ConfigError::new(&from, e.to_string()))?;
        }
    }
    std::fs::rename(&staging, new).map_err(|e| ConfigError::new(new, e.to_string()))?;
    Ok(true)
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), ConfigError> {
    std::fs::create_dir_all(to).map_err(|e| ConfigError::new(to, e.to_string()))?;
    let entries = std::fs::read_dir(from).map_err(|e| ConfigError::new(from, e.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|e| ConfigError::new(from, e.to_string()))?;
        let source = entry.path();
        let target = to.join(entry.file_name());
        let kind = entry
            .file_type()
            .map_err(|e| ConfigError::new(&source, e.to_string()))?;
        if kind.is_dir() {
            copy_dir(&source, &target)?;
        } else if kind.is_file() {
            std::fs::copy(&source, &target)
                .map_err(|e| ConfigError::new(&source, e.to_string()))?;
        }
    }
    Ok(())
}

/// Reads a keychain entry, falling back to the old service: an entry found there is copied
/// to the new one (and left where it was). `get` and `set` take the service and the account.
pub(crate) fn keychain_get_or_migrate(
    account: &str,
    service: &str,
    get: impl Fn(&str, &str) -> Result<Option<String>, String>,
    set: impl Fn(&str, &str, &str) -> Result<(), String>,
) -> Result<Option<String>, String> {
    if let Some(secret) = get(service, account)? {
        return Ok(Some(secret));
    }
    match get(LEGACY_KEYCHAIN_SERVICE, account)? {
        Some(secret) => {
            // Not copying is not a reason to fail: the old entry still works.
            let _ = set(service, account, &secret);
            Ok(Some(secret))
        }
        None => Ok(None),
    }
}

/// Deletes a keychain entry from today's service and from the old one, where
/// [`keychain_get_or_migrate`] would find it again. Both are tried, and either one that stays is
/// an error. `delete` takes the service and the account, and nothing to delete is not an error.
pub(crate) fn keychain_delete_with_old(
    account: &str,
    service: &str,
    delete: impl Fn(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    let current = delete(service, account);
    let old = delete(LEGACY_KEYCHAIN_SERVICE, account).map_err(|message| {
        format!(
            "the copy saved when the app was called {LEGACY_KEYCHAIN_SERVICE} stayed: {message}"
        )
    });
    match (current, old) {
        (Ok(()), old) => old,
        (Err(current), Ok(())) => Err(current),
        (Err(current), Err(old)) => Err(format!("{current}; {old}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::{forget, forget_own, read_own};
    use crate::{
        CommandError, ConnectionId, KEYCHAIN_SERVICE, SecretBackend, Source, delete_connection,
        load, move_connection,
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    #[test]
    fn old_keychain_entries_are_copied_on_first_read_and_kept() {
        let store = RefCell::new(BTreeMap::from([
            (
                ("SpelunkDB".to_string(), "~/orders/password".to_string()),
                "old-secret".to_string(),
            ),
            (
                ("Spelaion".to_string(), "~/new/password".to_string()),
                "new-secret".to_string(),
            ),
        ]));
        let get = |service: &str, account: &str| {
            Ok(store
                .borrow()
                .get(&(service.to_string(), account.to_string()))
                .cloned())
        };
        let set = |service: &str, account: &str, secret: &str| {
            store.borrow_mut().insert(
                (service.to_string(), account.to_string()),
                secret.to_string(),
            );
            Ok(())
        };
        let read = |account: &str| keychain_get_or_migrate(account, "Spelaion", get, set);
        assert_eq!(
            read("~/new/password").unwrap().as_deref(),
            Some("new-secret")
        );
        assert_eq!(
            read("~/orders/password").unwrap().as_deref(),
            Some("old-secret")
        );
        let store = store.borrow();
        assert_eq!(
            store
                .get(&("Spelaion".into(), "~/orders/password".into()))
                .map(String::as_str),
            Some("old-secret"),
            "copied to the new service"
        );
        assert!(
            store.contains_key(&("SpelunkDB".into(), "~/orders/password".into())),
            "the old entry stays"
        );
        drop(store);
        assert_eq!(read("~/missing/password").unwrap(), None);
    }

    #[test]
    fn an_entry_that_stays_in_either_service_is_said_and_the_other_is_still_deleted() {
        for (stuck, said) in [
            (vec!["Spelaion"], "Spelaion is locked"),
            (
                vec!["SpelunkDB"],
                "the copy saved when the app was called SpelunkDB stayed: SpelunkDB is locked",
            ),
            (
                vec!["Spelaion", "SpelunkDB"],
                "Spelaion is locked; the copy saved when the app was called SpelunkDB stayed: SpelunkDB is locked",
            ),
        ] {
            let tried = RefCell::new(Vec::new());
            let result = keychain_delete_with_old("~/orders/password", "Spelaion", |service, _| {
                tried.borrow_mut().push(service.to_string());
                if stuck.contains(&service) {
                    return Err(format!("{service} is locked"));
                }
                Ok(())
            });
            assert_eq!(result, Err(said.to_string()));
            assert_eq!(*tried.borrow(), ["Spelaion", "SpelunkDB"]);
        }
    }

    /// A keychain in memory with both services, read and deleted as `SystemBackend` does.
    #[derive(Default)]
    struct Keychain(Mutex<BTreeMap<(String, String), String>>);

    impl Keychain {
        fn save(&self, service: &str, account: &str, secret: &str) {
            let entry = (service.to_string(), account.to_string());
            self.0.lock().unwrap().insert(entry, secret.to_string());
        }

        fn saved(&self, service: &str, account: &str) -> Option<String> {
            let entry = (service.to_string(), account.to_string());
            self.0.lock().unwrap().get(&entry).cloned()
        }

        fn has(&self, service: &str, account: &str) -> bool {
            self.saved(service, account).is_some()
        }
    }

    impl SecretBackend for Keychain {
        fn keychain_get(&self, account: &str) -> Result<Option<String>, String> {
            keychain_get_or_migrate(
                account,
                KEYCHAIN_SERVICE,
                |service, account| Ok(self.saved(service, account)),
                |service, account, secret| {
                    self.save(service, account, secret);
                    Ok(())
                },
            )
        }

        fn keychain_set(&self, account: &str, secret: &str) -> Result<(), String> {
            self.save(KEYCHAIN_SERVICE, account, secret);
            Ok(())
        }

        fn keychain_delete(&self, account: &str) -> Result<(), String> {
            keychain_delete_with_old(account, KEYCHAIN_SERVICE, |service, account| {
                let entry = (service.to_string(), account.to_string());
                self.0.lock().unwrap().remove(&entry);
                Ok(())
            })
        }

        fn env(&self, _name: &str) -> Option<String> {
            None
        }

        fn run(&self, program: &str, _args: &[&str]) -> Result<String, CommandError> {
            Err(format!("{program} is not run here").into())
        }

        fn run_shell(&self, _command: &str) -> Result<String, CommandError> {
            Err("no command is run here".to_string().into())
        }
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "spelaion-old-keychain-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A connection of the folder `connections` whose password is in the keychain.
    fn connection(connections: &Path, name: &str) {
        std::fs::create_dir_all(connections).unwrap();
        std::fs::write(
            connections.join(format!("{name}.toml")),
            "schema_version = 1\nengine = 'postgres'\nhost = 'db'\nuser = 'ann'\ndatabase = 'shop'\npassword = { secret = 'keychain' }\n",
        )
        .unwrap();
    }

    fn personal(name: &str) -> ConnectionId {
        ConnectionId {
            source: Source::User,
            path: name.to_string(),
        }
    }

    #[test]
    fn a_deleted_password_does_not_come_back() {
        let keychain = Keychain::default();
        let account = "~/deleted/password";
        keychain.save(LEGACY_KEYCHAIN_SERVICE, account, "fake-old");
        // Read or not before it is deleted, and with a newer one over it.
        for newer in [None, Some("fake-new")] {
            if let Some(newer) = newer {
                keychain.save(LEGACY_KEYCHAIN_SERVICE, account, "fake-old");
                keychain.keychain_set(account, newer).unwrap();
            }
            forget(&keychain, account).unwrap();
            assert_eq!(keychain.keychain_get(account), Ok(None));
            assert!(!keychain.has(LEGACY_KEYCHAIN_SERVICE, account));
        }
        // Nothing to delete is not an error.
        forget(&keychain, account).unwrap();
    }

    #[test]
    fn one_that_nobody_deleted_is_still_read_and_copied() {
        let keychain = Keychain::default();
        let account = "~/kept/password";
        keychain.save(LEGACY_KEYCHAIN_SERVICE, account, "fake-old");
        for _ in 0..2 {
            let read = keychain.keychain_get(account).unwrap();
            assert_eq!(read.as_deref(), Some("fake-old"));
            assert!(keychain.has(KEYCHAIN_SERVICE, account));
        }
    }

    #[test]
    fn a_new_connection_does_not_get_the_password_of_a_deleted_one() {
        let keychain = Keychain::default();
        let user_dir = folder("deleted-connection");
        let connections = user_dir.join("connections");
        connection(&connections, "reused");
        let config = load(None, &user_dir);
        let account = crate::accounts::connection_account(&config, &personal("reused"));
        keychain.save(LEGACY_KEYCHAIN_SERVICE, &account, "fake-old");
        let read = read_own(&keychain, &config, &account).unwrap();
        assert_eq!(read.as_deref(), Some("fake-old"));

        delete_connection(&config, &personal("reused"), &keychain).unwrap();
        connection(&connections, "reused");
        let config = load(None, &user_dir);
        assert!(config.connection(&personal("reused")).is_some());
        assert_eq!(read_own(&keychain, &config, &account), Ok(None));
        let _ = std::fs::remove_dir_all(user_dir);
    }

    #[test]
    fn a_moved_connection_takes_its_password_and_leaves_none() {
        let keychain = Keychain::default();
        let user_dir = folder("moved-connection");
        connection(&user_dir.join("connections"), "moving");
        let config = load(None, &user_dir);
        let old = crate::accounts::connection_account(&config, &personal("moving"));
        keychain.save(LEGACY_KEYCHAIN_SERVICE, &old, "fake-old");

        let mut trust = crate::TrustStore::load(&user_dir).unwrap();
        let id = personal("moving");
        let moved = move_connection(&config, &mut trust, &id, "prod", &keychain).unwrap();
        assert!(moved.password_moved);
        assert_eq!(moved.password_left, None);
        let new = crate::accounts::connection_account(&config, &moved.id);
        assert_ne!(new, old);
        let read = keychain.keychain_get(&new).unwrap();
        assert_eq!(read.as_deref(), Some("fake-old"));
        assert_eq!(keychain.keychain_get(&old), Ok(None));
        assert!(!keychain.has(LEGACY_KEYCHAIN_SERVICE, &old));
        let _ = std::fs::remove_dir_all(user_dir);
    }

    #[test]
    fn another_server_does_not_get_the_password_of_the_one_before() {
        let keychain = Keychain::default();
        let user_dir = folder("replaced");
        std::fs::create_dir_all(user_dir.join("tunnels")).unwrap();
        std::fs::write(
            user_dir.join("tunnels/office.toml"),
            "schema_version = 1\n\n[[hops]]\nhost = 'jump'\nuser = 'ann'\nauth = ['password']\npassword = { secret = 'keychain' }\n",
        )
        .unwrap();
        connection(&user_dir.join("connections"), "changed");
        let config = load(None, &user_dir);

        // A network profile's server is replaced, with no password typed for the new one.
        let hop = crate::accounts::tunnel_account(&config, Source::User, "office", 0);
        keychain.save(LEGACY_KEYCHAIN_SERVICE, &hop, "fake-old");
        assert!(read_own(&keychain, &config, &hop).unwrap().is_some());
        let entry = config.tunnel_for(Source::User, "office").unwrap();
        let mut draft = crate::TunnelDraft::from_entry(entry);
        draft.hops[0].host = "another".into();
        let typed = crate::TunnelPasswords::default();
        crate::update_tunnel(&config, Source::User, "office", &draft, &typed, &keychain).unwrap();
        assert_eq!(read_own(&keychain, &config, &hop), Ok(None));

        // A connection stops saving its password, and saves it again with none typed.
        let id = personal("changed");
        let account = crate::accounts::connection_account(&config, &id);
        keychain.save(LEGACY_KEYCHAIN_SERVICE, &account, "fake-old");
        for choice in [
            crate::PasswordChoice::Prompt,
            crate::PasswordChoice::Keychain,
        ] {
            let config = load(None, &user_dir);
            let entry = config.connection(&id).unwrap();
            let mut draft = crate::ConnectionDraft::from_entry(entry);
            draft.password = choice;
            crate::update_connection(&config, &id, &draft, None, &keychain).unwrap();
        }
        assert_eq!(read_own(&keychain, &config, &account), Ok(None));
        let _ = std::fs::remove_dir_all(user_dir);
    }

    /// A repository's entry that has both the old service and its name before ADR-113.
    #[test]
    fn a_repositorys_entry_under_its_older_name_is_read_and_does_not_come_back() {
        let keychain = Keychain::default();
        let user_dir = folder("repository-user");
        let repository = folder("repository");
        connection(&repository.join(".spelaion/connections"), "team");
        let config = load(Some(&repository), &user_dir);
        let id = ConnectionId {
            source: Source::Workspace,
            path: "team".to_string(),
        };
        assert!(config.connection(&id).is_some());
        let account = crate::accounts::connection_account(&config, &id);
        let older = crate::accounts::legacy_account(&config, &account).unwrap();

        // Deleted before anything read it.
        keychain.save(LEGACY_KEYCHAIN_SERVICE, &older, "fake-old");
        forget_own(&keychain, &config, &account).unwrap();
        assert_eq!(read_own(&keychain, &config, &account), Ok(None));
        // Read, which moves it to its name of today, and then deleted.
        keychain.save(LEGACY_KEYCHAIN_SERVICE, &older, "fake-old");
        let read = read_own(&keychain, &config, &account).unwrap();
        assert_eq!(read.as_deref(), Some("fake-old"));
        assert!(keychain.has(KEYCHAIN_SERVICE, &account));
        assert!(!keychain.has(LEGACY_KEYCHAIN_SERVICE, &older));
        forget_own(&keychain, &config, &account).unwrap();
        assert_eq!(read_own(&keychain, &config, &account), Ok(None));
        let _ = std::fs::remove_dir_all(user_dir);
        let _ = std::fs::remove_dir_all(repository);
    }
}
