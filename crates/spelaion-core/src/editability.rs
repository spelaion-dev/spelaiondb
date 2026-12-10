//! Whether a result's rows can be edited, and why not (ADR-099, point 8): the page draws the
//! row edit bar only for a result the core says is editable, and otherwise says "Read-only"
//! with the reason given here. It decides nothing the edit itself does not check again:
//! [`crate::result_edit_table`] and [`crate::apply_edits`] still refuse whatever is not allowed
//! when the edit is written.

use spelaion_driver_api::TableInfo;

use crate::edit::{UpdateCopyError, query_result_table, unnamed_statement};
use crate::results::ResultId;
use crate::session::Session;

/// Why a result's rows cannot be edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnlyReason {
    /// The connection is read-only (ADR-053).
    ConnectionReadOnly,
    /// The user made the tab's session read-only (SDB-395).
    SessionReadOnly,
    /// The engine is read as standard SQL (ADR-079, point 5): the core edits no rows there.
    StandardReading,
    /// On this engine a query's rows are not matched to a table: only a table data tab edits.
    QueryOnEngine,
    /// The query is not a plain SELECT of one table (a join, an expression, a subquery or more
    /// than one statement).
    NotOneTable,
    /// The table the query names may not be the one the engine read (a temporary table or the
    /// search path may hide another).
    TableNotCertain,
    /// The query reads a view or another object that is not a table.
    NotATable,
    /// The table has no primary key: its rows cannot be told apart.
    NoPrimaryKey,
    /// The result does not hold every column of the table's primary key.
    KeyNotInResult,
    /// The result has a column twice, or one that is not the table's.
    NotTableColumns,
    /// The rows were read through another connection or in another database (SDB-137).
    OtherSource,
    /// The table was dropped or replaced since the rows were read (SDB-433).
    TableChanged,
}

/// Whether the page may offer to edit a result's rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Editability {
    Editable,
    ReadOnly(ReadOnlyReason),
}

/// A query result's editability, with the one table its rows are matched to: that table is
/// there on a read-only session too, since following its keys (SDB-93) only reads.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryEditability {
    pub table: Option<TableInfo>,
    pub editability: Editability,
}

/// Whether a query's `result` can be edited, by the rule that makes it editable (ADR-014),
/// and the table its rows are matched to ([`crate::query_key_table`]). `sql` is the statement
/// that produced it, or `None` when the page cannot name it alone (its run produced several
/// results, or the page kept no text): such a result is not matched to a table (SDB-600). The
/// session's own reasons (a read-only connection or session, a standard reading) come first. An
/// error is a failure to read the catalog, not a reason.
pub async fn query_editability(
    session: &Session,
    result: ResultId,
    sql: Option<&str>,
) -> Result<QueryEditability, String> {
    let matched = match sql {
        Some(sql) => query_result_table(session, result, sql).await,
        None => Err(unnamed_statement(session)),
    };
    let own = session.read_only_reason();
    let (table, reason) = match (matched, own) {
        (Ok((_, table)), own) => (Some(table), own),
        // The session's reason holds whatever the match found, a failure included.
        (Err(_), Some(own)) => (None, Some(own)),
        (Err(error), None) => (None, Some(query_reason(error)?)),
    };
    let editability = match reason {
        Some(reason) => Editability::ReadOnly(reason),
        None => Editability::Editable,
    };
    Ok(QueryEditability { table, editability })
}

/// Whether a table data tab of `table` can be edited: the session's own reasons first, then a
/// table without a primary key.
pub fn table_editability(session: &Session, table: &TableInfo) -> Editability {
    match session.read_only_reason() {
        Some(reason) => Editability::ReadOnly(reason),
        None if table.primary_key.is_empty() => Editability::ReadOnly(ReadOnlyReason::NoPrimaryKey),
        None => Editability::Editable,
    }
}

/// Why a query's rows are not matched to one table. The reasons that only copying rows as
/// UPDATE statements gives (SDB-388) are never reached here; they are failures, as a catalog
/// that cannot be read is.
fn query_reason(error: UpdateCopyError) -> Result<ReadOnlyReason, String> {
    match error {
        UpdateCopyError::QueryOnEngine => Ok(ReadOnlyReason::QueryOnEngine),
        UpdateCopyError::NotOneTable => Ok(ReadOnlyReason::NotOneTable),
        UpdateCopyError::TableNotCertain(_) => Ok(ReadOnlyReason::TableNotCertain),
        UpdateCopyError::TableChanged(_) => Ok(ReadOnlyReason::TableChanged),
        UpdateCopyError::NotATable(_) => Ok(ReadOnlyReason::NotATable),
        UpdateCopyError::NoPrimaryKey(_) => Ok(ReadOnlyReason::NoPrimaryKey),
        UpdateCopyError::KeyNotInResult(_) => Ok(ReadOnlyReason::KeyNotInResult),
        UpdateCopyError::ColumnTwice(_) | UpdateCopyError::NotATableColumn(_) => {
            Ok(ReadOnlyReason::NotTableColumns)
        }
        UpdateCopyError::OtherSource => Ok(ReadOnlyReason::OtherSource),
        UpdateCopyError::NoEditing
        | UpdateCopyError::Masked(_)
        | UpdateCopyError::OnlyKeyColumns
        | UpdateCopyError::NullKey(_)
        | UpdateCopyError::NoSuchRow(_)
        | UpdateCopyError::Failed(_) => Err(error.to_string()),
    }
}
