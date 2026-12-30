//! `spelaiondb task`: lists, runs and shows the history of the tasks saved in the app
//! (ADR-089). A run asks nobody: a connection that needs a person fails, and a task that needs
//! a yes runs only with `--yes`, the confirmation written in the command itself. Nothing here
//! schedules anything; the user's own scheduler calls `task run`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use clap::Subcommand;
use spelaion_core::task::{
    self, Questions, TaskEnv, TaskEvent, TaskOutcome, TaskRunState, format_time,
};
use spelaion_core::{Engines, JobCancel, TunnelPool};
use spelaion_store::{Store, TaskOrigin};
use tokio::sync::oneshot;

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

/// Each time this program is told to stop: Ctrl+C and, on Unix, a scheduler ending it. A backup's
/// tool is not in this program's process group there, so nobody else would stop it (SDB-830). Its
/// terminal closing is left as it was: attending to it would also stop a run started with `nohup`.
#[cfg(unix)]
struct Told {
    interrupted: tokio::signal::unix::Signal,
    ended: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl Told {
    fn listen() -> std::io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            interrupted: signal(SignalKind::interrupt())?,
            ended: signal(SignalKind::terminate())?,
        })
    }

    async fn again(&mut self) {
        tokio::select! {
            _ = self.interrupted.recv() => {}
            _ = self.ended.recv() => {}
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

/// How long a run has to stop once it is told to, before it is left: what `timeout` or a
/// scheduler expects of a program, however stuck its server is.
const STOP_WAIT: Duration = Duration::from_secs(10);
/// What a run whose tool was stopped then has to take away the file it was writing.
const TIDY_WAIT: Duration = Duration::from_secs(1);
/// The most the programs a run used are waited for, and the most the rest of the ending takes.
const CLOSE_WAIT: Duration = Duration::from_secs(8);

/// Stops the run when this program is told to, as the app's Cancel would: an export leaves no
/// file. Told again, or after [`STOP_WAIT`], the run is left (`left`), and the program ends
/// shortly after, whatever still waits.
async fn stop_when_told(mut told: Told, cancel: Arc<JobCancel>, left: oneshot::Sender<()>) {
    told.again().await;
    eprintln!("cancelling…");
    // Apart: the server may not answer the cancel either.
    tokio::spawn(async move { cancel.cancel().await });
    tokio::select! {
        () = told.again() => {}
        () = tokio::time::sleep(STOP_WAIT) => {}
    }
    eprintln!("it has not stopped: ending anyway…");
    let _ = tokio::time::timeout(CLOSE_WAIT, spelaion_core::backup::stop_running_tools()).await;
    tokio::time::sleep(TIDY_WAIT).await;
    let _ = left.send(());
    tokio::time::sleep(CLOSE_WAIT + TIDY_WAIT).await;
    std::process::exit(1);
}

/// Stops the programs a cancelled run used, which outlive this one if they are busy.
async fn close_programs(tunnels: &TunnelPool) {
    let closing = async {
        tokio::join!(
            spelaion_core::backup::stop_running_tools(),
            spelaion_core::plugins::stop_all(),
            tunnels.close_all(),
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
    let stopping = tokio::spawn(stop_when_told(Told::listen()?, cancel.clone(), left));
    let left = async {
        if is_left.await.is_err() {
            std::future::pending().await
        }
    };
    let (tunnels, stops) = (env.tunnels.clone(), cancel.clone());
    // On a thread of the runtime: Windows gives the main one a stack too small for a debug build.
    let running = tokio::spawn(async move {
        let events = |event: TaskEvent| match event {
            TaskEvent::Log(line) => eprintln!("{line}"),
            TaskEvent::Progress(_) => {}
        };
        task::run_task_until(id, TaskOrigin::Cli, &env, yes, &stops, &events, left).await
    });
    let outcome = running.await?;
    let ended = ended(outcome);
    if cancel.is_cancelled() {
        // Not by returning: that would wait for whatever a stuck server still holds.
        close_programs(&tunnels).await;
        std::process::exit(match ended {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("Error: {e:?}");
                1
            }
        });
    }
    stopping.abort();
    ended
}

/// What the command prints of how the run ended.
fn ended(outcome: Result<TaskOutcome, task::TaskError>) -> Result<()> {
    match outcome? {
        TaskOutcome::Ran {
            state: TaskRunState::Succeeded,
            summary,
            ..
        } => {
            println!("{summary}");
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
