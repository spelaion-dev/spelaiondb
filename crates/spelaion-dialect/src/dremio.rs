use spelaion_driver_api::{Dialect, StatementSpan};

use crate::scanner::{self, RegionKind, SemicolonScanner};

/// Dremio's dialect (SDB-472): standard SQL's lexical rules, with the two places where
/// Dremio's lexer, Apache Calcite's, reads otherwise. Checked against Dremio OSS 26 by the Flight
/// SQL plugin's tests (`tests/dremio_reading.rs` there).
///
/// - `'…'` strings and `"…"` names with doubled quotes and no backslash escapes, block comments
///   that do not nest, and a `;` that ends a statement outside them: as the standard reading.
///   There are no dollar quotes, backticks, brackets or `#` comments.
/// - **`//` starts a line comment**, as `--` does.
/// - **A line comment ends at a carriage return** as well as at a line feed.
///
/// Read as standard SQL, both hid a statement: `// '` opened a string to the core and
/// `-- c\r` went on to the next line feed, so `// '\nDROP TABLE t --'` and
/// `-- c\rDROP TABLE t /*\nSELECT 1 */` read as no statement and as a `SELECT`, and Dremio
/// dropped the table.
///
/// The server runs one statement per request, so a script is always split here first. The
/// dialect is lexical only: Dremio has no barrier, and no read-only mode or agents answer to
/// this name (ADR-079, point 2).
pub struct DremioDialect;

impl Dialect for DremioDialect {
    fn name(&self) -> &'static str {
        "dremio"
    }

    /// A client command line (ADR-078) is resolved only by the editor's run: never sent.
    fn refuse_statement(&self, statement: &str) -> Option<spelaion_driver_api::RequestError> {
        crate::refuse_client_command(statement)
    }

    fn split_statements(&self, script: &str) -> Vec<StatementSpan> {
        scanner::statements(SemicolonScanner::new(script, opening))
    }

    fn code_ranges(&self, script: &str) -> Vec<std::ops::Range<usize>> {
        scanner::code_ranges(SemicolonScanner::new(script, opening))
    }

    /// Always in double quotes, a `"` doubled.
    fn quote_identifier(&self, ident: &str) -> String {
        format!("\"{}\"", ident.replace('"', "\"\""))
    }
}

/// The string, quoted name or comment that starts at byte `i`, with the byte after it; `None`
/// when none starts there. Line comments (`--` and `//`) are Dremio's; the rest is the standard
/// reading's.
fn opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    let b = script.as_bytes();
    match (*b.get(i)?, b.get(i + 1)) {
        (b'-', Some(b'-')) | (b'/', Some(b'/')) => Some((RegionKind::Comment, line_end(b, i))),
        _ => crate::trino::standard_opening(script, i),
    }
}

/// The byte after the line comment that starts at `i`: its line ends at the first carriage
/// return or line feed, which the comment includes.
fn line_end(b: &[u8], i: usize) -> usize {
    b[i..]
        .iter()
        .position(|&c| c == b'\n' || c == b'\r')
        .map_or(b.len(), |p| i + p + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(script: &str) -> Vec<&str> {
        DremioDialect
            .split_statements(script)
            .iter()
            .map(|s| s.text(script))
            .collect()
    }

    fn code(script: &str) -> Vec<&str> {
        DremioDialect
            .code_ranges(script)
            .into_iter()
            .map(|r| &script[r])
            .collect()
    }

    #[test]
    fn strings_names_and_block_comments_are_standard() {
        assert_eq!(
            parts("select 'it''s; fine', \"a\"\";b\", 'C:\\data\\'; select /* a /* b */; select 2"),
            [
                "select 'it''s; fine', \"a\"\";b\", 'C:\\data\\'",
                "select /* a /* b */",
                "select 2"
            ]
        );
        // No dollar quotes and no `#` comments: their `;` splits.
        assert_eq!(
            parts("select $$a; b$$; select 1 # c; d"),
            ["select $$a", "b$$", "select 1 # c", "d"]
        );
    }

    #[test]
    fn a_double_slash_starts_a_line_comment() {
        assert_eq!(
            parts("select 1 // it's; not code\n; select 2"),
            ["select 1 // it's; not code", "select 2"]
        );
        // Inside a string, a name or a block comment it is text; a single `/` is code.
        assert_eq!(
            parts("select '//;', \"//;\" /* //; */, 4/2; select 2"),
            ["select '//;', \"//;\" /* //; */, 4/2", "select 2"]
        );
        // The statement Dremio runs, which the standard reading takes for a string.
        assert_eq!(code("// '\ndrop table t --'"), ["drop table t "]);
    }

    #[test]
    fn a_line_comment_ends_at_a_carriage_return() {
        assert_eq!(
            parts("select 1 -- c\r; select 2 // d\r; select 3"),
            ["select 1 -- c", "select 2 // d", "select 3"]
        );
        assert_eq!(
            code("-- c\rdrop table t /*\nselect 1 */"),
            ["drop table t "]
        );
        // A Windows line end ends it at its carriage return; the line feed is white space.
        assert_eq!(code("select 1 -- c\r\n, 2"), ["select 1 ", "\n, 2"]);
    }

    #[test]
    fn names_are_always_quoted() {
        assert_eq!(DremioDialect.name(), "dremio");
        assert_eq!(DremioDialect.quote_identifier("a\"b"), "\"a\"\"b\"");
    }
}
