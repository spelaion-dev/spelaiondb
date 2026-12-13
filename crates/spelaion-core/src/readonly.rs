//! Read-only execution with limits (ADR-008, layers 3 to 5; ADR-020 for the other engines).
//! Used by the MCP.
//!
//! Layers, from the outside in:
//! 1. Classifier ([`classify_read_only`]): only recognised reads, nothing that reaches
//!    outside the database.
//! 2. The engine's own barrier, always ending in `ROLLBACK`:
//!    - PostgreSQL: `BEGIN READ ONLY` with `statement_timeout`;
//!    - SQLite: a connection opened read-only plus `PRAGMA query_only`;
//!    - MySQL and MariaDB: `START TRANSACTION READ ONLY`, after making the session read
//!      strings as the classifier does ([`Session::mysql_default_quoting`]);
//!    - SQL Server: a transaction that is always rolled back (it has no read-only one);
//!      `EXPLAIN` becomes `SET SHOWPLAN_XML ON`, under which nothing runs;
//!    - DuckDB: `enable_external_access = false` (no files, network nor extensions; it
//!      cannot be turned back on) and `BEGIN TRANSACTION READ ONLY`, on a database opened
//!      read-only unless the connection lets agents write.
//!    - ClickHouse (no transactions): the session's `readonly` setting
//!      ([`Session::clickhouse_read_only`]). Once set the server refuses every write and DDL,
//!      and every way of setting it back (`SET`, a query's `SETTINGS`, a request's
//!      parameters), for as long as the session lives; its plugin never lets a lost session be
//!      replaced by a new one, which would not have it.
//!    - Trino and Presto: `START TRANSACTION READ ONLY`, which the server enforces for every
//!      catalog (`READ_ONLY_VIOLATION`), always rolled back.
//!    - Firebird: `SET TRANSACTION READ ONLY`, read back from `MON$TRANSACTIONS` before the
//!      statement runs ([`Session::firebird_read_only`]), always rolled back. The server
//!      refuses every write in it, also in a procedure and an autonomous transaction; a
//!      sequence still moves on, which the classifier refuses (`GEN_ID`, `NEXT VALUE FOR`).
//! 3. Limits: maximum time and maximum number of rows.
//!
//! None of them replaces a read-only database user, which is the only real guarantee
//! (a function with side effects looks like a read).

use std::time::{Duration, Instant};

use futures_util::StreamExt;
use spelaion_driver_api::{
    ColumnMeta, Connection, DriverError, ExecEvent, ExecOptions, TransactionState, Value,
};

use crate::agent_functions::classify_agent_read;
use crate::classify::{
    ReadKind, WriteEstimatePlan, classify_write_estimate, reject_mysql_executable_comments,
};
use crate::server_family::first_row;
use crate::{ServerFamily, Session};

#[derive(Debug, Clone)]
pub struct ReadLimits {
    pub max_rows: usize,
    pub timeout: Duration,
}

impl Default for ReadLimits {
    fn default() -> Self {
        Self {
            max_rows: 200,
            timeout: Duration::from_secs(30),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReadResult {
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<Value>>,
    /// There were more rows than `max_rows`.
    pub truncated: bool,
    pub kind: ReadKind,
    pub elapsed: Duration,
    /// Positions of the columns the connection masks (ADR-051): their values in `rows` are
    /// the mask (NULL stays NULL).
    pub masked: Vec<usize>,
}

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// The classifier rejected it: nothing was sent to the server.
    #[error("rejected: {0}")]
    Rejected(String),
    /// It calls a function that is not on the list agents may call on this connection
    /// (ADR-072): nothing was sent to the server.
    #[error("rejected: {0}")]
    FunctionNotListed(String),
    #[error("exceeded the time limit of {} s", .0.as_secs())]
    Timeout(Duration),
    #[error("{0}")]
    Database(#[from] DriverError),
    #[error("read-only mode is not available for {0}")]
    Unsupported(String),
}

/// DuckDB without files, network nor extensions, for agents. DuckDB refuses to turn it back on
/// while the database is open, so a statement cannot undo it.
pub(crate) const DUCKDB_NO_EXTERNAL_ACCESS: &str = "set enable_external_access = false";

/// ClickHouse's read barrier: reads only, for the rest of the session. `2` and not `1`: the
/// session may still change other settings (a time limit), never `readonly` itself.
pub(crate) const CLICKHOUSE_READ_ONLY: &str = "SET readonly = 2";

/// What the session's `readonly` setting is now: `0` writable; `1` or `2` read-only already
/// (the user's own profile may set it, and then it cannot be set again).
const CLICKHOUSE_READ_ONLY_NOW: &str = "SELECT toString(getSetting('readonly'))";

/// How read-only a ClickHouse session is once [`Session::clickhouse_read_only`] has run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClickhouseReadOnly {
    /// `readonly = 2`: reads, and settings other than `readonly`.
    SettingsAllowed,
    /// `readonly = 1` (the user's own profile): reads, and no setting at all.
    NoSettings,
}

/// Firebird's read barrier: a read-only transaction (SDB-319).
pub(crate) const FIREBIRD_READ_ONLY: &str = "SET TRANSACTION READ ONLY";

/// Whether the session's transaction is read-only, as Firebird says: `1` when it is.
const FIREBIRD_READ_ONLY_NOW: &str =
    "SELECT MON$READ_ONLY FROM MON$TRANSACTIONS WHERE MON$TRANSACTION_ID = CURRENT_TRANSACTION";

/// Name of the server-side cursor used in PostgreSQL.
const CURSOR: &str = "spelaion_readonly";

/// Margin of the client timer over `statement_timeout` in PostgreSQL.
const CLIENT_GRACE: Duration = Duration::from_secs(2);

// ----------------------------------------------------------------- Oracle's read barrier (ADR-092)
//
// Oracle has no read-only transaction we can rely on (a function with an autonomous transaction
// writes from inside a `SELECT`, even in one, and undoes any session setting that would stop it;
// ADR-059's note of 2026-11-23). Its barrier is the database's: a user the database itself keeps
// read-only, in a database with no way for that user's code to reach a writable session. The core
// never makes any of this true; it only reads whether it is, at open and before each agent read,
// and refuses otherwise. None of the queries returns a secret.

/// Whether an Oracle session is safely read-only (ADR-092), and why not when it is not. Read on an
/// open session at open and exposed for the connection test (SDB-477). `ReadOnly` is the only pass;
/// every other variant is a reason the session is refused read-only mode and agents.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "bindings", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum OracleReadOnly {
    /// Every answer passed.
    ReadOnly,
    /// The user is not read-only: `SYS.USER_USERS.READ_ONLY` is not `YES`, or a `ROLLBACK` was
    /// accepted.
    Writable,
    /// Before Oracle 23ai: `SYS.USER_USERS` has no `READ_ONLY` column, so no read-only user exists.
    NoReadOnlyUsers,
    /// A common user (it spans the container database), which the barrier does not accept.
    CommonUser,
    /// The user cannot read a `SYS` view the check needs (ORA-00942); `view` is the first that
    /// failed. A missing grant is a no.
    MissingGrant { view: String },
    /// The database has database links, whose remote code runs in a writable session.
    Links { count: u32 },
    /// The database has Java outside Oracle's own schemas, which can open a writable session.
    UserJava { count: u32 },
    /// A non-Oracle principal has a `connect` network access control entry, which can write out.
    HostAces { count: u32 },
    /// The database has a library outside Oracle's own schemas, which an external procedure writes
    /// through.
    Libraries { count: u32 },
    /// The check could not run (an unexpected error); `message` says what, with no secret.
    CheckFailed { message: String },
}

impl OracleReadOnly {
    /// Why a session with this result is not offered read-only mode or agents, naming what a DBA
    /// must set; `None` only for [`OracleReadOnly::ReadOnly`]. No secret ever appears.
    pub fn refusal(&self) -> Option<String> {
        match self {
            OracleReadOnly::ReadOnly => None,
            OracleReadOnly::Writable => Some(ORACLE_NOT_READ_ONLY.to_string()),
            OracleReadOnly::NoReadOnlyUsers => Some(
                "this Oracle release has no read-only users (before 23ai): read-only mode and agents need Oracle 23ai or later"
                    .to_string(),
            ),
            OracleReadOnly::CommonUser => Some(
                "this Oracle user is a common user, which the read-only barrier does not accept: use a local user in the pluggable database, kept read-only"
                    .to_string(),
            ),
            OracleReadOnly::MissingGrant { view } => Some(format!(
                "the Oracle read-only check cannot read SYS.{view} (and the other dictionary views it needs): a DBA must grant the user SELECT on them, or SELECT_CATALOG_ROLE"
            )),
            OracleReadOnly::Links { .. } => Some(ORACLE_HAS_LINK.to_string()),
            OracleReadOnly::UserJava { .. } => Some(ORACLE_HAS_JAVA.to_string()),
            OracleReadOnly::HostAces { .. } => Some(ORACLE_HAS_ACE.to_string()),
            OracleReadOnly::Libraries { .. } => Some(ORACLE_HAS_LIBRARY.to_string()),
            OracleReadOnly::CheckFailed { message } => {
                Some(format!("the Oracle read-only check could not run: {message}"))
            }
        }
    }
}

/// The Oracle read barrier's state on a session — the single source of whether it may be read from
/// (ADR-060, one enum with its transitions in one place: [`crate::open_connection`] sets it, nothing
/// else). `NotChecked` until the check runs, so a session opened without a read-only purpose is never
/// mistaken for one that passed. For a non-Oracle session it stays `NotChecked` and is ignored (the
/// engine's own answer is used instead).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OracleBarrier {
    /// The barrier has not run on this session: a read is refused.
    NotChecked,
    /// The barrier ran: [`OracleReadOnly::ReadOnly`] is the pass, any other variant a refusal.
    Checked(OracleReadOnly),
}

impl OracleBarrier {
    /// Why a read may not run on this Oracle session, if it may not; `None` only when the barrier
    /// ran and passed.
    pub fn refusal(&self) -> Option<String> {
        match self {
            OracleBarrier::NotChecked => Some(ORACLE_NOT_CHECKED.to_string()),
            OracleBarrier::Checked(result) => result.refusal(),
        }
    }
}

/// Why a read may not run on a session the barrier never checked.
const ORACLE_NOT_CHECKED: &str = "this Oracle session was not checked for read-only: open it as a read-only connection or for an agent read, so the barrier runs first";

/// The dictionary's answer: whether the database keeps the session's user read-only, and whether it
/// is a common user.
const ORACLE_USER: &str = "select read_only, common from sys.user_users";
/// No database link at all: its remote code runs in a writable session (ADR-092, point 1). Needs a
/// DBA's grant to read, which a read-only user does not have by default.
const ORACLE_LINKS: &str = "select count(*) from sys.dba_db_links";
/// No Java outside Oracle's own schemas: a user's Java opens a writable JDBC session (2026-11-28).
const ORACLE_JAVA: &str = "select count(*) from sys.dba_objects o \
     where o.object_type like 'JAVA%' and not exists (select 1 from sys.dba_users u \
     where u.username = o.owner and u.oracle_maintained = 'Y')";
/// No `connect` host ACE for a non-Oracle principal: Oracle gates every outbound socket behind one,
/// so a non-Oracle user's network write-back needs it (2026-11-30; the view stores it upper-case).
const ORACLE_ACE: &str = "select count(*) from sys.dba_host_aces a \
     where lower(a.privilege) = 'connect' and a.principal not in (select u.username \
     from sys.dba_users u where u.oracle_maintained = 'Y')";
/// No library outside Oracle's own schemas: an external procedure needs one (2026-11-30).
const ORACLE_LIBRARY: &str = "select count(*) from sys.dba_libraries l \
     where l.owner not in (select u.username from sys.dba_users u where u.oracle_maintained = 'Y')";

/// The refusals name what a DBA must set, never a secret (a link's name could appear, its password
/// never; here not even the name).
const ORACLE_NOT_READ_ONLY: &str = "Oracle reads and agents need a user the database keeps read-only: a DBA must run ALTER USER … READ ONLY (Oracle 23ai or later)";
const ORACLE_HAS_LINK: &str = "this Oracle database has a database link, whose remote code runs in a writable session: a DBA must drop every link before read-only mode and agents are offered";
const ORACLE_HAS_JAVA: &str = "this Oracle database has Java outside Oracle's own schemas, which can open a writable session: a DBA must drop it before read-only mode and agents are offered";
const ORACLE_HAS_ACE: &str = "this Oracle database has a network access control entry for a non-Oracle user, which can write over the network: a DBA must remove it before read-only mode and agents are offered";
const ORACLE_HAS_LIBRARY: &str = "this Oracle database has a library outside Oracle's own schemas, which an external procedure can write through: a DBA must drop it before read-only mode and agents are offered";

/// Whether a single statement failed, with its error text; `None` when it ran. Used for the
/// ROLLBACK probe, whose refusal (ORA-28194) is the proof the session is read-only.
async fn statement_error(connection: &dyn Connection, sql: &str) -> Option<String> {
    let mut events = match connection.execute(sql, &ExecOptions::default()).await {
        Ok(events) => events,
        Err(error) => return Some(error.to_string()),
    };
    while let Some(event) = events.next().await {
        if let Err(error) = event {
            return Some(error.to_string());
        }
    }
    None
}

/// The count of a `select count(*)` query; `None` when it could not run (a count query always
/// returns one row otherwise), which for a `SYS` view is a missing grant.
async fn oracle_count(connection: &dyn Connection, sql: &str) -> Option<u32> {
    first_row(connection, sql)
        .await
        .and_then(|row| row.first().and_then(|value| value.parse().ok()))
}

/// The four answers a writable user could change after the session opened (ADR-092): no link, no
/// user Java, no non-Oracle network ACE, no user library. Asked at open and before each agent read.
async fn oracle_dynamic(connection: &dyn Connection) -> OracleReadOnly {
    for (sql, view, kind) in [
        (ORACLE_LINKS, "DBA_DB_LINKS", OracleKind::Links),
        (ORACLE_JAVA, "DBA_OBJECTS", OracleKind::UserJava),
        (ORACLE_ACE, "DBA_HOST_ACES", OracleKind::HostAces),
        (ORACLE_LIBRARY, "DBA_LIBRARIES", OracleKind::Libraries),
    ] {
        match oracle_count(connection, sql).await {
            None => {
                return OracleReadOnly::MissingGrant {
                    view: view.to_string(),
                };
            }
            Some(0) => {}
            Some(count) => return kind.with(count),
        }
    }
    OracleReadOnly::ReadOnly
}

/// Which dynamic answer a count belongs to.
enum OracleKind {
    Links,
    UserJava,
    HostAces,
    Libraries,
}

impl OracleKind {
    fn with(self, count: u32) -> OracleReadOnly {
        match self {
            OracleKind::Links => OracleReadOnly::Links { count },
            OracleKind::UserJava => OracleReadOnly::UserJava { count },
            OracleKind::HostAces => OracleReadOnly::HostAces { count },
            OracleKind::Libraries => OracleReadOnly::Libraries { count },
        }
    }
}

/// The whole check on an open Oracle session (ADR-092): the dictionary's read-only and common-user
/// flags, the ROLLBACK probe (sent right after connect and before the session setup, ADR-037), then
/// the four dynamic answers. Exposed so the connection test (SDB-477) runs it as a step.
pub async fn oracle_read_only(connection: &dyn Connection) -> OracleReadOnly {
    match first_row(connection, ORACLE_USER).await {
        // Before 23ai the READ_ONLY column is absent, so the query cannot run.
        None => return OracleReadOnly::NoReadOnlyUsers,
        Some(row) => {
            if row.get(1).map(String::as_str) == Some("YES") {
                return OracleReadOnly::CommonUser;
            }
            if row.first().map(String::as_str) != Some("YES") {
                return OracleReadOnly::Writable;
            }
        }
    }
    match statement_error(connection, "rollback").await {
        Some(error) if error.contains("ORA-28194") => {}
        _ => return OracleReadOnly::Writable,
    }
    oracle_dynamic(connection).await
}

/// The per-read re-check: the four dynamic answers mapped to their reason; `None` when they pass.
pub(crate) async fn oracle_reads_allowed(connection: &dyn Connection) -> Option<String> {
    oracle_dynamic(connection).await.refusal()
}

impl Session {
    /// Ends an Oracle read by the driver's transaction state (ADR-092, point 4), never a `ROLLBACK`:
    /// idle is reused; open, failed or unreadable closes the session (a read-only user cannot roll
    /// back, ORA-28194), so the next read opens and checks a fresh one. Used by agents' reads and,
    /// on a session that passed the barrier, by the streaming export, column statistics and the data
    /// search (SDB-478).
    pub(crate) async fn end_oracle_read(&self) {
        match self.connection().transaction_state().await {
            Ok(TransactionState::Idle) => {}
            _ => self.mark_lost(
                "the Oracle read left a transaction open, which a read-only user cannot roll back; the session is closed",
            ),
        }
    }

    /// Runs a single read statement with limits. It never leaves a transaction open.
    pub async fn run_read_only(
        &self,
        sql: &str,
        limits: &ReadLimits,
    ) -> Result<ReadResult, ReadError> {
        let engine = self.dialect().name();
        let sql = sql.trim().trim_end_matches(';').trim();
        reject_mysql_executable_comments(engine, sql).map_err(ReadError::Rejected)?;
        // What an agent sends: the read-only classifier, then the functions agents may call
        // (ADR-072).
        let kind = classify_agent_read(engine, sql, self.agent_functions())?;
        // A server of PostgreSQL's protocol that accepts `BEGIN READ ONLY` and still writes, or
        // Babelfish, whose T-SQL reaches PostgreSQL's functions past SQL Server's rolled-back
        // transaction, has no second layer (SDB-169, SDB-313): nothing is sent.
        if let Some(reason) = self.read_only_transaction_refusal() {
            return Err(ReadError::Unsupported(reason));
        }
        let started = Instant::now();

        let run = async {
            match engine {
                "postgres" => self.read_postgres(sql, kind, limits).await,
                "sqlite" => {
                    // Redundant if the connection was opened read-only, on purpose.
                    self.drain("pragma query_only = on").await?;
                    self.collect(sql, limits.max_rows).await
                }
                "mysql" => {
                    self.mysql_default_quoting()
                        .await
                        .map_err(ReadError::Rejected)?;
                    self.rolled_back("start transaction read only", sql, limits)
                        .await
                }
                "sqlserver" => match kind {
                    ReadKind::Explain => self.showplan(sql, limits).await,
                    ReadKind::Query | ReadKind::Show => {
                        self.rolled_back("begin transaction", sql, limits).await
                    }
                },
                "duckdb" => {
                    self.drain(DUCKDB_NO_EXTERNAL_ACCESS).await?;
                    self.rolled_back("begin transaction read only", sql, limits)
                        .await
                }
                "clickhouse" => {
                    // The server stops the statement too, at the same limit, where the session
                    // may change settings (`readonly = 1` allows none: the client timer stops it).
                    if self.clickhouse_read_only().await? == ClickhouseReadOnly::SettingsAllowed {
                        let seconds = limits.timeout.as_secs().max(1);
                        self.drain(&format!("SET max_execution_time = {seconds}"))
                            .await?;
                    }
                    self.collect(sql, limits.max_rows).await
                }
                // Trino and Presto refuse every write in a read-only transaction
                // (`READ_ONLY_VIOLATION`), whatever the catalog's connector.
                "trino" => {
                    self.rolled_back("start transaction read only", sql, limits)
                        .await
                }
                "firebird" => {
                    self.firebird_read_only().await?;
                    let result = self.collect(sql, limits.max_rows).await;
                    let rollback = self.drain(self.rollback_statement()).await;
                    let result = result?;
                    rollback?;
                    Ok(result)
                }
                // Oracle's barrier is the read-only database user, proven at open (ADR-092). There
                // is no `SET TRANSACTION READ ONLY` (ADR-092, point 3): it would trap the session
                // in a snapshot it could never end. Re-check, before the read, the answers a
                // writable user could change after the session opened; then run the read; then end
                // by the transaction state, never a ROLLBACK (ADR-092, point 4).
                "oracle" => {
                    if let Some(reason) = oracle_reads_allowed(self.connection().as_ref()).await {
                        self.mark_lost(reason.clone());
                        return Err(ReadError::Unsupported(reason));
                    }
                    let result = self.collect(sql, limits.max_rows).await;
                    self.end_oracle_read().await;
                    result
                }
                other => Err(ReadError::Unsupported(other.into())),
            }
        };
        // In PostgreSQL `statement_timeout` (server side) leads: its error takes the normal
        // path, which does ROLLBACK without races. The client timer, with a margin, is only
        // the last resort (a hung network). If they were equal, the client cancellation
        // could arrive late and cancel the ROLLBACK itself, leaving the transaction open.
        let client_timeout = match engine {
            "postgres" => limits.timeout + CLIENT_GRACE,
            _ => limits.timeout,
        };
        let (columns, mut rows, truncated) = match tokio::time::timeout(client_timeout, run).await {
            Ok(result) => result?,
            Err(_) => {
                let _ = self.cancel().await;
                // SQLite's read has no transaction, nor has ClickHouse.
                if !matches!(engine, "sqlite" | "clickhouse") {
                    self.rollback_until_clean().await;
                }
                return Err(ReadError::Timeout(limits.timeout));
            }
        };
        // Agents never get a masked column's values (ADR-051). A plan shows the plan, not rows.
        let masked = match kind {
            ReadKind::Explain => Vec::new(),
            ReadKind::Query | ReadKind::Show => self.masking().mask_rows(&columns, &mut rows),
        };
        Ok(ReadResult {
            columns,
            rows,
            truncated,
            kind,
            elapsed: started.elapsed(),
            masked,
        })
    }

    /// The estimated plan of one agent's write, inside the engine's read barrier (ADR-071,
    /// point 9's note, SDB-638): the one write whose plan agents' reads accept, and only to say
    /// how many rows it would change before a person approves it. The statement must pass every
    /// barrier of an agent's write first ([`classify_write_estimate`]), and only PostgreSQL
    /// itself and SQL Server itself are asked, never a server of their protocols that is another
    /// one (`ServerFamily`):
    /// - PostgreSQL: `EXPLAIN (FORMAT JSON)` without `ANALYZE`, in `BEGIN READ ONLY` with
    ///   `statement_timeout`, always rolled back (nothing written, no sequence moved, no lock
    ///   left);
    /// - SQL Server: compiled under `SHOWPLAN_XML`, under which nothing runs. Compiling may
    ///   create the statistics of a column in its `WHERE` (`AUTO_CREATE_STATISTICS`), outside any
    ///   transaction, as the plan of a read with that `WHERE` already does: accepted, ADR-071.
    ///
    /// Returns the plan's cell. It never leaves a transaction open.
    pub(crate) async fn run_write_estimate(
        &self,
        sql: &str,
        limits: &ReadLimits,
    ) -> Result<ReadResult, ReadError> {
        let plan = classify_write_estimate(self.dialect().as_ref(), sql, self.agent_functions())?;
        match (&plan, self.server_family()) {
            (WriteEstimatePlan::Postgres(_), Some(ServerFamily::PostgreSql))
            | (WriteEstimatePlan::Sqlserver(_), None) => {}
            (WriteEstimatePlan::Postgres(_) | WriteEstimatePlan::Sqlserver(_), _) => {
                return Err(ReadError::Unsupported(
                    "the estimated plan of a write is only asked of PostgreSQL and SQL Server themselves"
                        .into(),
                ));
            }
        }
        if let Some(reason) = self.read_only_transaction_refusal() {
            return Err(ReadError::Unsupported(reason));
        }
        let started = Instant::now();
        let run = async {
            match &plan {
                WriteEstimatePlan::Postgres(explain) => {
                    self.read_postgres(explain, ReadKind::Explain, limits).await
                }
                // One driver request owns ON, the compiled statement and OFF.
                WriteEstimatePlan::Sqlserver(statement) => {
                    let events = self
                        .connection()
                        .execute_plan(statement, spelaion_driver_api::PlanMode::Estimated)
                        .await?;
                    self.collect_events(events, limits.max_rows).await
                }
            }
        };
        // As for reads: PostgreSQL's `statement_timeout` leads, the client timer is the last
        // resort.
        let client_timeout = match plan {
            WriteEstimatePlan::Postgres(_) => limits.timeout + CLIENT_GRACE,
            WriteEstimatePlan::Sqlserver(_) => limits.timeout,
        };
        let (columns, rows, truncated) = match tokio::time::timeout(client_timeout, run).await {
            Ok(result) => result?,
            Err(_) => {
                let _ = self.cancel().await;
                self.rollback_until_clean().await;
                return Err(ReadError::Timeout(limits.timeout));
            }
        };
        Ok(ReadResult {
            columns,
            rows,
            truncated,
            kind: ReadKind::Explain,
            elapsed: started.elapsed(),
            masked: Vec::new(),
        })
    }

    async fn read_postgres(
        &self,
        sql: &str,
        kind: ReadKind,
        limits: &ReadLimits,
    ) -> Result<(Vec<ColumnMeta>, Vec<Vec<Value>>, bool), ReadError> {
        self.drain("begin read only").await?;
        let result = async {
            let timeout_ms = limits.timeout.as_millis().min(i32::MAX as u128);
            self.drain(&format!("set local statement_timeout = {timeout_ms}"))
                .await?;
            match kind {
                // With a cursor only the rows that fit travel (plus one, to know if there are more).
                ReadKind::Query => {
                    self.drain(&format!("declare {CURSOR} no scroll cursor for {sql}"))
                        .await?;
                    self.collect(
                        &format!("fetch {} from {CURSOR}", limits.max_rows + 1),
                        limits.max_rows,
                    )
                    .await
                }
                ReadKind::Explain | ReadKind::Show => self.collect(sql, limits.max_rows).await,
            }
        }
        .await;
        // Always ROLLBACK: also after an error, which leaves the transaction aborted.
        let rollback = self.drain("rollback").await;
        let result = result?;
        rollback?;
        Ok(result)
    }

    /// Firebird's read barrier (SDB-319): starts a read-only transaction and reads back from
    /// the server that it is one before anything else runs in it. A server that made it
    /// writable gets it rolled back and the read refused: nothing is sent.
    pub(crate) async fn firebird_read_only(&self) -> Result<(), DriverError> {
        let connection = self.connection();
        let mut events = connection
            .execute(FIREBIRD_READ_ONLY, &ExecOptions::default())
            .await?;
        while let Some(event) = events.next().await {
            event?;
        }
        let read_only = match self.collect(FIREBIRD_READ_ONLY_NOW, 1).await {
            Ok((_, rows, _)) => matches!(
                rows.first().and_then(|row| row.first()),
                Some(Value::Int(1))
            ),
            Err(_) => false,
        };
        if !read_only {
            let _ = self.drain(self.rollback_statement()).await;
            return Err(DriverError::Other(
                "the server did not make the transaction read-only: nothing was run".into(),
            ));
        }
        Ok(())
    }

    /// Runs `sql` inside the transaction `begin` opens, and always rolls it back.
    async fn rolled_back(
        &self,
        begin: &str,
        sql: &str,
        limits: &ReadLimits,
    ) -> Result<(Vec<ColumnMeta>, Vec<Vec<Value>>, bool), ReadError> {
        self.drain(begin).await?;
        let result = self.collect(sql, limits.max_rows).await;
        let rollback = self.drain(self.rollback_statement()).await;
        let result = result?;
        rollback?;
        Ok(result)
    }

    /// SQL Server's plan: under `SHOWPLAN_XML` statements are compiled, never run. Each SET
    /// goes in a batch of its own, as SQL Server requires.
    async fn showplan(
        &self,
        sql: &str,
        limits: &ReadLimits,
    ) -> Result<(Vec<ColumnMeta>, Vec<Vec<Value>>, bool), ReadError> {
        let query = sql
            .get(..7)
            .filter(|word| word.eq_ignore_ascii_case("explain"))
            .map(|_| sql[7..].trim())
            .ok_or_else(|| ReadError::Rejected("EXPLAIN must come first".into()))?;
        // One driver request owns ON, the compiled query, and OFF. In particular, a timeout
        // dropping this future cannot skip OFF or let another actor request run in between.
        let events = self
            .connection()
            .execute_plan(query, spelaion_driver_api::PlanMode::Estimated)
            .await?;
        self.collect_events(events, limits.max_rows).await
    }

    /// MySQL and MariaDB: makes the session read strings and double quotes as the agents'
    /// checks do (SDB-116). They parse MySQL with its default `sql_mode`, where `\` escapes a
    /// quote and `"` starts a string. Under `NO_BACKSLASH_ESCAPES` or `ANSI_QUOTES` the server
    /// would end a string elsewhere, and text the checks saw inside a string (a `WHERE` hidden
    /// behind `-- `, a refused function) would run. So, on every call, before the statement and
    /// on the same session: the session's `sql_mode` is read, and if it has either mode it is
    /// set to the same list without them, then read again. `Err` names the mode that could not
    /// be taken away: the statement is then refused, never run.
    pub(crate) async fn mysql_default_quoting(&self) -> Result<(), String> {
        const LOOSE: [&str; 2] = ["NO_BACKSLASH_ESCAPES", "ANSI_QUOTES"];
        let read_mode = || async {
            let (_, rows, _) = self
                .collect("select @@session.sql_mode", 1)
                .await
                .map_err(|e| format!("could not read the session's sql_mode: {e}"))?;
            let mode = match rows.first().and_then(|row| row.first()) {
                Some(Value::Text(text)) => text.clone(),
                Some(Value::Null) | None => String::new(),
                Some(other) => other.to_string(),
            };
            Ok::<_, String>(
                mode.split(',')
                    .map(|m| m.trim().to_ascii_uppercase())
                    .filter(|m| !m.is_empty())
                    .collect::<Vec<_>>(),
            )
        };
        let modes = read_mode().await?;
        let loose: Vec<&String> = modes
            .iter()
            .filter(|m| LOOSE.contains(&m.as_str()))
            .collect();
        if loose.is_empty() {
            return Ok(());
        }
        let named = loose
            .iter()
            .map(|m| m.as_str())
            .collect::<Vec<_>>()
            .join(" and ");
        let kept: Vec<&str> = modes
            .iter()
            .map(String::as_str)
            .filter(|m| !LOOSE.contains(m))
            .collect();
        // Mode names are words of letters, digits and `_`; anything else is not written into
        // the statement.
        if kept
            .iter()
            .any(|m| !m.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        {
            return Err(format!(
                "the session's sql_mode has {named}, and its other modes could not be kept"
            ));
        }
        self.drain(&format!("set session sql_mode = '{}'", kept.join(",")))
            .await
            .map_err(|e| {
                format!("the session's sql_mode has {named}, and it could not be turned off: {e}")
            })?;
        let now = read_mode().await?;
        if let Some(still) = now.iter().find(|m| LOOSE.contains(&m.as_str())) {
            return Err(format!(
                "the session's sql_mode has {still}, and it could not be turned off"
            ));
        }
        Ok(())
    }

    /// The ROLLBACK that is harmless outside a transaction, in this engine.
    pub(crate) fn rollback_statement(&self) -> &'static str {
        match self.dialect().name() {
            "sqlserver" => "if @@trancount > 0 rollback",
            _ => "rollback",
        }
    }

    /// After a timeout cancellation: ROLLBACK until it works. Cancellation is asynchronous and
    /// may hit the ROLLBACK itself; a ROLLBACK outside a transaction is harmless.
    pub(crate) async fn rollback_until_clean(&self) {
        for _ in 0..5 {
            if self.drain(self.rollback_statement()).await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Makes this ClickHouse session read-only for the rest of its life, unless it already is
    /// (`readonly` cannot be set again once it is not `0`). Anything but a `0`, a `1` or a `2`
    /// fails closed.
    pub(crate) async fn clickhouse_read_only(&self) -> Result<ClickhouseReadOnly, DriverError> {
        let mut events = self
            .connection()
            .execute(CLICKHOUSE_READ_ONLY_NOW, &ExecOptions::default())
            .await?;
        let mut value = None;
        while let Some(event) = events.next().await {
            if let ExecEvent::Batch(batch) = event?
                && batch.num_rows() > 0
                && batch.num_columns() == 1
            {
                value =
                    Value::from_array(batch.column(0), 0, spelaion_driver_api::LogicalType::Text)
                        .map(|v| v.to_string());
            }
        }
        match value.as_deref() {
            Some("0") => {
                let mut events = self
                    .connection()
                    .execute(CLICKHOUSE_READ_ONLY, &ExecOptions::default())
                    .await?;
                while let Some(event) = events.next().await {
                    event?;
                }
                Ok(ClickhouseReadOnly::SettingsAllowed)
            }
            Some("1") => Ok(ClickhouseReadOnly::NoSettings),
            Some("2") => Ok(ClickhouseReadOnly::SettingsAllowed),
            other => Err(DriverError::Other(format!(
                "could not tell whether the session is read-only (readonly = {other:?})"
            ))),
        }
    }

    /// Runs and discards the rows (control statements).
    async fn drain(&self, sql: &str) -> Result<(), ReadError> {
        let mut events = self
            .connection()
            .execute(sql, &ExecOptions::default())
            .await?;
        while let Some(event) = events.next().await {
            event?;
        }
        Ok(())
    }

    /// Runs and keeps at most `max_rows` rows. Stops reading when the limit is reached.
    async fn collect(
        &self,
        sql: &str,
        max_rows: usize,
    ) -> Result<(Vec<ColumnMeta>, Vec<Vec<Value>>, bool), ReadError> {
        let options = ExecOptions {
            batch_size: (max_rows + 1).clamp(1, 10_000),
            // Masking matches each column's origin too (ADR-052).
            origins: !self.masking().is_empty(),
        };
        let events = self.connection().execute(sql, &options).await?;
        self.collect_events(events, max_rows).await
    }

    async fn collect_events(
        &self,
        mut events: spelaion_driver_api::EventStream,
        max_rows: usize,
    ) -> Result<(Vec<ColumnMeta>, Vec<Vec<Value>>, bool), ReadError> {
        let mut columns = Vec::new();
        let mut rows = Vec::new();
        let mut truncated = false;
        while let Some(event) = events.next().await {
            match event? {
                ExecEvent::Columns(schema) => columns = schema.columns.clone(),
                ExecEvent::Batch(batch) => {
                    for r in 0..batch.num_rows() {
                        if rows.len() == max_rows {
                            truncated = true;
                            break;
                        }
                        let row = columns
                            .iter()
                            .enumerate()
                            .map(|(c, meta)| {
                                Value::from_array(batch.column(c).as_ref(), r, meta.logical)
                                    .unwrap_or(Value::Null)
                            })
                            .collect();
                        rows.push(row);
                    }
                    if truncated {
                        break;
                    }
                }
                ExecEvent::Notice(_) | ExecEvent::Done { .. } => {}
            }
        }
        Ok((columns, rows, truncated))
    }
}
