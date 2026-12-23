//! A keychain in a plain file, for the smoke test's builds only (SDB-538): the Windows smoke
//! drives the real app, and an import of connections (ADR-088) or any saved password would
//! otherwise land in the user's real Credential Manager.
//!
//! **It exists only with the `test-keychain` feature**, which only `spelaion-desktop`'s `e2e`
//! feature turns on (the smoke's builds, never a release: `apps/desktop/scripts/e2e-feature.test.mjs`
//! checks the manifests, the gates and the workflows). Without it [`use_test_keychain`] is not
//! compiled at all, so no configuration file, variable or screen of a release can choose it.
//! The store itself is also compiled for this crate's unit tests, which never install it.
//!
//! The file holds the passwords as plain JSON: it is meant for the smoke's temporary personal
//! folder, which the run deletes, and nothing else. It is installed as `keyring-core`'s default
//! store, so [`crate::SystemBackend`] reads and writes it exactly as it would the system's
//! keychain: every caller above is the code a release runs.
use std::any::Any;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use keyring_core::api::{CredentialApi, CredentialStoreApi};
use keyring_core::{Credential, CredentialPersistence, Entry, Error, Result};

use crate::atomic_file::{self, NewFileMode};

/// Added to the file's name, the empty file that makes this keychain say it is only in memory
/// (SDB-228), as a Linux one may be: the smoke sees what the app says then. It keeps its entries
/// all the same.
const IN_MEMORY_MARK: &str = ".in-memory";

/// Service → account → password, as written to the file.
type Entries = BTreeMap<String, BTreeMap<String, String>>;

/// The file and the lock every read-modify-write of it holds, shared by all its entries.
struct Shared {
    path: PathBuf,
    lock: Mutex<()>,
}

impl Shared {
    fn read(&self) -> Result<Entries> {
        match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                Error::BadStoreFormat(format!(
                    "the test keychain {} is not its JSON: {e}",
                    self.path.display()
                ))
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Entries::new()),
            Err(e) => Err(Error::NoStorageAccess(Box::new(e))),
        }
    }

    fn write(&self, entries: &Entries) -> Result<()> {
        let bytes =
            serde_json::to_vec_pretty(entries).map_err(|e| Error::PlatformFailure(Box::new(e)))?;
        atomic_file::replace(&self.path, &bytes, NewFileMode::OwnerOnly)
            .map_err(|e| Error::NoStorageAccess(Box::new(e)))
    }

    /// Runs `change` on the file's entries under the lock, and writes them back when it says so.
    fn update<T>(&self, change: impl FnOnce(&mut Entries) -> Result<(T, bool)>) -> Result<T> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut entries = self.read()?;
        let (value, changed) = change(&mut entries)?;
        if changed {
            self.write(&entries)?;
        }
        Ok(value)
    }
}

/// The test keychain: every entry built from it reads and writes one file.
pub(crate) struct Store {
    shared: Arc<Shared>,
}

impl Store {
    pub(crate) fn new(path: &Path) -> Self {
        Store {
            shared: Arc::new(Shared {
                path: path.to_path_buf(),
                lock: Mutex::new(()),
            }),
        }
    }
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TestKeychain")
            .field("path", &self.shared.path)
            .finish()
    }
}

impl CredentialStoreApi for Store {
    fn vendor(&self) -> String {
        "SpelaionDB test keychain (smoke builds only)".to_string()
    }

    fn id(&self) -> String {
        self.shared.path.display().to_string()
    }

    fn build(
        &self,
        service: &str,
        user: &str,
        modifiers: Option<&HashMap<&str, &str>>,
    ) -> Result<Entry> {
        if modifiers.is_some_and(|m| !m.is_empty()) {
            return Err(Error::NotSupportedByStore(
                "the test keychain takes no entry modifiers".to_string(),
            ));
        }
        Ok(Entry::new_with_credential(Arc::new(Cred {
            shared: Arc::clone(&self.shared),
            service: service.to_string(),
            account: user.to_string(),
        })))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn persistence(&self) -> CredentialPersistence {
        let mut mark = self.shared.path.clone().into_os_string();
        mark.push(IN_MEMORY_MARK);
        if Path::new(&mark).exists() {
            CredentialPersistence::UntilReboot
        } else {
            CredentialPersistence::UntilDelete
        }
    }
}

/// One entry of the test keychain. It holds its name, never its password: its `Debug` shows
/// nothing secret.
struct Cred {
    shared: Arc<Shared>,
    service: String,
    account: String,
}

impl fmt::Debug for Cred {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TestKeychainEntry")
            .field("service", &self.service)
            .field("account", &self.account)
            .finish()
    }
}

impl CredentialApi for Cred {
    fn set_secret(&self, secret: &[u8]) -> Result<()> {
        // The app only ever stores passwords, which are text.
        let secret =
            String::from_utf8(secret.to_vec()).map_err(|e| Error::BadEncoding(e.into_bytes()))?;
        self.shared.update(|entries| {
            entries
                .entry(self.service.clone())
                .or_default()
                .insert(self.account.clone(), secret);
            Ok(((), true))
        })
    }

    fn get_secret(&self) -> Result<Vec<u8>> {
        self.shared.update(|entries| {
            let secret = entries
                .get(&self.service)
                .and_then(|accounts| accounts.get(&self.account))
                .ok_or(Error::NoEntry)?;
            Ok((secret.clone().into_bytes(), false))
        })
    }

    fn delete_credential(&self) -> Result<()> {
        self.shared.update(|entries| {
            let accounts = entries.get_mut(&self.service).ok_or(Error::NoEntry)?;
            accounts.remove(&self.account).ok_or(Error::NoEntry)?;
            if accounts.is_empty() {
                entries.remove(&self.service);
            }
            Ok(((), true))
        })
    }

    fn get_credential(&self) -> Result<Option<Arc<Credential>>> {
        self.get_secret().map(|_| None)
    }

    fn get_specifiers(&self) -> Option<(String, String)> {
        Some((self.service.clone(), self.account.clone()))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn debug_fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// Makes `file` this process's keychain instead of the system's, for every read and write of a
/// password from now on. Called once, first thing at the start of a smoke build of the app
/// (`SPELAION_E2E_KEYCHAIN`), before anything has touched a keychain: once the system's
/// keychain has been chosen it is refused, so one process never mixes the two.
///
/// Only with the `test-keychain` feature: a release build has no such function.
#[cfg(feature = "test-keychain")]
pub fn use_test_keychain(file: &Path) -> std::result::Result<(), String> {
    if !file.is_absolute() {
        return Err(format!(
            "the test keychain must be an absolute path, not {}",
            file.display()
        ));
    }
    crate::secrets::choose_store(Arc::new(Store::new(file)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVICE: &str = "SpelaionDB";

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "spelaion-test-keychain-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entry(store: &Store, service: &str, account: &str) -> Entry {
        store.build(service, account, None).unwrap()
    }

    #[test]
    fn a_password_is_kept_read_back_and_deleted() {
        let dir = folder("round-trip");
        let store = Store::new(&dir.join("keychain.json"));
        let password = entry(&store, SERVICE, "~/orders/password");
        assert!(matches!(password.get_password(), Err(Error::NoEntry)));
        password.set_password("fake-s3cret").unwrap();
        // Another entry with the same name is the same password, as in a real keychain.
        assert_eq!(
            entry(&store, SERVICE, "~/orders/password")
                .get_password()
                .unwrap(),
            "fake-s3cret"
        );
        password.set_password("fake-changed").unwrap();
        assert_eq!(password.get_password().unwrap(), "fake-changed");
        password.delete_credential().unwrap();
        assert!(matches!(password.get_password(), Err(Error::NoEntry)));
        assert!(matches!(password.delete_credential(), Err(Error::NoEntry)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn passwords_outlive_the_process_and_services_stay_apart() {
        let dir = folder("restart");
        let file = dir.join("keychain.json");
        entry(&Store::new(&file), SERVICE, "~/orders/password")
            .set_password("fake-current")
            .unwrap();
        entry(&Store::new(&file), "SpelunkDB", "~/orders/password")
            .set_password("fake-legacy")
            .unwrap();
        // A new store on the same file is the app started again: both are still there, apart.
        let again = Store::new(&file);
        assert_eq!(
            entry(&again, SERVICE, "~/orders/password")
                .get_password()
                .unwrap(),
            "fake-current"
        );
        assert_eq!(
            entry(&again, "SpelunkDB", "~/orders/password")
                .get_password()
                .unwrap(),
            "fake-legacy"
        );
        assert!(matches!(
            entry(&again, SERVICE, "~/other/password").get_password(),
            Err(Error::NoEntry)
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_is_not_the_keychain_is_an_error_and_is_left_alone() {
        let dir = folder("broken");
        let file = dir.join("keychain.json");
        std::fs::write(&file, "not json").unwrap();
        let store = Store::new(&file);
        let password = entry(&store, SERVICE, "~/orders/password");
        assert!(matches!(
            password.get_password(),
            Err(Error::BadStoreFormat(_))
        ));
        assert!(password.set_password("fake-s3cret").is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "not json");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn it_says_it_is_only_in_memory_while_its_mark_is_there() {
        let dir = folder("in-memory");
        let store = Store::new(&dir.join("keychain.json"));
        assert!(matches!(
            store.persistence(),
            CredentialPersistence::UntilDelete
        ));
        let mark = dir.join("keychain.json.in-memory");
        std::fs::write(&mark, "").unwrap();
        assert!(matches!(
            store.persistence(),
            CredentialPersistence::UntilReboot
        ));
        std::fs::remove_file(mark).unwrap();
        assert!(matches!(
            store.persistence(),
            CredentialPersistence::UntilDelete
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn debug_never_shows_a_password() {
        let dir = folder("debug");
        let store = Store::new(&dir.join("keychain.json"));
        let password = entry(&store, SERVICE, "~/orders/password");
        password.set_password("fake-s3cret").unwrap();
        let shown = format!("{store:?} {password:?}");
        assert!(shown.contains("~/orders/password"), "{shown}");
        assert!(!shown.contains("fake-s3cret"), "{shown}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn entry_modifiers_are_refused() {
        let dir = folder("modifiers");
        let store = Store::new(&dir.join("keychain.json"));
        let modifiers = HashMap::from([("target", "x")]);
        assert!(matches!(
            store.build(SERVICE, "~/orders/password", Some(&modifiers)),
            Err(Error::NotSupportedByStore(_))
        ));
        let _ = std::fs::remove_dir_all(dir);
    }
}
