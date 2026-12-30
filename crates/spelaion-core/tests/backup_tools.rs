//! What stops a vendor's tool and everything it started (SDB-830), with the stand-in
//! `tests/support/fake_tool.rs` in the place of `pg_dump`: a cancel, and the app's end. Nothing
//! here needs a server: the stand-in connects to none.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use spelaion_config::{
    ConnectionId, ResolvedConnection, Resolver, Source, SystemBackend, TrustStore, load,
};
use spelaion_core::backup::{
    BackupError, DumpOptions, DumpRequest, DumpSummary, MysqlDumpOptions, PgDumpOptions, PgFormat,
    ToolSource, run_dump, stop_running_tools,
};
use spelaion_core::{JobCancel, RouteOptions, TunnelPool};
use spelaion_ssh::{KnownHosts, NonInteractive};

/// The folder of the test that starts this binary again as the app.
const APP: &str = "SPELAION_TEST_APP_THAT_ENDS";

/// `stop_running_tools` stops every tool of this process: the tests that run one here take turns.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Setup {
    dir: PathBuf,
}

impl Setup {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "spelaion-backup-tools-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for folder in ["user/connections", "tools", "out"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
        }
        std::fs::write(
            dir.join("user/connections/pg.toml"),
            "schema_version = 1\nname = \"pg\"\nengine = \"postgres\"\nhost = \"127.0.0.1\"\n\
             port = 1\ndatabase = \"shop\"\nuser = \"ana\"\n",
        )
        .unwrap();
        std::fs::copy(
            env!("CARGO_BIN_EXE_spelaion-test-fake-tool"),
            dir.join("tools")
                .join(format!("pg_dump{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
        Self { dir }
    }

    fn out(&self) -> PathBuf {
        self.dir.join("out")
    }

    /// Where the tool's worker listens, once it has started.
    async fn worker(&self) -> SocketAddr {
        let port = self.out().join("worker");
        let started = Instant::now();
        while !port.exists() {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "the tool never started its worker"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let port: u16 = std::fs::read_to_string(port).unwrap().parse().unwrap();
        ([127, 0, 0, 1], port).into()
    }

    /// What is left of the backup.
    fn left(&self) -> Vec<String> {
        std::fs::read_dir(self.out())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "worker" && name != "arguments")
            .collect()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn resolve(dir: &Path) -> ResolvedConnection {
    let config = load(None, &dir.join("user"));
    assert!(config.problems.is_empty(), "{:?}", config.problems);
    let trust = TrustStore::load(&dir.join("user")).unwrap();
    Resolver::new(&config, &trust, &SystemBackend)
        .resolve(&ConnectionId {
            source: Source::User,
            path: "pg".into(),
        })
        .expect("resolving")
}

/// A backup in directory format, which the stand-in never ends.
async fn dump(dir: PathBuf, cancel: Arc<JobCancel>) -> Result<DumpSummary, BackupError> {
    let options = PgDumpOptions {
        format: PgFormat::Directory,
        ..PgDumpOptions::default()
    };
    dump_with(dir, "", DumpOptions::Postgres(options), cancel).await
}

async fn dump_with(
    dir: PathBuf,
    extra_args: &str,
    options: DumpOptions,
    cancel: Arc<JobCancel>,
) -> Result<DumpSummary, BackupError> {
    let request = DumpRequest {
        tools: ToolSource::Folder(dir.join("tools")),
        folder: dir.join("out"),
        name_pattern: "shop".into(),
        extra_args: extra_args.into(),
        options,
    };
    let route = RouteOptions {
        tunnels: Arc::new(TunnelPool::new()),
        known_hosts: KnownHosts {
            team_files: Vec::new(),
            user_file: None,
            app_file: dir.join("user/known_hosts"),
        },
        interaction: Arc::new(NonInteractive),
    };
    run_dump(
        &resolve(&dir),
        None,
        route,
        &request,
        None,
        &cancel,
        &|_| {},
    )
    .await
}

fn listens(worker: SocketAddr) -> bool {
    std::net::TcpStream::connect_timeout(&worker, Duration::from_millis(500)).is_ok()
}

/// SDB-863: `-W` in the extra arguments leaves no backup unmade and nothing waiting for an answer.
/// The tool starts, and the last thing it is told about a password is not to ask for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_postgresql_tool_told_to_ask_for_a_password_starts_and_does_not_ask() {
    let _turn = crate::serial::file_turn(module_path!());
    let _alone = ONE_AT_A_TIME.lock().await;
    let setup = Setup::new("asks");
    let cancel = Arc::new(JobCancel::new());
    let options = PgDumpOptions {
        format: PgFormat::Directory,
        ..PgDumpOptions::default()
    };
    let (dir, stop) = (setup.dir.clone(), cancel.clone());
    let backup = tokio::spawn(async move {
        dump_with(dir, "--verbose -W", DumpOptions::Postgres(options), stop).await
    });
    setup.worker().await;
    let given = std::fs::read_to_string(setup.out().join("arguments")).unwrap();
    let last = given
        .lines()
        .rfind(|arg| ["-W", "--no-password"].contains(arg));
    assert!(given.lines().any(|arg| arg == "-W"), "{given}");
    assert_eq!(last, Some("--no-password"), "{given}");
    cancel.cancel().await;
    let ended = backup.await.unwrap();
    assert!(matches!(ended, Err(BackupError::Cancelled)), "{ended:?}");
}

/// SDB-841: MySQL's has no option that takes it back.
#[tokio::test]
async fn a_mysql_tool_told_to_ask_for_a_password_never_starts() {
    let _turn = crate::serial::file_turn(module_path!());
    let _alone = ONE_AT_A_TIME.lock().await;
    let setup = Setup::new("asks-mysql");
    let connection = setup.dir.join("user/connections/pg.toml");
    let mysql = std::fs::read_to_string(&connection)
        .unwrap()
        .replace("\"postgres\"", "\"mysql\"");
    std::fs::write(&connection, mysql).unwrap();
    let tool = |name: &str| {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        setup.dir.join("tools").join(file)
    };
    std::fs::rename(tool("pg_dump"), tool("mysqldump")).unwrap();
    let options = MysqlDumpOptions {
        include_views: true,
        ..MysqlDumpOptions::default()
    };
    let asked = dump_with(
        setup.dir.clone(),
        "--verbose -p",
        DumpOptions::Mysql(options),
        Arc::new(JobCancel::new()),
    );
    let refused = tokio::time::timeout(Duration::from_secs(30), asked)
        .await
        .expect("it waits for a password")
        .unwrap_err();
    assert!(
        matches!(&refused, BackupError::Invalid(why) if why.starts_with("-p makes mysqldump ask")),
        "{refused}"
    );
    assert!(setup.left().is_empty());
}

/// A killed process may keep its port a moment more.
async fn assert_gone(worker: SocketAddr) {
    let stopped = Instant::now();
    while listens(worker) {
        assert!(
            stopped.elapsed() < Duration::from_secs(5),
            "what the tool started goes on"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_stops_the_tool_and_what_it_started() {
    let _turn = crate::serial::file_turn(module_path!());
    let _alone = ONE_AT_A_TIME.lock().await;
    let setup = Setup::new("cancel");
    let cancel = Arc::new(JobCancel::new());
    let backup = tokio::spawn(dump(setup.dir.clone(), cancel.clone()));
    let worker = setup.worker().await;
    assert!(listens(worker));
    cancel.cancel().await;
    let ended = backup.await.unwrap();
    assert!(matches!(ended, Err(BackupError::Cancelled)), "{ended:?}");
    assert_gone(worker).await;
    assert_eq!(setup.left(), [] as [&str; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_apps_end_stops_the_tools_that_run() {
    let _turn = crate::serial::file_turn(module_path!());
    let _alone = ONE_AT_A_TIME.lock().await;
    let setup = Setup::new("stop");
    let backup = tokio::spawn(dump(setup.dir.clone(), Arc::new(JobCancel::new())));
    let worker = setup.worker().await;
    stop_running_tools().await;
    assert_gone(worker).await;
    // It reads as stopped, not as a tool that failed or, worse, that finished.
    let ended = backup.await.unwrap();
    assert!(matches!(ended, Err(BackupError::Cancelled)), "{ended:?}");
    assert_eq!(setup.left(), [] as [&str; 0]);
}

/// Starts this binary again as an app that ends in the middle of a backup, as `how` says.
async fn end_an_app(name: &str, how: &str) {
    let setup = Setup::new(name);
    let status = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "backup_tools::an_app_that_ends_in_a_backup",
            "--ignored",
        ])
        .env(APP, &setup.dir)
        .env("SPELAION_TEST_APP_ENDS", how)
        .stdout(Stdio::null())
        .status()
        .await
        .unwrap();
    assert_eq!(status.code(), Some(APP_ENDED));
    assert_gone(setup.worker().await).await;
}

const APP_ENDED: i32 = 7;

/// As the desktop's exit does: it stops them, and the process ends without dropping anything.
#[tokio::test(flavor = "multi_thread")]
async fn no_tool_goes_on_after_the_app_quits() {
    let _turn = crate::serial::file_turn(module_path!());
    end_an_app("quit", "quit").await;
}

/// The way to the installer of an update ends the process with no time for anything. Only on
/// Windows, where an update does so.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn no_tool_goes_on_after_an_update_ends_the_app() {
    let _turn = crate::serial::file_turn(module_path!());
    end_an_app("update", "at once").await;
}

/// Not a test: the app of the ones above, in a process of its own.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "started by the tests of this file"]
async fn an_app_that_ends_in_a_backup() {
    let _turn = crate::serial::file_turn(module_path!());
    let Some(dir) = std::env::var_os(APP).map(PathBuf::from) else {
        return;
    };
    tokio::spawn(dump(dir.clone(), Arc::new(JobCancel::new())));
    while !dir.join("out/worker").exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    if std::env::var("SPELAION_TEST_APP_ENDS").is_ok_and(|how| how == "quit") {
        stop_running_tools().await;
    }
    std::process::exit(APP_ENDED);
}
