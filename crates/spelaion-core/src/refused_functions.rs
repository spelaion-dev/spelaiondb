//! Which functions agents were refused because they are not on the list (ADR-072, point 7),
//! for the MCP page's Activity tab: per connection, per function, how many calls.
//!
//! The audit keeps the refusal's code (`function_not_listed`) and its text, which names the
//! function. The text is the core's own ([`AgentFunctionRefusal::NotListed`]), with what the
//! read, the write or the plan put before it; the name is read back from it here, against that
//! same text, so the two cannot drift apart.
//!
//! A function's name comes from an agent: it is data, shown as text, never interpreted.

use std::collections::HashMap;

use spelaion_store::{AuditDetailCount, AuditFilter, FailureCode};

use crate::agent_functions::AgentFunctionRefusal;

/// How many calls of one function agents were refused on one connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedFunctionCount {
    /// The connection's folder (ADR-075); `None` for a personal connection.
    pub folder: Option<String>,
    pub connection: String,
    /// As the agent wrote it, schema and quotes included (`reporting.order_total`, `"MyFunc"`).
    pub function: String,
    pub count: i64,
}

/// The function a `function_not_listed` refusal names; `None` for any other text.
pub fn refused_function(detail: &str) -> Option<String> {
    let after = AgentFunctionRefusal::NotListed(String::new()).to_string();
    // The text after the name is the core's, fixed: its last occurrence ends the name, even
    // when a quoted name holds those words.
    let before = &detail[..detail.rfind(&after)?];
    // What comes before the name (`rejected: `, `write: `…) ends in ": ", which a name holds
    // only inside quotes.
    let mut start = 0;
    let mut closing: Option<char> = None;
    let mut chars = before.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match closing {
            Some(end) if c == end => closing = None,
            Some(_) => {}
            None => match c {
                '"' => closing = Some('"'),
                '`' => closing = Some('`'),
                '[' => closing = Some(']'),
                ':' if chars.peek().map(|(_, next)| *next) == Some(' ') => start = i + 2,
                _ => {}
            },
        }
    }
    let name = &before[start..];
    (!name.is_empty()).then(|| name.to_string())
}

/// The audit's `function_not_listed` entries `filter` keeps, counted per connection and
/// function, most first. The filter's own code, if any, is replaced by that one.
pub(crate) fn refused_functions_filter(filter: AuditFilter) -> AuditFilter {
    AuditFilter {
        code: Some(FailureCode::FunctionNotListed),
        ..filter
    }
}

/// Adds up `rows` (one per refusal text) per folder, connection and function. Texts that name
/// no function are left out.
pub(crate) fn count_refused_functions(rows: Vec<AuditDetailCount>) -> Vec<RefusedFunctionCount> {
    let mut counts: HashMap<(Option<String>, String, String), i64> = HashMap::new();
    for row in rows {
        if let Some(function) = refused_function(&row.detail) {
            *counts
                .entry((row.folder, row.connection, function))
                .or_default() += row.count;
        }
    }
    let mut out: Vec<RefusedFunctionCount> = counts
        .into_iter()
        .map(
            |((folder, connection, function), count)| RefusedFunctionCount {
                folder,
                connection,
                function,
                count,
            },
        )
        .collect();
    out.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.folder.cmp(&b.folder))
            .then_with(|| a.connection.cmp(&b.connection))
            .then_with(|| a.function.cmp(&b.function))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::PlanError;
    use crate::{ReadError, WriteError};

    fn not_listed(name: &str) -> String {
        AgentFunctionRefusal::NotListed(name.into()).to_string()
    }

    /// Every text the audit keeps for the refusal gives the name back: a read's, a write's
    /// (as the MCP server writes it) and a plan's.
    #[test]
    fn the_name_comes_back_from_every_refusal_text() {
        for name in [
            "pg_sleep",
            "reporting.order_total",
            "\"MyFunc\"",
            "\"odd: name\"",
            "[weird: one]",
            "`back: tick`",
            "\"x() is not on the list of functions agents may call on this connection\"",
        ] {
            let read = ReadError::FunctionNotListed(not_listed(name)).to_string();
            let write = format!("write: {}", WriteError::FunctionNotListed(not_listed(name)));
            let plan = PlanError::FunctionNotListed(not_listed(name)).to_string();
            for detail in [read, write, plan, not_listed(name)] {
                assert_eq!(refused_function(&detail).as_deref(), Some(name), "{detail}");
            }
        }
        assert_eq!(
            refused_function("rejected: reaches outside the database"),
            None
        );
        assert_eq!(refused_function(""), None);
    }

    #[test]
    fn counts_add_up_per_connection_and_function() {
        let row =
            |folder: Option<&str>, connection: &str, detail: String, count| AuditDetailCount {
                folder: folder.map(str::to_string),
                connection: connection.into(),
                detail,
                count,
            };
        let counts = count_refused_functions(vec![
            row(
                None,
                "shop",
                ReadError::FunctionNotListed(not_listed("f")).to_string(),
                2,
            ),
            row(
                None,
                "shop",
                format!("write: {}", WriteError::FunctionNotListed(not_listed("f"))),
                1,
            ),
            row(
                Some("/repo"),
                "shop",
                ReadError::FunctionNotListed(not_listed("f")).to_string(),
                1,
            ),
            row(
                None,
                "shop",
                ReadError::FunctionNotListed(not_listed("g")).to_string(),
                1,
            ),
            row(None, "shop", "rejected: something else".into(), 9),
        ]);
        let got: Vec<_> = counts
            .iter()
            .map(|c| {
                (
                    c.folder.as_deref(),
                    c.connection.as_str(),
                    c.function.as_str(),
                    c.count,
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                (None, "shop", "f", 3),
                (None, "shop", "g", 1),
                (Some("/repo"), "shop", "f", 1),
            ]
        );
    }
}
