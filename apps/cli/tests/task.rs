//! Saved tasks end to end (ADR-089) with a real PostgreSQL: a task saved as the app saves it
//! runs from the core as the app's Tasks view starts it and from the real `spelaiondb` binary,
//! writes the same file both times, and its history shows both runs. Without
//! `SPELAION_TEST_PG` these tests are skipped, which does not count as tested.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use spelaion_config::{ConnectionId, Source};
#[cfg(unix)]
use spelaion_core::backup::{DumpOptions, PgDumpOptions};
use spelaion_core::task::{
    self, ExportSettings, ExportSource, ExportTask, Questions, RunFileTask, TaskConnection,
    TaskDocument, TaskEnv, TaskOutcome, TaskRequest, TaskRunState,
};
#[cfg(unix)]
use spelaion_core::task::{TaskDumpRequest, TaskTools};
use spelaion_core::{CsvOptions, ExportFormat, JsonOptions, SqlOptions, TextEncoding};
use spelaion_core::{Engines, FileNamePattern, JobCancel, TunnelPool};
use spelaion_store::{Store, TaskOrigin};

const BIN: &str = env!("CARGO_BIN_EXE_spelaiondb");

struct Fixture {
    base: PathBuf,
}

impl Fixture {
    /// A personal folder with a PostgreSQL connection whose password the configuration
    /// resolves by running a command (so no process environment is changed), or asks for.
    fn new(name: &str, address: &str) -> Self {
        let base = std::env::temp_dir().join(format!("sdb-task-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("user/connections")).unwrap();
        let (host, port) = address.rsplit_once(':').unwrap();
        let connection = |name: &str, password: &str| {
            format!(
                "schema_version = 1\nname = '{name}'\nengine = 'postgres'\nhost = '{host}'\nport = {port}\nuser = 'spelaion'\ndatabase = 'spelaion'\npassword = {{ secret = '{password}' }}\n"
            )
        };
        std::fs::write(
            base.join("user/connections/numbers.toml"),
            connection("Numbers", "cmd:echo spelaion"),
        )
        .unwrap();
        std::fs::write(
            base.join("user/connections/asks.toml"),
            connection("Asks", "prompt"),
        )
        .unwrap();
        Self { base }
    }

    fn user(&self) -> PathBuf {
        self.base.join("user")
    }

    fn change_numbers(&self, change: impl FnOnce(String) -> String) {
        let file = self.user().join("connections/numbers.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, change(text)).unwrap();
    }

    /// The password of `Numbers` is what `program` prints, from now on.
    fn password_from(&self, program: &str) {
        self.change_numbers(|text| {
            assert!(text.contains("cmd:echo spelaion"));
            text.replace("cmd:echo spelaion", &format!("cmd:{program}"))
        });
    }

    /// `Numbers` is reached through `kubectl`, a program of the test.
    #[cfg(unix)]
    fn through_kubernetes(&self, kubectl: &Path) {
        self.change_numbers(|text| {
            format!(
                "{text}\n[kubernetes]\nresource = 'service/db'\nkubectl = '{}'\n",
                kubectl.display()
            )
        });
    }

    fn out(&self) -> PathBuf {
        self.base.join("out")
    }

    fn store(&self) -> Store {
        Store::open(&spelaion_config::state_db(&self.user())).unwrap()
    }

    /// Saves a task as the app's "Save as task…" does: checked, with the connection's
    /// resolved secrets as the judge of what it may hold.
    fn save(&self, name: &str, connection: &str, request: TaskRequest) -> i64 {
        let connection = TaskConnection {
            folder: None,
            id: connection.into(),
            open_folders: Vec::new(),
        };
        let (resolved, _) = task::resolve_connection(&self.user(), &connection).unwrap();
        let document = TaskDocument::new(connection, request);
        task::save_task(
            &self.store(),
            None,
            name,
            "Exports",
            &document,
            &task::secrets_of(&resolved, None),
        )
        .unwrap()
    }

    /// The app's environment for a run: its tunnels, its dialogs (none answered here) and the
    /// password its dialog asked for, if any.
    fn app(&self, password: Option<&str>) -> TaskEnv {
        TaskEnv {
            user_dir: self.user(),
            engines: Arc::new(Engines::builtin()),
            tunnels: Arc::new(TunnelPool::new()),
            interaction: Arc::new(spelaion_ssh::NonInteractive),
            password: password.map(spelaion_driver_api::Secret::new),
            questions: Questions::Ask,
            tools: None,
        }
    }

    fn cli(&self, args: &[&str]) -> Output {
        Command::new(BIN)
            .args(args)
            .env("SPELAION_USER_DIR", self.user())
            .output()
            .unwrap()
    }

    fn cli_ok(&self, args: &[&str]) -> String {
        let out = self.cli(args);
        assert!(
            out.status.success(),
            "spelaiondb {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn export_numbers(folder: &Path) -> TaskRequest {
    TaskRequest::Export(ExportTask {
        source: ExportSource::Query {
            sql: "select n, 'row ' || n as label from generate_series(1, 2500) as n order by n"
                .into(),
        },
        settings: ExportSettings {
            format: ExportFormat::Csv,
            header: true,
            csv: CsvOptions::default(),
            encoding: TextEncoding::Utf8,
            gzip: false,
            sql: SqlOptions::default(),
            json: JsonOptions::default(),
            columns: None,
        },
        folder: folder.to_path_buf(),
        names: FileNamePattern {
            pattern: "numbers".into(),
            ..FileNamePattern::default()
        },
    })
}

async fn run_from_app(id: i64, env: &TaskEnv, confirmed: bool) -> TaskOutcome {
    task::run_task(
        id,
        TaskOrigin::App,
        env,
        confirmed,
        &JobCancel::new(),
        &|_| {},
    )
    .await
    .unwrap()
}

fn test_pg() -> Option<String> {
    let address = std::env::var("SPELAION_TEST_PG").ok();
    if address.is_none() {
        eprintln!("SPELAION_TEST_PG not set: saved tasks not tested");
    }
    address
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_task_runs_the_same_from_the_app_and_the_cli_and_its_history_shows_both() {
    let Some(address) = test_pg() else { return };
    let fx = Fixture::new("export", &address);
    let id = fx.save("Weekly numbers", "~/numbers", export_numbers(&fx.out()));

    // From the app: the run the Tasks view's Run starts.
    match run_from_app(id, &fx.app(None), false).await {
        TaskOutcome::Ran {
            state: TaskRunState::Succeeded,
            summary,
            ..
        } => assert!(summary.starts_with("2500 rows"), "{summary}"),
        other => panic!("the app's run: {other:?}"),
    }
    // From the command line, by name in any case, as a scheduler would call it.
    let printed = fx.cli_ok(&["task", "run", "weekly NUMBERS"]);
    assert!(printed.starts_with("2500 rows"), "{printed}");

    // The same file twice, the second never over the first.
    let first = std::fs::read_to_string(fx.out().join("numbers.csv")).unwrap();
    let second = std::fs::read_to_string(fx.out().join("numbers (2).csv")).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.lines().count(), 2501);
    assert_eq!(first.lines().next(), Some("n,label"));

    // Its history shows both runs, newest first, from the store and from the CLI.
    let runs = task::task_runs(&fx.store(), id, 10).unwrap();
    let seen: Vec<_> = runs.iter().map(|r| (r.origin, r.state)).collect();
    assert_eq!(
        seen,
        [
            (TaskOrigin::Cli, TaskRunState::Succeeded),
            (TaskOrigin::App, TaskRunState::Succeeded)
        ]
    );
    let history = fx.cli_ok(&["task", "history", "Weekly numbers", "--log"]);
    let entries: Vec<&str> = history.lines().filter(|l| l.starts_with('[')).collect();
    assert_eq!(entries.len(), 2, "{history}");
    assert!(entries[0].contains("cli · succeeded"), "{history}");
    assert!(entries[1].contains("app · succeeded"), "{history}");
    assert!(
        history.contains("started from the command line"),
        "{history}"
    );
    assert!(history.contains("started from the app"), "{history}");
    let listed = fx.cli_ok(&["task", "list"]);
    assert!(
        listed.contains("Exports/Weekly numbers — export on ~/numbers — last run"),
        "{listed}"
    );
}

/// A scheduler that ends the program (`timeout`, for one) cancels the run as Ctrl+C does
/// (SDB-830): it is recorded so, and leaves no file.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_is_told_to_end_is_cancelled() {
    let Some(address) = test_pg() else { return };
    let fx = Fixture::new("end", &address);
    let mut export = export_numbers(&fx.out());
    if let TaskRequest::Export(ExportTask { source, .. }) = &mut export {
        *source = ExportSource::Query {
            sql: "select n, pg_sleep(60) from generate_series(1, 5) as n".into(),
        };
    }
    let id = fx.save("Slow numbers", "~/numbers", export);
    let mut run = Command::new(BIN)
        .args(["task", "run", "Slow numbers"])
        .env("SPELAION_USER_DIR", fx.user())
        .spawn()
        .unwrap();
    // Its file is made once the query is sent; the signal is attended to long before.
    let writes = || std::fs::read_dir(fx.out()).is_ok_and(|mut files| files.next().is_some());
    let started = std::time::Instant::now();
    while !writes() && started.elapsed().as_secs() < 10 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let told = Command::new("kill")
        .args(["-TERM", &run.id().to_string()])
        .status()
        .unwrap();
    assert!(told.success());
    let ended = run.wait().unwrap();
    assert_eq!(ended.code(), Some(1), "it ends by itself: {ended:?}");
    let states: Vec<_> = task::task_runs(&fx.store(), id, 10)
        .unwrap()
        .iter()
        .map(|r| r.state)
        .collect();
    assert_eq!(states, [TaskRunState::Cancelled]);
    assert!(!writes(), "a file was left");
}

/// A message of PostgreSQL's protocol: its kind, its length and its body.
fn framed(kind: u8, body: &[u8]) -> Vec<u8> {
    let length = (body.len() as u32 + 4).to_be_bytes();
    [&[kind], &length[..], body].concat()
}

/// A server that lets a session in and then answers nothing: neither a query nor a cancel.
struct StuckServer {
    address: String,
    /// How many times a session asked it something it did not answer.
    asked: Arc<AtomicUsize>,
}

impl StuckServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let asked = Arc::new(AtomicUsize::new(0));
        let counts = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let counts = counts.clone();
                std::thread::spawn(move || Self::serve(stream, &counts));
            }
        });
        Self { address, asked }
    }

    /// PostgreSQL's protocol up to the end of the login; then it only reads.
    fn serve(mut stream: TcpStream, asked: &AtomicUsize) -> Option<()> {
        const SSL_REQUEST: u32 = 80_877_103;
        const CANCEL_REQUEST: u32 = 80_877_102;
        let message = |stream: &mut TcpStream| {
            let mut length = [0; 4];
            stream.read_exact(&mut length).ok()?;
            let mut body = vec![0; (u32::from_be_bytes(length) as usize).checked_sub(4)?];
            stream.read_exact(&mut body).ok()?;
            Some(body)
        };
        loop {
            let first = message(&mut stream)?;
            match u32::from_be_bytes(first.get(..4)?.try_into().ok()?) {
                SSL_REQUEST => stream.write_all(b"N").ok()?,
                CANCEL_REQUEST => break,
                _ => {
                    stream.write_all(&framed(b'R', b"\0\0\0\0")).ok()?;
                    let login = [
                        framed(b'S', b"server_version\x0017.0\0"),
                        framed(b'S', b"client_encoding\0UTF8\0"),
                        framed(b'K', b"\0\0\0\x01\0\0\0\x01"),
                        framed(b'Z', b"I"),
                    ];
                    stream.write_all(&login.concat()).ok()?;
                    break;
                }
            }
        }
        // Its version is what opening a session asks: the text of one column.
        let version = |kind: u8| match kind {
            b'P' => framed(b'1', b""),
            b'D' => {
                let mut column = b"\0\x01version\0".to_vec();
                column.extend([
                    0, 0, 0, 0, 0, 0, 0, 0, 0, 25, 255, 255, 255, 255, 255, 255, 0, 0,
                ]);
                [framed(b't', b"\0\0"), framed(b'T', &column)].concat()
            }
            b'B' => framed(b'2', b""),
            b'E' => {
                let text = b"PostgreSQL 17.0";
                let row = [b"\0\x01\0\0\0", &[text.len() as u8][..], text].concat();
                [framed(b'D', &row), framed(b'C', b"SELECT 1\0")].concat()
            }
            b'C' => framed(b'3', b""),
            b'S' => framed(b'Z', b"I"),
            _ => Vec::new(),
        };
        let mut open = true;
        let mut kind = [0];
        while stream.read_exact(&mut kind).is_ok() {
            let body = message(&mut stream)?;
            open &= kind[0] != b'P' || String::from_utf8_lossy(&body).contains("select version()");
            if open {
                stream.write_all(&version(kind[0])).ok()?;
            } else {
                asked.fetch_add(1, Ordering::SeqCst);
            }
        }
        // The cancel's connection stays open too.
        std::thread::sleep(Duration::from_secs(600));
        Some(())
    }
}

/// `spelaiondb task run` in a program that can be told to stop, as a terminal or a scheduler does.
struct Told(Child);

/// As in a small server or container: what holds the runtime's one thread holds everything.
const ONE_CORE: [(&str, &str); 1] = [("TOKIO_WORKER_THREADS", "1")];

impl Told {
    #[cfg(unix)]
    fn run(fx: &Fixture, task: &str, said: Stdio) -> Self {
        let run = Command::new(BIN)
            .args(["task", "run", task])
            .env("SPELAION_USER_DIR", fx.user())
            .envs(ONE_CORE)
            .stderr(said)
            .spawn();
        Self(run.unwrap())
    }

    /// Ends it as `kill` and `timeout` do.
    #[cfg(unix)]
    fn stop(&mut self) {
        assert!(signalled("-TERM", &self.0.id().to_string()));
    }

    /// In a console of its own, without a window, which PowerShell shares and presses Ctrl+C in:
    /// the only one that hears it, since PowerShell stops listening once the run has started.
    #[cfg(windows)]
    fn run(fx: &Fixture, task: &str, said: Stdio) -> Self {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$keys = Add-Type -Name Keys -Namespace Test -PassThru -MemberDefinition @'
[DllImport("kernel32.dll")] public static extern bool GenerateConsoleCtrlEvent(uint key, uint group);
[DllImport("kernel32.dll")] public static extern bool SetConsoleCtrlHandler(IntPtr handler, bool ignore);
'@
[void]$keys::SetConsoleCtrlHandler([IntPtr]::Zero, $false)
$start = New-Object Diagnostics.ProcessStartInfo $env:TEST_PROGRAM, $env:TEST_ARGUMENTS
$start.UseShellExecute = $false
$run = [Diagnostics.Process]::Start($start)
[void]$keys::SetConsoleCtrlHandler([IntPtr]::Zero, $true)
while ($null -ne [Console]::In.ReadLine()) { [void]$keys::GenerateConsoleCtrlEvent(0, 0) }
$run.WaitForExit()
exit $run.ExitCode
"#;
        let run = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .env("TEST_PROGRAM", BIN)
            .env("TEST_ARGUMENTS", format!("task run \"{task}\""))
            .env("SPELAION_USER_DIR", fx.user())
            .envs(ONE_CORE)
            .stdin(Stdio::piped())
            .stderr(said)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        Self(run.unwrap())
    }

    #[cfg(windows)]
    fn stop(&mut self) {
        let keyboard = self.0.stdin.as_mut().unwrap();
        keyboard.write_all(b"ctrl+c\n").unwrap();
        keyboard.flush().unwrap();
    }

    /// Its exit code, or `None` if it has not ended after `limit`.
    fn ends_within(mut self, limit: Duration) -> Option<i32> {
        drop(self.0.stdin.take());
        let started = Instant::now();
        while started.elapsed() < limit {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status.code();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }
}

impl Drop for Told {
    /// A test that failed leaves nothing running, which would hold its folder.
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            #[cfg(windows)]
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &self.0.id().to_string()])
                .output();
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// A task that got to its query on a server that lets it in and then answers nothing.
struct Stuck {
    _server: StuckServer,
    fx: Fixture,
    id: i64,
    run: Told,
}

impl Stuck {
    /// `None` without PostgreSQL's plugin, which is not tested then.
    fn start(name: &str, said: Stdio) -> Option<Self> {
        if std::env::var_os("SPELAION_DEV_PLUGIN_POSTGRES").is_none() {
            eprintln!("SPELAION_DEV_PLUGIN_POSTGRES not set: a stuck server not tested");
            return None;
        }
        let server = StuckServer::start();
        let fx = Fixture::new(name, &server.address);
        let id = fx.save("Stuck numbers", "~/numbers", export_numbers(&fx.out()));
        let run = Told::run(&fx, "Stuck numbers", said);
        wait_until("it gets to its query", || {
            server.asked.load(Ordering::SeqCst) > 0
        });
        Some(Self {
            _server: server,
            fx,
            id,
            run,
        })
    }

    /// It ends within `limit`, with an error, and leaves no doubt of how it ended and no file.
    fn ends_within(self, limit: Duration) {
        let ended = self.run.ends_within(limit);
        assert_eq!(ended, Some(1), "it goes on, or says it went well");
        let run = only_run(&self.fx, self.id);
        assert_eq!(run.state, TaskRunState::Cancelled);
        assert!(run.summary.contains("was left"), "{}", run.summary);
        let left: Vec<_> = std::fs::read_dir(self.fx.out())
            .unwrap()
            .flatten()
            .collect();
        assert!(left.is_empty(), "a file was left: {left:?}");
    }
}

fn only_run(fx: &Fixture, id: i64) -> task::TaskRun {
    let mut runs = task::task_runs(&fx.store(), id, 10).unwrap();
    assert_eq!(runs.len(), 1);
    runs.remove(0)
}

fn wait_until(what: &str, mut happens: impl FnMut() -> bool) {
    let started = Instant::now();
    while !happens() {
        assert!(started.elapsed().as_secs() < 60, "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Longer than what counts as being told once, and shorter than what a run is given to stop.
const AGAIN: Duration = Duration::from_millis(1_500);

#[test]
fn a_run_told_to_end_does_not_wait_for_ever_for_a_stuck_server() {
    let Some(mut stuck) = Stuck::start("stuck", Stdio::inherit()) else {
        return;
    };
    let told = Instant::now();
    stuck.run.stop();
    // `timeout` says it twice in a row, which is once: the run still has its time to stop.
    std::thread::sleep(Duration::from_millis(300));
    stuck.run.stop();
    stuck.ends_within(Duration::from_secs(20));
    let took = told.elapsed();
    assert!(took >= Duration::from_secs(6), "left after {took:?}");
}

#[test]
fn a_run_told_to_end_twice_does_not_wait_for_a_stuck_server() {
    let Some(mut stuck) = Stuck::start("stuck-twice", Stdio::inherit()) else {
        return;
    };
    stuck.run.stop();
    std::thread::sleep(AGAIN);
    stuck.run.stop();
    // What is left of the time it is given when it is told once.
    stuck.ends_within(Duration::from_secs(6) - AGAIN);
}

/// `task run … 2>&1 | tee log`: Ctrl+C ends `tee` too.
#[test]
fn a_run_told_to_end_stops_also_when_nobody_reads_what_it_says_any_more() {
    let Some(mut stuck) = Stuck::start("no-reader", Stdio::piped()) else {
        return;
    };
    drop(stuck.run.0.stderr.take());
    stuck.run.stop();
    std::thread::sleep(AGAIN);
    stuck.run.stop();
    stuck.ends_within(Duration::from_secs(15));
}

/// How long the programs of these tests go on if nobody stops them; then they leave a file.
const GOES_ON: Duration = Duration::from_secs(12);

/// The password of a connection comes from a program that takes its time: a task that uses it,
/// the file that says that the program runs, and the one it leaves if it goes on.
fn slow_password(fx: &Fixture) -> (i64, PathBuf, PathBuf) {
    let id = fx.save("Slow password", "~/numbers", export_numbers(&fx.out()));
    let (started, late) = (fx.base.join("started"), fx.base.join("late"));
    let seconds = GOES_ON.as_secs();
    let program = if cfg!(windows) {
        format!(
            "echo on> {} & ping -n {} 127.0.0.1 >nul & echo late> {}",
            started.display(),
            seconds + 1,
            late.display()
        )
    } else {
        format!(
            "echo on > {}; sleep {seconds}; echo late > {}",
            started.display(),
            late.display()
        )
    };
    fx.password_from(&program);
    (id, started, late)
}

/// The app goes on after its Cancel, so nothing else would stop that program (SDB-855).
#[tokio::test]
async fn a_task_cancelled_in_the_app_leaves_no_password_program() {
    let fx = Fixture::new("slow-password-app", "127.0.0.1:1");
    let (id, started, late) = slow_password(&fx);
    let (env, cancel) = (fx.app(None), JobCancel::new());
    let run = task::run_task(id, TaskOrigin::App, &env, false, &cancel, &|_| {});
    let stop = async {
        while !started.exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        cancel.cancel().await;
        Instant::now()
    };
    let both = async { tokio::join!(run, stop) };
    let (outcome, since) = tokio::time::timeout(Duration::from_secs(60), both)
        .await
        .expect("the run waited");
    assert!(outcome.is_ok());
    assert_eq!(only_run(&fx, id).state, TaskRunState::Cancelled);
    let rest = (GOES_ON + Duration::from_secs(2)).saturating_sub(since.elapsed());
    tokio::time::sleep(rest).await;
    assert!(!late.exists(), "the program went on");
}

#[test]
fn a_run_told_to_end_does_not_wait_for_a_password_nor_leaves_its_program() {
    let fx = Fixture::new("slow-password", "127.0.0.1:1");
    let (id, started, late) = slow_password(&fx);
    let mut run = Told::run(&fx, "Slow password", Stdio::inherit());
    wait_until("the program runs", || started.exists());
    let since = Instant::now();
    run.stop();
    assert_eq!(run.ends_within(Duration::from_secs(5)), Some(1));
    assert_eq!(only_run(&fx, id).state, TaskRunState::Cancelled);
    std::thread::sleep((GOES_ON + Duration::from_secs(2)).saturating_sub(since.elapsed()));
    assert!(!late.exists(), "the program went on");
}

/// The processes `program` started, by their ids.
#[cfg(unix)]
fn started_by(program: u32) -> Vec<String> {
    let found = Command::new("pgrep")
        .args(["-P", &program.to_string()])
        .output()
        .unwrap();
    let found = String::from_utf8(found.stdout).unwrap();
    found.lines().map(str::to_string).collect()
}

#[cfg(unix)]
fn signalled(signal: &str, process: &str) -> bool {
    let told = Command::new("kill").args([signal, process]).output();
    told.unwrap().status.success()
}

/// A plugin that hears nothing, not even that its input closes.
#[cfg(unix)]
#[test]
fn a_run_told_to_end_leaves_no_plugin_that_does_not_answer() {
    let Some(mut stuck) = Stuck::start("frozen", Stdio::inherit()) else {
        return;
    };
    let plugins = started_by(stuck.run.0.id());
    assert_eq!(plugins.len(), 1, "{plugins:?}");
    assert!(signalled("-STOP", &plugins[0]));
    stuck.run.stop();
    std::thread::sleep(AGAIN);
    stuck.run.stop();
    stuck.ends_within(Duration::from_secs(20));
    let gone = !signalled("-0", &plugins[0]);
    let _ = signalled("-KILL", &plugins[0]);
    assert!(gone, "the plugin is still there");
}

/// A backup whose tool takes `seconds`, and the two files it leaves: once it runs and at its end.
#[cfg(unix)]
fn slow_backup(fx: &Fixture, seconds: u64) -> (i64, PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let (tool, started, late) = (
        fx.base.join("pg_dump"),
        fx.base.join("started"),
        fx.base.join("late"),
    );
    let script = format!(
        "#!/bin/sh\ncase \"$1\" in --version) echo 'pg_dump (PostgreSQL) 17.0'; exit;; esac\n\
         echo on > '{}'\nsleep {seconds}\necho late > '{}'\n",
        started.display(),
        late.display()
    );
    std::fs::write(&tool, script).unwrap();
    std::fs::set_permissions(&tool, PermissionsExt::from_mode(0o755)).unwrap();
    let id = fx.save(
        "Slow backup",
        "~/numbers",
        TaskRequest::Dump(TaskDumpRequest {
            tools: TaskTools::Folder {
                path: fx.base.clone(),
            },
            folder: fx.out(),
            name_pattern: "numbers".into(),
            extra_args: String::new(),
            options: DumpOptions::Postgres(PgDumpOptions::default()),
        }),
    );
    (id, started, late)
}

/// The terminal closes (SDB-841): the tool, in a process group of its own, ends with the run.
#[cfg(unix)]
#[test]
fn a_run_whose_terminal_closes_stops_with_its_tool() {
    let fx = Fixture::new("hangup", "127.0.0.1:1");
    let (id, started, late) = slow_backup(&fx, 6);
    let run = Told::run(&fx, "Slow backup", Stdio::inherit());
    wait_until("the tool runs", || started.exists());
    let since = Instant::now();
    assert!(signalled("-HUP", &run.0.id().to_string()));
    assert_eq!(run.ends_within(Duration::from_secs(5)), Some(1));
    assert_eq!(only_run(&fx, id).state, TaskRunState::Cancelled);
    assert_eq!(std::fs::read_dir(fx.out()).unwrap().count(), 0);
    std::thread::sleep(Duration::from_secs(7).saturating_sub(since.elapsed()));
    assert!(!late.exists(), "the tool went on");
}

/// Started to go on when its terminal closes.
#[cfg(unix)]
#[test]
fn a_run_started_with_nohup_goes_on_when_its_terminal_closes() {
    let fx = Fixture::new("nohup", "127.0.0.1:1");
    let (id, started, late) = slow_backup(&fx, 3);
    let run = Command::new("nohup")
        .args([BIN, "task", "run", "Slow backup"])
        .env("SPELAION_USER_DIR", fx.user())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let run = Told(run.unwrap());
    wait_until("the tool runs", || started.exists());
    assert!(signalled("-HUP", &run.0.id().to_string()));
    assert_eq!(run.ends_within(Duration::from_secs(20)), Some(0));
    assert_eq!(only_run(&fx, id).state, TaskRunState::Succeeded);
    assert!(late.exists());
}

/// What it says is no longer read, so it cannot go on, not even to stop: the last resort ends it,
/// with its backup tool and its tunnel. Not on Windows, where both end with the program anyway.
#[cfg(unix)]
#[test]
fn a_run_that_cannot_go_on_still_ends_with_what_it_started() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::new("unread", "127.0.0.1:1");
    let script = |name: &str, text: &str| {
        let path = fx.base.join(name);
        std::fs::write(&path, format!("#!/bin/sh\ntrap '' PIPE\n{text}\n")).unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
        path
    };
    let goes_on = |name: &str| {
        let late = fx.base.join(name);
        (
            format!(
                "sleep {}; echo late > '{}'",
                GOES_ON.as_secs(),
                late.display()
            ),
            late,
        )
    };
    let (tunnel_goes_on, tunnel_late) = goes_on("tunnel-late");
    let (tool_goes_on, tool_late) = goes_on("tool-late");
    let kubectl = script(
        "kubectl",
        &format!("echo 'Forwarding from 127.0.0.1:1 -> 5432'\n{tunnel_goes_on}"),
    );
    // More than a pipe holds.
    let started = fx.base.join("started");
    script(
        "pg_dump",
        &format!(
            "case \"$1\" in --version) echo 'pg_dump (PostgreSQL) 17.0'; exit;; esac\n\
             i=0; while [ $i -lt 20000 ]; do echo \"dumping the table number $i\"; i=$((i+1)); \
             done >&2 &\necho on > '{}'\n{tool_goes_on}",
            started.display()
        ),
    );
    let id = fx.save(
        "Unread backup",
        "~/numbers",
        TaskRequest::Dump(TaskDumpRequest {
            tools: TaskTools::Folder {
                path: fx.base.clone(),
            },
            folder: fx.out(),
            name_pattern: "numbers".into(),
            extra_args: String::new(),
            options: DumpOptions::Postgres(PgDumpOptions::default()),
        }),
    );
    fx.through_kubernetes(&kubectl);
    let mut run = Told::run(&fx, "Unread backup", Stdio::piped());
    wait_until("the tool runs", || started.exists());
    // Until its lines fill what nobody reads.
    std::thread::sleep(Duration::from_secs(2));
    let since = Instant::now();
    run.stop();
    std::thread::sleep(AGAIN);
    run.stop();
    // Its standard error stays open and unread meanwhile. The tool is waited for twice: only the
    // run, which cannot go on, would take its end from the system.
    let unread = run.0.stderr.take();
    assert_eq!(run.ends_within(Duration::from_secs(15)), Some(1));
    drop(unread);
    std::thread::sleep((GOES_ON + Duration::from_secs(4)).saturating_sub(since.elapsed()));
    assert!(!tool_late.exists(), "the tool went on");
    assert!(!tunnel_late.exists(), "the tunnel went on");
    // Nobody could record how it ended: it reads as a run whose program stopped.
    assert_eq!(only_run(&fx, id).state, TaskRunState::Unfinished);
}

/// SDB-718: the connection's file moves with its folder, as the explorer moves it, and then by
/// itself; the task runs after each from both places.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_runs_after_its_connection_moved() {
    let Some(address) = test_pg() else { return };
    let fx = Fixture::new("moved", &address);
    let connections = fx.user().join("connections");
    let place = |path: &str| {
        let to = connections.join(path);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        to
    };
    std::fs::rename(
        connections.join("numbers.toml"),
        place("eu/west/numbers.toml"),
    )
    .unwrap();
    let id = fx.save(
        "Weekly numbers",
        "~/eu/west/numbers",
        export_numbers(&fx.out()),
    );
    let runs = async |moves: &[(ConnectionId, ConnectionId)]| {
        let lost = fx.cli(&["task", "run", "Weekly numbers"]);
        assert!(!lost.status.success(), "the connection is not there");
        assert_eq!(
            task::follow_moved_connections(&fx.store(), None, moves).unwrap(),
            1
        );
        match run_from_app(id, &fx.app(None), false).await {
            TaskOutcome::Ran {
                state: TaskRunState::Succeeded,
                ..
            } => {}
            other => panic!("the app's run: {other:?}"),
        }
        let printed = fx.cli_ok(&["task", "run", "Weekly numbers"]);
        assert!(printed.starts_with("2500 rows"), "{printed}");
    };

    let config = spelaion_config::load(None, &fx.user());
    let folder = spelaion_config::folder_move_target(&config, Source::User, "eu", "prod").unwrap();
    std::fs::rename(connections.join("eu"), place("prod/eu")).unwrap();
    runs(&folder.connections).await;

    let config = spelaion_config::load(None, &fx.user());
    let from = ConnectionId::parse("~/prod/eu/west/numbers");
    let to = spelaion_config::connection_move_target(&config, &from, "").unwrap();
    std::fs::rename(
        connections.join("prod/eu/west/numbers.toml"),
        connections.join("numbers.toml"),
    )
    .unwrap();
    runs(&[(from, to)]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_that_asks_first_needs_a_yes_from_the_app_and_from_the_cli() {
    let Some(address) = test_pg() else { return };
    let fx = Fixture::new("asks", &address);
    std::fs::create_dir_all(fx.out()).unwrap();
    let file = fx.out().join("setup.sql");
    std::fs::write(
        &file,
        "create temporary table sdb_task_cli (n int);\ninsert into sdb_task_cli values (1);\n",
    )
    .unwrap();
    let id = fx.save(
        "Setup",
        "~/numbers",
        TaskRequest::RunFile(RunFileTask {
            file: file.clone(),
            on_error: Default::default(),
        }),
    );
    // The app asks, and records nothing until the run is confirmed.
    let env = fx.app(None);
    match run_from_app(id, &env, false).await {
        TaskOutcome::NeedsConfirmation(plan) => {
            assert!(plan.needs_confirmation);
            assert!(plan.steps[0].starts_with("2 statements"), "{plan:?}");
        }
        other => panic!("{other:?}"),
    }
    assert!(task::task_runs(&fx.store(), id, 10).unwrap().is_empty());
    assert!(matches!(
        run_from_app(id, &env, true).await,
        TaskOutcome::Ran {
            state: TaskRunState::Succeeded,
            ..
        }
    ));
    // The command line refuses it without --yes, recorded, and runs it with it.
    let refused = fx.cli(&["task", "run", "Setup"]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("--yes"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
    fx.cli_ok(&["task", "run", "Setup", "--yes"]);
    let states: Vec<_> = task::task_runs(&fx.store(), id, 10)
        .unwrap()
        .into_iter()
        .map(|r| (r.origin, r.state))
        .collect();
    assert_eq!(
        states,
        [
            (TaskOrigin::Cli, TaskRunState::Succeeded),
            (TaskOrigin::Cli, TaskRunState::Refused),
            (TaskOrigin::App, TaskRunState::Succeeded)
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_the_connection_asks_for_is_asked_in_the_app_and_never_in_the_cli() {
    let Some(address) = test_pg() else { return };
    let fx = Fixture::new("password", &address);
    let id = fx.save("Asks", "~/asks", export_numbers(&fx.out()));
    // The app asks for it, records nothing, and runs with the password its dialog got.
    assert!(matches!(
        run_from_app(id, &fx.app(None), false).await,
        TaskOutcome::PasswordRequired { .. }
    ));
    assert!(task::task_runs(&fx.store(), id, 10).unwrap().is_empty());
    assert!(matches!(
        run_from_app(id, &fx.app(Some("spelaion")), false).await,
        TaskOutcome::Ran {
            state: TaskRunState::Succeeded,
            ..
        }
    ));
    // The command line asks nobody: the run fails, recorded, saying how to run it unattended.
    let failed = fx.cli(&["task", "run", "Asks"]);
    assert!(!failed.status.success());
    let said = String::from_utf8_lossy(&failed.stderr);
    assert!(said.contains("keychain"), "{said}");
    let runs = task::task_runs(&fx.store(), id, 10).unwrap();
    assert_eq!(runs[0].origin, TaskOrigin::Cli);
    assert_eq!(runs[0].state, TaskRunState::Failed);
    assert!(runs[0].summary.contains("keychain"), "{}", runs[0].summary);
}

#[test]
fn an_unknown_task_is_said_and_fails() {
    let base = std::env::temp_dir().join(format!("sdb-task-cli-unknown-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let out = Command::new(BIN)
        .args(["task", "run", "nope"])
        .env("SPELAION_USER_DIR", &base)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("there is no task named \"nope\""));
    let listed = Command::new(BIN)
        .args(["task", "list"])
        .env("SPELAION_USER_DIR", &base)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&listed.stdout).contains("No saved tasks"));
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_import_task_that_replaces_its_table_asks_and_loads_the_file_as_it_is_then() {
    let Some(address) = test_pg() else { return };
    let fx = Fixture::new("import", &address);
    std::fs::create_dir_all(fx.out()).unwrap();
    let file = fx.out().join("prices.csv");
    std::fs::write(&file, "sku,price\nA,1.5\nB,2\n").unwrap();
    let table = format!("sdb_task_import_{}", std::process::id());
    let id = fx.save(
        "Prices",
        "~/numbers",
        TaskRequest::Import(spelaion_core::task::ImportTask {
            file: file.clone(),
            options: spelaion_core::ParseOptions {
                header: true,
                ..Default::default()
            },
            target: spelaion_core::ImportTarget::New {
                schema: "public".into(),
                table: table.clone(),
                if_exists: spelaion_core::IfExists::Replace,
            },
            columns: vec![
                spelaion_core::ColumnMapping::New {
                    name: "sku".into(),
                    sql_type: "text".into(),
                },
                spelaion_core::ColumnMapping::New {
                    name: "price".into(),
                    sql_type: "numeric".into(),
                },
            ],
            commit_every: 0,
        }),
    );
    // The first run creates the table: nothing to ask, as by hand.
    let env = fx.app(None);
    match run_from_app(id, &env, false).await {
        TaskOutcome::Ran {
            state: TaskRunState::Succeeded,
            summary,
            ..
        } => assert!(summary.ends_with("(created)"), "{summary}"),
        other => panic!("{other:?}"),
    }
    // Now replacing it is a DROP: the guard asks, so the app asks with the plan.
    match run_from_app(id, &env, false).await {
        TaskOutcome::NeedsConfirmation(plan) => {
            assert!(
                plan.steps.iter().any(|s| s.starts_with("DROP TABLE")),
                "{plan:?}"
            );
            assert!(!plan.risks.is_empty());
        }
        other => panic!("{other:?}"),
    }
    assert!(!fx.cli(&["task", "run", "Prices"]).status.success());
    // The file is read again when the task runs, as it is then.
    std::fs::write(&file, "sku,price\nA,1.5\nB,2\nC,3\n").unwrap();
    let printed = fx.cli_ok(&["task", "run", "Prices", "--yes"]);
    assert!(printed.starts_with("3 rows into public."), "{printed}");
    // Clean up through a task too: a file run on the same connection.
    let drop = fx.out().join("drop.sql");
    std::fs::write(&drop, format!("drop table {table};\n")).unwrap();
    fx.save(
        "Drop",
        "~/numbers",
        TaskRequest::RunFile(RunFileTask {
            file: drop,
            on_error: Default::default(),
        }),
    );
    fx.cli_ok(&["task", "run", "Drop", "--yes"]);
}

/// The vendor's tool: a local folder in `SPELAION_TEST_DB_TOOLS`, or the image's own with
/// `docker run`, as `spelaion-core`'s backup tests use it.
fn dump_tools() -> spelaion_core::backup::ToolSource {
    if let Ok(folder) = std::env::var("SPELAION_TEST_DB_TOOLS") {
        return spelaion_core::backup::ToolSource::Folder(PathBuf::from(folder));
    }
    let mut leading: Vec<String> = ["run", "--rm", "-i", "-e", "PGPASSWORD"]
        .map(String::from)
        .to_vec();
    let reach_host = if cfg!(target_os = "linux") {
        leading.extend(["--network".into(), "host".into()]);
        None
    } else {
        Some("host.docker.internal".to_string())
    };
    leading.push("postgis/postgis:17-3.5-alpine".into());
    spelaion_core::backup::ToolSource::Launcher {
        program: PathBuf::from("docker"),
        leading_args: leading,
        reach_host,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dump_task_runs_the_vendors_tool_and_never_overwrites_a_dump() {
    let Some(address) = test_pg() else { return };
    let fx = Fixture::new("dump", &address);
    let id = fx.save(
        "Nightly dump",
        "~/numbers",
        TaskRequest::Dump(spelaion_core::task::TaskDumpRequest {
            tools: spelaion_core::task::TaskTools::Detect,
            folder: fx.out(),
            name_pattern: "{database}-nightly".into(),
            extra_args: String::new(),
            options: spelaion_core::backup::DumpOptions::Postgres(
                spelaion_core::backup::PgDumpOptions {
                    format: spelaion_core::backup::PgFormat::Plain,
                    content: spelaion_core::backup::DumpContent::SchemaOnly,
                    ..Default::default()
                },
            ),
        }),
    );
    let mut env = fx.app(None);
    env.tools = Some(dump_tools());
    match run_from_app(id, &env, false).await {
        TaskOutcome::Ran {
            state: TaskRunState::Succeeded,
            summary,
            ..
        } => assert!(summary.contains("nightly"), "{summary}"),
        other => panic!("{other:?}"),
    }
    let dumped = std::fs::read_dir(fx.out())
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.to_string_lossy().contains("nightly"))
        .expect("the dump's file");
    let text = std::fs::read_to_string(&dumped).unwrap();
    assert!(text.contains("PostgreSQL database dump"), "{text}");
    // The same name again is refused, never written over: the log says so.
    match run_from_app(id, &env, false).await {
        TaskOutcome::Ran {
            state: TaskRunState::Failed,
            message,
            ..
        } => assert!(message.unwrap().contains("already exists")),
        other => panic!("{other:?}"),
    }
    assert_eq!(std::fs::read_to_string(&dumped).unwrap(), text);
}
