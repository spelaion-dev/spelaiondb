//! Statement classification for read-only mode (ADR-008, layer 4).
//!
//! Allow list: only what is recognised as a read passes; whatever cannot be parsed is
//! rejected. Functions that reach outside the database (files, other servers, the session, the
//! server: [`reaches_outside`]) and functions that run SQL given as text are refused by name.
//! That list can never be complete: a user function can do anything, and so can an extension's.
//! It is not the only barrier: that is why reads also run in a read-only (or always rolled
//! back) transaction, and a read-only database user stays the recommendation (ADR-008).
//! PostgreSQL's Unicode escapes (`U&"…"`, `U&'…'`) are refused before parsing, because the
//! server reads them as other names than the parser does.

use std::ops::ControlFlow;

use sqlparser::ast::{
    ContextModifier, Expr, ObjectName, Query, Set, SetExpr, SetSessionParamKind, Statement,
    TransactionAccessMode, TransactionMode, UnaryOperator, Value as SqlValue, Visit, Visitor,
};
use sqlparser::dialect::OracleDialect;
use sqlparser::parser::Parser;
use sqlparser::tokenizer::{Token, Tokenizer, Whitespace};

use crate::guard::sql_dialect;

/// Kind of permitted read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadKind {
    /// `SELECT`, `VALUES`, `WITH … SELECT`.
    Query,
    /// `EXPLAIN` without `ANALYZE`.
    Explain,
    /// `SHOW …`.
    Show,
}

/// The output options ClickHouse's `EXPLAIN` takes that only change what the plan shows
/// (SDB-324): `EXPLAIN json = 1, indexes = 1, description = 1 SELECT …`.
const CLICKHOUSE_EXPLAIN_OPTIONS: [&str; 9] = [
    "json",
    "indexes",
    "description",
    "header",
    "actions",
    "sorting",
    "distributed",
    "projections",
    "keep_logical_steps",
];

/// ClickHouse's `EXPLAIN [PLAN] option = 0|1, … statement`, which sqlparser cannot read, as
/// `EXPLAIN statement`: the options are only from [`CLICKHOUSE_EXPLAIN_OPTIONS`], each set to
/// 0 or 1, separated by commas, with nothing else between them (no comment, no other word).
/// `None` when `sql` is not that, and it is classified as written.
fn clickhouse_explain_options(sql: &str) -> Option<String> {
    let words = |text: &str| -> (String, usize) {
        let end = text
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(text.len());
        (text[..end].to_ascii_lowercase(), end)
    };
    let rest = sql.trim_start();
    let (word, end) = words(rest);
    if word != "explain" {
        return None;
    }
    let mut rest = rest[end..].trim_start();
    let (word, end) = words(rest);
    if word == "plan" {
        rest = rest[end..].trim_start();
    }
    let mut seen = false;
    loop {
        let (name, end) = words(rest);
        let after = rest[end..].trim_start();
        if !CLICKHOUSE_EXPLAIN_OPTIONS.contains(&name.as_str()) || !after.starts_with('=') {
            break;
        }
        let value = after[1..].trim_start();
        let digits = value
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(value.len());
        if !matches!(&value[..digits], "0" | "1") {
            return None;
        }
        seen = true;
        rest = value[digits..].trim_start();
        match rest.strip_prefix(',') {
            Some(next) => rest = next.trim_start(),
            None => break,
        }
    }
    seen.then(|| format!("EXPLAIN {rest}"))
}

/// Is `sql` (a single statement) a read? `Err` explains why not.
pub fn classify_read_only(engine: &str, sql: &str) -> Result<ReadKind, String> {
    classify_read_only_statement(engine, sql).map(|(kind, _)| kind)
}

/// [`classify_read_only`], with the statement it read: what the agents' function check reads
/// next (ADR-072). `None` for a `SHOW CREATE` read from the tokens, which calls nothing.
pub(crate) fn classify_read_only_statement(
    engine: &str,
    sql: &str,
) -> Result<(ReadKind, Option<Statement>), String> {
    if engine == "clickhouse"
        && let Some(explain) = clickhouse_explain_options(sql)
    {
        return classify_read_only_statement(engine, &explain);
    }
    reject_unicode_escapes(engine, sql)?;
    reject_client_command(engine, sql)?;
    if mysql_show_create(engine, sql) {
        return Ok((ReadKind::Show, None));
    }
    let dialect = sql_dialect(engine);
    let mut statements = Parser::parse_sql(dialect.as_ref(), sql)
        .map_err(|e| format!("could not parse the statement: {e}"))?;
    let statement = match statements.len() {
        1 => statements.remove(0),
        0 => return Err("there is no statement".into()),
        _ => return Err("only one statement per query is allowed".into()),
    };
    read_statement(engine, &statement).map(|kind| (kind, Some(statement)))
}

/// Is `sql` one of MySQL's or MariaDB's `SHOW CREATE` statements that sqlparser 0.63 does not
/// parse (SDB-561), written exactly: `SHOW CREATE {DATABASE | SCHEMA} [IF NOT EXISTS] <name>`,
/// `SHOW CREATE SEQUENCE <name>` or `SHOW CREATE PACKAGE [BODY] <name>`, where a name is one or
/// two plain or backquoted names joined by a dot, and an optional `;` ends it. They only print
/// a definition. Anything else, a comment included, is left to the parser, which refuses it.
/// `SHOW CREATE USER` is not one of them: it prints the account's password hash (ADR-053,
/// SDB-565).
fn mysql_show_create(engine: &str, sql: &str) -> bool {
    if !matches!(engine, "mysql" | "mariadb") {
        return false;
    }
    let dialect = sql_dialect(engine);
    let Ok(tokens) = Tokenizer::new(dialect.as_ref(), sql).tokenize() else {
        return false;
    };
    let mut code: Vec<&Token> = Vec::new();
    for token in &tokens {
        match token {
            Token::Whitespace(Whitespace::Space | Whitespace::Newline | Whitespace::Tab) => {}
            // A comment may hide what a server runs (`/*! … */`): never read past one here.
            Token::Whitespace(_) => return false,
            other => code.push(other),
        }
    }
    if code.last().is_some_and(|t| matches!(t, Token::SemiColon)) {
        code.pop();
    }
    let keyword = |i: usize, expected: &str| matches!(code.get(i), Some(Token::Word(w)) if w.quote_style.is_none() && w.value.eq_ignore_ascii_case(expected));
    if !keyword(0, "show") || !keyword(1, "create") {
        return false;
    }
    let mut i = 3;
    if keyword(2, "database") || keyword(2, "schema") {
        if keyword(3, "if") && keyword(4, "not") && keyword(5, "exists") {
            i = 6;
        }
    } else if keyword(2, "package") {
        if keyword(3, "body") {
            i = 4;
        }
    } else if !keyword(2, "sequence") {
        return false;
    }
    let name = |i: usize| matches!(code.get(i), Some(Token::Word(_)));
    match code.len().checked_sub(i) {
        Some(1) => name(i),
        Some(3) => name(i) && matches!(code.get(i + 1), Some(Token::Period)) && name(i + 2),
        _ => false,
    }
}

/// [`classify_read_only`] of one statement sqlparser has already read.
fn read_statement(engine: &str, statement: &Statement) -> Result<ReadKind, String> {
    let kind = match statement {
        Statement::Query(query) => check_query(query).map(|()| ReadKind::Query),
        Statement::Explain {
            analyze,
            statement: inner,
            options,
            ..
        } => {
            let analyze_option = options.iter().flatten().any(|o| {
                // PostgreSQL accepts the British spelling too.
                (o.name.value.eq_ignore_ascii_case("analyze")
                    || o.name.value.eq_ignore_ascii_case("analyse"))
                    && !matches!(&o.arg, Some(Expr::Value(v)) if matches!(v.value, SqlValue::Boolean(false)))
            });
            if *analyze || analyze_option {
                return Err(
                    "EXPLAIN ANALYZE runs the statement; use EXPLAIN without ANALYZE".into(),
                );
            }
            match inner.as_ref() {
                Statement::Query(query) => check_query(query).map(|()| ReadKind::Explain),
                other => Err(format!(
                    "EXPLAIN of a statement that is not a read ({})",
                    kind_name(other)
                )),
            }
        }
        Statement::ShowVariable { .. }
        | Statement::ShowVariables { .. }
        | Statement::ShowStatus { .. }
        | Statement::ShowTables { .. }
        | Statement::ShowViews { .. }
        | Statement::ShowColumns { .. }
        | Statement::ShowCreate { .. }
        | Statement::ShowDatabases { .. }
        | Statement::ShowSchemas { .. }
        | Statement::ShowFunctions { .. }
        | Statement::ShowCollation { .. }
        | Statement::ShowCharset(_)
        // MySQL and MariaDB show other users' sessions only with the PROCESS privilege, as
        // `information_schema.PROCESSLIST` does, which is already a read (SDB-561).
        | Statement::ShowProcessList { .. } => Ok(ReadKind::Show),
        other => Err(format!("{} is not a read statement", kind_name(other))),
    }?;

    // Also, no statement nested anywhere in the tree (a safety net in case a new form of the
    // grammar escapes the checks above).
    let mut nested = NestedStatements { seen: 0 };
    if let ControlFlow::Break(kind) = statement.visit(&mut nested) {
        return Err(format!("contains a nested {kind} statement"));
    }
    if let Some(reason) = reaches_outside(engine, std::slice::from_ref(statement)) {
        return Err(reason);
    }
    Ok(kind)
}

/// May `sql` (a single statement) run as session setup where the read-only barrier applies
/// (ADR-037): on a read-only connection, on a connection whose type confirms data changes
/// (Production) and in sessions that only read (agents' reads, streaming exports)? A read
/// passes as [`classify_read_only`] decides; otherwise only session settings from an allow
/// list, with plain values (literals and names, no expressions or subqueries), and `USE`. A
/// setting that could loosen read-only mode or change how SQL is parsed (`SET
/// default_transaction_read_only`, `SET … READ WRITE`, `sql_mode`, `SET NAMES`…) is refused,
/// like anything that does not parse. `Err` explains why.
pub fn classify_session_setup(engine: &str, sql: &str) -> Result<(), String> {
    reject_mysql_executable_comments(engine, sql)?;
    reject_unicode_escapes(engine, sql)?;
    reject_client_command(engine, sql)?;
    // sqlparser 0.63 does not parse Oracle's `ALTER SESSION`, so the allow list reads it from the
    // tokens; everything else parses as usual.
    if engine == "oracle"
        && let Some(result) = oracle_alter_session(sql)
    {
        return result;
    }
    let dialect = sql_dialect(engine);
    let statements = Parser::parse_sql(dialect.as_ref(), sql)
        .map_err(|e| format!("could not parse the statement: {e}"))?;
    let statement = match statements.as_slice() {
        [one] => one,
        [] => return Err("there is no statement".into()),
        _ => return Err("only one statement at a time".into()),
    };
    setup_statement(engine, statement)
}

/// [`classify_session_setup`] of one statement sqlparser has already read.
fn setup_statement(engine: &str, statement: &Statement) -> Result<(), String> {
    let set = match statement {
        Statement::Set(set) => set,
        Statement::Use(_) => {
            return match engine {
                "mysql" | "mariadb" | "sqlserver" | "duckdb" | "clickhouse" => Ok(()),
                _ => Err("USE is not a setting of this engine".into()),
            };
        }
        _ => {
            return read_statement(engine, statement)
                .map(|_| ())
                .map_err(|reason| {
                    format!("{reason}: only reads and session settings may run here")
                });
        }
    };
    let refused = || {
        format!(
            "{} could change more than this session's settings: only reads and the settings on the session setup's allow list may run here",
            kind_name(statement)
        )
    };
    match set {
        Set::SingleAssignment {
            scope,
            hivevar,
            variable,
            values,
        } => {
            if *hivevar || !session_scope(*scope) || !values.iter().all(plain_value) {
                return Err(refused());
            }
            setting_allowed(engine, variable)
                .then_some(())
                .ok_or_else(refused)
        }
        Set::MultipleAssignments { assignments } => assignments
            .iter()
            .all(|a| {
                session_scope(a.scope) && plain_value(&a.value) && setting_allowed(engine, &a.name)
            })
            .then_some(())
            .ok_or_else(refused),
        Set::SetTimeZone { value, .. } => match engine {
            "postgres" | "duckdb" if plain_value(value) => Ok(()),
            _ => Err(refused()),
        },
        Set::SetRole {
            context_modifier, ..
        } => match engine {
            "postgres" | "mysql" | "mariadb" if session_scope(*context_modifier) => Ok(()),
            _ => Err(refused()),
        },
        // Only the isolation level: never READ WRITE, nor another transaction's snapshot. Never
        // on Oracle: `SET TRANSACTION READ ONLY` traps a read-only session in a snapshot it can
        // never end, so later reads in it see stale data (ADR-092, point 3).
        Set::SetTransaction {
            modes, snapshot, ..
        } => {
            if engine == "oracle" {
                return Err(refused());
            }
            let isolation_only = !modes.is_empty()
                && modes
                    .iter()
                    .all(|m| matches!(m, TransactionMode::IsolationLevel(_)));
            if isolation_only && snapshot.is_none() {
                Ok(())
            } else {
                Err(refused())
            }
        }
        Set::SetSessionParam(SetSessionParamKind::Generic(param)) if engine == "sqlserver" => {
            let allowed = !param.names.is_empty()
                && param
                    .names
                    .iter()
                    .all(|name| SQLSERVER_SETTINGS.contains(&name.to_ascii_uppercase().as_str()));
            allowed.then_some(()).ok_or_else(refused)
        }
        Set::SetSessionParam(_)
        | Set::ParenthesizedAssignments { .. }
        | Set::SetSessionAuthorization(_)
        | Set::SetNames { .. }
        | Set::SetNamesDefault {} => Err(refused()),
    }
}

/// May `sql` (one statement, or one T-SQL batch) run on a read-only connection (ADR-053)?
/// The editor's scripts, query pages and plans all go through it before anything runs. Only:
/// - a read, as [`classify_read_only`] decides;
/// - a session setting or `USE`, as [`classify_session_setup`] allows;
/// - plain transaction control: `BEGIN` / `START TRANSACTION` with at most an isolation level
///   and `READ ONLY`, `COMMIT`, `ROLLBACK` (to a savepoint too), `SAVEPOINT`, `RELEASE` and
///   `SET TRANSACTION` with an isolation level or `READ ONLY`.
///
/// Anything else, `READ WRITE` in any form, MySQL's executable comments and whatever does not
/// parse are refused. A T-SQL batch may hold several statements, and each must pass; elsewhere
/// a span is one statement, as for agents. `Err` explains why.
pub fn classify_read_only_connection(engine: &str, sql: &str) -> Result<(), String> {
    if engine == "clickhouse"
        && let Some(explain) = clickhouse_explain_options(sql)
    {
        return classify_read_only_connection(engine, &explain);
    }
    if reject_mysql_executable_comments(engine, sql).is_err() {
        return Err(
            "it has a MySQL executable comment (/*! … */), which the server runs as SQL".into(),
        );
    }
    reject_unicode_escapes(engine, sql)?;
    reject_client_command(engine, sql)?;
    if mysql_show_create(engine, sql) {
        return Ok(());
    }
    let dialect = sql_dialect(engine);
    let statements = Parser::parse_sql(dialect.as_ref(), sql)
        .map_err(|e| format!("could not parse the statement: {e}"))?;
    match (engine, statements.as_slice()) {
        // Only comments: nothing runs.
        (_, []) => Ok(()),
        (_, [one]) => read_only_connection_statement(engine, one),
        ("sqlserver", batch) => batch
            .iter()
            .try_for_each(|statement| read_only_connection_statement(engine, statement)),
        _ => Err("only one statement at a time".into()),
    }
}

/// [`classify_read_only_connection`] of one statement sqlparser has already read.
fn read_only_connection_statement(engine: &str, statement: &Statement) -> Result<(), String> {
    if plain_transaction_control(statement) {
        return Ok(());
    }
    match statement {
        Statement::Set(_) | Statement::Use(_) => setup_statement(engine, statement).map_err(|_| {
            format!(
                "{} could change more than this session's settings",
                kind_name(statement)
            )
        }),
        _ => read_statement(engine, statement).map(|_| ()),
    }
}

/// `BEGIN`, `COMMIT`, `ROLLBACK`, savepoints and `SET TRANSACTION`, never asking for `READ
/// WRITE`, another transaction's snapshot or a block of statements (T-SQL's `BEGIN … END`,
/// `BEGIN TRY`).
fn plain_transaction_control(statement: &Statement) -> bool {
    let read_only_modes = |modes: &[TransactionMode]| {
        modes.iter().all(|mode| {
            matches!(
                mode,
                TransactionMode::IsolationLevel(_)
                    | TransactionMode::AccessMode(TransactionAccessMode::ReadOnly)
            )
        })
    };
    match statement {
        Statement::StartTransaction {
            modes,
            modifier,
            statements,
            exception,
            has_end_keyword,
            ..
        } => {
            modifier.is_none()
                && statements.is_empty()
                && exception.is_none()
                && !has_end_keyword
                && read_only_modes(modes)
        }
        Statement::Commit { end, modifier, .. } => !end && modifier.is_none(),
        Statement::Rollback { .. }
        | Statement::Savepoint { .. }
        | Statement::ReleaseSavepoint { .. } => true,
        Statement::Set(Set::SetTransaction {
            modes, snapshot, ..
        }) => !modes.is_empty() && snapshot.is_none() && read_only_modes(modes),
        _ => false,
    }
}

/// Settings of this session only: no `GLOBAL`.
fn session_scope(scope: Option<ContextModifier>) -> bool {
    matches!(
        scope,
        None | Some(ContextModifier::Session) | Some(ContextModifier::Local)
    )
}

/// A literal or a bare name (`'UTC'`, `5000`, `-1`, `app`, `DEFAULT`): nothing that runs.
fn plain_value(expr: &Expr) -> bool {
    match expr {
        Expr::Value(_) | Expr::Identifier(_) => true,
        Expr::UnaryOp {
            op: UnaryOperator::Minus | UnaryOperator::Plus,
            expr,
        } => matches!(expr.as_ref(), Expr::Value(_)),
        _ => false,
    }
}

/// Session settings a read-only session setup may change, by engine: where names are found,
/// how values are shown, and limits. None loosens read-only mode or changes how SQL parses.
fn setup_settings(engine: &str) -> &'static [&'static str] {
    match engine {
        "postgres" => &[
            "search_path",
            "timezone",
            "datestyle",
            "intervalstyle",
            "extra_float_digits",
            "bytea_output",
            "application_name",
            "client_min_messages",
            "statement_timeout",
            "lock_timeout",
            "idle_in_transaction_session_timeout",
            "work_mem",
        ],
        "mysql" | "mariadb" => &[
            "time_zone",
            "lc_time_names",
            "max_execution_time",
            "max_statement_time",
            "div_precision_increment",
            "group_concat_max_len",
            "sql_select_limit",
            "lock_wait_timeout",
            "innodb_lock_wait_timeout",
            "net_read_timeout",
            "net_write_timeout",
            "wait_timeout",
            "interactive_timeout",
        ],
        "duckdb" => &["schema", "search_path", "timezone", "calendar"],
        // Never `readonly`: it is the barrier itself (ADR-020).
        "clickhouse" => &[
            "session_timezone",
            "max_execution_time",
            "max_threads",
            "max_memory_usage",
            "max_result_rows",
            "max_result_bytes",
            "result_overflow_mode",
            "max_rows_to_read",
            "max_bytes_to_read",
            "read_overflow_mode",
            "timeout_overflow_mode",
            "join_use_nulls",
        ],
        _ => &[],
    }
}

/// SQL Server's `SET <option> <value>` options a read-only session setup may change.
const SQLSERVER_SETTINGS: &[&str] = &[
    "DATEFORMAT",
    "DATEFIRST",
    "LANGUAGE",
    "LOCK_TIMEOUT",
    "NOCOUNT",
    "DEADLOCK_PRIORITY",
    "TEXTSIZE",
    "ARITHABORT",
];

/// `name` (`search_path`, MySQL's `@@session.time_zone` or `@@time_zone`) is on the engine's
/// allow list, case-insensitively.
fn setting_allowed(engine: &str, name: &ObjectName) -> bool {
    let mysql = engine == "mysql" || engine == "mariadb";
    let parts: Vec<String> = name
        .0
        .iter()
        .map(|part| {
            part.as_ident()
                .map(|ident| ident.value.to_ascii_lowercase())
                .unwrap_or_default()
        })
        .collect();
    let setting = match parts.as_slice() {
        [one] if mysql => match one.strip_prefix("@@") {
            Some(rest) => rest.to_string(),
            // `@x` is a user variable, not a setting.
            None if one.starts_with('@') => return false,
            None => one.clone(),
        },
        [one] => one.clone(),
        [scope, one] if mysql && (scope == "@@session" || scope == "@@local") => one.clone(),
        _ => return false,
    };
    !setting.is_empty() && setup_settings(engine).contains(&setting.as_str())
}

/// Oracle session parameters an `ALTER SESSION SET` may change in a read-only session setup:
/// formats and language, the time zone and the current schema. None loosens read-only mode
/// (never `READ_ONLY`), leaves the pluggable database (never `CONTAINER`) or changes how writes
/// commit. Matched case-insensitively.
const ORACLE_ALTER_SESSION_SETTINGS: &[&str] = &[
    "nls_date_format",
    "nls_timestamp_format",
    "nls_timestamp_tz_format",
    "nls_date_language",
    "nls_numeric_characters",
    "nls_language",
    "nls_territory",
    "nls_sort",
    "nls_comp",
    "nls_currency",
    "nls_dual_currency",
    "nls_iso_currency",
    "nls_calendar",
    "nls_length_semantics",
    "time_zone",
    "current_schema",
];

/// sqlparser 0.63 does not parse Oracle's `ALTER SESSION`, so the session-setup allow list reads
/// it from the tokens instead. `None` when `sql` is not an `ALTER SESSION` statement, so the
/// normal parse decides. Otherwise this owns the decision: only `ALTER SESSION SET <param> =
/// <value>` of the parameters in [`ORACLE_ALTER_SESSION_SETTINGS`], each value a literal or a
/// bare name, passes. Everything else is refused — `ENABLE COMMIT IN PROCEDURE`, `SET READ_ONLY
/// = FALSE`, `SET CONTAINER`, an `UNSET`, a parameter off the list, or a value that is an
/// expression. Comments, quoting and letter case are the tokenizer's to handle.
fn oracle_alter_session(sql: &str) -> Option<Result<(), String>> {
    let tokens = Tokenizer::new(&OracleDialect {}, sql).tokenize().ok()?;
    let mut code: Vec<&Token> = tokens
        .iter()
        .filter(|token| !matches!(token, Token::Whitespace(_)))
        .collect();
    if code
        .last()
        .copied()
        .is_some_and(|t| matches!(t, Token::SemiColon))
    {
        code.pop();
    }
    let word = |token: &Token| match token {
        Token::Word(word) => Some(word.value.to_ascii_lowercase()),
        _ => None,
    };
    let at = |i: usize| code.get(i).copied();
    // Only own the statement when it begins `ALTER SESSION`.
    if word(at(0)?)?.as_str() != "alter" || word(at(1)?)?.as_str() != "session" {
        return None;
    }
    let refused = || {
        Err(
            "ALTER SESSION may only set read-only-safe session parameters here (formats, language, the time zone, the current schema): it cannot change how the session commits, its read-only mode or its container"
                .to_string(),
        )
    };
    // After `ALTER SESSION`, only `SET <param> = <value> [ <param> = <value> … ]`.
    if at(2).and_then(word).as_deref() != Some("set") || at(3).is_none() {
        return Some(refused());
    }
    let mut i = 3;
    while i < code.len() {
        let (Some(name), Some(eq), Some(value)) = (at(i), at(i + 1), at(i + 2)) else {
            return Some(refused());
        };
        let Some(name) = word(name) else {
            return Some(refused());
        };
        if !matches!(eq, Token::Eq)
            || !ORACLE_ALTER_SESSION_SETTINGS.contains(&name.as_str())
            || !alter_session_value(value)
        {
            return Some(refused());
        }
        i += 3;
    }
    Some(Ok(()))
}

/// A plain `ALTER SESSION SET` value: a string, a number or a bare name — nothing that runs.
fn alter_session_value(token: &Token) -> bool {
    matches!(
        token,
        Token::SingleQuotedString(_)
            | Token::DoubleQuotedString(_)
            | Token::Number(_, _)
            | Token::Word(_)
    )
}

/// A client command line (ADR-078) is never run for agents (point 10): `sql` is refused when the
/// engine's own scanner reads any of its statements as one (`@` and a letter, where a statement
/// could begin), whatever the SQL parser would make of it. An engine without a SQL dialect has
/// no command lines.
pub(crate) fn reject_client_command(engine: &str, sql: &str) -> Result<(), String> {
    let Some(dialect) = spelaion_dialect::for_engine(engine).filter(|d| d.is_sql()) else {
        return Ok(());
    };
    let command = dialect
        .split_statements(sql)
        .iter()
        .find_map(|span| spelaion_dialect::client_command(span.text(sql)));
    match command {
        Some(word) => Err(format!(
            "@{word} is a client command line of SpelaionDB's scripts, never run for agents"
        )),
        None => Ok(()),
    }
}

/// MySQL and MariaDB may execute comment bodies differently depending on server version.
/// Reject the markers even inside quoted text: SQL modes change quote/escape semantics, so
/// attempting to distinguish literals here could let the parser and server disagree again.
pub(crate) fn reject_mysql_executable_comments(engine: &str, sql: &str) -> Result<(), String> {
    if engine == "mysql"
        && (sql.as_bytes().windows(3).any(|w| w == b"/*!")
            || sql
                .as_bytes()
                .windows(4)
                .any(|w| w[0..2] == *b"/*" && w[2].eq_ignore_ascii_case(&b'm') && w[3] == b'!'))
    {
        return Err(
            "MySQL and MariaDB executable comment markers are not allowed for agents".into(),
        );
    }
    Ok(())
}

/// PostgreSQL reads `U&"pg_r\0065ad_file"` as the name `pg_read_file`, and `U&'…'` as a string
/// with escapes; sqlparser reads the first as `U & "pg_r\0065ad_file"`, so a refused function
/// would pass under its escaped name. Both forms are refused before parsing, case-insensitively,
/// even inside a quoted literal: telling them apart there is what the parser gets wrong. DuckDB's
/// grammar comes from PostgreSQL's, so it is checked too.
pub(crate) fn reject_unicode_escapes(engine: &str, sql: &str) -> Result<(), String> {
    if matches!(engine, "postgres" | "duckdb")
        && sql.as_bytes().windows(3).any(|w| {
            w[0].eq_ignore_ascii_case(&b'u') && w[1] == b'&' && (w[2] == b'"' || w[2] == b'\'')
        })
    {
        return Err(
            "Unicode escapes (U&\"…\" or U&'…') are not allowed: the server reads them as other names than this check does"
                .into(),
        );
    }
    Ok(())
}

/// Functions that run SQL given as text: the query inside is never parsed, so nothing in it is
/// checked. Matched like [`outside_functions`].
fn sql_text_functions(engine: &str) -> &'static [&'static str] {
    match engine {
        "postgres" => &[
            "query_to_xml",
            "query_to_xmlschema",
            "query_to_xml_and_xmlschema",
            "cursor_to_xml",
            "cursor_to_xmlschema",
            "ts_stat",
            // Its two-argument form runs the second argument as a query.
            "ts_rewrite",
            // tablefunc and xml2.
            "connectby",
            "xpath_table",
        ],
        // A catalog's `system.query(query => '…')` (and `raw_query` in some connectors) sends
        // its text to the database behind the catalog, which may write.
        "trino" => &["query", "raw_query"],
        // The `sqlite3` shell's (a file on a server): it runs the SQL it hashes.
        "sqlite" => &["sha3_query"],
        _ => &[],
    }
}

/// Name prefixes refused like [`outside_functions`]: whole families, so a member the list does
/// not name yet is refused too.
fn outside_prefixes(engine: &str) -> &'static [&'static str] {
    match engine {
        "postgres" => &[
            // dblink_open, dblink_fetch, dblink_get_result… run SQL on another connection.
            "dblink",
            "pg_ls_",
            "pg_stat_reset",
            "pg_replication_origin_",
            "pg_advisory_unlock",
        ],
        // Families of table functions that read other servers, buckets and lakes, with the
        // `…Cluster`, `…S3`, `…Local` variants a new release may add. No scalar function's name
        // starts with these (`url` and `file` are matched exactly: `URLHierarchy` and
        // `filesystemAvailable` are scalar functions).
        "clickhouse" => &[
            "s3",
            "azureblobstorage",
            "hdfs",
            "hive",
            "iceberg",
            "deltalake",
            "hudi",
            "paimon",
            "arrowflight",
            "remote",
            "mysql",
            "postgresql",
            "mongodb",
            "redis",
            "sqlite",
            "odbc",
            "jdbc",
            "ytsaurus",
            "prometheus",
        ],
        _ => &[],
    }
}

/// Name prefixes refused like [`sql_text_functions`].
fn sql_text_prefixes(engine: &str) -> &'static [&'static str] {
    match engine {
        // tablefunc's crosstab, crosstab2, crosstab3… run their text arguments as queries.
        "postgres" => &["crosstab"],
        _ => &[],
    }
}

/// Functions that reach outside the database: files on the server, other servers, environment
/// variables, the server itself (WAL, backups, replication, statistics), or locks and settings
/// that outlive the statement. Matched by their last name part, case-insensitively, as calls and
/// as table functions.
fn outside_functions(engine: &str) -> &'static [&'static str] {
    match engine {
        "postgres" => &[
            "pg_read_file",
            "pg_read_binary_file",
            "pg_ls_dir",
            "pg_stat_file",
            "pg_ls_logdir",
            "pg_ls_waldir",
            "pg_ls_tmpdir",
            "pg_ls_archive_statusdir",
            "lo_import",
            "lo_export",
            "dblink",
            "dblink_exec",
            "dblink_connect",
            "dblink_connect_u",
            "dblink_send_query",
            "pg_terminate_backend",
            "pg_cancel_backend",
            "pg_reload_conf",
            "pg_rotate_logfile",
            "set_config",
            "pg_advisory_lock",
            "pg_advisory_lock_shared",
            "pg_try_advisory_lock",
            "pg_try_advisory_lock_shared",
            "pg_switch_wal",
            "pg_create_restore_point",
            "pg_promote",
            "pg_wal_replay_pause",
            "pg_wal_replay_resume",
            "pg_stat_statements_reset",
            "pg_drop_replication_slot",
            "pg_create_physical_replication_slot",
            "pg_create_logical_replication_slot",
            "pg_copy_physical_replication_slot",
            "pg_copy_logical_replication_slot",
            "pg_replication_slot_advance",
            "pg_logical_slot_get_changes",
            "pg_logical_slot_get_binary_changes",
            "pg_logical_emit_message",
            "pg_backup_start",
            "pg_backup_stop",
            "pg_start_backup",
            "pg_stop_backup",
            // adminpack.
            "pg_file_write",
            "pg_file_unlink",
            "pg_file_rename",
            "pg_file_sync",
            // RisingWave, through PostgreSQL's protocol (SDB-302). Its read-only transaction
            // does not stop them (checked with 3.1): `postgres_query` and `mysql_query` run
            // their text on another server, `file_scan` reads a bucket, `openai_embedding`
            // sends its text to a remote service. A view still hides them, so RisingWave gets
            // no agents (ADR-020's 2026-11-23 note): this only refuses them written out.
            "postgres_query",
            "mysql_query",
            "file_scan",
            "openai_embedding",
        ],
        "sqlite" => &[
            "load_extension",
            "readfile",
            "writefile",
            "edit",
            "fts3_tokenizer",
        ],
        "mysql" => &[
            "load_file",
            "get_lock",
            "release_lock",
            "release_all_locks",
            "sys_exec",
            "sys_eval",
        ],
        "sqlserver" => &["openrowset", "opendatasource", "openquery"],
        // A read-only transaction still moves a sequence on (`GEN_ID`; `NEXT VALUE FOR` does not
        // parse, so it is refused too) and sets the session's context variables (SDB-319).
        "firebird" => &["gen_id", "rdb$set_context"],
        // The engine is the main barrier (`enable_external_access = false`); these are refused
        // before reaching it, with a clearer message.
        "duckdb" => &[
            "read_csv",
            "read_csv_auto",
            "sniff_csv",
            "read_parquet",
            "parquet_scan",
            "parquet_metadata",
            "parquet_schema",
            "read_json",
            "read_json_auto",
            "read_json_objects",
            "read_ndjson",
            "read_ndjson_auto",
            "read_ndjson_objects",
            "read_text",
            "read_blob",
            "read_xlsx",
            "glob",
            "getenv",
            "sqlite_scan",
            "postgres_scan",
            "mysql_scan",
            "iceberg_scan",
            "delta_scan",
        ],
        // The session's `readonly` setting is the engine's barrier (ADR-020): it stops writes,
        // not reads that reach outside. These table functions read files on the server, other
        // servers, URLs and buckets, or run programs; refused by name.
        "clickhouse" => &[
            "file",
            "filecluster",
            "url",
            "urlcluster",
            "remote",
            "remotesecure",
            "cluster",
            "clusterallreplicas",
            "mysql",
            "postgresql",
            "mongodb",
            "redis",
            "sqlite",
            "odbc",
            "jdbc",
            "executable",
            "gcs",
            "oss",
            "cosn",
            "input",
            "ytsaurus",
            "prometheusquery",
            "prometheusqueryrange",
            // HDFS through a Hive metastore.
            "hive",
        ],
        _ => &[],
    }
}

/// Oracle package and type names refused wherever they appear in a name, not only as its last
/// part, because a call is written `UTL_HTTP.request(…)` (the package is the part before the
/// member) or `SYS.UTL_HTTP.request(…)` (with its schema). Matched case-insensitively against
/// every part, so a quoted `"UTL_HTTP"` is caught too. Built-in packages that reach outside the
/// database (the network, files, the host) or outlive the statement (pipes, alerts, locks,
/// jobs), and the URI types whose constructors fetch a URL. ADR-020: a clear message, not the
/// guarantee — a view or a definer's-rights function still hides them, and the barrier is the
/// read-only user with no database link (ADR-092), not this list.
fn outside_any_part(engine: &str) -> &'static [&'static str] {
    match engine {
        "oracle" => &[
            "utl_http",
            "utl_tcp",
            "utl_smtp",
            "utl_mail",
            "utl_file",
            "utl_inaddr",
            "dbms_ldap",
            "dbms_pipe",
            "dbms_alert",
            "dbms_lock",
            "dbms_scheduler",
            "dbms_job",
            "httpuritype",
            "dburitype",
            "xdburitype",
            "uritype",
            "urifactory",
        ],
        _ => &[],
    }
}

/// Why `statements` reach outside the database, if they do (see [`outside_functions`]). In
/// SQL Server a four-part name (`server.database.schema.table`) goes to a linked server. On
/// Oracle a name with `@` names a database link, and the packages and types of
/// [`outside_any_part`] are refused in any part of a name.
pub(crate) fn reaches_outside(engine: &str, statements: &[Statement]) -> Option<String> {
    let mut visitor = Outside {
        functions: outside_functions(engine),
        prefixes: outside_prefixes(engine),
        sql_text: sql_text_functions(engine),
        sql_text_prefixes: sql_text_prefixes(engine),
        any_part: outside_any_part(engine),
        linked_servers: engine == "sqlserver",
        links: engine == "oracle",
    };
    statements
        .iter()
        .find_map(|statement| match statement.visit(&mut visitor) {
            ControlFlow::Break(reason) => Some(reason),
            ControlFlow::Continue(()) => None,
        })
}

struct Outside {
    functions: &'static [&'static str],
    prefixes: &'static [&'static str],
    sql_text: &'static [&'static str],
    sql_text_prefixes: &'static [&'static str],
    any_part: &'static [&'static str],
    linked_servers: bool,
    links: bool,
}

impl Outside {
    fn check(&self, name: &ObjectName) -> ControlFlow<String> {
        let parts: Vec<String> = name
            .0
            .iter()
            .filter_map(|part| part.as_ident())
            .map(|ident| ident.value.to_ascii_lowercase())
            .collect();
        // Oracle: any part with `@` names a database link.
        if self.links
            && let Some(part) = parts.iter().find(|part| part.contains('@'))
        {
            return ControlFlow::Break(format!(
                "{part} names a database link (a name with @), which runs on another database"
            ));
        }
        // Names refused wherever they appear (Oracle packages and URI types).
        if let Some(part) = parts
            .iter()
            .find(|part| self.any_part.contains(&part.as_str()))
        {
            return ControlFlow::Break(format!(
                "{part} reaches outside the database (files, other servers, the session or the server)"
            ));
        }
        let Some(last) = parts.last() else {
            return ControlFlow::Continue(());
        };
        let named = |names: &[&str], prefixes: &[&str]| {
            names.contains(&last.as_str()) || prefixes.iter().any(|p| last.starts_with(p))
        };
        if named(self.sql_text, self.sql_text_prefixes) {
            return ControlFlow::Break(format!(
                "{last}() runs SQL given as text, which this check cannot read"
            ));
        }
        if named(self.functions, self.prefixes) {
            return ControlFlow::Break(format!(
                "{last}() reaches outside the database (files, other servers, the session or the server)"
            ));
        }
        ControlFlow::Continue(())
    }

    /// A single identifier standing on its own (not part of an [`ObjectName`]): a bare column-like
    /// reference, or the root of a field access. Oracle writes `UTL_HTTP.request(…).x` with the
    /// package as this root and only `request` as the inner function's name, so the package name is
    /// caught here; and an identifier with `@` names a database link.
    fn check_ident(&self, value: &str) -> ControlFlow<String> {
        let lower = value.to_ascii_lowercase();
        if self.links && lower.contains('@') {
            return ControlFlow::Break(format!(
                "{lower} names a database link (a name with @), which runs on another database"
            ));
        }
        if self.any_part.contains(&lower.as_str()) {
            return ControlFlow::Break(format!(
                "{lower} reaches outside the database (files, other servers, the session or the server)"
            ));
        }
        ControlFlow::Continue(())
    }
}

impl Visitor for Outside {
    type Break = String;

    fn pre_visit_relation(&mut self, relation: &ObjectName) -> ControlFlow<String> {
        if self.linked_servers && relation.0.len() >= 4 {
            return ControlFlow::Break(format!(
                "{relation} names another server (a linked server)"
            ));
        }
        // `FROM read_csv('…')` is a relation with arguments.
        self.check(relation)
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<String> {
        match expr {
            Expr::Function(function) => self.check(&function.name),
            // A bare package root (`UTL_HTTP.request(…).x`), a sequence over a link
            // (`seq@link.nextval`) or a bare linked name.
            Expr::Identifier(ident) => self.check_ident(&ident.value),
            Expr::CompoundIdentifier(idents) => {
                for ident in idents {
                    self.check_ident(&ident.value)?;
                }
                ControlFlow::Continue(())
            }
            _ => ControlFlow::Continue(()),
        }
    }
}

fn check_query(query: &Query) -> Result<(), String> {
    if !query.locks.is_empty() {
        return Err("SELECT … FOR UPDATE/SHARE locks rows".into());
    }
    if let Some(with) = &query.with {
        for cte in &with.cte_tables {
            check_query(&cte.query)?;
        }
    }
    check_set_expr(&query.body)
}

fn check_set_expr(body: &SetExpr) -> Result<(), String> {
    match body {
        SetExpr::Select(select) => {
            if select.into.is_some() {
                return Err("SELECT … INTO creates a table".into());
            }
            Ok(())
        }
        SetExpr::Query(query) => check_query(query),
        SetExpr::SetOperation { left, right, .. } => {
            check_set_expr(left)?;
            check_set_expr(right)
        }
        SetExpr::Values(_) | SetExpr::Table(_) => Ok(()),
        SetExpr::Insert(_) | SetExpr::Update(_) | SetExpr::Delete(_) | SetExpr::Merge(_) => {
            Err("contains a write".into())
        }
    }
}

/// What asks an engine for the estimated plan of an agent's write (ADR-071, point 9's note,
/// SDB-638): the one exception the agents' read barrier makes for a write, and only for one that
/// already passed every barrier of [`check_agent_write`](crate::write::check_agent_write). The
/// text around the statement is written here, never taken from the agent: no option, no
/// `ANALYZE`, nothing that executes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WriteEstimatePlan {
    /// `EXPLAIN (FORMAT JSON)` and the statement, sent inside `BEGIN READ ONLY` with a
    /// `statement_timeout` and always rolled back (`readonly.rs`).
    Postgres(String),
    /// The statement alone, compiled under `SHOWPLAN_XML` by the driver's estimated plan request
    /// (`PlanMode::Estimated`), under which nothing runs. It ends in `;`, which SQL Server's
    /// `MERGE` requires.
    Sqlserver(String),
}

/// Whether the agents' read barrier asks `engine` for the estimated plan of the write `sql`, on a
/// connection that lets agents call `functions` (ADR-072), and with what. Only PostgreSQL and SQL
/// Server (ADR-071, point 9's note: the only engines where that plan runs inside the read barrier,
/// changes nothing and carries a usable figure), only a statement that passes
/// [`check_agent_write`](crate::write::check_agent_write) as it is, and only one `INSERT`,
/// `UPDATE`, `DELETE` or `MERGE`: no DDL, no `WITH` around a write, no `EXPLAIN` of the agent's
/// own. Nothing is sent when it refuses.
pub(crate) fn classify_write_estimate(
    dialect: &dyn spelaion_driver_api::Dialect,
    sql: &str,
    functions: &crate::AgentFunctions,
) -> Result<WriteEstimatePlan, crate::ReadError> {
    use crate::ReadError;
    use crate::write::WriteError;
    let engine = dialect.name();
    if !matches!(engine, "postgres" | "sqlserver") {
        return Err(ReadError::Unsupported(format!(
            "{engine}: the estimated plan of a write is only asked of PostgreSQL and SQL Server"
        )));
    }
    let sql = sql.trim().trim_end_matches(';').trim();
    crate::write::check_agent_write(dialect, sql, functions).map_err(|error| match error {
        WriteError::FunctionNotListed(reason) => ReadError::FunctionNotListed(reason),
        WriteError::Rejected(reason) => ReadError::Rejected(reason),
        other @ (WriteError::Timeout(_) | WriteError::Database(_) | WriteError::Unsupported(_)) => {
            ReadError::Rejected(other.to_string())
        }
    })?;
    let statements = Parser::parse_sql(sql_dialect(engine).as_ref(), sql)
        .map_err(|e| ReadError::Rejected(format!("the statement could not be read: {e}")))?;
    match statements.as_slice() {
        [
            Statement::Insert(_)
            | Statement::Update(_)
            | Statement::Delete(_)
            | Statement::Merge(_),
        ] => {}
        _ => {
            return Err(ReadError::Rejected(
                "only the plan of one INSERT, UPDATE, DELETE or MERGE is estimated".into(),
            ));
        }
    }
    // A new line before what follows the statement: a `--` comment at its end stays a comment.
    Ok(match engine {
        "postgres" => WriteEstimatePlan::Postgres(format!("EXPLAIN (FORMAT JSON)\n{sql}")),
        _ => WriteEstimatePlan::Sqlserver(format!("{sql}\n;")),
    })
}

/// Counts statements in the tree: the first is the statement itself; any other is nested.
struct NestedStatements {
    seen: usize,
}

impl Visitor for NestedStatements {
    type Break = String;

    fn pre_visit_statement(&mut self, statement: &Statement) -> ControlFlow<String> {
        self.seen += 1;
        let is_explained_query = self.seen == 2 && matches!(statement, Statement::Query(_));
        if self.seen > 1 && !is_explained_query {
            return ControlFlow::Break(kind_name(statement));
        }
        ControlFlow::Continue(())
    }
}

/// Short name of the statement kind (`INSERT`, `DROP`…), for messages.
fn kind_name(statement: &Statement) -> String {
    let text = statement.to_string();
    let words: Vec<&str> = text.split_whitespace().take(2).collect();
    match words.as_slice() {
        [first, second]
            if ["CREATE", "DROP", "ALTER"].contains(&first.to_ascii_uppercase().as_str()) =>
        {
            format!(
                "{} {}",
                first.to_ascii_uppercase(),
                second.to_ascii_uppercase()
            )
        }
        [first, ..] => first.to_ascii_uppercase(),
        [] => "unknown".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pg(sql: &str) -> Result<ReadKind, String> {
        classify_read_only("postgres", sql)
    }

    #[test]
    fn plain_reads_are_allowed() {
        for sql in [
            "select 1",
            "SELECT * FROM orders o JOIN customer c ON c.id = o.customer_id WHERE o.total > 10 ORDER BY 1 LIMIT 5",
            "with recent as (select * from orders where created > now() - interval '1 day') select count(*) from recent",
            "values (1), (2)",
            "select 1 union all select 2",
            "select (select max(id) from orders), exists (select 1 from customer)",
        ] {
            assert_eq!(pg(sql), Ok(ReadKind::Query), "{sql}");
        }
        assert_eq!(pg("explain select * from orders"), Ok(ReadKind::Explain));
        assert_eq!(pg("explain (format json) select 1"), Ok(ReadKind::Explain));
        assert_eq!(pg("show search_path"), Ok(ReadKind::Show));
        assert_eq!(
            classify_read_only("sqlite", "select * from t limit 3"),
            Ok(ReadKind::Query)
        );
    }

    #[test]
    fn mysql_executable_comment_marker_check_is_conservative() {
        for sql in [
            "select 1 /*!99999 + 1 */",
            "explain select 1 /*M!100000 + 1 */",
            "show tables /*m!100000 */",
            "select 1 /*M! , get_lock('agent_comment_test', 0) */",
            "select '/*!'",
        ] {
            let err = reject_mysql_executable_comments("mysql", sql).unwrap_err();
            assert!(err.contains("executable comment"), "{sql}: {err}");
        }
        assert_eq!(
            reject_mysql_executable_comments("mysql", "select 1 /* ordinary comment */"),
            Ok(())
        );
        assert_eq!(
            classify_read_only("postgres", "select '/*!'"),
            Ok(ReadKind::Query)
        );
    }

    #[test]
    fn writes_and_ddl_are_rejected() {
        for sql in [
            "insert into t values (1)",
            "update t set a = 1",
            "delete from t",
            "drop table t",
            "create table t (a int)",
            "alter table t add column b int",
            "truncate t",
            "grant select on t to bob",
            "copy t to '/tmp/x'",
            "vacuum",
            "set transaction read write",
            "set default_transaction_read_only = off",
            "begin",
            "commit",
            "call do_stuff()",
        ] {
            assert!(pg(sql).is_err(), "should reject: {sql}");
        }
    }

    #[test]
    fn classic_traps_are_caught() {
        // EXPLAIN ANALYZE runs the statement, in both forms.
        assert!(
            pg("explain analyze delete from t")
                .unwrap_err()
                .contains("ANALYZE")
        );
        assert!(
            pg("explain analyze select 1")
                .unwrap_err()
                .contains("ANALYZE")
        );
        assert!(
            pg("explain (analyze) select 1")
                .unwrap_err()
                .contains("ANALYZE")
        );
        assert!(
            pg("explain (analyze true, buffers) select 1")
                .unwrap_err()
                .contains("ANALYZE")
        );
        assert_eq!(
            pg("explain (analyze false) select 1"),
            Ok(ReadKind::Explain)
        );
        // A WITH can hide a write.
        assert!(pg("with d as (delete from t returning *) select * from d").is_err());
        assert!(pg("with u as (update t set a = 1 returning *) select 1").is_err());
        // SELECT INTO creates a table; FOR UPDATE locks rows.
        assert!(pg("select * into copy from t").is_err());
        assert!(pg("select * from t for update").is_err());
        // Several statements.
        assert!(
            pg("select 1; delete from t")
                .unwrap_err()
                .contains("one statement")
        );
        // Whatever is not understood does not pass.
        assert!(pg("selec 1").is_err());
        // `TABLE t` is a read, but sqlparser does not understand it: rejected (the safe choice).
        assert!(pg("table orders").is_err());
        assert!(classify_read_only("sqlite", "pragma journal_mode = delete").is_err());
        assert!(classify_read_only("sqlite", "attach 'x.db' as x").is_err());
    }

    #[test]
    fn each_engine_reads_in_its_own_dialect() {
        for (engine, sql) in [
            ("mysql", "select `name` from `products` limit 3"),
            ("mysql", "show tables"),
            ("mysql", "show create table products"),
            ("mysql", "explain format=json select 1"),
            ("sqlserver", "select top 5 [name] from dbo.products"),
            ("sqlserver", "select * from spelaion.dbo.products"),
            ("duckdb", "select * from range(10) t(i)"),
            ("duckdb", "explain select 1"),
        ] {
            assert!(classify_read_only(engine, sql).is_ok(), "{engine}: {sql}");
        }
    }

    #[test]
    fn functions_that_reach_outside_are_refused() {
        for (engine, sql) in [
            ("postgres", "select pg_read_file('/etc/passwd')"),
            (
                "postgres",
                "select * from dblink('host=x', 'select 1') as t(a int)",
            ),
            ("postgres", "select set_config('role', 'admin', false)"),
            ("postgres", "select PG_TERMINATE_BACKEND(42)"),
            ("postgres", "select pg_catalog.pg_ls_dir('.')"),
            ("postgres", "select (select pg_advisory_lock(1))"),
            // RisingWave (SDB-302): other servers, buckets and a remote service.
            (
                "postgres",
                "select * from postgres_query('h', '5432', 'u', 'p', 'd', 'delete from t')",
            ),
            (
                "postgres",
                "select * from rw_catalog.mysql_query('h', '3306', 'u', 'p', 'd', 'select 1')",
            ),
            (
                "postgres",
                "with f as (select * from FILE_SCAN('parquet', 's3', 'r', 'k', 's', 's3://b/x')) select count(*) from f",
            ),
            (
                "postgres",
                "select id from t where openai_embedding('{}'::jsonb, name) is not null",
            ),
            ("sqlite", "select load_extension('x')"),
            ("mysql", "select load_file('/etc/passwd')"),
            ("mysql", "select get_lock('x', 10)"),
            (
                "sqlserver",
                "select * from openrowset('SQLNCLI', 'server=x', 'select 1')",
            ),
            ("sqlserver", "select * from openquery(other, 'select 1')"),
            ("sqlserver", "select * from other.spelaion.dbo.products"),
            ("duckdb", "select * from read_csv('/etc/passwd')"),
            ("duckdb", "select getenv('HOME')"),
            ("duckdb", "select count(*) from glob('*')"),
        ] {
            let err = classify_read_only(engine, sql).unwrap_err();
            assert!(
                err.contains("outside the database") || err.contains("another server"),
                "{engine}: {sql}: {err}"
            );
        }
        // The same names as plain columns or tables are fine.
        assert!(classify_read_only("duckdb", "select glob from files").is_ok());
        assert!(classify_read_only("mysql", "select * from load_file_log").is_ok());
    }
    #[test]
    fn session_setup_allows_reads_and_listed_settings() {
        for (engine, sql) in [
            ("postgres", "SET search_path TO app, public"),
            ("postgres", "set search_path = \"App\", public"),
            ("postgres", "SET SESSION search_path TO app"),
            ("postgres", "SET LOCAL search_path TO app"),
            ("postgres", "SET TIME ZONE 'UTC'"),
            ("postgres", "SET timezone = 'Europe/Madrid'"),
            ("postgres", "SET DateStyle = ISO"),
            ("postgres", "SET statement_timeout = '5s'"),
            ("postgres", "SET lock_timeout = 5000"),
            ("postgres", "SET extra_float_digits = -1"),
            ("postgres", "SET ROLE reporting"),
            (
                "postgres",
                "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ",
            ),
            (
                "postgres",
                "SET SESSION CHARACTERISTICS AS TRANSACTION ISOLATION LEVEL SERIALIZABLE",
            ),
            ("postgres", "select current_schema()"),
            ("postgres", "show search_path"),
            ("mysql", "USE shop"),
            ("mysql", "SET time_zone = '+00:00'"),
            ("mysql", "SET SESSION time_zone = '+00:00'"),
            ("mysql", "SET @@session.time_zone = '+00:00'"),
            ("mysql", "SET @@time_zone = '+00:00'"),
            ("mysql", "SET time_zone = '+00:00', lc_time_names = 'es_ES'"),
            (
                "mysql",
                "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED",
            ),
            ("mysql", "SET ROLE reporting"),
            ("mysql", "select 1"),
            ("sqlserver", "SET DATEFORMAT dmy"),
            ("sqlserver", "SET LANGUAGE us_english"),
            ("sqlserver", "SET LOCK_TIMEOUT 5000"),
            ("sqlserver", "SET NOCOUNT ON"),
            ("sqlserver", "USE shop"),
            ("sqlserver", "SET TRANSACTION ISOLATION LEVEL SNAPSHOT"),
            ("duckdb", "SET schema = 'app'"),
            ("duckdb", "SET search_path = 'app,main'"),
            ("duckdb", "SET TimeZone = 'UTC'"),
            ("duckdb", "USE memory"),
            ("sqlite", "select 1"),
        ] {
            assert_eq!(
                classify_session_setup(engine, sql),
                Ok(()),
                "{engine}: {sql}"
            );
        }
    }

    #[test]
    fn session_setup_refuses_writes_and_what_loosens_read_only() {
        for (engine, sql) in [
            // Writes, whatever their shape.
            ("postgres", "insert into audit values (1)"),
            ("postgres", "update t set a = 1"),
            ("postgres", "delete from t"),
            ("postgres", "create temp table t (a int)"),
            ("postgres", "create table t (a int)"),
            ("postgres", "drop table t"),
            ("postgres", "truncate t"),
            (
                "postgres",
                "with x as (delete from t returning *) select * from x",
            ),
            ("postgres", "select * into t2 from t"),
            ("postgres", "select * from t for update"),
            ("postgres", "copy t to '/tmp/x'"),
            ("postgres", "do $$ begin delete from t; end $$"),
            ("postgres", "call purge()"),
            ("postgres", "grant all on t to public"),
            ("postgres", "begin"),
            ("postgres", "commit"),
            ("postgres", "explain analyze delete from t"),
            // Several statements in one, so a write cannot ride along.
            ("postgres", "set search_path to app; drop table t"),
            // Settings that loosen read-only mode.
            ("postgres", "SET default_transaction_read_only = off"),
            ("postgres", "set transaction_read_only = off"),
            (
                "postgres",
                "SET SESSION default_transaction_read_only TO false",
            ),
            (
                "postgres",
                "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
            ),
            ("postgres", "SET TRANSACTION READ WRITE"),
            (
                "postgres",
                "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE, READ WRITE",
            ),
            ("postgres", "SET TRANSACTION SNAPSHOT '00000003-0000001B-1'"),
            ("postgres", "set session_replication_role = replica"),
            ("postgres", "RESET ALL"),
            ("postgres", "reset default_transaction_read_only"),
            ("postgres", "SET SESSION AUTHORIZATION admin"),
            (
                "postgres",
                "select set_config('default_transaction_read_only', 'off', false)",
            ),
            ("postgres", "select pg_advisory_lock(1)"),
            // Values that run something.
            ("postgres", "SET search_path TO (select 'app')"),
            ("postgres", "SET timezone = current_setting('x')"),
            ("postgres", "SET TIME ZONE (select 'UTC')"),
            // Settings that are not on the list, and unknown ones.
            ("postgres", "SET work_mem_x = 1"),
            ("postgres", "SET my.custom = 'x'"),
            ("postgres", "SET hivevar:x = 1"),
            ("postgres", "USE shop"),
            // MySQL: global scope, user variables, parsing settings, executable comments.
            ("mysql", "SET GLOBAL time_zone = '+00:00'"),
            ("mysql", "SET @@global.time_zone = '+00:00'"),
            ("mysql", "SET @x = (SELECT 1)"),
            ("mysql", "SET @x = 1"),
            ("mysql", "SET sql_mode = ''"),
            ("mysql", "SET time_zone = '+00:00', sql_mode = ''"),
            ("mysql", "SET time_zone = '+00:00', GLOBAL wait_timeout = 1"),
            ("mysql", "SET NAMES utf8mb4"),
            ("mysql", "SET SESSION TRANSACTION READ WRITE"),
            ("mysql", "SET transaction_read_only = 0"),
            ("mysql", "SET @@session.transaction_read_only = 0"),
            ("mysql", "SET autocommit = 0"),
            ("mysql", "/*!50000 DELETE FROM t */"),
            ("mysql", "SET time_zone = '+00:00' /*!, sql_mode = '' */"),
            ("mysql", "insert into t values (1)"),
            ("mysql", "select get_lock('x', 1)"),
            // SQL Server: options that write or change parsing.
            ("sqlserver", "SET IDENTITY_INSERT dbo.t ON"),
            ("sqlserver", "SET QUOTED_IDENTIFIER OFF"),
            ("sqlserver", "SET IMPLICIT_TRANSACTIONS ON"),
            ("sqlserver", "SET ROLE x"),
            ("sqlserver", "EXECUTE AS USER = 'dbo'"),
            ("sqlserver", "exec sp_configure 'x', 1"),
            ("sqlserver", "delete from t"),
            // T-SQL needs no `;` between statements: a write cannot hide after a setting.
            ("sqlserver", "SET NOCOUNT ON DELETE FROM t"),
            ("sqlserver", "SET LANGUAGE us_english\nDROP TABLE t"),
            ("postgres", "SET search_path TO app DELETE FROM t"),
            // DuckDB: external access and engine-wide settings.
            ("duckdb", "SET enable_external_access = true"),
            ("duckdb", "SET GLOBAL schema = 'x'"),
            ("duckdb", "SET memory_limit = '1GB'"),
            ("duckdb", "attach 'x.db' as x"),
            ("duckdb", "install httpfs"),
            ("duckdb", "create table t (a int)"),
            // SQLite: pragmas, attachments.
            ("sqlite", "pragma query_only = 0"),
            ("sqlite", "attach 'x.db' as x"),
            ("sqlite", "USE main"),
            ("sqlite", "insert into t values (1)"),
            // Nothing, or something that does not parse.
            ("postgres", ""),
            ("postgres", "SET SCHEMA 'app'"),
            ("postgres", "this is not sql"),
        ] {
            assert!(
                classify_session_setup(engine, sql).is_err(),
                "{engine}: {sql} should be refused"
            );
        }
    }

    #[test]
    fn session_setup_refusals_say_why() {
        let err = classify_session_setup("postgres", "delete from t").unwrap_err();
        assert!(err.contains("only reads and session settings"), "{err}");
        let err = classify_session_setup("postgres", "SET default_transaction_read_only = off")
            .unwrap_err();
        assert!(err.contains("allow list"), "{err}");
    }

    #[test]
    fn read_only_connections_run_reads_settings_and_transaction_control() {
        for (engine, sql) in [
            ("postgres", "select 1"),
            ("postgres", "  SeLeCt * FROM orders -- the rest"),
            ("postgres", "/* a comment */ select 1"),
            ("postgres", "-- only a comment"),
            (
                "postgres",
                "with recent as (select * from orders) select count(*) from recent",
            ),
            ("postgres", "explain select * from orders"),
            ("postgres", "show search_path"),
            ("postgres", "set search_path to app, public"),
            ("postgres", "SET statement_timeout = 5000"),
            ("postgres", "SET ROLE reporting"),
            ("postgres", "begin"),
            ("postgres", "BEGIN READ ONLY"),
            ("postgres", "begin isolation level serializable"),
            (
                "postgres",
                "start transaction isolation level repeatable read, read only",
            ),
            ("postgres", "commit"),
            ("postgres", "COMMIT AND CHAIN"),
            ("postgres", "rollback"),
            ("postgres", "savepoint before_reads"),
            ("postgres", "rollback to savepoint before_reads"),
            ("postgres", "release savepoint before_reads"),
            ("postgres", "set transaction read only"),
            ("postgres", "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE"),
            ("mysql", "select * from orders limit 5"),
            ("mysql", "show tables"),
            ("mysql", "use shop"),
            ("mysql", "set time_zone = '+00:00'"),
            (
                "mysql",
                "SET SESSION TRANSACTION ISOLATION LEVEL READ COMMITTED",
            ),
            ("mysql", "start transaction"),
            ("mysql", "START TRANSACTION READ ONLY"),
            ("mysql", "commit"),
            ("mysql", "rollback"),
            ("sqlserver", "SELECT TOP 5 * FROM dbo.orders"),
            ("sqlserver", "SELECT 1; SELECT 2"),
            ("sqlserver", "USE master"),
            ("sqlserver", "SET NOCOUNT ON"),
            ("sqlserver", "BEGIN TRANSACTION"),
            ("sqlserver", "COMMIT"),
            ("sqlserver", "ROLLBACK TRANSACTION"),
            ("duckdb", "select 42"),
            ("duckdb", "use memory"),
            ("duckdb", "begin transaction"),
            ("sqlite", "select * from t"),
            ("sqlite", "begin"),
            ("sqlite", "commit"),
        ] {
            assert_eq!(
                classify_read_only_connection(engine, sql),
                Ok(()),
                "{engine}: {sql}"
            );
        }
    }

    #[test]
    fn read_only_connections_refuse_writes_however_they_are_written() {
        for (engine, sql) in [
            // Writes, in odd casing and behind comments.
            ("postgres", "insert into t values (1)"),
            ("postgres", "DeLeTe FrOm t WhErE id = 1"),
            ("postgres", "/* select */ delete from t where id = 1"),
            ("postgres", "-- select 1\nupdate t set a = 1 where id = 1"),
            (
                "postgres",
                "merge into t using s on t.id = s.id when matched then delete",
            ),
            ("postgres", "create temp table t (a int)"),
            ("postgres", "create table t (a int)"),
            ("postgres", "alter table t add column b int"),
            ("postgres", "drop table t"),
            ("postgres", "truncate t"),
            ("postgres", "grant all on t to public"),
            ("postgres", "comment on table t is 'x'"),
            // Data-modifying CTEs, SELECT … INTO and locking reads.
            (
                "postgres",
                "with d as (delete from t returning *) select * from d",
            ),
            (
                "postgres",
                "WITH u AS (UPDATE t SET a = 1 RETURNING *) SELECT 1",
            ),
            (
                "postgres",
                "with i as (insert into t values (1) returning *) select * from i",
            ),
            ("postgres", "select * into t2 from t"),
            ("postgres", "select * from t for update"),
            ("postgres", "explain analyze delete from t"),
            ("postgres", "EXPLAIN (ANALYZE) SELECT 1"),
            ("postgres", "explain delete from t"),
            // Statements that run other statements, or write elsewhere.
            ("postgres", "do $$ begin delete from t; end $$"),
            ("postgres", "call purge()"),
            ("postgres", "prepare p as delete from t"),
            ("postgres", "execute p"),
            ("postgres", "copy t from stdin"),
            ("postgres", "copy t to '/tmp/x'"),
            ("postgres", "lock table t"),
            ("postgres", "vacuum t"),
            ("postgres", "notify channel"),
            ("postgres", "select pg_terminate_backend(1)"),
            (
                "postgres",
                "select dblink_exec('dbname=x', 'delete from t')",
            ),
            ("postgres", "select lo_import('/etc/passwd')"),
            ("postgres", "select pg_advisory_lock(1)"),
            // RisingWave's table functions that reach other servers, buckets and services.
            (
                "postgres",
                "select * from postgres_query('h', '5432', 'u', 'p', 'd', 'delete from t')",
            ),
            (
                "postgres",
                "SELECT * FROM MYSQL_QUERY('h', '3306', 'u', 'p', 'd', 'delete from t')",
            ),
            (
                "postgres",
                "select count(*) from file_scan('parquet', 's3', 'r', 'k', 's', 's3://b/x')",
            ),
            (
                "postgres",
                "select openai_embedding('{\"model\": \"m\"}'::jsonb, secret) from t",
            ),
            // Turning read-only mode off, in every spelling.
            ("postgres", "begin read write"),
            ("postgres", "START TRANSACTION READ WRITE"),
            ("postgres", "begin isolation level serializable, read write"),
            (
                "postgres",
                "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
            ),
            ("postgres", "set transaction read write"),
            ("postgres", "SET TRANSACTION SNAPSHOT '00000003-0000001B-1'"),
            ("postgres", "SET default_transaction_read_only = off"),
            ("postgres", "set default_transaction_read_only to default"),
            (
                "postgres",
                "SET SESSION default_transaction_read_only TO false",
            ),
            ("postgres", "set transaction_read_only = off"),
            ("postgres", "RESET ALL"),
            ("postgres", "reset default_transaction_read_only"),
            ("postgres", "DISCARD ALL"),
            (
                "postgres",
                "select set_config('default_transaction_read_only', 'off', false)",
            ),
            ("postgres", "SET SESSION AUTHORIZATION admin"),
            ("postgres", "prepare transaction 'x'"),
            ("postgres", "commit prepared 'x'"),
            // Several statements in one span, or one that does not parse.
            ("postgres", "select 1; delete from t"),
            ("postgres", "begin; delete from t; commit"),
            ("postgres", "this is not sql"),
            ("postgres", "TABLE t"),
            // MySQL: executable comments, files, locks and READ WRITE.
            ("mysql", "/*!50000 DELETE FROM t */"),
            ("mysql", "select 1 /*!, (select sleep(1)) */"),
            ("mysql", "select 1 /*M!100000 , 2 */"),
            ("mysql", "SELECT * FROM t INTO OUTFILE '/tmp/x'"),
            ("mysql", "select 1 into @x"),
            ("mysql", "select * from t for update"),
            ("mysql", "replace into t values (1)"),
            (
                "mysql",
                "insert into t values (1) on duplicate key update a = 1",
            ),
            ("mysql", "load data infile '/tmp/x' into table t"),
            ("mysql", "lock tables t write"),
            ("mysql", "START TRANSACTION READ WRITE"),
            ("mysql", "SET SESSION TRANSACTION READ WRITE"),
            ("mysql", "set transaction read write"),
            ("mysql", "SET transaction_read_only = 0"),
            ("mysql", "SET @@session.transaction_read_only = OFF"),
            ("mysql", "set session tx_read_only = 0"),
            ("mysql", "SET GLOBAL read_only = 0"),
            ("mysql", "SET sql_mode = ''"),
            ("mysql", "set autocommit = 0"),
            ("mysql", "select get_lock('x', 1)"),
            ("mysql", "call purge()"),
            ("mysql", "xa start 'x'"),
            // SQL Server: a write hidden in a batch after a read, blocks and dynamic SQL.
            ("sqlserver", "SELECT 1; DELETE FROM t"),
            ("sqlserver", "SELECT 1\nDELETE FROM t"),
            ("sqlserver", "SELECT * FROM t DELETE FROM t WHERE id = 1"),
            ("sqlserver", "SELECT 1\nUPDATE t SET a = 1 WHERE id = 1"),
            ("sqlserver", "SET NOCOUNT ON DELETE FROM t"),
            ("sqlserver", "BEGIN DELETE FROM t END"),
            (
                "sqlserver",
                "BEGIN TRY DELETE FROM t END TRY BEGIN CATCH SELECT 1 END CATCH",
            ),
            ("sqlserver", "IF 1 = 1 DELETE FROM t"),
            ("sqlserver", "exec sp_who"),
            ("sqlserver", "EXEC('DELETE FROM t')"),
            ("sqlserver", "EXECUTE AS USER = 'dbo'"),
            ("sqlserver", "SELECT * INTO #copy FROM t"),
            ("sqlserver", "select * from srv.shop.dbo.t"),
            (
                "sqlserver",
                "select * from openrowset('SQLNCLI', 'x', 'select 1')",
            ),
            (
                "sqlserver",
                "update t set a = 1 output inserted.* where id = 1",
            ),
            ("sqlserver", "SET IMPLICIT_TRANSACTIONS ON"),
            ("sqlserver", "SET QUOTED_IDENTIFIER OFF"),
            ("sqlserver", "SET IDENTITY_INSERT dbo.t ON"),
            ("sqlserver", "TRUNCATE TABLE t"),
            ("sqlserver", "drop table t"),
            ("sqlserver", "BEGIN DISTRIBUTED TRANSACTION"),
            ("sqlserver", "bulk insert t from 'c:/x.csv'"),
            // DuckDB and SQLite: files, attachments, pragmas.
            ("duckdb", "attach 'x.db' as x"),
            ("duckdb", "copy t to 'x.csv'"),
            ("duckdb", "install httpfs"),
            ("duckdb", "SET enable_external_access = true"),
            ("duckdb", "checkpoint"),
            ("duckdb", "create table t (a int)"),
            ("sqlite", "pragma query_only = 0"),
            ("sqlite", "attach 'x.db' as x"),
            ("sqlite", "vacuum"),
            ("sqlite", "begin exclusive"),
            ("sqlite", "insert or replace into t values (1)"),
        ] {
            assert!(
                classify_read_only_connection(engine, sql).is_err(),
                "{engine}: {sql} should be refused"
            );
        }
    }

    #[test]
    fn read_only_connection_refusals_say_why() {
        let err = classify_read_only_connection("postgres", "delete from t").unwrap_err();
        assert!(err.contains("DELETE is not a read"), "{err}");
        let err = classify_read_only_connection(
            "postgres",
            "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
        )
        .unwrap_err();
        assert!(err.contains("more than this session's settings"), "{err}");
        let err = classify_read_only_connection("mysql", "/*!50000 DELETE FROM t */").unwrap_err();
        assert!(err.contains("executable comment"), "{err}");
        let err = classify_read_only_connection("postgres", "this is not sql").unwrap_err();
        assert!(err.contains("could not parse"), "{err}");
    }

    /// Every PostgreSQL function the agents' barrier refuses by name (SDB-115), with arguments
    /// that make each call valid, and the word its refusal must name.
    const PG_REFUSED_CALLS: &[(&str, &str)] = &[
        // SQL given as text: what runs inside is never seen by the check.
        (
            "query_to_xml('select pg_terminate_backend(pid) from pg_stat_activity where pid <> pg_backend_pid()', true, true, '')",
            "query_to_xml",
        ),
        (
            "query_to_xml('select pg_read_file(''/etc/passwd'')', true, true, '')",
            "query_to_xml",
        ),
        (
            "query_to_xmlschema('select 1', true, true, '')",
            "query_to_xmlschema",
        ),
        (
            "query_to_xml_and_xmlschema('select 1', true, true, '')",
            "query_to_xml_and_xmlschema",
        ),
        ("cursor_to_xml('c', 1, true, true, '')", "cursor_to_xml"),
        (
            "cursor_to_xmlschema('c', true, true, '')",
            "cursor_to_xmlschema",
        ),
        (
            "ts_stat('select set_config(''search_path'', ''evil'', false)::tsvector')",
            "ts_stat",
        ),
        (
            "ts_rewrite('a'::tsquery, 'select pg_reload_conf()')",
            "ts_rewrite",
        ),
        ("crosstab('select 1, 2, 3')", "crosstab"),
        ("crosstab3('select 1, 2, 3')", "crosstab3"),
        ("connectby('t', 'id', 'parent', '1', 0)", "connectby"),
        ("xpath_table('id', 'x', 't', '/a', 'true')", "xpath_table"),
        // Names the list did not have.
        ("dblink_open('c', 'select 1')", "dblink_open"),
        ("dblink_fetch('c', 1)", "dblink_fetch"),
        ("dblink_get_result('c')", "dblink_get_result"),
        ("dblink_close('c')", "dblink_close"),
        ("pg_advisory_unlock(1)", "pg_advisory_unlock"),
        ("pg_advisory_unlock_shared(1)", "pg_advisory_unlock_shared"),
        ("pg_advisory_unlock_all()", "pg_advisory_unlock_all"),
        ("pg_switch_wal()", "pg_switch_wal"),
        ("pg_create_restore_point('x')", "pg_create_restore_point"),
        ("pg_promote()", "pg_promote"),
        ("pg_wal_replay_pause()", "pg_wal_replay_pause"),
        ("pg_wal_replay_resume()", "pg_wal_replay_resume"),
        ("pg_stat_reset()", "pg_stat_reset"),
        ("pg_stat_reset_shared('bgwriter')", "pg_stat_reset_shared"),
        (
            "pg_stat_reset_single_table_counters(1)",
            "pg_stat_reset_single_table_counters",
        ),
        ("pg_drop_replication_slot('s')", "pg_drop_replication_slot"),
        (
            "pg_create_physical_replication_slot('s')",
            "pg_create_physical_replication_slot",
        ),
        (
            "pg_create_logical_replication_slot('s', 'pgoutput')",
            "pg_create_logical_replication_slot",
        ),
        (
            "pg_replication_origin_create('o')",
            "pg_replication_origin_create",
        ),
        (
            "pg_replication_origin_drop('o')",
            "pg_replication_origin_drop",
        ),
        ("pg_backup_start('x')", "pg_backup_start"),
        ("pg_backup_stop()", "pg_backup_stop"),
        ("pg_file_write('x', 'y', false)", "pg_file_write"),
        ("pg_file_unlink('x')", "pg_file_unlink"),
        ("pg_file_rename('x', 'y')", "pg_file_rename"),
        (
            "pg_logical_emit_message(false, 'p', 'm')",
            "pg_logical_emit_message",
        ),
    ];

    #[test]
    fn postgres_functions_that_run_sql_or_reach_outside_are_refused_wherever_they_hide() {
        for (call, name) in PG_REFUSED_CALLS {
            for sql in [
                format!("select {call}"),
                format!("SELECT {}", call.to_uppercase()),
                format!("select pg_catalog.{call}"),
                format!("with x as (select {call} as v) select * from x"),
                format!("select * from orders where id in (select {call})"),
                format!("select (select {call}) as v"),
                format!("select * from {call} as f"),
                format!("explain select {call}"),
            ] {
                let err = pg(&sql).expect_err(&sql);
                assert!(err.contains(name), "{sql}: {err}");
                // The same refusal wherever the barrier applies.
                assert!(classify_session_setup("postgres", &sql).is_err(), "{sql}");
                assert!(
                    classify_read_only_connection("postgres", &sql).is_err(),
                    "{sql}"
                );
            }
        }
        let err = pg("select query_to_xml('select 1', true, true, '')").unwrap_err();
        assert!(err.contains("runs SQL given as text"), "{err}");
        let err = pg("select pg_switch_wal()").unwrap_err();
        assert!(err.contains("reaches outside"), "{err}");
    }

    #[test]
    fn unicode_escapes_are_refused_before_parsing() {
        for sql in [
            r#"select U&"pg_r\0065ad_file"('/etc/passwd')"#,
            r#"select U&"set_c\006Fnfig"('a', 'b', false)"#,
            r#"select u&"pg_backend_p\0069d"()"#,
            r#"select U&"query_to_xml"('select 1', true, true, '')"#,
            r#"with x as (select U&"pg_r\0065ad_file"('/etc/passwd') as v) select * from x"#,
            r#"select * from orders where id in (select U&"pg_backend_p\0069d"())"#,
            r#"select * from U&"pg_ls_\0064ir"('.') as f"#,
            r#"select * from U&"\006Frders""#,
            r"select U&'\0041'",
            r"select u&'d\0061ta'",
            r#"select 'a literal that holds u&"' as v"#,
            r#"explain select U&"pg_backend_p\0069d"()"#,
        ] {
            let err = pg(sql).expect_err(sql);
            assert!(err.contains("Unicode escapes"), "{sql}: {err}");
            assert!(classify_session_setup("postgres", sql).is_err(), "{sql}");
            assert!(
                classify_read_only_connection("postgres", sql).is_err(),
                "{sql}"
            );
            assert!(classify_read_only("duckdb", sql).is_err(), "duckdb: {sql}");
        }
        // Other engines have no such syntax: `u&` there is not an escape.
        assert_eq!(
            classify_read_only("mysql", "select 'u&''x' as v"),
            Ok(ReadKind::Query)
        );
        // An ampersand is still an operator.
        assert_eq!(pg("select 5 & 3"), Ok(ReadKind::Query));
        assert_eq!(
            pg("select u & 3 from (select 1 as u) s"),
            Ok(ReadKind::Query)
        );
    }

    #[test]
    fn explain_analyse_runs_the_statement_like_explain_analyze() {
        for sql in [
            "EXPLAIN (ANALYSE) SELECT 1",
            "explain (analyse true) select 1",
            "explain (format json, ANALYSE TRUE) select 1",
            "EXPLAIN (ANALYZE) SELECT 1",
        ] {
            let err = pg(sql).expect_err(sql);
            assert!(err.contains("ANALYZE"), "{sql}: {err}");
        }
        assert_eq!(
            pg("explain (analyse false) select 1"),
            Ok(ReadKind::Explain)
        );
        assert!(pg("explain analyse select 1").is_err());
    }

    /// ClickHouse's barrier is the session's `readonly` setting (ADR-020): it stops writes, not
    /// reads that reach files, URLs, buckets, other servers or programs, so those are refused
    /// here, by name, however they are spelled.
    #[test]
    fn clickhouse_reads_that_reach_outside_are_refused() {
        let ch = |sql: &str| classify_read_only("clickhouse", sql);
        for sql in [
            "select 1",
            "select number from system.numbers limit 10",
            "select count() from numbers(10)",
            "select * from `events` where id in (1, 2)",
            "show tables",
            "explain select 1",
            // The plan view's EXPLAIN (SDB-324): output options only.
            "EXPLAIN json = 1, indexes = 1, description = 1\nSELECT * FROM t",
            "explain plan json=1 select 1",
            "EXPLAIN header = 0 , actions = 1 SELECT 1",
        ] {
            assert!(ch(sql).is_ok(), "{sql}: {:?}", ch(sql));
        }
        // An EXPLAIN with output options is still only an EXPLAIN of a read.
        assert_eq!(
            ch("EXPLAIN json = 1 SELECT 1"),
            Ok(ReadKind::Explain),
            "the options do not change the kind"
        );
        for sql in [
            "EXPLAIN json = 1 INSERT INTO t VALUES (1)",
            "EXPLAIN json = 1 DROP TABLE t",
            "EXPLAIN json = 1 SELECT * FROM url('http://x/y.csv', CSV, 'a String')",
            "EXPLAIN json = 1 SELECT 1; DROP TABLE t",
            // Only the known options, only 0 or 1, nothing between them.
            "EXPLAIN json = 2 SELECT 1",
            "EXPLAIN json = 1, max_threads = 1 SELECT 1",
            "EXPLAIN json = 1, /* x */ indexes = 1 SELECT 1",
            "EXPLAIN json = 1, -- x\nindexes = 1 SELECT 1",
            "EXPLAIN PIPELINE json = 1 SELECT 1",
            "EXPLAIN json = 'yes' SELECT 1",
        ] {
            assert!(ch(sql).is_err(), "{sql} passed");
            // A read-only connection's barrier (ADR-053) reads it the same way.
            assert!(
                classify_read_only_connection("clickhouse", sql).is_err(),
                "{sql} passed the read-only connection"
            );
        }
        for sql in [
            "EXPLAIN json = 1, indexes = 1, description = 1\nSELECT * FROM t",
            "explain plan json=1 select 1",
        ] {
            assert_eq!(
                classify_read_only_connection("clickhouse", sql),
                Ok(()),
                "{sql}"
            );
        }
        // Other engines read it as written: it is not their syntax.
        assert!(classify_read_only("postgres", "EXPLAIN json = 1 SELECT 1").is_err());
        for sql in [
            "insert into t values (1)",
            "alter table t delete where 1",
            "truncate table t",
            "drop table t",
            "create table t (a UInt8) engine = Memory",
            "select 1; select 2",
            "select * from url('http://x/y.csv', CSV, 'a String')",
            "select * from URL('http://x/y.csv', CSV, 'a String')",
            "select * from urlCluster('c', 'http://x/y.csv')",
            "select * from file('/etc/passwd', LineAsString)",
            "select * from fileCluster('c', 'x')",
            "select * from remote('h:9000', system.one)",
            "select * from remoteSecure('h:9440', system.one)",
            "select * from cluster('c', system.one)",
            "select * from clusterAllReplicas('c', system.one)",
            "select * from s3('https://b/x')",
            "select * from s3Cluster('c', 'https://b/x')",
            "select * from gcs('https://b/x')",
            "select * from azureBlobStorage('x', 'c', 'b')",
            "select * from hdfs('hdfs://h/x')",
            "select * from icebergS3('https://b/t')",
            "select * from deltaLake('https://b/t')",
            "select * from hudi('https://b/t')",
            "select * from mysql('h:3306', 'd', 't', 'u', 'p')",
            "select * from postgresql('h:5432', 'd', 't', 'u', 'p')",
            "select * from mongodb('h:27017', 'd', 'c', 'u', 'p', 'a String')",
            "select * from sqlite('/x.db', 't')",
            "select * from odbc('DSN=x', 't')",
            "select * from jdbc('x', 't')",
            "select * from executable('x.sh', CSV, 'a String')",
            "select * from (select * from url('http://x/y.csv', CSV, 'a String'))",
        ] {
            assert!(ch(sql).is_err(), "{sql}");
        }
    }

    /// Every table function of ClickHouse 25.8 (`SELECT name FROM system.table_functions`),
    /// each either refused (it reads files, other servers, URLs, buckets or lakes, or runs a
    /// program) or allowed (it reads only this server's own data, or makes rows up). A release
    /// that adds one is checked against this list when its test server moves.
    #[test]
    fn clickhouse_every_table_function_is_decided() {
        let refused = [
            "arrowflight",
            "azureBlobStorage",
            "azureBlobStorageCluster",
            "cluster",
            "clusterAllReplicas",
            "cosn",
            "deltaLake",
            "deltaLakeAzure",
            "deltaLakeCluster",
            "deltaLakeLocal",
            "deltaLakeS3",
            "executable",
            "file",
            "fileCluster",
            "gcs",
            "hdfs",
            "hdfsCluster",
            "hive",
            "hudi",
            "hudiCluster",
            "iceberg",
            "icebergAzure",
            "icebergAzureCluster",
            "icebergHDFS",
            "icebergHDFSCluster",
            "icebergLocal",
            "icebergS3",
            "icebergS3Cluster",
            "input",
            "jdbc",
            "mongodb",
            "mysql",
            "odbc",
            "oss",
            "postgresql",
            "prometheusQuery",
            "prometheusQueryRange",
            "redis",
            "remote",
            "remoteSecure",
            "s3",
            "s3Cluster",
            "sqlite",
            "url",
            "urlCluster",
            "ytsaurus",
            // Cluster variants of the other-server families, should a release add them.
            "mysqlCluster",
            "postgresqlCluster",
            "mongodbCluster",
            "redisCluster",
            "hiveCluster",
        ];
        for name in refused {
            let sql = format!("select * from {name}('x')");
            assert!(classify_read_only("clickhouse", &sql).is_err(), "{name}");
        }
        let allowed = [
            "dictionary",
            "format",
            "fuzzJSON",
            "fuzzQuery",
            "generateRandom",
            "generateSeries",
            "generate_series",
            "loop",
            "merge",
            "mergeTreeIndex",
            "mergeTreeProjection",
            "null",
            "numbers",
            "numbers_mt",
            "timeSeriesData",
            "timeSeriesMetrics",
            "timeSeriesSelector",
            "timeSeriesTags",
            "values",
            "view",
            "viewExplain",
            "viewIfPermitted",
            "zeros",
            "zeros_mt",
        ];
        for name in allowed {
            let sql = format!("select * from {name}('x')");
            assert!(
                classify_read_only("clickhouse", &sql).is_ok(),
                "{name}: {:?}",
                classify_read_only("clickhouse", &sql)
            );
        }
        // Scalar functions whose names begin like a refused one are not refused.
        assert!(classify_read_only("clickhouse", "select URLHierarchy('https://a/b')").is_ok());
        assert!(classify_read_only("clickhouse", "select filesystemAvailable()").is_ok());
    }

    /// Trino's and Presto's `query` table functions send their text to the database behind the
    /// catalog, which nothing here reads.
    #[test]
    fn trino_pass_through_queries_are_refused() {
        let trino = |sql: &str| classify_read_only("trino", sql);
        assert!(trino("select * from tpch.tiny.nation").is_ok());
        assert!(trino("select catalog_name from system.metadata.catalogs").is_ok());
        for sql in [
            "select * from table(pg.system.query(query => 'delete from t'))",
            "select * from table(system.query(query => 'select 1'))",
            "select * from table(es.system.raw_query(schema => 'x', index => 'i', query => '{}'))",
            "insert into t values (1)",
            "call system.runtime.kill_query(query_id => 'x')",
        ] {
            assert!(trino(sql).is_err(), "{sql}");
        }
    }

    /// Firebird (SDB-319): its read-only transaction still moves a sequence on and sets the
    /// session's context variables, so agents never get those; blocks and procedures are never
    /// reads.
    #[test]
    fn firebird_reads_that_still_write_are_refused() {
        let fb = |sql: &str| classify_read_only("firebird", sql);
        assert!(fb("SELECT * FROM RDB$DATABASE").is_ok());
        assert!(fb("SELECT RDB$GET_CONTEXT('SYSTEM', 'ENGINE_VERSION') FROM RDB$DATABASE").is_ok());
        assert!(fb("SELECT ID FROM T ORDER BY ID OFFSET 0 ROWS FETCH NEXT 10 ROWS ONLY").is_ok());
        for sql in [
            "SELECT GEN_ID(S, 1) FROM RDB$DATABASE",
            "SELECT gen_id(s, 0) FROM rdb$database",
            "SELECT NEXT VALUE FOR S FROM RDB$DATABASE",
            "SELECT * FROM T WHERE ID = NEXT VALUE FOR S",
            "SELECT RDB$SET_CONTEXT('USER_SESSION', 'K', 'V') FROM RDB$DATABASE",
            "EXECUTE BLOCK RETURNS (N INTEGER) AS BEGIN N = GEN_ID(S, 1); SUSPEND; END",
            "EXECUTE PROCEDURE P",
            "SET TRANSACTION READ WRITE",
            "INSERT INTO T VALUES (1)",
        ] {
            assert!(fb(sql).is_err(), "{sql}");
        }
    }

    #[test]
    fn clickhouse_session_settings_never_include_readonly() {
        for sql in [
            "SET max_execution_time = 30",
            "SET session_timezone = 'UTC'",
            "USE analytics",
        ] {
            assert!(
                classify_session_setup("clickhouse", sql).is_ok(),
                "{sql}: {:?}",
                classify_session_setup("clickhouse", sql)
            );
        }
        for sql in [
            "SET readonly = 0",
            "SET readonly = 2",
            "SET allow_ddl = 1",
            "SET max_execution_time = (select 1)",
        ] {
            assert!(classify_session_setup("clickhouse", sql).is_err(), "{sql}");
            assert!(
                classify_read_only_connection("clickhouse", sql).is_err(),
                "{sql}"
            );
        }
    }

    fn ora(sql: &str) -> Result<ReadKind, String> {
        classify_read_only("oracle", sql)
    }

    #[test]
    fn oracle_plain_reads_are_allowed() {
        for sql in [
            "select 1 from dual",
            "SELECT * FROM scott.emp WHERE deptno = 10 ORDER BY ename",
            "select sysdate from dual",
            "with r as (select 1 as n from dual) select n from r",
            "select seq.nextval from dual",
            "select count(*) from \"My Table\"",
        ] {
            assert!(ora(sql).is_ok(), "{sql}: {:?}", ora(sql));
        }
    }

    #[test]
    fn oracle_names_that_reach_outside_are_refused_however_written() {
        for sql in [
            // Packages, by schema, quoting, case, as a function and in TABLE(…).
            "select utl_http.request('http://x') from dual",
            "select UTL_HTTP.REQUEST('http://x') from dual",
            "select sys.utl_http.request('http://x') from dual",
            "select \"UTL_HTTP\".request('http://x') from dual",
            "select utl_tcp.open_connection('x', 80).remote_host from dual",
            "select utl_smtp.open_connection('x', 25).remote_host from dual",
            "select utl_mail.send('a', 'b', 'c', 'd', 'e') from dual",
            "select utl_file.fopen('D', 'f', 'r').id from dual",
            "select utl_inaddr.get_host_address('x') from dual",
            "select dbms_ldap.init('x', 389) from dual",
            "select dbms_pipe.receive_message('p') from dual",
            "select dbms_alert.register('a') from dual",
            "select dbms_lock.request(1) from dual",
            "select dbms_scheduler.get_attribute('j', 'state') from dual",
            "select dbms_job.user_export(1, 'x') from dual",
            "select * from table(utl_http.get_response_headers(1))",
            // The URI types, whose constructors fetch a URL.
            "select httpuritype('http://x').getclob() from dual",
            "select sys.httpuritype('http://x').getclob() from dual",
            "select dburitype('/X/Y').getclob() from dual",
            "select xdburitype('/public/x').getblob() from dual",
            // Hidden in a filter, a CASE, a subquery and a CTE.
            "select a from t where b = utl_inaddr.get_host_address('x')",
            "select case when 1 = 1 then utl_http.request('http://x') end from dual",
            "select (select utl_http.request('http://x') from dual) from dual",
            "with x as (select utl_http.request('http://x') as v from dual) select v from x",
        ] {
            let result = ora(sql);
            assert!(result.is_err(), "should refuse: {sql}");
            assert!(
                result.unwrap_err().contains("reaches outside"),
                "clear message for {sql}"
            );
        }
    }

    #[test]
    fn oracle_database_links_are_never_a_read() {
        // On a table, a function and a sequence, with and without a schema.
        for sql in [
            "select * from scott.emp@mylink",
            "select * from emp@mylink",
            "select ename from scott.emp@mylink where deptno = 10",
            "select my_pkg.my_func@mylink(1) from dual",
            "select my_func@mylink(1) from dual",
            "select my_seq@mylink.nextval from dual",
            "select scott.my_seq@mylink.nextval from dual",
        ] {
            let result = ora(sql);
            assert!(result.is_err(), "should refuse a link: {sql}");
            assert!(
                result.as_ref().unwrap_err().contains("database link")
                    || result.unwrap_err().contains("parse"),
                "a link is refused: {sql}"
            );
        }
    }

    #[test]
    fn oracle_for_update_locks_rows() {
        assert!(ora("select * from emp for update").is_err());
        assert!(ora("select * from emp for update nowait").is_err());
    }

    #[test]
    fn oracle_session_setup_allows_safe_alter_session_and_reads() {
        for sql in [
            "ALTER SESSION SET NLS_DATE_FORMAT = 'YYYY-MM-DD'",
            "alter session set nls_timestamp_format='YYYY-MM-DD HH24:MI:SS'",
            "ALTER SESSION SET NLS_LANGUAGE = AMERICAN",
            "ALTER SESSION SET NLS_NUMERIC_CHARACTERS = '.,'",
            "ALTER SESSION SET TIME_ZONE = '-05:00'",
            "ALTER SESSION SET CURRENT_SCHEMA = app",
            "ALTER SESSION SET NLS_DATE_FORMAT = 'X' NLS_LANGUAGE = AMERICAN",
            "ALTER /* c */ SESSION SET NLS_SORT = 'BINARY_CI'",
            "alter session set nls_date_format = 'X';",
            "select 1 from dual",
            "select sysdate from dual",
        ] {
            assert_eq!(
                classify_session_setup("oracle", sql),
                Ok(()),
                "{sql}: {:?}",
                classify_session_setup("oracle", sql)
            );
        }
    }

    #[test]
    fn oracle_session_setup_refuses_what_loosens_the_barrier() {
        for sql in [
            // Commit behaviour, read-only mode and the container are never set here.
            "ALTER SESSION ENABLE COMMIT IN PROCEDURE",
            "ALTER SESSION DISABLE COMMIT IN PROCEDURE",
            "ALTER SESSION SET READ_ONLY = FALSE",
            "ALTER SESSION SET READ_ONLY = TRUE",
            "ALTER SESSION SET CONTAINER = PDB1",
            // A parameter off the allow list, an expression value, an UNSET.
            "ALTER SESSION SET OPTIMIZER_MODE = ALL_ROWS",
            "ALTER SESSION SET NLS_DATE_FORMAT = (select 1 from dual)",
            "ALTER SESSION UNSET NLS_DATE_FORMAT",
            "ALTER SESSION SET",
            // No SET TRANSACTION on Oracle, in any form (ADR-092, point 3).
            "SET TRANSACTION READ ONLY",
            "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
            "SET TRANSACTION READ WRITE",
            // Writes, and a write riding behind a setting.
            "delete from t",
            "insert into t values (1)",
            "ALTER SESSION SET NLS_DATE_FORMAT = 'X'; drop table t",
            "begin null; end;",
        ] {
            assert!(
                classify_session_setup("oracle", sql).is_err(),
                "should refuse: {sql}"
            );
        }
    }

    /// SDB-561: `SHOW [FULL] PROCESSLIST` reads, as `information_schema.PROCESSLIST` does, for
    /// agents and on a read-only connection alike; so do the `SHOW CREATE` forms sqlparser does
    /// not parse, read exactly, and nothing around them.
    #[test]
    fn mysql_shows_that_only_read_are_reads() {
        for engine in ["mysql", "mariadb"] {
            for sql in [
                "show full processlist",
                "SHOW PROCESSLIST;",
                "show create database d",
                "SHOW CREATE SCHEMA IF NOT EXISTS `my db`;",
                "show create sequence d.s",
                "show create package p",
                "show create package body `d`.`p`",
            ] {
                assert_eq!(
                    classify_read_only(engine, sql),
                    Ok(ReadKind::Show),
                    "{engine}: {sql}"
                );
                assert_eq!(
                    classify_read_only_connection(engine, sql),
                    Ok(()),
                    "{engine}: {sql}"
                );
            }
            assert_eq!(
                classify_read_only(engine, "select * from information_schema.PROCESSLIST"),
                Ok(ReadKind::Query)
            );
            for sql in [
                // It prints the account's password hash: left for a decision.
                "show create user u",
                "show create user 'u'@'%'",
                "show create database",
                "show create database d e",
                "show create database d; drop table t",
                "show create database d.e.f",
                "show create database d /* x */",
                "show create database d /*! , (select 1) */",
                "show create database d -- x",
                "show create table",
                "show create index i",
                "SHOW CREATE DATABASE \"d\"",
                "show create",
                "create database d",
            ] {
                assert!(
                    classify_read_only(engine, sql).is_err(),
                    "{engine} should refuse: {sql}"
                );
                assert!(
                    classify_read_only_connection(engine, sql).is_err(),
                    "{engine} should refuse: {sql}"
                );
            }
        }
        // Only MySQL's and MariaDB's.
        assert!(classify_read_only("postgres", "show create database d").is_err());
    }

    /// ADR-071, point 9's note (SDB-638): the read barrier asks for the estimated plan of a write
    /// only for one INSERT, UPDATE, DELETE or MERGE that passed every write barrier, on PostgreSQL
    /// and SQL Server, and writes the text around it itself.
    #[test]
    fn the_estimated_plan_of_a_write_is_asked_only_for_one_checked_data_change() {
        use spelaion_dialect::{
            DuckdbDialect, MysqlDialect, PostgresDialect, SqlServerDialect, SqliteDialect,
        };
        let none = crate::AgentFunctions::default();
        let pg = |sql: &str| classify_write_estimate(&PostgresDialect, sql, &none);
        let ms = |sql: &str| classify_write_estimate(&SqlServerDialect, sql, &none);

        assert_eq!(
            pg("update t set v = v + 1 where id = 3;").unwrap(),
            WriteEstimatePlan::Postgres(
                "EXPLAIN (FORMAT JSON)\nupdate t set v = v + 1 where id = 3".into()
            )
        );
        assert_eq!(
            ms("delete from t where id <= 250 -- the old ones").unwrap(),
            WriteEstimatePlan::Sqlserver("delete from t where id <= 250 -- the old ones\n;".into())
        );
        for sql in [
            "insert into t (v) values (1)",
            "insert into l (src) select id from t where grp = 3",
            "delete from t where id <= 250",
            "merge into t as d using (select id from t where grp = 3) as s on d.id = s.id \
             when matched then update set v = d.v + 1",
            // A comment that hides a second statement is part of the one statement.
            "update t set v = 1 where id = 1 /* ; drop table t */",
        ] {
            assert!(pg(sql).is_ok(), "{sql}: {:?}", pg(sql));
            assert!(ms(sql).is_ok(), "{sql}: {:?}", ms(sql));
        }

        // Nothing else, on either engine: what executes, several statements, what is not a data
        // change, what the write barriers refuse.
        for sql in [
            "explain update t set v = 1 where id = 1",
            "explain analyze update t set v = 1 where id = 1",
            "explain (analyze) update t set v = 1 where id = 1",
            "explain (analyze true, format json) delete from t where id = 1",
            "analyze t",
            "update t set v = 1 where id = 1; delete from t where id = 2",
            "update t set v = 1 where id = 1 --\n; delete from t where id = 2",
            "update t set v = 1 where id = 1; commit",
            "begin; update t set v = 1 where id = 1",
            "commit",
            "rollback",
            "select * from t",
            "select count(*) from t where id = 1",
            "with d as (delete from t where id = 1 returning id) select * from d",
            "create table c as select * from t",
            "create table c (id int)",
            "create index i on t (v)",
            "alter table t add column w int",
            "update t set v = 0",
            "delete from t",
            "drop table t",
            "truncate t",
            "call p()",
            "do $$ begin delete from t; end $$",
            "set statement_timeout = 0",
            "set showplan_xml off",
            "update t set v = 1 where id = 1; set showplan_xml off",
            "set showplan_xml off; update t set v = 1 where id = 1",
            "exec sp_who",
            "update t set v = 1 where id = 1\ngo\ndelete from t where id = 2",
            "copy t from '/etc/passwd'",
            "update U&\"t\" set v = 1 where id = 1",
            "update t set v = pg_sleep(10)::text::int where id = 1",
            "update t set v = 1 where id = (select pg_advisory_lock(1))",
            "update t set v = 1 where id = 1 and set_config('a.b', 'c', false) = 'c'",
            "insert into t (v) select v from dblink('host=x', 'select 1') as r(v int)",
            "\\! rm -rf /",
            "",
        ] {
            assert!(pg(sql).is_err(), "PostgreSQL asked for the plan of {sql:?}");
            assert!(ms(sql).is_err(), "SQL Server asked for the plan of {sql:?}");
        }

        // No other engine, whatever the statement.
        let update = "update t set v = 1 where id = 1";
        assert!(classify_write_estimate(&MysqlDialect, update, &none).is_err());
        assert!(classify_write_estimate(&SqliteDialect, update, &none).is_err());
        assert!(classify_write_estimate(&DuckdbDialect, update, &none).is_err());
        assert!(matches!(
            classify_write_estimate(&MysqlDialect, update, &none),
            Err(crate::ReadError::Unsupported(_))
        ));
    }
}
