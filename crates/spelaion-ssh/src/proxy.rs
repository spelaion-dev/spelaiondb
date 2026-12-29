//! SOCKS5, SOCKS4 and HTTP CONNECT clients (ADR-027): a TCP connection to the proxy, then a
//! tunnel through it to `host:port`. The target name is sent as a name, so the proxy resolves
//! it (like `socks5h`, or SOCKS4a): internal names only the proxy knows work.
//!
//! Small enough to keep here instead of a dependency: RFC 1928 (SOCKS5) with RFC 1929
//! (username and password), SOCKS4 with the SOCKS4a extension (an IPv4 target goes as an
//! address, a name as a name; the user is the user id, there is no password), and `CONNECT`
//! with `Proxy-Authorization: Basic`.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::Duration;

use spelaion_driver_api::Secret;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::{Interaction, ProxyFailure, ProxyKind, ProxySpec, SecretRequest, SshError};

/// A proxy failure and what to say about it.
type Failure = (ProxyFailure, String);

/// Opens a connection to `host:port` through the proxy, within `timeout`. The proxy's
/// password is asked through `ui` when it has a user and no password.
pub(crate) async fn connect(
    proxy: &ProxySpec,
    host: &str,
    port: u16,
    timeout: Duration,
    ui: &Arc<dyn Interaction>,
) -> Result<TcpStream, SshError> {
    refuse_socks4_password(proxy)?;
    let password = match (&proxy.user, &proxy.password) {
        (Some(_), Some(password)) => Some(Secret::new(password.expose())),
        (Some(_), None) if !proxy.kind.has_password() => None,
        (Some(user), None) => Some(
            ui.ask_secret(&SecretRequest::ProxyPassword {
                user: user.clone(),
                host: proxy.host.clone(),
            })
            .await
            .ok_or(SshError::Cancelled)?,
        ),
        (None, _) => None,
    };
    let fail = |(failure, message): Failure| SshError::Proxy {
        proxy: format!("{}:{}", proxy.host, proxy.port),
        message,
        failure,
    };
    let attempt = async {
        let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port))
            .await
            .map_err(|e| {
                fail((
                    ProxyFailure::Unreachable,
                    format!("could not reach the proxy: {e}"),
                ))
            })?;
        let _ = stream.set_nodelay(true);
        let user = proxy.user.as_deref();
        match proxy.kind {
            ProxyKind::Socks5 => socks5(&mut stream, host, port, user, password.as_ref()).await,
            ProxyKind::Socks4 => socks4(&mut stream, host, port, user).await,
            ProxyKind::Http => http_connect(&mut stream, host, port, user, password.as_ref()).await,
        }
        .map_err(fail)?;
        Ok(stream)
    };
    tokio::time::timeout(timeout, attempt).await.map_err(|_| {
        fail((
            ProxyFailure::Timeout,
            format!("no answer in {} s", timeout.as_secs()),
        ))
    })?
}

/// What the proxy answered in the message of a [`ProxyFailure::Target`], which names the address
/// first: `it could not reach db:5432: connection refused`.
pub(crate) fn answer(message: &str) -> &str {
    message.split_once(": ").map_or(message, |(_, said)| said)
}

/// SOCKS4 has no password, only a user id: a password given for such a proxy is refused
/// rather than silently not sent.
pub(crate) fn refuse_socks4_password(proxy: &ProxySpec) -> Result<(), SshError> {
    if proxy.kind == ProxyKind::Socks4 && proxy.password.is_some() {
        return Err(SshError::Proxy {
            proxy: format!("{}:{}", proxy.host, proxy.port),
            message: "SOCKS4 has no password, only a user id: remove the proxy's password or use \
                      SOCKS5"
                .into(),
            failure: ProxyFailure::Protocol,
        });
    }
    Ok(())
}

/// Checks a proxy before any target is known: it answers, and a SOCKS5 proxy accepts the
/// username and password. An HTTP proxy only checks them on a `CONNECT`, and a SOCKS4 proxy
/// only checks its user id with a target, so for them this only checks that it answers.
pub(crate) async fn check(proxy: &ProxySpec, timeout: Duration) -> Result<(), SshError> {
    refuse_socks4_password(proxy)?;
    let fail = |(failure, message): Failure| SshError::Proxy {
        proxy: format!("{}:{}", proxy.host, proxy.port),
        message,
        failure,
    };
    let attempt = async {
        let mut stream = TcpStream::connect((proxy.host.as_str(), proxy.port))
            .await
            .map_err(|e| {
                fail((
                    ProxyFailure::Unreachable,
                    format!("could not reach the proxy: {e}"),
                ))
            })?;
        if proxy.kind == ProxyKind::Socks5 {
            socks5_greeting(&mut stream, proxy.user.as_deref(), proxy.password.as_ref())
                .await
                .map_err(fail)?;
        }
        Ok(())
    };
    tokio::time::timeout(timeout, attempt).await.map_err(|_| {
        fail((
            ProxyFailure::Timeout,
            format!("no answer in {} s", timeout.as_secs()),
        ))
    })?
}

async fn socks5(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    user: Option<&str>,
    password: Option<&Secret>,
) -> Result<(), Failure> {
    let io = |e: std::io::Error| (ProxyFailure::Protocol, format!("the connection broke: {e}"));
    socks5_greeting(stream, user, password).await?;
    // CONNECT with the name, resolved by the proxy.
    if host.len() > 255 {
        return Err((
            ProxyFailure::Protocol,
            "the host name is too long for SOCKS5".into(),
        ));
    }
    let mut request = vec![0x05, 0x01, 0x00, 0x03, host.len() as u8];
    request.extend_from_slice(host.as_bytes());
    request.extend_from_slice(&port.to_be_bytes());
    stream.write_all(&request).await.map_err(io)?;
    let mut reply = [0u8; 4];
    stream.read_exact(&mut reply).await.map_err(io)?;
    if reply[1] != 0x00 {
        return Err((
            ProxyFailure::Target,
            format!(
                "it could not reach {host}:{port}: {}",
                socks_reply(reply[1])
            ),
        ));
    }
    // The address the proxy bound: read and ignore it.
    let skip = match reply[3] {
        0x01 => 4,
        0x04 => 16,
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await.map_err(io)?;
            usize::from(len[0])
        }
        other => {
            return Err((
                ProxyFailure::Protocol,
                format!("unexpected address type {other} in its answer"),
            ));
        }
    };
    let mut rest = vec![0u8; skip + 2];
    stream.read_exact(&mut rest).await.map_err(io)?;
    Ok(())
}

/// Method negotiation and, if the proxy asks, username and password (RFC 1929).
async fn socks5_greeting(
    stream: &mut TcpStream,
    user: Option<&str>,
    password: Option<&Secret>,
) -> Result<(), Failure> {
    let io = |e: std::io::Error| (ProxyFailure::Protocol, format!("the connection broke: {e}"));
    // Greeting: no authentication, and username/password when there is a user.
    let methods: &[u8] = if user.is_some() {
        &[0x00, 0x02]
    } else {
        &[0x00]
    };
    let mut greeting = vec![0x05, methods.len() as u8];
    greeting.extend_from_slice(methods);
    stream.write_all(&greeting).await.map_err(io)?;
    let mut choice = [0u8; 2];
    stream.read_exact(&mut choice).await.map_err(io)?;
    if choice[0] != 0x05 {
        return Err((ProxyFailure::Protocol, "it is not a SOCKS5 proxy".into()));
    }
    match choice[1] {
        0x00 => {}
        0x02 => {
            let (Some(user), Some(password)) = (user, password) else {
                return Err((
                    ProxyFailure::Rejected,
                    "the proxy asks for a username and password".into(),
                ));
            };
            let password = password.expose();
            if user.len() > 255 || password.len() > 255 {
                return Err((
                    ProxyFailure::Protocol,
                    "SOCKS5 usernames and passwords are at most 255 bytes".into(),
                ));
            }
            let mut auth = vec![0x01, user.len() as u8];
            auth.extend_from_slice(user.as_bytes());
            auth.push(password.len() as u8);
            auth.extend_from_slice(password.as_bytes());
            stream.write_all(&auth).await.map_err(io)?;
            let mut status = [0u8; 2];
            stream.read_exact(&mut status).await.map_err(io)?;
            if status[1] != 0x00 {
                return Err((
                    ProxyFailure::Rejected,
                    "the proxy rejected the username or password".into(),
                ));
            }
        }
        0xff if user.is_none() => {
            return Err((
                ProxyFailure::Rejected,
                "the proxy asks for a username and password".into(),
            ));
        }
        _ => {
            return Err((
                ProxyFailure::Rejected,
                "the proxy accepts none of our authentication methods".into(),
            ));
        }
    }
    Ok(())
}

/// SOCKS4 `CONNECT`: the target as an IPv4 address, or as a name the proxy resolves
/// (SOCKS4a: the address `0.0.0.1` and the name after the user id). The user is the user id.
async fn socks4(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    user: Option<&str>,
) -> Result<(), Failure> {
    let io = |e: std::io::Error| (ProxyFailure::Protocol, format!("the connection broke: {e}"));
    let request = socks4_request(host, port, user)?;
    stream.write_all(&request).await.map_err(io)?;
    let mut reply = [0u8; 8];
    stream.read_exact(&mut reply).await.map_err(io)?;
    if reply[0] != 0x00 {
        return Err((ProxyFailure::Protocol, "it is not a SOCKS4 proxy".into()));
    }
    match reply[1] {
        0x5a => Ok(()),
        0x5c | 0x5d => Err((
            ProxyFailure::Rejected,
            format!(
                "the proxy rejected the user id: {}",
                if reply[1] == 0x5c {
                    "it could not check it with identd"
                } else {
                    "identd reports a different user"
                }
            ),
        )),
        code => Err((
            ProxyFailure::Target,
            format!("it could not reach {host}:{port}: request rejected or failed ({code})"),
        )),
    }
}

/// The SOCKS4 or SOCKS4a `CONNECT` request for `host:port`.
fn socks4_request(host: &str, port: u16, user: Option<&str>) -> Result<Vec<u8>, Failure> {
    let user = user.unwrap_or_default();
    if user.contains('\0') || host.contains('\0') {
        return Err((
            ProxyFailure::Protocol,
            "SOCKS4 user ids and host names cannot contain a NUL character".into(),
        ));
    }
    if user.len() > 255 {
        return Err((
            ProxyFailure::Protocol,
            "the user id is too long for SOCKS4 (at most 255 bytes)".into(),
        ));
    }
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if bare.parse::<Ipv6Addr>().is_ok() {
        return Err((
            ProxyFailure::Protocol,
            format!(
                "SOCKS4 cannot reach the IPv6 address {bare}: use a host name, an IPv4 address \
                 or a SOCKS5 proxy"
            ),
        ));
    }
    let mut request = vec![0x04, 0x01];
    request.extend_from_slice(&port.to_be_bytes());
    match host.parse::<Ipv4Addr>() {
        Ok(address) => {
            request.extend_from_slice(&address.octets());
            request.extend_from_slice(user.as_bytes());
            request.push(0x00);
        }
        Err(_) => {
            if host.is_empty() || host.len() > 255 {
                return Err((
                    ProxyFailure::Protocol,
                    "the host name is empty or too long for SOCKS4a".into(),
                ));
            }
            request.extend_from_slice(&[0, 0, 0, 1]);
            request.extend_from_slice(user.as_bytes());
            request.push(0x00);
            request.extend_from_slice(host.as_bytes());
            request.push(0x00);
        }
    }
    Ok(request)
}

fn socks_reply(code: u8) -> &'static str {
    match code {
        0x01 => "general failure",
        0x02 => "not allowed by its rules",
        0x03 => "network unreachable",
        0x04 => "host unreachable",
        0x05 => "connection refused",
        0x06 => "timed out",
        0x07 => "command not supported",
        0x08 => "address type not supported",
        _ => "unknown error",
    }
}

async fn http_connect(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    user: Option<&str>,
    password: Option<&Secret>,
) -> Result<(), Failure> {
    let io = |e: std::io::Error| (ProxyFailure::Protocol, format!("the connection broke: {e}"));
    if host.contains(['\r', '\n', ' ']) {
        return Err((
            ProxyFailure::Protocol,
            "the host name has spaces or line breaks".into(),
        ));
    }
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if let Some(user) = user {
        let password = password.map(Secret::expose).unwrap_or_default();
        let credentials = base64(format!("{user}:{password}").as_bytes());
        request.push_str(&format!("Proxy-Authorization: Basic {credentials}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await.map_err(io)?;
    // Read the answer's headers byte by byte: nothing after them may be consumed, it belongs
    // to the tunnel.
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 * 1024 {
            return Err((ProxyFailure::Protocol, "its answer is too long".into()));
        }
        let n = stream.read(&mut byte).await.map_err(io)?;
        if n == 0 {
            return Err((
                ProxyFailure::Protocol,
                "it closed the connection without answering".into(),
            ));
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head);
    let status_line = head.lines().next().unwrap_or_default();
    let status = status_line.split_whitespace().nth(1).unwrap_or_default();
    match status {
        "200" => Ok(()),
        // 407 is the standard answer; some proxies (tinyproxy) answer 401.
        "407" | "401" => Err((
            ProxyFailure::Rejected,
            if user.is_some() {
                "the proxy rejected the username or password".into()
            } else {
                "the proxy asks for a username and password".into()
            },
        )),
        _ => Err((
            ProxyFailure::Target,
            format!(
                "it refused to connect to {host}:{port}: {}",
                crate::target::readable_answer(status_line)
            ),
        )),
    }
}

/// Standard base64 with padding, for `Proxy-Authorization`.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(char::from(ALPHABET[(n >> 18) as usize & 63]));
        out.push(char::from(ALPHABET[(n >> 12) as usize & 63]));
        out.push(if chunk.len() > 1 {
            char::from(ALPHABET[(n >> 6) as usize & 63])
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            char::from(ALPHABET[n as usize & 63])
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    /// SDB-817: what a proxy says as it refuses is shown like any other server's answer.
    #[tokio::test]
    async fn a_refusal_has_no_character_that_turns_the_text_around() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let proxy = tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            let _ = client.read(&mut [0; 1024]).await;
            let answer = "HTTP/1.1 403 no\u{202e}txt.exe\u{202c}\u{7} way\r\n\r\n";
            client.write_all(answer.as_bytes()).await.unwrap();
        });
        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let (_, said) = super::http_connect(&mut stream, "db.internal", 5432, None, None)
            .await
            .unwrap_err();
        assert_eq!(
            said,
            "it refused to connect to db.internal:5432: HTTP/1.1 403 notxt.exe way"
        );
        proxy.await.unwrap();
    }

    #[test]
    fn socks4_sends_an_ipv4_target_as_an_address() {
        let request = super::socks4_request("10.1.2.3", 5432, Some("ops")).unwrap();
        assert_eq!(
            request,
            [4, 1, 0x15, 0x38, 10, 1, 2, 3, b'o', b'p', b's', 0].to_vec()
        );
    }

    #[test]
    fn socks4a_sends_a_name_for_the_proxy_to_resolve() {
        let request = super::socks4_request("db.internal", 5432, None).unwrap();
        let mut expected = vec![4, 1, 0x15, 0x38, 0, 0, 0, 1, 0];
        expected.extend_from_slice(b"db.internal\0");
        assert_eq!(request, expected);
    }

    #[test]
    fn socks4_refuses_ipv6_targets_and_nul_characters() {
        for host in ["::1", "[2001:db8::1]"] {
            let (_, message) = super::socks4_request(host, 5432, None).unwrap_err();
            assert!(message.contains("IPv6"), "{message}");
        }
        assert!(super::socks4_request("db", 1, Some("a\0b")).is_err());
    }

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foo"), "Zm9v");
        assert_eq!(
            super::base64(b"proxyuser:proxy-pass"),
            "cHJveHl1c2VyOnByb3h5LXBhc3M="
        );
    }
}
