//! The desktop's one registry of running work (SDB-369, ADR-060): exports, data searches,
//! column statistics, imports, backups and restores, file runs, connection tests, row loads,
//! plugin installs and changes to a database.
//!
//! - **The id is the registry's, never the page's.** A job command takes a `job` channel and
//!   sends the job's ticket on it as soon as the job starts; the page keeps no counter and only
//!   gives the ticket back to cancel it.
//! - **An entry goes when its job ends.** The command holds the job's handle; whatever way it
//!   ends (a panic too), dropping the handle removes the entry.
//! - **A cancel names the kind of job it stops.** `cancel_job` with another kind's id is refused:
//!   a Cancel always reaches the job it was pressed on.
//!
//! The registry and the cancel it holds are the core's (`spelaion_core::JobRegistry`,
//! `JobCancel`); this file only names the desktop's kinds.

use serde::{Deserialize, Serialize};
use specta::Type;
use spelaion_desktop_macros::command;
use tauri::State;
use tauri::ipc::Channel;

use crate::{AppState, CmdResult};

/// A kind of work the desktop runs and can stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum JobKind {
    /// An export: of loaded rows, of a query, of tables, of the history, of a plan, of a library.
    Export,
    DataSearch,
    /// A column's statistics or its top values.
    ColumnStats,
    Import,
    /// A copy of a table to another connection (ADR-069).
    Copy,
    /// A backup, with its vendor's tool or the engine's own.
    Backup,
    /// A restore, or an import of a DuckDB export.
    Restore,
    /// "Run SQL file…".
    FileRun,
    ConnectionTest,
    /// "Load every row", a page or a row jump of a query's result.
    RowLoad,
    PluginInstall,
    /// A schema comparison's reads (ADR-070).
    SchemaCompare,
    /// A saved task's run (ADR-089).
    Task,
    /// A change made from a form or a dialog: a table's structure, a schema, an object, an
    /// account or its privileges.
    DatabaseChange,
}

impl JobKind {
    /// Whether ending the app in the middle of it leaves something half done or loses its work:
    /// that is asked about first (ADR-121). The others only read for the screen, or can be done
    /// again.
    fn leaves_half_done(self) -> bool {
        match self {
            Self::Export
            | Self::Import
            | Self::Copy
            | Self::Backup
            | Self::Restore
            | Self::FileRun
            | Self::Task
            | Self::DatabaseChange => true,
            Self::DataSearch
            | Self::ColumnStats
            | Self::ConnectionTest
            | Self::RowLoad
            | Self::PluginInstall
            | Self::SchemaCompare => false,
        }
    }
}

/// What the page holds of a running job: its id and kind, to give back to `cancel_job`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct JobTicket {
    pub id: u32,
    pub kind: JobKind,
}

pub(crate) type Jobs = spelaion_core::JobRegistry<JobKind>;
pub(crate) type Job = spelaion_core::JobHandle<JobKind>;

/// Starts a job of `kind` and sends its ticket on `job` at once, so the page can cancel it
/// while the command still runs. The job is listed until the returned handle is dropped.
pub(crate) fn start(state: &AppState, kind: JobKind, job: &Channel<JobTicket>) -> Job {
    let handle = state.jobs.start(kind);
    let _ = job.send(JobTicket {
        id: handle.id(),
        kind,
    });
    handle
}

/// Runs `write` where it may block, listed as a job of `kind` until it ends, also when the page
/// that asked for it is gone. The page gets no ticket: `write` cannot be cancelled, only known
/// about when the app is about to end.
pub(crate) async fn write_listed<T: Send + 'static>(
    jobs: &Jobs,
    kind: JobKind,
    write: impl FnOnce() -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    let running = jobs.start(kind);
    tokio::task::spawn_blocking(move || {
        let _running = running;
        write()
    })
    .await
}

/// Stops the running job `id`, which must be a `kind`: the ticket its command sent. A job that
/// has ended is not an error; an id of another kind is refused and stops nothing.
#[command]
pub async fn cancel_job(id: u32, kind: JobKind, state: State<'_, AppState>) -> CmdResult<()> {
    state.jobs.cancel(id, kind).await.map_err(|e| e.to_string())
}

/// The work running now that ending the app would cut (ADR-121), one kind for each job, whatever
/// tab or window started it. Nothing is waited for.
#[command]
pub async fn work_cut_by_ending(state: State<'_, AppState>) -> CmdResult<Vec<JobKind>> {
    Ok(cut_by_ending(&state.jobs))
}

pub(crate) fn cut_by_ending(jobs: &Jobs) -> Vec<JobKind> {
    let mut kinds = jobs.kinds();
    kinds.retain(|kind| kind.leaves_half_done());
    kinds
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_work_that_writes_is_asked_about_and_only_while_it_runs() {
        let jobs = Jobs::new();
        let _search = jobs.start(JobKind::DataSearch);
        let restore = jobs.start(JobKind::Restore);
        let _export = jobs.start(JobKind::Export);
        assert_eq!(cut_by_ending(&jobs), [JobKind::Restore, JobKind::Export]);
        drop(restore);
        assert_eq!(cut_by_ending(&jobs), [JobKind::Export]);
    }

    #[test]
    fn every_kind_that_writes_is_asked_about() {
        for (kind, asked) in [
            (JobKind::Export, true),
            (JobKind::Import, true),
            (JobKind::Copy, true),
            (JobKind::Backup, true),
            (JobKind::Restore, true),
            (JobKind::FileRun, true),
            (JobKind::Task, true),
            (JobKind::DatabaseChange, true),
            (JobKind::DataSearch, false),
            (JobKind::ColumnStats, false),
            (JobKind::ConnectionTest, false),
            (JobKind::RowLoad, false),
            (JobKind::PluginInstall, false),
            (JobKind::SchemaCompare, false),
        ] {
            let jobs = Jobs::new();
            let running = jobs.start(kind);
            assert_eq!(!cut_by_ending(&jobs).is_empty(), asked, "{kind:?}");
            drop(running);
            assert!(cut_by_ending(&jobs).is_empty(), "{kind:?}");
        }
    }

    /// The export of loaded rows (SDB-830): it is written to its end though nobody waits for it,
    /// and until then ending the app would cut it.
    #[test]
    fn a_write_is_listed_until_it_ends_also_when_nobody_waits_for_it() {
        tauri::async_runtime::block_on(async {
            let jobs = Jobs::new();
            let (finish, finished) = std::sync::mpsc::channel::<()>();
            let mut writing = Box::pin(write_listed(&jobs, JobKind::Export, move || {
                finished.recv().unwrap();
            }));
            assert!(futures_util::poll!(writing.as_mut()).is_pending());
            assert_eq!(cut_by_ending(&jobs), [JobKind::Export]);
            drop(writing);
            assert_eq!(cut_by_ending(&jobs), [JobKind::Export]);
            finish.send(()).unwrap();
            for _ in 0..500 {
                if cut_by_ending(&jobs).is_empty() {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("the write ended and is still listed");
        });
    }
}
