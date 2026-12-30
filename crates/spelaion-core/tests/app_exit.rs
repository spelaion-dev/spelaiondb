//! What the app's exit (`TunnelPool::close_all`) does with a route that is still opening: it is
//! given up, whatever it waits for, and nothing opens after it (SDB-826). Nothing here needs a
//! server.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use spelaion_config::{ConnectionId, Resolver, Source, SystemBackend, TrustStore, load};
use spelaion_core::{OpenError, Route, RouteOptions, TunnelPool, open_route};
use spelaion_driver_api::Secret;
use spelaion_ssh::{HostInfo, Interaction, KnownHosts, SecretRequest, SshError};

/// Enough for an exit that has nothing to wait for, and less than any limit of an opening.
const AT_ONCE: Duration = Duration::from_secs(5);

/// A person who leaves every question open.
#[derive(Default)]
struct NobodyAnswers {
    asked: AtomicUsize,
}

#[async_trait]
impl Interaction for NobodyAnswers {
    async fn confirm_unknown_host(&self, _host: &HostInfo) -> bool {
        false
    }

    async fn ask_secret(&self, _request: &SecretRequest) -> Option<Secret> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        std::future::pending().await
    }
}

/// A personal folder with a connection through the network profile `way`.
struct Setup {
    dir: PathBuf,
    tunnels: Arc<TunnelPool>,
    person: Arc<NobodyAnswers>,
}

impl Setup {
    fn new(name: &str, way: impl Fn(&Path) -> String) -> Self {
        let dir = std::env::temp_dir().join(format!("spelaion-exit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for folder in ["tunnels", "connections"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
        }
        let way = format!("schema_version = 1\n{}", way(&dir));
        std::fs::write(dir.join("tunnels/way.toml"), way).unwrap();
        std::fs::write(
            dir.join("connections/db.toml"),
            "schema_version = 1\nengine = \"postgres\"\nhost = \"db.internal\"\ndatabase = \"app\"\nuser = \"app\"\ntunnel = \"way\"\n",
        )
        .unwrap();
        Self {
            dir,
            tunnels: Arc::new(TunnelPool::new()),
            person: Arc::default(),
        }
    }

    async fn route(&self) -> Result<Route, OpenError> {
        let config = load(None, &self.dir);
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let trust = TrustStore::load(&self.dir).unwrap();
        let mut resolved = Resolver::new(&config, &trust, &SystemBackend)
            .resolve(&ConnectionId {
                source: Source::User,
                path: "db".into(),
            })
            .expect("resolving");
        // What makes the stand-in start a child is no name that a file may have.
        if let Some(kubernetes) = &mut resolved.kubernetes {
            kubernetes.resource += "+child";
        }
        open_route(
            &resolved,
            RouteOptions {
                tunnels: self.tunnels.clone(),
                known_hosts: KnownHosts {
                    team_files: Vec::new(),
                    user_file: None,
                    app_file: self.dir.join("known_hosts"),
                },
                interaction: self.person.clone(),
            },
        )
        .await
    }

    /// Ends the app once `opening` says that the route waits, and says how that route ended.
    async fn exit_when(&self, opening: impl Fn() -> bool) -> Result<Route, OpenError> {
        let exit = async {
            let waits = async {
                while !opening() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let waits = tokio::time::timeout(Duration::from_secs(20), waits).await;
            waits.expect("the route never got to wait");
            let exit = tokio::time::timeout(AT_ONCE, self.tunnels.close_all()).await;
            exit.expect("the app's exit waited for a route that was opening");
        };
        tokio::join!(self.route(), exit).0
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn given_up(opened: Result<Route, OpenError>) -> bool {
    matches!(opened, Err(OpenError::Tunnel(SshError::Cancelled)))
}

/// The window that shows the question is gone, so nobody can answer it: the app went on without a
/// window until the question's own limit, five minutes.
#[tokio::test]
async fn a_question_left_open_does_not_hold_the_exit() {
    let _turn = crate::serial::file_turn(module_path!());
    let setup = Setup::new("question", |_| {
        "[proxy]\ntype = \"http\"\nhost = \"127.0.0.1\"\nport = 9\nuser = \"me\"\npassword = { secret = \"prompt\" }\n".into()
    });
    let asked = || setup.person.asked.load(Ordering::SeqCst);
    assert!(given_up(setup.exit_when(|| asked() == 1).await));
    // Nor is it asked again by what opens while the app ends.
    assert!(given_up(setup.route().await));
    assert_eq!(asked(), 1);
}

#[tokio::test]
async fn a_kubectl_that_does_not_listen_yet_does_not_hold_the_exit() {
    let _turn = crate::serial::file_turn(module_path!());
    let setup = Setup::new("kubectl", |dir| {
        format!(
            "[kubernetes]\nresource = \"svc/gated\"\nkubeconfig = '{}'\nkubectl = '{}'\n",
            dir.join("kubeconfig").display(),
            env!("CARGO_BIN_EXE_spelaion-test-fake-kubectl"),
        )
    });
    let child = setup.dir.join("child-5432");
    let port = || std::fs::read_to_string(&child).ok()?.parse::<u16>().ok();
    let opened = setup.exit_when(|| port().is_some()).await;
    assert!(given_up(opened));
    // With what it had started.
    let child = ("127.0.0.1", port().unwrap());
    let ended = async {
        while tokio::net::TcpStream::connect(child).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let ended = tokio::time::timeout(AT_ONCE, ended).await;
    assert!(ended.is_ok(), "what kubectl started outlived the exit");
}
