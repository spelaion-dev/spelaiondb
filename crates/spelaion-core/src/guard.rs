//! Confirmation before risky statements run from the editor: a `DELETE` or `UPDATE`
//! without `WHERE`, `DROP` and `TRUNCATE` everywhere, anything that is not a read where the
//! connection's type confirms data changes (Production), and every statement where it
//! confirms execution (ADR-029). It is a safety net against slips, not a permission barrier
//! (that is read-only mode, ADR-008): whatever the parser cannot read only asks when it starts
//! like a write that could hurt, or, in a SQL Server batch (statements need no `;` there), when
//! such a write's keyword is in it outside texts, names and comments.
//!
//! The barrier of a read-only connection is here too (ADR-053): [`check_run`] refuses, before
//! anything runs and whatever was confirmed, a script with a statement that is not a read, a
//! session setting or transaction control. The session refuses it again when it runs.

use std::ops::{ControlFlow, Range};
use std::sync::Arc;

use spelaion_config::Safeguards;
use spelaion_driver_api::{Dialect, RequestClass, StatementSpan};
use sqlparser::ast::{BinaryOperator, Expr, Statement, Value as SqlValue, visit_statements};
use sqlparser::dialect::{
    BigQueryDialect, ClickHouseDialect, Dialect as SqlDialect, DuckDbDialect, GenericDialect,
    HiveDialect, MsSqlDialect, MySqlDialect, OracleDialect, PostgreSqlDialect, SQLiteDialect,
};
use sqlparser::parser::Parser;
use sqlparser::tokenizer::{Token, Tokenizer};

use crate::Session;
use crate::classify::{classify_read_only, classify_read_only_connection};
use crate::sql_mode::{ModeQuoting, as_default_mode};

/// Why a statement asks for confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    /// `DELETE` without `WHERE`: every row goes.
    DeleteAll,
    /// `UPDATE` without `WHERE`: every row changes.
    UpdateAll,
    Drop,
    Truncate,
    /// A `DELETE` or `UPDATE` the parser could not read, so its `WHERE` was not checked.
    UncheckedWrite,
    /// Not a read, where the connection's type confirms data changes (Production).
    DataChange,
    /// Any statement, where the connection's type confirms every execution.
    Execution,
    /// On an engine read with the standard reading (ADR-079, point 6), text that some servers
    /// read otherwise: a backslash right before a quote, a dollar quote, or a lone carriage
    /// return in a `--` comment where the server is not known. The statement may not be the one
    /// the core split, so every connection type asks.
    OtherReading,
    /// Versions of the engine end the statement's comments in different places (Spark's nested
    /// block comments), and one of them runs something riskier than the core reads (ADR-118).
    OtherCommentEnd,
}

impl Risk {
    /// A risk the statement has however its text is read: it outranks the question about the
    /// reading.
    fn is_destructive(self) -> bool {
        match self {
            Risk::DeleteAll
            | Risk::UpdateAll
            | Risk::Drop
            | Risk::Truncate
            | Risk::UncheckedWrite => true,
            Risk::DataChange | Risk::Execution | Risk::OtherReading | Risk::OtherCommentEnd => {
                false
            }
        }
    }

    /// How much the statement can hurt, to compare two readings of it.
    fn severity(self) -> u8 {
        match self {
            Risk::Execution | Risk::OtherReading | Risk::OtherCommentEnd => 1,
            Risk::DataChange => 2,
            Risk::DeleteAll
            | Risk::UpdateAll
            | Risk::Drop
            | Risk::Truncate
            | Risk::UncheckedWrite => 3,
        }
    }
}

/// Whether `statement` holds text a server may read otherwise than the standard reading does
/// (ADR-079, point 6): a backslash directly before a quote (`\'`, `\"`), which MySQL's family,
/// ClickHouse, Hive, Spark and others read as an escaped quote, or a dollar quote (`$$`,
/// `$tag$`), which PostgreSQL's family and DuckDB read as a string. Looked for in the raw text,
/// inside what the standard reading takes for a string or a comment too: that is exactly where
/// the readings part ways.
pub(crate) fn other_reading_marker(statement: &str) -> bool {
    let bytes = statement.as_bytes();
    bytes
        .windows(2)
        .any(|pair| pair[0] == b'\\' && matches!(pair[1], b'\'' | b'"'))
        || (0..bytes.len()).any(|i| dollar_quote_at(bytes, i))
}

/// Whether a dollar quote starts at `i`: `$`, a tag (a letter or `_`, then letters, digits or
/// `_`; or none), `$`, as PostgreSQL reads one.
fn dollar_quote_at(bytes: &[u8], i: usize) -> bool {
    if bytes[i] != b'$' {
        return false;
    }
    let tag = &bytes[i + 1..];
    let length = tag
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_' || !b.is_ascii())
        .count();
    let starts_well = length == 0 || !tag[0].is_ascii_digit();
    starts_well && tag.get(length) == Some(&b'$')
}

/// Where `script` holds a lone carriage return after a `--` on its line, with more text after it
/// (ADR-079, point 6, SDB-666): a server that ends the comment there runs that text, and one that
/// ends it at the line feed does not. In order. As with the other markers, `--` is looked for in
/// the raw text, inside a string too. A Windows line end is not one.
fn comment_carriage_returns(script: &str) -> Vec<usize> {
    let mut found = Vec::new();
    let mut start = 0;
    for line in script.as_bytes().split(|&b| b == b'\n') {
        let text = line.trim_ascii_end();
        if let Some(dashes) = text.windows(2).position(|pair| pair == b"--") {
            found.extend(
                (dashes..text.len())
                    .filter(|&i| text[i] == b'\r')
                    .map(|i| start + i),
            );
        }
        start += line.len() + 1;
    }
    found
}

/// A statement of the script that needs confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RiskyStatement {
    /// Position among the script's statements.
    pub index: usize,
    pub span: StatementSpan,
    pub risk: Risk,
}

/// The statements of `script` to confirm before running it, split like a run, under the
/// safeguards of the connection's type. Each statement has its most serious risk.
pub fn script_risks(
    dialect: &dyn Dialect,
    script: &str,
    safeguards: &Safeguards,
) -> Vec<RiskyStatement> {
    let mode = ModeQuoting::of(dialect);
    let spans = dialect.split_statements(script);
    // ADR-079, point 6: a server set to read otherwise, where that cuts the script elsewhere.
    let other = dialect
        .other_split()
        .map(|d| d.split_statements(script))
        .filter(|other| *other != spans);
    let carriage_returns = if dialect.line_comment_end_unknown() {
        comment_carriage_returns(script)
    } else {
        Vec::new()
    };
    let last = spans.len().saturating_sub(1);
    // Where the text each statement answers for starts: right after the previous one, so what
    // the splitter skipped (a statement of comments only, the `;`) is looked at too.
    let mut from = 0;
    spans
        .into_iter()
        .enumerate()
        .filter_map(|(index, span)| {
            let text = span.text(script);
            let risk = match request_risk(dialect, text, safeguards) {
                Some(risk) => risk,
                None => match comment_readings(dialect, text).split_first() {
                    Some((own, others)) => versions_risk(dialect, own, others, safeguards),
                    None => statement_risk(dialect.name(), text, mode, safeguards),
                },
            };
            // ADR-079, point 6: on the standard reading, text a server may read otherwise asks
            // on every connection type, unless the statement asks for worse already. The last
            // statement answers for the rest of the script as well.
            let to = if index == last {
                script.len()
            } else {
                span.end.max(from)
            };
            let around = script.get(from..to).unwrap_or(text);
            let next = carriage_returns.partition_point(|&at| at < from);
            let comment_may_go_on = carriage_returns.get(next).is_some_and(|&at| at < to);
            from = to;
            // The first statement cut otherwise asks, or the last one when the other reading
            // only has more of them.
            let cut_otherwise = other.as_ref().is_some_and(|other| {
                other.get(index) != Some(&span) || (index == last && other.len() > last + 1)
            });
            let risk = match risk {
                Some(risk) if risk.is_destructive() => Some(risk),
                _ if cut_otherwise
                    || comment_may_go_on
                    || (dialect.standard_reading() && other_reading_marker(around)) =>
                {
                    Some(Risk::OtherReading)
                }
                other => other,
            };
            risk.map(|risk| RiskyStatement { index, span, risk })
        })
        .collect()
}

/// The risk of a statement of a language that is not SQL (ADR-056, point 4), read from the
/// request the core makes of it, so every way of writing a command is judged alike: `None`
/// for a language that is SQL. A drop, or a delete or update of every document, always asks;
/// a write, and whatever the core cannot tell (never taken for a read), ask where the
/// connection's type confirms data changes; every statement where it confirms execution. A
/// statement the core cannot read asks as one it cannot tell: running it fails anyway.
fn request_risk(
    dialect: &dyn Dialect,
    text: &str,
    safeguards: &Safeguards,
) -> Option<Option<Risk>> {
    // The database does not change what a command is. A language shaped like SQL that
    // `sqlparser` does not read (CQL) has lists of its own, read from its text.
    let class = match dialect.to_request(text, "guard") {
        Some(Ok(request)) => dialect.request_class(&request),
        Some(Err(_)) => RequestClass::Unknown,
        None => dialect.statement_class(text)?,
    };
    let risk = match class {
        RequestClass::Drop => Some(Risk::Drop),
        RequestClass::DeleteAll => Some(Risk::DeleteAll),
        RequestClass::UpdateAll => Some(Risk::UpdateAll),
        RequestClass::Write | RequestClass::Unknown if safeguards.confirm_data_changes => {
            Some(Risk::DataChange)
        }
        RequestClass::Read | RequestClass::Write | RequestClass::Unknown => None,
    };
    Some(risk.or_else(|| safeguards.confirm_execution.then_some(Risk::Execution)))
}

/// A statement as each version of its server reads its comments, blanked: the core's own reading
/// first, then the others that differ from it ([`Dialect::other_comments`]). Empty for an engine
/// whose comments end in one place. With no comments left, whoever reads the text next (the SQL
/// parser) cannot end one somewhere else.
pub(crate) fn comment_readings(dialect: &dyn Dialect, sql: &str) -> Vec<String> {
    let others = dialect.other_comments();
    if others.is_empty() {
        return Vec::new();
    }
    let mut readings = vec![
        Lexical::read_by(dialect, sql)
            .without_comments()
            .into_owned(),
    ];
    for other in others {
        let reading = Lexical::read_by(*other, sql)
            .without_comments()
            .into_owned();
        if !readings.contains(&reading) {
            readings.push(reading);
        }
    }
    readings
}

/// What a statement asks whose comments end elsewhere on other versions of its server (ADR-118):
/// its risk as the core reads it (`own`), or that question when one of the `others`
/// ([`comment_readings`]) runs something riskier. Such a version may find several statements in
/// the one the core sends; whether it would then refuse the text is not guessed: each counts.
fn versions_risk(
    dialect: &dyn Dialect,
    own: &str,
    others: &[String],
    safeguards: &Safeguards,
) -> Option<Risk> {
    let risk_of = |sql: &str| statement_risk(dialect.name(), sql, None, safeguards);
    let severity = |risk: Option<Risk>| risk.map_or(0, Risk::severity);
    let risk = risk_of(own);
    let riskier = others.iter().any(|reading| {
        dialect
            .split_statements(reading)
            .iter()
            .any(|span| severity(risk_of(span.text(reading))) > severity(risk))
    });
    if riskier {
        Some(Risk::OtherCommentEnd)
    } else {
        risk
    }
}

fn statement_risk(
    engine: &str,
    sql: &str,
    mode: Option<ModeQuoting>,
    safeguards: &Safeguards,
) -> Option<Risk> {
    let readings = readings(engine, sql, mode);
    readings
        .iter()
        .find_map(|reading| destructive(engine, reading))
        .or_else(|| {
            (safeguards.confirm_data_changes
                && readings.iter().any(|reading| {
                    classify_read_only(engine, reading).is_err()
                        && !only_shows_the_server(engine, reading)
                }))
            .then_some(Risk::DataChange)
        })
        .or_else(|| safeguards.confirm_execution.then_some(Risk::Execution))
}

/// Whether `sql` is one of the SQL Server statements a person runs to look at a server (ADR-112):
/// a system procedure that only reports, a `DBCC` command that only reports, or a `SET` that
/// changes only what the session shows, written exactly (`tsql_inspection.rs`). The guard does
/// not ask about them as data changes, and smart commit does not take them for writes; they are
/// still not reads for agents or read-only connections, and every run still asks where the type
/// confirms execution. Comments are blanked as the dialect reads them first.
pub(crate) fn only_shows_the_server(engine: &str, sql: &str) -> bool {
    engine == "sqlserver"
        && crate::tsql_inspection::only_shows(&Lexical::of(engine, sql).without_comments())
}

/// The ways the server may read `sql`, each checked: a statement is risky if any of them is.
/// MySQL and MariaDB run the body of an executable comment (`/*! … */`, `/*!50001 … */`, and
/// MariaDB's `/*M! … */`) only when the server's version and kind match it, which the
/// statement alone does not tell. sqlparser always runs `/*!` bodies and never `/*M!` ones;
/// the statement is also read with every such body run and with none run, so the guard asks
/// about what any server may run (and never less than sqlparser's reading alone). Other
/// engines' statements are read as they are.
///
/// The session's own `sql_mode` may read quotes otherwise (SDB-262): under
/// `NO_BACKSLASH_ESCAPES` a string ends at a `'` the default mode reads as an escaped quote,
/// and under `ANSI_QUOTES` `"…"` is a name. Then the statement is also read as the session's
/// mode reads it, rewritten as the same statement in the default mode
/// ([`as_default_mode`]): the default reading is always one of the readings, so the guard
/// never asks less than it did, and the user's own mode is never changed.
fn readings(engine: &str, sql: &str, mode: Option<ModeQuoting>) -> Vec<String> {
    let mut bases = vec![sql.to_string()];
    if let Some(mode) = mode {
        let session = as_default_mode(sql, mode);
        if session != sql {
            bases.push(session);
        }
    }
    if !matches!(engine, "mysql" | "mariadb") {
        return bases;
    }
    let mut out: Vec<String> = Vec::new();
    for base in bases {
        let variants = if executable_comment(&base).is_none() {
            vec![base]
        } else {
            vec![
                base.clone(),
                executable_bodies_as_code(&base),
                // `/*!` becomes a plain comment; `/*M!` already is one for sqlparser.
                base.replace("/*!", "/* "),
            ]
        };
        for variant in variants {
            if !out.contains(&variant) {
                out.push(variant);
            }
        }
    }
    out
}

/// The texts a read-only connection checks for one statement: as written, and as the
/// session's own `sql_mode` reads it when that reads quotes otherwise (SDB-262). Every one must
/// pass.
fn read_only_readings(dialect: &dyn Dialect, sql: &str) -> Vec<String> {
    let mut out = vec![sql.to_string()];
    if let Some(mode) = ModeQuoting::of(dialect) {
        let session = as_default_mode(sql, mode);
        if session != sql {
            out.push(session);
        }
    }
    out
}

/// Where the next executable comment's marker starts in `sql`, and where its body starts
/// (after `/*!` or `/*M!` and the version digits).
fn executable_comment(sql: &str) -> Option<(usize, usize)> {
    let bytes = sql.as_bytes();
    (0..bytes.len()).find_map(|i| {
        let rest = &bytes[i..];
        let marker = if rest.starts_with(b"/*!") {
            3
        } else if rest.len() >= 4
            && rest.starts_with(b"/*")
            && rest[2].eq_ignore_ascii_case(&b'm')
            && rest[3] == b'!'
        {
            4
        } else {
            return None;
        };
        let digits = rest[marker..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        Some((i, i + marker + digits))
    })
}

/// `sql` with the body of every executable comment as plain code: `/*!50001 X */` is ` X `.
fn executable_bodies_as_code(sql: &str) -> String {
    let mut code = String::with_capacity(sql.len());
    let mut rest = sql;
    while let Some((marker, body)) = executable_comment(rest) {
        code.push_str(&rest[..marker]);
        code.push(' ');
        let after = &rest[body..];
        match after.find("*/") {
            Some(end) => {
                code.push_str(&after[..end]);
                code.push(' ');
                rest = &after[end + 2..];
            }
            None => {
                code.push_str(after);
                rest = "";
            }
        }
    }
    code.push_str(rest);
    code
}

/// A script run from the editor that skipped the confirmation it needed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("this script has statements that need confirmation before running")]
pub struct NeedsConfirmation {
    pub risks: Vec<RiskyStatement>,
}

/// Whether `script` may run: always once the user confirmed what [`script_risks`] listed,
/// otherwise only when it lists nothing. The app asks first; a run that skipped the question
/// is refused here, whatever the UI did.
pub fn check_script(
    dialect: &dyn Dialect,
    script: &str,
    safeguards: &Safeguards,
    confirmed: bool,
) -> Result<(), NeedsConfirmation> {
    if confirmed {
        return Ok(());
    }
    let risks = script_risks(dialect, script, safeguards);
    if risks.is_empty() {
        Ok(())
    } else {
        Err(NeedsConfirmation { risks })
    }
}

/// A script a read-only connection or session refuses (ADR-053): nothing of it runs, whatever was
/// confirmed. It names the first statement refused and why.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{subject} is read-only, so nothing was run: statement {}, \"{statement}\", is refused ({reason}). Only reads, session settings and transaction control run on a read-only {scope}",
    .index + 1,
    subject = if *.session_only { "this session" } else { "the connection" },
    scope = if *.session_only { "session" } else { "connection" }
)]
pub struct ReadOnlyRefusal {
    /// Position among the script's statements.
    pub index: usize,
    pub span: StatementSpan,
    /// The start of the statement, to recognize it.
    pub statement: String,
    pub reason: String,
    session_only: bool,
}

impl ReadOnlyRefusal {
    pub(crate) fn for_session(mut self, session: &Session) -> Self {
        self.session_only = !session.is_connection_read_only() && session.is_session_read_only();
        self
    }
}

/// Whether every statement of `script`, split like a run, may run on a read-only connection
/// ([`classify_read_only_connection`]). The first one that may not is the refusal.
pub fn check_read_only(dialect: &dyn Dialect, script: &str) -> Result<(), ReadOnlyRefusal> {
    for (index, span) in dialect.split_statements(script).into_iter().enumerate() {
        let text = span.text(script);
        let refused = read_only_readings(dialect, text)
            .iter()
            .find_map(|reading| classify_read_only_connection(dialect.name(), reading).err());
        if let Some(reason) = refused {
            return Err(ReadOnlyRefusal {
                index,
                span,
                statement: start_of(text),
                reason,
                session_only: false,
            });
        }
    }
    Ok(())
}

/// Why a script from the editor may not run on its session yet.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RunRefused {
    /// The session is read-only and the script is not: no confirmation changes that.
    #[error(transparent)]
    ReadOnly(ReadOnlyRefusal),
    #[error(transparent)]
    NeedsConfirmation(NeedsConfirmation),
}

/// Whether `script` may run on `session` from the editor: never when the session is read-only
/// and refuses it (ADR-053), whatever was confirmed; then [`check_script`] under the
/// connection type's safeguards.
pub fn check_run(
    session: &Session,
    script: &str,
    safeguards: &Safeguards,
    confirmed: bool,
) -> Result<(), RunRefused> {
    let dialect = session.dialect();
    if session.is_read_only() {
        check_read_only(dialect.as_ref(), script)
            .map_err(|refusal| RunRefused::ReadOnly(refusal.for_session(session)))?;
    }
    check_script(dialect.as_ref(), script, safeguards, confirmed)
        .map_err(RunRefused::NeedsConfirmation)
}

/// What the app asks to confirm before running `script` on `session`: nothing when a read-only
/// session refuses it anyway (the run fails at once, so there is nothing to confirm),
/// otherwise [`script_risks`].
pub fn run_risks(session: &Session, script: &str, safeguards: &Safeguards) -> Vec<RiskyStatement> {
    let dialect = session.dialect();
    if session.is_read_only() && check_read_only(dialect.as_ref(), script).is_err() {
        return Vec::new();
    }
    script_risks(dialect.as_ref(), script, safeguards)
}

/// The first line of a statement, at most 80 characters.
fn start_of(statement: &str) -> String {
    let trimmed = statement.trim();
    let line = trimmed.lines().next().unwrap_or_default().trim_end();
    let mut out: String = line.chars().take(80).collect();
    if out.len() < trimmed.len() {
        out.push('…');
    }
    out
}

pub(crate) fn destructive(engine: &str, sql: &str) -> Option<Risk> {
    // Comments are the dialect's (ADR-065, SDB-518): its first word is read after them, and the
    // parser reads the statement without them, so a block comment the dialect nests and the
    // parser does not (or the other way round) hides no statement and invents none.
    let lexical = Lexical::of(engine, sql);
    let first = lexical.first_word();
    let uncommented = lexical.without_comments();
    let sql_for_parser = uncommented.as_ref();
    // Every kind of DROP (table, schema, database, function…), parsed or not.
    if first == "drop" {
        return Some(Risk::Drop);
    }
    if engine == "clickhouse"
        && first == "alter"
        && let Some(risk) = clickhouse_alter_risk(sql)
    {
        return Some(risk);
    }
    if matches!(engine, "hive" | "spark" | "kyuubi" | "impala")
        && let Some(risk) = hive_risk(sql_for_parser)
    {
        return Some(risk);
    }
    // Defining a Firebird procedure, function, trigger or package runs nothing, whatever its
    // body holds (sqlparser reads some of them, body and all). An `EXECUTE BLOCK` runs it.
    if engine == "firebird" && first != "execute" && spelaion_dialect::firebird::is_psql(sql, 0) {
        return None;
    }
    let parser = sql_dialect(engine);
    let Ok(statements) = Parser::parse_sql(parser.as_ref(), sql_for_parser) else {
        let by_first_word = match first.as_str() {
            "truncate" => Some(Risk::Truncate),
            "delete" | "update" => Some(Risk::UncheckedWrite),
            _ => None,
        };
        return match engine {
            "sqlserver" => by_first_word.or_else(|| tsql_unparsed_risk(sql)),
            "oracle" => by_first_word.or_else(|| oracle_unparsed_risk(sql)),
            "firebird" => by_first_word.or_else(|| firebird_unparsed_risk(sql)),
            _ => by_first_word,
        };
    };
    let mut found = None;
    // Also inside other statements: `WITH gone AS (DELETE FROM t RETURNING *) SELECT …`.
    let _ = visit_statements(&statements, |statement| {
        found = match statement {
            Statement::Delete(delete) if delete.selection.is_none() => Some(Risk::DeleteAll),
            Statement::Update(update) if update.selection.is_none() => Some(Risk::UpdateAll),
            Statement::Truncate(_) => Some(Risk::Truncate),
            Statement::Drop { .. } => Some(Risk::Drop),
            _ => None,
        };
        if found.is_some() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    found
}

/// The risk of a T-SQL batch sqlparser cannot read. T-SQL needs no `;` between statements and
/// one batch often holds several (the splitter keeps them together, and a `DECLARE` keeps the
/// rest of its batch), so a risky statement may follow one the parser cannot read. The batch
/// is read with sqlparser's tokenizer, which knows strings, `[…]` names and comments without
/// needing the batch to parse: split at its `;` into statements, each checked again; and in a
/// statement that still does not parse, a `DROP`, `TRUNCATE`, `DELETE` or `UPDATE` word
/// anywhere asks (its `WHERE` could not be checked). It may ask once too often (`ALTER TABLE …
/// DROP COLUMN`), the right side for a safety net. The body of a procedure, function, trigger
/// or view does not run when it is created: its definition asks nothing, as before. `None`
/// when the tokenizer cannot read the batch either (an open quote).
fn tsql_unparsed_risk(sql: &str) -> Option<Risk> {
    let tokens = Tokenizer::new(&MsSqlDialect {}, sql).tokenize().ok()?;
    if defines_module(&tokens) {
        return None;
    }
    let statements = tsql_statements(&tokens);
    if statements.len() > 1 {
        return statements
            .iter()
            .find_map(|statement| destructive("sqlserver", statement));
    }
    risky_words(&tokens)
}

/// The risk of an Oracle statement sqlparser cannot read, which is how a PL/SQL block reads
/// (ADR-059). Defining a procedure, function, package, trigger or type runs nothing: it asks
/// nothing. An anonymous block (`DECLARE`, `BEGIN`) runs what it holds: a `DROP`, `TRUNCATE`,
/// `DELETE` or `UPDATE` word in it asks (its `WHERE` could not be checked), and so does dynamic
/// SQL (`EXECUTE IMMEDIATE`, `DBMS_SQL`), whose statement is a string the guard cannot read. An
/// anonymous block the tokenizer cannot read either asks too, rather than nothing.
fn oracle_unparsed_risk(sql: &str) -> Option<Risk> {
    if !spelaion_dialect::oracle::is_plsql(sql, 0) {
        return None;
    }
    let first = Lexical::of("oracle", sql).first_word();
    if !matches!(first.as_str(), "declare" | "begin") {
        // A unit's definition, or a query with `WITH FUNCTION`: nothing runs as it is made.
        return None;
    }
    let Ok(tokens) = Tokenizer::new(&OracleDialect {}, sql).tokenize() else {
        return Some(Risk::UncheckedWrite);
    };
    let words: Vec<String> = tokens.iter().filter_map(plain_word).collect();
    let dynamic = words
        .windows(2)
        .any(|w| w[0] == "execute" && w[1] == "immediate")
        || words.iter().any(|w| w == "dbms_sql");
    risky_words(&tokens).or(dynamic.then_some(Risk::UncheckedWrite))
}

/// The risk of a Firebird statement sqlparser cannot read, which is how PSQL reads (SDB-319).
/// Defining a procedure, function, trigger or package runs nothing: it asks nothing. An
/// `EXECUTE BLOCK` runs what it holds: a `DROP`, `TRUNCATE`, `DELETE` or `UPDATE` word in it
/// asks (its `WHERE` could not be checked), and so does `EXECUTE STATEMENT`, whose statement is
/// a string the guard cannot read. A block the tokenizer cannot read either asks too.
fn firebird_unparsed_risk(sql: &str) -> Option<Risk> {
    let lexical = Lexical::of("firebird", sql);
    if lexical.first_word() != "execute" || !spelaion_dialect::firebird::is_psql(sql, 0) {
        return None;
    }
    let uncommented = lexical.without_comments();
    let Ok(tokens) = Tokenizer::new(&GenericDialect {}, uncommented.as_ref()).tokenize() else {
        return Some(Risk::UncheckedWrite);
    };
    let words: Vec<String> = tokens.iter().filter_map(plain_word).collect();
    let dynamic = words
        .windows(2)
        .any(|w| w[0] == "execute" && w[1] == "statement");
    risky_words(&tokens).or(dynamic.then_some(Risk::UncheckedWrite))
}

/// The risk of a ClickHouse `ALTER TABLE`, which is also how it changes rows and wipes data,
/// each as the closest risk the guard has:
/// - drops: `… DROP COLUMN | PARTITION | INDEX …`, `… MOVE PARTITION … TO TABLE other` (the
///   partition leaves the table; `TO DISK | VOLUME` only moves its files) and `… REPLACE
///   PARTITION … FROM other` (the partition's rows give way to another table's);
/// - a `DELETE` of every row: `… MODIFY TTL …` and `… MATERIALIZE TTL` (rows already past the
///   new TTL expire), and the mutation `… DELETE WHERE 1` (a condition always true);
/// - an `UPDATE` of every row: `… CLEAR COLUMN | INDEX | PROJECTION …` (a column emptied in every
///   row), a column's TTL set with `… MODIFY COLUMN c … TTL …` (its expired values reset), and
///   the mutation `… UPDATE … WHERE 1`.
///
/// Other mutations (`… DELETE WHERE …`, `… UPDATE … WHERE …`) always have a `WHERE` (the server
/// requires it), like a `DELETE … WHERE`, and ask nothing. Words are read with sqlparser's
/// tokenizer, so a name or a string that says `drop` is not one; an open quote reads nothing.
fn clickhouse_alter_risk(sql: &str) -> Option<Risk> {
    let tokens: Vec<Token> = Tokenizer::new(&ClickHouseDialect {}, sql)
        .tokenize()
        .ok()?
        .into_iter()
        .filter(|token| !matches!(token, Token::Whitespace(_)))
        .collect();
    let words: Vec<String> = tokens
        .iter()
        .map(|token| plain_word(token).unwrap_or_default())
        .collect();
    let has = |word: &str| words.iter().any(|w| w == word);
    let pair =
        |first: &str, second: &str| words.windows(2).any(|w| w[0] == first && w[1] == second);
    if has("drop") || (has("move") && pair("to", "table")) || pair("replace", "partition") {
        return Some(Risk::Drop);
    }
    // One `ALTER` may hold several commands, separated by commas outside brackets.
    let commands = clickhouse_alter_commands(&tokens);
    let mutation_of_every_row = |kind: &str| {
        commands
            .iter()
            .any(|command| clickhouse_mutation_of_every_row(&tokens[command.clone()], kind))
    };
    if pair("modify", "ttl") || pair("materialize", "ttl") || mutation_of_every_row("delete") {
        return Some(Risk::DeleteAll);
    }
    let column_ttl = commands.iter().any(|command| {
        let words = &words[command.clone()];
        words
            .windows(2)
            .any(|w| w[0] == "modify" && w[1] == "column")
            && words
                .iter()
                .enumerate()
                .any(|(i, w)| w == "ttl" && (i == 0 || words[i - 1] != "remove"))
    });
    if has("clear") || column_ttl || mutation_of_every_row("update") {
        return Some(Risk::UpdateAll);
    }
    None
}

/// The token ranges of an `ALTER`'s commands: split at its commas outside brackets.
fn clickhouse_alter_commands(tokens: &[Token]) -> Vec<std::ops::Range<usize>> {
    let mut commands = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, token) in tokens.iter().enumerate() {
        match token {
            Token::LParen | Token::LBracket | Token::LBrace => depth += 1,
            Token::RParen | Token::RBracket | Token::RBrace => depth = depth.saturating_sub(1),
            Token::Comma if depth == 0 => {
                commands.push(start..i);
                start = i + 1;
            }
            _ => {}
        }
    }
    commands.push(start..tokens.len());
    commands
}

/// Whether one command of an `ALTER` is the mutation `kind` (`delete` or `update`) with a
/// `WHERE` that is always true (`WHERE 1`, `WHERE true`, `WHERE 1 = 1`…), so every row changes.
/// The condition runs to the command's end, its `SETTINGS` or a `;`.
fn clickhouse_mutation_of_every_row(command: &[Token], kind: &str) -> bool {
    let mut depth = 0usize;
    let mut found_kind = false;
    let mut condition = None;
    for (i, token) in command.iter().enumerate() {
        match token {
            Token::LParen | Token::LBracket | Token::LBrace => depth += 1,
            Token::RParen | Token::RBracket | Token::RBrace => depth = depth.saturating_sub(1),
            _ if depth == 0 => match plain_word(token).as_deref() {
                Some(word) if word == kind => found_kind = true,
                Some("where") if found_kind => {
                    condition = Some(i + 1);
                    break;
                }
                _ => {}
            },
            _ => {}
        }
    }
    let Some(start) = condition else {
        return false;
    };
    let condition: Vec<String> = command[start..]
        .iter()
        .take_while(|token| {
            !matches!(token, Token::SemiColon | Token::EOF)
                && plain_word(token).as_deref() != Some("settings")
        })
        .map(Token::to_string)
        .collect();
    Parser::new(&ClickHouseDialect {})
        .try_with_sql(&condition.join(" "))
        .and_then(|mut parser| parser.parse_expr())
        .is_ok_and(|expr| always_true(&expr))
}

/// A condition true for every row whatever the row holds: a non-zero number, `true`, a literal
/// equal to itself, and those combined with `AND`, `OR` or brackets.
fn always_true(expr: &Expr) -> bool {
    match expr {
        Expr::Value(value) => match &value.value {
            SqlValue::Boolean(b) => *b,
            SqlValue::Number(n, _) => n.parse::<f64>().is_ok_and(|n| n != 0.0),
            _ => false,
        },
        Expr::Nested(inner) => always_true(inner),
        Expr::BinaryOp { left, op, right } => match op {
            BinaryOperator::Or => always_true(left) || always_true(right),
            BinaryOperator::And => always_true(left) && always_true(right),
            BinaryOperator::Eq => match (left.as_ref(), right.as_ref()) {
                // `NULL = NULL` is not true.
                (Expr::Value(l), Expr::Value(r)) => l.value != SqlValue::Null && l.value == r.value,
                _ => false,
            },
            _ => false,
        },
        _ => false,
    }
}

/// The risk of a statement of HiveServer2's engines (Hive, Spark SQL, Impala) that replaces data
/// without saying `DELETE`, `TRUNCATE` or `DROP` first: `OVERWRITE` anywhere (`INSERT OVERWRITE
/// TABLE | DIRECTORY …`, `LOAD DATA … OVERWRITE INTO TABLE …`, Hive's `FROM … INSERT OVERWRITE`)
/// empties the table, the partition or the directory before writing, like a `TRUNCATE`; and
/// `ALTER TABLE … DROP` drops partitions (their rows) or columns. Words are read with sqlparser's
/// tokenizer, so a name or a string that says `overwrite` is not one; an open quote reads
/// nothing.
fn hive_risk(sql: &str) -> Option<Risk> {
    let tokens = Tokenizer::new(&HiveDialect {}, sql).tokenize().ok()?;
    let words: Vec<String> = tokens.iter().filter_map(plain_word).collect();
    if words.iter().any(|word| word == "overwrite") {
        Some(Risk::Truncate)
    } else if words.first().is_some_and(|word| word == "alter")
        && words.iter().any(|word| word == "drop")
    {
        Some(Risk::Drop)
    } else {
        None
    }
}

/// A word token outside quotes (`[drop]` and `"drop"` are names), in lower case.
fn plain_word(token: &Token) -> Option<String> {
    match token {
        Token::Word(word) if word.quote_style.is_none() => Some(word.value.to_ascii_lowercase()),
        _ => None,
    }
}

/// `CREATE [OR ALTER] | ALTER` of a procedure, function, trigger or view: the rest of the
/// batch is its body.
fn defines_module(tokens: &[Token]) -> bool {
    let words: Vec<String> = tokens
        .iter()
        .filter(|token| !matches!(token, Token::Whitespace(_)))
        .take(4)
        .map(|token| plain_word(token).unwrap_or_default())
        .collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let kind = match words.as_slice() {
        ["create", "or", "alter", kind, ..] | ["create" | "alter", kind, ..] => *kind,
        _ => return false,
    };
    matches!(kind, "procedure" | "proc" | "function" | "trigger" | "view")
}

/// The most serious risky word of a statement the parser cannot read. A few uses change no
/// rows and do not count, each only where nothing else can be meant: a foreign key's `ON
/// DELETE` / `ON UPDATE` action (after `REFERENCES`, followed by `CASCADE`, `RESTRICT`, `SET
/// NULL`, `SET DEFAULT` or `NO ACTION`: `SET NOCOUNT ON` followed by a `DELETE` still asks), a cursor's `FOR UPDATE`
/// (after `CURSOR`), `UPDATE STATISTICS` (`STATISTICS` is reserved: a table of that name is
/// written `[statistics]`), privilege names in `GRANT`, `REVOKE` and `DENY` (up to their `ON`,
/// `TO` or `FROM`) and a role's `DROP MEMBER`. A statement that hides a write behind one of
/// these does not compile, and a batch that does not compile runs nothing.
fn risky_words(tokens: &[Token]) -> Option<Risk> {
    let words: Vec<String> = tokens
        .iter()
        .filter(|token| !matches!(token, Token::Whitespace(_)))
        .map(|token| plain_word(token).unwrap_or_default())
        .collect();
    let mut found = None;
    // Inside `GRANT` / `REVOKE` / `DENY`, up to its `ON`, `TO` or `FROM`: privilege names.
    let mut privileges = false;
    for (i, word) in words.iter().enumerate() {
        match word.as_str() {
            "grant" | "revoke" | "deny" => privileges = true,
            "on" | "to" | "from" => privileges = false,
            _ => {}
        }
        if privileges {
            continue;
        }
        let before = i.checked_sub(1).map(|j| words[j].as_str());
        let after = words.get(i + 1).map(String::as_str);
        let earlier = |w: &str| words[..i].iter().any(|seen| seen == w);
        let then = words.get(i + 2).map(String::as_str);
        let referential_action = before == Some("on")
            && earlier("references")
            && match after {
                Some("cascade" | "restrict") => true,
                Some("set") => matches!(then, Some("null" | "default")),
                Some("no") => then == Some("action"),
                _ => false,
            };
        let cursor_option = word == "update" && before == Some("for") && earlier("cursor");
        let statistics = word == "update" && after == Some("statistics");
        let risk = match word.as_str() {
            // `ALTER [SERVER] ROLE … DROP MEMBER`: a role membership, not an object.
            "drop" if after == Some("member") && earlier("role") => continue,
            "drop" => Risk::Drop,
            "truncate" => Risk::Truncate,
            "delete" | "update" if !(referential_action || cursor_option || statistics) => {
                Risk::UncheckedWrite
            }
            _ => continue,
        };
        let serious = |risk: Risk| match risk {
            Risk::Drop => 3,
            Risk::Truncate => 2,
            _ => 1,
        };
        if found.is_none_or(|current| serious(risk) > serious(current)) {
            found = Some(risk);
        }
    }
    found
}

/// The statements of a T-SQL batch, split where the SQL Server splitter splits outside a
/// `DECLARE`: at `;` outside quotes, comments and `BEGIN … END` / `CASE … END` blocks (`BEGIN
/// TRAN` and the like are not blocks).
fn tsql_statements(tokens: &[Token]) -> Vec<String> {
    let next_word = |from: usize| tokens[from + 1..].iter().find_map(plain_word);
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate() {
        match (token, plain_word(token).as_deref()) {
            (Token::SemiColon, _) if depth == 0 => {
                statements.push(std::mem::take(&mut current));
                continue;
            }
            (_, Some("begin")) => {
                if !matches!(
                    next_word(i).as_deref(),
                    Some("tran" | "transaction" | "distributed" | "dialog" | "conversation")
                ) {
                    depth += 1;
                }
            }
            (_, Some("case")) => depth += 1,
            (_, Some("end")) if next_word(i).as_deref() != Some("conversation") => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        current.push_str(&token.to_string());
    }
    statements.push(current);
    statements.retain(|statement| !statement.trim().is_empty());
    statements
}

/// sqlparser's dialect for one of our engines (by `Dialect::name`).
pub(crate) fn sql_dialect(engine: &str) -> Box<dyn SqlDialect> {
    match engine {
        "postgres" => Box::new(PostgreSqlDialect {}),
        "sqlite" => Box::new(SQLiteDialect {}),
        "mysql" | "mariadb" => Box::new(MySqlDialect {}),
        "duckdb" => Box::new(DuckDbDialect {}),
        "sqlserver" => Box::new(MsSqlDialect {}),
        "clickhouse" => Box::new(ClickHouseDialect {}),
        "oracle" => Box::new(OracleDialect {}),
        // libSQL reads SQL as SQLite does.
        "libsql" => Box::new(SQLiteDialect {}),
        // GoogleSQL, which BigQuery shares.
        "spanner" => Box::new(BigQueryDialect {}),
        // HiveServer2's engines: backquoted names, strings in both quotes.
        "hive" | "spark" | "kyuubi" | "impala" => Box::new(HiveDialect {}),
        _ => Box::new(GenericDialect {}),
    }
}

/// A statement as its engine's dialect reads it (ADR-065, SDB-518): which bytes are code and
/// which are comments, from the dialect's own `code_ranges` and `comment_ranges`, the reading its
/// splitter shares.
/// The guard never decides on its own what a comment is: a `#` is one only where the dialect
/// says so, and a block comment nests only where the dialect nests it. Its first word is the
/// dialect's scanner's, where the dialect has one (`Dialect::first_word`, SDB-455).
struct Lexical<'a> {
    sql: &'a str,
    /// The statement's first word, as the dialect's scanner reads it; `None` for a dialect
    /// without one, whose first word is read from `code` and `comments`.
    scanned_first_word: Option<String>,
    /// Whether each byte is code.
    code: Vec<bool>,
    /// The comments, in order.
    comments: Vec<Range<usize>>,
}

impl<'a> Lexical<'a> {
    /// `sql` read by the dialect named `engine` (`Dialect::name`); standard SQL for a name the
    /// core has no dialect for.
    fn of(engine: &str, sql: &'a str) -> Self {
        let dialect = spelaion_dialect::for_engine(engine)
            .unwrap_or_else(|| Arc::new(spelaion_dialect::StandardDialect::named("standard")));
        Self::read_by(dialect.as_ref(), sql)
    }

    fn read_by(dialect: &dyn Dialect, sql: &'a str) -> Self {
        let mut code = vec![false; sql.len()];
        for range in dialect.code_ranges(sql) {
            code[range].fill(true);
        }
        let comments = dialect
            .comment_ranges(sql)
            .unwrap_or_else(|| comments_between(dialect, sql, &code));
        Self {
            sql,
            scanned_first_word: dialect.first_word(sql),
            code,
            comments,
        }
    }

    /// The first word of the statement in lower case, after white space and comments; empty
    /// when something else comes first (a string, a quoted name, a sign).
    fn first_word(&self) -> String {
        if let Some(word) = &self.scanned_first_word {
            return word.clone();
        }
        let mut i = 0;
        let mut comments = self.comments.iter().peekable();
        while i < self.sql.len() {
            if let Some(comment) = comments.next_if(|c| c.start <= i) {
                i = i.max(comment.end);
                continue;
            }
            let Some(c) = self.sql[i..].chars().next() else {
                break;
            };
            if !c.is_whitespace() {
                break;
            }
            i += c.len_utf8();
        }
        if i >= self.sql.len() || !self.code[i] {
            return String::new();
        }
        self.sql[i..]
            .chars()
            .take_while(|c| c.is_ascii_alphabetic())
            .collect::<String>()
            .to_ascii_lowercase()
    }

    /// The statement with each comment blanked (its newlines kept), for the SQL parser: the
    /// parser never reads a comment its own way.
    fn without_comments(&self) -> std::borrow::Cow<'a, str> {
        if self.comments.is_empty() {
            return std::borrow::Cow::Borrowed(self.sql);
        }
        let mut out = String::with_capacity(self.sql.len());
        let mut at = 0;
        for comment in &self.comments {
            out.push_str(&self.sql[at..comment.start]);
            out.extend(
                self.sql[comment.clone()]
                    .chars()
                    .map(|c| if c == '\n' { '\n' } else { ' ' }),
            );
            at = comment.end;
        }
        out.push_str(&self.sql[at..]);
        std::borrow::Cow::Owned(out)
    }
}

/// The comments of `sql` for a dialect that does not give them ([`Dialect::comment_ranges`]),
/// found between its `code` bytes. What is not code is a comment, a string or a quoted name. A
/// comment is told by how it opens and ends where it ends; from the first region that opens
/// otherwise (a string) on, nothing more of that stretch is taken for a comment.
fn comments_between(dialect: &dyn Dialect, sql: &str, code: &[bool]) -> Vec<Range<usize>> {
    let nested = nests_comments(dialect);
    let continued = continues_line_comments(dialect);
    let mut comments = Vec::new();
    let mut i = 0;
    while i < sql.len() {
        if code[i] {
            i += 1;
            continue;
        }
        let gap_end = (i..sql.len()).find(|&j| code[j]).unwrap_or(sql.len());
        let mut at = i;
        while at < gap_end {
            let rest = &sql[at..gap_end];
            let end = if rest.starts_with("--") || rest.starts_with('#') || rest.starts_with("//") {
                at + line_comment_len(rest, continued)
            } else if rest.starts_with("/*") {
                at + block_comment_len(rest, nested)
            } else {
                break;
            };
            comments.push(at..end);
            at = end;
        }
        i = gap_end;
    }
    comments
}

/// Whether the dialect nests block comments, as its own `code_ranges` reads them.
fn nests_comments(dialect: &dyn Dialect) -> bool {
    let probe = "/* /* */ x */";
    let x = probe.find('x').unwrap_or(0);
    !dialect.code_ranges(probe).iter().any(|r| r.contains(&x))
}

/// Whether the dialect continues a line comment past a backslash right before a line feed, as
/// its own `code_ranges` reads them (Spark, SDB-666).
fn continues_line_comments(dialect: &dyn Dialect) -> bool {
    let probe = "-- \\\nx";
    let x = probe.len() - 1;
    !dialect.code_ranges(probe).iter().any(|r| r.contains(&x))
}

/// The length of the line comment `text` starts with, its line feed included.
fn line_comment_len(text: &str, continued: bool) -> usize {
    text.match_indices('\n')
        .map(|(at, _)| at)
        .find(|&at| !(continued && text[..at].ends_with('\\')))
        .map_or(text.len(), |at| at + 1)
}

/// The length of the block comment `text` starts with, nested or not; all of `text` when it
/// does not close.
fn block_comment_len(text: &str, nested: bool) -> usize {
    let b = text.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(b"/*") && (nested || depth == 0) {
            depth += 1;
            i += 2;
        } else if b[i..].starts_with(b"*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    b.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use spelaion_dialect::SqlServerDialect;
    use spelaion_dialect::SqliteDialect;

    const NONE: Safeguards = Safeguards {
        confirm_execution: false,
        confirm_data_changes: false,
        close_idle_after: None,
        close_idle_transaction_after: None,
        manual_commit: false,
        smart_commit: false,
        confirm_agent_writes: false,
    };
    const PRODUCTION: Safeguards = Safeguards {
        confirm_execution: false,
        confirm_data_changes: true,
        close_idle_after: None,
        close_idle_transaction_after: None,
        manual_commit: false,
        smart_commit: false,
        confirm_agent_writes: false,
    };
    const EVERY_RUN: Safeguards = Safeguards {
        confirm_execution: true,
        confirm_data_changes: false,
        close_idle_after: None,
        close_idle_transaction_after: None,
        manual_commit: false,
        smart_commit: false,
        confirm_agent_writes: false,
    };

    fn risks(script: &str, production: bool) -> Vec<(usize, Risk)> {
        risks_with(script, if production { &PRODUCTION } else { &NONE })
    }

    fn risks_with(script: &str, safeguards: &Safeguards) -> Vec<(usize, Risk)> {
        script_risks(&SqliteDialect, script, safeguards)
            .into_iter()
            .map(|r| (r.index, r.risk))
            .collect()
    }

    #[test]
    fn destructive_statements_ask_everywhere() {
        let script = "select 1;
            delete from t;
            delete from t where id = 1;
            update t set x = 1;
            UPDATE t SET x = 1 WHERE id = 2;
            /* tidy */ -- up
            DROP TABLE t;
            drop view if exists v;
            insert into t values (1)";
        assert_eq!(
            risks(script, false),
            [
                (1, Risk::DeleteAll),
                (3, Risk::UpdateAll),
                (5, Risk::Drop),
                (6, Risk::Drop)
            ]
        );
    }

    #[test]
    fn writes_hidden_in_ctes_and_other_dialects_are_found() {
        assert_eq!(
            destructive(
                "postgres",
                "with gone as (delete from t returning *) select * from gone"
            ),
            Some(Risk::DeleteAll)
        );
        assert_eq!(
            destructive("postgres", "truncate table t"),
            Some(Risk::Truncate)
        );
        assert_eq!(destructive("mysql", "truncate `t`"), Some(Risk::Truncate));
        assert_eq!(
            destructive("mysql", "delete from `t` limit 10"),
            Some(Risk::DeleteAll)
        );
        assert_eq!(
            destructive("mysql", "# note\nDROP DATABASE shop"),
            Some(Risk::Drop)
        );
        assert_eq!(
            destructive("mysql", "update `t` set a = 1 where b = 2"),
            None
        );
    }

    /// SDB-518: a destructive statement after a nested block comment, on each dialect that
    /// nests them. The guard ended the comment at its first `*/` and read `c` as the first
    /// word; the parser read nested comments only for some of these engines. Found by
    /// `the_guard_reads_the_splitters_first_word`.
    #[test]
    fn destructive_statements_after_a_nested_comment_ask_where_comments_nest() {
        let nested = "/* a /* b */ c */";
        for engine in ["postgres", "duckdb", "clickhouse", "sqlserver"] {
            for (statement, risk) in [
                ("drop table t", Risk::Drop),
                ("truncate table t ((", Risk::Truncate),
                ("delete from t ((", Risk::UncheckedWrite),
                ("update t set ((", Risk::UncheckedWrite),
                ("delete from t", Risk::DeleteAll),
                ("update t set a = 1", Risk::UpdateAll),
            ] {
                assert_eq!(
                    destructive(engine, &format!("{nested}{statement}")),
                    Some(risk),
                    "{engine}: {statement}"
                );
                // Also after a line comment, and with the comment on a line of its own.
                assert_eq!(
                    destructive(engine, &format!("-- x\n{nested}\n{statement}")),
                    Some(risk),
                    "{engine}: {statement}"
                );
            }
        }
    }

    /// SDB-518, the other way: where block comments do not nest, the comment ends at its first
    /// `*/`, and what follows (`c */drop table t`) is not a DROP, though the parser alone would
    /// have read one. A DROP that really comes first still asks.
    #[test]
    fn a_drop_inside_what_only_nests_elsewhere_is_not_first() {
        for engine in ["trino", "databend", "flightsql", "sqlite", "mysql"] {
            assert_eq!(
                destructive(engine, "/* a /* b */ c */drop table t"),
                None,
                "{engine}"
            );
            assert_eq!(
                destructive(engine, "/* a /* b */drop table t"),
                Some(Risk::Drop),
                "{engine}"
            );
        }
    }

    /// SDB-517: `#` is a comment only where the dialect says so (MySQL, ClickHouse's `# `);
    /// elsewhere it is code, and no DROP after it comes first.
    #[test]
    fn a_hash_is_a_comment_only_where_the_dialect_reads_one() {
        assert_eq!(
            destructive("mysql", "# note\nDROP DATABASE shop"),
            Some(Risk::Drop)
        );
        assert_eq!(
            destructive("clickhouse", "# note\ndrop table t"),
            Some(Risk::Drop)
        );
        for engine in ["postgres", "sqlite", "duckdb", "trino", "databend"] {
            assert_eq!(
                destructive(engine, "# note\ndrop table t"),
                None,
                "{engine}"
            );
        }
        // MySQL's `--` is a comment only before white space.
        assert_eq!(
            destructive("mysql", "-- note\ndrop table t"),
            Some(Risk::Drop)
        );
        assert_eq!(destructive("mysql", "--note\ndrop table t"), None);
    }

    /// SDB-472: Dremio reads `//` as a line comment and ends a line comment at a carriage
    /// return, and it ran the DROP in each of these. Its own dialect gives the guard `drop`
    /// first; the standard reading (`flightsql`) does not read `//`, and ends `--` at the
    /// carriage return (SDB-551).
    #[test]
    fn a_drop_behind_dremios_line_comments_asks() {
        for sql in [
            "// '\ndrop table t --'",
            "-- c\rdrop table t /*\nselect 1 */",
            "// c\rdrop table t",
        ] {
            assert_eq!(destructive("dremio", sql), Some(Risk::Drop), "{sql:?}");
        }
        assert_eq!(
            destructive("flightsql", "-- c\rdrop table t /*\nselect 1 */"),
            Some(Risk::Drop)
        );
    }

    /// SDB-665: H2 reads `//` comments, nested block comments and names in backquotes, so
    /// what the standard reading takes for a string there is a statement the server runs.
    #[test]
    fn a_drop_behind_h2s_comments_and_backquotes_asks() {
        for script in [
            "// '\ndrop table t --'",
            "// c\rdrop table t",
            "// x\ndrop table t",
            "/* /* */ ' */ drop table t",
            "select 1 /* /* ' */ */ ; drop table t; --'",
            "select 1 as `a'`; drop table t; --'",
            "values (1); // '\n drop table t; --'",
        ] {
            assert_eq!(destructive("h2", script), Some(Risk::Drop), "{script:?}");
        }
    }

    /// SDB-709: in `MODE=MSSQLServer` H2 reads `[…]` as a name, so a quote inside one starts
    /// no string there and what follows runs.
    #[test]
    fn a_script_h2_may_cut_at_its_brackets_asks() {
        let dialect = spelaion_dialect::for_engine("h2").unwrap();
        for asks in [
            "select 1 as [a']; drop table t; --'",
            "select 1 as [--]; drop table t",
            "select 1; select 2 as [/*]; drop table t; --*/",
        ] {
            assert!(
                !script_risks(dialect.as_ref(), asks, &NONE).is_empty(),
                "{asks:?}"
            );
        }
        for quiet in [
            "select array['a', 'b']; select 2",
            "select 1 as [a b]; select 2",
            "select '[' from t; select ']'",
        ] {
            assert!(
                script_risks(dialect.as_ref(), quiet, &NONE).is_empty(),
                "{quiet:?}"
            );
        }
    }

    /// SDB-551: these servers end a line comment at a lone carriage return too, so the
    /// statement after one runs: `select 1 -- c\r; drop table t` is two statements there. Read
    /// to the next line feed, it was one `SELECT`, and the DROP did not ask.
    #[test]
    fn a_drop_behind_a_line_comment_ended_by_a_carriage_return_asks() {
        let cases = [
            ("postgres", "select 1 --", Risk::Drop),
            ("duckdb", "select 1 --", Risk::Drop),
            ("gizmosql", "select 1 --", Risk::Drop),
            ("sqlserver", "select 1 --", Risk::Drop),
            ("trino", "select 1 --", Risk::Drop),
            ("presto", "select 1 --", Risk::Drop),
            ("h2", "select 1 --", Risk::Drop),
            ("hsqldb", "select 1 --", Risk::Drop),
            ("spanner", "select 1 --", Risk::Drop),
            ("spanner", "select 1 #", Risk::Drop),
            ("hive", "select 1 --", Risk::Drop),
            ("spark", "select 1 --", Risk::Drop),
            ("kyuubi", "select 1 --", Risk::Drop),
            ("impala", "select 1 --", Risk::Drop),
            ("firebird", "select 1 from rdb$database --", Risk::Drop),
            ("cassandra", "select * from t --", Risk::Drop),
            ("cassandra", "select * from t //", Risk::Drop),
            ("couchbase", "select 1 --", Risk::Drop),
            ("neo4j", "RETURN 1 //", Risk::Drop),
            ("harper", "select 1 --", Risk::DeleteAll),
        ];
        for (engine, before, risk) in cases {
            let dialect = spelaion_dialect::for_engine(engine).unwrap();
            let after = match (engine, risk) {
                ("neo4j", _) => "DROP INDEX i",
                (_, Risk::DeleteAll) => "delete from t",
                _ => "drop table t",
            };
            let script = format!("{before} c\r; {after}");
            let found: Vec<Risk> = script_risks(dialect.as_ref(), &script, &NONE)
                .into_iter()
                .map(|r| r.risk)
                .collect();
            assert_eq!(found, [risk], "{engine}: {script:?}");
        }
        // Behind one at a statement's start, too, as on Dremio.
        for engine in ["postgres", "sqlserver", "trino", "gizmosql", "hive"] {
            assert_eq!(
                destructive(engine, "-- c\rdrop table t /*\nselect 1 */"),
                Some(Risk::Drop),
                "{engine}"
            );
        }
    }

    /// SDB-666: Spark reads the line after a comment that ends in a backslash as more of the
    /// comment, so a `WHERE` there filters nothing; Hive and Impala run it.
    #[test]
    fn a_where_in_a_continued_spark_comment_does_not_count() {
        let risks = |engine: &str, script: &str| -> Vec<Risk> {
            let dialect = spelaion_dialect::for_engine(engine).unwrap();
            script_risks(dialect.as_ref(), script, &NONE)
                .into_iter()
                .map(|r| r.risk)
                .collect()
        };
        for (sql, risk) in [
            ("update t set a = 1", Risk::UpdateAll),
            ("delete from t", Risk::DeleteAll),
        ] {
            let script = format!("{sql} -- in c:\\\n where id = 1");
            for engine in ["spark", "kyuubi"] {
                assert_eq!(risks(engine, &script), [risk], "{engine}: {script:?}");
            }
            for engine in ["hive", "impala"] {
                assert_eq!(risks(engine, &script), [], "{engine}: {script:?}");
            }
        }
        // What replaces data is read after the comments, wherever each engine ends them.
        for engine in ["hive", "spark", "kyuubi", "impala"] {
            assert_eq!(
                risks(engine, "insert -- c\roverwrite table t select 1"),
                [Risk::Truncate],
                "{engine}"
            );
        }
    }

    #[test]
    fn unreadable_writes_still_ask() {
        assert_eq!(
            destructive("sqlite", "delete frm t where x"),
            Some(Risk::UncheckedWrite)
        );
        assert_eq!(
            destructive("sqlite", "truncate ??? t"),
            Some(Risk::Truncate)
        );
        assert_eq!(destructive("sqlite", "selec 1"), None);
    }

    #[test]
    fn production_asks_for_every_write_but_not_for_reads() {
        let script = "select * from t; insert into t values (1); explain select 1; delete from t";
        assert_eq!(
            risks(script, true),
            [(1, Risk::DataChange), (3, Risk::DeleteAll)]
        );
        assert!(risks("insert into t values (1)", false).is_empty());
    }

    #[test]
    fn confirming_execution_asks_for_every_statement_even_reads() {
        let script = "select 1; insert into t values (1); drop table t";
        assert_eq!(
            risks_with(script, &EVERY_RUN),
            [(0, Risk::Execution), (1, Risk::Execution), (2, Risk::Drop)]
        );
        let both = PRODUCTION.tighten(EVERY_RUN);
        assert_eq!(
            risks_with(script, &both),
            [(0, Risk::Execution), (1, Risk::DataChange), (2, Risk::Drop)]
        );
        // Comments alone and an empty script have nothing to run.
        assert!(risks_with("  -- nothing\n", &EVERY_RUN).is_empty());
    }

    #[test]
    fn a_run_that_skipped_the_question_is_refused() {
        let check = |script: &str, safeguards: &Safeguards, confirmed: bool| {
            check_script(&SqliteDialect, script, safeguards, confirmed)
        };
        assert!(check("select 1", &NONE, false).is_ok());
        // Every way around the question: reads, comments, case, several statements and a
        // statement the parser cannot read.
        for script in [
            "select 1",
            "/* hi */ SELECT 1",
            "select 1; select 2",
            "explain select 1",
            "selec 1",
        ] {
            assert!(check(script, &EVERY_RUN, false).is_err(), "{script}");
            assert!(check(script, &EVERY_RUN, true).is_ok(), "{script}");
        }
        // A write after a read, in a CTE, DDL, a pragma, and a trailing comment.
        for script in [
            "select 1; insert into t values (1)",
            "INSERT INTO t VALUES (1)",
            "with x as (select 1) insert into t select * from x",
            "create table t2 (a int)",
            "pragma foreign_keys = off",
            "insert into t values (1) -- select",
        ] {
            assert!(check(script, &PRODUCTION, false).is_err(), "{script}");
            assert!(check(script, &PRODUCTION, true).is_ok(), "{script}");
        }
        assert!(check("select * from t", &PRODUCTION, false).is_ok());
        assert!(check("delete from t", &NONE, false).is_err());
    }

    /// The MySQL and MariaDB statement's risk, from every reading.
    fn mysql_risk(sql: &str, safeguards: &Safeguards) -> Option<Risk> {
        statement_risk("mysql", sql, None, safeguards)
    }

    #[test]
    fn executable_comments_are_read_both_run_and_skipped() {
        // What a server runs inside them is confirmed like any statement, MariaDB's too.
        for (sql, risk) in [
            ("/*!50000 drop table t */", Risk::Drop),
            ("/*!50000 DROP EVENT e */", Risk::Drop),
            ("/*!delete from t */", Risk::DeleteAll),
            ("/*M!100000 drop table t */", Risk::Drop),
            ("/*m!100000 truncate table t */", Risk::Truncate),
            (
                "-- c
/*M!100000 update t set a = 1 */",
                Risk::UpdateAll,
            ),
            ("select 1 /*M!100000 ; delete from t */", Risk::DeleteAll),
            // A server older than the comment, or MySQL with MariaDB's, skips the body: the
            // WHERE it would have added is not there.
            ("delete from t /*!99999 where id = 1 */", Risk::DeleteAll),
            (
                "update t set a = 1 /*M!100000 where id = 1 */",
                Risk::UpdateAll,
            ),
        ] {
            assert_eq!(mysql_risk(sql, &NONE), Some(risk), "{sql}");
        }
        for sql in [
            "/*!40101 SET @x = 1 */",
            "/*M!100616 SET @x = 1 */",
            "/*!50001 CREATE ALGORITHM=UNDEFINED */ /*!50001 VIEW v AS select 1 AS a */",
            "delete from t where id = 1 /*!50000 and a > 0 */",
            "select '/*!', 1",
        ] {
            assert_eq!(mysql_risk(sql, &NONE), None, "{sql}");
        }
        // Production confirms a data change in either reading.
        assert_eq!(
            mysql_risk("select 1 /*M!100000 , sleep(0) into @x */", &PRODUCTION),
            Some(Risk::DataChange)
        );
        assert_eq!(mysql_risk("select 1 /*!50000 , 2 */", &PRODUCTION), None);
        // Other engines keep them as comments.
        assert_eq!(
            statement_risk("postgres", "/*!50000 drop table t */", None, &NONE),
            None
        );
    }

    #[test]
    fn executable_comment_bodies_become_code() {
        assert_eq!(
            executable_bodies_as_code("a /*!50001 b */ c /*M!100616 d*/ /* e */ /*!f"),
            "a   b   c   d  /* e */  f"
        );
        assert_eq!(executable_bodies_as_code("no comments"), "no comments");
        assert_eq!(executable_comment("/* M!1 */"), None);
    }

    #[test]
    fn tsql_batches_split_like_the_sqlserver_splitter() {
        let tokens = Tokenizer::new(
            &MsSqlDialect {},
            "declare @n int = 0; while @n < 3 begin set @n += 1; end;              select case when 1 = 1 then 'a;b' end; begin tran; /* c; */ delete from t",
        )
        .tokenize()
        .unwrap();
        let parts = tsql_statements(&tokens);
        let parts: Vec<&str> = parts.iter().map(|p| p.trim()).collect();
        assert_eq!(
            parts,
            [
                "declare @n int = 0",
                "while @n < 3 begin set @n += 1; end",
                "select case when 1 = 1 then 'a;b' end",
                "begin tran",
                "/* c; */ delete from t"
            ]
        );
        assert_eq!(
            destructive(
                "sqlserver",
                "declare @n int = 0; raiserror('x', 0, 1); delete from t"
            ),
            Some(Risk::DeleteAll)
        );
    }

    fn tsql_risk(sql: &str) -> Option<Risk> {
        destructive("sqlserver", sql)
    }

    #[test]
    fn tsql_batches_without_semicolons_still_ask() {
        // The card's three batches: each runs a risky statement after another one.
        for (sql, risk) in [
            ("SELECT * FROM orders\nDROP TABLE orders", Risk::Drop),
            ("SET NOCOUNT ON\nDELETE FROM orders", Risk::UncheckedWrite),
            ("USE shop\nTRUNCATE TABLE orders", Risk::Truncate),
        ] {
            assert_eq!(tsql_risk(sql), Some(risk), "{sql}");
            let refused =
                check_script(&SqlServerDialect, sql, &NONE, false).expect_err("not confirmed");
            assert_eq!(refused.risks[0].risk, risk, "{sql}");
            assert!(check_script(&SqlServerDialect, sql, &NONE, true).is_ok());
        }
        // In a DECLARE's batch (SDB-112), with and without semicolons.
        assert_eq!(
            tsql_risk("declare @x int = 1; delete from t"),
            Some(Risk::DeleteAll)
        );
        assert_eq!(
            tsql_risk("DECLARE @x int = 0\nWHILE @x < 3 BEGIN SET @x += 1 END\nDELETE FROM t"),
            Some(Risk::UncheckedWrite)
        );
        assert_eq!(
            tsql_risk("declare @x int = 0;\nraiserror('x', 0, 1)\nupdate t set a = 1"),
            Some(Risk::UncheckedWrite)
        );
        // The most serious word decides; any case, any spacing.
        assert_eq!(
            tsql_risk("print 'x'\n\tUpDaTe t SET a = 1\nDrOp TABLE t"),
            Some(Risk::Drop)
        );
        assert_eq!(
            tsql_risk("select 1 /* note */ drop table t"),
            Some(Risk::Drop)
        );
        assert_eq!(tsql_risk("select 1 -- x\ndrop table t"), Some(Risk::Drop));
        // A backslash escapes nothing in T-SQL: the string ends at the second quote.
        assert_eq!(tsql_risk(r"select 'a\' drop table t --'"), Some(Risk::Drop));
        assert_eq!(tsql_risk("select 'it''s' drop table t"), Some(Risk::Drop));
        assert_eq!(
            tsql_risk("select N'x' truncate table t"),
            Some(Risk::Truncate)
        );
        // What looks like a word that changes no rows, used to hide a write.
        for sql in [
            "SET NOCOUNT ON\nUPDATE t SET a = 1",
            "set ansi_nulls on\ndelete t",
            "select a from t for\nupdate t set a = 1",
            "print 'x'\ncreate table c (p int references p)\nset xact_abort on\ndelete from t",
            "print 'references cursor'\nset nocount on update t set a = 1",
            "print 'x'\ncreate table c (p int references p)\nset nocount on\nupdate no set a = 1",
            "grant select on t to u\nupdate t set a = 1",
            "revoke select on t from u delete from t",
            "print 'role'\nselect 1\ndelete from t",
        ] {
            assert_eq!(tsql_risk(sql), Some(Risk::UncheckedWrite), "{sql}");
        }
        assert_eq!(
            tsql_risk("alter role r drop member u\ndrop table t"),
            Some(Risk::Drop)
        );
        // The fallback may ask once too often (a column dropped from a table).
        assert_eq!(
            tsql_risk("select 1\nalter table t drop column c"),
            Some(Risk::Drop)
        );
    }

    #[test]
    fn tsql_words_in_texts_names_and_comments_do_not_ask() {
        for sql in [
            "select 'drop table t'",
            "select [drop] from t",
            "select 1 -- drop table t",
            "print 'x'\nselect [delete], [update] from t",
            "print 'x'\nselect \"drop\" from t",
            "print 'x'\nselect 'a; drop table t; ''b'''",
            "print 'x'\nselect [a]]drop table t]",
            // T-SQL block comments nest: all of this is one comment.
            "print 'x'\n/* a /* b */ drop table t */ select 1",
            "print 'x'\nselect @delete, @update from t",
            // Words that change no rows.
            "print 'x'\ncreate table c (p int references p on delete cascade on update no action)",
            "print 'x'\nupdate statistics t",
            "ALTER SERVER ROLE dbcreator DROP MEMBER priv_login",
            "print 'x'\nalter role r drop member u",
            "print 'x'\ngrant select, update, delete on t to u",
            "print 'x'\ndeny update (a) on t to u\nrevoke delete on schema::s from u",
            "declare c cursor for select a from t for update\nopen c",
            // A procedure's body runs later, not when it is created.
            "create procedure p as\nselect 1\ndelete from t",
            "create or alter trigger tr on t after insert as\nprint 'x'\ndrop table u",
            "alter procedure p as select 1 truncate table t",
        ] {
            assert_eq!(tsql_risk(sql), None, "{sql}");
        }
        // An open quote: the tokenizer cannot read it, the first word decides as before.
        assert_eq!(tsql_risk("print 'x\ndrop table t"), None);
        assert_eq!(
            tsql_risk("delete from t where a = 'x"),
            Some(Risk::UncheckedWrite)
        );
        // Other engines keep their first-word fallback.
        assert_eq!(destructive("sqlite", "select 1 drop table t"), None);
    }

    /// ClickHouse drops columns and partitions, and wipes columns, with `ALTER TABLE`.
    #[test]
    fn clickhouse_alter_table_drops_and_clears_ask() {
        let ch = |sql: &str| destructive("clickhouse", sql);
        assert_eq!(ch("alter table t drop column c"), Some(Risk::Drop));
        assert_eq!(ch("ALTER TABLE t DROP PARTITION 202401"), Some(Risk::Drop));
        assert_eq!(ch("alter table t drop index i"), Some(Risk::Drop));
        assert_eq!(ch("alter table t clear column c"), Some(Risk::UpdateAll));
        assert_eq!(ch("drop table t"), Some(Risk::Drop));
        assert_eq!(ch("truncate table t"), Some(Risk::Truncate));
        // Mutations always have their WHERE.
        assert_eq!(ch("alter table t delete where id = 1"), None);
        assert_eq!(ch("alter table t update a = 1 where id = 1"), None);
        assert_eq!(ch("alter table t add column c UInt8"), None);
        // A name or a string that says drop is not a DROP.
        assert_eq!(ch("alter table t comment column `drop` 'drop it'"), None);
        assert_eq!(ch("select 1"), None);
    }

    /// ClickHouse also takes data out of a table with `ALTER TABLE` by moving or replacing a
    /// partition, by a TTL, and by a mutation whose `WHERE` holds for every row: each asks as
    /// the closest risk.
    #[test]
    fn clickhouse_alter_table_moves_replaces_ttls_and_whole_mutations_ask() {
        let ch = |sql: &str| destructive("clickhouse", sql);
        // The partition leaves the table, or gives way to another table's rows.
        assert_eq!(
            ch("ALTER TABLE t MOVE PARTITION 202401 TO TABLE archive"),
            Some(Risk::Drop)
        );
        assert_eq!(
            ch("alter table t move partition id '202401' to table db.archive"),
            Some(Risk::Drop)
        );
        assert_eq!(
            ch("ALTER TABLE t REPLACE PARTITION 202401 FROM t2"),
            Some(Risk::Drop)
        );
        // Rows already past a new TTL expire.
        assert_eq!(
            ch("ALTER TABLE t MODIFY TTL d + INTERVAL 1 DAY"),
            Some(Risk::DeleteAll)
        );
        assert_eq!(ch("alter table t materialize ttl"), Some(Risk::DeleteAll));
        // A column's expired values reset to their default.
        assert_eq!(
            ch("alter table t modify column c String TTL d + interval 1 day"),
            Some(Risk::UpdateAll)
        );
        // Mutations over every row.
        assert_eq!(ch("ALTER TABLE t DELETE WHERE 1"), Some(Risk::DeleteAll));
        assert_eq!(
            ch("alter table t delete where true;"),
            Some(Risk::DeleteAll)
        );
        assert_eq!(
            ch("alter table t delete where (1 = 1)"),
            Some(Risk::DeleteAll)
        );
        assert_eq!(
            ch(
                "alter table t on cluster c delete in partition 1 where 1 settings mutations_sync = 2"
            ),
            Some(Risk::DeleteAll)
        );
        assert_eq!(
            ch("alter table t update a = 0 where 1"),
            Some(Risk::UpdateAll)
        );
        assert_eq!(
            ch("alter table t update a = 0 where id = 1, update b = 0 where 1 or id = 2"),
            Some(Risk::UpdateAll)
        );
        // Mutations whose WHERE picks rows, and moves and TTLs that keep the data.
        assert_eq!(ch("alter table t delete where 0"), None);
        assert_eq!(ch("alter table t delete where null = null"), None);
        assert_eq!(ch("alter table t delete where id = 1"), None);
        assert_eq!(ch("alter table t delete where a = 1 and 1"), None);
        assert_eq!(ch("alter table t update a = 1 where id in (1, 2)"), None);
        assert_eq!(
            ch("alter table t move partition 202401 to disk 'cold'"),
            None
        );
        assert_eq!(
            ch("alter table t move partition 202401 to volume 'slow'"),
            None
        );
        assert_eq!(ch("alter table t remove ttl"), None);
        assert_eq!(ch("alter table t modify column c remove ttl"), None);
        assert_eq!(ch("alter table t attach partition 202401 from t2"), None);
        assert_eq!(
            ch("alter table t modify column c String default replace(x, 'a', 'b')"),
            None
        );
        // A name or a string that holds those words is not one.
        assert_eq!(
            ch("alter table t comment column `move` 'move partition 1 to table x'"),
            None
        );
        assert_eq!(
            ch("alter table t comment column c 'replace partition 1 from t2, modify ttl d'"),
            None
        );
        assert_eq!(ch("alter table t modify column `ttl` UInt8"), None);
        assert_eq!(
            ch("alter table `replace` modify column `ttl` String comment 'delete where 1'"),
            None
        );
        assert_eq!(ch("alter table t update c = 'where 1' where id = 1"), None);
        assert_eq!(ch("alter table t delete where c = 'x where 1'"), None);
    }

    /// HiveServer2's engines replace data with `OVERWRITE` and drop partitions with `ALTER TABLE`;
    /// the rest is read as for every engine, with Hive's quoting.
    #[test]
    fn hive_overwrites_and_partition_drops_ask() {
        for engine in ["hive", "spark", "kyuubi", "impala"] {
            let hive = |sql: &str| destructive(engine, sql);
            assert_eq!(
                hive("insert overwrite table t select * from s"),
                Some(Risk::Truncate),
                "{engine}"
            );
            assert_eq!(
                hive("INSERT OVERWRITE TABLE t PARTITION (dt = '2026-01-01') SELECT 1"),
                Some(Risk::Truncate),
                "{engine}"
            );
            assert_eq!(
                hive("insert overwrite directory '/tmp/out' select * from t"),
                Some(Risk::Truncate),
                "{engine}"
            );
            assert_eq!(
                hive("load data inpath '/x' overwrite into table t"),
                Some(Risk::Truncate),
                "{engine}"
            );
            assert_eq!(
                hive("from s insert overwrite table t select a"),
                Some(Risk::Truncate),
                "{engine}"
            );
            assert_eq!(
                hive("alter table t drop partition (dt = '2026-01-01')"),
                Some(Risk::Drop),
                "{engine}"
            );
            assert_eq!(
                hive("alter table t drop if exists partition (p = 1)"),
                Some(Risk::Drop)
            );
            assert_eq!(
                hive("drop database d cascade"),
                Some(Risk::Drop),
                "{engine}"
            );
            assert_eq!(hive("truncate table t"), Some(Risk::Truncate), "{engine}");
            assert_eq!(hive("delete from t"), Some(Risk::DeleteAll), "{engine}");
            assert_eq!(hive("delete from `t` where id = 1"), None, "{engine}");
            // Appending, adding and reading ask nothing.
            assert_eq!(hive("insert into t select * from s"), None, "{engine}");
            assert_eq!(
                hive("alter table t add partition (p = 1)"),
                None,
                "{engine}"
            );
            assert_eq!(hive("select * from t"), None, "{engine}");
            // A name or a string that says overwrite or drop is not one.
            assert_eq!(
                hive("select `overwrite`, 'overwrite', \"drop\" from t"),
                None,
                "{engine}"
            );
            assert_eq!(hive("alter table t set tblproperties ('drop' = 'x')"), None);
        }
    }

    /// Oracle (ADR-059): what sqlparser reads is checked as for every engine; a PL/SQL block
    /// it cannot read asks when it holds a risky word or dynamic SQL, and defining a unit asks
    /// nothing, since nothing runs then.
    #[test]
    fn oracle_blocks_ask_for_what_they_run() {
        let ora = |sql: &str| destructive("oracle", sql);
        assert_eq!(ora("delete from t"), Some(Risk::DeleteAll));
        assert_eq!(ora("update t set a = 1"), Some(Risk::UpdateAll));
        assert_eq!(ora("truncate table t"), Some(Risk::Truncate));
        assert_eq!(ora("drop table t purge"), Some(Risk::Drop));
        assert_eq!(ora("delete from t where id = 1"), None);
        assert_eq!(ora("select * from t"), None);
        assert_eq!(
            ora("begin delete from t; end;"),
            Some(Risk::UncheckedWrite),
            "a DELETE in a block"
        );
        assert!(ora("declare n number; begin update t set a = 1; end;").is_some());
        assert_eq!(
            ora("begin execute immediate 'dr' || 'op table t'; end;"),
            Some(Risk::UncheckedWrite),
            "dynamic SQL cannot be read"
        );
        assert_eq!(
            ora("declare c integer := dbms_sql.open_cursor; begin null; end;"),
            Some(Risk::UncheckedWrite)
        );
        assert_eq!(ora("begin dbms_output.put_line('drop it'); end;"), None);
        assert_eq!(ora("begin null; end;"), None);
        // Defining a unit runs nothing.
        assert_eq!(
            ora("create or replace procedure p as begin delete from t; end;"),
            None
        );
    }

    /// Firebird (SDB-319): what sqlparser reads is checked as for every engine; an `EXECUTE
    /// BLOCK` asks when it holds a risky word or `EXECUTE STATEMENT`, and defining a module
    /// asks nothing, since nothing runs then.
    #[test]
    fn firebird_blocks_ask_for_what_they_run() {
        let fb = |sql: &str| destructive("firebird", sql);
        assert_eq!(fb("DELETE FROM T"), Some(Risk::DeleteAll));
        assert_eq!(fb("UPDATE T SET A = 1"), Some(Risk::UpdateAll));
        assert_eq!(fb("DROP TABLE T"), Some(Risk::Drop));
        assert_eq!(fb("DELETE FROM T WHERE ID = 1"), None);
        assert_eq!(fb("SELECT * FROM RDB$DATABASE"), None);
        assert_eq!(
            fb("EXECUTE BLOCK AS BEGIN DELETE FROM T; END"),
            Some(Risk::UncheckedWrite),
            "a DELETE in a block"
        );
        assert_eq!(
            fb("EXECUTE BLOCK AS BEGIN EXECUTE STATEMENT 'DR' || 'OP TABLE T'; END"),
            Some(Risk::UncheckedWrite),
            "dynamic SQL cannot be read"
        );
        assert_eq!(
            fb("EXECUTE BLOCK RETURNS (N INTEGER) AS BEGIN N = 1; SUSPEND; END"),
            None
        );
        // A comment saying DELETE runs nothing.
        assert_eq!(fb("EXECUTE BLOCK AS BEGIN /* delete from t */ END"), None);
        // Defining a module runs nothing.
        assert_eq!(
            fb("CREATE OR ALTER PROCEDURE P AS BEGIN DELETE FROM T; END"),
            None
        );
        assert_eq!(
            fb("RECREATE TRIGGER TR FOR T BEFORE INSERT AS BEGIN DELETE FROM U; END"),
            None
        );
    }

    /// ADR-079, point 6: the engines read as standard SQL, and the risks a script gets there:
    /// the Flight SQL engines but Dremio (a dialect of its own, SDB-472), the JDBC bridge's, and
    /// someone else's plugin that names no dialect (`external`).
    const STANDARD: [&str; 5] = ["flightsql", "gizmosql", "h2", "hsqldb", "external"];

    fn standard_risks(engine: &str, script: &str) -> Vec<(usize, Risk)> {
        let dialect = spelaion_dialect::for_engine(engine).expect("a dialect");
        assert!(dialect.standard_reading(), "{engine}");
        script_risks(dialect.as_ref(), script, &Safeguards::default())
            .into_iter()
            .map(|risky| (risky.index, risky.risk))
            .collect()
    }

    #[test]
    fn a_statement_hidden_behind_a_backslash_quote_asks_on_the_standard_reading() {
        // One statement to the core, whose first word is `select`; three to a server that
        // reads `\'` as an escaped quote.
        let example = r"SELECT 'a\'b'; DROP TABLE t; SELECT 'c\'d'";
        for engine in STANDARD {
            assert_eq!(
                standard_risks(engine, example),
                [(0, Risk::OtherReading)],
                "{engine}"
            );
            let dialect = spelaion_dialect::for_engine(engine).unwrap();
            assert!(
                check_script(dialect.as_ref(), example, &Safeguards::default(), false).is_err()
            );
            // A question, not a refusal: once answered, it runs as it was split.
            assert!(check_script(dialect.as_ref(), example, &Safeguards::default(), true).is_ok());
        }
    }

    #[test]
    fn each_marker_asks_and_ordinary_text_does_not() {
        for engine in STANDARD {
            for asks in [
                r"select 'C:\data\'",
                r#"select "a\"b" from t"#,
                "select $$a; drop table t$$",
                "select $body$ a; b $body$",
                "select $_x1$ $_x1$",
                // In what the standard reading takes for a comment, too.
                r"select 1 -- it\'s",
                r#"select 1 /* \" */"#,
                // In what the splitter skips: a statement of comments only.
                "/* $$ */;\nselect 1",
                "select 1;\n-- $$\n",
            ] {
                assert!(
                    standard_risks(engine, asks)
                        .iter()
                        .any(|(_, risk)| *risk == Risk::OtherReading),
                    "{engine}: {asks:?}"
                );
            }
            for quiet in [
                "select 'a''b', \"c\"\"d\"",
                r"select '\n', 'a\b'",
                "select $1, $2 from t",
                "select '$' || 'x$'",
                "select 1 $ 2",
                "select '$1$'",
            ] {
                assert_eq!(standard_risks(engine, quiet), [], "{engine}: {quiet:?}");
            }
        }
    }

    /// SDB-666: where a `--` comment ends is not known on a server that is not, so text after a
    /// lone carriage return in one asks; the engines whose answer is known are not asked.
    #[test]
    fn a_carriage_return_in_a_comment_asks_where_the_server_is_not_known() {
        let asks = [
            // Every row, on a server that ends the comment at the line feed.
            "update t set a = 1 -- c\r where id = 1",
            "select 1 -- \r '\n; insert into t values (1); --'",
            "-- c\rselect 1",
            // The comment's opener in what the reading takes for a string, too.
            "select '--\r x'",
        ];
        for script in asks {
            for engine in ["flightsql", "external"] {
                assert_eq!(
                    standard_risks(engine, script),
                    [(0, Risk::OtherReading)],
                    "{engine}: {script:?}"
                );
            }
            for engine in ["gizmosql", "h2", "hsqldb"] {
                assert_eq!(standard_risks(engine, script), [], "{engine}: {script:?}");
            }
        }
        for quiet in [
            "select 1 -- c\r\n, 2\r\n",
            "select 1 -- c\r",
            "select 1 -- c\r\r\n, 2",
            "select 1,\r2",
            "select 1,\r2 -- c\n",
            "select '\r' -- c\nfrom t",
        ] {
            assert_eq!(standard_risks("flightsql", quiet), [], "{quiet:?}");
        }
        // The statement that holds it is the one asked about.
        assert_eq!(
            standard_risks("flightsql", "select 1;\nselect 2 -- c\r, 3;\nselect 4"),
            [(1, Risk::OtherReading)]
        );
        // At a statement's end it is white space, which the next statement answers for.
        assert_eq!(
            standard_risks("flightsql", "select 1 -- c\r;\nselect 2"),
            [(1, Risk::OtherReading)]
        );
        // A plugin that names one of the core's dialects is read by it, which knows.
        let postgres = spelaion_dialect::ExternalDialect::reading_as(Some("postgres")).unwrap();
        assert!(script_risks(&postgres, asks[0], &Safeguards::default()).is_empty());
    }

    #[test]
    fn a_risk_that_asks_already_keeps_its_name() {
        assert_eq!(
            standard_risks("flightsql", r"drop table t /* \' */"),
            [(0, Risk::Drop)]
        );
        // Every connection type asks: with no safeguards at all.
        assert_eq!(
            standard_risks("gizmosql", r"select 'a\'"),
            [(0, Risk::OtherReading)]
        );
        // Dremio has a dialect of its own, checked against the server (SDB-472): it reads a
        // backslash and a dollar quote as the standard does, so neither asks there.
        let dremio = spelaion_dialect::for_engine("dremio").unwrap();
        assert!(!dremio.standard_reading());
        for script in [r"select 'a\'", "select $$a$$"] {
            assert!(
                script_risks(dremio.as_ref(), script, &Safeguards::default()).is_empty(),
                "{script}"
            );
        }
    }

    /// A `:name` value is written in before the guard reads the text: one that ends in a
    /// backslash asks too.
    #[test]
    fn a_value_that_ends_in_a_backslash_asks() {
        let dialect = spelaion_dialect::for_engine("flightsql").unwrap();
        let values =
            std::collections::HashMap::from([("dir".to_string(), r"C:\data\".to_string())]);
        let bound = crate::bind_params(
            dialect.as_ref(),
            "select * from files where dir = :dir",
            &values,
        )
        .unwrap();
        assert!(bound.contains(r"\'"), "{bound}");
        assert_eq!(
            standard_risks("flightsql", &bound),
            [(0, Risk::OtherReading)]
        );
    }

    /// Someone else's plugin (ADR-041, point 5) is read by the dialect its manifest names: with
    /// none, as standard SQL, which asks before text its server may read otherwise; with one of
    /// the core's, by that dialect, which asks nothing new.
    #[test]
    fn a_plugin_of_someone_elses_asks_as_the_reading_it_borrows() {
        use spelaion_dialect::ExternalDialect;
        let example = r"SELECT 'a\'b'; DROP TABLE t; SELECT 'c\'d'";
        let risks = |dialect: &dyn Dialect| -> Vec<Risk> {
            script_risks(dialect, example, &Safeguards::default())
                .into_iter()
                .map(|risky| risky.risk)
                .collect()
        };
        let standard = ExternalDialect::reading_as(None).expect("standard SQL");
        assert!(standard.standard_reading());
        assert_eq!(risks(&standard), [Risk::OtherReading]);
        let postgres = ExternalDialect::reading_as(Some("postgres")).expect("PostgreSQL's");
        assert!(!postgres.standard_reading());
        assert!(!risks(&postgres).contains(&Risk::OtherReading));
    }

    /// No engine with a dialect of its own is asked anything new.
    #[test]
    fn an_engine_with_a_dialect_is_asked_nothing_new() {
        let texts = [
            r"SELECT 'a\'b'; DROP TABLE t; SELECT 'c\'d'",
            r"select 'C:\data\'",
            "select $$a; b$$",
            "select $body$ a $body$",
            r#"select "a\"b""#,
        ];
        let mut tried = 0;
        for engine in spelaion_config::Engine::ALL {
            let Some(dialect) = spelaion_dialect::for_engine(engine.as_str()) else {
                continue;
            };
            if dialect.standard_reading() {
                assert!(STANDARD.contains(&engine.as_str()), "{engine:?}");
                continue;
            }
            tried += 1;
            for text in texts {
                for production in [false, true] {
                    let safeguards = Safeguards {
                        confirm_data_changes: production,
                        ..Safeguards::default()
                    };
                    assert!(
                        script_risks(dialect.as_ref(), text, &safeguards)
                            .iter()
                            .all(|risky| risky.risk != Risk::OtherReading),
                        "{engine:?}: {text:?}"
                    );
                }
            }
        }
        assert!(tried >= 20, "{tried}");
    }

    /// SDB-561: MySQL's and MariaDB's SHOW statements only read, so a connection whose type
    /// confirms data changes asks nothing for them, and still asks for a real write.
    #[test]
    fn show_statements_ask_nothing_where_data_changes_are_confirmed() {
        let shows = [
            "show full processlist",
            "SHOW PROCESSLIST",
            "show index from t",
            "show keys from t from d",
            "show table status like 'x'",
            "show grants",
            "show grants for 'u'@'%'",
            "show warnings limit 5",
            "show errors",
            "show count(*) warnings",
            "show engine innodb status",
            "show engines",
            "show create table t",
            "show create procedure p",
            "show create database d",
            "show create schema if not exists `d`",
            "show create sequence d.s",
            "show create package body p",
            "show open tables",
            "show binary log status",
            "show replica status",
            "show profiles",
            "show explain for 1",
        ];
        for engine in ["mysql", "mariadb"] {
            let dialect = spelaion_dialect::for_engine(engine).expect("a dialect");
            for sql in shows {
                assert_eq!(
                    script_risks(dialect.as_ref(), sql, &PRODUCTION),
                    [],
                    "{engine}: {sql}"
                );
            }
            let script =
                "show full processlist;\ninsert into t values (1);\nshow create database d";
            assert_eq!(
                script_risks(dialect.as_ref(), script, &PRODUCTION)
                    .into_iter()
                    .map(|r| (r.index, r.risk))
                    .collect::<Vec<_>>(),
                [(1, Risk::DataChange)],
                "{engine}"
            );
            // Still a question: what neither sqlparser nor the narrow reader reads (a comment
            // included), and SHOW CREATE USER, which prints a password hash and stays a
            // question (ADR-053, SDB-565).
            for sql in [
                "show create user u",
                "show create database d /* why */",
                "show create database d e",
            ] {
                assert_eq!(
                    script_risks(dialect.as_ref(), sql, &PRODUCTION)
                        .into_iter()
                        .map(|r| r.risk)
                        .collect::<Vec<_>>(),
                    [Risk::DataChange],
                    "{engine}: {sql}"
                );
            }
        }
    }

    /// ADR-112 (SDB-566): on SQL Server, the system procedures, `DBCC` commands and display
    /// `SET`s a person runs to look at the server ask nothing where the type confirms data
    /// changes; whatever only looks like them still asks, every run still asks where the type
    /// confirms execution, and a read-only connection still refuses them.
    #[test]
    fn looking_at_a_sql_server_asks_nothing_where_data_changes_are_confirmed() {
        let sqlserver = |script: &str, safeguards: &Safeguards| -> Vec<(usize, Risk)> {
            script_risks(&SqlServerDialect, script, safeguards)
                .into_iter()
                .map(|r| (r.index, r.risk))
                .collect()
        };
        let looks = [
            "EXEC sp_who",
            "exec sp_who2",
            "sp_who",
            "EXEC sp_help 'dbo.orders'",
            "exec sp_helpindex 'dbo.orders'",
            "exec sp_helptext N'dbo.v'",
            "exec sp_columns orders",
            "exec sp_spaceused 'dbo.orders'",
            "exec sp_databases",
            "EXEC sys.sp_who 'active'",
            "EXEC /* who */ sp_who 'active'",
            "DBCC OPENTRAN",
            "DBCC OPENTRAN WITH TABLERESULTS, NO_INFOMSGS",
            "DBCC SQLPERF(LOGSPACE)",
            "DBCC INPUTBUFFER(52)",
            "DBCC SHOW_STATISTICS ('dbo.orders', ix_orders)",
            "SET SHOWPLAN_XML ON",
            "SET STATISTICS IO ON",
            "SET STATISTICS IO, TIME OFF",
            "SET NOCOUNT ON",
        ];
        for sql in looks {
            assert_eq!(sqlserver(sql, &PRODUCTION), [], "{sql}");
            assert_eq!(sqlserver(sql, &EVERY_RUN), [(0, Risk::Execution)], "{sql}");
            // `SET NOCOUNT ON` was a session setting a read-only connection runs already
            // (ADR-053); nothing else here is.
            assert_eq!(
                check_read_only(&SqlServerDialect, sql).is_ok(),
                sql == "SET NOCOUNT ON",
                "{sql} on a read-only connection"
            );
            assert!(
                classify_read_only("sqlserver", sql).is_err(),
                "an agent may read {sql}"
            );
        }
        // One script: only the write asks.
        assert_eq!(
            sqlserver(
                "EXEC sp_who;\nDBCC OPENTRAN;\nINSERT INTO t VALUES (1);\nSET STATISTICS IO ON;",
                &PRODUCTION
            ),
            [(2, Risk::DataChange)]
        );
        for sql in [
            "exec sp_rename 'a', 'b'",
            "exec sp_configure 'show advanced options', 1",
            "exec dbo.sp_who",
            "exec SP_WHO",
            "exec sp_who @x",
            "exec sp_who 'sa' output",
            "exec sp_who at linked",
            "exec sp_who with result sets ((a int))",
            "exec @rc = sp_who",
            "insert into t exec sp_who",
            "exec sp_spaceused 'dbo.orders', 'true'",
            "exec sp_spaceused @updateusage = 'true'",
            "exec sp_who\ninsert into t values (1)",
            "exec sp_who /* x */ insert into t values (1)",
            "dbcc checkdb",
            "dbcc checkident ('t', reseed, 0)",
            "dbcc shrinkfile (1)",
            "dbcc freeproccache",
            "dbcc sqlperf ('sys.dm_os_wait_stats', clear)",
            "dbcc opentran with stats_stream",
            "set xact_abort on",
            "set implicit_transactions on",
            "set nocount, implicit_transactions on",
            "set statistics io on insert into t values (1)",
        ] {
            assert_eq!(
                sqlserver(sql, &PRODUCTION),
                [(0, Risk::DataChange)],
                "{sql}"
            );
        }
        // Destructive statements behind one still ask as themselves.
        let behind = sqlserver("exec sp_who delete from t", &NONE);
        assert!(
            matches!(
                behind.as_slice(),
                [(0, Risk::UncheckedWrite | Risk::DeleteAll)]
            ),
            "{behind:?}"
        );
        // Only SQL Server reads them so.
        assert_eq!(risks("set statistics io on", true), [(0, Risk::DataChange)]);
    }

    /// ADR-098: a user's waivers turn off the type's data change and execution questions in
    /// the editor, never the destructive ones.
    #[test]
    fn waived_questions_go_and_destructive_ones_stay() {
        let waived = PRODUCTION.without(spelaion_config::Waivers {
            data_changes: true,
            execution: true,
            smart_commit: false,
        });
        let every_run = EVERY_RUN.without(spelaion_config::Waivers {
            data_changes: false,
            execution: true,
            smart_commit: false,
        });
        let script = "insert into t values (1);
            update t set x = 1 where id = 1;
            delete from t;
            update t set x = 1;
            drop table t;
            select 1";
        let destructive = [(2, Risk::DeleteAll), (3, Risk::UpdateAll), (4, Risk::Drop)];
        assert_eq!(risks_with(script, &waived), destructive);
        assert_eq!(risks_with(script, &every_run), destructive);
        // Without the waiver, the type asks as before.
        assert_eq!(
            risks_with(script, &PRODUCTION),
            [
                (0, Risk::DataChange),
                (1, Risk::DataChange),
                (2, Risk::DeleteAll),
                (3, Risk::UpdateAll),
                (4, Risk::Drop)
            ]
        );
    }
}
