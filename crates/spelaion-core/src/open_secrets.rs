//! No secret in why a connection did not open (SDB-810): a server, a proxy, an SSH server,
//! kubectl or the AWS CLI may repeat what it was sent, and its words go to the window, the app's
//! log, the agents and the audit. They are redacted once, here, as the opening ends, so that no
//! reader has to; the connection test redacts its own (ADR-032).

use std::sync::Arc;

use spelaion_config::{ResolvedConnection, ResolvedTunnel, TunnelPasswords};
use spelaion_driver_api::{DriverError, Secret};
use spelaion_ssh::{Interaction, SshError};

use crate::conn_test::{Recording, Redactor, learn_connection_secrets, learn_tunnel_secrets};
use crate::kube::KubeError;
use crate::open::OpenError;
use crate::session_setup::{SetupError, SkippedSetup};

/// The secrets an opening starts with: the configuration's and the password typed for it. What
/// its dialogs are answered is learned by [`recording`].
pub(crate) fn of_opening(resolved: &ResolvedConnection, typed: Option<&Secret>) -> Arc<Redactor> {
    let redactor = Redactor::new();
    learn_connection_secrets(&redactor, resolved);
    if let Some(password) = typed {
        redactor.add(password.expose());
    }
    Arc::new(redactor)
}

/// The same for a tunnel on its own, with the passwords typed in its form.
pub(crate) fn of_tunnel(tunnel: &ResolvedTunnel, typed: &TunnelPasswords) -> Arc<Redactor> {
    let redactor = Redactor::new();
    learn_tunnel_secrets(&redactor, tunnel);
    for secret in typed.hops.iter().flatten().chain(&typed.proxy) {
        redactor.add(secret.expose());
    }
    Arc::new(redactor)
}

/// `interaction`, with every secret it answers learned by `redactor`.
pub(crate) fn recording(
    interaction: Arc<dyn Interaction>,
    redactor: &Arc<Redactor>,
) -> Arc<dyn Interaction> {
    Arc::new(Recording {
        inner: interaction,
        redactor: redactor.clone(),
    })
}

/// `error` with the text that came from outside redacted. Its variant, its codes and the
/// configuration's own names (hosts, users, files) stay: the window and the agents' failure codes
/// are read from them.
pub(crate) fn hidden(error: OpenError, redactor: &Redactor) -> OpenError {
    let text = |text: String| redactor.redact(&text);
    match error {
        OpenError::Tunnel(error) => OpenError::Tunnel(ssh(error, redactor)),
        OpenError::Kube(error) => OpenError::Kube(match error {
            KubeError::Spawn { kubectl, message } => KubeError::Spawn {
                kubectl,
                message: text(message),
            },
            KubeError::Kubectl(message) => KubeError::Kubectl(text(message)),
            KubeError::Down(reason) => KubeError::Down(text(reason)),
            KubeError::Timeout => KubeError::Timeout,
        }),
        OpenError::Driver(error) => OpenError::Driver(driver(error, redactor)),
        OpenError::Setup(error) => OpenError::Setup(setup(error, redactor)),
        // These may carry what the server says it is, or what an engine answered.
        OpenError::NoReadOnlyBarrier(reason) => OpenError::NoReadOnlyBarrier(text(reason)),
        OpenError::FileFolder(reason) => OpenError::FileFolder(text(reason)),
        OpenError::RefusedServer(reason) => OpenError::RefusedServer(text(reason)),
        // Redacted as the program wrote it (`run_before`).
        error @ OpenError::Before(_) => error,
        // SpelaionDB's own words about the configuration.
        error @ (OpenError::PasswordRequired { .. }
        | OpenError::UnknownEngine(_)
        | OpenError::ExternalEngineMissing { .. }
        | OpenError::Timeout { .. }
        | OpenError::Cleartext(_)) => error,
    }
}

fn ssh(error: SshError, redactor: &Redactor) -> SshError {
    let text = |text: String| redactor.redact(&text);
    match error {
        SshError::Connect { hop, host, message } => SshError::Connect {
            hop,
            host,
            message: text(message),
        },
        SshError::Auth {
            hop,
            host,
            user,
            tried,
        } => SshError::Auth {
            hop,
            host,
            user,
            tried: tried.into_iter().map(text).collect(),
        },
        SshError::Ssm { message, failure } => SshError::Ssm {
            message: text(message),
            failure,
        },
        SshError::Proxy {
            proxy,
            message,
            failure,
        } => SshError::Proxy {
            proxy,
            message: text(message),
            failure,
        },
        SshError::Target {
            host,
            port,
            message,
            timed_out,
        } => SshError::Target {
            host,
            port,
            message: text(message),
            timed_out,
        },
        SshError::Hop { hop, host, message } => SshError::Hop {
            hop,
            host,
            message: text(message),
        },
        SshError::Other(message) => SshError::Other(text(message)),
        error @ (SshError::HostKeyChanged { .. }
        | SshError::HostKeyRejected { .. }
        | SshError::Cancelled
        | SshError::Timeout { .. }) => error,
    }
}

fn driver(error: DriverError, redactor: &Redactor) -> DriverError {
    let text = |text: String| redactor.redact(&text);
    match error {
        DriverError::Connection(message) => DriverError::Connection(text(message)),
        DriverError::Database {
            code,
            message,
            detail,
            hint,
            position,
        } => DriverError::Database {
            code,
            message: text(message),
            detail: detail.map(text),
            hint: hint.map(text),
            position,
        },
        DriverError::Decode { type_name, message } => DriverError::Decode {
            type_name,
            message: text(message),
        },
        DriverError::Other(message) => DriverError::Other(text(message)),
        DriverError::Cancelled => DriverError::Cancelled,
    }
}

fn setup(error: SetupError, redactor: &Redactor) -> SetupError {
    let text = |text: String| redactor.redact(&text);
    match error {
        SetupError::Refused {
            index,
            total,
            reason,
        } => SetupError::Refused {
            index,
            total,
            reason: text(reason),
        },
        SetupError::Failed {
            index,
            total,
            message,
        } => SetupError::Failed {
            index,
            total,
            message: text(message),
        },
        SetupError::ReadOnly { message } => SetupError::ReadOnly {
            message: text(message),
        },
        SetupError::Isolation { level, message } => SetupError::Isolation {
            level,
            message: text(message),
        },
        SetupError::Schema { schema, message } => SetupError::Schema {
            schema,
            message: text(message),
        },
        SetupError::Lost(reason) => SetupError::Lost(text(reason)),
        error @ (SetupError::TransactionLeftOpen
        | SetupError::Timeout { .. }
        | SetupError::MovedDatabase { .. }) => error,
    }
}

/// A setup statement that failed and was skipped, which the window shows on the open connection.
pub(crate) fn skipped(skipped: SkippedSetup, redactor: &Redactor) -> SkippedSetup {
    SkippedSetup {
        index: skipped.index,
        statement: redactor.redact(&skipped.statement),
        message: redactor.redact(&skipped.message),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use spelaion_ssh::{ProxyFailure, SsmFailure};

    use super::*;

    const SECRET: &str = "never-shown-7";

    /// Every text that comes from outside, in every error that carries one.
    #[test]
    fn no_error_of_an_opening_keeps_a_secret() {
        let said = || format!("node.example said {SECRET}");
        let host = || "db.example".to_string();
        let errors: Vec<OpenError> = vec![
            SshError::Connect {
                hop: 0,
                host: host(),
                message: said(),
            }
            .into(),
            SshError::Auth {
                hop: 0,
                host: host(),
                user: "someone".into(),
                tried: vec![said()],
            }
            .into(),
            SshError::Ssm {
                message: said(),
                failure: SsmFailure::Exited,
            }
            .into(),
            SshError::Proxy {
                proxy: host(),
                message: said(),
                failure: ProxyFailure::Target,
            }
            .into(),
            SshError::Target {
                host: host(),
                port: 1,
                message: said(),
                timed_out: false,
            }
            .into(),
            SshError::Hop {
                hop: 0,
                host: host(),
                message: said(),
            }
            .into(),
            SshError::Other(said()).into(),
            KubeError::Spawn {
                kubectl: "kubectl".into(),
                message: said(),
            }
            .into(),
            KubeError::Kubectl(said()).into(),
            KubeError::Down(said()).into(),
            DriverError::Connection(said()).into(),
            DriverError::Database {
                code: None,
                message: said(),
                detail: Some(said()),
                hint: Some(said()),
                position: None,
            }
            .into(),
            DriverError::Decode {
                type_name: "text".into(),
                message: said(),
            }
            .into(),
            DriverError::Other(said()).into(),
            SetupError::Refused {
                index: 1,
                total: 1,
                reason: said(),
            }
            .into(),
            SetupError::Failed {
                index: 1,
                total: 1,
                message: said(),
            }
            .into(),
            SetupError::ReadOnly { message: said() }.into(),
            SetupError::Isolation {
                level: "serializable".into(),
                message: said(),
            }
            .into(),
            SetupError::Schema {
                schema: "app".into(),
                message: said(),
            }
            .into(),
            SetupError::Lost(said()).into(),
            OpenError::NoReadOnlyBarrier(said()),
            OpenError::FileFolder(said()),
            OpenError::RefusedServer(said()),
        ];
        let redactor = Redactor::new();
        redactor.add(SECRET);
        for error in errors {
            let before = format!("{error:?}");
            let after = format!("{:?}", hidden(error, &redactor));
            assert_eq!(after, before.replace(SECRET, "***"));
        }
    }

    /// What the window and the agents' codes are decided from does not change, even when the
    /// configuration's own names are also a secret.
    #[test]
    fn the_configurations_own_names_stay() {
        let redactor = Redactor::new();
        redactor.add("db.example");
        for error in [
            SshError::HostKeyChanged {
                hop: 0,
                host: "db.example".into(),
                file: PathBuf::from("known_hosts"),
                line: 3,
            },
            SshError::HostKeyRejected {
                hop: 0,
                host: "db.example".into(),
            },
            SshError::Timeout {
                hop: 0,
                host: "db.example".into(),
                after: Duration::from_secs(1),
                command: false,
            },
            SshError::Cancelled,
        ] {
            let before = error.to_string();
            assert_eq!(hidden(error.into(), &redactor).to_string(), before);
        }
    }

    #[test]
    fn a_skipped_setup_statement_keeps_no_secret() {
        let redactor = Redactor::new();
        redactor.add(SECRET);
        let shown = skipped(
            SkippedSetup {
                index: 1,
                statement: format!("set app.key = '{SECRET}'"),
                message: format!("not {SECRET}"),
            },
            &redactor,
        );
        assert_eq!(shown.statement, "set app.key = '***'");
        assert_eq!(shown.message, "not ***");
    }
}
