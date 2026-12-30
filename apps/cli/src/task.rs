//! `spelaiondb task`: lists, runs and shows the history of the tasks saved in the app
//! (ADR-089). A run asks nobody: a connection that needs a person fails, and a task that needs
//! a yes runs only with `--yes`, the confirmation written in the command itself. Nothing here
//! schedules anything; the user's own scheduler calls `task run`.

use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use clap::Subcommand;
use spelaion_core::backup::stop_running_tools;
use spelaion_core::plugins::stop_all as stop_plugins;
use spelaion_core::task::{
    self, Questions, TaskEnv, TaskEvent, TaskOutcome, TaskRunState, format_time,
};
use spelaion_core::{Engines, INTERNAL_ERROR, JobCancel, TunnelPool};
use spelaion_ssh::ProcessTree;
use spelaion_store::{Store, TaskOrigin};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

#[derive(Subcommand)]
pub enum TaskCommand {
    /// Lists the tasks saved in the app, by folder, with their last run.
    List,
    /// Runs a saved task now, as the app's Run does. A task that the run by hand would ask
    /// about (an import that replaces a table, a restore, a file run, any run on a connection
    /// whose type confirms execution) runs only with --yes. Exits with 1 unless it succeeded.
    Run {
        /// The task's name (case does not matter).
        name: String,
        /// Confirms a task that asks before it runs.
        #[arg(long)]
        yes: bool,
    },
    /// Shows a task's latest runs, from the app and from the command line.
    History {
        /// The task's name (case does not matter).
        name: String,
        /// Number of runs to show.
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Prints each run's log under it.
        #[arg(long)]
        log: bool,
    },
}

fn store(user_dir: &Path) -> Result<Store> {
    Ok(Store::open(&spelaion_config::state_db(user_dir))?)
}

fn state_word(state: TaskRunState) -> &'static str {
    match state {
        TaskRunState::Unfinished => "unfinished",
        TaskRunState::Succeeded => "succeeded",
        TaskRunState::Failed => "FAILED",
        TaskRunState::Cancelled => "cancelled",
        TaskRunState::Refused => "REFUSED",
    }
}

fn origin_word(origin: TaskOrigin) -> &'static str {
    match origin {
        TaskOrigin::App => "app",
        TaskOrigin::Cli => "cli",
    }
}

pub async fn command(user_dir: &Path, command: TaskCommand) -> Result<()> {
    match command {
        TaskCommand::List => list(user_dir),
        TaskCommand::Run { name, yes } => run(user_dir, &name, yes).await,
        TaskCommand::History { name, limit, log } => history(user_dir, &name, limit, log),
    }
}

fn list(user_dir: &Path) -> Result<()> {
    let store = store(user_dir)?;
    let tasks = task::list_tasks(&store)?;
    if tasks.is_empty() {
        println!("No saved tasks: save one from an export, import or backup dialog in the app.");
    }
    for saved in tasks {
        let folder = if saved.folder.is_empty() {
            String::new()
        } else {
            format!("{}/", saved.folder)
        };
        let what = match &saved.document {
            Ok(document) => format!(
                "{} on {}",
                document.request.kind().label(),
                document.connection.id
            ),
            Err(reason) => format!("unreadable: {reason}"),
        };
        let last = match task::task_runs(&store, saved.id, 1)?.first() {
            Some(run) => format!(
                "last run {} ({}, {})",
                format_time(run.started_ms),
                origin_word(run.origin),
                state_word(run.state)
            ),
            None => "never run".into(),
        };
        println!("{folder}{} — {what} — {last}", saved.name);
    }
    Ok(())
}

fn history(user_dir: &Path, name: &str, limit: usize, log: bool) -> Result<()> {
    let store = store(user_dir)?;
    let saved = task::task_named(&store, name)?;
    let runs = task::task_runs(&store, saved.id, limit)?;
    if runs.is_empty() {
        println!("{} has not run yet.", saved.name);
    }
    for run in runs {
        println!(
            "[{}] {} · {}: {}",
            format_time(run.started_ms),
            origin_word(run.origin),
            state_word(run.state),
            run.summary
        );
        if log {
            let (text, omitted) = task::task_run_log(&store, run.id)?;
            for line in text.lines() {
                println!("    {line}");
            }
            if omitted > 0 {
                println!("    … {omitted} more lines not kept");
            }
        }
    }
    Ok(())
}

/// Each time this program is told to stop: Ctrl+C and, on Unix, a scheduler ending it or its
/// terminal closing. A backup's tool is not in this program's process group there, so nobody else
/// would stop it (SDB-830). Nothing can be done about `kill -9`: the tool then goes on until it
/// writes to this program, which is gone.
#[cfg(unix)]
struct Told {
    interrupted: tokio::signal::unix::Signal,
    ended: tokio::signal::unix::Signal,
    /// `None` in a run that is to outlive its terminal.
    hung_up: Option<tokio::signal::unix::Signal>,
}

/// Whether this program was started to go on when its terminal closes, as `nohup` does: listening
/// to that signal would undo it. Also when the system does not say.
#[cfg(unix)]
fn outlives_its_terminal() -> bool {
    // The signals ignored, in hexadecimal; the first bit is SIGHUP's.
    let ignored = if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|status| {
                let line = status.lines().find_map(|l| l.strip_prefix("SigIgn:"));
                line.map(str::to_string)
            })
    } else {
        std::process::Command::new("/bin/ps")
            .args(["-o", "ignored=", "-p", &std::process::id().to_string()])
            .output()
            .ok()
            .and_then(|said| String::from_utf8(said.stdout).ok())
    };
    ignored
        .and_then(|signals| u64::from_str_radix(signals.trim(), 16).ok())
        .is_none_or(|signals| signals & 1 == 1)
}

#[cfg(unix)]
impl Told {
    fn listen() -> std::io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        // Before anything listens, which changes the answer.
        let hung_up = if outlives_its_terminal() {
            None
        } else {
            Some(signal(SignalKind::hangup())?)
        };
        Ok(Self {
            hung_up,
            interrupted: signal(SignalKind::interrupt())?,
            ended: signal(SignalKind::terminate())?,
        })
    }

    async fn again(&mut self) {
        let Self {
            interrupted,
            ended,
            hung_up,
        } = self;
        let hung_up = async {
            match hung_up {
                Some(signal) => signal.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = interrupted.recv() => {}
            _ = ended.recv() => {}
            _ = hung_up => {}
        }
    }
}

#[cfg(windows)]
struct Told(tokio::signal::windows::CtrlC);

#[cfg(windows)]
impl Told {
    fn listen() -> std::io::Result<Self> {
        Ok(Self(tokio::signal::windows::ctrl_c()?))
    }

    async fn again(&mut self) {
        let _ = self.0.recv().await;
    }
}

/// How long a run has to stop once it is told to, before it is left. With what comes after, less
/// than the ten seconds `docker stop` gives a program before it kills it.
const STOP_WAIT: Duration = Duration::from_secs(6);
/// Told again this soon is told once: `timeout` tells the program and then its whole group.
const ONCE: Duration = Duration::from_secs(1);
/// How long a run that is about to be left has to take away the file of a tool it has just
/// stopped, and one that was left to be recorded.
const TIDY_WAIT: Duration = Duration::from_secs(1);
/// The most the programs a run used are waited for: longer than a plugin has to end by itself.
const CLOSE_WAIT: Duration = Duration::from_secs(8);

/// Writes a line to standard error, if anyone still reads it: `eprintln!` panics when nobody
/// does, and in `task run … 2>&1 | tee log` Ctrl+C ends `tee` as well (SDB-830).
fn say(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// [`say`], without waiting for whoever reads it to do so.
fn say_apart(line: &'static str) {
    drop(tokio::task::spawn_blocking(move || say(line)));
}

/// Stops the run when this program is told to, as the app's Cancel would: an export leaves no
/// file. Told again, or after [`STOP_WAIT`], the run is left (`left`), and the program ends
/// shortly after, whatever still waits.
async fn stop_when_told(
    mut told: Told,
    cancel: Arc<JobCancel>,
    left: oneshot::Sender<()>,
    tunnels: Arc<TunnelPool>,
) {
    told.again().await;
    let first = Instant::now();
    // Apart: the server may not answer the cancel either.
    tokio::spawn(async move { cancel.cancel().await });
    say_apart("cancelling…");
    let told_again = async {
        loop {
            told.again().await;
            if first.elapsed() >= ONCE {
                break;
            }
        }
    };
    tokio::select! {
        () = told_again => {}
        () = tokio::time::sleep(STOP_WAIT) => {}
    }
    say_apart("it has not stopped: ending anyway…");
    let _ = tokio::time::timeout(CLOSE_WAIT, stop_running_tools()).await;
    tokio::time::sleep(TIDY_WAIT).await;
    let _ = left.send(());
    tokio::time::sleep(TIDY_WAIT).await;
    // The run ends the program itself by now, unless even leaving it waits.
    close_programs(&tunnels).await;
    std::process::exit(1);
}

/// Stops the programs a cancelled run used, which may go on without this one.
async fn close_programs(tunnels: &TunnelPool) {
    let closing = async {
        tokio::join!(
            stop_running_tools(),
            stop_plugins(),
            tunnels.close_all(),
            ProcessTree::end_waited(),
        )
    };
    let _ = tokio::time::timeout(CLOSE_WAIT, closing).await;
}

async fn run(user_dir: &Path, name: &str, yes: bool) -> Result<()> {
    let id = {
        let store = store(user_dir)?;
        task::task_named(&store, name)?.id
    };
    let env = TaskEnv {
        user_dir: user_dir.to_path_buf(),
        // The plugins the app installed, under the last catalogue it accepted (ADR-055).
        engines: Arc::new(Engines::builtin_with(
            &spelaion_core::plugins::installed::PluginStore::in_user_dir(user_dir),
        )),
        tunnels: Arc::new(TunnelPool::new()),
        interaction: Arc::new(spelaion_ssh::NonInteractive),
        password: None,
        questions: Questions::Refuse,
        tools: None,
    };
    let cancel = Arc::new(JobCancel::new());
    let (left, is_left) = oneshot::channel();
    let stopping = tokio::spawn(stop_when_told(
        Told::listen()?,
        cancel.clone(),
        left,
        env.tunnels.clone(),
    ));
    let left = async {
        if is_left.await.is_err() {
            std::future::pending().await
        }
    };
    let (tunnels, stops) = (env.tunnels.clone(), cancel.clone());
    // On a thread of the runtime: Windows gives the main one a stack too small for a debug build.
    let running = tokio::spawn(async move {
        let events = |event: TaskEvent| match event {
            // It waits while nobody reads a full pipe, and the runtime must still hear a signal.
            TaskEvent::Log(line) => tokio::task::block_in_place(|| say(&line)),
            TaskEvent::Progress(_) => {}
        };
        task::run_task_until(id, TaskOrigin::Cli, &env, yes, &stops, &events, left).await
    });
    let ended = ended(finished(running).await);
    if cancel.is_cancelled() {
        // Not by returning: that would wait for whatever a stuck server still holds.
        close_programs(&tunnels).await;
        std::process::exit(match ended {
            Ok(()) => 0,
            Err(e) => {
                say(&format!("Error: {e:?}"));
                1
            }
        });
    }
    stopping.abort();
    ended
}

/// How the run ended. The text of a panic may hold a secret, and `JoinError` shows it: only the
/// app log has it, redacted.
async fn finished(
    running: JoinHandle<Result<TaskOutcome, task::TaskError>>,
) -> Result<TaskOutcome> {
    match running.await {
        Ok(outcome) => Ok(outcome?),
        Err(_) => Err(anyhow!(INTERNAL_ERROR)),
    }
}

/// What the command prints of how the run ended.
fn ended(outcome: Result<TaskOutcome>) -> Result<()> {
    match outcome? {
        TaskOutcome::Ran {
            state: TaskRunState::Succeeded,
            summary,
            ..
        } => {
            let _ = writeln!(std::io::stdout(), "{summary}");
            Ok(())
        }
        TaskOutcome::Ran { state, message, .. } => Err(anyhow!(
            "the task {}: {}",
            state_word(state).to_lowercase(),
            message.unwrap_or_default()
        )),
        // `Questions::Refuse` records these as a refused or failed run instead.
        TaskOutcome::NeedsConfirmation(_) | TaskOutcome::PasswordRequired { .. } => {
            Err(anyhow!("the task asked a question nobody can answer here"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_text_of_a_panic_is_never_shown() {
        let running = tokio::spawn(async {
            if std::hint::black_box(true) {
                panic!("could not open postgres://ann:hunter2@db/shop");
            }
            Err(task::TaskError::NotFound("none".into()))
        });
        let shown = format!("{:?}", ended(finished(running).await).unwrap_err());
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(shown.contains(INTERNAL_ERROR), "{shown}");
    }
}
