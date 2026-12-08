//! Running an `.sql` file against a connection through our own session (ADR-049): read with the
//! editor's decoding (ADR-036), split by the engine's dialect, refused on a read-only connection
//! and unless confirmed, and run statement by statement in a session of its own (never a tab's),
//! with progress as statements done of the total. Its statements are not recorded in the query
//! history: the caller's session is not the history's, and the file is the record.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use futures_util::StreamExt;

use super::process::BackupEvent;
use super::{BackupError, io_error};
use crate::guard::{Risk, script_risks};
use crate::job::JobCancel;
use crate::script::{FailedStatement, OnError, ScriptOptions};
use crate::{CoreEvent, Session};

/// The largest file run: it is read and held whole, once.
pub const RUN_FILE_MAX_BYTES: u64 = 1024 * 1024 * 1024;

/// What the confirmation shows before a file runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePlan {
    pub path: PathBuf,
    pub bytes: u64,
    /// Statements, as the engine's splitter counts them.
    pub statements: usize,
    /// Statements the guard would ask about in the editor (DROP, DELETE without WHERE…), and
    /// those the connection's type asks about, by kind.
    pub risks: Vec<(Risk, usize)>,
}

/// What a finished run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRunSummary {
    pub done: u64,
    pub failed: u64,
    pub total: u64,
    pub elapsed: Duration,
    /// The statements that failed, where they are in the file and why, secrets taken out of
    /// their errors (SDB-570): the first [`crate::LISTED_FAILURES`].
    pub failures: Vec<FailedStatement>,
}

fn read(path: &Path) -> Result<(String, u64), BackupError> {
    let meta = std::fs::metadata(path).map_err(io_error("read", path))?;
    if meta.is_dir() {
        return Err(BackupError::Invalid(format!(
            "{} is a folder",
            path.display()
        )));
    }
    if meta.len() > RUN_FILE_MAX_BYTES {
        return Err(BackupError::Invalid(format!(
            "the file is too large to run here ({} bytes; at most {RUN_FILE_MAX_BYTES}): use the database's own client",
            meta.len()
        )));
    }
    let bytes = std::fs::read(path).map_err(io_error("read", path))?;
    let (text, _) =
        crate::sql_file::decode(&bytes).map_err(|e| BackupError::Invalid(e.to_string()))?;
    Ok((text, bytes.len() as u64))
}

/// Reads the file and counts its statements and risks, for the confirmation.
pub fn plan_sql_file(
    session: &Session,
    path: &Path,
    safeguards: &spelaion_config::Safeguards,
) -> Result<FilePlan, BackupError> {
    let (text, bytes) = read(path)?;
    let dialect = session.dialect();
    let statements = dialect.split_statements(&text).len();
    let mut risks: Vec<(Risk, usize)> = Vec::new();
    for risky in script_risks(dialect.as_ref(), &text, safeguards) {
        match risks.iter_mut().find(|(r, _)| *r == risky.risk) {
            Some((_, n)) => *n += 1,
            None => risks.push((risky.risk, 1)),
        }
    }
    Ok(FilePlan {
        path: path.to_path_buf(),
        bytes,
        statements,
        risks,
    })
}

const PROGRESS_EVERY: Duration = Duration::from_millis(150);

/// Runs the file in `session` (a session of its own). Refused on a read-only connection and
/// unless `confirmed`. A cancel stops the statement running and the rest.
pub async fn run_sql_file(
    session: &Session,
    path: &Path,
    read_only: bool,
    confirmed: bool,
    on_error: OnError,
    cancel: &JobCancel,
    events: &(dyn Fn(BackupEvent) + Send + Sync),
) -> Result<FileRunSummary, BackupError> {
    if read_only {
        return Err(BackupError::ReadOnly);
    }
    if !confirmed {
        return Err(BackupError::NeedsConfirmation);
    }
    let started = Instant::now();
    let (text, _) = read(path)?;
    let total = session.dialect().split_statements(&text).len() as u64;
    // The run asks nothing: a paused run would wait for an answer no one gives.
    let on_error = match on_error {
        OnError::Ask => OnError::Stop,
        other => other,
    };
    // Requested, not started: nothing is sent until the stream is polled. From here on the
    // session's cancel stops this run, whatever `on_error` (SDB-365).
    let mut stream = session.run_script_with(
        &text,
        ScriptOptions {
            on_error,
            statement_timeout: None,
            statement_savepoints: false,
        },
    );
    let Some(_attached) = cancel.attach(session) else {
        return Err(BackupError::Cancelled);
    };
    let (mut done, mut failed) = (0u64, 0u64);
    let mut failures = Vec::new();
    let mut last = Instant::now();
    events(BackupEvent::Statements { done: 0, total });
    while let Some(event) = stream.next().await {
        match event {
            CoreEvent::StatementFinished { .. } => {
                done += 1;
                if last.elapsed() >= PROGRESS_EVERY {
                    last = Instant::now();
                    events(BackupEvent::Statements { done, total });
                }
            }
            CoreEvent::StatementFailed { index, error } => {
                failed += 1;
                if error.end != crate::StatementEnd::Cancelled {
                    events(BackupEvent::Log {
                        line: crate::audit::redact_secrets(&format!(
                            "Statement {} failed: {}",
                            index + 1,
                            error.message
                        )),
                    });
                }
            }
            CoreEvent::ResultStarted { result, .. } => {
                // A file's results are not shown: they are not kept either.
                session.results().remove(result);
            }
            CoreEvent::Notice { notice, .. } => events(BackupEvent::Log {
                line: crate::audit::redact_secrets(&notice.message),
            }),
            CoreEvent::ScriptFinished { summary, .. } => {
                failures = summary.failures;
                for failure in &mut failures {
                    failure.message = crate::audit::redact_secrets(&failure.message);
                }
            }
            CoreEvent::StatementStarted { .. }
            | CoreEvent::Rows { .. }
            | CoreEvent::ResultEnded { .. }
            | CoreEvent::ErrorPaused { .. }
            | CoreEvent::HistoryWarning { .. } => {}
        }
    }
    events(BackupEvent::Statements { done, total });
    if cancel.is_cancelled() {
        return Err(BackupError::Cancelled);
    }
    if failed > 0 && on_error == OnError::Stop {
        // The statement it stopped at, with its line, so it is found in the file.
        let at = match failures.last() {
            Some(failure) => format!(
                "statement {} (line {}), which failed: {}",
                failure.index + 1,
                failure.line,
                failure.message
            ),
            None => "a failed statement".to_string(),
        };
        return Err(BackupError::Failed(format!(
            "the run stopped at {at}, after {done} of {total}"
        )));
    }
    let summary = FileRunSummary {
        done,
        failed,
        total,
        elapsed: started.elapsed(),
        failures,
    };
    Ok(summary)
}
