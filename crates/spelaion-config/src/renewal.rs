//! Reading a connection's password again while its session is open: a Google access token given
//! as an `env:`, `op://` or `cmd:` reference, which lasts an hour (ADR-095, point 4).
//!
//! The resolver gives a [`PasswordRenewal`] with the connection it resolved; the core's renewal
//! task calls [`PasswordRenewal::resolve_again`] before the token expires. Each call reads the
//! reference only if it is still allowed to, as the resolver would decide now and not as it
//! decided when the session opened:
//!
//! - the connection's file must still be the one the session opened with (every field but its
//!   display name): a reference the file no longer names is never run for that session;
//! - a repository's connection must still be in a repository the user trusts, with the file as
//!   the user trusted it (ADR-009, ADR-022), read from the trust store on disk each time. A
//!   revoked trust or a change waiting for review stops the renewal for good.
//!
//! Once stopped, the session keeps its last token until Google refuses it; reconnecting
//! resolves the connection again, with whatever review that needs. A keychain or `prompt`
//! password is never renewed: it would be the same value, or ask the user from nowhere.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use spelaion_driver_api::Secret;

use crate::error::{ResolveError, SecretProviderKind};
use crate::load::{ConnectionEntry, ConnectionId, parse_file, validate_connection};
use crate::model::ConnectionFile;
use crate::resolve::provider_failed;
use crate::secrets::{SecretBackend, SecretRef};
use crate::trust::TrustStore;

/// How an open session's password is read again (ADR-095, point 4). Holds the reference, never
/// its value. Cheap to clone.
#[derive(Clone)]
pub struct PasswordRenewal {
    inner: Arc<Inner>,
}

struct Inner {
    reference: SecretRef,
    id: ConnectionId,
    file_path: PathBuf,
    /// The connection's file as the session opened with it, without its display name.
    file: ConnectionFile,
    /// A repository's connection: the repository, and where the user's trust store is.
    repository: Option<Repository>,
    backend: Arc<dyn SecretBackend>,
}

struct Repository {
    root: PathBuf,
    trust_dir: PathBuf,
}

/// Why a password was not read again.
#[derive(Debug)]
pub enum RenewalError {
    /// Never again for this session: the repository is no longer trusted, or the connection's
    /// file is not the one the session opened with. Says which, never the reference.
    Stopped(&'static str),
    /// Not this time (the variable is not set, the command failed or ran out of time): tried
    /// again later. Says only the kind of provider, as the resolver does.
    Failed(ResolveError),
}

impl fmt::Display for RenewalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RenewalError::Stopped(reason) => {
                write!(f, "the password is no longer renewed: {reason}")
            }
            RenewalError::Failed(error) => write!(f, "the password could not be renewed: {error}"),
        }
    }
}

impl fmt::Debug for PasswordRenewal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The kind only: a command's text is the user's and stays out of logs.
        let kind = match &self.inner.reference {
            SecretRef::Env(_) => "env",
            SecretRef::OnePassword(_) => "op",
            SecretRef::Command(_) => "cmd",
            SecretRef::Keychain(_) | SecretRef::Prompt => "none",
        };
        write!(f, "PasswordRenewal({kind})")
    }
}

impl PasswordRenewal {
    /// The renewal of `entry`'s password, when it is a reference that is read again (`env:`,
    /// `op://`, `cmd:`) and `backend` can be kept for later ([`SecretBackend::for_renewal`]).
    /// `repository`: the trusted repository's root, for a repository's connection.
    pub(crate) fn of(
        entry: &ConnectionEntry,
        repository: Option<PathBuf>,
        trust: &TrustStore,
        backend: &dyn SecretBackend,
    ) -> Option<Self> {
        let reference: SecretRef = entry.file.password.as_ref()?.secret.parse().ok()?;
        match reference {
            SecretRef::Env(_) | SecretRef::OnePassword(_) | SecretRef::Command(_) => {}
            SecretRef::Keychain(_) | SecretRef::Prompt => return None,
        }
        let backend = backend.for_renewal()?;
        Some(Self {
            inner: Arc::new(Inner {
                reference,
                id: entry.id.clone(),
                file_path: entry.file_path.clone(),
                file: without_name(entry.file.clone()),
                repository: repository.map(|root| Repository {
                    root,
                    trust_dir: trust.dir().to_path_buf(),
                }),
                backend,
            }),
        })
    }

    /// The password, read again from its reference, if that is still allowed. Blocking: it
    /// reads files and may run a command (within the backend's time limit, with its process
    /// tree stopped after it, `secrets.rs`), so an async caller runs it on a blocking thread.
    pub fn resolve_again(&self) -> Result<Secret, RenewalError> {
        self.still_allowed()?;
        let inner = &self.inner;
        let value = match &inner.reference {
            SecretRef::Env(var) => inner.backend.env(var).ok_or(RenewalError::Failed(
                ResolveError::SecretProvider {
                    provider: SecretProviderKind::Environment,
                },
            ))?,
            SecretRef::OnePassword(uri) => {
                inner.backend.run("op", &["read", uri]).map_err(|e| {
                    RenewalError::Failed(provider_failed(SecretProviderKind::OnePassword, &e))
                })?
            }
            SecretRef::Command(command) => inner.backend.run_shell(command).map_err(|e| {
                RenewalError::Failed(provider_failed(SecretProviderKind::Command, &e))
            })?,
            SecretRef::Keychain(_) | SecretRef::Prompt => {
                return Err(RenewalError::Stopped("the password is not renewed"));
            }
        };
        Ok(Secret::new(value))
    }

    /// Whether the reference may still be read for this session: its file unchanged and, for a
    /// repository's connection, the repository trusted with the file as the user trusted it.
    fn still_allowed(&self) -> Result<(), RenewalError> {
        let inner = &self.inner;
        let now = parse_file::<ConnectionFile>(&inner.file_path)
            .and_then(|file| validate_connection(&inner.file_path, file))
            .map_err(|_| RenewalError::Stopped("the connection's file can no longer be read"))?;
        if without_name(now.clone()) != inner.file {
            return Err(RenewalError::Stopped(
                "the connection's file changed since the session opened",
            ));
        }
        if let Some(repository) = &inner.repository {
            let trust = TrustStore::load(&repository.trust_dir).map_err(|_| {
                RenewalError::Stopped("the list of trusted repositories could not be read")
            })?;
            if !trust.is_trusted(&repository.root) {
                return Err(RenewalError::Stopped("the repository is no longer trusted"));
            }
            let entry = ConnectionEntry {
                id: inner.id.clone(),
                file_path: inner.file_path.clone(),
                file: now,
            };
            trust
                .check_connection(&repository.root, &entry)
                .map_err(|_| {
                    RenewalError::Stopped(
                        "the connection is not as the user trusted it in the repository",
                    )
                })?;
        }
        Ok(())
    }
}

/// A file as compared: renaming a connection changes nothing it connects with.
fn without_name(mut file: ConnectionFile) -> ConnectionFile {
    file.name = None;
    file
}
