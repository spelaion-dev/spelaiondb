//! The connection test (ADR-032): opens a connection one step at a time (reading the
//! configuration, the proxy, each SSH hop, the Kubernetes forward, reaching the database's
//! address, logging in, applying session setup) and says which step failed, what kind of failure it was and what to
//! try. A test opens its own tunnel, never a shared one, closes everything it opened when it
//! ends or is stopped, and retries nothing.
//!
//! Every text it hands out (step labels, error messages, the diagnostics to copy) passes
//! through a [`Redactor`]: the secrets it knows (resolved passwords, the ones typed in the
//! form, the ones answered in a dialog) and anything shaped like a credential become `***`.

use std::future::Future;
use std::ops::Range;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE};
use spelaion_config::{
    Engine, Password, ProxyType, ResolveError, ResolvedBefore, ResolvedConnection, ResolvedTunnel,
    TunnelPasswords,
};
use spelaion_driver_api::{DriverError, Secret};
use spelaion_ssh::{
    CUT, Direction, HopAlgorithms, HostInfo, Interaction, KnownHosts, PacketMac, ProxyFailure,
    SecretRequest, SshError, SsmFailure, Tunnel, TunnelEvent, TunnelStage, without_turning_marks,
};

use crate::before::{BeforeOutput, BeforeRuns, run_before};
use crate::kube::{KubeError, KubeTunnel};
use crate::open::{
    OpenError, connect_through, finish_session_setup, remote_sqlite, target, team_known_hosts,
    tunnel_spec, typed_tunnel_spec,
};
use crate::session_setup::{SetupError, needs_session_setup, setup_is_restricted};
use crate::{Engines, ResultStore, Session};

/// How far a connection test goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestScope {
    /// Every step, including login and any session setup.
    Full,
    /// The network only: up to reaching the database's address, without logging in.
    Network,
}

/// One step of a connection test, with what it is about. Labels never hold secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepKind {
    /// Reading the connection, its network profile, variables and secret references.
    Resolve,
    /// The program the network profile runs before its route opens (ADR-076), as the profile
    /// writes it.
    Before { program: String },
    /// The network profile's proxy (ADR-027).
    Proxy {
        /// `socks5`, `socks4` or `http`.
        proxy_type: String,
        host: String,
        port: u16,
    },
    /// The network profile's AWS SSM session (ADR-050).
    Ssm {
        target: String,
        region: Option<String>,
    },
    /// An SSH hop (0-based `hop`).
    Hop {
        hop: usize,
        user: String,
        host: String,
        port: u16,
        /// Reached through an external command (`ProxyCommand`).
        command: bool,
    },
    /// `kubectl port-forward` (ADR-015).
    Kubernetes {
        resource: String,
        context: Option<String>,
        namespace: Option<String>,
    },
    /// Reaching the database's address (from the last hop, through the proxy, or directly),
    /// without sending it anything.
    Target { host: String, port: u16 },
    /// Logging in to the database, or opening its file.
    Database {
        engine: String,
        database: String,
        user: String,
        file: bool,
    },
    /// Applying the connection's session settings and setup statements.
    SessionSetup,
    /// Checking that the database itself keeps the session read-only, as read-only mode and
    /// agents need on Oracle (ADR-092, SDB-477): the core's own check, run on the test's session.
    ReadBarrier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    Pending,
    Running,
    Ok,
    Failed,
    /// Not run: an earlier step failed.
    Skipped,
    /// It was running when the test was stopped.
    Stopped,
}

/// What kind of failure a step had, decided here and nowhere else; each has a hint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// The configuration or a secret could not be read.
    Config,
    /// The connection asks for its password and none was typed.
    PasswordRequired,
    /// The password is read from the system keychain, which has none stored for this
    /// connection, and none was typed.
    KeychainEmpty,
    /// A question (password, passphrase, fingerprint) was dismissed.
    Cancelled,
    ProxyAuth,
    SshAuth,
    HostUnreachable,
    /// A blocking error: the server's key is not the stored one.
    HostKeyChanged,
    /// An unknown server whose fingerprint was not accepted.
    HostKeyRejected,
    DbAuth,
    DbNotFound,
    Tls,
    Timeout,
    Kubernetes,
    /// The program the network profile runs first did not finish well (ADR-076).
    Before,
    /// AWS SSM could not start: a missing AWS CLI or plugin, credentials, the managed node.
    Ssm,
    /// Oracle's read barrier (ADR-092), one kind per answer of the core's check
    /// ([`crate::OracleReadOnly`]): the user is not read-only.
    OracleWritable,
    /// The Oracle release has no read-only users (before 23ai).
    OracleNoReadOnlyUsers,
    /// The user is a common user.
    OracleCommonUser,
    /// The user may not read a dictionary view the check needs.
    OracleMissingGrant,
    /// The database has database links.
    OracleLinks,
    /// The database has Java outside Oracle's own schemas.
    OracleUserJava,
    /// A user outside Oracle's own schemas has a `connect` network access entry.
    OracleHostAces,
    /// The database has a library outside Oracle's own schemas.
    OracleLibraries,
    /// The check could not run.
    OracleCheckFailed,
    Other,
}

impl FailureKind {
    /// Short name, as the diagnostics show it.
    pub fn label(self) -> &'static str {
        match self {
            FailureKind::Config => "configuration",
            FailureKind::PasswordRequired => "password required",
            FailureKind::KeychainEmpty => "no password stored",
            FailureKind::Cancelled => "cancelled",
            FailureKind::ProxyAuth => "proxy authentication",
            FailureKind::SshAuth => "SSH authentication",
            FailureKind::HostUnreachable => "host unreachable",
            FailureKind::HostKeyChanged => "host key changed",
            FailureKind::HostKeyRejected => "host key not accepted",
            FailureKind::DbAuth => "database authentication",
            FailureKind::DbNotFound => "database not found",
            FailureKind::Tls => "TLS",
            FailureKind::Timeout => "timeout",
            FailureKind::Kubernetes => "Kubernetes",
            FailureKind::Before => "program before connecting",
            FailureKind::Ssm => "AWS SSM",
            FailureKind::OracleWritable => "user not read-only",
            FailureKind::OracleNoReadOnlyUsers => "no read-only users",
            FailureKind::OracleCommonUser => "common user",
            FailureKind::OracleMissingGrant => "dictionary not readable",
            FailureKind::OracleLinks => "database links",
            FailureKind::OracleUserJava => "user Java",
            FailureKind::OracleHostAces => "network access entries",
            FailureKind::OracleLibraries => "user libraries",
            FailureKind::OracleCheckFailed => "read-only check failed",
            FailureKind::Other => "error",
        }
    }

    /// What to try. A changed host key is explained, never offered to be accepted.
    pub fn hint(self) -> &'static str {
        match self {
            FailureKind::Config => {
                "The connection or its network profile could not be read: fix what the message names (a variable, a secret reference, a file path)."
            }
            FailureKind::PasswordRequired => {
                "This connection asks for its password every time: type it in the form to test the login."
            }
            FailureKind::KeychainEmpty => {
                "No password is stored in the system keychain for this connection. Type it to test the login; saving the connection stores it."
            }
            FailureKind::Cancelled => {
                "A question (a password, a passphrase or a server fingerprint) was dismissed, so the test stopped there. Test again and answer it."
            }
            FailureKind::ProxyAuth => {
                "The proxy refused the username or the password. Check them in the proxy section of the network profile."
            }
            FailureKind::SshAuth => {
                "This SSH server refused every method tried: check the user, the key (its public key must be in the server's authorized_keys), the password or the agent. Some servers refuse passwords altogether."
            }
            FailureKind::HostUnreachable => {
                "Nothing answered at this address: check the host name and port, that the server is running, and that this step's network (VPN, firewall, the previous hop) can reach it."
            }
            FailureKind::HostKeyChanged => {
                "This server's key is not the one stored for it. That happens when a server is reinstalled, and also when someone intercepts the connection. Ask its administrator for its new fingerprint; only once it is confirmed, remove the old line from the known_hosts file the message names. SpelaionDB will not connect to it until then."
            }
            FailureKind::HostKeyRejected => {
                "The server's fingerprint was not accepted. Compare it with the one its administrator gives you, then test again."
            }
            FailureKind::DbAuth => {
                "The database refused the user or the password. Check both, and that this user may log in from where the connection arrives (the last hop, with a tunnel)."
            }
            FailureKind::DbNotFound => {
                "The server answered, but the database (or file) does not exist or this user cannot open it: check its name."
            }
            FailureKind::Tls => {
                "The encrypted connection failed: check the SSL/TLS mode, the CA certificate, and that the host name matches the server's certificate (through a tunnel the real server name is still checked)."
            }
            FailureKind::Timeout => {
                "No answer in time: the server may be down, or a firewall may be dropping packets. Check the address, or raise the connect timeout if the network is only slow."
            }
            FailureKind::Kubernetes => {
                "kubectl could not forward the port: check the context, namespace, resource and port in the Kubernetes tab, and that kubectl works from a terminal."
            }
            FailureKind::Before => {
                "The network profile runs this program before it connects, and it did not finish well: run it in a terminal to see what it needs (a sign-in, an installation), or raise its time limit in the network profile."
            }
            FailureKind::Ssm => {
                "AWS SSM could not start the session: check that the AWS CLI v2 and the Session Manager plugin are installed (the message names what is missing), that you are signed in (aws sso login for SSO profiles), and that the target is a managed node you may start sessions on."
            }
            FailureKind::OracleWritable => {
                "Read-only mode and agents need a user the database keeps read-only. Ask a DBA to run ALTER USER <user> READ ONLY for this connection's user, then test again."
            }
            FailureKind::OracleNoReadOnlyUsers => {
                "This Oracle release has no read-only users. Read-only mode and agents need Oracle Database 23ai or later; turn them off for this connection."
            }
            FailureKind::OracleCommonUser => {
                "This is a common user (C##…), which the check does not accept. Use a local user of the pluggable database, kept read-only."
            }
            FailureKind::OracleMissingGrant => {
                "The user may not read the dictionary views the check needs. Ask a DBA to grant it SELECT_CATALOG_ROLE, or, as SYS, SELECT on SYS.DBA_DB_LINKS, DBA_OBJECTS, DBA_USERS, DBA_HOST_ACES and DBA_LIBRARIES."
            }
            FailureKind::OracleLinks => {
                "A database link connects as another user, who is not read-only, so a database with links is not offered. A DBA must drop every link, or turn read-only mode and agents off for this connection."
            }
            FailureKind::OracleUserJava => {
                "Java owned by a writable user can open a connection back into the database and commit. A DBA must drop the Java outside Oracle's own schemas, or turn read-only mode and agents off."
            }
            FailureKind::OracleHostAces => {
                "A network access entry lets a writable user's code reach a service that writes back. A DBA must remove every connect entry for users outside Oracle's own schemas, or turn read-only mode and agents off."
            }
            FailureKind::OracleLibraries => {
                "An external procedure writes through a library. A DBA must drop the libraries outside Oracle's own schemas, or turn read-only mode and agents off."
            }
            FailureKind::OracleCheckFailed => {
                "The check could not run, so read-only mode and agents would be refused. See the message, then test again."
            }
            FailureKind::Other => {
                "See the message. Copy the diagnostics to share them: secrets are left out."
            }
        }
    }
}

/// Why a step failed. The message is already redacted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepFailure {
    pub kind: FailureKind,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestStep {
    pub kind: StepKind,
    pub status: StepStatus,
    pub failure: Option<StepFailure>,
    /// How long it took (or ran before failing or being stopped).
    pub elapsed: Option<Duration>,
    /// An SSH hop's: what its key exchange agreed with the server (SDB-564), from when that
    /// exchange is done, even if authenticating fails after it. Nothing for other steps.
    pub agreed: Option<HopAlgorithms>,
    /// What the network profile's program wrote (ADR-076), bounded, also when it failed.
    /// Nothing for other steps.
    pub output: Option<String>,
}

impl TestStep {
    fn pending(kind: StepKind) -> Self {
        Self {
            kind,
            status: StepStatus::Pending,
            failure: None,
            elapsed: None,
            agreed: None,
            output: None,
        }
    }

    /// One line in English, as the diagnostics show it.
    pub fn title(&self) -> String {
        match &self.kind {
            StepKind::Resolve => "Read the configuration and secrets".into(),
            StepKind::Before { program } => format!("Run {program} before connecting"),
            StepKind::Proxy {
                proxy_type,
                host,
                port,
            } => format!("Proxy ({}) {host}:{port}", proxy_type.to_uppercase()),
            StepKind::Hop {
                hop,
                user,
                host,
                port,
                command,
            } => format!(
                "SSH hop {}: {user}@{host}:{port}{}",
                hop + 1,
                if *command { " (through a command)" } else { "" }
            ),
            StepKind::Ssm { target, region } => match region {
                Some(region) => format!("AWS SSM session through {target} ({region})"),
                None => format!("AWS SSM session through {target}"),
            },
            StepKind::Kubernetes {
                resource,
                context,
                namespace,
            } => {
                let mut title = format!("Kubernetes port-forward to {resource}");
                if let Some(namespace) = namespace {
                    title.push_str(&format!(" in {namespace}"));
                }
                if let Some(context) = context {
                    title.push_str(&format!(" (context {context})"));
                }
                title
            }
            StepKind::Target { host, port } => format!("Reach {host}:{port}"),
            StepKind::SessionSetup => "Session setup".into(),
            StepKind::ReadBarrier => "Check that the database keeps this user read-only".into(),
            StepKind::Database {
                engine,
                database,
                user,
                file,
            } => {
                if *file {
                    format!("Open the {engine} file {database}")
                } else if database.is_empty() {
                    format!("Log in to {engine} as {user}")
                } else {
                    format!("Log in to {engine} database {database} as {user}")
                }
            }
        }
    }
}

/// The end of a test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestReport {
    pub scope: TestScope,
    /// Every step reached `Ok`.
    pub ok: bool,
    pub stopped: bool,
    pub server_version: Option<String>,
    pub steps: Vec<TestStep>,
    /// The text "Copy diagnostics" copies: built here, redacted here.
    pub diagnostics: String,
}

impl TestReport {
    /// The step that failed, if one did.
    pub fn failed(&self) -> Option<(usize, &TestStep)> {
        self.steps
            .iter()
            .enumerate()
            .find(|(_, s)| s.status == StepStatus::Failed)
    }
}

/// What a connection test needs besides the resolved configuration.
pub struct TestOptions {
    pub scope: TestScope,
    pub known_hosts: KnownHosts,
    /// Dialogs (unknown host, passphrase, 2FA). Its answers are redacted from the log.
    pub interaction: Arc<dyn Interaction>,
    /// The password typed in the form. It wins over a stored one, and the test saves it
    /// nowhere.
    pub password: Option<Secret>,
    /// The connection's name, for the diagnostics' header.
    pub name: String,
}

/// Receives every step, already redacted, whenever one changes.
pub type StepObserver<'a> = &'a (dyn Fn(&[TestStep]) + Send + Sync);

type Failure = (FailureKind, String);

/// Tests a connection step by step. `resolved` is the outcome of resolving it: an error
/// there is the first step's. Ends when every step has run, one has failed, or `stop`
/// completes; whatever was opened is closed before it returns.
pub async fn test_connection(
    resolved: Result<ResolvedConnection, ResolveError>,
    engines: &Engines,
    options: TestOptions,
    observer: StepObserver<'_>,
    stop: impl Future<Output = ()> + Send,
) -> TestReport {
    let redactor = Arc::new(Redactor::new());
    if let Some(password) = &options.password {
        redactor.add(password.expose());
    }
    let resolved = match resolved {
        Ok(resolved) => resolved,
        Err(error) => {
            let run = Run::new(vec![StepKind::Resolve], redactor, observer);
            run.start(0);
            run.fail((FailureKind::Config, error.to_string()));
            return run.report(options.scope, &options.name, None, None, false);
        }
    };
    learn_connection_secrets(&redactor, &resolved, options.password.as_ref());
    let plan = Plan::of_connection(&resolved, options.scope);
    let run = Run::new(plan.steps.clone(), redactor.clone(), observer);
    let slots = Slots::default();
    let interaction: Arc<dyn Interaction> = Arc::new(Recording {
        inner: options.interaction.clone(),
        redactor,
    });
    let work = connection_steps(
        &run,
        &slots,
        &plan,
        &resolved,
        engines,
        &options,
        interaction,
    );
    let (server_version, stopped) = drive(&run, &slots, work, stop).await;
    let name = if options.name.trim().is_empty() {
        resolved.name.clone()
    } else {
        options.name.clone()
    };
    // Whose plugin an engine that is not ours comes from, so a report goes to its author.
    let note = engines.engine_note(&resolved);
    run.report(
        options.scope,
        &name,
        note.as_deref(),
        server_version,
        stopped,
    )
}

/// The report of a test stopped before there was anything to test: while its configuration and its
/// secrets were read.
pub fn test_stopped_while_resolving(
    scope: TestScope,
    name: &str,
    observer: StepObserver<'_>,
) -> TestReport {
    let run = Run::new(vec![StepKind::Resolve], Arc::new(Redactor::new()), observer);
    run.start(0);
    run.stop();
    run.report(scope, name, None, None, true)
}

/// Tests a network profile (a tunnel file) on its own: the proxy and every hop, without a
/// database. Passwords typed in its editor are used where the file has none, and redacted.
pub async fn test_network_profile(
    resolved: Result<ResolvedTunnel, ResolveError>,
    passwords: TunnelPasswords,
    known_hosts: &KnownHosts,
    interaction: Arc<dyn Interaction>,
    observer: StepObserver<'_>,
    stop: impl Future<Output = ()> + Send,
) -> TestReport {
    let redactor = Arc::new(Redactor::new());
    for secret in passwords.hops.iter().flatten().chain(&passwords.proxy) {
        redactor.add(secret.expose());
    }
    let tunnel = match resolved {
        Ok(tunnel) => tunnel,
        Err(error) => {
            let run = Run::new(vec![StepKind::Resolve], redactor, observer);
            run.start(0);
            run.fail((FailureKind::Config, error.to_string()));
            return run.report(TestScope::Network, "", None, None, false);
        }
    };
    learn_tunnel_secrets(&redactor, &tunnel);
    learn_typed_tunnel_passwords(&redactor, &tunnel, &passwords);
    let mut steps = vec![StepKind::Resolve];
    let before = push_before(&mut steps, tunnel.before.as_ref());
    let layout = TunnelLayout::push(&mut steps, &tunnel);
    let run = Run::new(steps, redactor.clone(), observer);
    let slots = Slots::default();
    let interaction: Arc<dyn Interaction> = Arc::new(Recording {
        inner: interaction,
        redactor: redactor.clone(),
    });
    let spec = typed_tunnel_spec(&tunnel, passwords);
    let known = team_known_hosts(&tunnel, known_hosts);
    let work = async {
        run.start(0);
        run.ok_running();
        before_step(&run, before, tunnel.before.as_ref(), &redactor).await?;
        // One with only a `[before]` opens nothing.
        if !(spec.hops.is_empty() && spec.proxy.is_none() && spec.ssm.is_none()) {
            open_tunnel(&run, &slots, &layout, &spec, &known, interaction).await?;
        }
        Ok(None)
    };
    let (_, stopped) = drive(&run, &slots, work, stop).await;
    run.report(
        TestScope::Network,
        &format!("network profile {}", tunnel.name),
        None,
        None,
        stopped,
    )
}

/// Runs the steps until they end or `stop` completes, then closes what they opened.
async fn drive(
    run: &Run<'_>,
    slots: &Slots,
    work: impl Future<Output = Result<Option<String>, Failure>>,
    stop: impl Future<Output = ()>,
) -> (Option<String>, bool) {
    let outcome = {
        // Dropped at the end of this block: a step stopped halfway lets go of what it held
        // (a half-open SSH chain closes its sessions, a hop command is killed).
        let work = std::pin::pin!(work);
        let stop = std::pin::pin!(stop);
        tokio::select! {
            result = work => Some(result),
            () = stop => None,
        }
    };
    let result = match outcome {
        Some(Ok(version)) => (version, false),
        Some(Err(failure)) => {
            run.fail(failure);
            (None, false)
        }
        None => {
            run.stop();
            (None, true)
        }
    };
    slots.close().await;
    result
}

/// What the steps have opened, kept outside them so it is closed even when they are stopped.
#[derive(Default)]
struct Slots {
    tunnel: Mutex<Option<Arc<Tunnel>>>,
    kube: Mutex<Option<Arc<KubeTunnel>>>,
}

impl Slots {
    async fn close(&self) {
        let tunnel = self.tunnel.lock().expect("lock poisoned").take();
        if let Some(tunnel) = tunnel {
            tunnel.close().await;
        }
        let kube = self.kube.lock().expect("lock poisoned").take();
        if let Some(kube) = kube {
            kube.close().await;
        }
    }
}

/// Where each step of a connection is in the list.
struct Plan {
    steps: Vec<StepKind>,
    before: Option<usize>,
    tunnel: Option<TunnelLayout>,
    kubernetes: Option<usize>,
    target: Option<usize>,
    database: Option<usize>,
    /// Oracle's read barrier, for a connection that is read-only or exposed to agents.
    read_barrier: Option<usize>,
    session_setup: Option<usize>,
}

/// Where a tunnel's proxy and hops are in the list.
struct TunnelLayout {
    proxy: Option<usize>,
    ssm: Option<usize>,
    /// The first hop's step; the others follow it.
    first_hop: usize,
    hops: usize,
}

impl TunnelLayout {
    fn push(steps: &mut Vec<StepKind>, tunnel: &ResolvedTunnel) -> Self {
        let proxy = tunnel.proxy.as_ref().map(|proxy| {
            steps.push(StepKind::Proxy {
                proxy_type: match proxy.kind {
                    ProxyType::Socks5 => "socks5".into(),
                    ProxyType::Socks4 => "socks4".into(),
                    ProxyType::Http => "http".into(),
                },
                host: proxy.host.clone(),
                port: proxy.port,
            });
            steps.len() - 1
        });
        let ssm = tunnel.ssm.as_ref().map(|ssm| {
            steps.push(StepKind::Ssm {
                target: ssm.target.clone(),
                region: ssm.region.clone(),
            });
            steps.len() - 1
        });
        let first_hop = steps.len();
        for (hop, spec) in tunnel.hops.iter().enumerate() {
            steps.push(StepKind::Hop {
                hop,
                user: spec.user.clone(),
                host: spec.host.clone(),
                port: spec.port,
                command: spec.command.is_some(),
            });
        }
        Self {
            proxy,
            ssm,
            first_hop,
            hops: tunnel.hops.len(),
        }
    }

    /// The first step the tunnel runs.
    fn first(&self) -> usize {
        self.proxy.or(self.ssm).unwrap_or(self.first_hop)
    }

    fn step_of(&self, stage: TunnelStage) -> usize {
        match stage {
            TunnelStage::Proxy => self.first(),
            TunnelStage::Ssm => self.ssm.unwrap_or(self.first()),
            TunnelStage::Hop(hop) => self.first_hop + hop.min(self.hops.saturating_sub(1)),
        }
    }
}

impl Plan {
    fn of_connection(resolved: &ResolvedConnection, scope: TestScope) -> Self {
        let mut steps = vec![StepKind::Resolve];
        let file = resolved.engine.is_file();
        let before = push_before(&mut steps, resolved.before.as_ref());
        let tunnel = match (&resolved.tunnel, &resolved.kubernetes) {
            (Some(tunnel), None) => Some(TunnelLayout::push(&mut steps, tunnel)),
            (Some(_) | None, Some(_)) | (None, None) => None,
        };
        let kubernetes = resolved.kubernetes.as_ref().map(|k| {
            steps.push(StepKind::Kubernetes {
                resource: k.resource.clone(),
                context: k.context.clone(),
                namespace: k.namespace.clone(),
            });
            steps.len() - 1
        });
        // A file has no address; a Kubernetes forward always accepts locally, so reaching it
        // says nothing more than its own step. A LocalDB instance has no address either: the
        // plugin starts it and reaches it through its pipe at the login (ADR-068).
        let localdb =
            spelaion_config::localdb_instance(resolved.engine, Some(resolved.params.host.as_str()))
                .is_some();
        let target = (!file && kubernetes.is_none() && !localdb).then(|| {
            steps.push(StepKind::Target {
                host: resolved.params.host.clone(),
                port: resolved.params.port,
            });
            steps.len() - 1
        });
        let database = (scope == TestScope::Full).then(|| {
            steps.push(StepKind::Database {
                engine: resolved.engine.as_str().into(),
                database: resolved.params.database.clone(),
                user: resolved.params.user.clone(),
                file,
            });
            steps.len() - 1
        });
        // Only where it is asked for: a writable Oracle connection that agents do not see needs
        // no read-only user, and a test of it must not fail for the lack of one.
        let read_barrier = (database.is_some()
            && resolved.engine == Engine::Oracle
            && (resolved.params.read_only || resolved.mcp.exposed))
            .then(|| {
                steps.push(StepKind::ReadBarrier);
                steps.len() - 1
            });
        let session_setup = (database.is_some()
            && needs_session_setup(resolved, resolved.engine.as_str()))
        .then(|| {
            steps.push(StepKind::SessionSetup);
            steps.len() - 1
        });
        Self {
            steps,
            before,
            tunnel,
            kubernetes,
            target,
            database,
            read_barrier,
            session_setup,
        }
    }
}

fn push_before(steps: &mut Vec<StepKind>, before: Option<&ResolvedBefore>) -> Option<usize> {
    before.map(|before| {
        steps.push(StepKind::Before {
            program: before.written.clone(),
        });
        steps.len() - 1
    })
}

/// Runs the network profile's program, as opening its route does (ADR-076). The test's route is
/// its own, so the program runs even when an open connection already uses the profile. What it
/// writes goes to the step.
async fn before_step(
    run: &Run<'_>,
    step: Option<usize>,
    before: Option<&ResolvedBefore>,
    redactor: &Redactor,
) -> Result<(), Failure> {
    let (Some(step), Some(before)) = (step, before) else {
        return Ok(());
    };
    run.start(step);
    match run_before(before, redactor, &BeforeRuns::default()).await {
        Ok(output) => {
            run.wrote(step, &output);
            run.ok_running();
            Ok(())
        }
        Err(error) => {
            if let Some(output) = error.output() {
                run.wrote(step, output);
            }
            Err((FailureKind::Before, error.to_string()))
        }
    }
}

async fn connection_steps(
    run: &Run<'_>,
    slots: &Slots,
    plan: &Plan,
    resolved: &ResolvedConnection,
    engines: &Engines,
    options: &TestOptions,
    interaction: Arc<dyn Interaction>,
) -> Result<Option<String>, Failure> {
    run.start(0);
    let mut params = resolved.connect_params(options.password.clone());
    // A test is of the form as it stands: with the stored password winning, a corrected one
    // could not be tried before saving it (SDB-590).
    if let Some(typed) = &options.password {
        params.password = Some(typed.clone());
    }
    crate::mongodb_srv::resolve(resolved, &mut params)
        .await
        .map_err(|error| open_failure(&error))?;
    if let Some(step) = plan.target {
        run.steps.lock().expect("lock poisoned")[step].kind = StepKind::Target {
            host: params.host.clone(),
            port: params.port,
        };
    }
    run.ok_running();
    before_step(run, plan.before, resolved.before.as_ref(), &run.redactor).await?;
    let timeout = params.connect_timeout();
    let mut tunnel = None;
    if let (Some(layout), Some(resolved_tunnel)) = (&plan.tunnel, &resolved.tunnel) {
        let spec = tunnel_spec(resolved_tunnel);
        let known = team_known_hosts(resolved_tunnel, &options.known_hosts);
        tunnel = Some(open_tunnel(run, slots, layout, &spec, &known, interaction).await?);
    }
    // Why the forward does not reach the database, for the step that logs in: it accepts locally
    // whatever happens beyond, so there is no step before that could say it (SDB-807). An SSH
    // tunnel and a proxy were already asked for the target.
    let mut failures = None;
    if let (Some(step), Some(kubernetes)) = (plan.kubernetes, &resolved.kubernetes) {
        run.start(step);
        let kube = Arc::new(KubeTunnel::new(kubernetes.clone()));
        *slots.kube.lock().expect("lock poisoned") = Some(kube.clone());
        let local = kube.forward(params.port).await.map_err(kube_failure)?;
        failures = kube.failures(local).await;
        params.connect_addr = Some(local);
        run.ok_running();
    }
    if let Some(step) = plan.target {
        run.start(step);
        match &tunnel {
            Some(tunnel) => tunnel
                .probe(&target(&params), timeout)
                .await
                .map_err(|e| ssh_failure(&e))?,
            None => probe_direct(&params.host, params.port, timeout).await?,
        }
        run.ok_running();
    }
    let Some(step) = plan.database else {
        return Ok(None);
    };
    run.start(step);
    if let Password::Prompt { save_to } = &resolved.password
        && options.password.is_none()
    {
        return Err(match save_to {
            // `keychain`, and the keychain has nothing for it.
            Some(_) => (
                FailureKind::KeychainEmpty,
                "the system keychain has no password stored for this connection, and none was typed"
                    .into(),
            ),
            // `prompt`, or `keychain` with no keychain on this system.
            None => (
                FailureKind::PasswordRequired,
                "this connection asks for its password, and none was typed".into(),
            ),
        });
    }
    if let Some(tunnel) = &tunnel {
        if resolved.engine == Engine::Sqlite {
            params.remote = Some(remote_sqlite(tunnel, resolved));
        } else {
            // A port of its own, whatever the connection fixes: the test must not take a
            // port an open connection already uses.
            params.connect_addr = Some(
                tunnel
                    .forward(target(&params))
                    .await
                    .map_err(|e| ssh_failure(&e))?,
            );
        }
    }
    let driver = engines
        .driver_for(resolved)
        .map_err(|error| open_failure(&error))?;
    let connection = connect_through(driver.as_ref(), resolved, &params, failures)
        .await
        .map_err(|e| open_failure(&e))?;
    let version = connection
        .server_version()
        .await
        .map_err(|e| driver_failure(&e))?;
    // A read-only connection to a server of PostgreSQL's or MySQL's protocol that would not
    // keep it from writing cannot open (SDB-169, SDB-170): the test says so at the login, as
    // opening would.
    if resolved.params.read_only
        && let Ok(dialect) = engines.dialect_for(resolved)
        && let Some(family) =
            crate::server_family::read_family(connection.as_ref(), dialect.name()).await
        && let Some(reason) = family.read_only_sessions_refusal()
    {
        return Err((FailureKind::Other, reason));
    }
    // A folder of files: set up as opening would, so a path that is not a folder, or one
    // DuckDB cannot be limited to, fails here (SDB-316).
    if let Some(folder) = &resolved.file_folder
        && let Ok(dialect) = engines.dialect_for(resolved)
    {
        crate::file_folder::prepare(connection.as_ref(), dialect.as_ref(), folder)
            .await
            .map_err(|message| (FailureKind::Other, message))?;
    }
    run.ok_running();
    // The core's own check, on this session, right after the login and before the session setup,
    // as opening runs it (ADR-092): its answer is shown, never rebuilt here.
    if let Some(step) = plan.read_barrier {
        run.start(step);
        if let Some(failure) = oracle_failure(&crate::oracle_read_only(connection.as_ref()).await) {
            return Err(failure);
        }
        run.ok_running();
    }
    if let Some(step) = plan.session_setup {
        run.start(step);
        let dialect = engines
            .dialect_for(resolved)
            .map_err(|error| open_failure(&error))?;
        let session = Session::new(connection, dialect, Arc::new(ResultStore::new()))
            .with_read_only(resolved.params.read_only)
            .with_masking(crate::masking::MaskPolicy::new(&resolved.masking));
        finish_session_setup(&session, resolved, setup_is_restricted(resolved))
            .await
            .map_err(|error| open_failure(&error))?;
        run.ok_running();
    }
    Ok(Some(version))
}

/// Opens the tunnel step by step and keeps it in `slots`.
async fn open_tunnel(
    run: &Run<'_>,
    slots: &Slots,
    layout: &TunnelLayout,
    spec: &spelaion_ssh::TunnelSpec,
    known: &KnownHosts,
    interaction: Arc<dyn Interaction>,
) -> Result<Arc<Tunnel>, Failure> {
    // Errors before the first part starts (a hop command where it cannot be) belong to it.
    run.start(layout.first());
    let observe = |event: TunnelEvent| match event {
        TunnelEvent::Started(stage) => run.start(layout.step_of(stage)),
        TunnelEvent::Agreed { hop, algorithms } => {
            run.agreed(layout.step_of(TunnelStage::Hop(hop)), algorithms);
        }
    };
    let tunnel = Tunnel::connect_observed(spec, known, interaction, &observe)
        .await
        .map_err(|e| ssh_failure(&e))?;
    let tunnel = Arc::new(tunnel);
    *slots.tunnel.lock().expect("lock poisoned") = Some(tunnel.clone());
    run.ok_running();
    Ok(tunnel)
}

/// A TCP connection to `host:port`, closed at once.
async fn probe_direct(host: &str, port: u16, timeout: Duration) -> Result<(), Failure> {
    match tokio::time::timeout(timeout, tokio::net::TcpStream::connect((host, port))).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err((
            FailureKind::HostUnreachable,
            format!("could not reach {host}:{port}: {e}"),
        )),
        Err(_) => Err((
            FailureKind::Timeout,
            format!("{host}:{port} did not answer in {} s", timeout.as_secs()),
        )),
    }
}

// ------------------------------------------------------------------------- classification

/// An SSH or proxy failure's kind. Changed host keys stay their own kind: their hint never
/// offers to accept the new key.
pub fn classify_ssh(error: &SshError) -> FailureKind {
    match error {
        SshError::Connect { .. } => FailureKind::HostUnreachable,
        SshError::Timeout { .. } => FailureKind::Timeout,
        SshError::HostKeyChanged { .. } => FailureKind::HostKeyChanged,
        SshError::HostKeyRejected { .. } => FailureKind::HostKeyRejected,
        SshError::Auth { .. } => FailureKind::SshAuth,
        SshError::Cancelled => FailureKind::Cancelled,
        SshError::Ssm { failure, .. } => match failure {
            SsmFailure::Timeout => FailureKind::Timeout,
            SsmFailure::MissingCli
            | SsmFailure::MissingPlugin
            | SsmFailure::Invalid
            | SsmFailure::Exited => FailureKind::Ssm,
        },
        SshError::Proxy { failure, .. } => match failure {
            ProxyFailure::Unreachable | ProxyFailure::Target => FailureKind::HostUnreachable,
            ProxyFailure::Rejected => FailureKind::ProxyAuth,
            ProxyFailure::Timeout => FailureKind::Timeout,
            ProxyFailure::Protocol => FailureKind::Other,
        },
        SshError::Target { timed_out, .. } => {
            if *timed_out {
                FailureKind::Timeout
            } else {
                FailureKind::HostUnreachable
            }
        }
        SshError::Hop { .. } | SshError::Other(_) => FailureKind::Other,
    }
}

/// A database failure's kind, from the engine's code where it has one.
pub fn classify_driver(error: &DriverError) -> FailureKind {
    match error {
        DriverError::Database {
            code,
            message,
            detail,
            ..
        } => {
            let code = code.as_deref().unwrap_or_default();
            let mysql = detail
                .as_deref()
                .and_then(|d| d.strip_prefix("MySQL error "))
                .unwrap_or_default();
            match (code, mysql) {
                // PostgreSQL and MySQL share SQLSTATE 28: invalid authorization.
                (code, _) if code.starts_with("28") => FailureKind::DbAuth,
                // PostgreSQL: invalid catalog name.
                ("3D000", _) => FailureKind::DbNotFound,
                // MySQL: unknown database; access denied to it.
                (_, "1049") => FailureKind::DbNotFound,
                (_, "1044" | "1045") => FailureKind::DbAuth,
                // SQL Server: login failed; cannot open the database the login asks for.
                ("18456" | "18452" | "18470", _) => FailureKind::DbAuth,
                ("4060", _) => FailureKind::DbNotFound,
                _ => classify_text(message),
            }
        }
        DriverError::Connection(message) | DriverError::Other(message) => classify_text(message),
        DriverError::Cancelled => FailureKind::Cancelled,
        DriverError::Decode { .. } => FailureKind::Other,
    }
}

/// Connection errors that only have a message (from the TLS, socket and driver libraries).
fn classify_text(message: &str) -> FailureKind {
    let text = message.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if any(&["tls", "ssl", "certificate", "handshake"]) {
        FailureKind::Tls
    } else if any(&["timed out", "timeout", "no response in", "did not answer"]) {
        FailureKind::Timeout
    } else if any(&[
        "password authentication failed",
        "access denied",
        "login failed",
    ]) {
        FailureKind::DbAuth
    } else if any(&[
        "does not exist",
        "unknown database",
        "no such file",
        "unable to open database file",
        "cannot open database",
    ]) {
        FailureKind::DbNotFound
    } else if any(&[
        "refused",
        "unreachable",
        "no such host",
        "failed to lookup",
        "name or service not known",
        "nodename nor servname",
        "no address",
        "not known",
    ]) {
        FailureKind::HostUnreachable
    } else {
        FailureKind::Other
    }
}

fn classify_kube(error: &KubeError) -> FailureKind {
    match error {
        KubeError::Spawn { .. } | KubeError::Kubectl(_) | KubeError::Down(_) => {
            FailureKind::Kubernetes
        }
        KubeError::Timeout => FailureKind::Timeout,
    }
}

fn ssh_failure(error: &SshError) -> Failure {
    (classify_ssh(error), error.to_string())
}

fn kube_failure(error: KubeError) -> Failure {
    (classify_kube(&error), error.to_string())
}

/// The failure an answer of Oracle's read-only check is, named by its own kind; `None` when it
/// passed. The message is the core's refusal, with the count where there is one: names of links
/// and the rest are never listed.
fn oracle_failure(answer: &crate::OracleReadOnly) -> Option<Failure> {
    use crate::OracleReadOnly;
    let refusal = answer.refusal()?;
    let counted = |count: &u32, one: &str, many: &str| {
        let what = if *count == 1 { one } else { many };
        format!("{count} {what}: {refusal}")
    };
    Some(match answer {
        OracleReadOnly::ReadOnly => return None,
        OracleReadOnly::Writable => (FailureKind::OracleWritable, refusal),
        OracleReadOnly::NoReadOnlyUsers => (FailureKind::OracleNoReadOnlyUsers, refusal),
        OracleReadOnly::CommonUser => (FailureKind::OracleCommonUser, refusal),
        OracleReadOnly::MissingGrant { .. } => (FailureKind::OracleMissingGrant, refusal),
        OracleReadOnly::Links { count } => (
            FailureKind::OracleLinks,
            counted(count, "database link", "database links"),
        ),
        OracleReadOnly::UserJava { count } => (
            FailureKind::OracleUserJava,
            counted(count, "Java object", "Java objects"),
        ),
        OracleReadOnly::HostAces { count } => (
            FailureKind::OracleHostAces,
            counted(count, "network access entry", "network access entries"),
        ),
        OracleReadOnly::Libraries { count } => (
            FailureKind::OracleLibraries,
            counted(count, "library", "libraries"),
        ),
        OracleReadOnly::CheckFailed { .. } => (FailureKind::OracleCheckFailed, refusal),
    })
}

fn driver_failure(error: &DriverError) -> Failure {
    let message = match error {
        DriverError::Database {
            message, detail, ..
        } => match detail {
            Some(detail) => format!("{message} ({detail})"),
            None => message.clone(),
        },
        DriverError::Connection(_)
        | DriverError::Cancelled
        | DriverError::Decode { .. }
        | DriverError::Other(_) => error.to_string(),
    };
    (classify_driver(error), message)
}

fn open_failure(error: &OpenError) -> Failure {
    match error {
        OpenError::Driver(e) => driver_failure(e),
        OpenError::Timeout { .. } | OpenError::Setup(SetupError::Timeout { .. }) => {
            (FailureKind::Timeout, error.to_string())
        }
        OpenError::Tunnel(e) => ssh_failure(e),
        OpenError::Kube(e) => (classify_kube(e), error.to_string()),
        OpenError::Before(_) => (FailureKind::Before, error.to_string()),
        OpenError::PasswordRequired { save_to: Some(_) } => {
            (FailureKind::KeychainEmpty, error.to_string())
        }
        OpenError::PasswordRequired { save_to: None } => {
            (FailureKind::PasswordRequired, error.to_string())
        }
        OpenError::UnknownEngine(_) | OpenError::ExternalEngineMissing { .. } => {
            (FailureKind::Other, error.to_string())
        }
        OpenError::Setup(_)
        | OpenError::NoReadOnlyBarrier(_)
        | OpenError::FileFolder(_)
        | OpenError::Cleartext(_)
        | OpenError::RefusedServer(_) => (FailureKind::Other, error.to_string()),
    }
}

// --------------------------------------------------------------------------------- the run

/// The steps' state, sending each change to the observer.
struct Run<'a> {
    steps: Mutex<Vec<TestStep>>,
    /// The running step and when it started.
    running: Mutex<Option<(usize, Instant)>>,
    redactor: Arc<Redactor>,
    observer: StepObserver<'a>,
}

impl<'a> Run<'a> {
    fn new(kinds: Vec<StepKind>, redactor: Arc<Redactor>, observer: StepObserver<'a>) -> Self {
        let run = Self {
            steps: Mutex::new(kinds.into_iter().map(TestStep::pending).collect()),
            running: Mutex::new(None),
            redactor,
            observer,
        };
        run.emit();
        run
    }

    /// Starts step `index`; the one running before it finished well. Starting the running
    /// step again changes nothing.
    fn start(&self, index: usize) {
        {
            let mut steps = self.steps.lock().expect("lock poisoned");
            let mut running = self.running.lock().expect("lock poisoned");
            if let Some((current, _)) = *running
                && current == index
            {
                return;
            }
            if let Some((current, since)) = running.take() {
                steps[current].status = StepStatus::Ok;
                steps[current].elapsed = Some(since.elapsed());
            }
            steps[index].status = StepStatus::Running;
            *running = Some((index, Instant::now()));
        }
        self.emit();
    }

    /// Step `index` (a hop) agreed `algorithms` with its server.
    fn agreed(&self, index: usize, algorithms: HopAlgorithms) {
        self.steps.lock().expect("lock poisoned")[index].agreed = Some(algorithms);
        self.emit();
    }

    /// Step `index` (the network profile's program) wrote `output`.
    fn wrote(&self, index: usize, output: &BeforeOutput) {
        if !output.is_empty() {
            self.steps.lock().expect("lock poisoned")[index].output = Some(output.text());
        }
    }

    fn ok_running(&self) {
        self.end_running(StepStatus::Ok, None);
    }

    /// The running step failed; the rest are skipped.
    fn fail(&self, (kind, message): Failure) {
        self.end_running(StepStatus::Failed, Some(StepFailure { kind, message }));
    }

    fn stop(&self) {
        self.end_running(StepStatus::Stopped, None);
    }

    fn end_running(&self, status: StepStatus, failure: Option<StepFailure>) {
        {
            let mut steps = self.steps.lock().expect("lock poisoned");
            let mut running = self.running.lock().expect("lock poisoned");
            if let Some((current, since)) = running.take() {
                steps[current].status = status;
                steps[current].elapsed = Some(since.elapsed());
                steps[current].failure = failure;
            } else if let Some(failure) = failure {
                // Nothing was running: it belongs to the first step not done yet.
                if let Some(step) = steps.iter_mut().find(|s| s.status == StepStatus::Pending) {
                    step.status = StepStatus::Failed;
                    step.failure = Some(failure);
                }
            }
            if status != StepStatus::Ok {
                for step in steps.iter_mut() {
                    if step.status == StepStatus::Pending {
                        step.status = StepStatus::Skipped;
                    }
                }
            }
        }
        self.emit();
    }

    /// The steps as they may leave the core: redacted.
    fn snapshot(&self) -> Vec<TestStep> {
        let steps = self.steps.lock().expect("lock poisoned").clone();
        steps.iter().map(|s| self.redactor.step(s)).collect()
    }

    fn emit(&self) {
        (self.observer)(&self.snapshot());
    }

    fn report(
        &self,
        scope: TestScope,
        name: &str,
        note: Option<&str>,
        server_version: Option<String>,
        stopped: bool,
    ) -> TestReport {
        let steps = self.snapshot();
        let ok = !stopped && steps.iter().all(|s| s.status == StepStatus::Ok);
        let server_version = server_version.map(|v| self.redactor.redact(&v));
        let diagnostics = self.redactor.redact(&diagnostics(
            scope,
            &self.redactor.redact(name),
            note,
            ok,
            stopped,
            server_version.as_deref(),
            &steps,
        ));
        TestReport {
            scope,
            ok,
            stopped,
            server_version,
            steps,
            diagnostics,
        }
    }
}

/// The plain text "Copy diagnostics" copies.
fn diagnostics(
    scope: TestScope,
    name: &str,
    note: Option<&str>,
    ok: bool,
    stopped: bool,
    server_version: Option<&str>,
    steps: &[TestStep],
) -> String {
    let mut out = format!(
        "SpelaionDB connection test (core {}, {} {})\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    if !name.is_empty() {
        out.push_str(&format!("Connection: {name}\n"));
    }
    if let Some(note) = note {
        out.push_str(&format!("{note}\n"));
    }
    out.push_str(match scope {
        TestScope::Full => "Scope: full (network and login)\n",
        TestScope::Network => "Scope: network only (no login)\n",
    });
    let result = if stopped {
        "stopped".to_string()
    } else if ok {
        "OK".to_string()
    } else {
        match steps
            .iter()
            .enumerate()
            .find(|(_, s)| s.status == StepStatus::Failed)
        {
            Some((index, _)) => format!("failed at step {}", index + 1),
            None => "failed".to_string(),
        }
    };
    out.push_str(&format!("Result: {result}\n"));
    if let Some(version) = server_version {
        out.push_str(&format!("Server: {version}\n"));
    }
    out.push('\n');
    for (index, step) in steps.iter().enumerate() {
        let status = match step.status {
            StepStatus::Pending => "PENDING",
            StepStatus::Running => "RUNNING",
            StepStatus::Ok => "OK",
            StepStatus::Failed => "FAILED",
            StepStatus::Skipped => "SKIPPED",
            StepStatus::Stopped => "STOPPED",
        };
        out.push_str(&format!("{}. [{status}] {}", index + 1, step.title()));
        if let Some(elapsed) = step.elapsed {
            out.push_str(&format!(" ({})", format_elapsed(elapsed)));
        }
        out.push('\n');
        if let Some(agreed) = &step.agreed {
            out.push_str(&format!("   Agreed: {}\n", agreed_line(agreed)));
        }
        if let Some(output) = &step.output {
            out.push_str("   Output:\n");
            for line in output.lines() {
                out.push_str(&format!("     {line}\n"));
            }
        }
        if let Some(failure) = &step.failure {
            out.push_str(&format!(
                "   Error ({}): {}\n   Hint: {}\n",
                failure.kind.label(),
                failure.message,
                failure.kind.hint()
            ));
        }
    }
    out
}

/// What a hop agreed, on one line of the diagnostics: the key exchange, the host key type, the
/// cipher and the MAC, each direction's apart only where they differ.
fn agreed_line(agreed: &HopAlgorithms) -> String {
    fn mac(mac: &PacketMac) -> String {
        match mac {
            PacketMac::InCipher => "none needed (authenticated cipher)".into(),
            PacketMac::Mac(name) => name.clone(),
        }
    }
    fn both<T: PartialEq>(
        to_server: &Direction,
        from_server: &Direction,
        part: impl Fn(&Direction) -> T,
        show: impl Fn(&T) -> String,
    ) -> String {
        let (to, from) = (part(to_server), part(from_server));
        if to == from {
            show(&to)
        } else {
            format!("{} to the server, {} from it", show(&to), show(&from))
        }
    }
    let (to, from) = (&agreed.to_server, &agreed.from_server);
    format!(
        "key exchange {}, host key {}, cipher {}, MAC {}",
        agreed.kex,
        agreed.host_key,
        both(to, from, |d| d.cipher.clone(), String::clone),
        both(to, from, |d| d.mac.clone(), mac),
    )
}

fn format_elapsed(elapsed: Duration) -> String {
    let ms = elapsed.as_millis();
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.1} s", elapsed.as_secs_f64())
    }
}

/// Learns every secret the configuration resolved for a connection, and the password `typed`
/// for it.
pub(crate) fn learn_connection_secrets(
    redactor: &Redactor,
    resolved: &ResolvedConnection,
    typed: Option<&Secret>,
) {
    let user = &resolved.params.user;
    if let Password::Value(secret) = &resolved.password {
        redactor.add_login(user, secret.expose());
    }
    for password in resolved.params.password.iter().chain(typed) {
        redactor.add_login(user, password.expose());
    }
    if let Some(tunnel) = &resolved.tunnel {
        learn_tunnel_secrets(redactor, tunnel);
    }
}

pub(crate) fn learn_tunnel_secrets(redactor: &Redactor, tunnel: &ResolvedTunnel) {
    let hops = tunnel.hops.iter().map(|h| (h.user.as_str(), &h.password));
    let proxy = tunnel.proxy.iter().map(|p| (proxy_user(p), &p.password));
    for (user, password) in hops.chain(proxy) {
        if let Password::Value(secret) = password {
            redactor.add_login(user, secret.expose());
        }
    }
}

/// The passwords typed in a network profile's form.
pub(crate) fn learn_typed_tunnel_passwords(
    redactor: &Redactor,
    tunnel: &ResolvedTunnel,
    typed: &TunnelPasswords,
) {
    for (index, password) in typed.hops.iter().enumerate() {
        let Some(password) = password else { continue };
        match tunnel.hops.get(index) {
            Some(hop) => redactor.add_login(&hop.user, password.expose()),
            None => redactor.add(password.expose()),
        }
    }
    if let Some(password) = &typed.proxy {
        match &tunnel.proxy {
            Some(proxy) => redactor.add_login(proxy_user(proxy), password.expose()),
            None => redactor.add(password.expose()),
        }
    }
}

fn proxy_user(proxy: &spelaion_config::ResolvedProxy) -> &str {
    proxy.user.as_deref().unwrap_or_default()
}

/// Passes dialogs through, remembering every answer as a secret to redact.
pub(crate) struct Recording {
    pub(crate) inner: Arc<dyn Interaction>,
    pub(crate) redactor: Arc<Redactor>,
}

#[async_trait]
impl Interaction for Recording {
    async fn confirm_unknown_host(&self, host: &HostInfo) -> bool {
        self.inner.confirm_unknown_host(host).await
    }

    async fn ask_secret(&self, request: &SecretRequest) -> Option<Secret> {
        let answer = self.inner.ask_secret(request).await;
        if let Some(secret) = &answer {
            let secret = secret.expose();
            match request {
                SecretRequest::Password { user, .. }
                | SecretRequest::ProxyPassword { user, .. } => {
                    self.redactor.add_login(user, secret);
                }
                // The option of a menu, which the server lets be seen as it is typed: hiding it would
                // hide every lone `1` of what is shown (ADR-120).
                SecretRequest::Challenge { echo: true, .. } if secret.chars().count() == 1 => {}
                SecretRequest::KeyPassphrase { .. } | SecretRequest::Challenge { .. } => {
                    self.redactor.add(secret);
                }
            }
        }
        answer
    }

    async fn ask_key_passphrase(
        &self,
        request: &SecretRequest,
    ) -> Option<spelaion_ssh::KeyPassphraseAnswer> {
        let answer = self.inner.ask_key_passphrase(request).await;
        if let Some(answer) = &answer {
            self.redactor.add(answer.passphrase.expose());
        }
        answer
    }

    fn passphrases_kept(&self) -> bool {
        self.inner.passphrases_kept()
    }

    /// A passphrase remembered in the keychain (ADR-090) is redacted like a typed one.
    async fn remembered_passphrase(&self, key: &std::path::Path) -> Option<Secret> {
        let remembered = self.inner.remembered_passphrase(key).await;
        if let Some(secret) = &remembered {
            self.redactor.add(secret.expose());
        }
        remembered
    }

    async fn remember_passphrase(&self, key: &std::path::Path, passphrase: &Secret) {
        self.inner.remember_passphrase(key, passphrase).await;
    }

    async fn forget_passphrase(&self, key: &std::path::Path) {
        self.inner.forget_passphrase(key).await;
    }
}

// ------------------------------------------------------------------------------ redaction

/// Replaces secrets in text: the values it was told about, and anything shaped like a
/// credential (`password=…`, a URL's `user:password@`, an `Authorization` header).
#[derive(Default)]
pub struct Redactor {
    secrets: Mutex<Vec<String>>,
    /// What base64 makes of each login wherever it starts in a longer text (`login_in_base64`).
    logins: Mutex<Vec<String>>,
}

/// Only how many secrets it knows: it lives as long as a session (SDB-810).
impl std::fmt::Debug for Redactor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let known = self.secrets.lock().map_or(0, |secrets| secrets.len());
        write!(f, "Redactor({known} secrets)")
    }
}

/// What a secret becomes.
pub const REDACTED: &str = "***";

/// Keys whose value is a secret, matched at the end of a name (`PGPASSWORD`, `db_token`).
const SECRET_KEYS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "pwd",
    "pass",
    "secret",
    "token",
    "apikey",
    "api_key",
    "access_key",
    "private_key",
    "credentials",
];

impl Redactor {
    pub fn new() -> Self {
        Self::default()
    }

    /// A secret value to replace wherever it appears.
    pub fn add(&self, secret: &str) {
        if secret.is_empty() || secret == REDACTED {
            return;
        }
        let mut secrets = self.secrets.lock().expect("lock poisoned");
        if !secrets.iter().any(|s| s == secret) {
            secrets.push(secret.to_string());
            // Longest first, so a secret inside another is not replaced halfway.
            secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        }
    }

    /// The password of `user`, and the two as HTTP's basic authentication sends them: a server or
    /// a proxy may repeat them without the word `Basic` before (SDB-810), or encoded inside
    /// something longer (SDB-817).
    pub(crate) fn add_login(&self, user: &str, password: &str) {
        if password.is_empty() || password == REDACTED {
            return;
        }
        self.add(password);
        let login = format!("{user}:{password}");
        for sent in [STANDARD.encode(&login), URL_SAFE.encode(&login)] {
            self.add(sent.trim_end_matches('='));
            self.add(&sent);
        }
        self.add_encoded(login_in_base64(&login));
    }

    fn add_encoded(&self, logins: Vec<String>) {
        let mut known = self.logins.lock().expect("lock poisoned");
        for login in logins {
            if !known.contains(&login) {
                known.push(login);
            }
        }
    }

    /// Learns every secret `other` knows.
    pub(crate) fn learn(&self, other: &Redactor) {
        let known = other.secrets.lock().expect("lock poisoned").clone();
        for secret in known {
            self.add(&secret);
        }
        let logins = other.logins.lock().expect("lock poisoned").clone();
        self.add_encoded(logins);
    }

    /// Stops treating `text` as a secret (a password that is also the connection's user name,
    /// which its configuration writes as plain text).
    pub fn forget(&self, text: &str) {
        self.secrets
            .lock()
            .expect("lock poisoned")
            .retain(|secret| secret != text);
    }

    /// Whether `text` holds one of the secrets learned, as [`Redactor::redact`] would find it
    /// (a very short one only as a whole word). The other rules (URLs, headers, `key=value`)
    /// are not asked.
    pub fn holds_secret(&self, text: &str) -> bool {
        self.secrets
            .lock()
            .expect("lock poisoned")
            .iter()
            .any(|secret| replace_secret(text, secret) != text)
    }

    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_string();
        let secrets = self.secrets.lock().expect("lock poisoned");
        // Before anything inside them is replaced.
        for login in self.logins.lock().expect("lock poisoned").iter() {
            out = replace_encoded(&out, login, &secrets);
        }
        for secret in secrets.iter() {
            out = replace_secret(&out, secret);
            out = replace_answered_secret(&out, secret);
        }
        drop(secrets);
        let out = redact_auth_headers(&out);
        // Both read the same text: in what one hides may be the name that the other looks for, and
        // `https://host;password=p@ss` would leave `ss` (SDB-826).
        let credentials = address_credentials(&out);
        let mut places = named_values(&out, &credentials);
        places.extend(credentials.places);
        hide(&out, places)
    }

    fn direction(&self, direction: &Direction) -> Direction {
        Direction {
            cipher: self.redact(&direction.cipher),
            mac: match &direction.mac {
                PacketMac::InCipher => PacketMac::InCipher,
                PacketMac::Mac(name) => PacketMac::Mac(self.redact(name)),
            },
        }
    }

    fn step(&self, step: &TestStep) -> TestStep {
        let text = |s: &String| self.redact(s);
        let kind = match &step.kind {
            StepKind::Resolve => StepKind::Resolve,
            StepKind::Before { program } => StepKind::Before {
                program: text(program),
            },
            StepKind::SessionSetup => StepKind::SessionSetup,
            StepKind::ReadBarrier => StepKind::ReadBarrier,
            StepKind::Proxy {
                proxy_type,
                host,
                port,
            } => StepKind::Proxy {
                proxy_type: proxy_type.clone(),
                host: text(host),
                port: *port,
            },
            StepKind::Hop {
                hop,
                user,
                host,
                port,
                command,
            } => StepKind::Hop {
                hop: *hop,
                user: text(user),
                host: text(host),
                port: *port,
                command: *command,
            },
            StepKind::Ssm { target, region } => StepKind::Ssm {
                target: text(target),
                region: region.as_ref().map(text),
            },
            StepKind::Kubernetes {
                resource,
                context,
                namespace,
            } => StepKind::Kubernetes {
                resource: text(resource),
                context: context.as_ref().map(text),
                namespace: namespace.as_ref().map(text),
            },
            StepKind::Target { host, port } => StepKind::Target {
                host: text(host),
                port: *port,
            },
            StepKind::Database {
                engine,
                database,
                user,
                file,
            } => StepKind::Database {
                engine: engine.clone(),
                database: text(database),
                user: text(user),
                file: *file,
            },
        };
        TestStep {
            kind,
            status: step.status,
            failure: step.failure.as_ref().map(|f| StepFailure {
                kind: f.kind,
                message: text(&f.message),
            }),
            elapsed: step.elapsed,
            // Algorithm names, from the server: redacted like every other text.
            agreed: step.agreed.as_ref().map(|a| HopAlgorithms {
                kex: text(&a.kex),
                host_key: text(&a.host_key),
                to_server: self.direction(&a.to_server),
                from_server: self.direction(&a.from_server),
            }),
            output: step.output.as_ref().map(text),
        }
    }
}

/// Where `secret` is in `text`. A very short one only as a whole word, so the rest of the text
/// stays readable.
fn places_of<'a>(text: &'a str, secret: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
    let short = secret.chars().count() < 4;
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    text.match_indices(secret)
        .map(|(at, found)| at..at + found.len())
        .filter(move |place| {
            !short
                || !(word(text[..place.start].chars().next_back())
                    || word(text[place.end..].chars().next()))
        })
}

/// Every occurrence of `secret`, as [`places_of`] finds it.
fn replace_secret(text: &str, secret: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for place in places_of(text, secret) {
        out.push_str(&text[last..place.start]);
        out.push_str(REDACTED);
        last = place.end;
    }
    out.push_str(&text[last..]);
    out
}

/// The shortest piece of an encoded login that is looked for: a shorter one may be part of a word.
const SHORTEST_ENCODED: usize = 8;

/// The characters of base64, in its two alphabets, that are the same whatever is encoded together
/// with `login` before and after it. There are three, by where it starts: base64 writes three bytes
/// at a time.
fn login_in_base64(login: &str) -> Vec<String> {
    let mut found = Vec::new();
    for before in 0..3 {
        let mut bytes = vec![0; before];
        bytes.extend_from_slice(login.as_bytes());
        // Six bits each: the first and the last may have bits of what is around it.
        let own = (before * 8).div_ceil(6)..bytes.len() * 8 / 6;
        if own.len() < SHORTEST_ENCODED {
            continue;
        }
        for sent in [STANDARD.encode(&bytes), URL_SAFE.encode(&bytes)] {
            found.push(sent[own.clone()].to_string());
        }
    }
    found
}

/// Every text in base64 that holds `login`, whole: the characters beside it have some of its bits.
/// Some of those may be no base64 (`/` and `_` are in paths and names), so what they were the
/// beginning or the end of is not left in halves, which nothing would find later (SDB-819): one of
/// `secrets` goes whole, and the name of a secret stays, for the rules that hide its value.
fn replace_encoded(text: &str, login: &str, secrets: &[String]) -> String {
    let encoded = |c: char| c.is_ascii_alphanumeric() || "+/-_".contains(c);
    if !text.contains(login) {
        return text.to_string();
    }
    let mut known: Vec<Range<usize>> = secrets
        .iter()
        .flat_map(|secret| places_of(text, secret))
        .collect();
    known.sort_unstable_by_key(|place| place.start);
    let longest = secrets.iter().map(String::len).max().unwrap_or(0);
    // The known secrets that `edge` cuts: only those that start near it are looked at, since a
    // long answer may hold thousands (SDB-825).
    let cut_at = |edge: usize| {
        let near = known.partition_point(|place| place.start + longest <= edge);
        known[near..]
            .iter()
            .take_while(move |place| place.start < edge)
            .filter(move |place| place.end > edge)
    };
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    while let Some(at) = text[last..].find(login).map(|at| last + at) {
        let mut start = last + text[last..at].trim_end_matches(encoded).len();
        // An address keeps its `//`: what follows the login in it is hidden as an address's
        // credentials are, and it is no address without them (SDB-825). Of an escaped one, only
        // the last `/` is among those characters (SDB-826).
        if let Some(colon) = text[last..start].rfind(':')
            && let Some(mark) = scheme_mark(&text[last + colon..at])
        {
            start = start.max(last + colon + mark.end);
        }
        let own = at + login.len();
        let mut end = text.len() - text[own..].trim_start_matches(encoded).len();
        let beside = text[own..end].to_ascii_lowercase();
        let name = SECRET_KEYS
            .iter()
            .chain(AUTH_SCHEMES)
            .filter(|name| beside.ends_with(*name))
            .map(|name| name.len())
            .max();
        match name {
            Some(length) => end -= length,
            None => end = text.len() - text[end..].trim_start_matches('=').len(),
        }
        let (run_start, run_end) = (start, end);
        for place in cut_at(run_start) {
            start = start.min(place.start).max(last);
        }
        for place in cut_at(run_end) {
            end = end.max(place.end);
        }
        out.push_str(&text[last..start]);
        out.push_str(REDACTED);
        last = end;
    }
    out.push_str(&text[last..]);
    out
}

/// A secret as a server's answer has it (`spelaion_ssh::readable_answer`): without the marks that
/// turn text around (SDB-817), with one space between words, and maybe cut after any of its words:
/// its beginning goes too (SDB-807).
fn replace_answered_secret(text: &str, secret: &str) -> String {
    let secret_said = without_turning_marks(secret);
    let words: Vec<&str> = secret_said
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    let said = words.join(" ");
    if said.is_empty() || (words.len() == 1 && said == secret) {
        return text.to_string();
    }
    let out = replace_secret(text, &said);
    let Some(kept) = out.strip_suffix(CUT) else {
        return out;
    };
    for count in (1..words.len()).rev() {
        if let Some(before) = kept.strip_suffix(&words[..count].join(" "))
            && !before.ends_with(char::is_alphanumeric)
        {
            return format!("{before}{REDACTED}{CUT}");
        }
    }
    out
}

/// Where the first `://` of `text` is. JSON may write each `/` as `\/`, and as `\\/` inside another
/// JSON (SDB-826).
fn scheme_mark(text: &str) -> Option<Range<usize>> {
    text.match_indices(':').find_map(|(at, colon)| {
        let mut rest = &text[at + colon.len()..];
        for _ in 0..2 {
            rest = rest.trim_start_matches('\\').strip_prefix('/')?;
        }
        Some(at..text.len() - rest.len())
    })
}

/// The `user:password` of the addresses of a text.
#[derive(Default)]
struct AddressCredentials {
    /// In order, and none inside another.
    places: Vec<Range<usize>>,
    /// Where the user of each one ends, in order: `token` in `https://token:x@host` is a user, and
    /// no name of a secret whose value would be `x@host`.
    users: Vec<usize>,
}

impl AddressCredentials {
    /// Where the credentials that `at` is inside of end.
    fn end_around(&self, at: usize) -> Option<usize> {
        let next = self.places.partition_point(|place| place.end <= at);
        let place = self.places.get(next)?;
        place.contains(&at).then_some(place.end)
    }
}

/// `scheme://user:password@host` is shown as `scheme://***@host`.
fn address_credentials(text: &str) -> AddressCredentials {
    let mut found = AddressCredentials::default();
    let mut from = 0;
    while let Some(mark) = scheme_mark(&text[from..]) {
        let start = from + mark.end;
        let tail = &text[start..];
        let end = tail
            .find(|c: char| c.is_whitespace() || "/?#\"'<>()[]{}".contains(c))
            .unwrap_or(tail.len());
        // That `/` may be the next address's, with only a comma between the two (SDB-826).
        let end = scheme_mark(tail).map_or(end, |next| end.min(next.start));
        from = start + end;
        let Some(length) = tail[..end].rfind('@').filter(|length| *length > 0) else {
            continue;
        };
        found.places.push(start..start + length);
        // Not past a separator: what is there is one of the fields that follow an address, as in
        // `https://host;password:p@ss`.
        if let Some(user) = tail[..length].find([':', ';', ',', '&', '|']) {
            found.users.push(start + user);
        }
    }
    found
}

/// `text` with each of `places` as [`REDACTED`]; those that overlap or touch, as one.
fn hide(text: &str, mut places: Vec<Range<usize>>) -> String {
    places.sort_unstable_by_key(|place| (place.start, place.end));
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for place in places {
        if last == 0 || place.start > last {
            out.push_str(&text[last..place.start]);
            out.push_str(REDACTED);
        }
        last = last.max(place.end);
    }
    out.push_str(&text[last..]);
    out
}

/// The words before the credentials of an `Authorization` header.
const AUTH_SCHEMES: &[&str] = &["basic", "bearer"];

/// `Basic …` and `Bearer …` credentials, as in an `Authorization` header.
fn redact_auth_headers(text: &str) -> String {
    let mut out = text.to_string();
    for scheme in AUTH_SCHEMES {
        let scheme = format!("{scheme} ");
        let mut result = String::with_capacity(out.len());
        let mut rest = out.as_str();
        // Once for the whole text: a server's answer may be very long (SDB-819).
        let lower = out.to_ascii_lowercase();
        while let Some(at) = lower[out.len() - rest.len()..].find(&scheme) {
            let start = at + scheme.len();
            result.push_str(&rest[..start]);
            let tail = &rest[start..];
            let end = tail
                .find(|c: char| !(c.is_ascii_alphanumeric() || "+/=._~-".contains(c)))
                .unwrap_or(tail.len());
            // A long run of token characters; a plain word after "basic" stays.
            if end >= 8 {
                result.push_str(REDACTED);
            } else {
                result.push_str(&tail[..end]);
            }
            rest = &tail[end..];
        }
        result.push_str(rest);
        out = result;
    }
    out
}

/// Whether `text` begins with the name of a field, of one word or two, and not with a sentence:
/// `host: x`, `host = x`, `server address: x`.
fn names_a_field(text: &str) -> bool {
    let mut words = text.split_whitespace();
    words.by_ref().take(2).any(|word| word.contains([':', '=']))
        || words
            .next()
            .is_some_and(|word| word.starts_with([':', '=']))
}

/// How an error goes on after `credentials: `, whatever comes next: `error code: 401`,
/// `access denied: user bob`. As a secret, none of them would be one (ADR-120).
const SAID_OF_CREDENTIALS: &[&str] = &[
    "access",
    "account",
    "authentication",
    "authorization",
    "denied",
    "error",
    "exec",
    "expired",
    "failed",
    "invalid",
    "login",
    "no",
    "not",
    "operation",
    "permission",
    "rejected",
    "token",
    "unable",
    "unauthorized",
    "unknown",
    "user",
];

/// The values of `password=…`, `PGPASSWORD: …`, `"token": "…"`. An address's user is no such name,
/// and what is inside its credentials does not end a value.
fn named_values(text: &str, addresses: &AddressCredentials) -> Vec<Range<usize>> {
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut values = Vec::new();
    for key in SECRET_KEYS {
        let mut from = 0;
        // Where the last value hidden for this name ends.
        let mut hidden = 0;
        while let Some(found) = lower[from..].find(key) {
            let key_end = from + found + key.len();
            from = key_end;
            // The key must end a name: `passwords` or `pass_through` do not count.
            if bytes
                .get(key_end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
                || addresses.users.binary_search(&key_end).is_ok()
            {
                continue;
            }
            let mut i = key_end;
            if bytes.get(i).is_some_and(|b| *b == b'"' || *b == b'\'') {
                i += 1;
            }
            while bytes.get(i).is_some_and(|b| *b == b' ') {
                i += 1;
            }
            if !bytes.get(i).is_some_and(|b| *b == b'=' || *b == b':') {
                continue;
            }
            i += 1;
            while bytes.get(i).is_some_and(|b| *b == b' ') {
                i += 1;
            }
            let quote = bytes.get(i).copied().filter(|b| *b == b'"' || *b == b'\'');
            if quote.is_some() {
                i += 1;
            }
            let start = i;
            // It is inside that value, and goes with it. Reading it again took a time that grew
            // with the square of the text (SDB-819). One that starts after it is another secret,
            // also when its name ends that value: `token: access_token: abc`.
            if start < hidden {
                continue;
            }
            while let Some(b) = bytes.get(i) {
                let stop = match quote {
                    Some(q) => *b == q,
                    None => b.is_ascii_whitespace() || b";&,)\"'".contains(b),
                };
                if stop {
                    match addresses.end_around(i) {
                        Some(end) => i = end,
                        None => break,
                    }
                } else {
                    i += 1;
                }
            }
            // MySQL's "(using password: YES)" says whether one was sent, not which.
            let whether = lower[..start].ends_with("(using password: ")
                && matches!(&text[start..i], "YES" | "NO");
            // "invalid credentials: user not found" says what is wrong with them.
            let said = lower[start..i].trim_end_matches(':');
            let sentence = *key == "credentials"
                && lower[..start].ends_with(" credentials: ")
                && lower[..key_end - key.len()]
                    .trim_end()
                    .ends_with(|c: char| c.is_ascii_alphabetic())
                && (SAID_OF_CREDENTIALS.contains(&said)
                    || (bytes[start..i].iter().all(u8::is_ascii_lowercase)
                        && bytes.get(i) == Some(&b' ')
                        && bytes.get(i + 1).is_some_and(u8::is_ascii_lowercase)
                        && !names_a_field(&text[i..])));
            if i > start && !whether && !sentence && &text[start..i] != REDACTED {
                values.push(start..i);
                hidden = i;
            }
        }
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each answer of Oracle's read-only check is a failure of its own kind, with the core's
    /// refusal as its message and a count where there is one; only `ReadOnly` passes (SDB-477).
    #[test]
    fn each_oracle_answer_is_a_failure_of_its_own_kind() {
        use crate::OracleReadOnly;
        assert_eq!(oracle_failure(&OracleReadOnly::ReadOnly), None);
        for (answer, kind, starts) in [
            (OracleReadOnly::Writable, FailureKind::OracleWritable, ""),
            (
                OracleReadOnly::NoReadOnlyUsers,
                FailureKind::OracleNoReadOnlyUsers,
                "",
            ),
            (
                OracleReadOnly::CommonUser,
                FailureKind::OracleCommonUser,
                "",
            ),
            (
                OracleReadOnly::MissingGrant {
                    view: "DBA_DB_LINKS".into(),
                },
                FailureKind::OracleMissingGrant,
                "",
            ),
            (
                OracleReadOnly::Links { count: 2 },
                FailureKind::OracleLinks,
                "2 database links: ",
            ),
            (
                OracleReadOnly::UserJava { count: 1 },
                FailureKind::OracleUserJava,
                "1 Java object: ",
            ),
            (
                OracleReadOnly::HostAces { count: 3 },
                FailureKind::OracleHostAces,
                "3 network access entries: ",
            ),
            (
                OracleReadOnly::Libraries { count: 1 },
                FailureKind::OracleLibraries,
                "1 library: ",
            ),
            (
                OracleReadOnly::CheckFailed {
                    message: "ORA-03113: end-of-file on communication channel".into(),
                },
                FailureKind::OracleCheckFailed,
                "",
            ),
        ] {
            let (found, message) = oracle_failure(&answer).expect("a failure");
            assert_eq!(found, kind, "{answer:?}");
            assert!(message.starts_with(starts), "{answer:?}: {message}");
            assert!(
                message.ends_with(&answer.refusal().unwrap()),
                "{answer:?}: {message}"
            );
            assert!(!kind.hint().is_empty() && kind.label() != "error");
        }
    }

    /// Keeps one passphrase for every key, and answers a key's question with another.
    struct Remembers;

    #[async_trait]
    impl Interaction for Remembers {
        async fn confirm_unknown_host(&self, _host: &HostInfo) -> bool {
            false
        }

        async fn ask_secret(&self, _request: &SecretRequest) -> Option<Secret> {
            None
        }

        async fn ask_key_passphrase(
            &self,
            _request: &SecretRequest,
        ) -> Option<spelaion_ssh::KeyPassphraseAnswer> {
            Some(spelaion_ssh::KeyPassphraseAnswer {
                passphrase: Secret::new("typed-key-passphrase".to_string()),
                remember: true,
            })
        }

        fn passphrases_kept(&self) -> bool {
            true
        }

        async fn remembered_passphrase(&self, _key: &std::path::Path) -> Option<Secret> {
            Some(Secret::new("remembered-key-passphrase".to_string()))
        }
    }

    /// A passphrase read from the keychain (ADR-090) is redacted in the connection test's
    /// report like a typed one, and the wrapper passes every passphrase method through.
    #[tokio::test]
    async fn a_remembered_key_passphrase_is_redacted_like_a_typed_one() {
        let redactor = Arc::new(Redactor::new());
        let recording = Recording {
            inner: Arc::new(Remembers),
            redactor: redactor.clone(),
        };
        assert!(recording.passphrases_kept());
        let key = std::path::Path::new("/keys/id");
        assert!(recording.remembered_passphrase(key).await.is_some());
        let request = SecretRequest::KeyPassphrase {
            hop: 0,
            path: key.to_path_buf(),
            retry: false,
            can_remember: true,
        };
        let answer = recording.ask_key_passphrase(&request).await.unwrap();
        assert!(answer.remember);
        assert_eq!(
            redactor.redact(
                "key remembered-key-passphrase did not work, then typed-key-passphrase did"
            ),
            "key *** did not work, then *** did"
        );
    }

    fn redact(secrets: &[&str], text: &str) -> String {
        let redactor = Redactor::new();
        for secret in secrets {
            redactor.add(secret);
        }
        redactor.redact(text)
    }

    /// A SQL Server connection to `host`, without tunnel or Kubernetes.
    fn sqlserver(host: &str) -> ResolvedConnection {
        ResolvedConnection {
            before: None,
            id: spelaion_config::ConnectionId {
                source: spelaion_config::Source::User,
                path: "local.toml".into(),
            },
            name: "local".into(),
            engine: Engine::Sqlserver,
            external_engine: None,
            env: None,
            kind: None,
            params: spelaion_driver_api::ConnectParams {
                host: host.into(),
                port: 1433,
                ..Default::default()
            },
            password: Password::None,
            password_renewal: None,
            tunnel: None,
            kubernetes: None,
            sqlite3: None,
            file_folder: None,
            databases: None,
            other_databases: spelaion_config::OtherDatabases::None,
            local_port: spelaion_config::LocalPort::Any,
            keepalive: None,
            statement_timeout: None,
            session: Default::default(),
            mcp: Default::default(),
            masking: Default::default(),
        }
    }

    /// A LocalDB instance has no address to reach (ADR-068): the plugin starts it and goes
    /// through its pipe at the login, so the test has no "Reach host:port" step for it.
    #[test]
    fn a_localdb_instance_is_tested_at_its_login_without_an_address() {
        let local = Plan::of_connection(&sqlserver("(localdb)\\MSSQLLocalDB"), TestScope::Full);
        assert_eq!(local.target, None);
        assert!(
            !local
                .steps
                .iter()
                .any(|s| matches!(s, StepKind::Target { .. }))
        );
        assert!(local.database.is_some());
        let server = Plan::of_connection(&sqlserver("db.internal"), TestScope::Full);
        assert!(server.target.is_some());
    }

    #[test]
    fn known_secrets_are_replaced_everywhere() {
        assert_eq!(
            redact(&["hunter22"], "auth failed for hunter22 (hunter22)"),
            "auth failed for *** (***)"
        );
        // The longer one first: one inside another is not left half visible.
        assert_eq!(redact(&["abcd", "abcdefgh"], "x abcdefgh y"), "x *** y");
    }

    #[test]
    fn the_beginning_of_a_secret_where_an_answer_was_cut_is_replaced() {
        let secret = "correct  horse battery";
        for (text, shown) in [
            ("no: correct horse battery, bye", "no: ***, bye"),
            ("no: correct horse …", "no: *** …"),
            ("no: correct …", "no: *** …"),
            // Not cut there, or not the secret's word.
            ("no: correct horse", "no: correct horse"),
            ("no: incorrect …", "no: incorrect …"),
        ] {
            assert_eq!(redact(&[secret], text), shown);
        }
    }

    /// SDB-817: the answer has no marks nor control characters, and the secret may.
    #[test]
    fn a_secret_with_characters_that_an_answer_has_not_is_replaced() {
        for secret in ["hun\u{200e}ter22", "\u{202a}hunter22\u{202c}", "hunter22\t"] {
            let said = spelaion_ssh::readable_answer(&format!("no: {secret}, bye"));
            let shown = redact(&[secret], &said);
            assert!(!shown.contains("hunter22"), "{secret:?}: {shown}");
            // Where nothing was taken out it is still found.
            assert!(!redact(&[secret], &format!("no: {secret}")).contains("ter22"));
        }
        let said = spelaion_ssh::readable_answer("no: hunter\u{1}22, bye");
        assert_eq!(redact(&["hunter\u{1}22"], &said), "no: ***, bye");
    }

    /// Answers every question with one character.
    struct PicksOne;

    #[async_trait]
    impl Interaction for PicksOne {
        async fn confirm_unknown_host(&self, _host: &HostInfo) -> bool {
            false
        }

        async fn ask_secret(&self, _request: &SecretRequest) -> Option<Secret> {
            Some(Secret::new("1".to_string()))
        }
    }

    /// ADR-120: only what the server lets be seen as it is typed, never a password.
    #[tokio::test]
    async fn the_option_of_a_servers_menu_is_no_secret() {
        let challenge = |echo| SecretRequest::Challenge {
            hop: 0,
            host: "bastion".into(),
            instructions: String::new(),
            prompt: "Option (1-3): ".into(),
            echo,
        };
        let password = SecretRequest::Password {
            hop: 0,
            user: "bob".into(),
            host: "bastion".into(),
        };
        for (request, shown) in [
            (challenge(true), "hop 1 failed"),
            (challenge(false), "hop *** failed"),
            (password, "hop *** failed"),
        ] {
            let redactor = Arc::new(Redactor::new());
            let recording = Recording {
                inner: Arc::new(PicksOne),
                redactor: redactor.clone(),
            };
            recording.ask_secret(&request).await.unwrap();
            assert_eq!(redactor.redact("hop 1 failed"), shown, "{request:?}");
        }
    }

    /// `user:password` as HTTP sends it, and not only after `Basic`.
    #[test]
    fn a_known_login_is_replaced_in_base64_too() {
        let mut resolved = sqlserver("db.internal");
        resolved.params.user = "reader".into();
        resolved.password = Password::Value(Secret::new("from-the-file"));
        let typed = Secret::new("typed>>??1");
        let redactor = crate::open_secrets::of_opening(&resolved, Some(&typed));
        for sent in [
            // reader:from-the-file, with and without its padding.
            "cmVhZGVyOmZyb20tdGhlLWZpbGU=",
            "cmVhZGVyOmZyb20tdGhlLWZpbGU",
            // reader:typed>>??1, in both alphabets.
            "cmVhZGVyOnR5cGVkPj4/PzE=",
            "cmVhZGVyOnR5cGVkPj4_PzE",
        ] {
            assert_eq!(
                redactor.redact(&format!("403 bad {sent}, bye")),
                "403 bad ***, bye"
            );
        }
        // With something before it, after it or both, wherever it starts (SDB-817).
        for (before, after) in [
            ("", "\n"),
            ("x", ""),
            ("xy", ";z"),
            ("xyz", "\n"),
            ("id 7 ", ""),
        ] {
            for login in ["reader:from-the-file", "reader:typed>>??1"] {
                let longer = format!("{before}{login}{after}");
                for sent in [STANDARD.encode(&longer), URL_SAFE.encode(&longer)] {
                    assert_eq!(
                        redactor.redact(&format!("403 got={sent}, bye")),
                        "403 got=***, bye",
                        "{longer:?}"
                    );
                }
            }
        }
        // And by whoever learns from this one.
        let other = Redactor::new();
        other.learn(&redactor);
        let longer = STANDARD.encode("x reader:from-the-file");
        assert_eq!(other.redact(&longer), REDACTED);
        // Another one is not guessed.
        let other = "403 bad cmVhZGVyOnNvbWV0aGluZw==, bye";
        assert_eq!(redactor.redact(other), other);
    }

    /// What is beside a login in base64 may be no part of it: nothing of it that is a secret is
    /// left in halves (SDB-819).
    #[test]
    fn what_is_beside_an_encoded_login_is_hidden_too() {
        let redactor = Redactor::new();
        redactor.add_login("reader", "from-the-file");
        redactor.add("my!pass");
        redactor.add("a!b");
        let sent = "cmVhZGVyOmZyb20tdGhlLWZpbGU";
        for (text, shown) in [
            // The value of a name that the app does not know.
            (format!("at {sent}/token=abc, bye"), "at ***token=***, bye"),
            (format!("at {sent}/api_key: abc"), "at ***api_key: ***"),
            (
                format!("at {sent}/Bearer abcdefghij, bye"),
                "at ***Bearer ***, bye",
            ),
            // A secret that it knows, before and after.
            (format!("at my!pass/{sent}, bye"), "at ***, bye"),
            (format!("at {sent}/my!pass, bye"), "at ***, bye"),
            (format!("at a!b/{sent}, bye"), "at ***, bye"),
            (format!("{sent}/my!pass/{sent}="), "******"),
            // What is no secret stays, when it is no base64.
            (format!("at {sent}==, host=db"), "at ***, host=db"),
            // An address stays one, and what follows the login in it is hidden (SDB-825).
            (
                format!("at https://{sent}:key@host/x"),
                "at https://***@host/x",
            ),
            (format!("at https://{sent}==@host"), "at https://***@host"),
            (format!("at https://{sent}/x"), "at https://***"),
        ] {
            assert_eq!(redactor.redact(&text), shown, "{text}");
        }
    }

    /// A value that ends with the name of another secret hides only itself: that one's value is
    /// hidden too, as Python writes an Azure token (SDB-819).
    #[test]
    fn a_name_at_the_end_of_a_hidden_value_still_hides_its_own() {
        for (text, shown) in [
            (
                "invalid token: access_token: eyJabc",
                "invalid token: *** ***",
            ),
            (
                "token=AccessToken(token='eyJabc', expires_on=1)",
                "token=***'***', expires_on=1)",
            ),
            (
                "invalid password: password = hunter2",
                "invalid password: *** = ***",
            ),
        ] {
            assert_eq!(redact(&[], text), shown);
        }
    }

    /// An engine's error may be as long as a statement. Each of these took minutes (SDB-819).
    #[test]
    fn a_very_long_answer_is_read_at_once() {
        let started = Instant::now();
        for (piece, shown) in [
            ("pass:", "pass:***".to_string()),
            ("basic x ", "basic x ".repeat(125_000)),
            // Addresses with nothing between them, and one with a great many fields (SDB-826).
            ("a://b", "a://b".repeat(200_000)),
            ("a://b:c@", "a://***@".repeat(125_000)),
            (":\\", ":\\".repeat(500_000)),
        ] {
            let text = piece.repeat(1_000_000 / piece.len());
            assert!(redact(&[], &text) == shown, "{piece}");
        }
        // Many logins in base64, beside as many secrets that are known (SDB-825).
        let redactor = Redactor::new();
        redactor.add_login("reader", "from-the-file");
        redactor.add("my!pass");
        let piece = "my!pass/cmVhZGVyOmZyb20tdGhlLWZpbGU= ";
        let count = 1_000_000 / piece.len();
        assert!(redactor.redact(&piece.repeat(count)) == "*** ".repeat(count));
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{:?}",
            started.elapsed()
        );
    }

    /// What a server says about the credentials in a sentence is not their value.
    #[test]
    fn a_sentence_about_the_credentials_stays() {
        for text in [
            "invalid credentials: user not found",
            "Bad Credentials: account locked",
            // How an error goes on, whatever follows (SDB-817).
            "invalid credentials: error code: 401",
            "Invalid credentials: Access denied: user bob",
            "getting credentials: exec: executable aws not found",
            "invalid credentials: expired",
            "get credentials: operation error STS: AssumeRole",
            "bad credentials: token has expired: yesterday",
        ] {
            assert_eq!(redact(&[], text), text);
        }
        for (text, shown) in [
            ("credentials: user not found", "credentials: *** not found"),
            ("invalid credentials: hunter", "invalid credentials: ***"),
            // A list of fields is not a sentence.
            (
                "proxy credentials: hunter host: db.internal",
                "proxy credentials: *** host: db.internal",
            ),
            (
                "proxy credentials: hunter host=db.internal",
                "proxy credentials: *** host=db.internal",
            ),
            (
                "proxy credentials: hunter host : db.internal",
                "proxy credentials: *** host : db.internal",
            ),
            (
                "proxy credentials: hunter server address: 10.0.0.1",
                "proxy credentials: *** server address: 10.0.0.1",
            ),
            (
                "proxy credentials: hunter server address : 10.0.0.1",
                "proxy credentials: *** server address : 10.0.0.1",
            ),
            (
                "bad credentials: Hunter2 for bob",
                "bad credentials: *** for bob",
            ),
            (
                "bad credentials=user for bob",
                "bad credentials=*** for bob",
            ),
            (
                "bad credentials: 'user' for bob",
                "bad credentials: '***' for bob",
            ),
            (
                "bad password: user not found",
                "bad password: *** not found",
            ),
        ] {
            assert_eq!(redact(&[], text), shown);
        }
        // One it knows goes, sentence or not.
        assert_eq!(
            redact(&["hunter"], "bad credentials: hunter for bob"),
            "bad credentials: *** for bob"
        );
    }

    /// Whoever prints it, now that it lives as long as a session, learns how many it knows.
    #[test]
    fn a_redactors_debug_has_no_secret() {
        let redactor = Redactor::new();
        redactor.add("hunter22");
        let debug = format!("{redactor:?}");
        assert!(!debug.contains("hunter22"), "{debug}");
        assert!(debug.contains("Redactor"), "{debug}");
    }

    #[test]
    fn short_secrets_only_as_whole_words() {
        assert_eq!(redact(&["ab"], "ab table ab."), "*** table ***.");
        assert_eq!(redact(&["x"], "x"), "***");
    }

    #[test]
    fn url_credentials_are_removed() {
        assert_eq!(
            redact(&[], "proxy http://bob:s3cr3t@proxy.corp:3128/ said no"),
            "proxy http://***@proxy.corp:3128/ said no"
        );
        assert_eq!(
            redact(&[], "postgres://u:p@db/x and https://example.com/a@b"),
            "postgres://***@db/x and https://example.com/a@b"
        );
    }

    /// Two addresses with nothing between them but a comma: the `//` of the second was read as
    /// the end of the first, and its password was shown (SDB-826).
    #[test]
    fn every_address_of_a_list_loses_its_credentials() {
        for (text, shown) in [
            (
                "no node of http://es1:9200,http://user:pw@es2:9200 answers",
                "no node of http://es1:9200,http://***@es2:9200 answers",
            ),
            ("http://es1;http://user:pw@es2", "http://es1;http://***@es2"),
            ("http://es1|http://user:pw@es2", "http://es1|http://***@es2"),
            (
                "http://a:b@es1,http://user:pw@es2,http://c:d@es3/x",
                "http://***@es1,http://***@es2,http://***@es3/x",
            ),
            (
                "jdbc:https://user:pw@db,http://es1",
                "jdbc:https://***@db,http://es1",
            ),
            // With none, or with an `@` after the host, they stay.
            (
                "http://es1:9200,http://es2:9200/a@b",
                "http://es1:9200,http://es2:9200/a@b",
            ),
        ] {
            assert_eq!(redact(&[], text), shown, "{text}");
        }
    }

    /// JSON may write each `/` as `\/`, and once more when it is inside another (SDB-826).
    #[test]
    fn an_address_with_its_slashes_escaped_loses_its_credentials() {
        for (text, shown) in [
            (
                r#"{"url":"https:\/\/user:pw@host\/x"}"#,
                r#"{"url":"https:\/\/***@host\/x"}"#,
            ),
            (
                r#""{\"url\":\"https:\\/\\/user:pw@host\\/x\"}""#,
                r#""{\"url\":\"https:\\/\\/***@host\\/x\"}""#,
            ),
            (
                r"https:\/\/es1,https:\/\/user:pw@es2",
                r"https:\/\/es1,https:\/\/***@es2",
            ),
            (r"https:\/\/es1\/a@b", r"https:\/\/es1\/a@b"),
        ] {
            assert_eq!(redact(&[], text), shown, "{text}");
        }
        // Beside a login that is known, in base64, as in an address that is not escaped.
        let redactor = Redactor::new();
        redactor.add_login("reader", "from-the-file");
        assert_eq!(
            redactor.redact(r"at https:\/\/cmVhZGVyOmZyb20tdGhlLWZpbGU:key@host\/x"),
            r"at https:\/\/***@host\/x"
        );
    }

    /// The fields after an address are no user and password of it: an `@` in the value of one
    /// left the rest of that value in sight (SDB-826).
    #[test]
    fn a_secret_among_the_fields_after_an_address_is_hidden_whole() {
        for (text, shown) in [
            ("url=https://b;password=p@ss;x=1", "url=https://***;x=1"),
            (
                "a=https://a;b=https://b;password=p@ss;x=1",
                "a=https://a;b=https://***;x=1",
            ),
            ("https://b,token:p@s/s?t, bye", "https://***, bye"),
            ("https://b;password=p@s|http://c:d@e", "https://***"),
            // And in the credentials of an address that is itself such a value.
            ("token=https://u:a;b@host/x, bye", "token=***, bye"),
            // A user of that name is a user: the host stays.
            ("https://x-access-token:pw@host/x", "https://***@host/x"),
        ] {
            assert_eq!(redact(&[], text), shown, "{text}");
        }
    }

    #[test]
    fn credential_shaped_values_are_removed() {
        assert_eq!(
            redact(&[], "PGPASSWORD=abc123 psql; token: zz9, api_key='k-1' ok"),
            "PGPASSWORD=*** psql; token: ***, api_key='***' ok"
        );
        assert_eq!(
            redact(&[], r#"{"password": "p w", "user": "me"}"#),
            r#"{"password": "***", "user": "me"}"#
        );
        assert_eq!(
            redact(
                &[],
                "Proxy-Authorization: Basic cHJveHl1c2VyOnByb3h5LXBhc3M="
            ),
            "Proxy-Authorization: Basic ***"
        );
        // Ordinary words are left alone.
        let plain = "password authentication failed for user \"x\" (tried: key, password)";
        assert_eq!(redact(&[], plain), plain);
    }

    /// What MySQL says of a refused login: whether a password was sent, never which.
    #[test]
    fn whether_a_password_was_sent_is_no_secret() {
        for text in ["YES", "NO"]
            .map(|sent| format!("Access denied for user 'app'@'10.0.0.1' (using password: {sent})"))
        {
            assert_eq!(redact(&["hunter2"], &text), text);
        }
        assert_eq!(redact(&[], "using password: YES"), "using password: ***");
        assert_eq!(
            redact(&[], "(using password: YES1)"),
            "(using password: ***)"
        );
        assert_eq!(
            redact(&["YES"], "(using password: YES)"),
            "(using password: ***)"
        );
    }

    #[test]
    fn hints_and_labels_pass_redaction_unchanged() {
        let kinds = [
            FailureKind::Config,
            FailureKind::PasswordRequired,
            FailureKind::KeychainEmpty,
            FailureKind::Cancelled,
            FailureKind::ProxyAuth,
            FailureKind::SshAuth,
            FailureKind::HostUnreachable,
            FailureKind::HostKeyChanged,
            FailureKind::HostKeyRejected,
            FailureKind::DbAuth,
            FailureKind::DbNotFound,
            FailureKind::Tls,
            FailureKind::Timeout,
            FailureKind::Kubernetes,
            FailureKind::Other,
        ];
        let redactor = Redactor::new();
        for kind in kinds {
            assert_eq!(redactor.redact(kind.hint()), kind.hint());
            assert_eq!(redactor.redact(kind.label()), kind.label());
        }
    }

    #[test]
    fn hints_never_offer_to_accept_a_changed_key() {
        let hint = FailureKind::HostKeyChanged.hint().to_lowercase();
        assert!(hint.contains("known_hosts"), "{hint}");
        for word in ["accept", "trust it", "continue anyway", "click"] {
            assert!(!hint.contains(word), "{word}: {hint}");
        }
    }

    #[test]
    fn database_errors_are_classified_by_code() {
        let db = |code: &str, detail: Option<&str>| DriverError::Database {
            code: Some(code.into()),
            message: "m".into(),
            detail: detail.map(str::to_string),
            hint: None,
            position: None,
        };
        assert_eq!(classify_driver(&db("28P01", None)), FailureKind::DbAuth);
        assert_eq!(classify_driver(&db("3D000", None)), FailureKind::DbNotFound);
        assert_eq!(
            classify_driver(&db("42000", Some("MySQL error 1049"))),
            FailureKind::DbNotFound
        );
        assert_eq!(
            classify_driver(&db("28000", Some("MySQL error 1045"))),
            FailureKind::DbAuth
        );
        assert_eq!(classify_driver(&db("18456", None)), FailureKind::DbAuth);
        assert_eq!(classify_driver(&db("4060", None)), FailureKind::DbNotFound);
        assert_eq!(
            classify_driver(&DriverError::Connection(
                "error performing TLS handshake: invalid peer certificate: UnknownIssuer".into()
            )),
            FailureKind::Tls
        );
        assert_eq!(
            classify_driver(&DriverError::Connection("no response in 15 s".into())),
            FailureKind::Timeout
        );
    }

    #[test]
    fn ssh_errors_are_classified() {
        let host = || "h".to_string();
        assert_eq!(
            classify_ssh(&SshError::Auth {
                hop: 1,
                host: host(),
                user: "u".into(),
                tried: vec![]
            }),
            FailureKind::SshAuth
        );
        assert_eq!(
            classify_ssh(&SshError::HostKeyChanged {
                hop: 0,
                host: host(),
                file: "k".into(),
                line: 1
            }),
            FailureKind::HostKeyChanged
        );
        assert_eq!(
            classify_ssh(&SshError::Proxy {
                proxy: host(),
                message: "m".into(),
                failure: ProxyFailure::Rejected
            }),
            FailureKind::ProxyAuth
        );
        assert_eq!(
            classify_ssh(&SshError::Timeout {
                hop: 0,
                host: host(),
                after: Duration::from_secs(1),
                command: false
            }),
            FailureKind::Timeout
        );
    }
}
