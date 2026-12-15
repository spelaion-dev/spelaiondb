//! A Google access token given as a `cmd:` reference is renewed by the core for as long as its
//! session lives (ADR-095, point 4): the command runs again every 50 minutes, through the
//! system's backend (its time limit and process tree, `secrets.rs`), and the plugin gets each
//! new token through `renew_password`. A driver that records what it was given stands in for
//! Firestore's plugin, so nothing external is needed; tokio's paused clock stands in for the
//! hour. Once the repository is no longer trusted, the command never runs again for that session.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use spelaion_config::{ConnectionId, Resolver, Source, SystemBackend, TrustStore, load};
use spelaion_core::{
    Engines, OpenConnection, OpenOptions, ResultStore, TunnelPool, open_connection,
};
use spelaion_driver_api::{
    CancelHandle, Capabilities, ConnectParams, Connection, Driver, DriverError, EventStream,
    ExecEvent, ExecOptions, ObjectInfo, Result, SchemaInfo, Secret, TableInfo,
};
use spelaion_ssh::KnownHosts;

/// A command that prints a different access token each time it runs. Not `%RANDOM%` on Windows:
/// each `cmd` seeds it from the clock's seconds, so two runs in one second print the same.
#[cfg(windows)]
const PRINT_TOKEN: &str = "powershell -NoProfile -Command \"'ya29.' + [guid]::NewGuid()\"";
#[cfg(not(windows))]
const PRINT_TOKEN: &str = "echo ya29.$(od -An -N8 -tx1 /dev/urandom | tr -dc 0-9a-f)";

/// How long the core waits between two renewals (its `RENEW_AFTER`), and a little more.
const RENEWAL: Duration = Duration::from_secs(50 * 60 + 1);

/// What the plugin was given: the password it connected with, then every renewed one.
#[derive(Default)]
struct Given {
    connected: Vec<String>,
    renewed: Vec<String>,
}

/// Firestore's plugin, as far as the core can tell: it connects with any password and keeps
/// every one it is given.
struct Recorder(Arc<Mutex<Given>>);

#[async_trait]
impl Driver for Recorder {
    fn engine(&self) -> &str {
        "firestore"
    }

    async fn connect(&self, params: &ConnectParams) -> Result<Box<dyn Connection>> {
        let password = params.password.as_ref().map(|p| p.expose().to_string());
        self.0.lock().unwrap().connected.extend(password.clone());
        Ok(Box::new(Recorded {
            given: self.0.clone(),
            capabilities: Capabilities::default(),
        }))
    }
}

struct Recorded {
    given: Arc<Mutex<Given>>,
    capabilities: Capabilities,
}

struct NoCancel;

#[async_trait]
impl CancelHandle for NoCancel {
    async fn cancel(&self) -> Result<()> {
        Ok(())
    }
}

#[async_trait]
impl Connection for Recorded {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    async fn execute(&self, _: &str, _: &ExecOptions) -> Result<EventStream> {
        Ok(Box::pin(futures_util::stream::iter(
            Vec::<Result<ExecEvent>>::new(),
        )))
    }
    async fn renew_password(&self, password: Secret) -> Result<()> {
        self.given
            .lock()
            .unwrap()
            .renewed
            .push(password.expose().to_string());
        Ok(())
    }
    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        Arc::new(NoCancel)
    }
    async fn server_version(&self) -> Result<String> {
        Ok("recorded".into())
    }
    async fn list_schemas(&self) -> Result<Vec<SchemaInfo>> {
        Ok(Vec::new())
    }
    async fn list_objects(&self, _: &str) -> Result<Vec<ObjectInfo>> {
        Ok(Vec::new())
    }
    async fn describe_table(&self, _: &str, _: &str) -> Result<TableInfo> {
        Err(DriverError::Other("none".into()))
    }
}

struct Workspace {
    base: std::path::PathBuf,
}

impl Workspace {
    fn new(name: &str) -> Self {
        let base = std::env::temp_dir().join(format!(
            "spelaion-google-renewal-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("repo/.spelaion/connections")).unwrap();
        std::fs::create_dir_all(base.join("user")).unwrap();
        std::fs::write(
            base.join("repo/.spelaion/connections/google.toml"),
            format!(
                "schema_version = 1\nengine = \"firestore\"\n\
                 database = \"projects/demo/databases/(default)\"\n\
                 password = {{ secret = '''cmd:{PRINT_TOKEN}''' }}\n"
            ),
        )
        .unwrap();
        Self { base }
    }

    fn repo(&self) -> std::path::PathBuf {
        self.base.join("repo")
    }

    fn user(&self) -> std::path::PathBuf {
        self.base.join("user")
    }

    /// Trusts the repository and opens its Firestore connection with the recorder as its
    /// plugin, as the app does: resolved with the system's backend.
    async fn open(&self, given: &Arc<Mutex<Given>>) -> OpenConnection {
        let config = load(Some(&self.repo()), &self.user());
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let trust = TrustStore::update(&self.user(), |trust| {
            trust.trust(&config)?;
            Ok::<_, spelaion_config::ConfigError>(trust.clone())
        })
        .unwrap();
        let resolved = Resolver::new(&config, &trust, &SystemBackend)
            .resolve(&ConnectionId {
                source: Source::Workspace,
                path: "google".into(),
            })
            .expect("resolving");
        assert!(resolved.password_renewal.is_some());
        let engines = Engines::builtin().with_driver(Arc::new(Recorder(given.clone())));
        open_connection(
            resolved,
            &engines,
            OpenOptions {
                tunnels: Arc::new(TunnelPool::new()),
                known_hosts: KnownHosts {
                    team_files: Vec::new(),
                    user_file: None,
                    app_file: self.user().join("known_hosts"),
                },
                interaction: Arc::new(NoQuestions),
                password: None,
                read_only_session: false,
            },
            Arc::new(ResultStore::new()),
        )
        .await
        .map_err(|e| e.to_string())
        .expect("opening")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

struct NoQuestions;

#[async_trait]
impl spelaion_ssh::Interaction for NoQuestions {
    async fn confirm_unknown_host(&self, _host: &spelaion_ssh::HostInfo) -> bool {
        false
    }
    async fn ask_secret(&self, _request: &spelaion_ssh::SecretRequest) -> Option<Secret> {
        None
    }
}

fn renewed(given: &Arc<Mutex<Given>>) -> Vec<String> {
    given.lock().unwrap().renewed.clone()
}

#[tokio::test(start_paused = true)]
async fn a_cmd_token_is_run_again_and_the_session_stays_connected_past_an_hour() {
    let _turn = crate::serial::file_turn(module_path!());
    let workspace = Workspace::new("past-an-hour");
    let given = Arc::new(Mutex::new(Given::default()));
    let open = workspace.open(&given).await;

    // Connected with the command's first token; the check that the plugin takes renewals sends
    // it that same token, without running the command again.
    let first = given.lock().unwrap().connected.clone();
    assert_eq!(first.len(), 1);
    assert!(first[0].starts_with("ya29."), "{first:?}");
    assert_eq!(renewed(&given), first);

    tokio::time::sleep(RENEWAL).await;
    tokio::time::sleep(RENEWAL).await;
    // An hour and 40 minutes later: two new tokens, each from a run of its own.
    let tokens = renewed(&given);
    assert_eq!(tokens.len(), 3, "{tokens:?}");
    assert!(tokens.iter().all(|t| t.starts_with("ya29.") && t.len() > 5));
    assert_ne!(tokens[0], tokens[1]);
    assert_ne!(tokens[1], tokens[2]);
    assert_ne!(tokens[0], tokens[2]);
    assert_eq!(open.liveness().lost(), None);
    // The plugin connected once: renewing is not reconnecting.
    assert_eq!(given.lock().unwrap().connected.len(), 1);

    // Closed: nothing more is run for it.
    open.close().await;
    tokio::time::sleep(RENEWAL * 2).await;
    assert_eq!(renewed(&given).len(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_revoked_repository_runs_its_command_no_more() {
    let _turn = crate::serial::file_turn(module_path!());
    let workspace = Workspace::new("revoked");
    let given = Arc::new(Mutex::new(Given::default()));
    let open = workspace.open(&given).await;
    tokio::time::sleep(RENEWAL).await;
    assert_eq!(renewed(&given).len(), 2);

    TrustStore::update(&workspace.user(), |trust| trust.revoke(&workspace.repo())).unwrap();
    // Neither at the next renewal nor at any retry after it: the renewal is over. The session
    // stays open with its last token until Google refuses it.
    tokio::time::sleep(RENEWAL * 3).await;
    assert_eq!(renewed(&given).len(), 2);
    assert_eq!(open.liveness().lost(), None);
    open.close().await;
}
