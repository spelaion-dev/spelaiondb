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

/// Deletes a keychain entry from the old service, where [`keychain_get_or_migrate`] would find it
/// again, and then from today's. If the old one stays, so does today's: without it, the next read
/// would give an older password. `delete` takes the service and the account, and nothing to delete
/// is not an error.
pub(crate) fn keychain_delete_with_old(
    account: &str,
    service: &str,
    delete: impl Fn(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    delete(LEGACY_KEYCHAIN_SERVICE, account).map_err(|message| {
        format!(
            "the keychain did not delete the password, nor one saved when the app was called {LEGACY_KEYCHAIN_SERVICE} if there is any: {message}"
        )
    })?;
    delete(service, account)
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

    /// A keychain in memory with both services, read and deleted as `SystemBackend` does.
    #[derive(Default)]
    struct Keychain {
        entries: Mutex<BTreeMap<(String, String), String>>,
        /// What fails: writing or deleting an entry, by its service and account.
        refused: Mutex<Vec<(Refused, String, String)>>,
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Refused {
        Write,
        Delete,
    }

    impl Keychain {
        fn save(&self, service: &str, account: &str, secret: &str) {
            let entry = (service.to_string(), account.to_string());
            self.entries
                .lock()
                .unwrap()
                .insert(entry, secret.to_string());
        }

        fn saved(&self, service: &str, account: &str) -> Option<String> {
            let entry = (service.to_string(), account.to_string());
            self.entries.lock().unwrap().get(&entry).cloned()
        }

        fn has(&self, service: &str, account: &str) -> bool {
            self.saved(service, account).is_some()
        }

        fn refuse(&self, what: Refused, service: &str, account: &str) {
            let refused = (what, service.to_string(), account.to_string());
            self.refused.lock().unwrap().push(refused);
        }

        fn allowed(&self, what: Refused, service: &str, account: &str) -> Result<(), String> {
            let asked = (what, service.to_string(), account.to_string());
            if self.refused.lock().unwrap().contains(&asked) {
                return Err(format!("{service} is locked"));
            }
            Ok(())
        }
    }

    impl SecretBackend for Keychain {
        fn keychain_get(&self, account: &str) -> Result<Option<String>, String> {
            keychain_get_or_migrate(
                account,
                KEYCHAIN_SERVICE,
                |service, account| Ok(self.saved(service, account)),
                |service, account, secret| {
                    self.allowed(Refused::Write, service, account)?;
                    self.save(service, account, secret);
                    Ok(())
                },
            )
        }

        fn keychain_set(&self, account: &str, secret: &str) -> Result<(), String> {
            self.allowed(Refused::Write, KEYCHAIN_SERVICE, account)?;
            self.save(KEYCHAIN_SERVICE, account, secret);
            Ok(())
        }

        fn keychain_delete(&self, account: &str) -> Result<(), String> {
            keychain_delete_with_old(account, KEYCHAIN_SERVICE, |service, account| {
                self.allowed(Refused::Delete, service, account)?;
                let entry = (service.to_string(), account.to_string());
                self.entries.lock().unwrap().remove(&entry);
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
        let base = folder("older-name");
        let (config, account, older) = repositorys(&base);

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
        let _ = std::fs::remove_dir_all(base);
    }

    /// The configuration of a repository under `base` with a connection, and the names its entry
    /// has today and had before ADR-113.
    fn repositorys(base: &Path) -> (crate::Config, String, String) {
        let (user_dir, repository) = (base.join("user"), base.join("repository"));
        connection(&repository.join(".spelaion/connections"), "team");
        let config = load(Some(&repository), &user_dir);
        let id = ConnectionId {
            source: Source::Workspace,
            path: "team".to_string(),
        };
        let account = crate::accounts::connection_account(&config, &id);
        let older = crate::accounts::legacy_account(&config, &account).unwrap();
        (config, account, older)
    }

    #[test]
    fn one_that_cannot_be_copied_is_used_all_the_same() {
        let keychain = Keychain::default();
        let account = "~/kept/password";
        keychain.save(LEGACY_KEYCHAIN_SERVICE, account, "fake-old");
        keychain.refuse(Refused::Write, KEYCHAIN_SERVICE, account);
        for _ in 0..2 {
            let read = keychain.keychain_get(account).unwrap();
            assert_eq!(read.as_deref(), Some("fake-old"));
            assert!(!keychain.has(KEYCHAIN_SERVICE, account));
        }
    }

    /// The connection goes on as it was, with the password it had and not an older one.
    #[test]
    fn an_old_entry_that_stays_keeps_todays_and_is_said() {
        let keychain = Keychain::default();
        let user_dir = folder("stays");
        connection(&user_dir.join("connections"), "stays");
        let config = load(None, &user_dir);
        let id = personal("stays");
        let account = crate::accounts::connection_account(&config, &id);
        keychain.save(LEGACY_KEYCHAIN_SERVICE, &account, "fake-old");
        keychain.save(KEYCHAIN_SERVICE, &account, "fake-new");
        keychain.refuse(Refused::Delete, LEGACY_KEYCHAIN_SERVICE, &account);

        let mut draft = crate::ConnectionDraft::from_entry(config.connection(&id).unwrap());
        draft.password = crate::PasswordChoice::Prompt;
        let error = crate::update_connection(&config, &id, &draft, None, &keychain).unwrap_err();
        let error = error.to_string();
        assert!(
            error.contains("when the app was called SpelunkDB"),
            "{error}"
        );
        assert!(error.contains("SpelunkDB is locked"), "{error}");
        let config = load(None, &user_dir);
        let entry = config.connection(&id).unwrap();
        assert!(crate::connection_password_stored(&config, entry, &keychain));
        let read = read_own(&keychain, &config, &account).unwrap();
        assert_eq!(read.as_deref(), Some("fake-new"));

        // Today's is the one that stays: said as well.
        let keychain = Keychain::default();
        keychain.save(KEYCHAIN_SERVICE, &account, "fake-new");
        keychain.refuse(Refused::Delete, KEYCHAIN_SERVICE, &account);
        let stayed = forget(&keychain, &account);
        assert_eq!(stayed, Err("Spelaion is locked".to_string()));
        let _ = std::fs::remove_dir_all(user_dir);
    }

    #[test]
    fn each_name_of_an_entry_is_deleted_though_the_other_stays_and_that_is_said() {
        let base = folder("both-names");
        let (config, account, older) = repositorys(&base);
        for (stays, goes) in [(&account, &older), (&older, &account)] {
            let keychain = Keychain::default();
            keychain.save(KEYCHAIN_SERVICE, &account, "fake-new");
            keychain.save(KEYCHAIN_SERVICE, &older, "fake-old");
            keychain.refuse(Refused::Delete, KEYCHAIN_SERVICE, stays);
            let error = forget_own(&keychain, &config, &account).unwrap_err();
            assert!(error.contains("Spelaion is locked"), "{error}");
            assert_eq!(error.contains(&older), *stays == older, "{error}");
            assert!(keychain.has(KEYCHAIN_SERVICE, stays));
            assert!(!keychain.has(KEYCHAIN_SERVICE, goes));
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn an_entry_that_cannot_be_moved_to_its_name_stays_under_the_older_one() {
        let base = folder("not-moved");
        let (config, account, older) = repositorys(&base);
        let keychain = Keychain::default();
        keychain.save(KEYCHAIN_SERVICE, &older, "fake-old");
        keychain.refuse(Refused::Write, KEYCHAIN_SERVICE, &account);
        for _ in 0..2 {
            let read = read_own(&keychain, &config, &account).unwrap();
            assert_eq!(read.as_deref(), Some("fake-old"));
            assert!(keychain.has(KEYCHAIN_SERVICE, &older));
        }
        let _ = std::fs::remove_dir_all(base);
    }

    /// What a deleted item left under the name from before ADR-113 is not a new one's either.
    #[test]
    fn what_was_left_under_the_older_name_is_not_for_a_new_item() {
        let base = folder("older-left");
        let keychain = Keychain::default();
        let (config, account, older) = repositorys(&base);
        let repository = base.join("repository");
        let reload = || load(Some(&repository), &base.join("user"));
        let team = ConnectionId {
            source: Source::Workspace,
            path: "team".to_string(),
        };
        let draft = crate::ConnectionDraft::from_entry(config.connection(&team).unwrap());
        let gone = |config: &crate::Config, account: &str, older: &str| {
            assert_eq!(read_own(&keychain, config, account), Ok(None));
            assert!(!keychain.has(KEYCHAIN_SERVICE, older));
        };

        // A new connection.
        std::fs::remove_file(repository.join(".spelaion/connections/team.toml")).unwrap();
        keychain.save(KEYCHAIN_SERVICE, &older, "fake-old");
        crate::add_connection(&reload(), &draft, None, &keychain).unwrap();
        gone(&reload(), &account, &older);

        // One that is edited to start saving its password.
        for choice in [
            crate::PasswordChoice::Prompt,
            crate::PasswordChoice::Keychain,
        ] {
            keychain.save(KEYCHAIN_SERVICE, &older, "fake-old");
            let edited = crate::ConnectionDraft {
                password: choice,
                ..draft.clone()
            };
            crate::update_connection(&reload(), &team, &edited, None, &keychain).unwrap();
        }
        gone(&reload(), &account, &older);

        // A new network profile.
        let tunnels = base.join("user/tunnels");
        std::fs::create_dir_all(&tunnels).unwrap();
        std::fs::write(
            tunnels.join("office.toml"),
            "schema_version = 1\n\n[[hops]]\nhost = 'jump'\nuser = 'ann'\nauth = ['password']\npassword = { secret = 'keychain' }\n",
        )
        .unwrap();
        let config = reload();
        let mut profile =
            crate::TunnelDraft::from_entry(config.tunnel_for(Source::User, "office").unwrap());
        profile.source = Source::Workspace;
        let hop = crate::accounts::tunnel_account(&config, Source::Workspace, "office", 0);
        let older = crate::accounts::legacy_account(&config, &hop).unwrap();
        keychain.save(KEYCHAIN_SERVICE, &older, "fake-old");
        let none = crate::TunnelPasswords::default();
        crate::add_tunnel(&config, &profile, &none, &keychain).unwrap();
        gone(&reload(), &hop, &older);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn both_names_of_an_entry_are_said_when_both_stay() {
        let base = folder("both-stay");
        let (config, account, older) = repositorys(&base);
        let keychain = Keychain::default();
        keychain.refuse(Refused::Delete, KEYCHAIN_SERVICE, &account);
        keychain.refuse(Refused::Delete, LEGACY_KEYCHAIN_SERVICE, &older);
        let error = forget_own(&keychain, &config, &account).unwrap_err();
        assert!(error.contains("Spelaion is locked"), "{error}");
        assert!(error.contains(&older), "{error}");
        assert!(error.contains("SpelunkDB is locked"), "{error}");
        let _ = std::fs::remove_dir_all(base);
    }

    /// Nobody knows then whether there is an old entry, so it is not said that there is.
    #[test]
    fn a_keychain_that_does_not_answer_does_not_say_there_is_an_old_entry() {
        let keychain = Keychain::default();
        let account = "~/new/password";
        keychain.refuse(Refused::Delete, LEGACY_KEYCHAIN_SERVICE, account);
        let error = forget(&keychain, account).unwrap_err();
        assert!(error.contains("if there is any"), "{error}");
        assert!(error.contains("SpelunkDB is locked"), "{error}");
    }
}
