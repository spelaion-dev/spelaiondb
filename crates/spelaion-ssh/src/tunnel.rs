//! Opening the tunnel, local port forwarding and lifecycle.

use std::net::{Ipv6Addr, SocketAddr};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, DisconnectReason, Handle};
use russh::keys::{Algorithm, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, ChannelWriteHalf, Sig};
use russh::{Preferred, cipher, kex, mac};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::process::Child;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinHandle;

use crate::auth::authenticate;
use crate::hostkeys::{self, KnownHosts};
use crate::process_tree::{Console, ProcessTree};
use crate::ssm::SsmSession;
use crate::target::{Failures, ForwardFailures, Openings, readable_answer};
use crate::{
    Direction, HopAlgorithms, HopSpec, HostInfo, Interaction, LocalPort, PacketMac, ProxySpec,
    SecretRequest, SshError, SsmSpec, Target, TunnelEvent, TunnelSpec, TunnelStage,
};
use spelaion_driver_api::Secret;

/// How many questions a hop's handshake is waiting on a person to answer. The hop's connect
/// timeout only counts the time when there are none (ADR-007): comparing a fingerprint takes
/// as long as it takes, the network does not.
#[derive(Clone)]
struct Asking(Arc<watch::Sender<usize>>);

impl Asking {
    fn new() -> Self {
        Self(Arc::new(watch::Sender::new(0)))
    }

    /// Marks a question as open until the guard is dropped (answered, or the handshake given
    /// up).
    fn open(&self) -> AskingGuard {
        self.0.send_modify(|n| *n += 1);
        AskingGuard(self.0.clone())
    }
}

struct AskingGuard(Arc<watch::Sender<usize>>);

impl Drop for AskingGuard {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n = n.saturating_sub(1));
    }
}

/// The person, as a hop's handshake sees them: the same questions, with the time spent
/// answering kept out of the connect timeout.
struct Timed {
    inner: Arc<dyn Interaction>,
    asking: Asking,
}

#[async_trait::async_trait]
impl Interaction for Timed {
    async fn confirm_unknown_host(&self, host: &HostInfo) -> bool {
        let _open = self.asking.open();
        self.inner.confirm_unknown_host(host).await
    }

    async fn ask_secret(&self, request: &SecretRequest) -> Option<Secret> {
        let _open = self.asking.open();
        self.inner.ask_secret(request).await
    }

    async fn ask_key_passphrase(
        &self,
        request: &SecretRequest,
    ) -> Option<crate::KeyPassphraseAnswer> {
        let _open = self.asking.open();
        self.inner.ask_key_passphrase(request).await
    }

    fn passphrases_kept(&self) -> bool {
        self.inner.passphrases_kept()
    }

    async fn remembered_passphrase(&self, key: &std::path::Path) -> Option<Secret> {
        self.inner.remembered_passphrase(key).await
    }

    async fn remember_passphrase(&self, key: &std::path::Path, passphrase: &Secret) {
        self.inner.remember_passphrase(key, passphrase).await;
    }

    async fn forget_passphrase(&self, key: &std::path::Path) {
        self.inner.forget_passphrase(key).await;
    }
}

/// Runs `work` with at most `limit` of the time no person is being asked anything; `None` if
/// that time ran out first.
async fn within_network_time<T>(
    limit: Duration,
    asking: &Asking,
    work: impl std::future::Future<Output = T>,
) -> Option<T> {
    let mut remaining = limit;
    let mut questions = asking.0.subscribe();
    tokio::pin!(work);
    loop {
        if *questions.borrow_and_update() > 0 {
            // The clock is stopped while the person answers. `asking` holds a sender, so
            // `changed` only ends when the count changes.
            tokio::select! {
                done = &mut work => return Some(done),
                _ = questions.changed() => continue,
            }
        }
        let started = tokio::time::Instant::now();
        tokio::select! {
            done = &mut work => return Some(done),
            () = tokio::time::sleep(remaining) => return None,
            _ = questions.changed() => {
                remaining = remaining.saturating_sub(started.elapsed());
            }
        }
    }
}

/// A command running on a tunnel's last hop ([`Tunnel::exec`]).
pub struct RemoteExec {
    pub stdin: std::pin::Pin<Box<dyn tokio::io::AsyncWrite + Send>>,
    /// Its output and its errors, merged.
    pub stdout: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
    pub control: RemoteSignals,
}

/// Signals for a [`RemoteExec`].
#[derive(Clone)]
pub struct RemoteSignals(Arc<ChannelWriteHalf<client::Msg>>);

impl RemoteSignals {
    /// SIGINT, as Ctrl+C would send. Servers may ignore it (OpenSSH honours it).
    pub async fn interrupt(&self) -> Result<(), SshError> {
        self.0
            .signal(Sig::INT)
            .await
            .map_err(|e| SshError::Other(format!("could not interrupt the command: {e}")))
    }
}

/// Where a tunnel is in its life. It only moves forward: opening, then up, then down or
/// closed; nothing ever reopens it on its own (ADR-007): the UI decides whether to reconnect.
/// Every change goes through [`TunnelState::open`], [`TunnelState::lose`] and
/// [`TunnelState::close`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelState {
    /// Its hops (for Kubernetes, its first forward) are still opening: nothing goes through
    /// it yet.
    Opening,
    /// It carries connections.
    Up,
    /// It was lost: a hop, a session or a forward ended on its own. The first reason is kept.
    Down { reason: String },
    /// It was closed on purpose.
    Closed,
}

impl TunnelState {
    /// Opening → up. False if it is not opening any more: it was lost or closed meanwhile.
    pub fn open(&mut self) -> bool {
        match self {
            TunnelState::Opening => {
                *self = TunnelState::Up;
                true
            }
            TunnelState::Up | TunnelState::Down { .. } | TunnelState::Closed => false,
        }
    }

    /// Opening or up → down, with `reason`. The first reason wins: a tunnel already down or
    /// closed stays as it is. Whether it changed.
    pub fn lose(&mut self, reason: String) -> bool {
        match self {
            TunnelState::Opening | TunnelState::Up => {
                *self = TunnelState::Down { reason };
                true
            }
            TunnelState::Down { .. } | TunnelState::Closed => false,
        }
    }

    /// Opening or up → closed. A tunnel already down keeps the reason it went down. Whether
    /// it changed.
    pub fn close(&mut self) -> bool {
        match self {
            TunnelState::Opening | TunnelState::Up => {
                *self = TunnelState::Closed;
                true
            }
            TunnelState::Down { .. } | TunnelState::Closed => false,
        }
    }
}

/// What took a tunnel down, kept as an error for an opening it ends.
#[derive(Debug, Clone)]
enum Loss {
    /// A hop's session ended.
    Hop {
        hop: usize,
        host: String,
        detail: String,
    },
    /// An AWS SSM session ended (to the first hop, or to a target, ADR-050).
    Ssm(String),
}

impl Loss {
    /// The reason a tunnel down for it shows.
    fn reason(&self) -> String {
        match self {
            Loss::Hop { hop, host, detail } => format!("hop {} ({host}): {detail}", hop + 1),
            Loss::Ssm(reason) => format!("the AWS SSM session ended: {reason}"),
        }
    }

    /// Whether it comes before `hop` in the chain: an earlier hop, or the AWS SSM session that
    /// leads to the first one.
    fn before(&self, hop: usize) -> bool {
        match self {
            Loss::Hop { hop: lost, .. } => *lost < hop,
            Loss::Ssm(_) => true,
        }
    }

    fn into_error(self) -> SshError {
        match self {
            Loss::Hop { hop, host, detail } => SshError::Hop {
                hop,
                host,
                message: detail,
            },
            Loss::Ssm(reason) => SshError::Ssm {
                message: format!("the session ended: {reason}"),
                failure: crate::SsmFailure::Exited,
            },
        }
    }
}

/// A tunnel's state, shared with the handlers that notice it was lost.
#[derive(Clone)]
struct Lifecycle {
    state: Arc<watch::Sender<TunnelState>>,
    /// What took it down: set in the same change that makes it [`TunnelState::Down`].
    loss: Arc<Mutex<Option<Loss>>>,
}

impl Lifecycle {
    fn new() -> Self {
        Self {
            state: Arc::new(watch::Sender::new(TunnelState::Opening)),
            loss: Arc::new(Mutex::new(None)),
        }
    }

    /// Opening → up; false if it was lost (or closed) while it opened.
    fn opened(&self) -> bool {
        self.state.send_if_modified(TunnelState::open)
    }

    /// Down for `loss`, unless it already is down or closed (the first reason wins).
    fn lose(&self, loss: Loss) {
        self.state.send_if_modified(|state| {
            let changed = state.lose(loss.reason());
            if changed {
                *self.loss.lock().expect("lock poisoned") = Some(loss);
            }
            changed
        });
    }

    fn close(&self) {
        self.state.send_if_modified(TunnelState::close);
    }

    fn loss(&self) -> Option<Loss> {
        self.loss.lock().expect("lock poisoned").clone()
    }

    /// The loss of a part of the chain before `hop`, if one was lost.
    fn lost_before(&self, hop: usize) -> Option<Loss> {
        self.loss().filter(|loss| loss.before(hop))
    }

    /// Waits until a part of the chain before `hop` is lost; never ends otherwise.
    async fn wait_lost_before(&self, hop: usize) -> Loss {
        let mut state = self.state.subscribe();
        loop {
            if let Some(loss) = self.lost_before(hop) {
                return loss;
            }
            if state.changed().await.is_err() {
                return std::future::pending().await;
            }
        }
    }

    /// Opens `hop` with `work`, unless a part of the chain before it is lost first: then the
    /// opening fails at once with that part's reason, whatever `hop` was waiting for (a person
    /// may take minutes to answer). An error of `hop` that the loss caused gives way to the
    /// loss too, except a changed host key, which is never hidden.
    async fn unless_lost<T>(
        &self,
        hop: usize,
        work: impl std::future::Future<Output = Result<T, SshError>>,
    ) -> Result<T, SshError> {
        let done = tokio::select! {
            // The hop's own result first when both are ready: what follows sorts it out.
            biased;
            done = work => done,
            loss = self.wait_lost_before(hop) => return Err(loss.into_error()),
        };
        match done {
            Ok(value) => Ok(value),
            Err(changed @ SshError::HostKeyChanged { .. }) => Err(changed),
            Err(error) => Err(self.lost_before(hop).map_or(error, Loss::into_error)),
        }
    }

    /// Why nothing can go through the tunnel, if it cannot.
    fn usable(&self) -> Result<(), SshError> {
        match &*self.state.borrow() {
            TunnelState::Up => Ok(()),
            TunnelState::Down { reason } => {
                Err(SshError::Other(format!("the tunnel is down: {reason}")))
            }
            TunnelState::Closed => Err(SshError::Other("the tunnel is closed".into())),
            TunnelState::Opening => Err(SshError::Other("the tunnel is still opening".into())),
        }
    }
}

/// Session handler for a hop: verifies the server key, keeps what the key exchange agreed and
/// reports if it goes down.
pub(crate) struct HopHandler {
    hop: usize,
    host: String,
    port: u16,
    known: Arc<KnownHosts>,
    ui: Arc<dyn Interaction>,
    outcome: Arc<Mutex<Option<crate::SshError>>>,
    lifecycle: Lifecycle,
    /// The algorithms of its latest key exchange (SDB-564).
    agreed: Arc<Mutex<Option<HopAlgorithms>>>,
    /// The channels being opened on it, told what the server says of one it does not open.
    openings: Openings,
}

impl client::Handler for HopHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // A part of the chain before this hop lost while the person compares the fingerprint
        // gives the question up (its dialog closes): the opening has failed, and the key is
        // not accepted. The check itself does not change.
        tokio::select! {
            trusted = hostkeys::verify(
                &self.known,
                &self.ui,
                self.hop,
                &self.host,
                self.port,
                key,
                &self.outcome,
            ) => Ok(trusted),
            _ = self.lifecycle.wait_lost_before(self.hop) => Ok(false),
        }
    }

    /// Keeps the names the key exchange agreed, for the connection test (SDB-564). The shared
    /// secret is never read: it is key material.
    async fn kex_done(
        &mut self,
        _shared_secret: Option<&[u8]>,
        names: &russh::Names,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        *self.agreed.lock().expect("lock poisoned") = Some(agreed(names));
        Ok(())
    }

    /// Keeps the server's own words for a channel it did not open (SDB-800).
    async fn channel_open_failure(
        &mut self,
        _channel: russh::ChannelId,
        _reason: ChannelOpenFailure,
        description: &str,
        _language: &str,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        self.openings.refused(description);
        Ok(())
    }

    async fn disconnected(
        &mut self,
        reason: DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        let detail = match &reason {
            DisconnectReason::ReceivedDisconnect(info) => {
                // Its words as it wrote them: `{:?}` escapes a quote, and a secret with one would
                // no longer be recognised by who hides it (SDB-810).
                let words = readable_answer(&info.message);
                let reason = &info.reason_code;
                if words.is_empty() {
                    format!("the server closed the session ({reason:?})")
                } else {
                    format!("the server closed the session ({reason:?}): {words}")
                }
            }
            DisconnectReason::Error(e) => e.to_string(),
        };
        self.lifecycle.lose(Loss::Hop {
            hop: self.hop,
            host: self.host.clone(),
            detail,
        });
        match reason {
            DisconnectReason::ReceivedDisconnect(_) => Ok(()),
            DisconnectReason::Error(e) => Err(e),
        }
    }
}

impl Drop for HopHandler {
    /// The hop's session task owns its handler: dropped, the session has ended, however it
    /// ended. russh does not always call `disconnected` (a connection reset makes it give up
    /// before), so this is the one notice that never fails. A reason already given wins, and a
    /// tunnel closed on purpose stays closed.
    fn drop(&mut self) {
        self.lifecycle.lose(Loss::Hop {
            hop: self.hop,
            host: self.host.clone(),
            detail: "the connection ended".into(),
        });
    }
}

/// How a tunnel reaches its targets.
enum Shape {
    /// A chain of SSH sessions; forwards go through the last one.
    Hops {
        earlier: Vec<Arc<Handle<HopHandler>>>,
        last: LastHop,
    },
    /// The proxy alone (ADR-027), its password already asked if it needed one.
    Proxy(Arc<ProxySpec>, Duration),
    /// AWS SSM alone, one session per target (ADR-050).
    Ssm(Arc<SsmSpec>, Duration),
}

/// The session forwards go through, and the channels being opened on it.
#[derive(Clone)]
struct LastHop {
    session: Arc<Handle<HopHandler>>,
    openings: Openings,
}

impl LastHop {
    /// Opens a channel to `target`. A server that does not open it is told by its answer; a
    /// session that ended meanwhile, by what `lifecycle` says took it down.
    async fn reach(
        &self,
        target: &Target,
        local_port: u16,
        lifecycle: &Lifecycle,
    ) -> Result<Channel<client::Msg>, SshError> {
        let opening = self.openings.start(Some(target.clone()));
        let opened = self
            .session
            .channel_open_direct_tcpip(
                target.host.clone(),
                target.port.into(),
                "127.0.0.1",
                local_port.into(),
            )
            .await;
        let message = match opened {
            Ok(channel) => return Ok(channel),
            Err(russh::Error::ChannelOpenFailure(reason)) => opening.answer(&reason).await,
            Err(e) => match lifecycle.loss() {
                Some(loss) => return Err(loss.into_error()),
                None => e.to_string(),
            },
        };
        Err(SshError::Target {
            host: target.host.clone(),
            port: target.port,
            message,
            timed_out: false,
        })
    }
}

/// A session of AWS SSM and where it leads. What the plugin says when it does not get there is
/// told to `failures`.
struct SsmForward {
    target: Target,
    session: SsmSession,
    failures: Failures,
}

/// A local port and the target it leads to.
struct Forward {
    target: Target,
    addr: SocketAddr,
    task: JoinHandle<()>,
    failures: Failures,
}

/// An open chain of SSH sessions. Forwards to one or more targets are requested on it
/// ([`Tunnel::forward`]) and share the same sessions. Dropping it closes everything.
pub struct Tunnel {
    lifecycle: Lifecycle,
    shape: Shape,
    /// The AWS SSM sessions it started (to the first hop, or to each target), and where each
    /// leads. Stopped with the tunnel.
    ssm_sessions: Mutex<Vec<SsmForward>>,
    /// Local ports and the target each leads to. Usually one per target; a connection that
    /// asks for a fixed port may add another.
    forwards: Mutex<Vec<Forward>>,
    forward_gate: Semaphore,
    /// Address of the first forward (the one from [`Tunnel::open`]).
    primary: std::sync::OnceLock<SocketAddr>,
    /// The first hop's command, if it has one.
    child: Mutex<Option<HopProcess>>,
}

impl Tunnel {
    /// Shortcut: connects and forwards one target. [`Tunnel::local_addr`] is its local port.
    pub async fn open(
        spec: &TunnelSpec,
        target: Target,
        known_hosts: &KnownHosts,
        ui: Arc<dyn Interaction>,
    ) -> Result<Tunnel, SshError> {
        let tunnel = Self::connect(spec, known_hosts, ui).await?;
        tunnel.forward(target).await?;
        Ok(tunnel)
    }

    /// Opens the chain of sessions hop by hop, without forwarding anything yet.
    pub async fn connect(
        spec: &TunnelSpec,
        known_hosts: &KnownHosts,
        ui: Arc<dyn Interaction>,
    ) -> Result<Tunnel, SshError> {
        Self::connect_observed(spec, known_hosts, ui, &|_| {}).await
    }

    /// Like [`Tunnel::connect`], telling `observe` each part as it starts, so the connection
    /// test can say which one failed (ADR-032), and what each hop's key exchange agreed
    /// (SDB-564). An error belongs to the last part started.
    pub async fn connect_observed(
        spec: &TunnelSpec,
        known_hosts: &KnownHosts,
        ui: Arc<dyn Interaction>,
        observe: &(dyn Fn(TunnelEvent) + Send + Sync),
    ) -> Result<Tunnel, SshError> {
        let started = |stage: TunnelStage| observe(TunnelEvent::Started(stage));
        if spec.hops.is_empty() && spec.proxy.is_none() && spec.ssm.is_none() {
            return Err(SshError::Other("the tunnel has no hops".into()));
        }
        if spec.ssm.is_some() && spec.proxy.is_some() {
            return Err(SshError::Other(
                "AWS SSM and a proxy cannot both lead to the first hop".into(),
            ));
        }
        if spec.ssm.is_some() && spec.hops.first().is_some_and(|h| h.command.is_some()) {
            return Err(SshError::Other(
                "the first hop's command already is the way to it: it cannot go through AWS SSM too"
                    .into(),
            ));
        }
        if let Some(proxy) = &spec.proxy {
            crate::proxy::refuse_socks4_password(proxy)?;
        }
        if spec.hops.is_empty() && spec.ssm.is_some() {
            started(TunnelStage::Ssm);
            return Self::ssm_only(spec);
        }
        if spec.proxy.is_some() && spec.hops.first().is_some_and(|h| h.command.is_some()) {
            return Err(SshError::Other(
                "the first hop's command already is the way to it: it cannot go through a proxy too"
                    .into(),
            ));
        }
        if spec.hops.is_empty() {
            started(TunnelStage::Proxy);
            return Self::proxy_only(spec, &ui).await;
        }
        if spec.hops.iter().skip(1).any(|h| h.command.is_some()) {
            return Err(SshError::Other(
                "only the first hop can use an external command (command)".into(),
            ));
        }
        if spec.proxy.is_some() {
            started(TunnelStage::Proxy);
        }
        // Human interaction is not part of the network handshake timeout.
        let mut proxy = spec.proxy.clone();
        if let Some(proxy) = &mut proxy
            && proxy.needs_password()
            && let Some(user) = &proxy.user
        {
            proxy.password = Some(
                ui.ask_secret(&SecretRequest::ProxyPassword {
                    user: user.clone(),
                    host: proxy.host.clone(),
                })
                .await
                .ok_or(SshError::Cancelled)?,
            );
        }
        // Each hop asks its server for the key types `known_hosts` pins for it first (only the
        // hybrid one, where one is pinned: then where it is pinned comes along too).
        let hop_config = |hop_spec: &HopSpec| {
            let pinned = hostkeys::pinned(known_hosts, &hop_spec.host, hop_spec.port);
            let config = Arc::new(client::Config {
                keepalive_interval: spec.options.keepalive_interval,
                keepalive_max: usize::try_from(spec.options.keepalive_count).unwrap_or(usize::MAX),
                nodelay: true,
                preferred: preferred(&pinned.algorithms),
                ..Default::default()
            });
            (config, pinned.hybrid)
        };
        let known = Arc::new(known_hosts.clone());
        let lifecycle = Lifecycle::new();
        let mut sessions: Vec<Arc<Handle<HopHandler>>> = Vec::new();
        // The channels being opened on the latest hop.
        let mut openings = Openings::default();
        // The first hop's command, once it runs. Stopped, and waited for, if the opening fails;
        // a cancelled opening drops it, which stops it too.
        let mut child: Option<HopProcess> = None;
        // AWS SSM to the first hop (ADR-050): its session leads there from a local port.
        let mut ssm_sessions = Vec::new();
        let mut ssm_first: Option<SocketAddr> = None;
        if let (Some(ssm), Some(first)) = (&spec.ssm, spec.hops.first()) {
            started(TunnelStage::Ssm);
            let to = Target {
                host: first.host.clone(),
                port: first.port,
            };
            let lost = lifecycle.clone();
            let session = SsmSession::start(
                ssm,
                &to.host,
                to.port,
                spec.options.connect_timeout,
                // The hop's own error says that it was not reached.
                |_| {},
                move |reason| ssm_ended(&lost, reason),
            )
            .await?;
            ssm_first = Some(session.local);
            ssm_sessions.push(SsmForward {
                target: to,
                session,
                failures: Failures::new(),
            });
        }

        for (hop, hop_spec) in spec.hops.iter().enumerate() {
            // The first hop behind a proxy starts once the proxy has let us through.
            if hop > 0 || proxy.is_none() || ssm_first.is_some() {
                started(TunnelStage::Hop(hop));
            }
            let (config, hybrid_pin) = hop_config(hop_spec);
            let outcome = Arc::new(Mutex::new(None));
            let agreed = Arc::new(Mutex::new(None));
            let before = std::mem::take(&mut openings);
            // The questions of this hop's handshake (the unknown-host one) wait for the person:
            // their time is not counted against the connect timeout (ADR-007).
            let asking = Asking::new();
            let timed_ui: Arc<dyn Interaction> = Arc::new(Timed {
                inner: ui.clone(),
                asking: asking.clone(),
            });
            let handler = HopHandler {
                hop,
                host: hop_spec.host.clone(),
                port: hop_spec.port,
                known: known.clone(),
                ui: timed_ui.clone(),
                outcome: outcome.clone(),
                lifecycle: lifecycle.clone(),
                agreed: agreed.clone(),
                openings: openings.clone(),
            };
            let timeout = spec.options.connect_timeout;
            let mut command_io = None;
            if sessions.is_empty()
                && let Some(command) = &hop_spec.command
            {
                let (stream, process, stderr) = spawn_command(command, hop_spec, hop)?;
                child = Some(process);
                command_io = Some((stream, stderr));
            }
            let launched = child.as_ref();
            let handshake = async {
                match (sessions.last(), command_io) {
                    (None, Some((stream, stderr))) => {
                        match client::connect_stream(config.clone(), stream, handler).await {
                            Ok(session) => Ok(Ok(session)),
                            Err(e) => {
                                // A command that failed may have just exited: its error output
                                // is still on its way. Stop it and wait (briefly) for the rest.
                                if let Some(process) = launched {
                                    process.tree.kill();
                                }
                                let said = stderr.collect(COMMAND_STDERR_WAIT).await;
                                let mut failed = HandshakeFailed::of(&e);
                                if !said.is_empty() {
                                    failed.message =
                                        format!("{} — the command said: {said}", failed.message);
                                }
                                Ok(Err(failed))
                            }
                        }
                    }
                    (None, None) => match &proxy {
                        // The first hop through the proxy (ADR-027).
                        Some(proxy) => {
                            let stream = crate::proxy::connect(
                                proxy,
                                &hop_spec.host,
                                hop_spec.port,
                                timeout,
                                &timed_ui,
                            )
                            .await?;
                            started(TunnelStage::Hop(hop));
                            Ok(client::connect_stream(config.clone(), stream, handler)
                                .await
                                .map_err(|e| HandshakeFailed::of(&e)))
                        }
                        None => match ssm_first {
                            // Through the AWS SSM session's local end; the host key is still
                            // checked against the hop's own name (ADR-050).
                            Some(local) => Ok(client::connect(config.clone(), local, handler)
                                .await
                                .map_err(|e| HandshakeFailed::of(&e))),
                            None => Ok(client::connect(
                                config.clone(),
                                (hop_spec.host.as_str(), hop_spec.port),
                                handler,
                            )
                            .await
                            .map_err(|e| HandshakeFailed::of(&e))),
                        },
                    },
                    (Some(previous), _) => {
                        let opening = before.start(Some(Target {
                            host: hop_spec.host.clone(),
                            port: hop_spec.port,
                        }));
                        let opened = previous
                            .channel_open_direct_tcpip(
                                hop_spec.host.clone(),
                                hop_spec.port.into(),
                                "127.0.0.1",
                                0,
                            )
                            .await;
                        Ok(match opened {
                            Ok(channel) => client::connect_stream(
                                config.clone(),
                                channel.into_stream(),
                                handler,
                            )
                            .await
                            .map_err(|e| HandshakeFailed::of(&e)),
                            Err(e) => {
                                let said = match e {
                                    russh::Error::ChannelOpenFailure(reason) => {
                                        opening.answer(&reason).await
                                    }
                                    e => e.to_string(),
                                };
                                Err(HandshakeFailed::other(format!(
                                    "the previous hop could not open the channel: {said}"
                                )))
                            }
                        })
                    }
                }
            };
            let open_hop = async {
                let connected = match within_network_time(timeout, &asking, handshake).await {
                    Some(result) => result?,
                    None => {
                        return Err(SshError::Timeout {
                            hop,
                            host: hop_spec.host.clone(),
                            after: timeout,
                            command: hop_spec.command.is_some(),
                        });
                    }
                };
                let mut session = match connected {
                    Ok(session) => session,
                    Err(failed) => {
                        // The detailed reason (changed key, rejected…) is left by the handler.
                        if let Some(detailed) = outcome.lock().expect("lock poisoned").take() {
                            return Err(detailed);
                        }
                        // A pinned hybrid key the server does not have: it was asked for alone,
                        // and this is a changed key, never a way round it (SDB-639).
                        if failed.no_host_key_type
                            && let Some((file, line)) = &hybrid_pin
                        {
                            return Err(SshError::HostKeyChanged {
                                hop,
                                host: hop_spec.host.clone(),
                                file: file.clone(),
                                line: *line,
                            });
                        }
                        return Err(SshError::Connect {
                            hop,
                            host: hop_spec.host.clone(),
                            message: failed.message,
                        });
                    }
                };
                // The key exchange is done: what it agreed shows while the hop authenticates.
                if let Some(algorithms) = agreed.lock().expect("lock poisoned").clone() {
                    observe(TunnelEvent::Agreed { hop, algorithms });
                }
                authenticate(&mut session, hop, hop_spec, &ui).await?;
                Ok(session)
            };
            // Boxed: the handshake is a large future, and callers that wait on a tunnel deep in
            // their own futures overflowed the stack of a debug build.
            let session = match lifecycle.unless_lost(hop, Box::pin(open_hop)).await {
                Ok(session) => session,
                Err(error) => {
                    // A hop that failed (this one or a later one) leaves nothing running.
                    if let Some(process) = child.take() {
                        process.stop().await;
                    }
                    // A changed key the handler found is never hidden behind another reason.
                    let changed = outcome
                        .lock()
                        .expect("lock poisoned")
                        .take()
                        .filter(|e| matches!(e, SshError::HostKeyChanged { .. }));
                    return Err(changed.unwrap_or(error));
                }
            };
            sessions.push(Arc::new(session));
        }

        // A hop (or the AWS SSM session) lost after its own opening, while a later one opened.
        if !lifecycle.opened() {
            if let Some(process) = child.take() {
                process.stop().await;
            }
            return Err(lifecycle.loss().map_or_else(
                || SshError::Other("the tunnel was closed while it opened".into()),
                Loss::into_error,
            ));
        }
        let Some(last) = sessions.pop() else {
            return Err(SshError::Other("the tunnel has no hops".into()));
        };
        Ok(Tunnel::new(
            lifecycle,
            Shape::Hops {
                earlier: sessions,
                last: LastHop {
                    session: last,
                    openings,
                },
            },
            ssm_sessions,
            child,
        ))
    }

    fn new(
        lifecycle: Lifecycle,
        shape: Shape,
        ssm_sessions: Vec<SsmForward>,
        child: Option<HopProcess>,
    ) -> Tunnel {
        if let Some(process) = &child {
            // A lost hop is down for good (nothing restarts it): what its command left running,
            // such as the program the shell started, is stopped at once rather than at close.
            let tree = process.tree.clone();
            let mut state = lifecycle.state.subscribe();
            tokio::spawn(async move {
                let ended = state
                    .wait_for(|s| match s {
                        TunnelState::Down { .. } | TunnelState::Closed => true,
                        TunnelState::Opening | TunnelState::Up => false,
                    })
                    .await
                    .map(|s| s.clone());
                match ended {
                    Ok(TunnelState::Down { .. }) => tree.kill(),
                    // Closing stops it, and waits for it.
                    Ok(TunnelState::Closed | TunnelState::Opening | TunnelState::Up) | Err(_) => {}
                }
            });
        }
        Tunnel {
            lifecycle,
            shape,
            ssm_sessions: Mutex::new(ssm_sessions),
            forwards: Mutex::new(Vec::new()),
            forward_gate: Semaphore::new(1),
            primary: std::sync::OnceLock::new(),
            child: Mutex::new(child),
        }
    }

    /// A tunnel that is only a proxy: its password is asked now (once), and the proxy is
    /// checked, so a wrong address or password shows here rather than in the driver.
    async fn proxy_only(spec: &TunnelSpec, ui: &Arc<dyn Interaction>) -> Result<Tunnel, SshError> {
        let mut proxy = spec.proxy.clone().expect("a proxy-only tunnel has a proxy");
        let timeout = spec.options.connect_timeout;
        if proxy.needs_password()
            && let Some(user) = &proxy.user
        {
            proxy.password = Some(
                ui.ask_secret(&SecretRequest::ProxyPassword {
                    user: user.clone(),
                    host: proxy.host.clone(),
                })
                .await
                .ok_or(SshError::Cancelled)?,
            );
        }
        crate::proxy::check(&proxy, timeout).await?;
        Ok(Self::without_hops(Shape::Proxy(Arc::new(proxy), timeout)))
    }

    /// A tunnel with nothing left to open: up at once.
    fn without_hops(shape: Shape) -> Tunnel {
        let lifecycle = Lifecycle::new();
        lifecycle.opened();
        Tunnel::new(lifecycle, shape, Vec::new(), None)
    }

    /// A tunnel that is only AWS SSM (ADR-050): each target gets its own session when it is
    /// first forwarded or probed. The tools and the profile's values are checked now, so what
    /// is missing shows here rather than in the driver.
    fn ssm_only(spec: &TunnelSpec) -> Result<Tunnel, SshError> {
        let ssm = spec.ssm.clone().expect("an SSM-only tunnel has SSM");
        crate::ssm::find_tools(&ssm)?;
        crate::ssm::ssm_arguments(&ssm, "localhost", 1, 1)?;
        Ok(Self::without_hops(Shape::Ssm(
            Arc::new(ssm),
            spec.options.connect_timeout,
        )))
    }

    /// The local end of this SSM-only tunnel's session to `target`, starting it the first time,
    /// and where it is told that the node did not reach the target.
    async fn ssm_session(
        &self,
        ssm: &SsmSpec,
        timeout: Duration,
        target: &Target,
    ) -> Result<(SocketAddr, Failures), SshError> {
        if let Some(open) = self
            .ssm_sessions
            .lock()
            .expect("lock poisoned")
            .iter()
            .find(|open| open.target == *target)
        {
            return Ok((open.session.local, open.failures.clone()));
        }
        let lost = self.lifecycle.clone();
        let failures = Failures::new();
        let (unreached, to) = (failures.clone(), target.clone());
        let session = SsmSession::start(
            ssm,
            &target.host,
            target.port,
            timeout,
            move |message| {
                unreached.add(SshError::Target {
                    host: to.host.clone(),
                    port: to.port,
                    message,
                    timed_out: false,
                });
            },
            move |reason| ssm_ended(&lost, reason),
        )
        .await?;
        let local = session.local;
        self.ssm_sessions
            .lock()
            .expect("lock poisoned")
            .push(SsmForward {
                target: target.clone(),
                session,
                failures: failures.clone(),
            });
        Ok((local, failures))
    }

    /// Runs `command` on the last hop, in an SSH session channel of its own, for programs
    /// the client talks to through their standard input and output (SQLite on a server,
    /// ADR-018). Its standard error is merged into the output. The bastions of a chain only
    /// forward; the last hop must allow commands, or the output says it refused.
    pub async fn exec(&self, command: &str) -> Result<RemoteExec, SshError> {
        self.lifecycle.usable()?;
        let session = match &self.shape {
            Shape::Hops { last, .. } => last,
            Shape::Proxy(..) => {
                return Err(SshError::Other(
                    "a tunnel with only a proxy cannot run commands: add an SSH hop".into(),
                ));
            }
            Shape::Ssm(..) => {
                return Err(SshError::Other(
                    "a tunnel with only AWS SSM cannot run commands. Add an SSH hop.".into(),
                ));
            }
        };
        let opening = session.openings.start(None);
        let channel =
            session.session.channel_open_session().await.map_err(|e| {
                SshError::Other(format!("the last hop could not open a session: {e}"))
            })?;
        drop(opening);
        channel
            .exec(true, command)
            .await
            .map_err(|e| SshError::Other(format!("the last hop did not run the command: {e}")))?;
        let (mut read, write) = channel.split();
        let (mut output, stdout) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            while let Some(message) = read.wait().await {
                let written = match message {
                    ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                        output.write_all(&data).await
                    }
                    ChannelMsg::Failure => {
                        output
                            .write_all(
                                b"
the server refused to run a command (it may allow only port forwarding)
",
                            )
                            .await
                    }
                    ChannelMsg::Close => break,
                    _ => Ok(()),
                };
                if written.is_err() {
                    break;
                }
            }
            // The reader sees the end of the output.
            let _ = output.shutdown().await;
        });
        let write = Arc::new(write);
        Ok(RemoteExec {
            stdin: Box::pin(write.make_writer()),
            stdout: Box::pin(stdout),
            control: RemoteSignals(write),
        })
    }

    /// Checks that the tunnel reaches `target`: opens a connection to it from the last hop
    /// (or through the proxy alone) and closes it at once, within `timeout`. Nothing is sent
    /// to the target. The connection test's "reach the database" step (ADR-032).
    pub async fn probe(&self, target: &Target, timeout: Duration) -> Result<(), SshError> {
        self.lifecycle.usable()?;
        let failed = |message: String, timed_out: bool| SshError::Target {
            host: target.host.clone(),
            port: target.port,
            message,
            timed_out,
        };
        match &self.shape {
            Shape::Ssm(ssm, start) => {
                // The session itself is the check: AWS accepted it and the node forwards.
                let (local, _) = self.ssm_session(ssm, *start, target).await?;
                match tokio::time::timeout(timeout, tokio::net::TcpStream::connect(local)).await {
                    Ok(Ok(_)) => Ok(()),
                    Ok(Err(e)) => Err(failed(e.to_string(), false)),
                    Err(_) => Err(failed(format!("no answer in {}", seconds(timeout)), true)),
                }
            }
            Shape::Proxy(proxy, _) => {
                // Its password was asked when the tunnel opened.
                let ui: Arc<dyn Interaction> = Arc::new(crate::NonInteractive);
                crate::proxy::connect(proxy, &target.host, target.port, timeout, &ui).await?;
                Ok(())
            }
            Shape::Hops { last, .. } => {
                let open = last.reach(target, 0, &self.lifecycle);
                match tokio::time::timeout(timeout, open).await {
                    Ok(Ok(channel)) => {
                        let _ = channel.close().await;
                        Ok(())
                    }
                    Ok(Err(e)) => Err(e),
                    Err(_) => Err(failed(format!("no answer in {}", seconds(timeout)), true)),
                }
            }
        }
    }

    /// Local port that leads to `target` through the last session, on any free port.
    pub async fn forward(&self, target: Target) -> Result<SocketAddr, SshError> {
        self.forward_on(target, LocalPort::Any).await
    }

    /// Local port that leads to `target` through the last session, where `port` says. Reuses
    /// a forward to the same target on a port `port` accepts: several connections to the
    /// same target share the port and sessions.
    pub async fn forward_on(
        &self,
        target: Target,
        port: LocalPort,
    ) -> Result<SocketAddr, SshError> {
        // Serialize lookup and bind: two tabs opening the same fixed port must share it.
        let _permit = self
            .forward_gate
            .acquire()
            .await
            .expect("forward gate is never closed");
        self.lifecycle.usable()?;
        if let Some(addr) = self.existing(&target, port) {
            return Ok(addr);
        }
        let listener = listen(port).await?;
        let addr = listener
            .local_addr()
            .map_err(|e| SshError::Other(e.to_string()))?;
        let (route, failures) = match &self.shape {
            Shape::Ssm(ssm, timeout) => {
                let (local, failures) = self.ssm_session(ssm, *timeout, &target).await?;
                (Route::Local(local), failures)
            }
            Shape::Proxy(proxy, timeout) => {
                (Route::Proxy(proxy.clone(), *timeout), Failures::new())
            }
            Shape::Hops { last, .. } => (Route::Ssh(last.clone()), Failures::new()),
        };
        // A proxy-only HTTP profile cannot authenticate until CONNECT has a target. Check it
        // here, where its error can reach the caller, rather than losing it in the relay task.
        if let Route::Proxy(proxy, timeout) = &route {
            let ui: Arc<dyn Interaction> = Arc::new(crate::NonInteractive);
            crate::proxy::connect(proxy, &target.host, target.port, *timeout, &ui).await?;
        }
        let task = tokio::spawn(forward(
            listener,
            route,
            target.clone(),
            self.lifecycle.clone(),
            failures.clone(),
        ));
        self.forwards.lock().expect("lock poisoned").push(Forward {
            target,
            addr,
            task,
            failures,
        });
        let _ = self.primary.set(addr);
        Ok(addr)
    }

    fn existing(&self, target: &Target, port: LocalPort) -> Option<SocketAddr> {
        self.forwards
            .lock()
            .expect("lock poisoned")
            .iter()
            .find(|forward| forward.target == *target && port.accepts(forward.addr.port()))
            .map(|forward| forward.addr)
    }

    /// Why the connections made to `local`, a forward's local end, do not reach its target, from
    /// now on: the driver on it only sees them close. `None` if no forward listens there.
    pub fn failures(&self, local: SocketAddr) -> Option<ForwardFailures> {
        self.forwards
            .lock()
            .expect("lock poisoned")
            .iter()
            .find(|forward| forward.addr == local)
            .map(|forward| forward.failures.watch())
    }

    /// Local address of the first forward (the one from [`Tunnel::open`]).
    ///
    /// # Panics
    /// If no forward has been requested yet.
    pub fn local_addr(&self) -> SocketAddr {
        *self
            .primary
            .get()
            .expect("the tunnel does not forward any target yet")
    }

    /// Current state and change notifications.
    pub fn state(&self) -> watch::Receiver<TunnelState> {
        self.lifecycle.state.subscribe()
    }

    /// Closes the tunnel in an orderly way (also for whoever shares it). A tunnel already
    /// lost keeps the reason it went down.
    pub async fn close(&self) {
        self.lifecycle.close();
        self.abort_forwards();
        if let Shape::Hops { earlier, last } = &self.shape {
            for session in std::iter::once(&last.session).chain(earlier.iter().rev()) {
                let _ = session
                    .disconnect(russh::Disconnect::ByApplication, "", "es")
                    .await;
            }
        }
        // The hop's command and everything it started, waited for until they have exited.
        let child = self.child.lock().expect("lock poisoned").take();
        if let Some(process) = child {
            process.stop().await;
        }
        let mut ssm: Vec<SsmForward> = self
            .ssm_sessions
            .lock()
            .expect("lock poisoned")
            .drain(..)
            .collect();
        futures_util::future::join_all(ssm.iter_mut().map(|open| open.session.close())).await;
    }

    fn abort_forwards(&self) {
        for forward in self.forwards.lock().expect("lock poisoned").drain(..) {
            forward.task.abort();
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.abort_forwards();
        self.lifecycle.close();
        // The hop's command and what it started, without waiting (a drop cannot); sessions
        // close when their Handle is dropped.
        if let Ok(Some(process)) = self.child.get_mut() {
            process.tree.kill();
        }
    }
}

/// Opens the local end of a forward on 127.0.0.1 (never on another address).
async fn listen(port: LocalPort) -> Result<TcpListener, SshError> {
    match port {
        LocalPort::Any => TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| SshError::Other(format!("could not open a local port: {e}"))),
        LocalPort::Fixed(port) => TcpListener::bind(("127.0.0.1", port))
            .await
            .map_err(|e| SshError::Other(format!("could not use local port {port}: {e}"))),
        LocalPort::Range { min, max } => {
            for port in min..=max {
                if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
                    return Ok(listener);
                }
            }
            Err(SshError::Other(format!(
                "no free local port from {min} to {max} (the range for tunnels in your settings)"
            )))
        }
    }
}

/// How a forward reaches its target.
#[derive(Clone)]
enum Route {
    /// A `direct-tcpip` channel of the last SSH session.
    Ssh(LastHop),
    /// Through the proxy alone (ADR-027).
    Proxy(Arc<ProxySpec>, Duration),
    /// To a local port that leads there: an AWS SSM session's (ADR-050).
    Local(SocketAddr),
}

/// Accepts local connections and carries each to the target by a way of its own. One that does not
/// get there is closed, and `failures` is told why before.
async fn forward(
    listener: TcpListener,
    route: Route,
    target: Target,
    lifecycle: Lifecycle,
    failures: Failures,
) {
    let mut state = lifecycle.state.subscribe();
    let local_port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            // If the tunnel goes down or is closed, stop listening: the driver gets
            // "connection refused" immediately instead of waiting.
            _ = state.wait_for(|s| match s {
                TunnelState::Down { .. } | TunnelState::Closed => true,
                TunnelState::Opening | TunnelState::Up => false,
            }) => return,
        };
        let Ok((mut tcp, _)) = accepted else { return };
        let route = route.clone();
        let target = target.clone();
        let lifecycle = lifecycle.clone();
        let failures = failures.clone();
        tokio::spawn(async move {
            match route {
                Route::Ssh(last) => match last.reach(&target, local_port, &lifecycle).await {
                    Ok(channel) => {
                        let mut stream = channel.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                    }
                    Err(error) => failures.add(error),
                },
                Route::Local(local) => match tokio::net::TcpStream::connect(local).await {
                    Ok(mut stream) => {
                        let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                    }
                    Err(e) => failures.add(SshError::Target {
                        host: target.host,
                        port: target.port,
                        message: e.to_string(),
                        timed_out: false,
                    }),
                },
                Route::Proxy(proxy, timeout) => {
                    // The password was asked when the tunnel opened: nothing to ask here.
                    let ui: Arc<dyn Interaction> = Arc::new(crate::NonInteractive);
                    match crate::proxy::connect(&proxy, &target.host, target.port, timeout, &ui)
                        .await
                    {
                        Ok(mut stream) => {
                            let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                        }
                        Err(error) => failures.add(error),
                    }
                }
            }
        });
    }
}

/// An SSM session that ended on its own takes the tunnel down with the AWS CLI's message; it
/// is never restarted (ADR-007). While the tunnel opens, it fails the opening.
fn ssm_ended(lifecycle: &Lifecycle, reason: String) {
    lifecycle.lose(Loss::Ssm(reason));
}

/// `15 s`, or `1.5 s` for a fraction.
pub(crate) fn seconds(duration: Duration) -> String {
    let secs = duration.as_secs_f64();
    if secs.fract() == 0.0 {
        format!("{secs:.0} s")
    } else {
        format!("{secs} s")
    }
}

/// The key exchanges a hop offers (ADR-097): russh's defaults, with the ECDH curves OpenSSH's
/// client also offers in the place OpenSSH gives them (after Curve25519, before finite-field
/// Diffie-Hellman). russh has no `sntrup761x25519-sha512`, the one other OpenSSH default. The
/// last four are not exchanges: they announce extensions (`ext-info-c`) and the strict key
/// exchange that closes Terrapin (`kex-strict-c-v00@openssh.com`); russh sends only the client's.
const KEX_ORDER: &[kex::Name] = &[
    kex::MLKEM768X25519_SHA256,
    kex::CURVE25519,
    kex::CURVE25519_PRE_RFC_8731,
    kex::ECDH_SHA2_NISTP256,
    kex::ECDH_SHA2_NISTP384,
    kex::ECDH_SHA2_NISTP521,
    kex::DH_GEX_SHA256,
    kex::DH_G18_SHA512,
    kex::DH_G17_SHA512,
    kex::DH_G16_SHA512,
    kex::DH_G15_SHA512,
    kex::DH_G14_SHA256,
    kex::EXTENSION_SUPPORT_AS_CLIENT,
    kex::EXTENSION_SUPPORT_AS_SERVER,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER,
];

/// The ciphers a hop offers (ADR-097): russh's defaults, with `aes128-gcm@openssh.com`, which
/// OpenSSH's client offers and russh leaves out, beside the other AES-GCM.
const CIPHER_ORDER: &[cipher::Name] = &[
    cipher::CHACHA20_POLY1305,
    cipher::AES_256_GCM,
    cipher::AES_128_GCM,
    cipher::AES_256_CTR,
    cipher::AES_192_CTR,
    cipher::AES_128_CTR,
];

/// The MACs a hop offers (ADR-097): russh's defaults (SHA-2), then HMAC-SHA1, which OpenSSH's
/// client still offers, so an old server that has nothing newer is reached as `ssh` reaches it.
/// SHA-1 goes last: a server with any SHA-2 MAC never gets it. russh has no `umac-*`.
const MAC_ORDER: &[mac::Name] = &[
    mac::HMAC_SHA512_ETM,
    mac::HMAC_SHA256_ETM,
    mac::HMAC_SHA512,
    mac::HMAC_SHA256,
    mac::HMAC_SHA1_ETM,
    mac::HMAC_SHA1,
];

/// The names a key exchange agreed (SDB-564). A MAC is only used with a cipher that does not
/// authenticate the data itself: russh still names one both lists share, which is not used.
fn agreed(names: &russh::Names) -> HopAlgorithms {
    let direction = |cipher: &cipher::Name, mac: &mac::Name| Direction {
        cipher: cipher.as_ref().to_string(),
        mac: if authenticates_itself(cipher) {
            PacketMac::InCipher
        } else {
            PacketMac::Mac(mac.as_ref().to_string())
        },
    };
    HopAlgorithms {
        kex: names.kex.as_ref().to_string(),
        host_key: names.key.as_str().to_string(),
        to_server: direction(&names.client_cipher, &names.client_mac),
        from_server: direction(&names.server_cipher, &names.server_mac),
    }
}

/// Whether `cipher` is authenticated encryption, which needs no MAC: those of [`CIPHER_ORDER`]
/// that are (`a_hop_names_the_mac_only_where_one_is_used` holds every entry of it to this).
fn authenticates_itself(cipher: &cipher::Name) -> bool {
    [
        cipher::CHACHA20_POLY1305,
        cipher::AES_256_GCM,
        cipher::AES_128_GCM,
    ]
    .contains(cipher)
}

/// What a hop offers its server (ADR-097): the algorithms above, the host key types `known_hosts`
/// pins for it first, and russh's compression.
fn preferred(pinned: &[Algorithm]) -> Preferred {
    Preferred {
        kex: KEX_ORDER.into(),
        key: preferred_key_types(pinned, &Preferred::DEFAULT.key).into(),
        cipher: CIPHER_ORDER.into(),
        mac: MAC_ORDER.into(),
        ..Preferred::DEFAULT
    }
}

/// The host key types a hop asks its server for: russh's defaults, with those `known_hosts`
/// pins for the host first. A server usually has several keys and a file often pins one
/// (the one `ssh` first negotiated): asked in the default order, the server would present
/// another, which is a blocking "host key changed" (as OpenSSH does, the pinned types go
/// first). The pinned types keep the defaults' order among themselves, so the server presents
/// the same key as with the defaults whenever that type is pinned. A pinned `ssh-rsa` key is
/// asked with its SHA-2 signatures first. The check itself does not change.
///
/// A pinned post-quantum hybrid type is asked alone (SDB-639; `hostkeys::pinned` then passes
/// only it): a server without that key fails the negotiation, which the hop reports as a
/// changed key. `ssh-mldsa87-p384`, in russh's defaults, is never asked: it stays off until an
/// OpenSSH release has it.
fn preferred_key_types(pinned: &[Algorithm], defaults: &[Algorithm]) -> Vec<Algorithm> {
    let defaults: Vec<&Algorithm> = defaults
        .iter()
        .filter(|algorithm| **algorithm != Algorithm::MlDsa87P384)
        .collect();
    if pinned.iter().any(hostkeys::is_hybrid) {
        return defaults
            .into_iter()
            .filter(|algorithm| pinned.contains(algorithm) && hostkeys::is_hybrid(algorithm))
            .cloned()
            .collect();
    }
    let is_pinned = |candidate: &&Algorithm| {
        pinned.iter().any(|p| {
            p == *candidate
                || matches!(
                    (p, candidate),
                    (Algorithm::Rsa { .. }, Algorithm::Rsa { .. })
                )
        })
    };
    let (first, rest): (Vec<&Algorithm>, Vec<&Algorithm>) =
        defaults.into_iter().partition(is_pinned);
    first.into_iter().chain(rest).cloned().collect()
}

/// Why a hop's SSH handshake failed: what russh (or the step before it) said, and whether the
/// server has none of the host key types the hop asked for.
struct HandshakeFailed {
    message: String,
    no_host_key_type: bool,
}

impl HandshakeFailed {
    fn of(error: &russh::Error) -> Self {
        Self {
            message: error.to_string(),
            no_host_key_type: matches!(
                error,
                russh::Error::NoCommonAlgo {
                    kind: russh::AlgorithmKind::Key,
                    ..
                }
            ),
        }
    }

    fn other(message: String) -> Self {
        Self {
            message,
            no_host_key_type: false,
        }
    }
}

type CommandStream = tokio::io::Join<tokio::process::ChildStdout, tokio::process::ChildStdin>;

/// How long a failed hop command's error output may take to arrive after it is stopped.
const COMMAND_STDERR_WAIT: Duration = Duration::from_secs(2);

/// A hop command's error output, read as it comes so the command never blocks on it.
struct CommandStderr {
    text: Arc<Mutex<String>>,
    reader: Option<JoinHandle<()>>,
}

impl CommandStderr {
    /// Everything it said, once its output ends or `wait` passes. Read as soon as the
    /// handshake fails, a command that exits at once (`sh` does, faster than `cmd`) would
    /// otherwise have said nothing yet.
    async fn collect(self, wait: Duration) -> String {
        if let Some(reader) = self.reader {
            let _ = tokio::time::timeout(wait, reader).await;
        }
        self.text.lock().expect("lock poisoned").trim().to_string()
    }
}

/// A hop's command: the shell it runs in and every process it starts (`ssh -W`,
/// `cloudflared`, `aws ssm`…), stopped together.
struct HopProcess {
    /// Dropped before `child`, which reaps the shell: after that what it started is not stopped.
    tree: ProcessTree,
    child: Child,
}

impl HopProcess {
    /// Stops it and waits until every process of it has exited.
    async fn stop(mut self) {
        self.tree.stop(&mut self.child).await;
    }
}

/// Why `host` cannot take the place of `%h` in a hop's command, if it cannot. The command is a
/// line for `sh` or `cmd`: a host with a character either of them reads as its own would change
/// what is run, and one that begins with `-` is an option to the program. No host name or
/// address has any of these, and they are refused on every system: a team's file is read on all
/// of them. An address keeps its brackets and its zone (`[::1]`, `fe80::1%eth0`), and a name what
/// means nothing to a shell (`_`, another alphabet, the `/` or `@` of a program's own names).
fn unfit_for_command(host: &str) -> Option<String> {
    let option = "which the program would read as an option";
    let first = host.chars().next();
    match first {
        None => return Some("is empty".into()),
        Some('-') => return Some(format!("begins with '-', {option}")),
        // Windows' own programs take options with `/`.
        Some('/') if cfg!(windows) => return Some(format!("begins with '/', {option}")),
        // Windows gives a program that does not use Unicode a '-' for some of these.
        Some(c) if !c.is_ascii() && !c.is_alphanumeric() => {
            return Some(format!("begins with {c:?}, {option}"));
        }
        Some(_) => {}
    }
    let is_ipv6 = |text: &str| text.parse::<Ipv6Addr>().is_ok();
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    let text = match unbracketed.split_once('%') {
        Some((address, zone)) if is_ipv6(address) => zone,
        None if is_ipv6(unbracketed) => "",
        _ => host,
    };
    text.chars()
        .find(|c| {
            c.is_whitespace() || c.is_control() || r##"|&;<>()$`\"'*?[]{}#~=%!^,"##.contains(*c)
        })
        .map(|c| format!("has {c:?}, which the shell would read as part of the command"))
}

/// Launches a hop's command (`ProxyCommand`) and uses its stdin/stdout as the connection.
fn spawn_command(
    command: &str,
    spec: &HopSpec,
    hop: usize,
) -> Result<(CommandStream, HopProcess, CommandStderr), SshError> {
    if command.contains("%h")
        && let Some(why) = unfit_for_command(&spec.host)
    {
        return Err(SshError::Hop {
            hop,
            host: spec.host.clone(),
            message: format!("its command was not run: the host {why}"),
        });
    }
    // The port first: a host's zone may begin like `%p` (`fe80::1%ppp0`).
    let command = command
        .replace("%p", &spec.port.to_string())
        .replace("%h", &spec.host);
    let mut process = shell_command(&command);
    let (mut child, tree) = ProcessTree::spawn(
        process
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
        Console::Shared,
    )
    .map_err(|e| SshError::Connect {
        hop,
        host: spec.host.clone(),
        message: format!("could not launch the command: {e}"),
    })?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stdin = child.stdin.take().expect("piped stdin");
    // stderr is kept to explain failures (and must be read so the command does not block).
    let stderr_text = Arc::new(Mutex::new(String::new()));
    let reader = child.stderr.take().map(|mut stderr| {
        let sink = stderr_text.clone();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 4096];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let mut text = sink.lock().expect("lock poisoned");
                if text.len() < 16 * 1024 {
                    text.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
            }
        })
    });
    Ok((
        tokio::io::join(stdout, stdin),
        HopProcess { child, tree },
        CommandStderr {
            text: stderr_text,
            reader,
        },
    ))
}

/// `sh -c <command>` or, on Windows, `cmd /C <command>`. On Windows the command is passed
/// without re-escaping: Rust escapes quotes as `\"`, which `cmd.exe` does not understand, and
/// a quoted path would end up broken.
fn shell_command(command: &str) -> tokio::process::Command {
    #[cfg(windows)]
    {
        let mut process = tokio::process::Command::new("cmd");
        process.arg("/C").raw_arg(command);
        process
    }
    #[cfg(not(windows))]
    {
        let mut process = tokio::process::Command::new("sh");
        process.args(["-c", command]);
        process
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::{EcdsaCurve, HashAlg};

    const P256: Algorithm = Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP256,
    };

    fn names(types: &[Algorithm]) -> Vec<String> {
        types.iter().map(ToString::to_string).collect()
    }

    /// Under `sudo`, say: each one had two waits, its own and then the close's (SDB-826), and the
    /// next one began after them (SDB-825).
    #[tokio::test]
    async fn sessions_that_cannot_be_ended_hold_a_close_for_one_wait() {
        let ssm = SsmSpec {
            target: "i-0123456789abcdef0".into(),
            region: None,
            profile: None,
            aws: None,
        };
        let limit = Duration::from_secs(10);
        let tunnel = Tunnel::without_hops(Shape::Ssm(Arc::new(ssm), limit));
        for port in [5432, 6379] {
            // One that starts another, as the AWS CLI starts its plugin: that one is left.
            #[cfg(windows)]
            let mut command = tokio::process::Command::new("cmd");
            #[cfg(windows)]
            command.args(["/d", "/c", "ping -n 20 127.0.0.1 >nul"]);
            #[cfg(unix)]
            let mut command = tokio::process::Command::new("sh");
            #[cfg(unix)]
            command.args(["-c", "sleep 20; true"]);
            let forward = SsmForward {
                target: Target {
                    host: "db.internal".into(),
                    port,
                },
                session: SsmSession::of(command),
                failures: Failures::new(),
            };
            tunnel.ssm_sessions.lock().unwrap().push(forward);
        }
        let started = tokio::time::Instant::now();
        crate::process_tree::refuse_to_end(true);
        tunnel.close().await;
        crate::process_tree::refuse_to_end(false);
        let held = started.elapsed();
        let wait = ProcessTree::STOP_WAIT;
        assert!(held >= wait, "nothing was left to wait for: {held:?}");
        assert!(held < wait * 3 / 2, "{held:?}");
    }

    #[test]
    fn pinned_key_types_come_first_in_the_default_order() {
        // russh's defaults, without `ssh-mldsa87-p384`, which no OpenSSH release has yet.
        let defaults: &Vec<Algorithm> = &Preferred::DEFAULT
            .key
            .iter()
            .filter(|algorithm| **algorithm != Algorithm::MlDsa87P384)
            .cloned()
            .collect();
        assert!(Preferred::DEFAULT.key.contains(&Algorithm::MlDsa87P384));
        assert!(
            !preferred_key_types(&[], &Preferred::DEFAULT.key).contains(&Algorithm::MlDsa87P384)
        );
        // Nothing pinned (an unknown host): the defaults, as they are, the hybrid type last.
        assert_eq!(preferred_key_types(&[], defaults), defaults.to_vec());
        assert_eq!(defaults.last(), Some(&Algorithm::MlDsa44Ed25519));
        // Only ECDSA pinned: asked first; nothing is left out.
        let ecdsa = preferred_key_types(&[P256], defaults);
        assert_eq!(ecdsa[0], P256);
        assert_eq!(ecdsa.len(), defaults.len());
        // `ssh-rsa` in known_hosts: the same key with SHA-2 signatures first.
        let rsa = preferred_key_types(&[Algorithm::Rsa { hash: None }], defaults);
        assert_eq!(
            names(&rsa[..3]),
            ["rsa-sha2-512", "rsa-sha2-256", "ssh-rsa"]
        );
        assert_eq!(rsa[3], Algorithm::Ed25519);
        // Several pinned: the defaults' order among them, whatever the file's order.
        let both = preferred_key_types(&[Algorithm::Rsa { hash: None }, P256], defaults);
        assert_eq!(both[0], P256);
        assert_eq!(
            both[1],
            Algorithm::Rsa {
                hash: Some(HashAlg::Sha512)
            }
        );
        let with_ed = preferred_key_types(&[P256, Algorithm::Ed25519], defaults);
        assert_eq!(&with_ed[..2], &[Algorithm::Ed25519, P256]);
        // A pinned type russh does not offer is not added.
        let dsa = preferred_key_types(&[Algorithm::Dsa], defaults);
        assert_eq!(dsa, defaults.to_vec());
        // A pinned hybrid key is asked for alone, whatever else the file pins (SDB-639).
        assert_eq!(
            preferred_key_types(&[Algorithm::MlDsa44Ed25519], defaults),
            [Algorithm::MlDsa44Ed25519]
        );
        assert_eq!(
            preferred_key_types(&[P256, Algorithm::MlDsa44Ed25519], &Preferred::DEFAULT.key),
            [Algorithm::MlDsa44Ed25519]
        );
    }

    #[test]
    fn a_hop_command_takes_every_real_host_and_nothing_a_shell_reads() {
        for host in [
            "bastion",
            "my_bastion-1.example.com.",
            "192.0.2.10",
            "::1",
            "::ffff:192.0.2.10",
            "[2001:db8::10]",
            "fe80::1%eth0.100",
            "fe80::1%12",
            "[fe80::1%br-lan]",
            // Names in other alphabets: with a combining mark, a joiner, a middle dot.
            "bücher.example",
            "例え.テスト",
            "ที่.example",
            "نامه\u{200c}ای.example",
            "paral·lel.example",
            // No host names, but a program's own ones, which mean nothing to a shell.
            "ops@bastion",
            "i-0123456789abcdef0",
            "pod/db-0",
            "project:region:db",
        ] {
            assert_eq!(unfit_for_command(host), None, "{host}");
        }
        for c in "|&;<>()$`\\\"'*?[]{}#~=%!^, \t\r\n\0\u{a0}\u{3000}".chars() {
            for host in [
                format!("a{c}b"),
                format!("{c}b"),
                format!("a{c}"),
                format!("fe80::1%{c}"),
                format!("[{c}]"),
            ] {
                assert!(unfit_for_command(&host).is_some(), "{host:?}");
            }
        }
        // The program would take them as options; the last two are what Windows gives as '-' to
        // a program that does not use Unicode.
        for host in [
            "",
            "-",
            "-oProxyCommand",
            "--help",
            "\u{2010}x",
            "\u{ff0d}x",
        ] {
            assert!(unfit_for_command(host).is_some(), "{host:?}");
        }
        assert_eq!(unfit_for_command("/x").is_some(), cfg!(windows));
        // A zone goes only with an address, and brackets only around one.
        for host in [
            "bastion%eth0",
            "192.0.2.10%PATH",
            "[bastion]",
            "::1]",
            "[::1",
        ] {
            assert!(unfit_for_command(host).is_some(), "{host:?}");
        }
        assert_eq!(
            unfit_for_command("x&y").as_deref(),
            Some("has '&', which the shell would read as part of the command")
        );
    }

    /// OpenSSH 10.0's client defaults (`ssh -G host`), the reference ADR-097 compares with.
    const OPENSSH_KEX: &[&str] = &[
        "mlkem768x25519-sha256",
        "sntrup761x25519-sha512",
        "sntrup761x25519-sha512@openssh.com",
        "curve25519-sha256",
        "curve25519-sha256@libssh.org",
        "ecdh-sha2-nistp256",
        "ecdh-sha2-nistp384",
        "ecdh-sha2-nistp521",
        "diffie-hellman-group-exchange-sha256",
        "diffie-hellman-group16-sha512",
        "diffie-hellman-group18-sha512",
        "diffie-hellman-group14-sha256",
    ];
    const OPENSSH_CIPHERS: &[&str] = &[
        "chacha20-poly1305@openssh.com",
        "aes128-gcm@openssh.com",
        "aes256-gcm@openssh.com",
        "aes128-ctr",
        "aes192-ctr",
        "aes256-ctr",
    ];
    const OPENSSH_MACS: &[&str] = &[
        "umac-64-etm@openssh.com",
        "umac-128-etm@openssh.com",
        "hmac-sha2-256-etm@openssh.com",
        "hmac-sha2-512-etm@openssh.com",
        "hmac-sha1-etm@openssh.com",
        "umac-64@openssh.com",
        "umac-128@openssh.com",
        "hmac-sha2-256",
        "hmac-sha2-512",
        "hmac-sha1",
    ];

    fn strings<T: AsRef<str>>(names: &[T]) -> Vec<&str> {
        names.iter().map(AsRef::as_ref).collect()
    }

    /// Ours keeps every russh default, adds only what OpenSSH's client offers, and russh
    /// implements every name.
    fn widens_only_with_openssh<T: AsRef<str>>(ours: &[T], russh: &[T], openssh: &[&str]) {
        for name in strings(russh) {
            assert!(
                strings(ours).contains(&name),
                "{name}: a russh default left out"
            );
        }
        for name in strings(ours) {
            assert!(
                strings(russh).contains(&name) || openssh.contains(&name),
                "{name}: neither a russh default nor an OpenSSH client default"
            );
        }
        let mut seen = strings(ours);
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), ours.len(), "a name is offered twice");
    }

    /// SDB-564: the connection test says no MAC was needed exactly for the authenticated
    /// ciphers a hop offers; every other one it offers is a CTR mode, which needs a MAC.
    #[test]
    fn a_hop_names_the_mac_only_where_one_is_used() {
        for cipher in CIPHER_ORDER {
            let name = cipher.as_ref();
            let aead = name.starts_with("chacha20-poly1305") || name.contains("-gcm");
            assert_eq!(authenticates_itself(cipher), aead, "{name}");
            if !aead {
                assert!(name.ends_with("-ctr"), "{name} must be classified");
            }
        }
    }

    #[test]
    fn a_hop_offers_what_openssh_offers_and_nothing_older() {
        let offered = preferred(&[]);
        let defaults = Preferred::DEFAULT;
        widens_only_with_openssh(&offered.kex, &defaults.kex, OPENSSH_KEX);
        widens_only_with_openssh(&offered.cipher, &defaults.cipher, OPENSSH_CIPHERS);
        widens_only_with_openssh(&offered.mac, &defaults.mac, OPENSSH_MACS);
        // The extension announcements are names russh sends, not exchanges it runs.
        let extension =
            |name: &str| name.starts_with("ext-info-") || name.starts_with("kex-strict-");
        for name in strings(&offered.kex) {
            assert!(
                extension(name) || kex::Name::try_from(name).is_ok(),
                "{name}: not in russh"
            );
        }
        for name in strings(&offered.cipher) {
            assert!(cipher::Name::try_from(name).is_ok(), "{name}: not in russh");
        }
        for name in strings(&offered.mac) {
            assert!(mac::Name::try_from(name).is_ok(), "{name}: not in russh");
        }
        // The gaps russh's defaults left, closed.
        for name in [
            "ecdh-sha2-nistp256",
            "ecdh-sha2-nistp384",
            "ecdh-sha2-nistp521",
        ] {
            assert!(strings(&offered.kex).contains(&name), "{name}");
        }
        assert!(strings(&offered.cipher).contains(&"aes128-gcm@openssh.com"));
        // The strict key exchange (Terrapin) and extension negotiation stay announced.
        assert!(strings(&offered.kex).contains(&"kex-strict-c-v00@openssh.com"));
        assert!(strings(&offered.kex).contains(&"ext-info-c"));
        // SHA-1 MACs last, after every SHA-2 one.
        assert_eq!(
            strings(&offered.mac),
            [
                "hmac-sha2-512-etm@openssh.com",
                "hmac-sha2-256-etm@openssh.com",
                "hmac-sha2-512",
                "hmac-sha2-256",
                "hmac-sha1-etm@openssh.com",
                "hmac-sha1",
            ]
        );
        // Never by default: what OpenSSH's client no longer offers.
        let all: Vec<&str> = strings(&offered.kex)
            .into_iter()
            .chain(strings(&offered.cipher))
            .chain(strings(&offered.mac))
            .collect();
        for name in all {
            for old in [
                "md5",
                "group1-sha1",
                "group14-sha1",
                "exchange-sha1",
                "3des",
                "arcfour",
            ] {
                assert!(!name.contains(old), "{name} is offered");
            }
            assert!(!name.ends_with("-cbc"), "{name} is offered");
            assert!(!matches!(name, "none" | "clear"), "{name} is offered");
        }
        // Host key types and compression are russh's, as before, without `ssh-mldsa87-p384`,
        // which no OpenSSH release has yet (SDB-639); the hybrid `ssh-mldsa44-ed25519` comes
        // last, so a host no file names presents a classical key.
        let russh_keys: Vec<&Algorithm> = defaults
            .key
            .iter()
            .filter(|algorithm| **algorithm != Algorithm::MlDsa87P384)
            .collect();
        assert_eq!(offered.key.iter().collect::<Vec<_>>(), russh_keys);
        assert_eq!(offered.key.last(), Some(&Algorithm::MlDsa44Ed25519));
        assert_eq!(
            strings(&offered.compression),
            strings(&defaults.compression)
        );
    }

    #[test]
    fn a_tunnel_moves_only_forward_and_the_first_reason_wins() {
        let mut state = TunnelState::Opening;
        assert!(state.open());
        assert_eq!(state, TunnelState::Up);
        assert!(!state.open(), "up is not opening");
        assert!(state.lose("hop 1 (a): gone".into()));
        assert!(!state.lose("hop 2 (b): gone too".into()));
        assert!(!state.close(), "closing keeps why it went down");
        assert!(!state.open(), "nothing reopens it");
        assert_eq!(
            state,
            TunnelState::Down {
                reason: "hop 1 (a): gone".into()
            }
        );

        // Lost while opening: down, never up.
        let mut state = TunnelState::Opening;
        assert!(state.lose("hop 1 (a): gone".into()));
        assert!(!state.open());
        assert!(matches!(state, TunnelState::Down { .. }));

        // Closed: a later loss does not change it.
        let mut state = TunnelState::Up;
        assert!(state.close());
        assert!(!state.lose("hop 1 (a): gone".into()));
        assert!(!state.open());
        assert_eq!(state, TunnelState::Closed);
    }

    #[tokio::test]
    async fn an_opening_gives_way_only_to_a_loss_before_its_hop() {
        let hop = |hop| Loss::Hop {
            hop,
            host: "bastion".into(),
            detail: "early eof".into(),
        };
        // Its own hop lost: its own, more detailed error stands.
        let lifecycle = Lifecycle::new();
        lifecycle.lose(hop(1));
        let own: Result<(), SshError> = lifecycle
            .unless_lost(1, async { Err(SshError::Cancelled) })
            .await;
        assert!(matches!(own, Err(SshError::Cancelled)), "{own:?}");

        // An earlier hop lost: that hop's reason, at once, whatever this one waits for.
        let lifecycle = Lifecycle::new();
        let waiting = lifecycle.unless_lost(1, std::future::pending::<Result<(), SshError>>());
        lifecycle.lose(hop(0));
        let lost = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("the loss ends the wait");
        assert!(
            matches!(&lost, Err(e @ SshError::Hop { hop: 0, .. }) if e.to_string() == "hop 1 (bastion): early eof"),
            "{lost:?}"
        );
        assert_eq!(
            *lifecycle.state.borrow(),
            TunnelState::Down {
                reason: "hop 1 (bastion): early eof".into()
            }
        );

        // An error the loss caused gives way to it, except a changed host key.
        let lifecycle = Lifecycle::new();
        lifecycle.lose(Loss::Ssm("TargetNotConnected".into()));
        let caused: Result<(), SshError> = lifecycle
            .unless_lost(0, async {
                Err(SshError::Connect {
                    hop: 0,
                    host: "bastion".into(),
                    message: "early eof".into(),
                })
            })
            .await;
        assert!(
            matches!(
                &caused,
                Err(SshError::Ssm {
                    failure: crate::SsmFailure::Exited,
                    ..
                })
            ),
            "{caused:?}"
        );
        let changed: Result<(), SshError> = lifecycle
            .unless_lost(0, async {
                Err(SshError::HostKeyChanged {
                    hop: 0,
                    host: "bastion".into(),
                    file: "known_hosts".into(),
                    line: 1,
                })
            })
            .await;
        assert!(
            matches!(changed, Err(SshError::HostKeyChanged { .. })),
            "{changed:?}"
        );
    }

    /// Work that takes `before` of network time, then asks the person for `answer`, then
    /// takes `after` more.
    async fn work(asking: &Asking, before: Duration, answer: Duration, after: Duration) {
        tokio::time::sleep(before).await;
        {
            let _open = asking.open();
            tokio::time::sleep(answer).await;
        }
        tokio::time::sleep(after).await;
    }

    #[tokio::test]
    async fn the_time_a_person_takes_to_answer_is_not_counted() {
        let asking = Asking::new();
        let limit = Duration::from_millis(300);
        let ms = Duration::from_millis;
        // 150 ms of network time in all, around an answer that takes much longer than the limit.
        let done =
            within_network_time(limit, &asking, work(&asking, ms(100), ms(800), ms(50))).await;
        assert!(done.is_some());
        assert_eq!(*asking.0.borrow(), 0);
    }

    #[tokio::test]
    async fn network_time_still_runs_out_around_an_answer() {
        let asking = Asking::new();
        let limit = Duration::from_millis(300);
        let ms = Duration::from_millis;
        // 200 ms before the question and 200 ms after it: more than the limit in all.
        let started = tokio::time::Instant::now();
        let done =
            within_network_time(limit, &asking, work(&asking, ms(200), ms(500), ms(200))).await;
        assert!(done.is_none());
        // It ran out after the answer: the question's time was not counted, the rest was.
        let elapsed = started.elapsed();
        assert!(elapsed >= ms(800), "{elapsed:?}");
        assert!(elapsed < ms(1500), "{elapsed:?}");
    }

    #[tokio::test]
    async fn work_that_never_ends_times_out_when_nobody_is_asked() {
        let asking = Asking::new();
        let started = tokio::time::Instant::now();
        let done = within_network_time(
            Duration::from_millis(200),
            &asking,
            std::future::pending::<()>(),
        )
        .await;
        assert!(done.is_none());
        assert!(started.elapsed() < Duration::from_millis(1000));
    }

    #[tokio::test]
    async fn an_abandoned_question_does_not_stop_the_clock_for_good() {
        let asking = Asking::new();
        // A handshake given up while asking drops its question with it.
        let open = asking.open();
        drop(open);
        assert_eq!(*asking.0.borrow(), 0);
        let done = within_network_time(
            Duration::from_millis(200),
            &asking,
            std::future::pending::<()>(),
        )
        .await;
        assert!(done.is_none());
    }
}
