//! The program a network profile runs before its route opens (`[before]`, ADR-076), with the
//! stand-in `tests/support/fake_before.rs`: when it runs and when it does not, what stops it,
//! and where what it writes may be seen. Nothing here needs a server: routes are opened without
//! logging in to a database.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use spelaion_config::{
    ConnectionId, ResolvedConnection, Resolver, Source, SystemBackend, TrustStore, TunnelPasswords,
    load,
};
use spelaion_core::{
    BEFORE_OUTPUT_MAX, BeforeError, Engines, FailureKind, OpenError, Route, RouteOptions, StepKind,
    StepStatus, TestOptions, TestReport, TestScope, TunnelPool, open_route, test_connection,
    test_network_profile,
};
use spelaion_ssh::{KnownHosts, NonInteractive, SshError};

/// A personal folder with a network profile that runs the stand-in, and a connection through it.
struct Setup {
    dir: PathBuf,
    tunnels: Arc<TunnelPool>,
}

fn quoted(text: &str) -> String {
    format!("'{text}'")
}

impl Setup {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("spelaion-before-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for folder in ["user/tunnels", "user/connections", "ran"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
        }
        Self {
            dir,
            tunnels: Arc::new(TunnelPool::new()),
        }
    }

    fn ran(&self) -> PathBuf {
        self.dir.join("ran")
    }

    /// The profile `vpn`: the stand-in in `mode`, and `route` (its other tables).
    fn profile(&self, mode: &str, texts: &[&str], timeout: u32, route: &str) {
        let args: Vec<String> = [self.ran().display().to_string().as_str(), mode]
            .into_iter()
            .chain(texts.iter().copied())
            .map(quoted)
            .collect();
        std::fs::write(
            self.dir.join("user/tunnels/vpn.toml"),
            format!(
                "schema_version = 1\n\n[before]\nprogram = {}\nargs = [{}]\ntimeout = {timeout}\n{route}",
                quoted(env!("CARGO_BIN_EXE_spelaion-test-fake-before")),
                args.join(", ")
            ),
        )
        .unwrap();
    }

    fn resolve(&self, port: u16, extra: &str) -> ResolvedConnection {
        std::fs::write(
            self.dir.join("user/connections/db.toml"),
            format!(
                "schema_version = 1\nengine = \"postgres\"\nhost = \"127.0.0.1\"\nport = {port}\ndatabase = \"app\"\nuser = \"app\"\ntunnel = \"vpn\"\n{extra}"
            ),
        )
        .unwrap();
        let config = load(None, &self.dir.join("user"));
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let trust = TrustStore::load(&self.dir.join("user")).unwrap();
        Resolver::new(&config, &trust, &SystemBackend)
            .resolve(&ConnectionId {
                source: Source::User,
                path: "db".into(),
            })
            .expect("resolving")
    }

    fn known_hosts(&self) -> KnownHosts {
        KnownHosts {
            team_files: Vec::new(),
            user_file: None,
            app_file: self.dir.join("user/known_hosts"),
        }
    }

    async fn route(&self, resolved: &ResolvedConnection) -> Result<Route, OpenError> {
        open_route(
            resolved,
            RouteOptions {
                tunnels: self.tunnels.clone(),
                known_hosts: self.known_hosts(),
                interaction: Arc::new(NonInteractive),
            },
        )
        .await
    }

    async fn test(&self, resolved: ResolvedConnection) -> TestReport {
        let options = TestOptions {
            scope: TestScope::Network,
            known_hosts: self.known_hosts(),
            interaction: Arc::new(NonInteractive),
            password: None,
            name: String::new(),
        };
        test_connection(
            Ok(resolved),
            &Engines::builtin(),
            options,
            &|_| {},
            std::future::pending(),
        )
        .await
    }

    fn runs(&self) -> usize {
        std::fs::read_to_string(self.ran().join("runs")).map_or(0, |runs| runs.lines().count())
    }

    /// Where the program's child listens, once it has started.
    async fn child(&self) -> SocketAddr {
        let started = Instant::now();
        loop {
            if let Ok(port) = std::fs::read_to_string(self.ran().join("child")) {
                return SocketAddr::from(([127, 0, 0, 1], port.parse().unwrap()));
            }
            assert!(started.elapsed() < Duration::from_secs(20), "no child");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        // A child still there sees this before its folder goes.
        let _ = std::fs::write(self.ran().join("release"), "");
        if let Ok(port) = std::fs::read_to_string(self.ran().join("child")) {
            let address = SocketAddr::from(([127, 0, 0, 1], port.parse().unwrap_or(1)));
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(5)
                && std::net::TcpStream::connect_timeout(&address, Duration::from_millis(200))
                    .is_ok()
            {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn listens(address: SocketAddr) -> bool {
    tokio::net::TcpStream::connect(address).await.is_ok()
}

/// Whether nothing listens there within a few seconds.
async fn gone(address: SocketAddr) -> bool {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(8) {
        if !listens(address).await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

fn before_error(result: Result<Route, OpenError>) -> BeforeError {
    match result {
        Err(OpenError::Before(error)) => error,
        Err(other) => panic!("another error: {other}"),
        Ok(_) => panic!("the route opened"),
    }
}

#[tokio::test]
async fn it_runs_once_for_a_route_and_again_when_the_route_is_opened_again() {
    let _turn = crate::serial::file_turn(module_path!());
    let setup = Setup::new("once");
    setup.profile("ok", &["--as=two words; $(no) %PATH%", ""], 30, "");
    let resolved = setup.resolve(5432, "");
    assert!(resolved.tunnel.is_none() && resolved.kubernetes.is_none());

    // Two openings at once: one run, waited for by both.
    let (one, two) = tokio::join!(setup.route(&resolved), setup.route(&resolved));
    let (one, two) = (one.unwrap(), two.unwrap());
    assert_eq!(setup.runs(), 1);
    // A direct route: the connection's own address.
    assert_eq!(
        (one.host.as_str(), one.port, one.forwarded),
        ("127.0.0.1", 5432, false)
    );

    // Each argument arrives as written: no shell read it.
    let args = std::fs::read_to_string(setup.ran().join("args")).unwrap();
    assert!(
        args.ends_with("ok\n--as=two words; $(no) %PATH%\n"),
        "{args}"
    );
    // It is not run from the folder the app was started from.
    let cwd = std::fs::read_to_string(setup.ran().join("cwd")).unwrap();
    assert_eq!(Some(PathBuf::from(cwd)), spelaion_config::home_dir());

    one.close().await;
    let three = setup.route(&resolved).await.unwrap();
    assert_eq!(setup.runs(), 1, "the route was still in use");
    two.close().await;
    three.close().await;
    setup.route(&resolved).await.unwrap().close().await;
    assert_eq!(setup.runs(), 2, "nothing used the route any more");
}

#[tokio::test]
async fn a_failure_stops_the_opening_and_only_the_person_sees_what_it_wrote() {
    let _turn = crate::serial::file_turn(module_path!());
    let setup = Setup::new("fail");
    setup.profile(
        "fail",
        &["sign in first", "token=abc123", "the password is hunter2!"],
        30,
        // A bastion that does not exist: it is never reached.
        "\n[[hops]]\nhost = \"127.0.0.1\"\nport = 1\nuser = \"ops\"\n",
    );
    let mut resolved = setup.resolve(5432, "");
    resolved.password =
        spelaion_config::Password::Value(spelaion_driver_api::Secret::new("hunter2!"));

    let error = before_error(setup.route(&resolved).await);
    assert!(
        matches!(&error, BeforeError::Exited { code: Some(3), .. }),
        "{error:?}"
    );
    for text in [error.to_string(), format!("{error:?}")] {
        assert!(text.contains("fake-before") && text.contains('3'), "{text}");
        assert!(!text.contains("sign in"), "{text}");
    }
    let shown = OpenError::Before(error).shown();
    assert!(shown.contains("sign in first"), "{shown}");
    assert!(
        !shown.contains("abc123") && !shown.contains("hunter2!"),
        "{shown}"
    );

    // The test shows it in the program's step, and does not go on.
    let report = setup.test(resolved).await;
    let (index, step) = report.failed().expect("a step failed");
    assert!(matches!(step.kind, StepKind::Before { .. }), "{step:?}");
    assert_eq!(step.failure.as_ref().unwrap().kind, FailureKind::Before);
    let output = step.output.as_deref().expect("what it wrote");
    assert!(output.contains("sign in first"), "{output}");
    assert!(
        report.steps[index + 1..]
            .iter()
            .all(|s| s.status == StepStatus::Skipped),
        "{:?}",
        report.steps
    );
    assert!(report.diagnostics.contains("sign in first"));
    for secret in ["abc123", "hunter2!"] {
        assert!(
            !report.diagnostics.contains(secret),
            "{}",
            report.diagnostics
        );
    }
}

#[tokio::test]
async fn what_it_writes_is_bounded() {
    let _turn = crate::serial::file_turn(module_path!());
    let setup = Setup::new("bounded");
    let long = "x".repeat(3_000);
    let texts: Vec<&str> = std::iter::repeat_n(long.as_str(), 8)
        .chain(["the end"])
        .collect();
    setup.profile("fail", &texts, 30, "");
    let error = before_error(setup.route(&setup.resolve(5432, "")).await);
    let output = error.output().expect("what it wrote").text();
    assert!(output.len() <= BEFORE_OUTPUT_MAX + 8, "{}", output.len());
    assert!(output.ends_with("the end"), "its end is what says why");
}

#[tokio::test]
async fn at_the_limit_it_is_stopped_with_what_it_started() {
    let _turn = crate::serial::file_turn(module_path!());
    let setup = Setup::new("limit");
    setup.profile("hang", &[], 3, "");
    let error = before_error(setup.route(&setup.resolve(5432, "")).await);
    assert!(matches!(&error, BeforeError::TimedOut { .. }), "{error:?}");
    assert!(error.to_string().contains("3 s"), "{error}");
    assert!(error.shown().contains("child started"), "{}", error.shown());
    assert!(gone(setup.child().await).await, "its child is still there");
}

#[tokio::test]
async fn a_cancelled_opening_and_the_apps_exit_stop_it_with_what_it_started() {
    let _turn = crate::serial::file_turn(module_path!());
    let setup = Setup::new("cancel");
    setup.profile("hang", &[], 60, "");
    let resolved = setup.resolve(5432, "");
    let child = tokio::select! {
        _ = setup.route(&resolved) => panic!("it never ends on its own"),
        child = setup.child() => child,
    };
    assert!(gone(child).await, "its child is still there after a cancel");

    std::fs::remove_file(setup.ran().join("child")).unwrap();
    let (opened, child) = tokio::join!(setup.route(&resolved), async {
        let child = setup.child().await;
        setup.tunnels.close_all().await;
        child
    });
    assert!(matches!(
        opened,
        Err(OpenError::Tunnel(SshError::Cancelled))
    ));
    assert!(gone(child).await, "its child is still there after the exit");
}

/// Two tabs of the same route: the second one waits for the first one's program, and ran it again
/// when the exit stopped it. Nothing was left to stop that one (SDB-826).
#[tokio::test]
async fn an_opening_that_waited_for_another_does_not_start_it_after_the_exit() {
    let _turn = crate::serial::file_turn(module_path!());
    let setup = Setup::new("second");
    setup.profile("hang", &[], 60, "");
    let resolved = setup.resolve(5432, "");
    let both = async { tokio::join!(setup.route(&resolved), setup.route(&resolved)) };
    let exit = async {
        setup.child().await;
        setup.tunnels.close_all().await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    tokio::select! {
        ((one, two), ()) = async { tokio::join!(both, exit) } => assert!(one.is_err() && two.is_err()),
        () = tokio::time::sleep(Duration::from_secs(20)) => panic!("one of them went on after the exit"),
    }
    assert_eq!(setup.runs(), 1);
}

/// A program that brings a VPN up leaves a process running: the route opens without waiting for
/// that process, which goes on when the route closes, and it does not keep the MCP server or the
/// CLI from ending either (their runtime waits for the reads it has pending).
#[test]
fn what_it_leaves_running_stays_and_is_not_waited_for() {
    let _turn = crate::serial::file_turn(module_path!());
    let setup = Setup::new("leave");
    setup.profile("leave", &[], 30, "");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let started = Instant::now();
    let child = runtime.block_on(async {
        let route = setup.route(&setup.resolve(5432, "")).await.unwrap();
        let child = setup.child().await;
        route.close().await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        child
    });
    drop(runtime);
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    assert!(
        std::net::TcpStream::connect(child).is_ok(),
        "what it left running was stopped"
    );
}

#[tokio::test]
async fn the_test_runs_it_for_its_own_route_and_shows_what_it_wrote() {
    let _turn = crate::serial::file_turn(module_path!());
    let setup = Setup::new("test");
    setup.profile("ok", &["signed in"], 30, "");
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let resolved = setup.resolve(listener.local_addr().unwrap().port(), "");
    let route = setup.route(&resolved).await.unwrap();
    let report = setup.test(resolved.clone()).await;
    assert!(report.ok, "{}", report.diagnostics);
    assert_eq!(setup.runs(), 2, "a test shares no route");
    let step = &report.steps[1];
    assert!(
        matches!(step.kind, StepKind::Before { .. }),
        "{:?}",
        report.steps
    );
    assert_eq!(step.output.as_deref(), Some("signed in"));
    assert!(matches!(report.steps[2].kind, StepKind::Target { .. }));
    route.close().await;

    // The profile alone, from its editor: nothing is opened after it.
    let config = load(None, &setup.dir.join("user"));
    let trust = TrustStore::load(&setup.dir.join("user")).unwrap();
    let draft = spelaion_config::TunnelDraft::from_entry(&config.tunnels[0]);
    let tunnel = Resolver::new(&config, &trust, &SystemBackend).resolve_tunnel_draft(&draft);
    let report = test_network_profile(
        tunnel,
        TunnelPasswords::default(),
        &setup.known_hosts(),
        Arc::new(NonInteractive),
        &|_| {},
        std::future::pending(),
    )
    .await;
    assert!(report.ok, "{}", report.diagnostics);
    assert_eq!(report.steps.len(), 2, "{:?}", report.steps);
    assert_eq!(setup.runs(), 3);
}

/// Before a `kubectl port-forward` too, once for all the connections that share it.
#[tokio::test]
async fn it_runs_before_kubectl() {
    let _turn = crate::serial::file_turn(module_path!());
    let setup = Setup::new("kube");
    let kube = |mode: &str| {
        setup.profile(
            mode,
            &[],
            30,
            &format!(
                "\n[kubernetes]\nresource = \"svc/db\"\nkubeconfig = {}\nkubectl = {}\n",
                quoted(&setup.ran().join("kubeconfig").display().to_string()),
                quoted(env!("CARGO_BIN_EXE_spelaion-test-fake-kubectl")),
            ),
        );
    };
    kube("fail");
    before_error(setup.route(&setup.resolve(5432, "")).await);
    kube("ok");
    let resolved = setup.resolve(5432, "");
    let one = setup.route(&resolved).await.unwrap();
    let two = setup.route(&resolved).await.unwrap();
    assert!(one.forwarded && two.forwarded);
    assert_eq!(setup.runs(), 2, "one failed and one opened the route");
    one.close().await;
    two.close().await;
}

/// The folder is asked again once the program is found: a name on the `PATH` may lead into the
/// repository, which no reading of the file can tell.
#[tokio::test]
async fn a_repositorys_own_file_is_never_started_wherever_it_is_found() {
    let _turn = crate::serial::file_turn(module_path!());
    let setup = Setup::new("inside");
    setup.profile("ok", &[], 30, "");
    let mut resolved = setup.resolve(5432, "");
    let program = Path::new(env!("CARGO_BIN_EXE_spelaion-test-fake-before"));
    let before = resolved.before.as_mut().unwrap();
    before.folder = program.parent().map(Path::to_path_buf);
    let error = before_error(setup.route(&resolved).await);
    assert!(
        matches!(error, BeforeError::InsideRepository { .. }),
        "{error:?}"
    );
    assert_eq!(setup.runs(), 0);

    let before = resolved.before.as_mut().unwrap();
    before.program = spelaion_config::BeforeProgram::OnPath("spelaion-no-such-program".into());
    let error = before_error(setup.route(&resolved).await);
    assert!(matches!(error, BeforeError::Missing { .. }), "{error:?}");
}
