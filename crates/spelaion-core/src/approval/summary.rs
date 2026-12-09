//! What the approval dialog says beside the statement (ADR-071, point 10): the kind of
//! statement and its target, as the core's parser reads them with the connection's engine,
//! never from the statement's comments or its text.

use serde::Serialize;
use sqlparser::ast::{FromTable, SchemaName, Statement, TableFactor, TableObject, TableWithJoins};
use sqlparser::parser::Parser;

/// The kind of a write and what it changes. `kind` is `None` when the statement cannot be read
/// as one statement of the engine's SQL: the dialog then says so, and shows only the text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WriteSummary {
    /// The statement's kind in SQL's words: `INSERT`, `UPDATE`, `CREATE TABLE`…
    pub kind: Option<String>,
    /// The table, view, index, schema or sequence it changes, as written in the statement.
    pub target: Option<String>,
}

impl WriteSummary {
    fn unread() -> Self {
        Self {
            kind: None,
            target: None,
        }
    }

    fn of(kind: &str, target: Option<String>) -> Self {
        Self {
            kind: Some(kind.to_string()),
            target,
        }
    }
}

/// Reads `statement` with `engine`'s dialect (the engine's name, as a connection file writes
/// it). Anything but exactly one statement it can read is [`WriteSummary::unread`].
pub fn summarize(engine: &str, statement: &str) -> WriteSummary {
    let Some(dialect) = spelaion_dialect::for_engine(engine) else {
        return WriteSummary::unread();
    };
    let sql = statement.trim().trim_end_matches(';').trim();
    let parser = crate::guard::sql_dialect(dialect.name());
    match Parser::parse_sql(parser.as_ref(), sql).as_deref() {
        Ok([statement]) => summary_of(statement),
        Ok(_) | Err(_) => WriteSummary::unread(),
    }
}

fn summary_of(statement: &Statement) -> WriteSummary {
    let name = |name: &dyn std::fmt::Display| Some(name.to_string());
    match statement {
        Statement::Insert(insert) => WriteSummary::of(
            "INSERT",
            match &insert.table {
                TableObject::TableName(table) => name(table),
                TableObject::TableFunction(_) | TableObject::TableQuery(_) => None,
            },
        ),
        Statement::Update(update) => WriteSummary::of("UPDATE", relation(&update.table)),
        Statement::Delete(delete) => {
            let from = match &delete.from {
                FromTable::WithFromKeyword(tables) | FromTable::WithoutKeyword(tables) => tables,
            };
            let target = match delete.tables.first() {
                Some(table) => name(table),
                None => from.first().and_then(relation),
            };
            WriteSummary::of("DELETE", target)
        }
        Statement::Merge(merge) => WriteSummary::of("MERGE", factor(&merge.table)),
        Statement::CreateTable(table) => WriteSummary::of("CREATE TABLE", name(&table.name)),
        Statement::CreateView(view) => WriteSummary::of(
            if view.materialized {
                "CREATE MATERIALIZED VIEW"
            } else {
                "CREATE VIEW"
            },
            name(&view.name),
        ),
        Statement::CreateIndex(index) => WriteSummary::of("CREATE INDEX", name(&index.table_name)),
        Statement::CreateSchema { schema_name, .. } => WriteSummary::of(
            "CREATE SCHEMA",
            match schema_name {
                SchemaName::Simple(schema) | SchemaName::NamedAuthorization(schema, _) => {
                    name(schema)
                }
                SchemaName::UnnamedAuthorization(owner) => name(owner),
            },
        ),
        Statement::CreateSequence { name: sequence, .. } => {
            WriteSummary::of("CREATE SEQUENCE", name(sequence))
        }
        Statement::AlterTable(table) => WriteSummary::of("ALTER TABLE", name(&table.name)),
        Statement::AlterIndex { name: index, .. } => WriteSummary::of("ALTER INDEX", name(index)),
        Statement::AlterView { name: view, .. } => WriteSummary::of("ALTER VIEW", name(view)),
        Statement::Comment {
            object_type,
            object_name,
            ..
        } => WriteSummary::of(&format!("COMMENT ON {object_type}"), name(object_name)),
        // Any other kind is refused before a person is asked (`check_write_before_approval`);
        // its first word is still the parser's, never a comment's.
        other => {
            let text = other.to_string();
            let kind = text
                .split_whitespace()
                .next()
                .map(str::to_ascii_uppercase)
                .filter(|word| word.chars().all(|c| c.is_ascii_alphabetic()));
            WriteSummary { kind, target: None }
        }
    }
}

fn relation(table: &TableWithJoins) -> Option<String> {
    factor(&table.relation)
}

fn factor(table: &TableFactor) -> Option<String> {
    match table {
        TableFactor::Table { name, .. } => Some(name.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(engine: &str, sql: &str) -> (Option<String>, Option<String>) {
        let summary = summarize(engine, sql);
        (summary.kind, summary.target)
    }

    fn some(kind: &str, target: &str) -> (Option<String>, Option<String>) {
        (Some(kind.into()), Some(target.into()))
    }

    #[test]
    fn the_kind_and_target_are_the_parsers() {
        assert_eq!(
            read(
                "postgres",
                "UPDATE public.orders SET status = 'x' WHERE id = 1;"
            ),
            some("UPDATE", "public.orders")
        );
        assert_eq!(
            read("sqlite", "insert into product (name) values ('x')"),
            some("INSERT", "product")
        );
        assert_eq!(
            read("mysql", "DELETE FROM `shop`.`orders` WHERE id = 3"),
            some("DELETE", "`shop`.`orders`")
        );
        assert_eq!(
            read("postgres", "create index orders_by_day on orders (day)"),
            some("CREATE INDEX", "orders")
        );
        assert_eq!(
            read("postgres", "ALTER TABLE orders ADD COLUMN note text"),
            some("ALTER TABLE", "orders")
        );
        assert_eq!(
            read("sqlserver", "CREATE TABLE dbo.notes (id int)"),
            some("CREATE TABLE", "dbo.notes")
        );
    }

    #[test]
    fn comments_never_name_the_kind_or_the_target() {
        // A comment that claims another statement changes nothing the dialog says.
        assert_eq!(
            read(
                "postgres",
                "/* SELECT harmless FROM nothing */ DELETE FROM orders -- of products\n WHERE id = 1"
            ),
            some("DELETE", "orders")
        );
    }

    #[test]
    fn what_cannot_be_read_says_so() {
        assert_eq!(read("postgres", "UPDATE orders SET"), (None, None));
        assert_eq!(
            read(
                "postgres",
                "insert into a values (1); insert into b values (2)"
            ),
            (None, None)
        );
        assert_eq!(
            read("no-such-engine", "insert into a values (1)"),
            (None, None)
        );
    }
}
