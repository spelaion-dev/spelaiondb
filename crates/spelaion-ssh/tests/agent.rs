//! Which of an SSH agent's keys a hop offers, against an agent and a server of the test's own, in
//! this process: it never touches the person's agent, and needs no server. Unix only, where the
//! agent is whichever `SSH_AUTH_SOCK` names; on Windows it is always the person's, and the choice
//! of the key is tested alone (`auth.rs`).
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::keys::{PrivateKey, PublicKey, agent};
use russh::server::{self, Auth, PublicKeyOffer};
use spelaion_driver_api::Secret;
use spelaion_ssh::{
    AuthMethod, HopSpec, HostInfo, Interaction, KnownHosts, SecretRequest, SshError, Tunnel,
    TunnelSpec,
};

fn private(seed: u8) -> PrivateKey {
    PrivateKey::from(Ed25519Keypair::from_seed(&[seed; 32]))
}

/// The committed key with a passphrase (`auth.rs`), with no `.pub` beside it.
fn encrypted() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/openssh/openssh_ed25519_pass")
}

/// A server that refuses every key and keeps the ones it was offered.
#[derive(Clone, Default)]
struct Offers(Arc<Mutex<Vec<PublicKey>>>);

impl server::Handler for Offers {
    type Error = russh::Error;

    async fn auth_publickey_offered(
        &mut self,
        _user: &str,
        offer: PublicKeyOffer<'_>,
    ) -> Result<Auth, Self::Error> {
        self.0.lock().unwrap().push(offer.public_key.clone());
        Ok(Auth::reject())
    }
}

struct AcceptsHosts;

#[async_trait::async_trait]
impl Interaction for AcceptsHosts {
    async fn confirm_unknown_host(&self, _host: &HostInfo) -> bool {
        true
    }

    async fn ask_secret(&self, _request: &SecretRequest) -> Option<Secret> {
        None
    }
}

/// The keys a hop that names `identity` offers from the agent, and why it could not log in.
async fn offered(identity: Option<PathBuf>, dir: &Path) -> (Vec<PublicKey>, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let offers = Offers::default();
    let handler = offers.clone();
    let server = tokio::spawn(async move {
        let config = Arc::new(server::Config {
            keys: vec![private(9)],
            auth_rejection_time: std::time::Duration::ZERO,
            ..Default::default()
        });
        let (stream, _) = listener.accept().await.unwrap();
        if let Ok(session) = server::run_stream(config, stream, handler).await {
            let _ = session.await;
        }
    });
    let spec = TunnelSpec {
        hops: vec![HopSpec {
            host: "127.0.0.1".into(),
            port,
            user: "spelaion".into(),
            auth: vec![AuthMethod::Agent],
            identity_file: identity,
            password: None,
            command: None,
        }],
        ..Default::default()
    };
    let known = KnownHosts {
        team_files: Vec::new(),
        user_file: None,
        app_file: dir.join("known_hosts"),
    };
    let error = match Tunnel::connect(&spec, &known, Arc::new(AcceptsHosts)).await {
        Err(error @ SshError::Auth { .. }) => error.to_string(),
        other => panic!("the server refuses every key: {:?}", other.err()),
    };
    server.abort();
    let offers = offers.0.lock().unwrap().clone();
    (offers, error)
}

const DIR: &str = "SPELAION_TEST_OWN_AGENT";

/// The agent holds three keys. With no key chosen a hop offers them all; with one chosen, that
/// one alone; and none when which one it is cannot be read, saying so.
#[test]
fn a_hop_offers_only_the_key_it_names() {
    let Some(dir) = std::env::var_os(DIR).map(PathBuf::from) else {
        // Again in a process of its own, whose agent is the test's from the start.
        let dir = std::env::temp_dir().join(format!("spelaion-agent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "a_hop_offers_only_the_key_it_names",
                "--nocapture",
            ])
            .env(DIR, &dir)
            .env("SSH_AUTH_SOCK", dir.join("agent"))
            .status()
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(status.success());
        return;
    };
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let socket = dir.join("agent");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        tokio::spawn(agent::server::serve(
            Box::pin(futures_util::stream::unfold(listener, |listener| async {
                Some((listener.accept().await.map(|(stream, _)| stream), listener))
            })),
            (),
        ));
        let with_passphrase =
            russh::keys::load_secret_key(encrypted(), Some("spelaion-test")).unwrap();
        let held = [private(1), private(2), with_passphrase];
        let mut client = agent::client::AgentClient::connect_uds(&socket)
            .await
            .unwrap();
        for key in &held {
            client.add_identity(key, &[]).await.unwrap();
        }
        let public = |key: &PrivateKey| key.public_key().key_data().clone();
        let one = |offers: Vec<PublicKey>| match offers.as_slice() {
            [key] => key.key_data().clone(),
            other => panic!("one key expected, {} offered", other.len()),
        };

        // No key chosen: all of them.
        let (offers, error) = offered(None, &dir).await;
        assert_eq!(offers.len(), held.len());
        assert!(error.contains("(tried: agent)"), "{error}");

        // One chosen: that one, from the `.pub` beside it, from the file itself when it is the
        // public key, or from a key with a passphrase, which is not asked for.
        let name = dir.join("id_ed25519");
        let beside = dir.join("id_ed25519.pub");
        std::fs::write(&beside, held[1].public_key().to_openssh().unwrap()).unwrap();
        for identity in [name, beside] {
            assert_eq!(one(offered(Some(identity), &dir).await.0), public(&held[1]));
        }
        assert_eq!(
            one(offered(Some(encrypted()), &dir).await.0),
            public(&held[2])
        );

        // One that is not there, and one that is not a key: none, and the error says why.
        let not_a_key = dir.join("not-a-key");
        std::fs::write(&not_a_key, "nothing\n").unwrap();
        for identity in [dir.join("missing"), not_a_key] {
            let (offers, error) = offered(Some(identity.clone()), &dir).await;
            assert_eq!(offers.len(), 0, "{}", identity.display());
            assert!(
                error.contains(&format!(
                    "agent (no key offered: the public key of {} cannot be read",
                    identity.display()
                )),
                "{error}"
            );
        }
    });
}
