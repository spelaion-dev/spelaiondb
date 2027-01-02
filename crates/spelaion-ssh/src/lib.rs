//! SpelaionDB SSH tunnels (ADR-007).
//!
//! A [`Tunnel`] chains SSH sessions (each hop runs over a `direct-tcpip` channel of the
//! previous one) and forwards an ephemeral local port on `127.0.0.1` to the target. Drivers
//! connect to that port, so it works with any engine and with PostgreSQL cancellation,
//! which opens a new connection.
//!
//! Rules this crate guarantees:
//! - A shell is never requested from the server: only `direct-tcpip` channels.
//! - A changed host key is a blocking error ([`SshError::HostKeyChanged`]).
//! - A tunnel's [`TunnelState`] only moves forward: opening, up, then down (the first reason
//!   wins) or closed. A part of the chain lost while a later one opens fails the opening with
//!   its reason. Nothing is ever reopened or re-run on its own.

mod auth;
mod hostkeys;
mod process_tree;
mod proxy;
mod ssm;
mod target;
mod tunnel;

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use spelaion_driver_api::Secret;

pub use hostkeys::{KnownHosts, KnownHostsFile};
pub use process_tree::{Console, OnDrop, ProcessTree, WaitedPrograms};
pub use ssm::{SsmTools, find_tools as find_ssm_tools, ssm_arguments};
pub use target::{CUT, Failures, ForwardFailures, readable_answer, without_turning_marks};
pub use tunnel::{RemoteExec, RemoteSignals, Tunnel, TunnelState};
/// A tunnel: hops in order. The last one is the one that reaches the target. With a proxy,
/// the first hop is reached through it; with a proxy and no hops, the proxy alone reaches the
/// target (ADR-027). AWS SSM works the same way as a proxy does (ADR-050).
#[derive(Debug, Clone, Default)]
pub struct TunnelSpec {
    pub hops: Vec<HopSpec>,
    pub proxy: Option<ProxySpec>,
    /// An AWS SSM session to the first hop, or, with no hops, to the target (ADR-050).
    pub ssm: Option<SsmSpec>,
    pub options: TunnelOptions,
}

/// AWS SSM Session Manager port forwarding through a managed node (ADR-050), run with the
/// user's AWS CLI and credentials. It holds no secret.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SsmSpec {
    /// The managed node: an instance (`i-…`), on-premises (`mi-…`) or ECS target.
    pub target: String,
    /// The AWS CLI's default when `None`.
    pub region: Option<String>,
    /// The AWS CLI's profile; its default when `None`.
    pub profile: Option<String>,
    /// The AWS CLI to run; `aws` on the PATH or in its installer's folder when `None`.
    pub aws: Option<String>,
}

/// What went wrong with an SSM session, for the connection test's hints (ADR-032).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SsmFailure {
    /// The AWS CLI is not installed (or not where the profile says).
    MissingCli,
    /// The Session Manager plugin for the AWS CLI is not installed.
    MissingPlugin,
    /// A value of the profile cannot be passed to the AWS CLI.
    Invalid,
    /// The AWS CLI refused or ended the session (credentials, permissions, the node…).
    Exited,
    /// The session was not ready in time.
    Timeout,
}

/// A SOCKS5, SOCKS4 or HTTP proxy (ADR-027).
#[derive(Debug, Clone)]
pub struct ProxySpec {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    /// Asked through [`Interaction`] when there is a user and no password, except for SOCKS4,
    /// which has none: a SOCKS4 proxy with a password is refused.
    pub password: Option<Secret>,
}

impl ProxySpec {
    /// Whether the proxy's password must be asked before connecting: it has a user, no
    /// password, and its protocol has one (SOCKS4 sends only a user id).
    pub fn needs_password(&self) -> bool {
        self.user.is_some() && self.password.is_none() && self.kind.has_password()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyKind {
    /// SOCKS5; the proxy resolves the target's name.
    Socks5,
    /// SOCKS4 for an IPv4 target, SOCKS4a (the proxy resolves the name) for a host name. The
    /// user is sent as the user id; there is no password, and no IPv6 target.
    Socks4,
    /// HTTP `CONNECT`.
    Http,
}

impl ProxyKind {
    /// Whether the protocol carries a password with the user.
    pub fn has_password(self) -> bool {
        match self {
            Self::Socks5 | Self::Http => true,
            Self::Socks4 => false,
        }
    }
}

/// How every session of a tunnel behaves on the network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TunnelOptions {
    /// Sends an SSH keep-alive when the server has sent nothing for this long (OpenSSH's
    /// `ServerAliveInterval`), so a NAT or firewall does not drop an idle session. `None`
    /// sends none.
    pub keepalive_interval: Option<Duration>,
    /// Unanswered keep-alives before the session is closed as down (`ServerAliveCountMax`).
    /// 0 never gives up.
    pub keepalive_count: u32,
    /// How long each hop may take to answer and finish the SSH handshake. Authentication is
    /// not counted: it may be waiting for the person (a passphrase, a 2FA code).
    pub connect_timeout: Duration,
}

impl TunnelOptions {
    pub const DEFAULT_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
    pub const DEFAULT_KEEPALIVE_COUNT: u32 = 3;
    pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
}

impl Default for TunnelOptions {
    fn default() -> Self {
        Self {
            keepalive_interval: Some(Self::DEFAULT_KEEPALIVE_INTERVAL),
            keepalive_count: Self::DEFAULT_KEEPALIVE_COUNT,
            connect_timeout: Self::DEFAULT_CONNECT_TIMEOUT,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HopSpec {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Methods to try, in order.
    pub auth: Vec<AuthMethod>,
    /// A specific private key. With an agent, only the agent key matching it is tried:
    /// trying them all hits `MaxAuthTries` on strict servers.
    pub identity_file: Option<PathBuf>,
    pub password: Option<Secret>,
    /// External command whose stdin/stdout is the connection to this hop (like `ProxyCommand`;
    /// `%h` and `%p` are substituted). First hop only.
    pub command: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMethod {
    Agent,
    Key,
    Password,
    KeyboardInteractive,
}

/// Where a forward listens on 127.0.0.1 ([`Tunnel::forward_on`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LocalPort {
    /// Any free port the system gives.
    #[default]
    Any,
    /// Exactly this one: an error if it is taken.
    Fixed(u16),
    /// The first free one in this range, both ends included.
    Range { min: u16, max: u16 },
}

impl LocalPort {
    /// Whether an existing forward on `port` serves a request for `self`.
    pub(crate) fn accepts(self, port: u16) -> bool {
        match self {
            LocalPort::Any => true,
            LocalPort::Fixed(fixed) => fixed == port,
            LocalPort::Range { min, max } => (min..=max).contains(&port),
        }
    }
}

/// Final target of the tunnel, as seen from the last hop.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub host: String,
    pub port: u16,
}

/// Data of a server whose key is not in any `known_hosts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostInfo {
    /// Position of the hop (0-based).
    pub hop: usize,
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    /// `SHA256:…` fingerprint, the same one OpenSSH shows.
    pub fingerprint: String,
}

/// Something to ask the person while the tunnel opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretRequest {
    KeyPassphrase {
        hop: usize,
        path: PathBuf,
        retry: bool,
        /// The dialog may offer to remember it in the system keychain (ADR-090): the
        /// interaction keeps passphrases ([`Interaction::passphrases_kept`]).
        can_remember: bool,
    },
    Password {
        hop: usize,
        user: String,
        host: String,
    },
    /// The password of a tunnel's proxy (ADR-027).
    ProxyPassword { user: String, host: String },
    /// `keyboard-interactive` question (typically a 2FA code).
    Challenge {
        hop: usize,
        host: String,
        instructions: String,
        prompt: String,
        echo: bool,
    },
}

/// The answer to a key's passphrase question: the passphrase, and whether the person asked to
/// remember it in the system keychain (ADR-090).
#[derive(Debug, Clone)]
pub struct KeyPassphraseAnswer {
    pub passphrase: Secret,
    pub remember: bool,
}

/// Dialogs a tunnel may need to open. The app shows them; the headless MCP answers no to
/// everything (so an unknown host is rejected).
///
/// A key's passphrase may be remembered (ADR-090): only an interaction that keeps passphrases
/// (the desktop app's, in the system keychain) overrides the methods that read and write them;
/// every other keeps the defaults, which read nothing, write nothing and offer nothing, so the
/// MCP server and the command line never read a remembered passphrase. A wrapper forwards
/// every method.
#[async_trait]
pub trait Interaction: Send + Sync {
    /// Unknown host: `true` to trust it and store its fingerprint.
    async fn confirm_unknown_host(&self, host: &HostInfo) -> bool;
    /// `None` cancels opening the tunnel.
    async fn ask_secret(&self, request: &SecretRequest) -> Option<Secret>;

    /// Asks for a key's passphrase ([`SecretRequest::KeyPassphrase`]); `None` cancels. By
    /// default it is [`Interaction::ask_secret`], never remembered.
    async fn ask_key_passphrase(&self, request: &SecretRequest) -> Option<KeyPassphraseAnswer> {
        self.ask_secret(request)
            .await
            .map(|passphrase| KeyPassphraseAnswer {
                passphrase,
                remember: false,
            })
    }

    /// Whether this interaction keeps passphrases, so the dialog may offer to remember one.
    fn passphrases_kept(&self) -> bool {
        false
    }

    /// The passphrase remembered for the key file at `key` (its canonical path), if any.
    async fn remembered_passphrase(&self, _key: &Path) -> Option<Secret> {
        None
    }

    /// Remembers `passphrase` for the key file at `key`, once it decrypted the key.
    async fn remember_passphrase(&self, _key: &Path, _passphrase: &Secret) {}

    /// Forgets the passphrase remembered for the key file at `key` (it no longer decrypts it).
    async fn forget_passphrase(&self, _key: &Path) {}
}

/// What went wrong with a proxy, for the connection test's hints (ADR-032).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyFailure {
    /// The proxy itself could not be reached.
    Unreachable,
    /// It rejected the username or password, or asks for some we do not have.
    Rejected,
    /// It answered, but could not reach the host behind it.
    Target,
    /// It did not answer in time.
    Timeout,
    /// It answered something we do not understand (not a SOCKS5 or HTTP proxy…).
    Protocol,
}

/// The part of a tunnel being opened, reported to [`Tunnel::connect_observed`]'s observer as
/// it starts. The previous part finished well when the next one starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelStage {
    /// Connecting through the proxy (to the first hop, or checking it when it is alone).
    Proxy,
    /// Starting the AWS SSM session (to the first hop, or checking the tools when it is alone).
    Ssm,
    /// Connecting to and authenticating on a hop (0-based).
    Hop(usize),
}

/// What [`Tunnel::connect_observed`] tells its observer while a tunnel opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelEvent {
    /// A part started; the previous part finished well.
    Started(TunnelStage),
    /// A hop (0-based) finished its key exchange, before it authenticates (SDB-564).
    Agreed {
        hop: usize,
        algorithms: HopAlgorithms,
    },
}

/// What a hop agreed with its server in its key exchange (SDB-564), so a person can judge an
/// old server and see what ADR-097's lists change. Names only: the exchange's shared secret is
/// never read, kept or logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HopAlgorithms {
    /// The key exchange, such as `mlkem768x25519-sha256`.
    pub kex: String,
    /// The type of host key the server signed with, such as `ssh-ed25519` or `rsa-sha2-512`.
    pub host_key: String,
    /// Client to server.
    pub to_server: Direction,
    /// Server to client.
    pub from_server: Direction,
}

/// How one direction of a hop's traffic is protected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Direction {
    pub cipher: String,
    pub mac: PacketMac,
}

/// How each packet of one direction is authenticated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PacketMac {
    /// The cipher authenticates the data itself (ChaCha20-Poly1305, AES-GCM): no MAC is used,
    /// whatever names the two lists shared.
    InCipher,
    /// This MAC, such as `hmac-sha2-256-etm@openssh.com` or `hmac-sha1`.
    Mac(String),
}

/// Headless: rejects unknown hosts and answers no question.
#[derive(Debug, Clone, Copy, Default)]
pub struct NonInteractive;

#[async_trait]
impl Interaction for NonInteractive {
    async fn confirm_unknown_host(&self, _host: &HostInfo) -> bool {
        false
    }

    async fn ask_secret(&self, _request: &SecretRequest) -> Option<Secret> {
        None
    }
}

/// What a timed-out hop command may have waited for. On Unix it runs in a process group of its
/// own, so the system stops it when it reads the terminal (SDB-658).
fn terminal_hint(command: bool) -> &'static str {
    if command && cfg!(unix) {
        ". If its command asks for a password or a passphrase: it cannot ask on the terminal. \
         Load the key into an SSH agent, or use an askpass program \
         (SSH_ASKPASS with SSH_ASKPASS_REQUIRE=force)"
    } else {
        ""
    }
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum SshError {
    #[error("hop {} ({host}): could not connect: {message}", hop + 1)]
    Connect {
        hop: usize,
        host: String,
        message: String,
    },

    #[error(
        "hop {} ({host}): THE SERVER KEY HAS CHANGED! This could be an attack. The stored fingerprint is in {}:{line}",
        hop + 1,
        file.display()
    )]
    HostKeyChanged {
        hop: usize,
        host: String,
        file: PathBuf,
        line: usize,
    },

    #[error("hop {} ({host}): unknown server and its fingerprint was not confirmed", hop + 1)]
    HostKeyRejected { hop: usize, host: String },

    #[error("hop {} ({user}@{host}): authentication rejected (tried: {})", hop + 1, tried.join(", "))]
    Auth {
        hop: usize,
        host: String,
        user: String,
        tried: Vec<String>,
    },

    #[error("cancelled")]
    Cancelled,

    /// A hop did not answer, or did not finish the SSH handshake, in time.
    #[error(
        "hop {} ({host}): no response in {}{}",
        hop + 1,
        tunnel::seconds(*after),
        terminal_hint(*command)
    )]
    Timeout {
        hop: usize,
        host: String,
        after: Duration,
        /// The hop is reached through a command (`ProxyCommand`).
        command: bool,
    },

    #[error("AWS SSM: {message}")]
    Ssm {
        message: String,
        failure: SsmFailure,
    },

    #[error("proxy {proxy}: {message}")]
    Proxy {
        proxy: String,
        message: String,
        failure: ProxyFailure,
    },

    /// The tunnel is open, but its end (the last hop, or what stands in for one) could not reach
    /// the target ([`Tunnel::probe`], [`Tunnel::failures`]). `message` is what it answered.
    #[error("the end of the tunnel could not reach {host}:{port}: {message}")]
    Target {
        host: String,
        port: u16,
        message: String,
        timed_out: bool,
    },

    #[error("hop {} ({host}): {message}", hop + 1)]
    Hop {
        hop: usize,
        host: String,
        message: String,
    },

    #[error("tunnel: {0}")]
    Other(String),
}

impl SshError {
    /// What the end of the tunnel, or a proxy on the way, answered about the address it could not
    /// reach, without that address; `None` for any other failure.
    pub fn target_answer(&self) -> Option<&str> {
        match self {
            SshError::Target { message, .. } => Some(message),
            SshError::Proxy {
                message,
                failure: ProxyFailure::Target,
                ..
            } => Some(proxy::answer(message)),
            SshError::Proxy { .. }
            | SshError::Connect { .. }
            | SshError::HostKeyChanged { .. }
            | SshError::HostKeyRejected { .. }
            | SshError::Auth { .. }
            | SshError::Cancelled
            | SshError::Timeout { .. }
            | SshError::Ssm { .. }
            | SshError::Hop { .. }
            | SshError::Other(_) => None,
        }
    }
}

#[cfg(test)]
mod timeout_message_tests {
    use super::*;

    #[test]
    fn only_a_command_hop_on_unix_says_it_cannot_ask_on_the_terminal() {
        let message = |command| {
            SshError::Timeout {
                hop: 0,
                host: "db".into(),
                after: Duration::from_secs(1),
                command,
            }
            .to_string()
        };
        assert_eq!(message(false), "hop 1 (db): no response in 1 s");
        assert_eq!(message(true).contains("SSH_ASKPASS"), cfg!(unix));
    }
}
