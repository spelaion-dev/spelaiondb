//! The data search on GreptimeDB (ADR-091), which ignores its read-only transaction: nothing but
//! the statements themselves keeps the search from writing. So:
//! - only base tables of the server's own storage are read ([`not_searched`]): a view may name a
//!   function that changes the server (`flush_table`), and its text is the server's;
//! - every statement is written here, and calls only `FUNCTIONS`, all pure. A test reads every
//!   statement this file can write and fails on any other function: extending the list needs the
//!   check ADR-091 describes;
//! - the value is bound, and every column comes back as text, since the MySQL plugin reads a
//!   prepared statement's rows here (the types come from the catalog and the probe).

use spelaion_driver_api::{
    ColumnInfo, ColumnMeta, Dialect, DriverError, LogicalType, Value, bound_placeholder,
};

use super::{
    DataSearchOptions, SNIPPET_BEFORE, SNIPPET_CHARS, SearchColumn, SearchColumnKind, SearchTable,
    TableSearchSql, checked, is_search_number, qualified, read,
};
use crate::session::Session;

/// The only functions the search's statements call on GreptimeDB.
#[cfg(test)]
const FUNCTIONS: [&str; 5] = ["CAST", "lower", "strpos", "substr", "GREATEST"];

/// The storage engines whose tables are searched: GreptimeDB's own. An external table (`file`)
/// reads files of the server.
const ENGINES: [&str; 2] = ["mito", "metric"];

/// Reads what the server says a table is: its type and its storage engine, the schema and the
/// name bound.
fn table_type_sql(dialect: &dyn Dialect) -> String {
    let value = |n| bound_placeholder(dialect.name(), n);
    format!(
        "SELECT CAST(table_type AS STRING) AS spelaion_type,\n  \
         CAST(engine AS STRING) AS spelaion_engine\n\
         FROM information_schema.tables\n\
         WHERE table_schema = {} AND table_name = {}",
        value(1),
        value(2)
    )
}

/// Why `table` is not searched, if it is not: the server's catalog, asked now (the explorer's
/// list is a cached one, and calls a table what is not a view), does not say it is a base table
/// of its own storage.
pub(super) async fn not_searched(
    session: &Session,
    table: &SearchTable,
    statements: &mut Vec<String>,
) -> Result<Option<String>, DriverError> {
    let dialect = session.dialect().clone();
    let sql = table_type_sql(dialect.as_ref());
    checked(dialect.as_ref(), &sql).map_err(|e| DriverError::Other(e.to_string()))?;
    statements.push(sql.clone());
    let names = vec![table.schema.clone(), table.table.clone()];
    let rows = read(session, &sql, names).await?.rows;
    Ok(refusal(&rows))
}

/// The answer of [`not_searched`], from the catalog's rows.
fn refusal(rows: &[Vec<Value>]) -> Option<String> {
    let text = |value: Option<&Value>| match value {
        Some(Value::Text(text)) => text.clone(),
        Some(_) | None => String::new(),
    };
    let row = match rows {
        [] => return Some("GreptimeDB has no table with this name".into()),
        [row] => row,
        _ => return Some("GreptimeDB lists more than one table with this name".into()),
    };
    let (kind, engine) = (text(row.first()), text(row.get(1)));
    match kind.as_str() {
        "BASE TABLE" if ENGINES.contains(&engine.as_str()) => None,
        "BASE TABLE" => Some(format!(
            "its storage engine is \"{engine}\", and on GreptimeDB only tables of its own storage \
             ({}) are searched",
            ENGINES.join(", ")
        )),
        "VIEW" => Some(
            "it is a view, and on GreptimeDB only tables are searched: a view can call functions \
             that change the server, and the server does not enforce read-only transactions"
                .into(),
        ),
        other => Some(format!(
            "GreptimeDB says it is \"{other}\", and only its base tables are searched"
        )),
    }
}

/// How a column is searched, by the type the catalog declares: the probe's cannot tell a
/// `varbinary` from a string, nor a boolean from a number, and one of either would fail the
/// table's whole statement (bytes that are not UTF-8 have no text). Binary and JSON columns
/// (whose text is its binary form) are never searched, nor is a type not named here.
fn declared_kind(native: &str) -> Option<SearchColumnKind> {
    let native = native.trim().to_ascii_lowercase();
    match native.trim_end_matches(" unsigned") {
        "string" => Some(SearchColumnKind::Text),
        "tinyint" | "smallint" | "int" | "bigint" | "float" | "double" => {
            Some(SearchColumnKind::Number)
        }
        other if other.starts_with("decimal(") => Some(SearchColumnKind::Number),
        _ => None,
    }
}

fn is_timestamp(native: &str) -> bool {
    native.trim().to_ascii_lowercase().starts_with("timestamp(")
}

/// Whether a key column of this type can be read as text and compared with that text again.
fn is_key_type(native: &str) -> bool {
    declared_kind(native).is_some()
        || is_timestamp(native)
        || matches!(
            native.trim().to_ascii_lowercase().as_str(),
            "date" | "boolean"
        )
}

/// A table's search and what its text values are.
pub(super) struct GreptimeSearch {
    pub search: TableSearchSql,
    /// Which key columns are timestamps, whose text is always UTC.
    instants: Vec<bool>,
}

/// The statement that searches `table`, laid out as [`TableSearchSql`] says with every column as
/// text; `None` when no column is searched with these options. `probe` are the columns a
/// `SELECT *` reports, `declared` the catalog's: a column only one of them names is left out.
pub(super) fn search_sql(
    dialect: &dyn Dialect,
    table: &SearchTable,
    probe: &[ColumnMeta],
    declared: &[ColumnInfo],
    primary_key: &[String],
    value: &str,
    options: &DataSearchOptions,
) -> Option<GreptimeSearch> {
    let native = |name: &str| {
        declared
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.native_type.as_str())
    };
    let is_number = is_search_number(value);
    let columns: Vec<SearchColumn> = probe
        .iter()
        .filter_map(|c| {
            let kind = declared_kind(native(&c.name)?)?;
            let wanted = match kind {
                SearchColumnKind::Text => true,
                SearchColumnKind::Number => options.numbers && is_number,
                SearchColumnKind::LargeText | SearchColumnKind::Binary => false,
            };
            wanted.then(|| SearchColumn {
                name: c.name.clone(),
                logical: c.logical,
                kind,
            })
        })
        .collect();
    if columns.is_empty() {
        return None;
    }
    // A key that cannot be read whole as text identifies nothing here: the hits are then found
    // by their values, as in a table without a key.
    let key: Vec<(String, LogicalType, bool)> = primary_key
        .iter()
        .map(|name| {
            let native = native(name).filter(|native| is_key_type(native))?;
            let column = probe.iter().find(|c| &c.name == name)?;
            Some((name.clone(), column.logical, is_timestamp(native)))
        })
        .collect::<Option<_>>()
        .unwrap_or_default();

    let placeholder = bound_placeholder(dialect.name(), 1);
    let as_text = |expression: &str| format!("CAST({expression} AS STRING)");
    let mut select: Vec<String> = key
        .iter()
        .enumerate()
        .map(|(i, (name, _, _))| {
            let text = as_text(&dialect.quote_identifier(name));
            format!("{text} AS spelaion_k{}", i + 1)
        })
        .collect();
    let mut conditions = Vec::new();
    for (i, column) in columns.iter().enumerate() {
        let n = i + 1;
        let quoted = dialect.quote_identifier(&column.name);
        let text = as_text(&quoted);
        let (condition, shown) = match column.kind {
            SearchColumnKind::Number => (
                // The value is bound as text, which only a cast from text reads as a number.
                format!(
                    "{quoted} = CAST({} AS DECIMAL(38, 10))",
                    as_text(&placeholder)
                ),
                text.clone(),
            ),
            SearchColumnKind::Text | SearchColumnKind::LargeText | SearchColumnKind::Binary => {
                let at = if options.case_sensitive {
                    format!("strpos({text}, {placeholder})")
                } else {
                    format!("strpos(lower({text}), lower({placeholder}))")
                };
                let start = format!("GREATEST({at} - {SNIPPET_BEFORE}, 1)");
                (
                    format!("{at} > 0"),
                    format!("substr({text}, {start}, {SNIPPET_CHARS})"),
                )
            }
        };
        let matched = as_text(&format!("CASE WHEN {condition} THEN 1 ELSE 0 END"));
        select.push(format!("{matched} AS spelaion_m{n}"));
        select.push(format!("{shown} AS spelaion_s{n}"));
        if key.is_empty() {
            select.push(format!("{text} AS spelaion_r{n}"));
        }
        conditions.push(condition);
    }
    let sql = format!(
        "SELECT {}\nFROM {}\nWHERE {}\nLIMIT {}",
        select.join(",\n  "),
        qualified(dialect, &table.schema, &table.table),
        conditions.join("\n   OR "),
        options.rows_per_table
    );
    Some(GreptimeSearch {
        search: TableSearchSql {
            sql,
            params: vec![value.to_string()],
            key: key
                .iter()
                .map(|(name, logical, _)| (name.clone(), *logical))
                .collect(),
            columns,
        },
        instants: key.iter().map(|(_, _, instant)| *instant).collect(),
    })
}

impl GreptimeSearch {
    /// The rows with their values typed again: a key's and a number's by the probe's type, and
    /// the match flags as numbers. A timestamp says it is UTC (`Z`): without it the filter of a
    /// hit would be read in the session's time zone, and find another row.
    pub(super) fn typed(&self, rows: Vec<Vec<Value>>) -> Vec<Vec<Value>> {
        let keys = self.search.key.len();
        let per_column = if keys == 0 { 3 } else { 2 };
        let one = |i: usize, value: Value| {
            let Value::Text(text) = value else {
                return value;
            };
            if i < keys {
                return if self.instants[i] {
                    Value::Text(format!("{text}Z"))
                } else {
                    typed(self.search.key[i].1, text)
                };
            }
            match (i - keys) % per_column {
                0 => typed(LogicalType::Int, text),
                // The snippet is text whatever its column is.
                1 => Value::Text(text),
                _ => typed(self.search.columns[(i - keys) / per_column].logical, text),
            }
        };
        rows.into_iter()
            .map(|row| {
                row.into_iter()
                    .enumerate()
                    .map(|(i, value)| one(i, value))
                    .collect()
            })
            .collect()
    }
}

/// A value the server wrote as text, as a value of `logical` where it reads as one.
fn typed(logical: LogicalType, text: String) -> Value {
    match logical {
        LogicalType::Int => text.parse().map_or(Value::Text(text), Value::Int),
        LogicalType::Float => text.parse().map_or(Value::Text(text), Value::Float),
        LogicalType::Decimal => Value::Decimal(text),
        LogicalType::Text
        | LogicalType::Bool
        | LogicalType::Bytes
        | LogicalType::Date
        | LogicalType::Time
        | LogicalType::Timestamp
        | LogicalType::TimestampTz
        | LogicalType::Uuid
        | LogicalType::Json
        | LogicalType::Interval
        | LogicalType::Array
        | LogicalType::Native => Value::Text(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_search::probe_sql;

    fn dialect() -> std::sync::Arc<dyn Dialect> {
        spelaion_dialect::for_engine("mysql").unwrap()
    }

    /// Every type GreptimeDB declares, as its catalog writes it, with what the probe says.
    const TYPES: [(&str, LogicalType, &str); 19] = [
        ("string", LogicalType::Text, "varchar"),
        ("varbinary", LogicalType::Text, "varchar"),
        ("json", LogicalType::Json, "json"),
        ("tinyint", LogicalType::Int, "tinyint"),
        ("smallint", LogicalType::Int, "smallint"),
        ("int", LogicalType::Int, "int"),
        ("bigint", LogicalType::Int, "bigint"),
        ("tinyint unsigned", LogicalType::Int, "tinyint unsigned"),
        ("bigint unsigned", LogicalType::Decimal, "bigint unsigned"),
        ("float", LogicalType::Float, "float"),
        ("double", LogicalType::Float, "double"),
        ("decimal(10,2)", LogicalType::Decimal, "decimal"),
        ("boolean", LogicalType::Int, "tinyint"),
        ("date", LogicalType::Text, "date"),
        ("timestamp(0)", LogicalType::Text, "timestamp"),
        ("timestamp(9)", LogicalType::Text, "timestamp"),
        ("time(3)", LogicalType::Interval, "time"),
        ("vector(3)", LogicalType::Text, "varchar"),
        ("DurationMillisecond", LogicalType::Interval, "time"),
    ];

    /// A column's name that would be a call, a placeholder or the end of a name if it were not
    /// quoted.
    fn name(native: &str) -> String {
        format!("flush_table('{native}') ` @spelaion_p1 (")
    }

    fn columns() -> (Vec<ColumnMeta>, Vec<ColumnInfo>) {
        TYPES
            .iter()
            .map(|(native, logical, probed)| {
                (
                    ColumnMeta {
                        name: name(native),
                        logical: *logical,
                        native_type: (*probed).into(),
                        native_id: None,
                        origin: None,
                    },
                    ColumnInfo {
                        name: name(native),
                        native_type: (*native).into(),
                        nullable: true,
                        default: None,
                        comment: None,
                    },
                )
            })
            .unzip()
    }

    fn table() -> SearchTable {
        SearchTable {
            schema: "compact_table(`s`)".into(),
            table: "flush_table(`t`)".into(),
        }
    }

    fn all_options() -> Vec<DataSearchOptions> {
        let mut all = Vec::new();
        for case_sensitive in [false, true] {
            for numbers in [false, true] {
                for large in [false, true] {
                    all.push(DataSearchOptions {
                        case_sensitive,
                        numbers,
                        large,
                        ..DataSearchOptions::default()
                    });
                }
            }
        }
        all
    }

    /// The words of a statement's code that are followed by `(`: its calls, whatever the SQL
    /// parser would make of them. A quoted name followed by one is reported too.
    fn calls(sql: &str) -> Vec<String> {
        let mut code = vec![false; sql.len()];
        for range in dialect().code_ranges(sql) {
            code[range].fill(true);
        }
        sql.char_indices()
            .filter(|(at, c)| *c == '(' && code[*at])
            .filter_map(|(at, _)| {
                let before = sql[..at].trim_end();
                if before.ends_with('`') {
                    return Some("a quoted name".to_string());
                }
                let word: String = before
                    .chars()
                    .rev()
                    .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '.'))
                    .collect();
                (!word.is_empty()).then(|| word.chars().rev().collect())
            })
            .collect()
    }

    #[test]
    fn the_reader_of_calls_finds_them() {
        assert_eq!(
            calls("select flush_table ('t'), a.b(1), (2), `f` (1), 'g(' from `h(`"),
            ["flush_table", "a.b", "a quoted name"]
        );
    }

    /// ADR-091, point 3: whatever the table, the types, the options and the value, no statement
    /// of the search names a function that is not on the list, and each is one read.
    #[test]
    fn the_statements_call_only_the_listed_functions() {
        let dialect = dialect();
        let (probe, declared) = columns();
        let mut statements = vec![
            table_type_sql(dialect.as_ref()),
            probe_sql(dialect.as_ref(), &table()),
        ];
        let keys: Vec<Vec<String>> = std::iter::once(Vec::new())
            .chain(TYPES.iter().map(|(native, _, _)| vec![name(native)]))
            .collect();
        for options in all_options() {
            for key in &keys {
                for value in ["42", "flush_table('t')"] {
                    let found = search_sql(
                        dialect.as_ref(),
                        &table(),
                        &probe,
                        &declared,
                        key,
                        value,
                        &options,
                    )
                    .expect("a string column is always searched");
                    assert_eq!(found.search.params, [value]);
                    statements.push(found.search.sql);
                }
            }
        }
        let mut called = std::collections::BTreeSet::new();
        for sql in &statements {
            assert_eq!(checked(dialect.as_ref(), sql), Ok(()), "{sql}");
            for call in calls(sql) {
                // `DECIMAL(38, 10)` is a type, only ever what a CAST casts to.
                if call == "DECIMAL" {
                    let types = sql.matches("DECIMAL(").count();
                    assert_eq!(types, sql.matches(" AS DECIMAL(38, 10))").count(), "{sql}");
                    continue;
                }
                assert!(FUNCTIONS.contains(&call.as_str()), "{call} in {sql}");
                called.insert(call);
            }
        }
        // The list holds nothing the template does not use.
        assert_eq!(called.len(), FUNCTIONS.len(), "{called:?}");
    }

    #[test]
    fn a_columns_declared_type_decides_how_it_is_searched() {
        let (probe, declared) = columns();
        let searched = |value: &str, declared: &[ColumnInfo], numbers: bool| {
            let options = DataSearchOptions {
                numbers,
                large: true,
                ..DataSearchOptions::default()
            };
            search_sql(
                dialect().as_ref(),
                &table(),
                &probe,
                declared,
                &[],
                value,
                &options,
            )
            .map(|s| s.search.columns.into_iter().map(|c| c.name).collect())
        };
        let names = |natives: &[&str]| Some(natives.iter().map(|n| name(n)).collect::<Vec<_>>());
        assert_eq!(searched("abc", &declared, true), names(&["string"]));
        assert_eq!(searched("42", &declared, false), names(&["string"]));
        assert_eq!(
            searched("42", &declared, true),
            names(&[
                "string",
                "tinyint",
                "smallint",
                "int",
                "bigint",
                "tinyint unsigned",
                "bigint unsigned",
                "float",
                "double",
                "decimal(10,2)",
            ])
        );
        // A column the catalog does not declare is never guessed at.
        assert_eq!(searched("42", &declared[1..], false), None);
    }

    #[test]
    fn a_key_with_a_part_that_has_no_text_is_not_used() {
        let (probe, declared) = columns();
        let key = |natives: &[&str]| {
            let key: Vec<String> = natives.iter().map(|n| name(n)).collect();
            search_sql(
                dialect().as_ref(),
                &table(),
                &probe,
                &declared,
                &key,
                "abc",
                &DataSearchOptions::default(),
            )
            .unwrap()
        };
        let whole = key(&["string", "boolean", "date", "timestamp(9)"]);
        assert_eq!(whole.search.key.len(), 4);
        assert_eq!(whole.instants, [false, false, false, true]);
        for part in ["varbinary", "json", "vector(3)", "DurationMillisecond"] {
            assert!(key(&["string", part]).search.key.is_empty(), "{part}");
        }
        assert!(key(&["string", "gone"]).search.key.is_empty());
    }

    #[test]
    fn text_values_get_their_types_back() {
        let (probe, declared) = columns();
        let text = |s: &str| Value::Text(s.into());
        let keyed = search_sql(
            dialect().as_ref(),
            &table(),
            &probe,
            &declared,
            &[name("bigint"), name("timestamp(9)")],
            "abc",
            &DataSearchOptions::default(),
        )
        .unwrap();
        assert_eq!(
            keyed.typed(vec![vec![
                text("7"),
                text("1970-01-01T00:00:01.375123456"),
                text("1"),
                text("42"),
            ]]),
            [[
                Value::Int(7),
                text("1970-01-01T00:00:01.375123456Z"),
                Value::Int(1),
                text("42"),
            ]]
        );
        let numbers = DataSearchOptions {
            numbers: true,
            ..DataSearchOptions::default()
        };
        let keyless = search_sql(
            dialect().as_ref(),
            &table(),
            &probe[7..11],
            &declared,
            &[],
            "1.5",
            &numbers,
        )
        .unwrap();
        let row: Vec<Value> = ["0", "1", "1", "1", "2", "2", "1", "1.5", "1.5", "0"]
            .into_iter()
            .map(text)
            .chain([Value::Null, Value::Null])
            .collect();
        let typed = &keyless.typed(vec![row])[0];
        assert_eq!(typed[2], Value::Int(1));
        assert_eq!(typed[5], Value::Decimal("2".into()));
        assert_eq!(typed[7], text("1.5"));
        assert_eq!(typed[8], Value::Float(1.5));
        assert_eq!(typed[11], Value::Null);
    }

    #[test]
    fn only_base_tables_of_the_servers_storage_are_searched() {
        let row =
            |kind: &str, engine: &str| vec![Value::Text(kind.into()), Value::Text(engine.into())];
        assert_eq!(refusal(&[row("BASE TABLE", "mito")]), None);
        assert_eq!(refusal(&[row("BASE TABLE", "metric")]), None);
        for (rows, reason) in [
            (vec![], "no table"),
            (vec![row("VIEW", "")], "it is a view"),
            (vec![row("VIEW", "mito")], "it is a view"),
            (vec![row("LOCAL TEMPORARY", "")], "LOCAL TEMPORARY"),
            (vec![row("LOCAL TEMPORARY", "mito")], "LOCAL TEMPORARY"),
            (vec![row("BASE TABLE", "file")], "\"file\""),
            (vec![row("BASE TABLE", "")], "storage engine"),
            (vec![row("base table", "mito")], "base table"),
            (
                vec![row("BASE TABLE", "mito"), row("VIEW", "")],
                "more than one",
            ),
            (vec![vec![Value::Null, Value::Null]], "only its base tables"),
            (vec![vec![]], "only its base tables"),
        ] {
            let refused = refusal(&rows).unwrap_or_else(|| panic!("{rows:?} is searched"));
            assert!(refused.contains(reason), "{rows:?}: {refused}");
        }
    }
}
