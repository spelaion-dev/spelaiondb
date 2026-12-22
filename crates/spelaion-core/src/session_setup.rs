//! How a new session starts (ADR-037): on a read-only connection, the engine's own read-only
//! mode first (ADR-053), then the connection's isolation level, its default schema and its
//! setup statements, applied by [`crate::open_connection`] every time a session opens,
//! reconnecting included. Nothing the user ran is ever re-run: only this, which is part of the
//! connection, as its host or its user are.
//!
//! Where the read-only barrier applies (a read-only connection, a type that confirms data
//! changes, a session that only reads), every setup statement is checked by
//! [`classify_session_setup`] before any of them runs: one that could write refuses the
//! session, whatever "ignore errors" says.

use std::time::Duration;

use futures_util::StreamExt;
use spelaion_config::{ConnectionFile, IsolationLevel, ResolvedConnection, Safeguards};
use spelaion_driver_api::TransactionState;

use crate::classify::classify_session_setup;
use crate::guard::comment_readings;
use crate::objects::{active_schema, set_active_schema};
use crate::session::CoreEvent;
use crate::{Session, SessionHealth};

/// Why a session could not start as its connection says.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SetupError {
    /// A setup statement may not run here: nothing of the setup ran.
    #[error(
        "the session setup's statement {index} of {total} cannot run on this session: {reason}"
    )]
    Refused {
        /// 1-based.
        index: usize,
        total: usize,
        reason: String,
    },
    /// A setup statement failed, and errors are not ignored.
    #[error("the session setup's statement {index} of {total} failed: {message}")]
    Failed {
        index: usize,
        total: usize,
        message: String,
    },
    /// The engine's read-only mode could not be set on a read-only connection (ADR-053).
    #[error("could not make the session read-only: {message}")]
    ReadOnly { message: String },
    #[error("could not set the isolation level to {level}: {message}")]
    Isolation { level: String, message: String },
    #[error("could not make {schema:?} the default schema: {message}")]
    Schema { schema: String, message: String },
    /// The setup left a transaction open: the session would start inside it.
    #[error(
        "the session setup left a transaction open: end it in the setup (COMMIT) or remove its BEGIN"
    )]
    TransactionLeftOpen,
    #[error("the session setup did not finish in {} s", after.as_secs())]
    Timeout { after: Duration },
    /// The connection was lost while the session was being set up.
    #[error("the connection was lost during the session setup: {0}")]
    Lost(String),
    /// The setup moved a SQL Server session that opens one database of several to another
    /// database (`USE`): each of its sessions is the database it logged into (ADR-094 point 4).
    #[error(
        "the session setup moved this session from {expected:?} to {found:?}: a connection that opens several databases opens each in its own session, so remove the USE from its setup"
    )]
    MovedDatabase { expected: String, found: String },
}

/// A setup statement that failed and was skipped, because the connection ignores setup errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedSetup {
    /// 1-based.
    pub index: usize,
    /// The start of the statement, to recognize it.
    pub statement: String,
    pub message: String,
}

/// What the setup of a new session did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetupReport {
    /// Setup statements that ran (skipped ones included).
    pub statements: usize,
    pub skipped: Vec<SkippedSetup>,
}

/// Whether the read-only barrier applies to this connection's session setup: read-only
/// connections and types that confirm data changes (Production). Sessions that only read add
/// themselves through [`crate::OpenOptions::read_only_session`].
pub fn setup_is_restricted(resolved: &ResolvedConnection) -> bool {
    resolved.params.read_only || resolved.safeguards().confirm_data_changes
}

/// [`classify_session_setup`], as every version of the server reads the statement's comments
/// (ADR-118): nobody is asked before a setup runs, so all of them must pass.
fn setup_allowed(
    dialect: &dyn spelaion_driver_api::Dialect,
    engine: &str,
    statement: &str,
) -> Result<(), String> {
    classify_session_setup(engine, statement)?;
    comment_readings(dialect, statement)
        .iter()
        .try_for_each(|reading| classify_session_setup(engine, reading))
}

/// Checks every statement of `setup` without running anything: where `restricted`, each must
/// pass the read-only barrier. The connection form calls it before saving, and
/// [`apply_session_setup`] before running.
pub fn check_session_setup(
    session_dialect: &dyn spelaion_driver_api::Dialect,
    engine: &str,
    setup: &str,
    restricted: bool,
) -> Result<usize, SetupError> {
    let spans = session_dialect.split_statements(setup);
    let total = spans.len();
    if restricted {
        for (i, span) in spans.iter().enumerate() {
            setup_allowed(session_dialect, engine, span.text(setup)).map_err(|reason| {
                SetupError::Refused {
                    index: i + 1,
                    total,
                    reason,
                }
            })?;
        }
    }
    Ok(total)
}

/// The check the connection form runs before saving a connection file (ADR-037), with the
/// safeguards of its type: a setup that the session would refuse is refused now, with the same
/// message. Opening a session checks it again whatever was saved.
pub fn check_file_setup(file: &ConnectionFile, safeguards: &Safeguards) -> Result<(), SetupError> {
    let Some(setup) = &file.session.setup else {
        return Ok(());
    };
    let Some(dialect) = crate::dialect_of(file.engine) else {
        return Ok(());
    };
    let restricted = file.read_only || safeguards.confirm_data_changes;
    check_session_setup(dialect.as_ref(), dialect.name(), setup, restricted).map(|_| ())
}

/// The longest a statement is quoted in an import's "not imported" line.
const QUOTED_STATEMENT: usize = 120;

/// An imported connection's session setup (SDB-104), checked before it is shown or saved, as
/// the connection form checks a typed one. Where the read-only barrier applies (a read-only
/// connection, a type that confirms data changes, or a type that cannot be resolved, which
/// may be one), every statement must pass [`classify_session_setup`]: one that does not is
/// taken out of the setup and listed in the connection's `unmapped` lines with the reason,
/// never dropped silently and never run. Elsewhere the setup is the user's own file and comes
/// in whole. `kind` is the connection type the import's `env` resolves to.
pub fn vet_imported_setup(
    connection: &mut spelaion_config::ImportedConnection,
    kind: &Result<Option<spelaion_config::ConnectionType>, spelaion_config::ResolveError>,
) {
    let setup = connection.session.setup.trim().to_string();
    if setup.is_empty() {
        return;
    }
    let restricted = connection.read_only
        || match kind {
            Ok(Some(kind)) => kind.safeguards.confirm_data_changes,
            Ok(None) => false,
            Err(_) => true,
        };
    if !restricted {
        return;
    }
    let refuse_all = |connection: &mut spelaion_config::ImportedConnection, reason: &str| {
        connection.unmapped.push(format!(
            "Session setup: {} (not imported: {reason})",
            quoted(&setup)
        ));
        connection.session.setup.clear();
    };
    // Fail closed: what cannot be checked is not imported.
    let Ok(engine) = connection.engine else {
        refuse_all(
            connection,
            "its engine is unknown, so its statements cannot be checked",
        );
        return;
    };
    let Some(dialect) = crate::dialect_of(engine) else {
        refuse_all(
            connection,
            "its statements cannot be checked for this engine",
        );
        return;
    };
    // The refused statements are cut out of the text and everything else stays as written
    // (separators, comments, batches), so no two kept statements can run together.
    let mut kept = setup.clone();
    let mut refused = Vec::new();
    for span in dialect.split_statements(&setup).iter().rev() {
        let statement = span.text(&setup);
        if let Err(reason) = setup_allowed(dialect.as_ref(), dialect.name(), statement) {
            refused.push(format!(
                "Session setup: {} (not imported: {reason})",
                quoted(statement)
            ));
            kept.replace_range(span.start..span.end, "");
        }
    }
    if refused.is_empty() {
        return;
    }
    refused.reverse();
    // What is left is checked again as a whole, as it would run; if it does not pass, none of
    // it is imported.
    let left = dialect.split_statements(&kept);
    if check_session_setup(dialect.as_ref(), dialect.name(), &kept, true).is_err() {
        refuse_all(connection, "what is left of it does not pass the check");
        connection.unmapped.extend(refused);
        connection.session.ignore_setup_errors = false;
        return;
    }
    connection.session.setup = if left.is_empty() {
        String::new()
    } else {
        kept.trim().to_string()
    };
    if connection.session.setup.is_empty() {
        connection.session.ignore_setup_errors = false;
    }
    connection.unmapped.extend(refused);
}

/// A statement on one line for a list, cut at [`QUOTED_STATEMENT`] characters.
fn quoted(statement: &str) -> String {
    let line = statement.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > QUOTED_STATEMENT {
        let cut: String = line.chars().take(QUOTED_STATEMENT).collect();
        format!("`{cut}…`")
    } else {
        format!("`{line}`")
    }
}

/// The statement that makes a read-only connection's session read-only in the engine itself
/// (ADR-053), run before anything else when it opens: every transaction of the session is then
/// read-only, so a function that writes behind a `SELECT` fails too. `None` where the engine has
/// no such mode for a session (SQL Server: the core's check is the barrier there) or the
/// connection already opens its file read-only (SQLite, DuckDB).
pub fn read_only_statement(engine: &str) -> Option<&'static str> {
    match engine {
        "postgres" => Some("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY"),
        "mysql" | "mariadb" => Some("SET SESSION TRANSACTION READ ONLY"),
        // Set only where the session is not read-only already ([`Session::clickhouse_read_only`]).
        "clickhouse" => Some(crate::readonly::CLICKHOUSE_READ_ONLY),
        _ => None,
    }
}

/// Whether a read-only connection's session is read back from the server once it is set up:
/// where the core sets the session's read-only mode, and on Firebird, whose plugin starts
/// every transaction of a read-only connection read-only (SDB-319).
pub fn read_only_is_read_back(engine: &str) -> bool {
    read_only_statement(engine).is_some() || engine == "firebird"
}

/// The statement that sets the session's isolation level, by engine; `None` where the engine
/// has a single level (the configuration refuses one there).
pub fn isolation_statement(engine: &str, level: IsolationLevel) -> Option<String> {
    let words = level.sql();
    match engine {
        "postgres" if level != IsolationLevel::Snapshot => Some(format!(
            "SET SESSION CHARACTERISTICS AS TRANSACTION ISOLATION LEVEL {words}"
        )),
        "mysql" | "mariadb" if level != IsolationLevel::Snapshot => {
            Some(format!("SET SESSION TRANSACTION ISOLATION LEVEL {words}"))
        }
        "sqlserver" => Some(format!("SET TRANSACTION ISOLATION LEVEL {words}")),
        _ => None,
    }
}

pub(crate) fn needs_session_setup(resolved: &ResolvedConnection, engine: &str) -> bool {
    let config = &resolved.session;
    (resolved.params.read_only && read_only_statement(engine).is_some())
        || config.setup.is_some()
        || config.schema.is_some()
        || config.isolation.is_some()
}

/// Sets up a session that has just opened: the engine's read-only mode on a read-only
/// connection (ADR-053), the isolation level, then the default schema, then the setup
/// statements, within the connection's connect timeout. Statements are run as the
/// core's own (not recorded in the history, never inside the manual-commit transaction).
pub async fn apply_session_setup(
    session: &Session,
    resolved: &ResolvedConnection,
    restricted: bool,
) -> Result<SetupReport, SetupError> {
    if !needs_session_setup(resolved, session.dialect().name()) {
        return Ok(SetupReport::default());
    }
    let after = resolved.params.connect_timeout();
    match tokio::time::timeout(after, apply(session, resolved, restricted)).await {
        Ok(result) => result,
        Err(_) => {
            let _ = session.cancel().await;
            Err(SetupError::Timeout { after })
        }
    }
}

async fn apply(
    session: &Session,
    resolved: &ResolvedConnection,
    restricted: bool,
) -> Result<SetupReport, SetupError> {
    let config = &resolved.session;
    let dialect = session.dialect().clone();
    let engine = dialect.name();
    // Every statement is checked before anything runs.
    if let Some(setup) = &config.setup {
        check_session_setup(dialect.as_ref(), engine, setup, restricted)?;
    }

    // Before anything else, so the setup itself runs read-only (ADR-053).
    if resolved.params.read_only
        && let Some(statement) = read_only_statement(engine)
    {
        if statement == crate::readonly::CLICKHOUSE_READ_ONLY {
            session
                .clickhouse_read_only()
                .await
                .map_err(|e| SetupError::ReadOnly {
                    message: e.to_string(),
                })?;
        } else {
            run_statement(session, statement)
                .await
                .map_err(|message| SetupError::ReadOnly { message })?;
        }
        lost(session)?;
    }

    if let Some(level) = config.isolation {
        let statement =
            isolation_statement(engine, level).ok_or_else(|| SetupError::Isolation {
                level: level.as_str().into(),
                message: "this engine has a single isolation level".into(),
            })?;
        run_statement(session, &statement)
            .await
            .map_err(|message| SetupError::Isolation {
                level: level.as_str().into(),
                message,
            })?;
        lost(session)?;
    }

    if let Some(schema) = &config.schema {
        let failed = |message: String| SetupError::Schema {
            schema: schema.clone(),
            message,
        };
        set_active_schema(session, schema)
            .await
            .map_err(|e| failed(e.to_string()))?;
        lost(session)?;
        // PostgreSQL accepts a search_path naming a schema that does not exist: what the
        // session finds now says whether it took.
        let now = active_schema(session).await.map_err(failed)?;
        let same = match (&now, engine) {
            (Some(now), "postgres") => now == schema,
            (Some(now), _) => now.eq_ignore_ascii_case(schema),
            (None, _) => false,
        };
        if !same {
            return Err(failed(
                "it does not exist, or this user cannot use it".into(),
            ));
        }
    }

    let mut report = SetupReport::default();
    if let Some(setup) = &config.setup {
        let spans = dialect.split_statements(setup);
        let total = spans.len();
        for (i, span) in spans.iter().enumerate() {
            let text = span.text(setup);
            report.statements += 1;
            let result = run_statement(session, text).await;
            lost(session)?;
            match result {
                Ok(()) => {}
                Err(message) if config.ignore_setup_errors => report.skipped.push(SkippedSetup {
                    index: i + 1,
                    statement: start_of(text),
                    message,
                }),
                Err(message) => {
                    return Err(SetupError::Failed {
                        index: i + 1,
                        total,
                        message,
                    });
                }
            }
        }
    }

    // A session never starts inside a transaction the setup opened.
    match session.connection().transaction_state().await {
        Ok(TransactionState::Idle) | Err(_) => {}
        Ok(TransactionState::Open | TransactionState::Failed) => {
            return Err(SetupError::TransactionLeftOpen);
        }
    }
    lost(session)?;
    Ok(report)
}

/// Runs one statement as the core's own; rows it returns are not kept.
async fn run_statement(session: &Session, sql: &str) -> Result<(), String> {
    let mut events = session.run_generated(sql);
    let mut failure = None;
    while let Some(event) = events.next().await {
        match event {
            CoreEvent::StatementFailed { error, .. } => failure = Some(error.message),
            CoreEvent::ResultStarted { result, .. } => {
                session.results().remove(result);
            }
            CoreEvent::StatementStarted { .. }
            | CoreEvent::StatementFinished { .. }
            | CoreEvent::Rows { .. }
            | CoreEvent::ResultEnded { .. }
            | CoreEvent::Notice { .. }
            | CoreEvent::ScriptFinished { .. }
            | CoreEvent::ErrorPaused { .. }
            | CoreEvent::HistoryWarning { .. } => {}
        }
    }
    failure.map_or(Ok(()), Err)
}

/// A lost connection ends the setup, whatever "ignore errors" says.
fn lost(session: &Session) -> Result<(), SetupError> {
    match &*session.health().borrow() {
        SessionHealth::Alive => Ok(()),
        SessionHealth::Lost { reason } => Err(SetupError::Lost(reason.clone())),
        SessionHealth::IdleClosed { .. } => Err(SetupError::Lost("the session was closed".into())),
    }
}

/// The first line of a statement, at most 80 characters.
fn start_of(statement: &str) -> String {
    let line = statement.trim().lines().next().unwrap_or_default();
    let mut out: String = line.chars().take(80).collect();
    if out.len() < line.len() || statement.trim().lines().nth(1).is_some() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_mode_by_engine() {
        assert_eq!(
            read_only_statement("postgres"),
            Some("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY")
        );
        assert_eq!(
            read_only_statement("mysql"),
            Some("SET SESSION TRANSACTION READ ONLY")
        );
        assert_eq!(read_only_statement("clickhouse"), Some("SET readonly = 2"));
        assert_eq!(read_only_statement("sqlserver"), None);
        assert_eq!(read_only_statement("sqlite"), None);
        assert_eq!(read_only_statement("duckdb"), None);
    }

    #[test]
    fn isolation_statements_by_engine() {
        assert_eq!(
            isolation_statement("postgres", IsolationLevel::RepeatableRead).as_deref(),
            Some("SET SESSION CHARACTERISTICS AS TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        );
        assert_eq!(
            isolation_statement("mysql", IsolationLevel::ReadCommitted).as_deref(),
            Some("SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED")
        );
        assert_eq!(
            isolation_statement("sqlserver", IsolationLevel::Snapshot).as_deref(),
            Some("SET TRANSACTION ISOLATION LEVEL SNAPSHOT")
        );
        assert_eq!(
            isolation_statement("postgres", IsolationLevel::Snapshot),
            None
        );
        assert_eq!(
            isolation_statement("sqlite", IsolationLevel::Serializable),
            None
        );
        assert_eq!(
            isolation_statement("duckdb", IsolationLevel::Serializable),
            None
        );
    }

    #[test]
    fn skipped_statements_are_shown_by_their_start() {
        assert_eq!(start_of("  set x = 1  "), "set x = 1");
        assert_eq!(start_of("select 1\nfrom t"), "select 1…");
        let long = "x".repeat(100);
        assert_eq!(start_of(&long).chars().count(), 81);
    }
}
