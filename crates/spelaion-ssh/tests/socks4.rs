//! A tunnel through a SOCKS4 proxy (ADR-027), against a fake proxy in this process: SOCKS4
//! for an IPv4 target, SOCKS4a for a name, the user as the user id, no password asked, a
//! password refused, and no IPv6 target. Needs no server.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use spelaion_driver_api::Secret;
use spelaion_ssh::{
    HostInfo, Interaction, KnownHosts, ProxyFailure, ProxyKind, ProxySpec, SecretRequest, SshError,
    Target, Tunnel, TunnelSpec,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// A `CONNECT` the fake proxy received.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Request {
    port: u16,
    address: [u8; 4],
    user: String,
    /// The SOCKS4a name, when the address is `0.0.0.x`.
    name: Option<String>,
}

/// A SOCKS4 proxy that records each `CONNECT`, answers `reply` and then echoes what it gets.
struct FakeProxy {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl FakeProxy {
    async fn start(reply: u8) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    // A connection that only checks the proxy answers sends nothing.
                    let _ = serve(stream, reply, &recorded).await;
                });
            }
        });
        Self { addr, requests }
    }

    fn spec(&self, user: Option<&str>) -> ProxySpec {
        ProxySpec {
            kind: ProxyKind::Socks4,
            host: self.addr.ip().to_string(),
            port: self.addr.port(),
            user: user.map(Into::into),
            password: None,
        }
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    /// The one `CONNECT` the proxy received, however many times (the forward may check the
    /// target before the echo's own connection).
    fn the_request(&self) -> Request {
        let requests = self.requests();
        assert!(!requests.is_empty(), "the proxy received no CONNECT");
        assert!(requests.iter().all(|r| r == &requests[0]), "{requests:?}");
        requests[0].clone()
    }
}

async fn read_text(stream: &mut TcpStream) -> std::io::Result<String> {
    let mut bytes = Vec::new();
    loop {
        let byte = stream.read_u8().await?;
        if byte == 0 {
            return Ok(String::from_utf8_lossy(&bytes).into_owned());
        }
        bytes.push(byte);
    }
}

async fn serve(
    mut stream: TcpStream,
    reply: u8,
    recorded: &Mutex<Vec<Request>>,
) -> std::io::Result<()> {
    let mut head = [0u8; 8];
    stream.read_exact(&mut head).await?;
    assert_eq!(&head[..2], &[0x04, 0x01], "a SOCKS4 CONNECT");
    let port = u16::from_be_bytes([head[2], head[3]]);
    let address = [head[4], head[5], head[6], head[7]];
    let user = read_text(&mut stream).await?;
    let name = if address[..3] == [0, 0, 0] && address[3] != 0 {
        Some(read_text(&mut stream).await?)
    } else {
        None
    };
    recorded.lock().unwrap().push(Request {
        port,
        address,
        user,
        name,
    });
    stream.write_all(&[0x00, reply, 0, 0, 0, 0, 0, 0]).await?;
    if reply != 0x5a {
        return Ok(());
    }
    let mut buf = [0u8; 1024];
    loop {
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        stream.write_all(&buf[..n]).await?;
    }
}

/// Fails the test if anything is asked: SOCKS4 has no password to ask for.
struct AsksNothing;

#[async_trait]
impl Interaction for AsksNothing {
    async fn confirm_unknown_host(&self, _: &HostInfo) -> bool {
        panic!("a proxy alone has no host key")
    }
    async fn ask_secret(&self, request: &SecretRequest) -> Option<Secret> {
        panic!("SOCKS4 has no password, yet this was asked: {request:?}")
    }
}

fn known() -> KnownHosts {
    KnownHosts {
        team_files: Vec::new(),
        user_file: None,
        app_file: std::env::temp_dir().join(format!(
            "spelaion-ssh-socks4-{}-known_hosts",
            std::process::id()
        )),
    }
}

fn through(proxy: ProxySpec) -> TunnelSpec {
    TunnelSpec {
        proxy: Some(proxy),
        ..Default::default()
    }
}

/// Sends a line through the tunnel's forward and reads it back from the echoing proxy.
async fn echo(tunnel: &Tunnel) {
    let mut stream = TcpStream::connect(tunnel.local_addr()).await.unwrap();
    stream.write_all(b"ping").await.unwrap();
    let mut back = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(10), stream.read_exact(&mut back))
        .await
        .expect("the echo in time")
        .unwrap();
    assert_eq!(&back, b"ping");
}

#[tokio::test]
async fn a_host_name_goes_to_the_proxy_as_socks4a_with_the_user_id() {
    let proxy = FakeProxy::start(0x5a).await;
    let target = Target {
        host: "db.internal".into(),
        port: 5432,
    };
    let tunnel = Tunnel::open(
        &through(proxy.spec(Some("ops"))),
        target,
        &known(),
        Arc::new(AsksNothing),
    )
    .await
    .unwrap();
    echo(&tunnel).await;
    assert_eq!(
        proxy.the_request(),
        Request {
            port: 5432,
            address: [0, 0, 0, 1],
            user: "ops".into(),
            name: Some("db.internal".into()),
        }
    );
    tunnel.close().await;
}

#[tokio::test]
async fn an_ipv4_target_goes_as_an_address_with_an_empty_user_id() {
    let proxy = FakeProxy::start(0x5a).await;
    let target = Target {
        host: "10.1.2.3".into(),
        port: 3306,
    };
    let tunnel = Tunnel::open(
        &through(proxy.spec(None)),
        target,
        &known(),
        Arc::new(AsksNothing),
    )
    .await
    .unwrap();
    echo(&tunnel).await;
    assert_eq!(
        proxy.the_request(),
        Request {
            port: 3306,
            address: [10, 1, 2, 3],
            user: String::new(),
            name: None,
        }
    );
    tunnel.close().await;
}

#[tokio::test]
async fn a_password_for_a_socks4_proxy_is_refused() {
    let proxy = FakeProxy::start(0x5a).await;
    let mut spec = proxy.spec(Some("ops"));
    spec.password = Some(Secret::new("not-sent"));
    match Tunnel::connect(&through(spec), &known(), Arc::new(AsksNothing)).await {
        Err(SshError::Proxy { message, .. }) => {
            assert!(message.contains("SOCKS4 has no password"), "{message}")
        }
        other => panic!("a SOCKS4 password must be refused: {:?}", other.err()),
    }
    assert!(proxy.requests().is_empty(), "nothing is sent to the proxy");
}

#[tokio::test]
async fn an_ipv6_target_is_refused_and_a_rejection_is_reported() {
    let proxy = FakeProxy::start(0x5a).await;
    let tunnel = Tunnel::connect(&through(proxy.spec(None)), &known(), Arc::new(AsksNothing))
        .await
        .unwrap();
    let ipv6 = Target {
        host: "::1".into(),
        port: 5432,
    };
    match tunnel.probe(&ipv6, Duration::from_secs(5)).await {
        Err(SshError::Proxy { message, .. }) => assert!(message.contains("IPv6"), "{message}"),
        other => panic!("an IPv6 target must be refused: {other:?}"),
    }
    tunnel.close().await;

    let rejecting = FakeProxy::start(0x5b).await;
    let tunnel = Tunnel::connect(
        &through(rejecting.spec(None)),
        &known(),
        Arc::new(AsksNothing),
    )
    .await
    .unwrap();
    let target = Target {
        host: "db.internal".into(),
        port: 5432,
    };
    match tunnel.probe(&target, Duration::from_secs(5)).await {
        Err(SshError::Proxy {
            failure: ProxyFailure::Target,
            ..
        }) => {}
        other => panic!("a rejected CONNECT must be reported: {other:?}"),
    }
    tunnel.close().await;
}
