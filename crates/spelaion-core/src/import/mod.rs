//! Importing data into a table (ADR-038): a file or pasted text, read as CSV, TSV, a JSON array
//! or a Markdown table, or a sheet of an XLSX file (SDB-390), into an existing table or a new one.
//!
//! 1. [`preview`] reads a sample of the source: its columns, the type each one looks like and
//!    the first rows. Nothing touches the database.
//! 2. [`plan_import`] writes, in the core, what will run: `DROP TABLE` (replace), `CREATE TABLE`
//!    or `ALTER TABLE … ADD` for new columns, and the statement the rows go through, and says
//!    which of them the guard asks to confirm (ADR-029). The UI shows them; it never sends SQL.
//! 3. [`run_import`] writes the same statements again, refuses a read-only connection and an
//!    unconfirmed plan that needed a confirmation, runs the DDL, and then loads the rows in
//!    transactions of `commit_every` rows through [`Connection::insert_rows`], which binds
//!    every value (or sends it as `COPY` data): nothing from the source is ever SQL text except
//!    the quoted names of the columns. A cancel or an error rolls back the transaction it
//!    happened in, so only whole committed batches stay.
//!
//! ClickHouse has no transactions (ADR-066): there the rows load into a table of our own, put
//! in place by one atomic rename at the end and dropped if the import fails ([`staged`]).
//!
//! The import runs on a session of its own (never an editor tab's, which may hold a
//! transaction, ADR-031), opened and closed by the caller.
//!
//! [`Connection::insert_rows`]: spelaion_driver_api::Connection::insert_rows

mod detect;
mod source;
mod staged;
mod xlsx;

use std::borrow::Cow;
use std::time::{Duration, Instant};

use spelaion_config::Safeguards;
use spelaion_driver_api::{
    Cell, ColumnKind as RowKind, Dialect, DriverError, InsertTarget, ObjectKind, TableInfo,
    TextRows, TransactionState,
};

pub use detect::ColumnKind;
pub use source::{
    ImportFormat, ImportSource, MAX_COLUMNS, MAX_RECORD_BYTES, MAX_WHOLE_FILE, ParseOptions,
    SourceEncoding, format_for_path, guess_options, text_format,
};

use crate::Session;
use crate::edit::run_one;
use crate::guard::{Risk, script_risks};
use crate::job::JobCancel;
use crate::objects::qualified_name;
use detect::{Formats, KindDetector, Normalizer, TargetKind, parse_offset, target_kind};
use source::RowReader;

/// Rows of the source the preview shows.
pub const IMPORT_PREVIEW_ROWS: usize = 50;
/// Characters of a value the preview shows.
pub const IMPORT_PREVIEW_CHARS: usize = 200;
/// Rows read to detect the columns' types, unless asked otherwise.
pub const DEFAULT_SAMPLE_ROWS: usize = 1_000;
/// The most rows a preview may read.
pub const MAX_SAMPLE_ROWS: usize = 100_000;
/// Rows handed to the driver at a time.
pub const IMPORT_BATCH_ROWS: usize = 5_000;
/// Rows per transaction, unless asked otherwise.
pub const DEFAULT_COMMIT_EVERY: u64 = 50_000;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("could not read {path}: {message}")]
    Io { path: String, message: String },
    /// The source cannot be read as asked (a line too long, a quote that never closes…).
    #[error("{0}")]
    Source(String),
    /// The request itself is wrong (a column mapped twice, a type that is not one…).
    #[error("{0}")]
    Invalid(String),
    #[error("a table named {0} already exists")]
    TableExists(String),
    #[error("this connection is read-only: nothing can be imported into it")]
    ReadOnly,
    #[error("this import needs a confirmation before it runs")]
    NeedsConfirmation,
    #[error("{0}")]
    Database(#[from] DriverError),
    /// A statement of the plan failed; the rows were not loaded.
    #[error("{statement} failed: {message}")]
    Statement { statement: String, message: String },
    #[error(
        "the import was cancelled: {committed} rows were committed before; the rest of that batch was rolled back"
    )]
    Cancelled { committed: u64 },
    #[error(
        "rows {first}–{last} could not be loaded: {message}. {committed} rows were committed before; that batch was rolled back"
    )]
    Failed {
        first: u64,
        last: u64,
        committed: u64,
        message: String,
    },
}

/// A column of the source as the preview saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewColumn {
    pub name: String,
    pub kind: ColumnKind,
    /// The type a new column gets on this engine.
    pub sql_type: String,
    /// A few distinct values of the sample.
    pub samples: Vec<String>,
    /// NULLs in the sample.
    pub nulls: usize,
}

/// What [`preview`] read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPreview {
    /// The options used (guessed ones, when none were given).
    pub options: ParseOptions,
    /// The encoding the source was read in (never `Auto`).
    pub encoding: SourceEncoding,
    pub columns: Vec<PreviewColumn>,
    /// The first rows, values cut to [`IMPORT_PREVIEW_CHARS`].
    pub rows: Vec<Vec<Option<String>>>,
    /// Rows read to detect the types.
    pub sampled: usize,
    /// The source has more rows than were read.
    pub more: bool,
    /// A name for a new table: the file's name, or `imported` for pasted text.
    pub suggested_table: String,
    /// The worksheets of a workbook (XLSX), in order: the sheet read is the options' or the
    /// first. Empty for the other formats.
    pub sheets: Vec<String>,
    /// The rows are put in place whole or not at all, loaded aside and swapped in (ClickHouse,
    /// ADR-066): nothing is committed in batches, and the request's `commit_every` does not apply.
    pub kept_whole: bool,
}

/// Whether an import or a copy into `engine` (a dialect name) puts the rows in place whole or not
/// at all, so that `commit_every` does not apply (ADR-066): what the copy's plan tells the copy
/// dialog, as the preview's `kept_whole` tells the import dialog (SDB-460).
pub(crate) fn keeps_whole(engine: &str) -> bool {
    staged::applies_to(engine)
}

/// Reads the start of `source` (blocking: call it off the async runtime). `options: None`
/// guesses them from the source. `engine` is the dialect name the new columns' types are for.
pub fn preview(
    source: &ImportSource,
    options: Option<&ParseOptions>,
    sample_rows: usize,
    engine: &str,
) -> Result<ImportPreview, ImportError> {
    let options = match options {
        Some(options) => options.clone(),
        None => guess_options(source)?,
    };
    let formats = formats(&options)?;
    let mut reader = RowReader::open(source, &options)?;
    let mut detectors = vec![KindDetector::default(); reader.columns.len()];
    let mut samples: Vec<Vec<String>> = vec![Vec::new(); reader.columns.len()];
    let mut rows = Vec::new();
    let limit = sample_rows.clamp(1, MAX_SAMPLE_ROWS);
    let mut more = false;
    while let Some(row) = reader.next_row()? {
        if reader.rows as usize > limit {
            more = true;
            break;
        }
        for (i, value) in row.iter().enumerate() {
            detectors[i].observe(value.as_deref(), &formats);
            if let Some(value) = value
                && samples[i].len() < 3
                && !samples[i].contains(value)
            {
                samples[i].push(cut(value));
            }
        }
        if rows.len() < IMPORT_PREVIEW_ROWS {
            rows.push(
                row.into_iter()
                    .map(|v| v.map(|v| cut(&v)))
                    .collect::<Vec<_>>(),
            );
        }
    }
    let columns = reader
        .columns
        .iter()
        .zip(detectors)
        .zip(samples)
        .map(|((name, detector), samples)| PreviewColumn {
            name: name.clone(),
            kind: detector.kind(),
            sql_type: detector.sql_type(engine),
            samples,
            nulls: detector.nulls,
        })
        .collect();
    Ok(ImportPreview {
        sampled: (reader.rows as usize).min(limit),
        more,
        encoding: reader.encoding,
        columns,
        rows,
        suggested_table: suggested_table(source),
        sheets: reader.sheets.clone(),
        kept_whole: staged::applies_to(engine),
        options,
    })
}

fn cut(value: &str) -> String {
    match value.char_indices().nth(IMPORT_PREVIEW_CHARS) {
        Some((end, _)) => format!("{}…", &value[..end]),
        None => value.to_string(),
    }
}

/// A table name from a file's name: letters, digits and `_` (others become `_`), never starting
/// with a digit, lower case.
pub fn suggested_table(source: &ImportSource) -> String {
    let stem = match source {
        ImportSource::File(path) => path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string(),
        ImportSource::Text(_) => String::new(),
    };
    let mut name: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_lowercase().next().unwrap_or('_')
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim_matches('_')
        .chars()
        .take(60)
        .collect();
    if name.is_empty() {
        name = "imported".into();
    } else if name.starts_with(|c: char| c.is_ascii_digit()) {
        name = format!("t_{name}");
    }
    name
}

fn formats(options: &ParseOptions) -> Result<Formats, ImportError> {
    let nonempty = |f: &Option<String>| f.as_ref().filter(|f| !f.trim().is_empty()).cloned();
    Ok(Formats {
        date: nonempty(&options.date_format),
        timestamp: nonempty(&options.timestamp_format),
    })
}

/// Where the rows go.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImportTarget {
    Existing {
        schema: String,
        table: String,
    },
    /// A table created from the source's columns.
    New {
        schema: String,
        table: String,
        if_exists: IfExists,
    },
}

/// What a new table does when its name is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IfExists {
    Fail,
    /// Load into the table that is there.
    Append,
    /// Drop it and create it again (the guard asks first: a `DROP`).
    Replace,
}

/// Where one column of the source goes, in the source's order.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ColumnMapping {
    /// Not imported (deleted from the preview).
    Skip,
    /// Into this column of the table.
    Existing(String),
    /// Into a new column: of the new table, or added to the existing one.
    New { name: String, sql_type: String },
}

/// Everything an import needs; the core writes every statement from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRequest {
    pub source: ImportSource,
    pub options: ParseOptions,
    pub target: ImportTarget,
    /// One per column of the source.
    pub columns: Vec<ColumnMapping>,
    /// Rows per transaction; 0: everything in one transaction.
    pub commit_every: u64,
}

/// What will run, to show before it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPlan {
    /// Run first, in order: `DROP TABLE`, `CREATE TABLE`, `ALTER TABLE … ADD`.
    pub statements: Vec<String>,
    /// How the rows go in: `COPY … FROM STDIN` or `INSERT … VALUES (?, …)` with bound values.
    pub insert: String,
    /// Run once every row is in, in order: on ClickHouse, what puts the table of our own in
    /// place (ADR-066). Empty elsewhere.
    pub finish: Vec<String>,
    /// Tables of our own that imports into this database left behind (ClickHouse, ADR-066):
    /// shown, never dropped by the import.
    pub leftovers: Vec<String>,
    /// The table and the columns the rows go to.
    pub schema: String,
    pub table: String,
    pub columns: Vec<String>,
    /// The table is created by the import.
    pub creates_table: bool,
    /// What the guard asks to confirm: the position of the statement (`statements.len()` is the
    /// insert, the `finish` statements follow it) and why.
    pub risks: Vec<(usize, Risk)>,
}

impl ImportPlan {
    pub fn needs_confirmation(&self) -> bool {
        !self.risks.is_empty()
    }
}

/// The plan with what the load needs besides.
pub(crate) struct Resolved {
    pub(crate) plan: ImportPlan,
    target: InsertTarget,
    /// For each target column, the source column it reads.
    sources: Vec<usize>,
    kinds: Vec<TargetKind>,
    /// Each target column's type, as the table has it or as it is created.
    types: Vec<String>,
    /// The target columns whose values arrive as hex text and load as bytes: a copy's binary
    /// columns into a connection that takes bytes (SDB-464). None for a file's import.
    bytes: Vec<bool>,
    /// The table of our own the rows load into, on ClickHouse (ADR-066), qualified and quoted:
    /// dropped if the import does not end.
    staging: Option<String>,
}

/// Writes what an import will run, after checking the request against the table (blocking file
/// read of the source's header included: it is small). A read-only connection is refused.
pub async fn plan_import(
    session: &Session,
    request: &ImportRequest,
    safeguards: &Safeguards,
    read_only: bool,
) -> Result<ImportPlan, ImportError> {
    Ok(resolve(session, request, safeguards, read_only).await?.plan)
}

async fn resolve(
    session: &Session,
    request: &ImportRequest,
    safeguards: &Safeguards,
    read_only: bool,
) -> Result<Resolved, ImportError> {
    check_target(session, read_only)?;
    let source_columns = source_columns(request).await?;
    zone(&request.options)?;
    formats(&request.options)?;
    resolve_columns(
        session,
        &request.target,
        &request.columns,
        &source_columns,
        &[],
        safeguards,
        read_only,
    )
    .await
}

/// Whether rows can be loaded on this session at all: not read-only, and a connection that
/// loads rows (`insert_rows`).
fn check_target(session: &Session, read_only: bool) -> Result<(), ImportError> {
    if read_only {
        return Err(ImportError::ReadOnly);
    }
    // ADR-079, point 5 (SDB-548): never into an engine read as standard SQL.
    // An external engine's connection is limited by `open_connection` from its manifest, and
    // says the sentence below; its dialect's name does not tell how it is read.
    if let Some(engine) = spelaion_config::Engine::parse(session.dialect().name())
        .filter(|engine| *engine != spelaion_config::Engine::External)
        .filter(|engine| engine.reads_as_standard_sql())
    {
        return Err(ImportError::Invalid(format!(
            "SpelaionDB reads {}'s SQL as standard SQL, having no dialect of its own for it, so \
             it does not import or copy rows there (ADR-079)",
            engine.label()
        )));
    }
    if !session.connection().capabilities().insert_rows {
        return Err(ImportError::Invalid(
            "this connection cannot import rows (a SQLite file on a server is reached through its \
             sqlite3 shell, which cannot bind values)"
                .into(),
        ));
    }
    Ok(())
}

/// Writes what loading rows of `source_columns` into `target` runs, each source column going
/// where `columns` says, and checks it against the table. An import reads its source's columns
/// from the file; a copy (ADR-069) gives the source table's, and its `primary_key` for a new
/// table.
pub(crate) async fn resolve_columns(
    session: &Session,
    target: &ImportTarget,
    columns: &[ColumnMapping],
    source_columns: &[String],
    primary_key: &[String],
    safeguards: &Safeguards,
    read_only: bool,
) -> Result<Resolved, ImportError> {
    check_target(session, read_only)?;
    let dialect = session.dialect().clone();
    let dialect = dialect.as_ref();
    if columns.len() != source_columns.len() {
        return Err(ImportError::Invalid(format!(
            "the source has {} columns, the mapping {}: preview it again",
            source_columns.len(),
            columns.len()
        )));
    }
    let (schema, table, if_exists, wanted_new) = match target {
        ImportTarget::Existing { schema, table } => (schema, table, None, false),
        ImportTarget::New {
            schema,
            table,
            if_exists,
        } => (schema, table, Some(*if_exists), true),
    };
    check_name("table", table)?;
    // ClickHouse loads aside and swaps in (ADR-066), only where the swap is atomic.
    let staged = staged::applies(dialect);
    if staged {
        staged::check_atomic(session, schema).await?;
    }
    let existing = find_table(session, schema, table).await?;
    let mut statements = Vec::new();
    let mut replaced = None;
    let table_info = match (existing, if_exists) {
        (None, _) if !wanted_new => {
            return Err(ImportError::Invalid(format!("there is no table {table}")));
        }
        (None, _) => None,
        (Some(_), Some(IfExists::Fail)) => return Err(ImportError::TableExists(table.clone())),
        (Some(name), Some(IfExists::Replace)) => {
            // Loaded aside, the old table is swapped out at the end instead.
            if !staged {
                statements.push(format!(
                    "DROP TABLE {}",
                    qualified_name(dialect, schema, std::slice::from_ref(&name))
                ));
            }
            replaced = Some(name);
            None
        }
        (Some(name), _) if staged => return Err(staged::no_append(&name)),
        (Some(name), _) => Some(session.connection().describe_table(schema, &name).await?),
    };
    let table = match (&table_info, &replaced) {
        (Some(info), _) => info.object.name.clone(),
        (None, Some(name)) if staged => name.clone(),
        (None, _) => table.clone(),
    };
    let creates_table = table_info.is_none();
    let staging = staged.then(staged::staging_name);
    // The table the DDL and the rows go to: the target, or the table of our own.
    let loaded = staging.clone().unwrap_or_else(|| table.clone());
    let qualified = qualified_name(dialect, schema, std::slice::from_ref(&loaded));

    let mut targets: Vec<String> = Vec::new();
    let mut sources = Vec::new();
    let mut kinds = Vec::new();
    let mut types = Vec::new();
    let mut new_columns: Vec<(String, String)> = Vec::new();
    for (i, mapping) in columns.iter().enumerate() {
        let (name, native) = match mapping {
            ColumnMapping::Skip => continue,
            ColumnMapping::Existing(name) => {
                let Some(info) = table_info.as_ref() else {
                    return Err(ImportError::Invalid(format!(
                        "{name}: a new table has no existing columns"
                    )));
                };
                let column = table_column(info, name)
                    .ok_or_else(|| ImportError::Invalid(format!("{table} has no column {name}")))?;
                (column.name.clone(), column.native_type.clone())
            }
            ColumnMapping::New { name, sql_type } => {
                check_name("column", name)?;
                let sql_type = sql_type.trim();
                // Appending to a table that has the column already: it is used as it is.
                if let Some(column) = table_info.as_ref().and_then(|t| table_column(t, name)) {
                    (column.name.clone(), column.native_type.clone())
                } else {
                    check_sql_type(sql_type)?;
                    new_columns.push((name.clone(), sql_type.to_string()));
                    (name.clone(), sql_type.to_string())
                }
            }
        };
        if targets.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
            return Err(ImportError::Invalid(format!(
                "two columns of the source go to {name}"
            )));
        }
        targets.push(name);
        sources.push(i);
        kinds.push(target_kind(&native));
        types.push(native);
    }
    if targets.is_empty() {
        return Err(ImportError::Invalid("no column is imported".into()));
    }
    if creates_table {
        let mut columns: Vec<String> = new_columns
            .iter()
            .map(|(name, sql_type)| format!("  {} {sql_type}", dialect.quote_identifier(name)))
            .collect();
        // A copy's primary key (ADR-069), over columns the new table has. ClickHouse's sort key
        // is not unique: its table keeps none.
        if !primary_key.is_empty() && !staged {
            for name in primary_key {
                if !new_columns.iter().any(|(column, _)| column == name) {
                    return Err(ImportError::Invalid(format!(
                        "the primary key's column {name} is not copied"
                    )));
                }
            }
            let key: Vec<String> = primary_key
                .iter()
                .map(|name| dialect.quote_identifier(name))
                .collect();
            columns.push(format!("  PRIMARY KEY ({})", key.join(", ")));
        }
        let engine = if staged {
            format!(" {}", staged::TABLE_ENGINE)
        } else {
            String::new()
        };
        statements.push(format!(
            "CREATE TABLE {qualified} (\n{}\n){engine}",
            columns.join(",\n")
        ));
    } else {
        let add = if dialect.name() == "sqlserver" {
            "ADD"
        } else {
            "ADD COLUMN"
        };
        for (name, sql_type) in &new_columns {
            statements.push(format!(
                "ALTER TABLE {qualified} {add} {} {sql_type}",
                dialect.quote_identifier(name)
            ));
        }
    }
    let target = InsertTarget {
        schema: schema.clone(),
        table: loaded,
        columns: targets.clone(),
    };
    let insert = insert_display(dialect, &target);
    let (finish, leftovers) = match &staging {
        Some(ours) => (
            staged::finish(dialect, schema, ours, &table, replaced.is_some()),
            staged::leftovers(session, schema).await?,
        ),
        None => (Vec::new(), Vec::new()),
    };
    // The guard reads the rows' statement as the INSERT it is (`COPY` included).
    let guarded = target.insert_sql(dialect, 1, |_| "NULL".into());
    let mut risks = Vec::new();
    for (index, statement) in statements
        .iter()
        .chain([&guarded])
        .chain(&finish)
        .enumerate()
    {
        if let Some(risk) = script_risks(dialect, statement, safeguards)
            .into_iter()
            .map(|r| r.risk)
            .next()
        {
            risks.push((index, risk));
        }
    }
    Ok(Resolved {
        plan: ImportPlan {
            statements,
            insert,
            finish,
            leftovers,
            schema: schema.clone(),
            table,
            columns: targets,
            creates_table,
            risks,
        },
        target,
        sources,
        bytes: vec![false; kinds.len()],
        kinds,
        types,
        staging: staging.map(|ours| qualified_name(dialect, schema, &[ours])),
    })
}

impl Resolved {
    /// The type of each column loaded, in the order the rows have them: as the table has it, or
    /// as the import creates it.
    pub(crate) fn column_types(&self) -> &[String] {
        &self.types
    }

    /// Which columns load as bytes, each sent as hex text (a copy's binary columns, SDB-464).
    /// Only for a connection that takes bytes (`Capabilities::insert_bytes`).
    pub(crate) fn load_as_bytes(&mut self, bytes: Vec<bool>) {
        debug_assert_eq!(bytes.len(), self.kinds.len());
        self.bytes = bytes;
    }
}

/// The statement the rows go through, as shown: what the driver sends, values apart.
fn insert_display(dialect: &dyn Dialect, target: &InsertTarget) -> String {
    match dialect.name() {
        "postgres" => format!(
            "COPY {} {} FROM STDIN",
            target.qualified(dialect),
            target.column_list(dialect)
        ),
        "sqlserver" => target.insert_sql(dialect, 1, |n| format!("@P{n}")),
        // The rows are the request's body, in that format (ADR-066).
        "clickhouse" => format!(
            "INSERT INTO {} {} FORMAT TabSeparated",
            target.qualified(dialect),
            target.column_list(dialect)
        ),
        _ => target.insert_sql(dialect, 1, |_| "?".into()),
    }
}

/// The source's column names (its header, or `columnN`).
async fn source_columns(request: &ImportRequest) -> Result<Vec<String>, ImportError> {
    let source = request.source.clone();
    let options = request.options.clone();
    tokio::task::spawn_blocking(move || RowReader::open(&source, &options).map(|r| r.columns))
        .await
        .map_err(|e| ImportError::Source(e.to_string()))?
}

/// The table's name as the catalog writes it, when there is one with this name (compared
/// without case except on PostgreSQL, where quoted names keep it).
async fn find_table(
    session: &Session,
    schema: &str,
    table: &str,
) -> Result<Option<String>, ImportError> {
    let objects = session.connection().list_objects(schema).await?;
    let same = |name: &str| {
        if session.dialect().name() == "postgres" {
            name == table
        } else {
            name.eq_ignore_ascii_case(table)
        }
    };
    let found = objects
        .iter()
        .find(|o| o.name == table)
        .or_else(|| objects.iter().find(|o| same(&o.name)));
    match found {
        None => Ok(None),
        Some(o) if matches!(o.kind, ObjectKind::Table | ObjectKind::PartitionedTable) => {
            Ok(Some(o.name.clone()))
        }
        Some(o) => Err(ImportError::Invalid(format!(
            "{} is a view, not a table: rows cannot be imported into it",
            o.name
        ))),
    }
}

fn table_column<'a>(
    table: &'a TableInfo,
    name: &str,
) -> Option<&'a spelaion_driver_api::ColumnInfo> {
    table.columns.iter().find(|c| c.name == name).or_else(|| {
        table
            .columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
    })
}

/// A table or column name: not empty, no control characters, at most 128 characters. It is
/// always quoted with the engine's quoting.
fn check_name(what: &str, name: &str) -> Result<(), ImportError> {
    if name.trim().is_empty() {
        return Err(ImportError::Invalid(format!("the {what} needs a name")));
    }
    if name.chars().any(char::is_control) || name.chars().count() > 128 {
        return Err(ImportError::Invalid(format!(
            "{name:?} cannot be a {what} name: at most 128 characters and no control characters"
        )));
    }
    Ok(())
}

/// A column type typed by the user goes into `CREATE TABLE`/`ALTER TABLE` as written, so it may
/// only be words and digits, with one parenthesized list of sizes (`numeric(12, 2)`,
/// `timestamp with time zone`, `nvarchar(max)`) whose items may be types themselves, as
/// ClickHouse wraps them (`Nullable(Decimal(20, 2))`, ADR-066), up to three levels: no quotes,
/// punctuation, comments or unbalanced parentheses that could end the statement or start another.
pub fn check_sql_type(sql_type: &str) -> Result<(), ImportError> {
    let trimmed = sql_type.trim();
    if trimmed.len() <= 64 && type_ok(trimmed, 0) {
        Ok(())
    } else {
        Err(ImportError::Invalid(format!(
            "{sql_type:?} is not a column type: use words, digits and one list of sizes or types in parentheses"
        )))
    }
}

/// [`check_sql_type`] of `text` at `depth` levels of parentheses.
fn type_ok(text: &str, depth: usize) -> bool {
    let word = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ')
    };
    let text = text.trim();
    if text.is_empty() || !text.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return false;
    }
    // A type inside a wrapper is one word, with or without its own list.
    if depth > 0 && text.split('(').next().unwrap_or(text).contains(' ') {
        return false;
    }
    let Some(open) = text.find('(') else {
        return word(text);
    };
    // The parenthesis that closes the first one.
    let mut level = 0usize;
    let mut close = None;
    for (i, c) in text.char_indices().skip_while(|&(i, _)| i < open) {
        match c {
            '(' => level += 1,
            ')' => {
                level -= 1;
                if level == 0 {
                    close = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(close) = close else {
        return false;
    };
    let inner = &text[open + 1..close];
    // Items split on the commas between them, not on those inside a nested list.
    let mut items = Vec::new();
    let (mut level, mut start) = (0usize, 0usize);
    for (i, c) in inner.char_indices() {
        match c {
            '(' => level += 1,
            ')' => match level.checked_sub(1) {
                Some(l) => level = l,
                None => return false,
            },
            ',' if level == 0 => {
                items.push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    items.push(&inner[start..]);
    // Types inside the list only after a one-word head, as a wrapper writes them
    // (`Nullable(String)`): `int references users(id)` is a constraint, not a type.
    let head = text[..open].trim_end();
    let wraps = depth < 2 && !head.contains(' ');
    let item_ok = |item: &str| {
        let item = item.trim();
        !item.is_empty()
            && (item.bytes().all(|b| b.is_ascii_digit())
                || item.eq_ignore_ascii_case("max")
                || (wraps && type_ok(item, depth + 1)))
    };
    let after = &text[close + 1..];
    word(head)
        && items.into_iter().all(item_ok)
        && word(after)
        && (depth == 0 || after.trim().is_empty())
}

fn zone(options: &ParseOptions) -> Result<Option<chrono::FixedOffset>, ImportError> {
    match options.time_zone.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(text) => parse_offset(text).map(Some).ok_or_else(|| {
            ImportError::Invalid(format!(
                "{text:?} is not a time zone: use UTC or an offset such as +02:00"
            ))
        }),
    }
}

/// Rows read and committed so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportProgress {
    pub read: u64,
    pub committed: u64,
}

/// What a finished import did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSummary {
    pub schema: String,
    pub table: String,
    pub rows: u64,
    pub created_table: bool,
    pub elapsed: Duration,
}

/// How often progress is reported.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// Runs an import on `session` (the import's own): the core writes the plan again from the
/// request, refuses a read-only connection and a plan the guard asks to confirm unless
/// `confirmed`, runs its statements, and loads the rows.
#[allow(clippy::too_many_arguments)]
pub async fn run_import(
    session: &Session,
    request: &ImportRequest,
    safeguards: &Safeguards,
    read_only: bool,
    confirmed: bool,
    cancel: &JobCancel,
    progress: &(dyn Fn(ImportProgress) + Send + Sync),
) -> Result<ImportSummary, ImportError> {
    let started = Instant::now();
    let resolved = resolve(session, request, safeguards, read_only).await?;
    // Before the file is opened (and again in `run_resolved`, for every caller).
    if resolved.plan.needs_confirmation() && !confirmed {
        return Err(ImportError::NeedsConfirmation);
    }
    let normalizer = Normalizer {
        kinds: resolved.kinds.clone(),
        formats: formats(&request.options)?,
        zone: zone(&request.options)?,
        mysql: matches!(session.dialect().name(), "mysql" | "clickhouse"),
    };
    let (batches, reader) = read_batches(request);
    run_resolved(
        session,
        resolved,
        &normalizer,
        request.commit_every,
        confirmed,
        cancel,
        progress,
        batches,
        // The reader stopped without an error of its own: it either read the whole file, or it
        // panicked and the rows after its last batch were never read (SDB-163).
        async move { reader.await.is_ok() },
        started,
    )
    .await
}

/// The import's values normalised for `resolved`'s columns, from text written as the core
/// writes it (ISO dates, `true`/`false`): a copy's (ADR-069).
pub(crate) fn canonical_normalizer(session: &Session, resolved: &Resolved) -> Normalizer {
    Normalizer {
        kinds: resolved.kinds.clone(),
        formats: Formats::default(),
        zone: None,
        mysql: matches!(session.dialect().name(), "mysql" | "clickhouse"),
    }
}

/// Runs what `resolved` says on `session` and loads `batches` into it: the import's statements,
/// its rows in transactions, and ClickHouse's finish (ADR-066). `source_whole` answers, once the
/// batches end, whether the source was read to its end; if not, nothing more is committed. The
/// import's file and a copy's read (ADR-069) both load through here.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_resolved(
    session: &Session,
    resolved: Resolved,
    normalizer: &Normalizer,
    commit_every: u64,
    confirmed: bool,
    cancel: &JobCancel,
    progress: &(dyn Fn(ImportProgress) + Send + Sync),
    batches: tokio::sync::mpsc::Receiver<Batch>,
    source_whole: impl Future<Output = bool>,
    started: Instant,
) -> Result<ImportSummary, ImportError> {
    if resolved.plan.needs_confirmation() && !confirmed {
        return Err(ImportError::NeedsConfirmation);
    }
    // An import loads its rows in transactions and rolls back the one that fails: where they do
    // not hold, a failure would leave rows half loaded and the summary would be wrong (SDB-354).
    // ClickHouse loads aside and swaps in instead (ADR-066).
    if resolved.staging.is_none()
        && let Some(reason) = session.atomic_writes_refusal()
    {
        return Err(ImportError::Invalid(format!(
            "{reason}: an import that failed part of the way would leave the rows before the failure loaded"
        )));
    }
    // The import is a transaction of its own (ADR-031).
    if let Ok(TransactionState::Open | TransactionState::Failed) =
        session.connection().transaction_state().await
    {
        return Err(ImportError::Invalid(
            "a transaction is open on this session: commit or roll it back first".into(),
        ));
    }
    // The cancel reaches the session only while a step that can take long runs (the plan's
    // statements here, each batch's rows in `load`), never while the import begins, commits or
    // rolls back its transaction, drops its table of its own or puts it in place (ClickHouse's
    // finish, ADR-066): there a cancel only sets the flag the import checks right after. A
    // cancel that interrupts a transaction's own statement can leave the engine in a
    // transaction the driver does not know of (SQL Server's descriptor, SDB-448), or commit
    // rows the import then counts as rolled back.
    //
    // The table of our own, once its `CREATE TABLE` made it: only then is it ours to drop.
    let mut ours: Option<&str> = None;
    let mut failed = None;
    {
        let Some(_attached) = cancel.attach(session) else {
            return Err(ImportError::Cancelled { committed: 0 });
        };
        for (index, statement) in resolved.plan.statements.iter().enumerate() {
            if let Err(message) = run_one(session, statement).await {
                failed = Some((statement, message));
                break;
            }
            if index == 0 {
                ours = resolved.staging.as_deref();
            }
        }
    }
    if let Some((statement, message)) = failed {
        drop_ours(session, ours).await;
        return Err(ImportError::Statement {
            statement: first_line(statement),
            message,
        });
    }
    // A panic while loading (SDB-163) rolls back the batch it was in, as any failure does, and
    // the import ends with an error instead of unwinding into the app.
    let loaded = crate::panics::catch_panic(load(
        session,
        commit_every,
        &resolved,
        normalizer,
        cancel,
        progress,
        batches,
        source_whole,
    ))
    .await;
    let rows = match loaded {
        Ok(Ok(rows)) => rows,
        Ok(Err(e)) => {
            drop_ours(session, ours).await;
            return Err(e);
        }
        Err(_) => {
            if let Ok(TransactionState::Open | TransactionState::Failed) =
                session.connection().transaction_state().await
            {
                let _ = run_one(session, "ROLLBACK").await;
            }
            drop_ours(session, ours).await;
            return Err(ImportError::Invalid(format!(
                "the import stopped: {}; the batch it was loading was rolled back",
                crate::panics::INTERNAL_ERROR
            )));
        }
    };
    // Every row is in the table of our own: one atomic statement puts it in place (ADR-066),
    // unless the import was cancelled meanwhile.
    if ours.is_some() && cancel.is_cancelled() {
        drop_ours(session, ours).await;
        return Err(ImportError::Cancelled { committed: 0 });
    }
    for (index, statement) in resolved.plan.finish.iter().enumerate() {
        if let Err(message) = run_one(session, statement).await {
            if index == 0 {
                // Not swapped in: the target is as it was, and the table of our own goes.
                drop_ours(session, ours).await;
                return Err(ImportError::Statement {
                    statement: first_line(statement),
                    message,
                });
            }
            // Swapped in, but what it replaced could not be dropped: it stays, under our name.
            return Err(ImportError::Statement {
                statement: first_line(statement),
                message: format!(
                    "{message}. The {rows} rows are in {}; the table they replaced is left as {}",
                    resolved.plan.table,
                    ours.unwrap_or_default()
                ),
            });
        }
    }
    if ours.is_some() {
        // In place: every row is committed at once.
        progress(ImportProgress {
            read: rows,
            committed: rows,
        });
    }
    Ok(ImportSummary {
        schema: resolved.plan.schema,
        table: resolved.plan.table,
        rows,
        created_table: resolved.plan.creates_table,
        elapsed: started.elapsed(),
    })
}

/// Drops the table of our own an import made (ClickHouse, ADR-066), when it made one. Best
/// effort: if even this fails, the table is listed as left behind in the next import's plan.
async fn drop_ours(session: &Session, ours: Option<&str>) {
    if let Some(ours) = ours {
        let _ = run_one(session, &format!("DROP TABLE IF EXISTS {ours}")).await;
    }
}

fn first_line(statement: &str) -> String {
    let line = statement.lines().next().unwrap_or("");
    if line.len() < statement.len() {
        format!("{} …", line.trim_end_matches(" ("))
    } else {
        line.to_string()
    }
}

/// A batch of rows, each value text or `None` for NULL, or why the source stopped.
pub(crate) type Batch = Result<Vec<Vec<Option<String>>>, ImportError>;

/// Reads the source in a blocking thread, a batch at a time: at most two batches wait. The
/// channel's end alone does not say the source was read to its end: the thread's handle does
/// (it fails if the reader panicked, SDB-163), and is awaited before anything is committed.
fn read_batches(
    request: &ImportRequest,
) -> (
    tokio::sync::mpsc::Receiver<Batch>,
    tokio::task::JoinHandle<()>,
) {
    let (tx, rx) = tokio::sync::mpsc::channel::<Batch>(2);
    let source = request.source.clone();
    let options = request.options.clone();
    let reader = tokio::task::spawn_blocking(move || {
        let mut reader = match RowReader::open(&source, &options) {
            Ok(reader) => reader,
            Err(e) => {
                let _ = tx.blocking_send(Err(e));
                return;
            }
        };
        loop {
            let mut batch = Vec::with_capacity(IMPORT_BATCH_ROWS);
            let mut failed = None;
            while batch.len() < IMPORT_BATCH_ROWS {
                match reader.next_row() {
                    Ok(Some(row)) => batch.push(row),
                    Ok(None) => break,
                    Err(e) => {
                        failed = Some(e);
                        break;
                    }
                }
            }
            let done = batch.len() < IMPORT_BATCH_ROWS;
            if !batch.is_empty() && tx.blocking_send(Ok(batch)).is_err() {
                return;
            }
            if let Some(e) = failed {
                let _ = tx.blocking_send(Err(e));
                return;
            }
            if done {
                return;
            }
        }
    });
    (rx, reader)
}

/// A value on its way into the rows a driver loads.
enum Loaded<'a> {
    Text(Cow<'a, str>),
    Bytes(Vec<u8>),
}

/// The bytes of hex text (`00ff…`, either case), `None` if it is not hex.
fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| {
            let digit = |b: u8| (b as char).to_digit(16);
            Some((digit(pair[0])? * 16 + digit(pair[1])?) as u8)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
async fn load(
    session: &Session,
    commit_every: u64,
    resolved: &Resolved,
    normalizer: &Normalizer,
    cancel: &JobCancel,
    progress: &(dyn Fn(ImportProgress) + Send + Sync),
    mut batches: tokio::sync::mpsc::Receiver<Batch>,
    source_whole: impl Future<Output = bool>,
) -> Result<u64, ImportError> {
    let dialect = session.dialect().name();
    let begin = match dialect {
        "sqlserver" => "BEGIN TRANSACTION",
        "mysql" => "START TRANSACTION",
        _ => "BEGIN",
    };
    // Loaded into a table of our own (ClickHouse, ADR-066): no transactions, the whole import is
    // one unit, and nothing counts as committed until the table is put in place.
    let transactions = resolved.staging.is_none();
    let mut read = 0u64;
    let mut committed = 0u64;
    let mut in_transaction = 0u64;
    let mut open = false;
    let mut reported = Instant::now();
    let rollback = |open: bool| async move {
        if open {
            // Best effort: if even this fails, closing the session rolls it back.
            let _ = run_one(session, "ROLLBACK").await;
        }
    };
    while let Some(batch) = batches.recv().await {
        let batch = match batch {
            Ok(batch) => batch,
            Err(e) => {
                rollback(open).await;
                return Err(match e {
                    ImportError::Source(message) => ImportError::Failed {
                        first: read + 1,
                        last: read + 1,
                        committed,
                        message,
                    },
                    other => other,
                });
            }
        };
        // The batch as the columns a driver loads (in process or through a plugin): text, and
        // bytes where the copy sends them (SDB-464).
        let column_kinds: Vec<RowKind> = resolved
            .bytes
            .iter()
            .map(|&bytes| if bytes { RowKind::Bytes } else { RowKind::Text })
            .collect();
        let mut rows = TextRows::builder_with(&column_kinds);
        for (offset, row) in batch.into_iter().enumerate() {
            let mut values: Vec<Option<Loaded<'_>>> = Vec::with_capacity(resolved.sources.len());
            let mut failure = None;
            for (column, &source) in resolved.sources.iter().enumerate() {
                let Some(text) = row[source].as_deref() else {
                    values.push(None);
                    continue;
                };
                let value = if resolved.bytes[column] {
                    unhex(text)
                        .map(Loaded::Bytes)
                        .ok_or_else(|| "a binary value did not arrive as hex".to_string())
                } else {
                    normalizer.value(column, text).map(Loaded::Text)
                };
                match value {
                    Ok(value) => values.push(Some(value)),
                    Err(message) => {
                        failure = Some((column, message));
                        break;
                    }
                }
            }
            if let Some((column, message)) = failure {
                rollback(open).await;
                let row = read + offset as u64 + 1;
                return Err(ImportError::Failed {
                    first: row,
                    last: row,
                    committed,
                    message: format!("{}: {message}", resolved.target.columns[column]),
                });
            }
            rows.push_cells(values.iter().map(|value| {
                value.as_ref().map(|value| match value {
                    Loaded::Text(text) => Cell::Text(text),
                    Loaded::Bytes(bytes) => Cell::Bytes(bytes),
                })
            }))
            .map_err(|e| ImportError::Source(e.to_string()))?;
        }
        let rows = rows.finish();
        // Cut where a transaction ends, so commits fall every `commit_every` rows.
        let mut taken = 0usize;
        while taken < rows.len() {
            if cancel.is_cancelled() {
                rollback(open).await;
                return Err(ImportError::Cancelled { committed });
            }
            let room = if commit_every == 0 || !transactions {
                u64::MAX
            } else {
                commit_every - in_transaction
            };
            let length = usize::try_from(room)
                .unwrap_or(usize::MAX)
                .min(rows.len() - taken);
            let part = rows.slice(taken, length);
            taken += length;
            let count = length as u64;
            if !open && transactions {
                // Not cancellable (see `run_import`): a cancel meanwhile is seen below.
                if let Err(message) = run_one(session, begin).await {
                    return Err(ImportError::Statement {
                        statement: begin.into(),
                        message,
                    });
                }
                open = true;
            }
            // Only the rows' load is bound to the cancel; one that came already stops here.
            let Some(attached) = cancel.attach(session) else {
                rollback(open).await;
                return Err(ImportError::Cancelled { committed });
            };
            let inserted = session
                .connection()
                .insert_rows(&resolved.target, part)
                .await;
            drop(attached);
            if let Err(e) = inserted {
                rollback(open).await;
                if cancel.is_cancelled() {
                    return Err(ImportError::Cancelled { committed });
                }
                return Err(ImportError::Failed {
                    first: read + 1,
                    last: read + count,
                    committed,
                    message: e.to_string(),
                });
            }
            read += count;
            in_transaction += count;
            if transactions && commit_every > 0 && in_transaction >= commit_every {
                if cancel.is_cancelled() {
                    rollback(open).await;
                    return Err(ImportError::Cancelled { committed });
                }
                // Not cancellable either: a commit that fails is a failure, rolled back, with what
                // was committed before kept.
                commit(
                    session,
                    &mut open,
                    read,
                    &mut committed,
                    &mut in_transaction,
                )
                .await?;
            }
            if reported.elapsed() >= PROGRESS_EVERY {
                progress(ImportProgress { read, committed });
                reported = Instant::now();
            }
        }
    }
    if cancel.is_cancelled() {
        rollback(open).await;
        return Err(ImportError::Cancelled { committed });
    }
    // The source stopped without an error of its own: it either was read to its end, or its
    // reader panicked and the rows after its last batch were never read. Those are not
    // committed.
    if !source_whole.await {
        rollback(open).await;
        return Err(ImportError::Failed {
            first: read + 1,
            last: read + 1,
            committed,
            message: format!(
                "the source could not be read past this row: {}",
                crate::panics::INTERNAL_ERROR
            ),
        });
    }
    if open {
        commit(
            session,
            &mut open,
            read,
            &mut committed,
            &mut in_transaction,
        )
        .await?;
    }
    progress(ImportProgress { read, committed });
    // Loaded aside, every row read is in the table of our own, to be put in place.
    Ok(if transactions { committed } else { read })
}

async fn commit(
    session: &Session,
    open: &mut bool,
    read: u64,
    committed: &mut u64,
    in_transaction: &mut u64,
) -> Result<(), ImportError> {
    let result = run_one(session, "COMMIT").await;
    *open = false;
    match result {
        Ok(_) => {
            *committed = read;
            *in_transaction = 0;
            Ok(())
        }
        Err(message) => {
            let _ = run_one(session, "ROLLBACK").await;
            Err(ImportError::Failed {
                first: *committed + 1,
                last: read,
                committed: *committed,
                message: format!("the commit failed: {message}"),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy's binary values arrive as hex and load as their bytes (SDB-464).
    #[test]
    fn hex_turns_back_into_its_bytes() {
        assert_eq!(unhex("00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(unhex("0A0b"), Some(vec![10, 11]));
        assert_eq!(unhex(""), Some(Vec::new()));
        assert_eq!(unhex("0"), None);
        assert_eq!(unhex("zz"), None);
        assert_eq!(unhex("\\x00"), None);
        let every: Vec<u8> = (0..=255).collect();
        let hex: String = every.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(unhex(&hex), Some(every));
    }

    /// A reader that panics halfway (SDB-163). Before, the end of its channel read as the end
    /// of the file: the rows read so far were committed and the import reported success.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_import_whose_reader_panics_ends_as_an_error_and_commits_nothing() {
        use futures_util::StreamExt as _;
        use spelaion_driver_api::{ConnectParams, Driver as _};
        let dir =
            std::env::temp_dir().join(format!("spelaion-import-panic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("panic.db");
        std::fs::File::create(&db).unwrap();
        let driver = spelaion_driver_sqlite::SqliteDriver::default();
        let session = Session::new(
            driver
                .connect(&ConnectParams {
                    database: db.display().to_string(),
                    ..Default::default()
                })
                .await
                .unwrap(),
            spelaion_dialect::for_engine("sqlite").expect("a dialect"),
            std::sync::Arc::new(crate::ResultStore::new()),
        );
        crate::edit::run_one(&session, "create table t (id integer, name text)")
            .await
            .unwrap();
        // More than a batch before the row that panics: the first batch is already loaded.
        let mut text = String::from("id,name\n");
        for id in 1..=IMPORT_BATCH_ROWS + 500 {
            text.push_str(&format!("{id},n{id}\n"));
        }
        text.push_str(&format!("0,{}\n", source::TEST_PANIC_CELL));
        let source = ImportSource::Text(text);
        let shown = preview(&source, None, 100, "sqlite").unwrap();
        let request = ImportRequest {
            source,
            options: shown.options,
            target: ImportTarget::Existing {
                schema: "main".into(),
                table: "t".into(),
            },
            columns: vec![
                ColumnMapping::Existing("id".into()),
                ColumnMapping::Existing("name".into()),
            ],
            commit_every: 0,
        };
        let safeguards = Safeguards {
            confirm_execution: false,
            confirm_data_changes: false,
            close_idle_after: None,
            close_idle_transaction_after: None,
            manual_commit: false,
            smart_commit: false,
            confirm_agent_writes: false,
        };
        let nothing = |_: ImportProgress| {};
        let outcome = tokio::time::timeout(
            Duration::from_secs(30),
            run_import(
                &session,
                &request,
                &safeguards,
                false,
                true,
                &JobCancel::new(),
                &nothing,
            ),
        )
        .await
        .expect("the import must end, not wait");
        let error = outcome.expect_err("a reader that panicked is not a whole file");
        assert!(error.to_string().contains("internal error"), "{error}");
        assert!(
            error.to_string().contains("0 rows were committed"),
            "{error}"
        );
        // Nothing of it was kept, and the session still works.
        let events: Vec<crate::CoreEvent> =
            session.run_script("select count(*) from t").collect().await;
        let result = events
            .iter()
            .find_map(|e| match e {
                crate::CoreEvent::ResultStarted { result, .. } => Some(*result),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{events:?}"));
        let stored = session.results().get(result).unwrap();
        let stored = stored.read().unwrap();
        let count = spelaion_driver_api::Value::from_array(
            stored.window(0, 1)[0].column(0).as_ref(),
            0,
            stored.schema().columns[0].logical,
        )
        .unwrap();
        assert_eq!(count, spelaion_driver_api::Value::Int(0));
        drop(stored);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_typed_types_cannot_end_the_statement() {
        for ok in [
            "INTEGER",
            "numeric(12, 2)",
            "timestamp with time zone",
            "NVARCHAR(MAX)",
            "double precision",
            "DATETIME(6)",
            "varchar(80) binary",
            // ClickHouse's wrapped types (ADR-066).
            "Nullable(String)",
            "Nullable(Decimal(20, 2))",
            "LowCardinality(Nullable(String))",
            "Array(Nullable(Decimal(10, 2)))",
            "Nullable(DateTime64(6))",
        ] {
            assert!(check_sql_type(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "int); drop table users; --",
            "int -- comment",
            "text default 'x'",
            "int /* */",
            "int references users(id)",
            "int check (a > 0)",
            "(int)",
            "int(1) (2)",
            "int;",
            "\"int\"",
            "int\nprimary key",
            "int(1,)",
            // Wrapped types: still balanced, still nothing but words and sizes.
            "Nullable(String",
            "Nullable(String))",
            "Nullable(String) DEFAULT 'x'",
            "Nullable(String)) ENGINE = Log; DROP TABLE t; --",
            "Nullable(String, x String) ENGINE",
            "Nullable(DateTime64(6, 'UTC'))",
            "Nullable()",
            "Nullable(Array(Array(Array(Int8))))",
            "int references users(id)",
            "Nullable(Decimal(20, 2) x)",
        ] {
            assert!(check_sql_type(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn names_for_new_tables() {
        assert_eq!(
            suggested_table(&ImportSource::File("C:/data/Sales 2024 (Q1).csv".into())),
            "sales_2024__q1"
        );
        assert_eq!(
            suggested_table(&ImportSource::File("/tmp/2024.csv".into())),
            "t_2024"
        );
        assert_eq!(
            suggested_table(&ImportSource::Text("a,b".into())),
            "imported"
        );
        assert!(check_name("column", "a\u{0}b").is_err());
        assert!(check_name("column", "  ").is_err());
        assert!(check_name("column", "Robert'); DROP TABLE students;--").is_ok());
    }

    #[test]
    fn the_preview_detects_types_and_cuts_long_values() {
        let long = "y".repeat(IMPORT_PREVIEW_CHARS + 50);
        let text =
            format!("id,amount,flag,code,mixed,note\n1,2.50,true,007,1,{long}\n2,3,false,012,x,\n");
        let preview = preview(&ImportSource::Text(text), None, 10, "postgres").unwrap();
        let kinds: Vec<ColumnKind> = preview.columns.iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            [
                ColumnKind::Integer,
                ColumnKind::Decimal,
                ColumnKind::Boolean,
                ColumnKind::Text,
                ColumnKind::Text,
                ColumnKind::Text,
            ]
        );
        assert_eq!(preview.columns[1].sql_type, "NUMERIC");
        assert_eq!(preview.columns[5].nulls, 1);
        assert_eq!(preview.columns[0].samples, ["1", "2"]);
        assert_eq!(preview.sampled, 2);
        assert!(!preview.more);
        let cell = preview.rows[0][5].as_deref().unwrap();
        assert_eq!(cell.chars().count(), IMPORT_PREVIEW_CHARS + 1);
        assert!(cell.ends_with('…'));
        assert_eq!(preview.suggested_table, "imported");

        let many = (0..30).fold(String::from("n\n"), |s, i| format!("{s}{i}\n"));
        let preview = super::preview(&ImportSource::Text(many), None, 10, "mysql").unwrap();
        assert_eq!((preview.sampled, preview.more), (10, true));
    }
}
