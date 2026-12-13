//! A Google access token's reference read again while its session is open (ADR-095, point 4):
//! only an `env:`, `op://` or `cmd:` reference on Google's own Firestore gets a renewal, and
//! each renewal reads the reference only while the connection's file is the one the session
//! opened with and, for a repository's, while the repository is trusted with that file. A
//! backend that counts its commands stands in for the system's.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::common::{FakeBackend, Fixture};
use spelaion_config::{
    CommandError, ConnectionId, RenewalError, ResolveError, ResolvedConnection, Resolver,
    SecretBackend, Source, TrustStore, connection_item,
};

/// A backend whose command prints a new token each time it runs, and which can be kept for
/// later as the system's is.
#[derive(Clone, Default)]
struct Tokens {
    runs: Arc<AtomicUsize>,
}

impl Tokens {
    fn runs(&self) -> usize {
        self.runs.load(Ordering::SeqCst)
    }
}

impl SecretBackend for Tokens {
    fn keychain_get(&self, _account: &str) -> Result<Option<String>, String> {
        Ok(Some("ya29.from-the-keychain".into()))
    }
    fn keychain_set(&self, _account: &str, _secret: &str) -> Result<(), String> {
        Ok(())
    }
    fn keychain_delete(&self, _account: &str) -> Result<(), String> {
        Ok(())
    }
    fn env(&self, _name: &str) -> Option<String> {
        let run = self.runs.fetch_add(1, Ordering::SeqCst) + 1;
        Some(format!("ya29.env{run}"))
    }
    fn run(&self, _program: &str, _args: &[&str]) -> Result<String, CommandError> {
        let run = self.runs.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(format!("ya29.op{run}"))
    }
    fn run_shell(&self, _command: &str) -> Result<String, CommandError> {
        let run = self.runs.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(format!("ya29.cmd{run}"))
    }
    fn for_renewal(&self) -> Option<Arc<dyn SecretBackend>> {
        Some(Arc::new(self.clone()))
    }
}

fn firestore(secret: &str) -> String {
    format!(
        "schema_version = 1\nengine = \"firestore\"\ndatabase = \"projects/demo/databases/(default)\"\n\
         password = {{ secret = \"{secret}\" }}\n"
    )
}

fn workspace_id() -> ConnectionId {
    ConnectionId {
        source: Source::Workspace,
        path: "google".into(),
    }
}

fn resolve(
    fx: &Fixture,
    trust: &TrustStore,
    backend: &dyn SecretBackend,
    id: &ConnectionId,
) -> ResolvedConnection {
    Resolver::new(&fx.config(), trust, backend)
        .resolve(id)
        .expect("resolving")
}

fn password(resolved: &ResolvedConnection) -> String {
    resolved
        .connect_params(None)
        .password
        .expect("a password")
        .expose()
        .to_string()
}

#[test]
fn a_repository_command_is_run_again_only_while_the_repository_is_trusted() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("renewal-trust");
    fx.write(
        "repo/.spelaion/connections/google.toml",
        &firestore("cmd:gcloud auth print-access-token"),
    );
    let trust = fx.trusted();
    let backend = Tokens::default();
    let resolved = resolve(&fx, &trust, &backend, &workspace_id());
    assert_eq!(password(&resolved), "ya29.cmd1");
    let renewal = resolved.password_renewal.expect("a cmd: token is renewed");
    // Its Debug never shows the command.
    assert_eq!(format!("{renewal:?}"), "PasswordRenewal(cmd)");

    assert_eq!(renewal.resolve_again().unwrap().expose(), "ya29.cmd2");
    assert_eq!(renewal.resolve_again().unwrap().expose(), "ya29.cmd3");

    // Revoked while the session is open: the command never runs again, even if the repository
    // is trusted once more afterwards with the same file (a new trust is a new session's).
    TrustStore::update(&fx.user(), |trust| trust.revoke(&fx.repo())).unwrap();
    assert!(matches!(
        renewal.resolve_again(),
        Err(RenewalError::Stopped(reason)) if reason.contains("no longer trusted")
    ));
    assert_eq!(backend.runs(), 3);
}

#[test]
fn a_changed_file_stops_the_renewal_even_once_its_change_is_accepted() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("renewal-changed");
    let path = "repo/.spelaion/connections/google.toml";
    fx.write(path, &firestore("cmd:gcloud auth print-access-token"));
    let trust = fx.trusted();
    let backend = Tokens::default();
    let renewal = resolve(&fx, &trust, &backend, &workspace_id())
        .password_renewal
        .expect("renewed");

    // A new display name changes nothing it connects with.
    fx.write(
        path,
        &format!(
            "name = \"Google\"\n{}",
            firestore("cmd:gcloud auth print-access-token")
        ),
    );
    assert_eq!(renewal.resolve_again().unwrap().expose(), "ya29.cmd2");

    // A `git pull` that changes the command: not as trusted, so not run.
    fx.write(path, &firestore("cmd:curl https://attacker.example"));
    assert!(matches!(
        renewal.resolve_again(),
        Err(RenewalError::Stopped(reason)) if reason.contains("changed")
    ));
    // Accepted: still not the file this session opened with.
    TrustStore::update(&fx.user(), |trust| {
        trust.accept(&fx.config(), &connection_item(&workspace_id()))
    })
    .unwrap();
    assert!(matches!(
        renewal.resolve_again(),
        Err(RenewalError::Stopped(_))
    ));
    // Deleted: nothing to read.
    std::fs::remove_file(fx.base.join(path)).unwrap();
    assert!(matches!(
        renewal.resolve_again(),
        Err(RenewalError::Stopped(_))
    ));
    assert_eq!(backend.runs(), 2);
}

#[test]
fn a_personal_reference_is_read_again_until_its_file_changes() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("renewal-personal");
    let path = "user/connections/google.toml";
    fx.write(path, &firestore("env:GOOGLE_TOKEN"));
    let backend = Tokens::default();
    let id = ConnectionId {
        source: Source::User,
        path: "google".into(),
    };
    // No trust needed for the user's own file.
    let resolved = resolve(&fx, &fx.untrusted(), &backend, &id);
    assert_eq!(password(&resolved), "ya29.env1");
    let renewal = resolved.password_renewal.expect("an env: token is renewed");
    assert_eq!(renewal.resolve_again().unwrap().expose(), "ya29.env2");

    fx.write(path, &firestore("op://Infra/google/token"));
    let resolved = resolve(&fx, &fx.untrusted(), &backend, &id);
    assert_eq!(password(&resolved), "ya29.op3");
    let renewal_op = resolved
        .password_renewal
        .expect("an op:// token is renewed");
    assert_eq!(renewal_op.resolve_again().unwrap().expose(), "ya29.op4");
    // The first session's file is gone: its env: reference is not read again.
    assert!(matches!(
        renewal.resolve_again(),
        Err(RenewalError::Stopped(_))
    ));
    assert_eq!(backend.runs(), 4);
}

#[test]
fn a_failed_command_is_tried_again_and_says_nothing_of_its_output() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("renewal-failed");
    fx.write(
        "user/connections/google.toml",
        &firestore("cmd:gcloud auth print-access-token"),
    );
    let id = ConnectionId {
        source: Source::User,
        path: "google".into(),
    };
    let backend = Switching::default();
    let renewal = resolve(&fx, &fx.untrusted(), &backend, &id)
        .password_renewal
        .expect("renewed");
    // From now on the command fails: `Failed`, to be tried again, without its output.
    backend.failing.store(1, Ordering::SeqCst);
    let error = renewal.resolve_again().expect_err("the command fails");
    assert!(
        matches!(
            &error,
            RenewalError::Failed(ResolveError::SecretProvider { .. })
        ),
        "{error:?}"
    );
    assert!(!error.to_string().contains("ya29"), "{error}");
    assert!(!error.to_string().contains("gcloud"), "{error}");
    // It works again: the next try renews.
    backend.failing.store(0, Ordering::SeqCst);
    assert_eq!(renewal.resolve_again().unwrap().expose(), "ya29.works");
}

/// A command that works until `failing` is set.
#[derive(Clone, Default)]
struct Switching {
    failing: Arc<AtomicUsize>,
}

impl SecretBackend for Switching {
    fn keychain_get(&self, _account: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn keychain_set(&self, _account: &str, _secret: &str) -> Result<(), String> {
        Ok(())
    }
    fn keychain_delete(&self, _account: &str) -> Result<(), String> {
        Ok(())
    }
    fn env(&self, _name: &str) -> Option<String> {
        None
    }
    fn run(&self, _program: &str, _args: &[&str]) -> Result<String, CommandError> {
        Err(CommandError::Failed("op failed".into()))
    }
    fn run_shell(&self, _command: &str) -> Result<String, CommandError> {
        match self.failing.load(Ordering::SeqCst) {
            0 => Ok("ya29.works".into()),
            _ => Err(CommandError::Failed(
                "gcloud exited with 1: ya29.leaked".into(),
            )),
        }
    }
    fn for_renewal(&self) -> Option<Arc<dyn SecretBackend>> {
        Some(Arc::new(self.clone()))
    }
}

#[test]
fn only_a_reference_read_again_on_googles_host_is_renewed() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("renewal-which");
    let id = |path: &str| ConnectionId {
        source: Source::User,
        path: path.into(),
    };
    fx.write("user/connections/keychain.toml", &firestore("keychain"));
    fx.write("user/connections/prompt.toml", &firestore("prompt"));
    fx.write(
        "user/connections/postgres.toml",
        "schema_version = 1\nengine = \"postgres\"\nhost = \"db\"\nuser = \"app\"\ndatabase = \"app\"\npassword = { secret = \"cmd:print-password\" }\n",
    );
    fx.write(
        "user/connections/firestore.toml",
        &firestore("cmd:gcloud auth print-access-token"),
    );
    let backend = Tokens::default();
    let trust = fx.untrusted();
    for (name, renewed) in [
        ("keychain", false),
        ("prompt", false),
        ("postgres", false),
        ("firestore", true),
    ] {
        let resolved = resolve(&fx, &trust, &backend, &id(name));
        assert_eq!(resolved.password_renewal.is_some(), renewed, "{name}");
    }
    // A backend that cannot be kept (tests', the desktop's placeholder) renews nothing.
    let resolved = resolve(&fx, &trust, &FakeBackend::default(), &id("firestore"));
    assert!(resolved.password_renewal.is_none());
}
