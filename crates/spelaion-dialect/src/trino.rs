use spelaion_driver_api::{Dialect, StatementSpan};

use crate::scanner::{self, RegionKind, SemicolonScanner};

/// Trino's dialect, and Presto's (the same grammar): standard SQL's lexical rules. `'…'`
/// strings and `"…"` names with doubled quotes and no backslash escapes, `--` comments and
/// block comments that do not nest. A `--` comment ends at a carriage return as well as at a
/// line feed, as both servers end it (SDB-551, checked against Trino 479 and Presto 0.295). The
/// server runs one statement per request, so a script is always split here first.
pub struct TrinoDialect;

impl Dialect for TrinoDialect {
    fn name(&self) -> &'static str {
        "trino"
    }

    /// A client command line (ADR-078) is resolved only by the editor's run: never sent.
    fn refuse_statement(&self, statement: &str) -> Option<spelaion_driver_api::RequestError> {
        crate::refuse_client_command(statement)
    }

    fn split_statements(&self, script: &str) -> Vec<StatementSpan> {
        split(script)
    }

    fn code_ranges(&self, script: &str) -> Vec<std::ops::Range<usize>> {
        code_ranges(script)
    }

    /// Always in double quotes, a `"` doubled: names keep their case, and many words are
    /// reserved.
    fn quote_identifier(&self, ident: &str) -> String {
        format!("\"{}\"", ident.replace('"', "\"\""))
    }
}

fn split(script: &str) -> Vec<StatementSpan> {
    scanner::statements(SemicolonScanner::new(script, opening))
}

/// What lies outside strings, names and comments, read by the scanner.
fn code_ranges(script: &str) -> Vec<std::ops::Range<usize>> {
    scanner::code_ranges(SemicolonScanner::new(script, opening))
}

/// Trino's reading: the standard one, with a `--` comment that ends at a carriage return or a
/// line feed, which it includes.
pub(crate) fn opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    match script.as_bytes()[i..] {
        [b'-', b'-', ..] => Some((
            RegionKind::Comment,
            crate::through_line_break(script.as_bytes(), i),
        )),
        _ => standard_opening(script, i),
    }
}

/// The string, quoted name or comment that starts at byte `i`, with the byte after it; `None`
/// when none starts there. The scanner's one reading of standard SQL's: `'…'` and `"…"` with
/// doubled quotes, `--` comments to a line feed and block comments that do not nest (the
/// standard dialect's statements, and Trino's, end at a `;` outside them:
/// [`SemicolonScanner`]).
pub(crate) fn standard_opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    let b = script.as_bytes();
    match *b.get(i)? {
        q @ (b'\'' | b'"') => {
            let kind = if q == b'\'' {
                RegionKind::String
            } else {
                RegionKind::QuotedName
            };
            let mut j = i + 1;
            while j < b.len() {
                if b[j] == q {
                    if b.get(j + 1) == Some(&q) {
                        j += 2;
                        continue;
                    }
                    return Some((kind, j + 1));
                }
                j += 1;
            }
            Some((kind, b.len()))
        }
        b'-' if b.get(i + 1) == Some(&b'-') => Some((
            RegionKind::Comment,
            b[i..]
                .iter()
                .position(|&c| c == b'\n')
                .map_or(b.len(), |p| i + p + 1),
        )),
        b'/' if b.get(i + 1) == Some(&b'*') => Some((
            RegionKind::Comment,
            script[i + 2..]
                .find("*/")
                .map_or(b.len(), |p| i + 2 + p + 2),
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(script: &str) -> Vec<&str> {
        split(script).iter().map(|s| s.text(script)).collect()
    }

    #[test]
    fn splits_simple_statements() {
        assert_eq!(
            parts("select 1; select 2;\n\n select 3"),
            ["select 1", "select 2", "select 3"]
        );
    }

    #[test]
    fn ignores_empty_and_comment_only_statements() {
        assert_eq!(
            parts(";; -- nothing\n; /* neither */ ;select 1;\n-- end"),
            ["select 1"]
        );
    }

    #[test]
    fn quotes_double_and_backslashes_are_plain() {
        assert_eq!(
            parts("select 'it''s; fine', \"a\"\";b\", 'c\\'; select 2"),
            ["select 'it''s; fine', \"a\"\";b\", 'c\\'", "select 2"]
        );
    }

    #[test]
    fn block_comments_do_not_nest() {
        // The first `*/` ends the comment: what follows is code, and its `;` splits.
        assert_eq!(
            parts("select 1 /* a /* b */; select 2"),
            ["select 1 /* a /* b */", "select 2"]
        );
    }

    #[test]
    fn code_is_what_lies_outside_strings_names_and_comments() {
        let script = "select :a, ':b', \":c\" -- :d\n, :e /* :f */";
        let code: Vec<&str> = TrinoDialect
            .code_ranges(script)
            .into_iter()
            .map(|r| &script[r])
            .collect();
        assert_eq!(code, ["select :a, ", ", ", " ", ", :e "]);
    }

    #[test]
    fn names_are_always_quoted() {
        assert_eq!(TrinoDialect.quote_identifier("orders"), "\"orders\"");
        assert_eq!(TrinoDialect.quote_identifier("a\"b"), "\"a\"\"b\"");
    }
}
