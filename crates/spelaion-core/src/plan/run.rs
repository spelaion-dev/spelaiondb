use super::*;
use crate::{CoreEvent, HistoryScope, OpenConnection, QueryHistory, ScriptOptions, Session};
use futures_util::StreamExt;
use spelaion_config::Safeguards;
use sqlparser::ast::Statement;
use sqlparser::parser::Parser;

/// Own internal Arrow handles even if the caller drops the execution future early.
struct PlanResults {
    store: std::sync::Arc<crate::ResultStore>,
    ids: Vec<crate::ResultId>,
}
impl Drop for PlanResults {
    fn drop(&mut self) {
        for id in &self.ids {
            self.store.remove(*id);
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "bindings", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct ExplainOptions {
    pub analyze: bool,
    pub buffers: bool,
    /// The separate warning that ANALYZE executes the query was accepted.
    pub analyze_confirmed: bool,
    /// The existing statement/type guard was accepted.
    pub confirmed: bool,
    /// This tab's override, as for ordinary scripts: None uses the connection, zero disables.
    pub timeout_seconds: Option<u32>,
}

/// Why the ANALYZE toggle is off, so the view can say so.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "bindings", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub enum AnalyzeUnavailable {
    /// The connection is read-only, and ANALYZE executes the query.
    ReadOnly,
    /// The engine has no ANALYZE that executes the query (SQLite).
    Engine,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "bindings", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct PlanCapabilities {
    pub estimated: bool,
    pub analyze: bool,
    pub buffers: bool,
    /// Set when plans are supported but ANALYZE is not available.
    pub analyze_unavailable: Option<AnalyzeUnavailable>,
    pub note: String,
}

/// Engines whose plans the core reads, by dialect (MySQL and MariaDB share one).
fn supported(engine: &str) -> bool {
    matches!(
        engine,
        "postgres" | "mysql" | "sqlserver" | "sqlite" | "duckdb" | "clickhouse"
    )
}

/// Whether the core reads `engine`'s plans as a tree ([`explain`]): its dialect is one the
/// plan reader writes an `EXPLAIN` for, the same check every plan starts with.
pub fn reads_plans(engine: spelaion_config::Engine) -> bool {
    crate::dialect_of(engine).is_some_and(|dialect| supported(dialect.name()))
}

/// The engines agents can ask for a structured plan on (SDB-103): the core reads their plans
/// and agents see their connections (`has_read_barrier`), in `Engine::ALL`'s order. What the
/// MCP server tells agents is built from this, never from a list of its own.
pub fn agent_plan_engines() -> Vec<spelaion_config::Engine> {
    spelaion_config::Engine::ALL
        .into_iter()
        .filter(|&engine| reads_plans(engine) && engine.has_read_barrier())
        .collect()
}

pub fn plan_capabilities(session: &Session, policy: &ExplainPolicy) -> PlanCapabilities {
    let engine = session.dialect().name();
    let supported = supported(engine);
    // MySQL and MariaDB share a dialect but not the ANALYZE syntax: it needs the flavor of
    // the connection that was actually opened. SQLite has no ANALYZE that runs the query.
    let analyzable = match engine {
        "postgres" | "duckdb" | "sqlserver" => true,
        "mysql" => policy.flavor.is_some(),
        _ => false,
    };
    let analyze_unavailable = if !supported {
        None
    } else if !analyzable {
        Some(AnalyzeUnavailable::Engine)
    } else if policy.read_only {
        Some(AnalyzeUnavailable::ReadOnly)
    } else {
        None
    };
    PlanCapabilities {
        estimated: supported,
        analyze: supported && analyzable && !policy.read_only,
        buffers: engine == "postgres" && !policy.read_only,
        analyze_unavailable,
        note: if !supported {
            format!(
                "Normalized execution plans are not available for {} yet.",
                session.dialect().name()
            )
        } else if engine == "sqlite" {
            "SQLite plans are estimated only: EXPLAIN QUERY PLAN lists the steps without costs, row counts or timings, and SQLite has no ANALYZE that executes the query.".into()
        } else if engine == "clickhouse" {
            "ClickHouse plans are estimated only: EXPLAIN lists the steps and the indexes each read uses, without costs, row counts or timings, and ClickHouse has no ANALYZE that executes the query here.".into()
        } else if policy.read_only {
            "Read-only mode permits estimated read plans only. ANALYZE executes the query and is refused by the read-only barrier.".into()
        } else {
            "ANALYZE executes the statement on this tab's current session and transaction. The current auto-commit/manual-commit mode applies; the plan viewer adds no commit or rollback.".into()
        },
    }
}

/// Trusted policy captured from the actual open connection, never supplied by React.
#[derive(Debug, Clone)]
pub struct ExplainPolicy {
    read_only: bool,
    safeguards: Safeguards,
    timeout: Option<std::time::Duration>,
    flavor: Option<Flavor>,
}
impl ExplainPolicy {
    pub fn for_connection(open: &OpenConnection) -> Self {
        use spelaion_config::Engine;
        Self {
            read_only: open.resolved.params.read_only,
            safeguards: open.resolved.safeguards(),
            timeout: open.resolved.statement_timeout,
            // The driver was opened for this engine. If the server is the other flavor, its
            // ANALYZE syntax is a syntax error there, refused before anything runs.
            flavor: match open.resolved.engine {
                Engine::Mysql => Some(Flavor::Mysql),
                Engine::Mariadb => Some(Flavor::Mariadb),
                Engine::Postgres
                | Engine::Sqlite
                | Engine::Duckdb
                | Engine::Sqlserver
                | Engine::Mongodb
                | Engine::Clickhouse
                | Engine::Redis
                | Engine::Trino
                | Engine::Presto
                | Engine::Oracle
                | Engine::Firebird
                | Engine::Libsql
                | Engine::Cassandra
                | Engine::Tdengine
                | Engine::Orientdb
                | Engine::Couchbase
                | Engine::Surrealdb
                | Engine::Harper
                | Engine::Flightsql
                | Engine::Dremio
                | Engine::Gizmosql
                | Engine::Neo4j
                | Engine::Elasticsearch
                | Engine::Couchdb
                | Engine::Opensearch
                | Engine::Solr
                | Engine::Meilisearch
                | Engine::Databend
                | Engine::Spanner
                | Engine::Firestore
                | Engine::Hive
                | Engine::Spark
                | Engine::Kyuubi
                | Engine::Impala
                | Engine::H2
                | Engine::Hsqldb
                | Engine::External => None,
            },
        }
    }
    /// For trusted library adapters that own a Session directly. Without the connection's
    /// engine, MySQL and MariaDB plans are estimated only.
    pub fn new(read_only: bool, safeguards: Safeguards) -> Self {
        Self {
            read_only,
            safeguards,
            timeout: None,
            flavor: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlanPreflight {
    pub sql: String,
    pub risks: Vec<crate::RiskyStatement>,
    pub executes_query: bool,
}

/// Cannot be constructed outside this module. Execution SQL and transaction intent always
/// come from the same parsed request; an adapter cannot claim a write is a read.
pub(crate) struct PreparedPlan {
    sql: String,
    intent: String,
    driver_mode: Option<spelaion_driver_api::PlanMode>,
}
impl PreparedPlan {
    pub(crate) fn sql(&self) -> &str {
        &self.sql
    }
    pub(crate) fn intent(&self) -> &str {
        &self.intent
    }
    pub(crate) fn driver_mode(&self) -> Option<spelaion_driver_api::PlanMode> {
        self.driver_mode
    }
}

fn prepare(
    session: &Session,
    sql: &str,
    options: ExplainOptions,
    policy: &ExplainPolicy,
) -> Result<PreparedPlan, PlanError> {
    let engine = session.dialect().name();
    if !supported(engine) {
        return Err(PlanError::Unsupported(engine.into()));
    }
    if sql.len() > 1024 * 1024 {
        return Err(PlanError::Limit("query text is larger than 1 MiB".into()));
    }
    if session.dialect().split_statements(sql).len() != 1 {
        return Err(PlanError::Invalid(
            "explain exactly one SELECT, VALUES, INSERT, UPDATE, DELETE or MERGE statement".into(),
        ));
    }
    let parsed = Parser::parse_sql(crate::guard::sql_dialect(engine).as_ref(), sql)
        .map_err(|e| PlanError::Invalid(e.to_string()))?;
    if !matches!(
        parsed.as_slice(),
        [Statement::Query(_)
            | Statement::Insert { .. }
            | Statement::Update { .. }
            | Statement::Delete { .. }
            | Statement::Merge { .. }]
    ) {
        return Err(PlanError::Invalid("this statement cannot be explained; choose one SELECT, VALUES, INSERT, UPDATE, DELETE or MERGE".into()));
    }
    if options.buffers && engine != "postgres" {
        return Err(PlanError::Invalid(
            "BUFFERS is only available for PostgreSQL plans".into(),
        ));
    }
    if options.buffers && !options.analyze {
        return Err(PlanError::Invalid(
            "enable ANALYZE before requesting execution buffers".into(),
        ));
    }
    if options.analyze && engine == "sqlite" {
        return Err(PlanError::Invalid(
            "SQLite has no ANALYZE that executes the query: its plans are estimated only".into(),
        ));
    }
    if options.analyze && engine == "clickhouse" {
        return Err(PlanError::Invalid(
            "ClickHouse has no ANALYZE that executes the query here: its plans are estimated only"
                .into(),
        ));
    }
    if options.analyze && policy.read_only {
        return Err(PlanError::Execution(
            "this connection is read-only: ANALYZE executes the query".into(),
        ));
    }
    let intent = if options.analyze {
        sql.trim().to_owned()
    } else {
        "SELECT 1".into()
    };
    let sql = match (engine, options.analyze, policy.flavor) {
        ("postgres", analyze, _) => format!(
            "EXPLAIN (FORMAT JSON, VERBOSE TRUE, ANALYZE {analyze}, BUFFERS {})\n{}",
            options.buffers,
            sql.trim()
        ),
        // SQLite answers with one row per step; its ANALYZE was refused above.
        ("sqlite", _, _) => format!("EXPLAIN QUERY PLAN\n{}", sql.trim()),
        ("duckdb", false, _) => format!("EXPLAIN (FORMAT JSON)\n{}", sql.trim()),
        ("duckdb", true, _) => format!("EXPLAIN (ANALYZE, FORMAT JSON)\n{}", sql.trim()),
        ("mysql", false, _) => format!("EXPLAIN FORMAT=JSON\n{}", sql.trim()),
        // Each flavor's ANALYZE is a syntax error on the other one, so a connection opened
        // as the wrong engine is refused by the server before the statement runs.
        ("mysql", true, Some(Flavor::Mysql)) => {
            format!("EXPLAIN ANALYZE FORMAT=TREE\n{}", sql.trim())
        }
        ("mysql", true, Some(Flavor::Mariadb)) => format!("ANALYZE FORMAT=JSON\n{}", sql.trim()),
        ("mysql", true, None) => {
            return Err(PlanError::Invalid(
                "ANALYZE needs the connection's engine (MySQL or MariaDB)".into(),
            ));
        }
        ("sqlserver", _, _) => sql.trim().to_owned(),
        // One JSON cell: the steps, each read's indexes and each step's description. Its
        // ANALYZE was refused above.
        ("clickhouse", _, _) => format!(
            "EXPLAIN json = 1, indexes = 1, description = 1\n{}",
            sql.trim()
        ),
        _ => return Err(PlanError::Unsupported(engine.into())),
    };
    if policy.read_only {
        // The PostgreSQL driver's read_only flag does not establish a server barrier.
        // Preserve the established classifier: estimated read plans only, no ANALYZE.
        crate::classify_read_only(engine, &sql)
            .map_err(|e| PlanError::Execution(format!("this connection is read-only: {e}")))?;
    }
    let output_result = |output: &Option<sqlparser::ast::OutputClause>| match output {
        None => false,
        Some(sqlparser::ast::OutputClause::Output { into_table, .. }) => into_table.is_none(),
        Some(sqlparser::ast::OutputClause::Returning { .. }) => true,
    };
    let query_result = match parsed.as_slice() {
        [Statement::Query(query)] => match query.body.as_ref() {
            sqlparser::ast::SetExpr::Select(select) => select.into.is_none(),
            _ => true,
        },
        [Statement::Insert(insert)] => output_result(&insert.output) || insert.returning.is_some(),
        [Statement::Update(update)] => output_result(&update.output) || update.returning.is_some(),
        [Statement::Delete(delete)] => output_result(&delete.output) || delete.returning.is_some(),
        [Statement::Merge(merge)] => output_result(&merge.output),
        _ => false,
    };
    let driver_mode = (engine == "sqlserver").then_some(if options.analyze {
        spelaion_driver_api::PlanMode::Analyze { query_result }
    } else {
        spelaion_driver_api::PlanMode::Estimated
    });
    Ok(PreparedPlan {
        sql,
        intent,
        driver_mode,
    })
}

pub fn explain_preflight(
    session: &Session,
    sql: &str,
    options: ExplainOptions,
    policy: &ExplainPolicy,
) -> Result<PlanPreflight, PlanError> {
    let prepared = prepare(session, sql, options, policy)?;
    let mut risks = crate::script_risks(
        session.dialect().as_ref(),
        &prepared.intent,
        &policy.safeguards,
    );
    for risk in &mut risks {
        risk.span = spelaion_driver_api::StatementSpan {
            start: 0,
            end: sql.len(),
        };
    }
    Ok(PlanPreflight {
        sql: prepared.sql,
        risks,
        executes_query: options.analyze,
    })
}

/// Estimated read plans for agents retain every existing classifier, native read-only
/// transaction and timeout barrier. This entry point cannot request ANALYZE. The open
/// connection only names the engine (MySQL or MariaDB) that wrote the plan.
pub async fn explain_read_only(
    open: &OpenConnection,
    sql: &str,
    limits: &crate::ReadLimits,
) -> Result<PlanDocument, PlanError> {
    let session = &open.session;
    let flavor = ExplainPolicy::for_connection(open).flavor;
    let prepared = prepare(
        session,
        sql,
        ExplainOptions::default(),
        &ExplainPolicy::new(true, Safeguards::default()),
    )?;
    let engine = session.dialect().name();
    // SQL Server's read barrier turns EXPLAIN into SHOWPLAN_XML, under which nothing runs.
    let read = if engine == "sqlserver" {
        format!("EXPLAIN {}", prepared.sql())
    } else {
        prepared.sql().to_owned()
    };
    // The caller's row limit is for query results; a plan is read whole, within the
    // plan's own bounds. Its time limit applies as given.
    let limits = crate::ReadLimits {
        max_rows: max_result_rows(engine),
        timeout: limits.timeout,
    };
    let result = session
        .run_read_only(&read, &limits)
        .await
        .map_err(|e| match e {
            crate::ReadError::FunctionNotListed(_) => PlanError::FunctionNotListed(e.to_string()),
            other => PlanError::Execution(other.to_string()),
        })?;
    if result.truncated {
        return Err(match engine {
            "sqlite" => PlanError::Limit("tree has more than 10,000 nodes".into()),
            _ => PlanError::Invalid("EXPLAIN did not return one complete plan cell".into()),
        });
    }
    let raw = raw_plan(
        engine,
        result.columns.len(),
        result.rows.len(),
        |row, column| result.rows.get(row)?.get(column).cloned(),
    )?;
    parse_plan_from(&raw, "Execution plan", flavor)
}

/// Whether the approval of an agent's write on `engine` can show how many rows it would change
/// (ADR-071, point 9's note): PostgreSQL and SQL Server only. MySQL's, MariaDB's and DuckDB's read
/// barriers refuse the plan of a write, and SQLite's plan has no numbers.
pub fn estimates_write_rows(engine: spelaion_config::Engine) -> bool {
    use spelaion_config::Engine;
    matches!(engine, Engine::Postgres | Engine::Sqlserver)
}

/// How many rows an agent's write would change, as the engine's estimated plan of it says, for
/// the dialog where a person approves it (ADR-071, point 9's note, SDB-638). The plan is asked
/// inside the agents' read barrier (`Session::run_write_estimate`), only for a statement that
/// passes every barrier of an agent's write, and never executes it; `timeout` bounds it. It is an
/// estimate: on a table never analyzed, PostgreSQL's can be off by ten times.
///
/// - PostgreSQL: `ModifyTable` estimates the rows it returns (0 without `RETURNING`), so the
///   figure is that of the step that feeds it (its `Outer` child). A plan of more than one
///   query (a rule) has no figure.
/// - SQL Server: the top step is the write itself (`Clustered Index Update`…).
///
/// Any error means no figure; it never says why in terms of the statement's text.
pub async fn estimate_write_rows(
    session: &Session,
    sql: &str,
    timeout: std::time::Duration,
) -> Result<u64, PlanError> {
    let engine = session.dialect().name();
    let limits = crate::ReadLimits {
        max_rows: 1,
        timeout,
    };
    let result = session
        .run_write_estimate(sql, &limits)
        .await
        .map_err(|e| match e {
            crate::ReadError::FunctionNotListed(_) => PlanError::FunctionNotListed(e.to_string()),
            crate::ReadError::Unsupported(_) => PlanError::Unsupported(engine.into()),
            other => PlanError::Execution(other.to_string()),
        })?;
    if result.truncated {
        return Err(PlanError::Invalid(
            "EXPLAIN did not return one complete plan cell".into(),
        ));
    }
    let raw = raw_plan(
        engine,
        result.columns.len(),
        result.rows.len(),
        |row, column| result.rows.get(row)?.get(column).cloned(),
    )?;
    let figure = match engine {
        "postgres" => postgres_rows_changed(&raw)?,
        "sqlserver" => parse_plan_from(&raw, "Estimated write", None)?
            .nodes()
            .first()
            .and_then(|root| root.metrics.estimated_rows),
        other => return Err(PlanError::Unsupported(other.into())),
    };
    match figure {
        // `as` saturates: a figure beyond u64 is u64::MAX.
        Some(rows) if rows.is_finite() && rows >= 0.0 => Ok(rows.round() as u64),
        Some(_) | None => Err(PlanError::Invalid(
            "the plan has no estimate of the rows the write changes".into(),
        )),
    }
}

/// PostgreSQL's estimate of the rows a write changes: the `Plan Rows` of the `Outer` child of
/// its one plan's `ModifyTable`.
fn postgres_rows_changed(raw: &str) -> Result<Option<f64>, PlanError> {
    let json: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| PlanError::Invalid(e.to_string()))?;
    let [query] = json.as_array().map(Vec::as_slice).unwrap_or_default() else {
        return Err(PlanError::Invalid(
            "the plan of a write is not one query's".into(),
        ));
    };
    let root = &query["Plan"];
    if root["Node Type"].as_str() != Some("ModifyTable") {
        return Err(PlanError::Invalid(
            "the plan of a write does not start with ModifyTable".into(),
        ));
    }
    Ok(root["Plans"]
        .as_array()
        .and_then(|children| {
            children
                .iter()
                .find(|child| child["Parent Relationship"].as_str() == Some("Outer"))
        })
        .and_then(|outer| outer["Plan Rows"].as_f64()))
}

/// The most rows an engine's EXPLAIN answers with: SQLite writes one row per step.
fn max_result_rows(engine: &str) -> usize {
    match engine {
        "sqlite" => MAX_PLAN_NODES - 1,
        _ => 1,
    }
}

/// The engine's plan document from the EXPLAIN result: one JSON cell (PostgreSQL, MySQL,
/// MariaDB), DuckDB's `explain_key`/`explain_value` row, or SQLite's rows as JSON.
fn raw_plan(
    engine: &str,
    columns: usize,
    rows: usize,
    cell: impl Fn(usize, usize) -> Option<spelaion_driver_api::Value>,
) -> Result<String, PlanError> {
    use spelaion_driver_api::Value;
    let text = |row, column| {
        cell(row, column)
            .map(|v| v.to_string())
            .ok_or_else(|| PlanError::Invalid("missing EXPLAIN output".into()))
    };
    match engine {
        "sqlite" => {
            if columns != 4 {
                return Err(PlanError::Invalid(
                    "EXPLAIN QUERY PLAN did not return id, parent, notused and detail".into(),
                ));
            }
            if rows > max_result_rows(engine) {
                return Err(PlanError::Limit("tree has more than 10,000 nodes".into()));
            }
            let integer = |row, column| match cell(row, column) {
                Some(Value::Int(n)) => Ok(n),
                Some(other) => other.to_string().trim().parse::<i64>().map_err(|_| {
                    PlanError::Invalid("EXPLAIN QUERY PLAN ids must be integers".into())
                }),
                None => Err(PlanError::Invalid("missing EXPLAIN output".into())),
            };
            let rows = (0..rows)
                .map(|row| {
                    Ok(super::sqlite::Row {
                        id: integer(row, 0)?,
                        parent: integer(row, 1)?,
                        detail: text(row, 3)?,
                    })
                })
                .collect::<Result<Vec<_>, PlanError>>()?;
            Ok(super::sqlite::raw_json(&rows))
        }
        "duckdb" => {
            if rows != 1 || columns != 2 {
                return Err(PlanError::Invalid(
                    "EXPLAIN did not return one DuckDB plan".into(),
                ));
            }
            let key = text(0, 0)?;
            if !matches!(key.as_str(), "physical_plan" | "analyzed_plan") {
                return Err(PlanError::Invalid(format!(
                    "EXPLAIN returned {key}, not DuckDB's physical plan"
                )));
            }
            text(0, 1)
        }
        _ => {
            if rows != 1 || columns != 1 {
                return Err(PlanError::Invalid(
                    "EXPLAIN did not return one complete JSON cell".into(),
                ));
            }
            text(0, 0)
        }
    }
}

/// An explicit user run on the source session: serialized, cancellable, transactional and
/// recorded in history. Never reconnects or retries. Internal Arrow handles are released.
pub async fn explain(
    session: &Session,
    sql: &str,
    options: ExplainOptions,
    policy: &ExplainPolicy,
    history: Option<(QueryHistory, HistoryScope)>,
    mut observer: impl FnMut(CoreEvent),
) -> Result<PlanDocument, PlanError> {
    let prepared = prepare(session, sql, options, policy)?;
    if options.analyze && !options.analyze_confirmed {
        return Err(PlanError::Execution(
            "ANALYZE executes the query; accept its execution warning first".into(),
        ));
    }
    crate::check_script(
        session.dialect().as_ref(),
        &prepared.intent,
        &policy.safeguards,
        options.confirmed,
    )
    .map_err(|e| PlanError::Execution(e.to_string()))?;
    let events = session.run_plan(
        &prepared,
        ScriptOptions {
            statement_timeout: match options.timeout_seconds {
                None => policy.timeout,
                Some(0) => None,
                Some(seconds) => Some(std::time::Duration::from_secs(seconds.into())),
            },
            ..Default::default()
        },
    );
    let mut events = match history {
        Some((history, scope)) => history.observe_run(session, prepared.sql(), scope, None, events),
        None => events,
    };
    let mut results = PlanResults {
        store: session.results().clone(),
        ids: Vec::new(),
    };
    let engine = session.dialect().name();
    let max_rows = max_result_rows(engine);
    let mut error = None;
    let mut cancelled = false;
    while let Some(event) = events.next().await {
        match &event {
            CoreEvent::ResultStarted { result, .. } => results.ids.push(*result),
            CoreEvent::Rows { total_rows, .. } if *total_rows > max_rows => {
                if error.is_none() {
                    error = Some(match engine {
                        "sqlite" => "EXPLAIN QUERY PLAN returned more than 10,000 steps".into(),
                        _ => "EXPLAIN returned more than one row".into(),
                    });
                    let _ = session.cancel().await;
                }
            }
            CoreEvent::StatementFailed { error: failure, .. } => {
                error = Some(failure.message.clone())
            }
            CoreEvent::ScriptFinished { summary, .. } => {
                cancelled = summary.executed == 0 || summary.succeeded == 0
            }
            CoreEvent::StatementStarted { .. }
            | CoreEvent::Rows { .. }
            | CoreEvent::ResultEnded { .. }
            | CoreEvent::Notice { .. }
            | CoreEvent::StatementFinished { .. }
            | CoreEvent::ErrorPaused { .. }
            | CoreEvent::HistoryWarning { .. } => {}
        }
        // Plans own their data; do not publish Arrow handles as query-result tabs.
        if !matches!(
            event,
            CoreEvent::ResultStarted { .. }
                | CoreEvent::Rows { .. }
                | CoreEvent::ResultEnded { .. }
        ) {
            observer(event);
        }
    }
    (|| {
        if let Some(error) = error {
            return Err(PlanError::Execution(error));
        }
        if cancelled {
            return Err(PlanError::Execution("Query cancelled".into()));
        }
        if results.ids.len() != 1 {
            return Err(PlanError::Invalid(
                "EXPLAIN did not return one result".into(),
            ));
        }
        let result = session
            .results()
            .get(results.ids[0])
            .ok_or_else(|| PlanError::Invalid("EXPLAIN result was released".into()))?;
        let result = result.read().expect("result lock poisoned");
        let raw = raw_plan(
            engine,
            result.schema().columns.len(),
            result.rows(),
            |row, column| result.value_at(row, column),
        )?;
        // The statement as the session's dialect reads it, for the copy for an assistant.
        Ok(parse_plan_from(&raw, "Execution plan", policy.flavor)?
            .with_statement(session.dialect().as_ref(), sql))
    })()
    .map_err(|error| {
        if options.analyze && !error.to_string().starts_with("ANALYZE ") {
            PlanError::Execution(format!(
                "ANALYZE may have executed the statement; check the transaction before retrying: {error}"
            ))
        } else {
            error
        }
    })
}
