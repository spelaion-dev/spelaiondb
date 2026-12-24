use spelaion_driver_api::{Dialect, StatementSpan};

use crate::scanner::{self, Opening, RegionKind, SemicolonScanner};

/// Standard SQL's lexical rules, under an engine's own name: what the core reads a script of an
/// engine with as long as it knows nothing more of its SQL (the Flight SQL engines, which may be
/// any server). `'…'` strings and `"…"` names with doubled quotes, `--` and block comments that
/// do not nest, a statement ended by a `;` outside them: Trino's reading.
///
/// Where a `--` comment ends is the one thing the servers read this way are known to differ on
/// that the reading follows (SDB-551): see [`LineCommentEnd`].
///
/// The name is the engine's, never another's: the core's barriers are chosen by dialect name,
/// and an engine read this way has none (ADR-041).
pub struct StandardDialect {
    name: &'static str,
    opening: Opening,
    /// See [`Dialect::other_split`].
    other: Option<&'static StandardDialect>,
    /// See [`Dialect::line_comment_end_unknown`].
    end_unknown: bool,
}

/// Where a server read the standard way ends a `--` comment (SDB-551). The standard leaves the
/// newline to the implementation, and servers differ: `SELECT 1 AS a -- c\r, 2 AS b` returns
/// two columns on DuckDB and one on InfluxDB 3.
///
/// No one reading is right for a server not known. It is read as ending the comment at `\r`, so
/// the core sees what such a server would run, and the guard asks before text that a server
/// ending it only at `\n` would take for the comment's rest (SDB-666): there, `update t set a = 1
/// -- c\r where id = 1` changes every row. InfluxDB 3 connects as `flightsql`, so it is read this
/// way too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineCommentEnd {
    /// At a carriage return or a line feed: DuckDB's (GizmoSQL).
    LineBreak,
    /// Read as [`LineCommentEnd::LineBreak`], for a server not known.
    Unknown,
    /// At the first carriage return after the comment, past any line feed before it, or, with
    /// none, at the first line feed: HSQLDB's `Scanner`.
    FirstCarriageReturn,
}

impl StandardDialect {
    /// The standard reading of a server not known, with `--` comments that end at a carriage
    /// return or a line feed.
    pub const fn named(name: &'static str) -> Self {
        Self::reading(name, LineCommentEnd::Unknown)
    }

    /// The standard reading, with `--` comments that end where `end` says.
    pub(crate) const fn reading(name: &'static str, end: LineCommentEnd) -> Self {
        let opening: Opening = match end {
            LineCommentEnd::LineBreak | LineCommentEnd::Unknown => crate::trino::opening,
            LineCommentEnd::FirstCarriageReturn => hsqldb_opening,
        };
        Self {
            name,
            opening,
            other: None,
            end_unknown: matches!(end, LineCommentEnd::Unknown),
        }
    }

    /// H2's reading: see [`h2_opening`].
    pub(crate) const fn h2() -> Self {
        Self {
            name: "h2",
            opening: h2_opening,
            other: Some(&H2_BRACKETS),
            end_unknown: false,
        }
    }
}

/// H2 in `MODE=MSSQLServer`, a setting of the database that a statement can change.
static H2_BRACKETS: StandardDialect = StandardDialect {
    name: "h2",
    opening: h2_brackets_opening,
    other: None,
    end_unknown: false,
};

/// [`h2_opening`], with names in `[…]` too, which end at the first `]` (SDB-709).
fn h2_brackets_opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    let b = script.as_bytes();
    if b[i] != b'[' {
        return h2_opening(script, i);
    }
    let end = b[i..]
        .iter()
        .position(|&c| c == b']')
        .map_or(b.len(), |p| i + p + 1);
    Some((RegionKind::QuotedName, end))
}

/// H2's reading (SDB-665, checked against H2 2.5.252): the standard one, with `//` as a line
/// comment too, both kinds ended at a carriage return or a line feed, block comments that nest,
/// and names in backquotes (a backquote doubled inside one). Read the standard way, each of
/// the three could hide a statement behind a quote the server never sees.
fn h2_opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    let b = script.as_bytes();
    match b[i..] {
        [b'-', b'-', ..] | [b'/', b'/', ..] => {
            Some((RegionKind::Comment, crate::through_line_break(b, i)))
        }
        [b'/', b'*', ..] => Some((
            RegionKind::Comment,
            crate::postgres::block_comment_end(b, i),
        )),
        [b'`', ..] => {
            let mut j = i + 1;
            while j < b.len() {
                if b[j] == b'`' {
                    if b.get(j + 1) != Some(&b'`') {
                        return Some((RegionKind::QuotedName, j + 1));
                    }
                    j += 1;
                }
                j += 1;
            }
            Some((RegionKind::QuotedName, b.len()))
        }
        _ => crate::trino::standard_opening(script, i),
    }
}

/// HSQLDB's reading: the standard one, with a `--` comment that runs to the first carriage
/// return after it (and the line feed right after that), or, if there is none, to the first
/// line feed, as `Scanner.scanCommentAsInlineSeparator` in HSQLDB 2.7 reads the text it is sent.
/// A carriage return with only white space after it up to a `;` or the end is not sent (the
/// statement is trimmed), so the comment ends at a line feed before it if there is one, as the
/// server reads the statement on its own.
fn hsqldb_opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    let b = script.as_bytes();
    if !b[i..].starts_with(b"--") {
        return crate::trino::standard_opening(script, i);
    }
    let after = i + 2;
    let line_feed = |to: usize| {
        b[after..to]
            .iter()
            .position(|&c| c == b'\n')
            .map(|p| after + p + 1)
    };
    let end = match b[after..].iter().position(|&c| c == b'\r') {
        Some(p) => {
            let p = after + p;
            let mut k = p + 1;
            while k < b.len() && crate::is_white_space_at(script, k) {
                k += 1;
            }
            let sent = k < b.len() && b[k] != b';';
            let through = if b.get(p + 1) == Some(&b'\n') {
                p + 2
            } else {
                p + 1
            };
            if sent {
                through
            } else {
                line_feed(p).unwrap_or(through)
            }
        }
        None => line_feed(b.len()).unwrap_or(b.len()),
    };
    Some((RegionKind::Comment, end))
}

impl Dialect for StandardDialect {
    fn name(&self) -> &'static str {
        self.name
    }

    /// A client command line (ADR-078) is resolved only by the editor's run: never sent.
    fn refuse_statement(&self, statement: &str) -> Option<spelaion_driver_api::RequestError> {
        crate::refuse_client_command(statement)
    }

    fn split_statements(&self, script: &str) -> Vec<StatementSpan> {
        scanner::statements(SemicolonScanner::new(script, self.opening))
    }

    fn code_ranges(&self, script: &str) -> Vec<std::ops::Range<usize>> {
        scanner::code_ranges(SemicolonScanner::new(script, self.opening))
    }

    /// Always in double quotes, a `"` doubled.
    fn quote_identifier(&self, ident: &str) -> String {
        format!("\"{}\"", ident.replace('"', "\"\""))
    }

    /// The reading the guard knows servers may leave (ADR-079, point 6).
    fn standard_reading(&self) -> bool {
        true
    }

    fn other_split(&self) -> Option<&'static dyn Dialect> {
        self.other.map(|other| other as &dyn Dialect)
    }

    fn line_comment_end_unknown(&self) -> bool {
        self.end_unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_splits_as_standard_sql_under_its_own_name() {
        let d = StandardDialect::named("flightsql");
        assert_eq!(d.name(), "flightsql");
        let script = "select 'a;b'; select \"c;d\" -- e;\n; select 3";
        let parts: Vec<&str> = d
            .split_statements(script)
            .iter()
            .map(|s| s.text(script))
            .collect();
        assert_eq!(parts, ["select 'a;b'", "select \"c;d\" -- e;", "select 3"]);
        assert_eq!(d.quote_identifier("a\"b"), "\"a\"\"b\"");
    }

    fn code(d: &StandardDialect, script: &str) -> String {
        d.code_ranges(script)
            .into_iter()
            .map(|r| &script[r])
            .collect()
    }

    /// What H2 reads that the standard does not (SDB-665): each of these ran the `drop` on H2
    /// 2.5.252.
    #[test]
    fn h2_reads_its_own_comments_and_backquotes() {
        let h2 = StandardDialect::h2();
        let parts = |script: &'static str| -> Vec<&'static str> {
            h2.split_statements(script)
                .iter()
                .map(|s| s.text(script))
                .collect()
        };
        for script in [
            "// '\ndrop table t --'",
            "// c\rdrop table t",
            "/* /* */ ' */ drop table t",
        ] {
            assert!(
                code(&h2, script).trim().starts_with("drop table t"),
                "{script:?}"
            );
        }
        assert_eq!(
            parts("select 1 /*/*/ ' */*/ ; drop table t"),
            ["select 1 /*/*/ ' */*/", "drop table t"]
        );
        assert_eq!(
            parts("select 1 as `a``'`; drop table t"),
            ["select 1 as `a``'`", "drop table t"]
        );
        assert_eq!(parts("select 1 // a; b"), ["select 1 // a; b"]);
        assert_eq!(code(&h2, "x `never closed"), "x ");
        assert_eq!(code(&h2, "x /* /* */ never closed"), "x ");
    }

    /// Where a `--` comment ends on each server read this way (SDB-551).
    #[test]
    fn a_line_comment_ends_where_the_engine_ends_it() {
        let script = "select 1 -- c\r, 2 -- d\n, 3";
        let unknown = StandardDialect::named("flightsql");
        assert_eq!(code(&unknown, script), "select 1 , 2 , 3");
        let duckdb = StandardDialect::reading("gizmosql", LineCommentEnd::LineBreak);
        assert_eq!(code(&duckdb, script), "select 1 , 2 , 3");
        // HSQLDB: to the first carriage return after the comment, past a line feed.
        let hsqldb = StandardDialect::reading("hsqldb", LineCommentEnd::FirstCarriageReturn);
        assert_eq!(code(&hsqldb, script), "select 1 , 2 , 3");
        assert_eq!(
            code(&hsqldb, "-- c\ndrop table t /*\r*/ select 1"),
            "*/ select 1"
        );
        assert_eq!(code(&hsqldb, "-- c\r\n, 2"), ", 2");
        // A carriage return with only white space after it up to a `;` or the end is not
        // sent: the comment ends at its line feed, as the server reads the trimmed statement.
        assert_eq!(
            code(&hsqldb, "select -- c\n1 \r ; select 2"),
            "select 1 \r ; select 2"
        );
        assert_eq!(code(&hsqldb, "select -- c\n1\r\n"), "select 1\r\n");
    }
}
