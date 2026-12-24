//! The smoke test's keychain (SDB-538): a smoke build keeps every password in the file
//! `SPELAION_E2E_KEYCHAIN` names (in the smoke's temporary personal folder) instead of the
//! system keychain, so a run never writes the user's Credential Manager, and the encrypted
//! connections export (ADR-088) can be tried end to end.
//!
//! **Only with the `e2e` feature** (`mod e2e_keychain` is behind it, and so is
//! `spelaion-config`'s `test-keychain`, which the feature turns on): a release build has no code
//! that reads the variable or could choose another keychain.
//! `scripts/e2e-feature.test.mjs` checks the gates, the manifests and the workflows.

use std::path::Path;

/// The variable naming the test keychain's file: an absolute path.
pub(crate) const SWITCH: &str = "SPELAION_E2E_KEYCHAIN";

/// Makes the file `SPELAION_E2E_KEYCHAIN` names the keychain of this process, before anything
/// reads one. Without the variable the system keychain stays, as in a release.
pub(crate) fn from_env() -> Result<(), String> {
    match std::env::var_os(SWITCH) {
        Some(file) => spelaion_config::use_test_keychain(Path::new(&file))
            .map_err(|e| format!("{SWITCH}: {e}")),
        None => Ok(()),
    }
}
