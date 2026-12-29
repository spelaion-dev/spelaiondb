//! Why the end of a tunnel did not reach its target (SDB-800): what the SSH server or the proxy
//! answered reaches whoever waits on the forward, before the local connection closes. Against an
//! SSH server and a SOCKS5 proxy in this process: it needs no server.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures_util::FutureExt;
use russh::keys::PrivateKey;
use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session};
use russh::{Channel, ChannelOpenFailure};
use spelaion_driver_api::Secret;
use spelaion_ssh::{
    AuthMethod, HopSpec, HostInfo, Interaction, KnownHosts, ProxyKind, ProxySpec, SecretRequest,
    SshError, Target, Tunnel, TunnelSpec,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The target the SSH server connects to nothing for, but accepts.
const THERE: &str = "there.internal";

/// An SSH server that answers each host's name with a reason of its own.
#[derive(Clone)]
struct Bastion;

impl server::Handler for Bastion {
    type Error = russh::Error;

    async fn auth_password(&mut self, _user: &str, _password: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        _channel: Channel<Msg>,
        host: &str,
        _port: u32,
        _from: &str,
        _from_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        // A code with words of its own, as a real server sends them.
        let with = |code, words: &str| ChannelOpenFailure::Other {
            code,
            reason: words.into(),
        };
        match host {
            THERE => reply.accept().await,
            "closed.internal" => reply.reject(with(2, "Connection refused")).await,
            "forbidden.internal" => reply.reject(with(1, "open failed")).await,
            _ => reply.reject(ChannelOpenFailure::ConnectFailed).await,
        }
        Ok(())
    }
}

async fn bastion() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let config = Arc::new(server::Config {
        keys: vec![PrivateKey::from(Ed25519Keypair::from_seed(&[9; 32]))],
        ..Default::default()
    });
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let config = config.clone();
            tokio::spawn(async move {
                if let Ok(session) = server::run_stream(config, stream, Bastion).await {
                    let _ = session.await;
                }
            });
        }
    });
    addr
}

/// A SOCKS5 proxy that reaches the target `reached` times and is refused from then on.
async fn proxy(reached: usize) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let asked = asked.clone();
            tokio::spawn(async move {
                let _ = socks5(stream, &asked, reached).await;
            });
        }
    });
    addr
}

async fn socks5(mut stream: TcpStream, asked: &AtomicUsize, reached: usize) -> std::io::Result<()> {
    let mut greeting = [0; 2];
    stream.read_exact(&mut greeting).await?;
    let mut methods = vec![0; greeting[1].into()];
    stream.read_exact(&mut methods).await?;
    stream.write_all(&[5, 0]).await?;
    let mut request = [0; 5];
    stream.read_exact(&mut request).await?;
    let rest = if request[3] == 3 {
        usize::from(request[4]) + 2
    } else {
        3 + 2
    };
    stream.read_exact(&mut vec![0; rest]).await?;
    let reached = asked.fetch_add(1, Ordering::SeqCst) < reached;
    let code = if reached { 0 } else { 5 };
    stream.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    if reached {
        let _ = stream.read(&mut [0; 1]).await;
    }
    Ok(())
}

struct Accepts;

#[async_trait::async_trait]
impl Interaction for Accepts {
    async fn confirm_unknown_host(&self, _host: &HostInfo) -> bool {
        true
    }

    async fn ask_secret(&self, _request: &SecretRequest) -> Option<Secret> {
        None
    }
}

/// An application folder of one test's own, for the host keys it accepts.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("spelaion-target-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    async fn connect(&self, spec: TunnelSpec) -> Result<Tunnel, SshError> {
        let known = KnownHosts {
            team_files: Vec::new(),
            user_file: None,
            app_file: self.0.join("known_hosts"),
        };
        Tunnel::connect(&spec, &known, Arc::new(Accepts)).await
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn hop(host: &str, port: u16) -> HopSpec {
    HopSpec {
        host: host.into(),
        port,
        user: "someone".into(),
        auth: vec![AuthMethod::Password],
        identity_file: None,
        password: Some(Secret::new("only-for-this-test")),
        command: None,
    }
}

fn through_ssh(hops: Vec<HopSpec>) -> TunnelSpec {
    TunnelSpec {
        hops,
        ..Default::default()
    }
}

fn to(host: &str) -> Target {
    Target {
        host: host.into(),
        port: 5432,
    }
}

/// Connects to a forward's local end and waits until it closes, as a driver sees it.
async fn closes(local: SocketAddr) {
    let mut stream = TcpStream::connect(local).await.unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut [0; 1])).await;
    assert!(!matches!(ended, Err(_) | Ok(Ok(1))), "{ended:?}");
}

#[tokio::test]
async fn what_the_ssh_server_answered_is_there_when_the_connection_closes() {
    let folder = Folder::new("ssh");
    let server = bastion().await;
    let tunnel = folder
        .connect(through_ssh(vec![hop("127.0.0.1", server.port())]))
        .await
        .unwrap();
    for (host, answer) in [
        ("closed.internal", "connect failed: Connection refused"),
        (
            "forbidden.internal",
            "administratively prohibited: open failed",
        ),
        // The words of a server that only repeats the code are not written twice.
        ("elsewhere.internal", "Connect failed"),
    ] {
        let local = tunnel.forward(to(host)).await.unwrap();
        let mut failures = tunnel.failures(local).unwrap();
        assert!(failures.next().now_or_never().is_none());
        closes(local).await;
        let error = failures.next().now_or_never().expect("why it closed");
        assert_eq!(error.target_answer(), Some(answer), "{error}");
        assert!(
            matches!(&error, SshError::Target { host: named, port: 5432, .. } if named == host),
            "{error:?}"
        );

        // Whoever asks now is not told of a connection that came before.
        assert!(
            tunnel
                .failures(local)
                .unwrap()
                .next()
                .now_or_never()
                .is_none()
        );
        // The test of a connection says the same.
        let probed = tunnel
            .probe(&to(host), Duration::from_secs(10))
            .await
            .unwrap_err();
        assert_eq!(probed.target_answer(), Some(answer));
    }

    // A target that is reached has nothing to tell, though others were not.
    let local = tunnel.forward(to(THERE)).await.unwrap();
    let mut failures = tunnel.failures(local).unwrap();
    let _open = TcpStream::connect(local).await.unwrap();
    tunnel
        .probe(&to(THERE), Duration::from_secs(10))
        .await
        .unwrap();
    assert!(failures.next().now_or_never().is_none());
    tunnel.close().await;
}

#[tokio::test]
async fn a_hop_that_does_not_reach_the_next_one_says_what_it_answered() {
    let folder = Folder::new("hops");
    let server = bastion().await;
    let hops = vec![hop("127.0.0.1", server.port()), hop("closed.internal", 22)];
    let error = folder.connect(through_ssh(hops)).await.err().unwrap();
    assert!(
        matches!(&error, SshError::Connect { hop: 1, .. }),
        "{error:?}"
    );
    let said = error.to_string();
    assert!(
        said.ends_with("connect failed: Connection refused"),
        "{said}"
    );
}

#[tokio::test]
async fn what_a_proxy_answered_is_there_when_the_connection_closes() {
    let folder = Folder::new("proxy");
    // Opening the forward asks for the target once.
    let addr = proxy(1).await;
    let tunnel = folder
        .connect(TunnelSpec {
            proxy: Some(ProxySpec {
                kind: ProxyKind::Socks5,
                host: addr.ip().to_string(),
                port: addr.port(),
                user: None,
                password: None,
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let local = tunnel.forward(to("db.internal")).await.unwrap();
    let mut failures = tunnel.failures(local).unwrap();
    closes(local).await;
    let error = failures.next().now_or_never().expect("why it closed");
    assert!(matches!(&error, SshError::Proxy { .. }), "{error:?}");
    let answer = error.target_answer().unwrap();
    assert!(answer.contains("refused"), "{answer}");
    assert!(!answer.contains("db.internal"), "{answer}");
}
