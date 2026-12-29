//! A server that could not be reached: what the operating system said before there was a
//! server to answer, read here for every engine (SDB-790).
//!
//! A driver gives its error as text, most of them from a plugin's process, and says the
//! system's own words in the system's language, some of them once for each cause of the error.
//! `open::connect_through`, the one place a session's driver connects, has its error pass by
//! [`said_once`], and the app words [`OpenError::not_reached`] in the person's language. What a
//! server answers is never read here: it is a [`DriverError::Database`], and stays as it
//! arrives.
//!
//! Through a tunnel the one that did not reach the database is the tunnel's end, and only it
//! knows why: [`OpenError::beyond_tunnel`] gives the app what it answered, as it arrived, and
//! who it is (SDB-800).

use std::io::ErrorKind;
use std::time::Duration;

use spelaion_config::ResolvedConnection;
use spelaion_driver_api::DriverError;
use spelaion_ssh::{ProxyFailure, SshError};

use crate::OpenError;

/// Why a server was not reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreached {
    /// Its name was not found.
    NameNotFound,
    /// The machine, or a firewall, refused the connection.
    Refused,
    /// There is no way to its network from here.
    NoRoute,
    /// Nothing answered in time.
    NoAnswer,
}

impl Unreached {
    /// The reason in English, for what is not shown in the app: logs, the command line, agents
    /// and the connection test, which reads the kind of a failure from its text.
    fn in_english(self) -> &'static str {
        match self {
            Unreached::NameNotFound => "no such host",
            Unreached::Refused => "connection refused",
            Unreached::NoRoute => "host unreachable",
            Unreached::NoAnswer => "the server did not answer in time",
        }
    }
}

/// A server that was not reached, for the app to word in the person's language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotReached {
    /// The database's server, or the SSH server or the proxy on the way to it.
    pub host: String,
    /// `None` when the connection names none: a MongoDB seed list's servers have their own.
    pub port: Option<u16>,
    pub why: Unreached,
    /// How long it was waited for, when the connection's own limit ended it.
    pub after: Option<Duration>,
    /// The system's own words, once.
    pub detail: Option<String>,
}

/// What a tunnel's end could not reach, for the app to word in the person's language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeyondTunnel {
    /// The database's server (for Kubernetes, its resource), or the first SSH server when a proxy
    /// leads to it.
    pub host: String,
    pub port: Option<u16>,
    pub from: TunnelEnd,
    /// What `from` answered, as it arrived.
    pub answer: String,
}

/// Who was asked to reach a server that this machine does not reach by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelEnd {
    /// The last SSH server.
    Ssh {
        host: String,
        port: Option<u16>,
    },
    Proxy {
        host: String,
        port: Option<u16>,
    },
    /// The machine an AWS SSM session leads to.
    Ssm {
        target: String,
    },
    /// The node of the cluster the resource's pod runs on, by way of kubectl.
    Kubernetes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Address {
    host: String,
    port: Option<u16>,
}

impl Address {
    fn new(host: &str, port: u16) -> Self {
        Self {
            host: host.to_string(),
            port: (port != 0).then_some(port),
        }
    }

    fn not_reached(
        &self,
        why: Unreached,
        after: Option<Duration>,
        detail: Option<String>,
    ) -> Option<NotReached> {
        (!self.host.is_empty()).then(|| NotReached {
            host: self.host.clone(),
            port: self.port,
            why,
            after,
            detail,
        })
    }
}

/// The servers a connection goes to, kept while it opens to name the one that was not reached
/// (`OpenError::not_reached`). It holds no secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteAddresses {
    database: Address,
    /// The driver itself connects to the database's server: no tunnel or port-forward, whose
    /// local end is what a driver's error would be about.
    direct: bool,
    hops: Vec<Address>,
    proxy: Option<Address>,
    /// The target of an AWS SSM session.
    ssm: Option<String>,
    /// Through `kubectl port-forward`; then there is no other way.
    kubernetes: bool,
}

impl RouteAddresses {
    pub fn of(resolved: &ResolvedConnection) -> Self {
        let params = &resolved.params;
        let tunnel = resolved.tunnel.as_ref();
        let hops: Vec<Address> = tunnel
            .map(|tunnel| tunnel.hops.iter())
            .into_iter()
            .flatten()
            .map(|hop| Address::new(&hop.host, hop.port))
            .collect();
        let database = match (&resolved.kubernetes, params.host.split_once("://")) {
            (Some(kubernetes), _) => Address::new(&kubernetes.resource, params.port),
            // A file on a server: the last hop reads it (ADR-018).
            (None, _) if resolved.engine.is_file() => {
                hops.last().cloned().unwrap_or_else(|| Address::new("", 0))
            }
            // A seed list's name is looked up by the core, and its servers have ports of their
            // own (`mongodb_srv.rs`).
            (None, Some((_, seed))) => Address::new(seed.trim_end_matches('/'), 0),
            (None, None) => Address::new(&params.host, params.port),
        };
        Self {
            database,
            direct: !resolved.engine.is_file() && tunnel.is_none() && resolved.kubernetes.is_none(),
            hops,
            proxy: tunnel
                .and_then(|tunnel| tunnel.proxy.as_ref())
                .map(|proxy| Address::new(&proxy.host, proxy.port)),
            ssm: tunnel
                .and_then(|tunnel| tunnel.ssm.as_ref())
                .map(|ssm| ssm.target.clone()),
            kubernetes: resolved.kubernetes.is_some(),
        }
    }

    /// Who the tunnel's last leg starts from: the last SSH server, or what stands in for one.
    fn end(&self) -> Option<TunnelEnd> {
        if self.kubernetes {
            return Some(TunnelEnd::Kubernetes);
        }
        if let Some(Address { host, port }) = self.hops.last().cloned() {
            return Some(TunnelEnd::Ssh { host, port });
        }
        if let Some(target) = self.ssm.clone() {
            return Some(TunnelEnd::Ssm { target });
        }
        self.proxy_end()
    }

    fn proxy_end(&self) -> Option<TunnelEnd> {
        let Address { host, port } = self.proxy.clone()?;
        Some(TunnelEnd::Proxy { host, port })
    }
}

impl OpenError {
    /// The server that was not reached, if that is why the connection did not open. `None` for
    /// everything a server, a proxy or a program answered: that is shown as it arrives.
    pub fn not_reached(&self, route: &RouteAddresses) -> Option<NotReached> {
        match self {
            OpenError::Timeout { after } => {
                route
                    .database
                    .not_reached(Unreached::NoAnswer, Some(*after), None)
            }
            OpenError::Driver(DriverError::Connection(text)) if route.direct => {
                let (why, detail) = reason_in(text)?;
                route.database.not_reached(why, None, detail)
            }
            OpenError::Tunnel(error) => in_the_tunnel(error, route),
            OpenError::Driver(_)
            | OpenError::PasswordRequired { .. }
            | OpenError::UnknownEngine(_)
            | OpenError::ExternalEngineMissing { .. }
            | OpenError::Kube(_)
            | OpenError::Before(_)
            | OpenError::Setup(_)
            | OpenError::NoReadOnlyBarrier(_)
            | OpenError::FileFolder(_)
            | OpenError::Cleartext(_)
            | OpenError::RefusedServer(_) => None,
        }
    }

    /// The server a tunnel's end could not reach and what that end answered, if that is why the
    /// connection did not open.
    pub fn beyond_tunnel(&self, route: &RouteAddresses) -> Option<BeyondTunnel> {
        let OpenError::Tunnel(error) = self else {
            return None;
        };
        let answer = error.target_answer()?.to_string();
        let (Address { host, port }, from) = if let SshError::Target { host, port, .. } = error {
            (Address::new(host, *port), route.end()?)
        } else {
            // A proxy leads to the first SSH server, or to the database if there is none.
            let next = route.hops.first().unwrap_or(&route.database);
            (next.clone(), route.proxy_end()?)
        };
        Some(BeyondTunnel {
            host,
            port,
            from,
            answer,
        })
    }
}

/// The SSH server or the proxy that was not reached from this machine. What a hop says about
/// the next one is that server's answer.
fn in_the_tunnel(error: &SshError, route: &RouteAddresses) -> Option<NotReached> {
    match error {
        SshError::Connect { hop, message, .. } => {
            let (why, detail) = reason_in(message)?;
            route.hops.get(*hop)?.not_reached(why, None, detail)
        }
        // One reached through a command has a hint of its own, about that command.
        SshError::Timeout {
            hop,
            after,
            command: false,
            ..
        } => route
            .hops
            .get(*hop)?
            .not_reached(Unreached::NoAnswer, Some(*after), None),
        SshError::Proxy {
            message,
            failure: ProxyFailure::Unreachable,
            ..
        } => {
            let (why, detail) = reason_in(message)?;
            route.proxy.as_ref()?.not_reached(why, None, detail)
        }
        SshError::Timeout { .. }
        | SshError::Proxy { .. }
        | SshError::HostKeyChanged { .. }
        | SshError::HostKeyRejected { .. }
        | SshError::Auth { .. }
        | SshError::Cancelled
        | SshError::Ssm { .. }
        | SshError::Target { .. }
        | SshError::Hop { .. }
        | SshError::Other(_) => None,
    }
}

/// How the system's errors end when Rust writes them: `Connection refused (os error 111)`.
const OS_ERROR: &str = "(os error ";
/// How Rust starts an error of the name resolver on Unix, which has no code.
const LOOKUP: &str = "failed to lookup address information: ";

/// The reason in a driver's text and the system's own words for it, if the system said one.
fn reason_in(text: &str) -> Option<(Unreached, Option<String>)> {
    let mut rest = 0;
    while let Some(found) = text[rest..].find(OS_ERROR) {
        let code_at = rest + found + OS_ERROR.len();
        let end = text[code_at..].find(')').map(|end| code_at + end)?;
        if let Some(why) = text[code_at..end].parse().ok().and_then(reason_of) {
            let words = &text[..=end];
            // Each cause an error is joined to ends with ": "; the system's words come last.
            let words = words.rsplit(": ").next().unwrap_or(words);
            let from = text[..=end].len() - words.len();
            // Unless they are the resolver's, whose reason follows a ": " of its own.
            let from = text[..from]
                .strip_suffix(LOOKUP)
                .map_or(from, |before| before.len());
            return Some((why, Some(text[from..=end].trim().to_string())));
        }
        rest = end;
    }
    if let Some(at) = text.find(LOOKUP) {
        let said = &text[at + LOOKUP.len()..];
        let said = said.split(": ").next().unwrap_or(said).trim();
        return Some((Unreached::NameNotFound, Some(format!("{LOOKUP}{said}"))));
    }
    // The limit a driver keeps itself, which is the connection's own.
    ["did not answer within ", "no response in "]
        .iter()
        .any(|words| text.contains(words))
        .then_some((Unreached::NoAnswer, None))
}

/// What a system error's code means for reaching a server, on this system.
fn reason_of(code: i32) -> Option<Unreached> {
    // Windows answers a name lookup as any other call: not found (11001), the name server did
    // not say (11002, 11003), or the name has no address (11004).
    if cfg!(windows) && (11001..=11004).contains(&code) {
        return Some(Unreached::NameNotFound);
    }
    match std::io::Error::from_raw_os_error(code).kind() {
        ErrorKind::ConnectionRefused => Some(Unreached::Refused),
        ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable | ErrorKind::NetworkDown => {
            Some(Unreached::NoRoute)
        }
        ErrorKind::TimedOut => Some(Unreached::NoAnswer),
        _ => None,
    }
}

/// A driver's connection error with each of its causes once, and what the system's words mean in
/// English before them, unless they say it. A text without a system error stays as it is.
pub(crate) fn said_once(text: String) -> String {
    let reason = match reason_in(&text) {
        Some((why, Some(_))) => Some(why.in_english()),
        Some((_, None)) => return text,
        None if text.contains(OS_ERROR) => None,
        None => return text,
    };
    let once = without_repeats(&text);
    match reason {
        Some(reason) if !once.to_lowercase().contains(reason) => format!("{reason}: {once}"),
        Some(_) | None => once,
    }
}

/// `text`, an error joined to its causes with ": ", with each part once.
fn without_repeats(text: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in text.split(": ") {
        if !parts.contains(&part) {
            parts.push(part);
        }
    }
    parts.join(": ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    const REFUSED: i32 = 10061;
    #[cfg(target_os = "macos")]
    const REFUSED: i32 = 61;
    #[cfg(all(unix, not(target_os = "macos")))]
    const REFUSED: i32 = 111;

    /// The system's own words for a refused connection, in whatever language it has.
    fn refused() -> String {
        std::io::Error::from_raw_os_error(REFUSED).to_string()
    }

    #[cfg(windows)]
    #[test]
    fn a_name_not_found_is_said_once_whatever_the_language() {
        // What the MySQL plugin says on a Windows in Spanish (SDB-790).
        let text = "Input/output error: Input/output error: Host desconocido. (os error 11001): \
                    Input/output error: Host desconocido. (os error 11001): Host desconocido. \
                    (os error 11001)";
        let detail = "Host desconocido. (os error 11001)".to_string();
        assert_eq!(
            reason_in(text),
            Some((Unreached::NameNotFound, Some(detail)))
        );
        assert_eq!(
            said_once(text.into()),
            "no such host: Input/output error: Host desconocido. (os error 11001)"
        );
    }

    #[test]
    fn a_name_not_found_on_unix_has_no_code_and_is_said_once() {
        let words = "failed to lookup address information: Name or service not known";
        let text = format!("Input/output error: {words}: {words}");
        assert_eq!(
            reason_in(&text),
            Some((Unreached::NameNotFound, Some(words.to_string())))
        );
        assert_eq!(
            said_once(text),
            format!("no such host: Input/output error: {words}")
        );
    }

    #[test]
    fn a_refused_connection_is_said_once_with_what_it_means() {
        let words = refused();
        let text = format!("could not reach host:1: {words}: {words}");
        assert_eq!(
            reason_in(&text),
            Some((Unreached::Refused, Some(words.clone())))
        );
        let said = said_once(text);
        assert_eq!(said.matches("(os error").count(), 1, "{said}");
        assert!(said.to_lowercase().contains("connection refused"), "{said}");
        assert!(said.contains("could not reach host:1: "), "{said}");
    }

    #[test]
    fn what_is_not_about_reaching_the_server_stays_as_it_is() {
        for text in [
            "",
            "the certificate is not valid for this host",
            "handshake: unexpected end of file",
            "a text with (os error in it",
        ] {
            assert_eq!(reason_in(text), None, "{text}");
            assert_eq!(said_once(text.into()), text);
        }
    }

    #[test]
    fn another_system_error_keeps_its_words_once_and_has_no_reason() {
        let text = "TLS: missing.pem: not there (os error 2): not there (os error 2)";
        assert_eq!(reason_in(text), None);
        assert_eq!(
            said_once(text.into()),
            "TLS: missing.pem: not there (os error 2)"
        );
    }

    fn route(direct: bool) -> RouteAddresses {
        RouteAddresses {
            database: Address::new("db.example", 3306),
            direct,
            hops: vec![Address::new("bastion.example", 22)],
            proxy: Some(Address::new("proxy.example", 1080)),
            ssm: None,
            kubernetes: false,
        }
    }

    /// The host, the port and the reason of the server that was not reached.
    fn named(
        error: &OpenError,
        route: &RouteAddresses,
    ) -> Option<(String, Option<u16>, Unreached)> {
        error
            .not_reached(route)
            .map(|problem| (problem.host, problem.port, problem.why))
    }

    #[test]
    fn the_server_named_is_the_one_that_was_dialled() {
        let at = |host: &str, port, why| Some((host.to_string(), Some(port), why));
        let driver = OpenError::Driver(DriverError::Connection(refused()));
        assert_eq!(
            named(&driver, &route(true)),
            at("db.example", 3306, Unreached::Refused)
        );
        // Through a tunnel the driver dials the tunnel's own end.
        assert_eq!(named(&driver, &route(false)), None);

        let hop = OpenError::Tunnel(SshError::Connect {
            hop: 0,
            host: "bastion.example".into(),
            message: refused(),
        });
        assert_eq!(
            named(&hop, &route(false)),
            at("bastion.example", 22, Unreached::Refused)
        );
        let proxy = OpenError::Tunnel(SshError::Proxy {
            proxy: "proxy.example:1080".into(),
            message: format!("could not reach the proxy: {}", refused()),
            failure: ProxyFailure::Unreachable,
        });
        assert_eq!(
            named(&proxy, &route(false)),
            at("proxy.example", 1080, Unreached::Refused)
        );
    }

    #[test]
    fn a_limit_that_passed_says_how_long_it_was() {
        let after = Duration::from_secs(7);
        let problem = OpenError::Timeout { after }.not_reached(&route(false));
        let problem = problem.expect("a timeout is about the database's server");
        assert_eq!(problem.after, Some(after));
        assert_eq!(problem.why, Unreached::NoAnswer);
        assert_eq!(problem.detail, None);
    }

    #[test]
    fn what_a_server_answers_is_not_one_that_was_not_reached() {
        // The words of a server about its own machine.
        let words = format!("could not connect to the primary: {}", refused());
        for error in [
            OpenError::Tunnel(SshError::Target {
                host: "db.example".into(),
                port: 3306,
                message: words.clone(),
                timed_out: false,
            }),
            OpenError::Driver(DriverError::Database {
                code: None,
                message: words.clone(),
                detail: None,
                hint: None,
                position: None,
            }),
            OpenError::RefusedServer(words),
        ] {
            assert_eq!(error.not_reached(&route(true)), None, "{error}");
        }
    }

    #[test]
    fn what_the_end_of_a_tunnel_could_not_reach_names_both_and_keeps_its_answer() {
        let unreached = OpenError::Tunnel(SshError::Target {
            host: "db.example".into(),
            port: 3306,
            message: "connect failed: Connection refused".into(),
            timed_out: false,
        });
        let through = |hops: &[&str], proxy: bool, ssm: Option<&str>| RouteAddresses {
            hops: hops.iter().map(|host| Address::new(host, 22)).collect(),
            proxy: proxy.then(|| Address::new("proxy.example", 1080)),
            ssm: ssm.map(Into::into),
            ..route(false)
        };
        let ssh = |host: &str| TunnelEnd::Ssh {
            host: host.into(),
            port: Some(22),
        };
        for (route, from) in [
            (through(&["one", "two"], true, None), ssh("two")),
            (through(&["one"], false, Some("i-1")), ssh("one")),
            (
                through(&[], false, Some("i-1")),
                TunnelEnd::Ssm {
                    target: "i-1".into(),
                },
            ),
            (
                RouteAddresses {
                    kubernetes: true,
                    ..through(&[], false, None)
                },
                TunnelEnd::Kubernetes,
            ),
        ] {
            assert_eq!(
                unreached.beyond_tunnel(&route),
                Some(BeyondTunnel {
                    host: "db.example".into(),
                    port: Some(3306),
                    from,
                    answer: "connect failed: Connection refused".into(),
                })
            );
        }

        let refused = OpenError::Tunnel(SshError::Proxy {
            proxy: "proxy.example:1080".into(),
            message: "it could not reach db.example:3306: connection refused".into(),
            failure: ProxyFailure::Target,
        });
        for (hops, host, port) in [
            (&[][..], "db.example", 3306),
            (&["one", "two"][..], "one", 22),
        ] {
            let said = refused.beyond_tunnel(&through(hops, true, None)).unwrap();
            assert_eq!((said.host.as_str(), said.port), (host, Some(port)));
            assert_eq!(said.answer, "connection refused");
            assert!(matches!(said.from, TunnelEnd::Proxy { .. }));
        }
        let timeout = OpenError::Timeout {
            after: Duration::from_secs(1),
        };
        assert_eq!(timeout.beyond_tunnel(&route(false)), None);
    }
}
