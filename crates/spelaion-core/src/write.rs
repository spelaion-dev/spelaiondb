//! Writes from agents (ADR-019, ADR-020), on connections whose user allowed them. The
//! barriers live here, not in the MCP server: one statement the parser understands, never a
//! read (that is `run_read_only`), never destructive (`DROP`, `TRUNCATE`, `DELETE`/`UPDATE`
//! without `WHERE`), and only kinds on an allow list: data changes and `CREATE`/`ALTER` of
//! tables, views, indexes, schemas and sequences. Never transaction control, procedures,
//! permissions, settings, other files nor other servers. Each write runs in a transaction of
//! its own, with a time limit, and is committed only if it succeeds.

use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use spelaion_config::{
    Config, ConnectionEntry, ConnectionFile, ConnectionTypes, Engine, Source, WritePolicy,
};
use spelaion_driver_api::{Dialect, DriverError, ExecEvent, ExecOptions};
use sqlparser::ast::{AlterTableOperation, Statement, visit_statements};
use sqlparser::parser::Parser;

use crate::Session;
use crate::agent_functions::{AgentFunctionRefusal, AgentFunctions, check_agent_calls};
use crate::classify::{
    classify_read_only, reaches_outside, reject_client_command, reject_mysql_executable_comments,
    reject_unicode_escapes,
};
use crate::guard::{Risk, destructive, sql_dialect};
use crate::readonly::DUCKDB_NO_EXTERNAL_ACCESS;

#[derive(Debug, Clone)]
pub struct WriteLimits {
    pub timeout: Duration,
}

impl Default for WriteLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
        }
    }
}

#[derive(Debug, Clone)]
pub struct WriteResult {
    /// `None` for statements without a count (DDL).
    pub rows_affected: Option<u64>,
    pub elapsed: Duration,
}

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    /// A barrier refused it: nothing was sent to the server.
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
    #[error("writes from agents are not available for {0} yet")]
    Unsupported(String),
}

/// What agents may do on a connection, with every rule applied (ADR-019, ADR-033). This is
/// the one place that decides it: the MCP server refuses writes with it, and the app and
/// `list_connections` show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentAccess {
    /// `execute_write` may run, through the barriers of [`check_write`].
    ReadWrite,
    /// A person approves each write before it runs (ADR-071). The barriers come first, as with
    /// [`AgentAccess::ReadWrite`]: an approval never widens what may run.
    WriteAfterApproval,
    ReadOnly(ReadOnlyBecause),
}

/// Why agents may only read a connection, the first reason that applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnlyBecause {
    /// The user's read-only mode for every agent (ADR-033): it wins over any connection
    /// file, a trusted repository's and Production's included.
    AllAgents,
    /// A personal read-only restriction on this connection.
    ConnectionOverride,
    /// The connection is `read_only`, for the user too.
    Connection,
    /// `[mcp] writes = "deny"`, the default.
    WritesDenied,
    /// The engine cannot run agents' writes yet: each runs in a transaction of its own, and the
    /// engine has none [`Session::run_write`] can open (ClickHouse, Trino, Presto).
    EngineWithoutWrites,
}

/// What limits agents on one connection beyond its own file. Each can only take away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentRules {
    /// The user's read-only mode for every agent, or `spelaiondb mcp --read-only` (ADR-033).
    pub all_read_only: bool,
    /// The user's local restriction on this connection. One that cannot be read is `true`.
    pub connection_read_only: bool,
    /// Its type's `confirm_agent_writes` safeguard ([`type_asks_approval`]).
    pub type_asks_approval: bool,
    /// The user's `mcp.approval` setting. One that cannot be read is `true`.
    pub user_asks_approval: bool,
}

impl AgentRules {
    /// Nothing limits agents but the connection's own file.
    pub const NONE: Self = Self {
        all_read_only: false,
        connection_read_only: false,
        type_asks_approval: false,
        user_asks_approval: false,
    };
}

/// Whether the type of the connection in `file` requires a person's approval of agents' writes
/// (ADR-071). A type that cannot be resolved, because its file does not load or a team's change
/// waits for review, counts as requiring it.
pub fn type_asks_approval(types: &ConnectionTypes, file: &ConnectionFile) -> bool {
    match types.resolve(file.env.as_deref()) {
        Ok(kind) => kind.is_some_and(|kind| kind.safeguards.confirm_agent_writes),
        Err(_) => true,
    }
}

/// What agents may do on the connection in `file`. Every read-only reason wins over an
/// approval, and an approval never gives writes the connection does not.
pub fn agent_access(file: &ConnectionFile, rules: AgentRules) -> AgentAccess {
    if rules.all_read_only {
        return AgentAccess::ReadOnly(ReadOnlyBecause::AllAgents);
    }
    if rules.connection_read_only {
        return AgentAccess::ReadOnly(ReadOnlyBecause::ConnectionOverride);
    }
    if file.read_only {
        return AgentAccess::ReadOnly(ReadOnlyBecause::Connection);
    }
    if !runs_agent_writes(file.engine) {
        return AgentAccess::ReadOnly(ReadOnlyBecause::EngineWithoutWrites);
    }
    match file.mcp.writes {
        WritePolicy::Allow if rules.type_asks_approval || rules.user_asks_approval => {
            AgentAccess::WriteAfterApproval
        }
        WritePolicy::Allow => AgentAccess::ReadWrite,
        WritePolicy::Confirm => AgentAccess::WriteAfterApproval,
        WritePolicy::Deny => AgentAccess::ReadOnly(ReadOnlyBecause::WritesDenied),
    }
}

/// Workspace key for personal MCP preferences. Personal connections share their settings
/// across folders. An unresolved repository root is an unreadable preference, never the
/// personal namespace.
pub fn agent_workspace(config: &Config, source: Source) -> Option<String> {
    match source {
        Source::User => Some(String::new()),
        Source::Workspace => {
            let root = std::fs::canonicalize(config.workspace_root.as_ref()?).ok()?;
            root.to_str().map(str::to_owned)
        }
    }
}

/// What an agent sees of a connection: nothing, or the connection with what it may do there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentView {
    /// Not `[mcp] exposed = true`.
    NotExposed,
    /// A repository's connection while the repository is not trusted (ADR-022).
    UntrustedRepository,
    /// An engine with no agents' barrier yet: one whose language is not SQL (ADR-056, point
    /// 6), Oracle (ADR-059, point 2), libSQL (ADR-058) and the Flight SQL engines (ADR-041):
    /// `has_read_barrier`. Never visible, whatever `[mcp]` says.
    EngineWithoutBarrier,
    /// A DuckDB connection to a folder of files (SDB-316): agents' DuckDB barrier turns off the
    /// file access reading it needs, so it is never visible, whatever `[mcp]` says.
    FileFolder,
    Visible(AgentAccess),
}

/// Whether the core has a read barrier for `engine`, so that it offers read-only connections
/// and agents there. An engine whose language is not SQL waits for its own (ADR-056, point 6),
/// and Oracle for one that stands up to tests that try to get around it (ADR-059, point 2: a
/// function with an autonomous transaction writes from inside a `SELECT`), libSQL (ADR-058) and
/// the Flight SQL engines, which may be any server. The configuration refuses `read_only` on the
/// same engines: both read `Engine::has_read_barrier`.
pub fn has_read_barrier(engine: Engine) -> bool {
    engine.has_read_barrier()
}

/// Whether agents' writes can run on `engine`: it has agents' barriers, and its dialect has a
/// transaction [`Session::run_write`] opens (the same [`write_begin`] it reads), so a write is
/// committed only if it succeeds. The app's form and [`agent_access`] read it.
pub fn runs_agent_writes(engine: Engine) -> bool {
    has_read_barrier(engine)
        && crate::dialect_of(engine).is_some_and(|dialect| write_begin(dialect.name()).is_some())
}

/// The statement that opens an agent's write transaction on a dialect, or `None` where agents'
/// writes cannot run.
fn write_begin(dialect: &str) -> Option<&'static str> {
    match dialect {
        "postgres" | "sqlite" => Some("begin"),
        "mysql" => Some("start transaction"),
        "sqlserver" | "duckdb" => Some("begin transaction"),
        _ => None,
    }
}

/// What agents see of `entry` (ADR-008, ADR-022) and may do on it (ADR-019, ADR-033, ADR-071).
pub fn agent_view(
    entry: &ConnectionEntry,
    repository_trusted: bool,
    rules: AgentRules,
) -> AgentView {
    if !has_read_barrier(entry.file.engine) {
        return AgentView::EngineWithoutBarrier;
    }
    if entry.file.file_folder {
        return AgentView::FileFolder;
    }
    if !entry.file.mcp.exposed {
        return AgentView::NotExposed;
    }
    match entry.id.source {
        Source::Workspace if !repository_trusted => AgentView::UntrustedRepository,
        Source::Workspace | Source::User => AgentView::Visible(agent_access(&entry.file, rules)),
    }
}

/// What lets one agent's write start (ADR-071, point 7): made only by [`permit_write`], for one
/// statement, which is what [`Session::run_write`] runs.
#[derive(Debug)]
pub struct WritePermit {
    statement: String,
}

impl WritePermit {
    /// The statement it lets run, byte for byte as the agent sent it.
    pub fn statement(&self) -> &str {
        &self.statement
    }
}

/// Why a write may not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermitRefusal {
    /// Agents may only read the connection.
    ReadOnly(ReadOnlyBecause),
    /// The connection asks a person to approve each write, and there is no approval for this
    /// statement.
    NeedsApproval,
}

/// Whether a write of `statement` may start where agents have `access`. Where approval is
/// asked, only with the [`WriteApproval`](crate::approval::WriteApproval) the exchange with
/// the app made for this very statement: no code path can skip the question (ADR-071, point 7).
/// The barriers still run when it runs: an approval never widens what may run.
pub fn permit_write(
    access: AgentAccess,
    statement: &str,
    approval: Option<&crate::approval::WriteApproval>,
) -> Result<WritePermit, PermitRefusal> {
    let permit = || WritePermit {
        statement: statement.to_string(),
    };
    match access {
        AgentAccess::ReadWrite => Ok(permit()),
        AgentAccess::WriteAfterApproval => match approval {
            Some(approval) if approval.covers(statement) => Ok(permit()),
            Some(_) | None => Err(PermitRefusal::NeedsApproval),
        },
        AgentAccess::ReadOnly(because) => Err(PermitRefusal::ReadOnly(because)),
    }
}

/// Every barrier of an agent's write on `engine` that needs no server, for a connection that
/// lets agents call `functions` (ADR-072): what is checked before a person is asked, so a
/// statement a barrier refuses never reaches the app (ADR-071, point 4). [`Session::run_write`]
/// checks again, with the session's dialect, when it runs.
pub fn check_write_before_approval(
    engine: Engine,
    sql: &str,
    functions: &[String],
) -> Result<(), WriteError> {
    let Some(dialect) = crate::dialect_of(engine).filter(|_| runs_agent_writes(engine)) else {
        return Err(WriteError::Unsupported(engine.as_str().into()));
    };
    let sql = sql.trim().trim_end_matches(';').trim();
    check_agent_write(dialect.as_ref(), sql, &AgentFunctions::new(functions))
}

impl ReadOnlyBecause {
    /// Why a write on `connection` was refused, in words for the agent.
    pub fn refusal(self, connection: &str) -> String {
        match self {
            ReadOnlyBecause::AllAgents => format!(
                "connection {connection:?} is read-only: the user made every agent read-only (SpelaionDB's MCP server page)"
            ),
            ReadOnlyBecause::ConnectionOverride => format!(
                "connection {connection:?} is read-only for agents under its local MCP restriction"
            ),
            ReadOnlyBecause::Connection => {
                format!("connection {connection:?} is read-only, for agents and for the user")
            }
            ReadOnlyBecause::WritesDenied => format!(
                "connection {connection:?} is read-only for agents; the user can allow writes in its settings"
            ),
            ReadOnlyBecause::EngineWithoutWrites => format!(
                "connection {connection:?} is read-only for agents: writes from agents are not available for its engine yet"
            ),
        }
    }
}

/// Margin of the client timer over `statement_timeout` in PostgreSQL (as for reads).
const CLIENT_GRACE: Duration = Duration::from_secs(2);

/// Can an agent run `sql` as a write, on a connection that names no function of its own?
/// `Err` says why not, in words for the agent. [`check_agent_write`] with no `[mcp] functions`.
pub fn check_write(dialect: &dyn Dialect, sql: &str) -> Result<(), String> {
    check_agent_write(dialect, sql, &AgentFunctions::default()).map_err(|error| match error {
        WriteError::Rejected(reason) | WriteError::FunctionNotListed(reason) => reason,
        other => other.to_string(),
    })
}

/// Can an agent run `sql` as a write on a connection that lets agents call `functions`
/// (ADR-072)? `Err` is [`WriteError::Rejected`] or [`WriteError::FunctionNotListed`], in words
/// for the agent.
pub fn check_agent_write(
    dialect: &dyn Dialect,
    sql: &str,
    functions: &AgentFunctions,
) -> Result<(), WriteError> {
    let statements = write_statements(dialect, sql).map_err(WriteError::Rejected)?;
    // The functions agents may call, after the names refused for everyone (ADR-072, point 4),
    // on the statement and every statement nested in it.
    check_agent_calls(dialect.name(), &statements, functions).map_err(|refusal| match refusal {
        AgentFunctionRefusal::NotListed(_) => WriteError::FunctionNotListed(refusal.to_string()),
        AgentFunctionRefusal::Unreadable(reason)
        | AgentFunctionRefusal::RefusedRelation(reason) => WriteError::Rejected(reason),
    })
}

/// The statement of an agent's write, once it passed every barrier but the function list.
fn write_statements(dialect: &dyn Dialect, sql: &str) -> Result<Vec<Statement>, String> {
    let engine = dialect.name();
    reject_mysql_executable_comments(engine, sql)?;
    reject_unicode_escapes(engine, sql)?;
    reject_client_command(engine, sql)?;
    if dialect.split_statements(sql).len() != 1 {
        return Err("exactly one statement per call".into());
    }
    if classify_read_only(engine, sql).is_ok() {
        return Err("this is a read: use run_query".into());
    }
    if let Some(risk) = destructive(engine, sql) {
        return Err(match risk {
            Risk::Drop => "DROP is never run for agents".into(),
            Risk::Truncate => "TRUNCATE is never run for agents".into(),
            Risk::DeleteAll => "DELETE without WHERE is never run for agents".into(),
            Risk::UpdateAll => "UPDATE without WHERE is never run for agents".into(),
            Risk::UncheckedWrite
            | Risk::DataChange
            | Risk::Execution
            | Risk::OtherReading
            | Risk::OtherCommentEnd => {
                "the statement could not be read, so its WHERE was not checked".into()
            }
        });
    }
    let parser = sql_dialect(engine);
    let statements = Parser::parse_sql(parser.as_ref(), sql)
        .map_err(|e| format!("the statement could not be read: {e}"))?;
    let mut refused = None;
    let _ = visit_statements(&statements, |statement| {
        refused = allowed(statement).err();
        if refused.is_some() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    if let Some(reason) = refused {
        return Err(reason);
    }
    match reaches_outside(engine, &statements) {
        Some(reason) => Err(reason),
        None => Ok(statements),
    }
}

/// The allow list, checked on the statement and on every statement nested in it.
fn allowed(statement: &Statement) -> Result<(), String> {
    match statement {
        Statement::CreateSchema {
            or_replace: true, ..
        } => Err("replacing an existing schema is never run for agents".into()),
        Statement::CreateTable(table) if table.or_replace => {
            Err("replacing an existing table is never run for agents".into())
        }
        Statement::CreateView(view) if view.materialized && (view.or_replace || view.or_alter) => {
            Err("replacing a materialized view is never run for agents".into())
        }
        Statement::AlterTable(table) => {
            if table.location.is_some()
                || table.operations.is_empty()
                || table.operations.iter().any(|operation| {
                    !matches!(
                        operation,
                        AlterTableOperation::AddColumn { .. }
                            | AlterTableOperation::AddConstraint { .. }
                            | AlterTableOperation::RenameColumn { .. }
                            | AlterTableOperation::RenameTable { .. }
                    )
                })
            {
                Err("ALTER TABLE operation is not allowed for agents".into())
            } else {
                Ok(())
            }
        }
        Statement::Insert { .. }
        | Statement::Update { .. }
        | Statement::Delete { .. }
        | Statement::Merge { .. }
        | Statement::Query { .. }
        | Statement::CreateTable { .. }
        | Statement::CreateView { .. }
        | Statement::CreateIndex { .. }
        | Statement::CreateSchema { .. }
        | Statement::CreateSequence { .. }
        | Statement::AlterIndex { .. }
        | Statement::AlterView { .. }
        | Statement::Comment { .. } => Ok(()),
        Statement::StartTransaction { .. }
        | Statement::Commit { .. }
        | Statement::Rollback { .. }
        | Statement::Savepoint { .. }
        | Statement::ReleaseSavepoint { .. } => {
            Err("each write runs in a transaction of its own: no BEGIN, COMMIT or ROLLBACK".into())
        }
        Statement::AttachDatabase { .. }
        | Statement::AttachDuckDBDatabase { .. }
        | Statement::DetachDuckDBDatabase { .. }
        | Statement::Copy { .. }
        | Statement::Install { .. }
        | Statement::Load { .. } => {
            Err("statements that reach other files are never run for agents".into())
        }
        other => {
            let text = other.to_string();
            let kind = text.split_whitespace().next().unwrap_or("this statement");
            Err(format!(
                "{} is not run for agents: only INSERT, UPDATE, DELETE, MERGE and CREATE or ALTER of tables, views, indexes, schemas and sequences",
                kind.to_ascii_uppercase()
            ))
        }
    }
}

impl Session {
    /// Runs the one write statement `permit` lets run, from an agent, in a transaction of its
    /// own (ADR-019). Every barrier is checked here again, whatever let it start.
    pub async fn run_write(
        &self,
        permit: &WritePermit,
        limits: &WriteLimits,
    ) -> Result<WriteResult, WriteError> {
        let sql = permit.statement();
        let engine = self.dialect().name();
        let Some(begin) = write_begin(engine) else {
            return Err(WriteError::Unsupported(engine.into()));
        };
        let sql = sql.trim().trim_end_matches(';').trim();
        check_agent_write(self.dialect().as_ref(), sql, self.agent_functions())?;
        // ADR-019's transaction of its own must hold: not on a server that accepts `BEGIN` and
        // ignores it (RisingWave, SDB-302), where a failed write could stay half applied.
        if let Some(reason) = self.atomic_writes_refusal() {
            return Err(WriteError::Rejected(format!(
                "{reason}, and each write from an agent runs in a transaction of its own"
            )));
        }
        let started = Instant::now();
        // Strings are read by the server as `check_write` read them (SDB-116).
        if engine == "mysql" {
            match tokio::time::timeout(limits.timeout, self.mysql_default_quoting()).await {
                Ok(checked) => checked.map_err(WriteError::Rejected)?,
                Err(_) => {
                    let _ = self.cancel().await;
                    return Err(WriteError::Timeout(limits.timeout));
                }
            }
        }
        let run = async {
            if engine == "duckdb" {
                self.control(DUCKDB_NO_EXTERNAL_ACCESS).await?;
            }
            self.control(begin).await?;
            let result = async {
                if engine == "postgres" {
                    let timeout_ms = limits.timeout.as_millis().min(i32::MAX as u128);
                    self.control(&format!("set local statement_timeout = {timeout_ms}"))
                        .await?;
                }
                self.affected(sql).await
            }
            .await;
            match result {
                Ok(rows_affected) => {
                    self.control("commit").await?;
                    Ok(rows_affected)
                }
                Err(e) => {
                    // An error leaves the transaction aborted (PostgreSQL) or open: undone.
                    let _ = self.control(self.rollback_statement()).await;
                    Err(e)
                }
            }
        };
        let client_timeout = match engine {
            "postgres" => limits.timeout + CLIENT_GRACE,
            _ => limits.timeout,
        };
        let rows_affected = match tokio::time::timeout(client_timeout, run).await {
            // `statement_timeout` cancels the statement on the server.
            Ok(Err(DriverError::Cancelled)) => return Err(WriteError::Timeout(limits.timeout)),
            Ok(result) => result?,
            Err(_) => {
                let _ = self.cancel().await;
                self.rollback_until_clean().await;
                return Err(WriteError::Timeout(limits.timeout));
            }
        };
        Ok(WriteResult {
            rows_affected,
            elapsed: started.elapsed(),
        })
    }

    /// Runs a control statement and discards what it returns.
    async fn control(&self, sql: &str) -> Result<(), DriverError> {
        self.affected(sql).await.map(|_| ())
    }

    /// Runs a statement and returns its rows affected; any rows it returns are dropped.
    async fn affected(&self, sql: &str) -> Result<Option<u64>, DriverError> {
        let mut events = self
            .connection()
            .execute(sql, &ExecOptions::default())
            .await?;
        let mut rows_affected = None;
        while let Some(event) = events.next().await {
            if let ExecEvent::Done { rows_affected: n } = event? {
                rows_affected = n;
            }
        }
        Ok(rows_affected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spelaion_dialect::DuckdbDialect;
    use spelaion_dialect::MysqlDialect;
    use spelaion_dialect::PostgresDialect;
    use spelaion_dialect::SqlServerDialect;
    use spelaion_dialect::SqliteDialect;

    /// No restriction but the read-only mode for every agent, as `all_read_only` says.
    fn mode(all_read_only: bool) -> AgentRules {
        AgentRules {
            all_read_only,
            ..AgentRules::NONE
        }
    }

    /// ADR-071, point 2: the connection, its type and the user can each ask, any one of them
    /// is enough, and none of them gives an agent a write it did not have.
    #[test]
    fn any_one_source_asks_for_approval_and_none_adds_writes() {
        let file = |writes: &str| -> ConnectionFile {
            toml::from_str(&format!(
                "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"a.db\"\n[mcp]\nwrites = \"{writes}\"\n"
            ))
            .unwrap()
        };
        for type_asks_approval in [false, true] {
            for user_asks_approval in [false, true] {
                let rules = AgentRules {
                    type_asks_approval,
                    user_asks_approval,
                    ..AgentRules::NONE
                };
                let asked = type_asks_approval || user_asks_approval;
                assert_eq!(
                    agent_access(&file("allow"), rules),
                    if asked {
                        AgentAccess::WriteAfterApproval
                    } else {
                        AgentAccess::ReadWrite
                    },
                    "{rules:?}"
                );
                assert_eq!(
                    agent_access(&file("confirm"), rules),
                    AgentAccess::WriteAfterApproval,
                    "{rules:?}"
                );
                assert_eq!(
                    agent_access(&file("deny"), rules),
                    AgentAccess::ReadOnly(ReadOnlyBecause::WritesDenied),
                    "{rules:?}"
                );
            }
        }
    }

    #[test]
    fn every_read_only_reason_wins_over_an_approval() {
        let connection = |engine: &str, extra: &str| -> ConnectionFile {
            toml::from_str(&format!(
                "schema_version = 1\nengine = \"{engine}\"\ndatabase = \"a\"\n{extra}\n[mcp]\nwrites = \"confirm\"\n"
            ))
            .unwrap()
        };
        let asked = AgentRules {
            type_asks_approval: true,
            user_asks_approval: true,
            ..AgentRules::NONE
        };
        let every_agent = AgentRules {
            all_read_only: true,
            ..asked
        };
        let restricted = AgentRules {
            connection_read_only: true,
            ..asked
        };
        for (file, rules, because) in [
            (
                connection("sqlite", ""),
                every_agent,
                ReadOnlyBecause::AllAgents,
            ),
            (
                connection("sqlite", ""),
                restricted,
                ReadOnlyBecause::ConnectionOverride,
            ),
            (
                connection("sqlite", "read_only = true"),
                asked,
                ReadOnlyBecause::Connection,
            ),
            (
                connection("clickhouse", ""),
                asked,
                ReadOnlyBecause::EngineWithoutWrites,
            ),
        ] {
            assert_eq!(agent_access(&file, rules), AgentAccess::ReadOnly(because));
        }
    }

    /// A type that cannot be resolved (its file does not load, or a team change waits for
    /// review) asks: it may be the type that requires it.
    #[test]
    fn a_type_that_cannot_be_read_asks_for_approval() {
        let root =
            std::env::temp_dir().join(format!("spelaion-approval-type-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = |env: &str| -> ConnectionFile {
            toml::from_str(&format!(
                "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"a.db\"\nenv = \"{env}\"\n"
            ))
            .unwrap()
        };
        let load = |content: &str| {
            std::fs::write(root.join("connection-types.toml"), content).unwrap();
            let config = spelaion_config::load(None, &root);
            let trust = spelaion_config::TrustStore::load(&root).unwrap();
            ConnectionTypes::load(&config, &trust)
        };
        let types = load("schema_version = 1\n[types.ledger]\nconfirm_agent_writes = true\n");
        assert!(type_asks_approval(&types, &file("ledger")));
        assert!(!type_asks_approval(&types, &file("prod")));
        assert!(!type_asks_approval(&types, &file("just-a-label")));
        let types = load("not toml [");
        assert!(type_asks_approval(&types, &file("ledger")));
        assert!(type_asks_approval(&types, &file("prod")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn postgres_writes_refuse_unicode_escapes_and_sql_given_as_text() {
        for (sql, why) in [
            (
                r#"insert into log select U&"pg_r\0065ad_file"('/etc/passwd')"#,
                "Unicode escapes",
            ),
            (
                r#"update t set v = U&"set_c\006Fnfig"('a', 'b', false) where id = 1"#,
                "Unicode escapes",
            ),
            (
                "insert into log select query_to_xml('select pg_terminate_backend(1)', true, true, '')",
                "query_to_xml",
            ),
            (
                "update t set v = (select count(*) from ts_stat('select 1::tsvector')) where id = 1",
                "ts_stat",
            ),
            (
                "insert into log select * from dblink_fetch('c', 1) as f(v text)",
                "dblink_fetch",
            ),
            (
                "update t set v = pg_advisory_unlock_all()::text where id = 1",
                "pg_advisory_unlock_all",
            ),
        ] {
            let err = check_write(&PostgresDialect, sql).expect_err(sql);
            assert!(err.contains(why), "{sql}: {err}");
        }
    }

    #[test]
    fn writes_that_hurt_or_escape_are_refused() {
        for (sql, why) in [
            ("drop table orders", "DROP"),
            ("truncate orders", "TRUNCATE"),
            ("delete from orders", "DELETE without WHERE"),
            ("update orders set total = 0", "UPDATE without WHERE"),
            (
                "with gone as (delete from orders returning *) insert into log select * from gone",
                "DELETE without WHERE",
            ),
            ("begin", "transaction"),
            ("commit", "transaction"),
            ("select * from orders", "run_query"),
            (
                "insert into a values (1); insert into a values (2)",
                "one statement",
            ),
            ("insert into a values (1); drop table a", "one statement"),
            ("delete frm orders where id = 1", "could not be read"),
            ("grant all on orders to public", "GRANT is not run"),
            ("call do_stuff()", "CALL is not run"),
            ("set session_replication_role = replica", "SET is not run"),
            (
                "create function f() returns int as 'select 1' language sql",
                "CREATE is not run",
            ),
            (
                "insert into stolen select pg_read_file('/etc/passwd')",
                "outside the database",
            ),
        ] {
            let err = check_write(&PostgresDialect, sql).unwrap_err();
            assert!(err.contains(why), "{sql}: {err}");
        }
        assert!(
            check_write(&PostgresDialect, "copy orders to '/tmp/x'")
                .unwrap_err()
                .contains("other files")
        );
        assert!(
            check_write(&SqliteDialect, "attach 'x.db' as x")
                .unwrap_err()
                .contains("other files")
        );
        for (dialect, sql, why) in [
            (
                &MysqlDialect as &dyn Dialect,
                "insert into t select load_file('/etc/passwd')",
                "outside the database",
            ),
            (&MysqlDialect, "lock tables t write", "not run"),
            (&MysqlDialect, "load data infile 'x' into table t", ""),
            (
                &SqlServerDialect,
                "exec sp_configure 'xp_cmdshell', 1",
                "not run",
            ),
            (
                &SqlServerDialect,
                "insert into t select * from other.db.dbo.t",
                "another server",
            ),
            (
                &SqlServerDialect,
                "insert into t select * from openrowset('SQLNCLI', 'x', 'select 1')",
                "outside the database",
            ),
            (&DuckdbDialect, "copy t to 'out.csv'", "other files"),
            (&DuckdbDialect, "install httpfs", "other files"),
            (
                &DuckdbDialect,
                "create table t as select * from read_csv('/etc/passwd')",
                "outside the database",
            ),
            (
                &DuckdbDialect,
                "create secret s (type s3, key_id 'x')",
                "not run",
            ),
        ] {
            let err = check_write(dialect, sql).unwrap_err();
            assert!(err.contains(why), "{sql}: {err}");
        }
    }

    #[test]
    fn mysql_executable_comments_cannot_hide_write_predicates() {
        for sql in [
            "delete from orders /*!99999 where id = 1 */",
            "update orders set total = 0 /*!99999 where id = 1 */",
            "delete from orders /*M!999999 where id = 1 */",
            "update orders set total = 0 /*m!999999 where id = 1 */",
            "delete from orders /*! where id = 1 */",
            "insert into orders values (1, '/*!')",
        ] {
            let err = check_write(&MysqlDialect, sql).unwrap_err();
            assert!(err.contains("executable comment"), "{sql}: {err}");
        }
        for sql in [
            "delete from orders /* ordinary comment */ where id = 1",
            "update orders set total = 0 where id = 1",
        ] {
            assert_eq!(check_write(&MysqlDialect, sql), Ok(()), "{sql}");
        }
    }

    #[test]
    fn destructive_table_ddl_is_refused() {
        for (dialect, sql) in [
            (
                &DuckdbDialect as &dyn Dialect,
                "create or replace table t (id int)",
            ),
            (&MysqlDialect, "create or replace table t (id int)"),
            (&MysqlDialect, "create or replace schema important"),
            (&MysqlDialect, "create or replace database important"),
            (&DuckdbDialect, "create or replace schema important"),
            (&PostgresDialect, "alter table t drop column body"),
            (&SqliteDialect, "alter table t drop column body"),
            (&MysqlDialect, "alter table t drop column body"),
            (&SqlServerDialect, "alter table t drop column body"),
            (&DuckdbDialect, "alter table t drop column body"),
            (
                &PostgresDialect,
                "alter table t add column a int, drop column body",
            ),
            (&MysqlDialect, "alter table t modify column body varchar(1)"),
            (&MysqlDialect, "alter table t drop partition p0"),
            (
                &PostgresDialect,
                "alter table t alter column body type varchar(1)",
            ),
            (&PostgresDialect, "alter table t disable row level security"),
        ] {
            assert!(check_write(dialect, sql).is_err(), "must reject: {sql}");
        }
        let error = check_write(&MysqlDialect, "create or replace schema important").unwrap_err();
        assert!(error.contains("replacing an existing schema"), "{error}");
        for (dialect, sql) in [
            (
                &MysqlDialect as &dyn Dialect,
                "alter table t add column added int",
            ),
            (&SqliteDialect, "alter table t add column added int"),
            (
                &PostgresDialect,
                "alter table t rename column body to contents",
            ),
            (&DuckdbDialect, "create table t (id int)"),
        ] {
            assert_eq!(check_write(dialect, sql), Ok(()), "{sql}");
        }
    }

    #[test]
    fn ordinary_writes_pass() {
        for sql in [
            "insert into orders (id, total) values (1, 10)",
            "update orders set total = 0 where id = 1",
            "delete from orders where id = 1",
            "create table notes (id int primary key, body text)",
            "alter table notes add column at timestamp",
            "create index notes_at on notes (at)",
            "comment on table notes is 'from an agent'",
            "create view recent as select * from notes",
        ] {
            assert_eq!(check_write(&PostgresDialect, sql), Ok(()), "{sql}");
        }
        for (dialect, sql) in [
            (
                &MysqlDialect as &dyn Dialect,
                "insert into `orders` (`id`) values (1)",
            ),
            (
                &MysqlDialect,
                "update orders set total = 0 where id = 1 limit 1",
            ),
            (&SqlServerDialect, "insert into dbo.orders (id) values (1)"),
            (
                &SqlServerDialect,
                "update dbo.orders set total = 0 where id = 1",
            ),
            (
                &DuckdbDialect,
                "create table t as select * from range(3) r(i)",
            ),
            (&DuckdbDialect, "insert into t select * from range(3) r(i)"),
        ] {
            assert_eq!(check_write(dialect, sql), Ok(()), "{sql}");
        }
    }

    fn connection(extra: &str) -> ConnectionFile {
        let base = "schema_version = 1\nname = \"Orders\"\nengine = \"postgres\"\nhost = \"db\"\nenv = \"prod\"\n";
        toml::from_str(&format!("{base}{extra}")).unwrap()
    }

    #[test]
    fn read_only_for_every_agent_wins_over_any_connection() {
        // A connection that lets agents write, Production included (ADR-019): the user's
        // read-only mode takes the writes away, and nothing in the file brings them back.
        let writable = connection("[mcp]\nexposed = true\nwrites = \"allow\"\n");
        assert_eq!(agent_access(&writable, mode(false)), AgentAccess::ReadWrite);
        assert_eq!(
            agent_access(&writable, mode(true)),
            AgentAccess::ReadOnly(ReadOnlyBecause::AllAgents)
        );
        for extra in [
            "",
            "read_only = true\n[mcp]\nwrites = \"allow\"\n",
            "[mcp]\nwrites = \"confirm\"\n",
            "[mcp]\nwrites = \"deny\"\n",
        ] {
            assert_eq!(
                agent_access(&connection(extra), mode(true)),
                AgentAccess::ReadOnly(ReadOnlyBecause::AllAgents),
                "{extra}"
            );
        }
        assert!(
            ReadOnlyBecause::AllAgents
                .refusal("prod/orders")
                .contains("every agent read-only")
        );
    }

    #[test]
    fn without_the_switch_each_connection_decides_as_before() {
        assert_eq!(
            agent_access(&connection(""), mode(false)),
            AgentAccess::ReadOnly(ReadOnlyBecause::WritesDenied)
        );
        assert_eq!(
            agent_access(
                &connection("read_only = true\n[mcp]\nwrites = \"allow\"\n"),
                mode(false)
            ),
            AgentAccess::ReadOnly(ReadOnlyBecause::Connection)
        );
        assert_eq!(
            agent_access(&connection("[mcp]\nwrites = \"confirm\"\n"), mode(false)),
            AgentAccess::WriteAfterApproval
        );
    }

    /// SDB-325: an engine whose writes `run_write` cannot open a transaction for is read-only
    /// for agents whatever `[mcp]` says, so neither the app nor `list_connections` offers
    /// writes that would all fail.
    #[test]
    fn an_engine_without_agents_writes_is_read_only_for_agents() {
        let on = |engine: &str, extra: &str| {
            let file = format!(
                "schema_version = 1\nname = \"Events\"\nengine = \"{engine}\"\nhost = \"db\"\n{extra}"
            );
            toml::from_str::<ConnectionFile>(&file).unwrap()
        };
        let allow = "[mcp]\nexposed = true\nwrites = \"allow\"\n";
        for engine in ["clickhouse", "trino", "presto"] {
            for extra in [
                allow,
                "[mcp]\nwrites = \"deny\"\n",
                "[mcp]\nwrites = \"confirm\"\n",
            ] {
                assert_eq!(
                    agent_access(&on(engine, extra), mode(false)),
                    AgentAccess::ReadOnly(ReadOnlyBecause::EngineWithoutWrites),
                    "{engine}: {extra}"
                );
            }
            // The user's switch and the connection's own read-only mode still come first.
            assert_eq!(
                agent_access(&on(engine, allow), mode(true)),
                AgentAccess::ReadOnly(ReadOnlyBecause::AllAgents)
            );
            assert_eq!(
                agent_access(
                    &on(engine, &format!("read_only = true\n{allow}")),
                    mode(false)
                ),
                AgentAccess::ReadOnly(ReadOnlyBecause::Connection)
            );
        }
        for engine in ["postgres", "mysql", "mariadb", "sqlserver"] {
            assert_eq!(
                agent_access(&on(engine, allow), mode(false)),
                AgentAccess::ReadWrite,
                "{engine}"
            );
        }
        assert!(
            ReadOnlyBecause::EngineWithoutWrites
                .refusal("events")
                .contains("not available for its engine")
        );
    }

    /// What `agent_access` says matches what `run_write` does: writes are offered exactly on the
    /// engines whose dialect has a transaction to open, and only where agents have barriers.
    #[test]
    fn agents_writes_are_offered_exactly_where_run_write_opens_a_transaction() {
        for engine in Engine::ALL {
            // Never writes where agents cannot even read.
            assert!(
                has_read_barrier(engine) || !runs_agent_writes(engine),
                "{}",
                engine.as_str()
            );
        }
        for engine in [
            Engine::Postgres,
            Engine::Mysql,
            Engine::Mariadb,
            Engine::Sqlserver,
            Engine::Sqlite,
            Engine::Duckdb,
        ] {
            assert!(runs_agent_writes(engine), "{}", engine.as_str());
        }
        for engine in [Engine::Clickhouse, Engine::Trino, Engine::Presto] {
            assert!(!runs_agent_writes(engine), "{}", engine.as_str());
        }
    }

    #[test]
    fn agents_see_only_exposed_connections_of_trusted_repositories() {
        let entry = |source, extra: &str| ConnectionEntry {
            id: spelaion_config::ConnectionId {
                source,
                path: "orders".into(),
            },
            file_path: "orders.toml".into(),
            file: connection(extra),
        };
        let writable = "[mcp]\nexposed = true\nwrites = \"allow\"\n";
        assert_eq!(
            agent_view(&entry(Source::Workspace, ""), true, mode(false)),
            AgentView::NotExposed
        );
        assert_eq!(
            agent_view(&entry(Source::Workspace, writable), false, mode(false)),
            AgentView::UntrustedRepository
        );
        assert_eq!(
            agent_view(&entry(Source::Workspace, writable), true, mode(false)),
            AgentView::Visible(AgentAccess::ReadWrite)
        );
        assert_eq!(
            agent_view(&entry(Source::Workspace, writable), true, mode(true)),
            AgentView::Visible(AgentAccess::ReadOnly(ReadOnlyBecause::AllAgents))
        );
        // A personal connection needs no trust.
        assert_eq!(
            agent_view(&entry(Source::User, writable), false, mode(false)),
            AgentView::Visible(AgentAccess::ReadWrite)
        );
    }

    #[test]
    fn an_engine_without_its_barrier_is_never_shown_to_agents() {
        // ADR-056, point 6: MongoDB has no agents' barrier yet, whatever `[mcp]` says; nor have
        // the Flight SQL engines, which run SQL on any server (ADR-041); nor, ever, an engine
        // of someone else's plugin, whose barrier is not ours to vouch for (ADR-055).
        for engine in [
            "external",
            "mongodb",
            "redis",
            "libsql",
            "cassandra",
            "flightsql",
            "dremio",
            "gizmosql",
            "hive",
            "spark",
            "kyuubi",
            "impala",
            "h2",
            "hsqldb",
        ] {
            let connection = |extra: &str| {
                ConnectionEntry {
                id: spelaion_config::ConnectionId {
                    source: Source::User,
                    path: "shop".into(),
                },
                file_path: "shop.toml".into(),
                file: toml::from_str(&format!(
                    "schema_version = 1\nname = \"Shop\"\nengine = \"{engine}\"\nhost = \"db\"\n{extra}"
                ))
                .unwrap(),
            }
            };
            for extra in [
                "",
                "[mcp]\nexposed = true\n",
                "[mcp]\nexposed = true\nwrites = \"allow\"\n",
            ] {
                for all_read_only in [false, true] {
                    assert_eq!(
                        agent_view(&connection(extra), true, mode(all_read_only)),
                        AgentView::EngineWithoutBarrier,
                        "{engine}: {extra}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_folder_of_files_is_never_shown_to_agents() {
        // SDB-316: reading the folder needs the file access agents' DuckDB barrier turns off,
        // so neither `[mcp]` nor a trusted repository makes it visible.
        let folder = |extra: &str| {
            ConnectionEntry {
            id: spelaion_config::ConnectionId {
                source: Source::Workspace,
                path: "exports".into(),
            },
            file_path: "exports.toml".into(),
            file: toml::from_str(&format!(
                "schema_version = 1\nname = \"Exports\"\nengine = \"duckdb\"\ndatabase = \"exports\"\nfile_folder = true\n{extra}"
            ))
            .unwrap(),
        }
        };
        for extra in [
            "",
            "[mcp]\nexposed = true\n",
            "[mcp]\nexposed = true\nwrites = \"allow\"\n",
        ] {
            for all_read_only in [false, true] {
                assert_eq!(
                    agent_view(&folder(extra), true, mode(all_read_only)),
                    AgentView::FileFolder,
                    "{extra}"
                );
            }
        }
    }

    /// Agents' writes call only listed functions (ADR-072), wherever a statement holds a call:
    /// a view's query, a column's DEFAULT, CHECK and generated value, an index's expression,
    /// ON CONFLICT, RETURNING, MERGE. Checked with the test list, so the rule's tests do not
    /// depend on PostgreSQL's generated list.
    #[test]
    fn writes_call_only_listed_functions() {
        let _list = crate::agent_functions::tests::WithTestList::on();
        let none = AgentFunctions::default();
        let write = |sql: &str, functions: &AgentFunctions| {
            check_agent_write(&PostgresDialect, sql, functions)
        };
        for (allowed, refused) in [
            (
                "create view v as select lower(a) from t",
                "create view v as select my_func(a) from t",
            ),
            (
                "create view v as with x as (select upper(a) as a from t) select * from x",
                "create view v as with x as (select my_func(a) as a from t) select * from x",
            ),
            (
                "create view v as select * from t where a in (select count(*) from u)",
                "create view v as select * from t where a in (select my_func(b) from u)",
            ),
            (
                "create view v as select * from generate_series(1, 3)",
                "create view v as select * from my_func(1, 3)",
            ),
            (
                "insert into t (a) values (lower('x'))",
                "insert into t (a) values (my_func('x'))",
            ),
            (
                "insert into t (a) select upper(b) from u",
                "insert into t (a) select b from my_func(1)",
            ),
            (
                "insert into t (a) values (1) on conflict (a) do update set b = lower(excluded.b)",
                "insert into t (a) values (1) on conflict (a) do update set b = my_func(excluded.b)",
            ),
            (
                "insert into t (a) values (1) returning lower(a)",
                "insert into t (a) values (1) returning my_func(a)",
            ),
            (
                "update t set a = lower(a) where id = 1",
                "update t set a = my_func(a) where id = 1",
            ),
            (
                "update t set a = 1 where lower(b) = 'x'",
                "update t set a = 1 where my_func(b) = 'x'",
            ),
            (
                "delete from t where lower(a) = 'x'",
                "delete from t where my_func(a) = 'x'",
            ),
            (
                "merge into t using u on t.a = u.a when matched then update set b = lower(u.b)",
                "merge into t using u on t.a = u.a when matched then update set b = my_func(u.b)",
            ),
            (
                "merge into t using (select lower(a) as a from u) s on t.a = s.a when not matched then insert (a) values (s.a)",
                "merge into t using (select my_func(a) as a from u) s on t.a = s.a when not matched then insert (a) values (s.a)",
            ),
            (
                "create table t2 (a timestamp default now())",
                "create table t2 (a timestamp default my_func())",
            ),
            (
                "create table t2 (a int check (coalesce(a, 0) > 0))",
                "create table t2 (a int check (my_func(a) > 0))",
            ),
            (
                "create table t2 (a int, b text generated always as (lower(c)) stored)",
                "create table t2 (a int, b text generated always as (my_func(c)) stored)",
            ),
            (
                "create table t2 (a bigint default nextval('s'))",
                "create table t2 (a bigint default public.nextval('s'))",
            ),
            (
                "create table t2 as select lower(a) from t",
                "create table t2 as select my_func(a) from t",
            ),
            (
                "create index i on t (lower(a))",
                "create index i on t (my_func(a))",
            ),
            (
                "create index i on t (a) where lower(b) = 'x'",
                "create index i on t (a) where my_func(b) = 'x'",
            ),
            (
                "alter table t add column c timestamp default now()",
                "alter table t add column c timestamp default my_func()",
            ),
        ] {
            assert_eq!(
                write(allowed, &none).map_err(|e| e.to_string()),
                Ok(()),
                "{allowed}"
            );
            match write(refused, &none) {
                Err(WriteError::FunctionNotListed(reason)) => {
                    assert!(
                        reason.contains("my_func()") || reason.contains("public.nextval()"),
                        "{refused}: {reason}"
                    )
                }
                other => panic!("{refused}: {other:?}"),
            }
            // `check_write` names no function of a connection: as strict.
            assert!(check_write(&PostgresDialect, refused).is_err(), "{refused}");
        }
        // A connection's entry allows its functions in a write too.
        let shapes = AgentFunctions::new(&["st_*".to_string()]);
        assert!(write("create view v as select st_area(g) from t", &shapes).is_ok());
        assert!(write("create view v as select st_area(g) from t", &none).is_err());
        // An entry never allows a name refused for everyone: that refusal comes first.
        let wide = AgentFunctions::new(&["dblink*".to_string(), "public.*".to_string()]);
        for sql in [
            "insert into t (a) select a from dblink('host=x', 'select 1') as d",
            "create view v as select public.dblink_exec('x')",
        ] {
            match write(sql, &wide) {
                Err(WriteError::Rejected(reason)) => {
                    assert!(reason.contains("reaches outside"), "{sql}: {reason}")
                }
                other => panic!("{sql}: {other:?}"),
            }
        }
    }

    /// With no engine's list, agents' writes are checked as before: any function passes.
    /// PostgreSQL and SQLite have their lists.
    #[test]
    fn writes_on_an_engine_without_a_list_keep_todays_check() {
        let none = AgentFunctions::default();
        assert!(
            check_agent_write(
                &DuckdbDialect,
                "insert into t (a) values (my_func(1))",
                &none
            )
            .is_ok()
        );
        for listed in [&SqliteDialect as &dyn Dialect, &PostgresDialect] {
            assert!(
                matches!(
                    check_agent_write(listed, "insert into t (a) values (my_func(1))", &none),
                    Err(WriteError::FunctionNotListed(_))
                ),
                "{}",
                listed.name()
            );
        }
        assert!(
            check_agent_write(
                &SqliteDialect,
                "insert into t (a, b) values (lower('x'), json_object('k', 1))",
                &none
            )
            .is_ok()
        );
        assert!(
            check_agent_write(
                &PostgresDialect,
                "insert into t (a, b) values (lower('x'), nextval('s'))",
                &none
            )
            .is_ok()
        );
        let _list = crate::agent_functions::tests::WithTestList::on();
        assert!(
            check_agent_write(
                &DuckdbDialect,
                "insert into t (a) values (my_func(1))",
                &none
            )
            .is_ok()
        );
    }

    /// ADR-071, point 7: where approval is asked, a write starts only with the approval made
    /// for its very statement; a read-only reason wins over any approval.
    #[test]
    fn a_write_that_asks_starts_only_with_its_own_approval() {
        use crate::approval::WriteApproval;
        let sql = "update orders set total = 0 where id = 1";
        let approved = WriteApproval::for_tests(sql);
        let permit = permit_write(AgentAccess::ReadWrite, sql, None).unwrap();
        assert_eq!(permit.statement(), sql);
        assert_eq!(
            permit_write(AgentAccess::WriteAfterApproval, sql, None).unwrap_err(),
            PermitRefusal::NeedsApproval
        );
        assert_eq!(
            permit_write(AgentAccess::WriteAfterApproval, sql, Some(&approved))
                .unwrap()
                .statement(),
            sql
        );
        // Another statement, even one byte apart, is not approved.
        for other in [
            "update orders set total = 0 where id = 2",
            "update orders set total = 0 where id = 1 ",
            "UPDATE orders set total = 0 where id = 1",
        ] {
            assert_eq!(
                permit_write(AgentAccess::WriteAfterApproval, other, Some(&approved)).unwrap_err(),
                PermitRefusal::NeedsApproval,
                "{other}"
            );
        }
        for because in [
            ReadOnlyBecause::AllAgents,
            ReadOnlyBecause::ConnectionOverride,
            ReadOnlyBecause::Connection,
            ReadOnlyBecause::WritesDenied,
            ReadOnlyBecause::EngineWithoutWrites,
        ] {
            assert_eq!(
                permit_write(AgentAccess::ReadOnly(because), sql, Some(&approved)).unwrap_err(),
                PermitRefusal::ReadOnly(because)
            );
        }
    }

    /// ADR-071, point 4: the barriers that need no server refuse before a person is asked, as
    /// `run_write` would; an engine without agents' writes is refused too.
    #[test]
    fn the_barriers_run_before_a_person_is_asked() {
        assert!(
            check_write_before_approval(Engine::Postgres, "insert into t values (1);", &[]).is_ok()
        );
        for sql in [
            "drop table orders",
            "delete from orders",
            "insert into t values (1); insert into t values (2)",
            "begin",
            "select 1",
        ] {
            assert!(
                matches!(
                    check_write_before_approval(Engine::Postgres, sql, &[]),
                    Err(WriteError::Rejected(_))
                ),
                "{sql}"
            );
        }
        assert!(matches!(
            check_write_before_approval(Engine::Clickhouse, "insert into t values (1)", &[]),
            Err(WriteError::Unsupported(_))
        ));
    }
}
