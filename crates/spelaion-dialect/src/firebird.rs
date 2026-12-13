use spelaion_driver_api::{Dialect, StatementSpan};

use crate::scanner::{self, Region, RegionKind};
use crate::{is_white_space_at, trimmed, white_space_before};

/// Firebird's dialect, as `isql` and the editors people use with Firebird read a script
/// (SDB-319):
///
/// - `;` ends a statement and is not sent.
/// - `SET TERM <new> <old>` changes what ends a statement (`SET TERM ^ ;` … `SET TERM ; ^`),
///   as `isql` does: it is the client's, never sent, and ends at the terminator it replaces.
///   With another terminator a `;` is code, as in the body of a procedure.
/// - A PSQL module is not ended by the `;`s of its body: `EXECUTE BLOCK`, and `CREATE`,
///   `ALTER`, `RECREATE` or `CREATE OR ALTER` of a procedure, function, trigger or package
///   (body). With `;` as the terminator, such a statement ends at the first `;` after the
///   `END` that closes its body (`BEGIN` and `CASE` open, `END` closes); before its body, a
///   `;` ends it only when it has no `AS` (`ALTER TRIGGER t INACTIVE`) or is `EXTERNAL`. A
///   `;` between subroutines declared before the body needs `SET TERM`.
/// - Strings are `'…'` with doubled quotes, and the alternative quoting `q'{…}'` (`Q`), whose
///   delimiter is `{ }`, `[ ]`, `( )`, `< >` or any other character repeated. Names are `"…"`.
///   Comments are `--` and `/* */` (not nested). A backslash is a character like any other.
pub struct FirebirdDialect;

impl Dialect for FirebirdDialect {
    fn name(&self) -> &'static str {
        "firebird"
    }

    /// A client command line (ADR-078) is resolved only by the editor's run: never sent. Nor is
    /// a statement that holds a client's line of its own after a `;` ([`refuse_client_lines`]).
    fn refuse_statement(&self, statement: &str) -> Option<spelaion_driver_api::RequestError> {
        crate::refuse_client_command(statement).or_else(|| refuse_client_lines(statement))
    }

    fn split_statements(&self, script: &str) -> Vec<StatementSpan> {
        scanner::statements(FirebirdScanner::new(script))
    }

    fn code_ranges(&self, script: &str) -> Vec<std::ops::Range<usize>> {
        scanner::code_ranges(FirebirdScanner::new(script))
    }

    /// Always in double quotes: an unquoted name is folded to upper case by Firebird, so
    /// quoting keeps the name exactly as the catalog has it. A `"` in it is doubled.
    fn quote_identifier(&self, ident: &str) -> String {
        format!("\"{}\"", ident.replace('"', "\"\""))
    }
}

/// Refuses a statement that, read on its own, holds a client's line: a `SET TERM` line, or a
/// client command line (ADR-078) after a `;` (SDB-663). Under a `SET TERM ^` of its script such
/// a line is SQL of the statement (`select 1;` then a line `@x 'a`, in one statement up to
/// `^`), but on its own, where `;` ends statements, it is a line of its own, with no strings or
/// comments in it: the two readings of the statement differ. Neither line is SQL the server
/// runs (no Firebird statement starts with `@`, and `SET TERM` is `isql`'s), so the statement
/// is never sent, whichever reading its checks took.
fn refuse_client_lines(statement: &str) -> Option<spelaion_driver_api::RequestError> {
    let mut after_end = false;
    for region in FirebirdScanner::new(statement) {
        match region.kind {
            RegionKind::StatementEnd { .. } => after_end = true,
            // A `SET TERM` line (no statement of its own) anywhere, or a command line after a
            // `;`: one that starts the statement is `refuse_client_command`'s.
            RegionKind::MetaLine { statement } if statement.is_none() || after_end => {
                return Some(spelaion_driver_api::RequestError {
                    position: region.range.start,
                    message: "this statement holds a line isql reads as its own (a SET TERM \
                              line, or a line starting with @ after a ;), which is never sent \
                              to the server as SQL"
                        .into(),
                });
            }
            RegionKind::Code
            | RegionKind::String
            | RegionKind::QuotedName
            | RegionKind::Comment
            | RegionKind::ExecutableComment
            | RegionKind::QuotedBody
            | RegionKind::CopyData
            | RegionKind::CopyEnd
            | RegionKind::MetaLine { .. } => {}
        }
    }
    None
}

/// Whether a word can start at byte `i`: no byte of a name is before it. White space outside
/// ASCII is none, though its bytes look like a name's.
fn starts_word(script: &str, i: usize) -> bool {
    i == 0 || !is_word_byte(script.as_bytes()[i - 1]) || white_space_before(script, i)
}

/// The string, quoted name or comment that starts at byte `i`, with the byte after it; `None`
/// when none starts there. The scanner's one reading of them.
fn opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    let b = script.as_bytes();
    match *b.get(i)? {
        b'\'' => Some((RegionKind::String, skip_quoted(b, i, b'\''))),
        b'"' => Some((RegionKind::QuotedName, skip_quoted(b, i, b'"'))),
        b'-' if b.get(i + 1) == Some(&b'-') => Some((RegionKind::Comment, line_end(b, i))),
        b'/' if b.get(i + 1) == Some(&b'*') => Some((RegionKind::Comment, block_comment_end(b, i))),
        // `q'…'`, only where a word starts.
        b'q' | b'Q' if b.get(i + 1) == Some(&b'\'') && starts_word(script, i) => {
            Some((RegionKind::String, skip_q_quote(b, i + 1)))
        }
        _ => None,
    }
}

/// A byte of an unquoted name: letters, digits, `_` and `$`, and any byte outside ASCII so a
/// word never ends inside a character.
fn is_word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$') || c >= 0x80
}

/// `'…'` or `"…"`, the quote doubled inside; an unterminated one runs to the end.
fn skip_quoted(b: &[u8], open: usize, quote: u8) -> usize {
    let mut i = open + 1;
    while i < b.len() {
        if b[i] == quote {
            if b.get(i + 1) == Some(&quote) {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    b.len()
}

/// `q'X…X'` from its `'`: the delimiter is the character after it, closed by its pair for
/// brackets, then `'`.
fn skip_q_quote(b: &[u8], quote: usize) -> usize {
    let Some(&open) = b.get(quote + 1) else {
        return b.len();
    };
    let close = match open {
        b'[' => b']',
        b'{' => b'}',
        b'(' => b')',
        b'<' => b'>',
        other => other,
    };
    let mut i = quote + 2;
    while i + 1 < b.len() {
        if b[i] == close && b[i + 1] == b'\'' {
            return i + 2;
        }
        i += 1;
    }
    b.len()
}

/// Where the line comment that starts at `i` ends: at a carriage return or a line feed, as
/// Firebird's lexer ends it (SDB-551).
fn line_end(b: &[u8], i: usize) -> usize {
    crate::line_break_from(b, i)
}

fn block_comment_end(b: &[u8], i: usize) -> usize {
    b[i + 2..]
        .windows(2)
        .position(|w| w == b"*/")
        .map_or(b.len(), |n| i + 2 + n + 2)
}

/// The word that starts at byte `i`, and the byte after it.
fn word_at(script: &str, i: usize) -> (&str, usize) {
    let b = script.as_bytes();
    let mut end = i;
    while end < b.len() && is_word_byte(b[end]) && !is_white_space_at(script, end) {
        end += 1;
    }
    // Never inside a character: a byte outside ASCII belongs to the word that started it.
    while !script.is_char_boundary(end) {
        end += 1;
    }
    (&script[i..end], end)
}

/// The first words of the statement that starts at `start`, upper case, skipping comments:
/// enough to know whether it is a PSQL module or `SET TERM`.
fn first_words(script: &str, start: usize, count: usize) -> Vec<String> {
    let b = script.as_bytes();
    let mut words = Vec::new();
    let mut i = start;
    while i < b.len() && words.len() < count {
        if let Some((kind, end)) = opening(script, i) {
            if kind == RegionKind::Comment {
                i = end;
                continue;
            }
            break;
        }
        if is_white_space_at(script, i) {
            i += 1;
            continue;
        }
        if !is_word_byte(b[i]) {
            break;
        }
        let (word, end) = word_at(script, i);
        words.push(word.to_ascii_uppercase());
        i = end;
    }
    words
}

/// Whether the statement starting at `start` is a PSQL module, whose body's `;`s do not end
/// it.
pub fn is_psql(script: &str, start: usize) -> bool {
    let words = first_words(script, start, 5);
    let w: Vec<&str> = words.iter().map(String::as_str).collect();
    let rest = match w.as_slice() {
        ["EXECUTE", "BLOCK", ..] => return true,
        ["CREATE", "OR", "ALTER", rest @ ..] => rest,
        ["CREATE" | "ALTER" | "RECREATE", rest @ ..] => rest,
        _ => return false,
    };
    matches!(rest, ["PROCEDURE" | "FUNCTION" | "TRIGGER" | "PACKAGE", ..])
}

/// The `SET TERM` that starts at byte `i`, ended by `terminator`: the new terminator and the
/// byte after the command (after its terminator, or at its line's end). `None` when no
/// `SET TERM` starts there.
fn set_term(script: &str, i: usize, terminator: &str) -> Option<(String, usize)> {
    let b = script.as_bytes();
    let (set, after_set) = word_at(script, i);
    if !set.eq_ignore_ascii_case("set") {
        return None;
    }
    let mut j = after_set;
    while j < b.len() && b[j] != b'\n' && is_white_space_at(script, j) {
        j += 1;
    }
    if j == after_set {
        return None;
    }
    let (term, after_term) = word_at(script, j);
    if !term.eq_ignore_ascii_case("term") {
        return None;
    }
    let mut k = after_term;
    while k < b.len() && b[k] != b'\n' && is_white_space_at(script, k) {
        k += 1;
    }
    if k == after_term {
        return None;
    }
    // The new terminator: what follows, up to white space.
    let token_start = k;
    while k < b.len() && !is_white_space_at(script, k) {
        k += 1;
    }
    let mut token = &script[token_start..k];
    let mut end = k;
    // `SET TERM ^;`: the old terminator written right after the new one.
    let ended = token.len() > terminator.len() && token.ends_with(terminator);
    if ended {
        token = &token[..token.len() - terminator.len()];
    }
    if token.is_empty() || token.contains(['\'', '"']) {
        return None;
    }
    if !ended {
        let mut m = k;
        while m < b.len() && b[m] != b'\n' && is_white_space_at(script, m) {
            m += 1;
        }
        if script[m..].starts_with(terminator) {
            end = m + terminator.len();
        }
    }
    Some((token.to_string(), end))
}

/// Firebird's lexical scanner (ADR-065): the script as regions, read as `isql` reads it.
/// Strings, names and comments are read by [`opening`]; `SET TERM` is a line of the client's
/// (a `MetaLine` with no statement) that changes the terminator; the terminator ends a
/// statement, except inside a PSQL module's body while it is `;`.
struct FirebirdScanner<'a> {
    script: &'a str,
    /// What ends a statement now: `;` until a `SET TERM` changes it.
    terminator: String,
    /// Where the next region starts.
    i: usize,
    /// Where the current statement starts.
    start: usize,
    /// Whether the current statement holds code yet: anything but white space and comments.
    has_code: bool,
    /// The current statement is a PSQL module (read only while the terminator is `;`).
    module: bool,
    /// The module has said `AS` (its body, or its declarations, follow).
    seen_as: bool,
    /// The module has said `EXTERNAL`: it has no body.
    external: bool,
    /// The module's body has begun (a `BEGIN`).
    opened: bool,
    /// `BEGIN` and `CASE` not yet closed by their `END`.
    depth: usize,
    /// The end of the script was reached.
    ended: bool,
}

impl<'a> FirebirdScanner<'a> {
    fn new(script: &'a str) -> Self {
        Self {
            script,
            terminator: ";".into(),
            i: 0,
            start: 0,
            has_code: false,
            module: false,
            seen_as: false,
            external: false,
            opened: false,
            depth: 0,
            ended: false,
        }
    }

    /// Ends the current statement at `at`, the next one starting at `next`: the statement, if
    /// it held code.
    fn end_statement(&mut self, at: usize, next: usize) -> Option<StatementSpan> {
        let statement = trimmed(self.script, self.start, at).filter(|_| self.has_code);
        self.start = next;
        self.has_code = false;
        self.module = false;
        self.seen_as = false;
        self.external = false;
        self.opened = false;
        self.depth = 0;
        statement
    }

    /// Whether the terminator at hand ends the current statement.
    fn terminator_ends(&self) -> bool {
        !self.module
            || self.terminator != ";"
            || (self.depth == 0 && (!self.seen_as || self.external || self.opened))
    }

    /// A word of a module's code: what opens, closes or marks its body.
    fn module_word(&mut self, word: &str) {
        match word.to_ascii_uppercase().as_str() {
            "AS" => self.seen_as = true,
            "EXTERNAL" if !self.opened => self.external = true,
            "BEGIN" => {
                self.depth += 1;
                self.opened = true;
            }
            "CASE" => self.depth += 1,
            "END" => self.depth = self.depth.saturating_sub(1),
            _ => {}
        }
    }
}

impl Iterator for FirebirdScanner<'_> {
    type Item = Region;

    fn next(&mut self) -> Option<Region> {
        let script = self.script;
        let b = script.as_bytes();
        let len = b.len();
        let code = self.i;
        while self.i < len {
            let i = self.i;
            if !self.has_code {
                let meta = scanner::command_line(script, i, self.start)
                    .map(|end| (end, None))
                    .or_else(|| {
                        set_term(script, i, &self.terminator).map(|(term, end)| (end, Some(term)))
                    });
                if let Some((end, term)) = meta {
                    if code < i {
                        return Some(Region {
                            kind: RegionKind::Code,
                            range: code..i,
                        });
                    }
                    self.i = end;
                    self.start = end;
                    let statement = match term {
                        // `SET TERM` is the client's: never a statement.
                        Some(term) => {
                            self.terminator = term;
                            None
                        }
                        // A client command line (ADR-078): a statement of its own, which the
                        // session refuses wherever nothing resolves it.
                        None => trimmed(script, i, end),
                    };
                    return Some(Region {
                        kind: RegionKind::MetaLine { statement },
                        range: i..end,
                    });
                }
            }
            let open = opening(script, i);
            let comment = matches!(open, Some((RegionKind::Comment, _)));
            if !self.has_code && !comment && !is_white_space_at(script, i) {
                // The statement's first code: is it a PSQL module?
                self.module = is_psql(script, i);
            }
            if let Some((kind, end)) = open {
                if code < i {
                    return Some(Region {
                        kind: RegionKind::Code,
                        range: code..i,
                    });
                }
                if !comment {
                    self.has_code = true;
                }
                self.i = end.max(i + 1);
                return Some(Region {
                    kind,
                    range: i..self.i,
                });
            }
            if script[i..].starts_with(self.terminator.as_str()) && self.terminator_ends() {
                if code < i {
                    return Some(Region {
                        kind: RegionKind::Code,
                        range: code..i,
                    });
                }
                let next = i + self.terminator.len();
                let statement = self.end_statement(i, next);
                self.i = next;
                return Some(Region {
                    kind: RegionKind::StatementEnd { statement },
                    range: i..next,
                });
            }
            if is_white_space_at(script, i) {
                // A whole character: the readers above start only at a character's start.
                self.i += 1;
                while !script.is_char_boundary(self.i) {
                    self.i += 1;
                }
                continue;
            }
            self.has_code = true;
            if is_word_byte(b[i]) && starts_word(script, i) {
                let (word, end) = word_at(script, i);
                if self.module {
                    self.module_word(word);
                }
                self.i = end.max(i + 1);
                continue;
            }
            self.i += 1;
            while !script.is_char_boundary(self.i) {
                self.i += 1;
            }
        }
        if code < len {
            return Some(Region {
                kind: RegionKind::Code,
                range: code..len,
            });
        }
        if self.ended {
            return None;
        }
        self.ended = true;
        // The end of the script ends the last statement.
        let statement = self.end_statement(len, len)?;
        Some(Region {
            kind: RegionKind::StatementEnd {
                statement: Some(statement),
            },
            range: len..len,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(script: &str) -> Vec<&str> {
        FirebirdDialect
            .split_statements(script)
            .into_iter()
            .map(|s| &script[s.start..s.end])
            .collect()
    }

    #[test]
    fn semicolons_end_statements_outside_strings_names_and_comments() {
        assert_eq!(
            split(
                "select 'a;b', \"c;d\" from t; -- x;\nselect /* ; */ 2;\n\nselect q'{it's;}' from rdb$database"
            ),
            [
                "select 'a;b', \"c;d\" from t",
                "-- x;\nselect /* ; */ 2",
                "select q'{it's;}' from rdb$database"
            ]
        );
        // A backslash is a character like any other.
        assert_eq!(split("select '\\'; select 2"), ["select '\\'", "select 2"]);
    }

    #[test]
    fn execute_block_and_modules_keep_their_body() {
        let block = "EXECUTE BLOCK RETURNS (N INTEGER) AS\nDECLARE X INTEGER = 1;\nBEGIN\n  N = X; SUSPEND;\n  IF (N = 1) THEN BEGIN N = 2; END\n  N = CASE WHEN N > 1 THEN 3 ELSE 4 END;\nEND";
        let script = format!("{block};\nSELECT 1 FROM RDB$DATABASE;");
        assert_eq!(split(&script), [block, "SELECT 1 FROM RDB$DATABASE"]);

        let procedure =
            "create or alter procedure p (x int) returns (y int) as\nbegin\n  y = x; suspend;\nend";
        assert_eq!(
            split(&format!("{procedure};\ncommit;")),
            [procedure, "commit"]
        );

        let trigger = "RECREATE TRIGGER T FOR X BEFORE INSERT AS BEGIN NEW.ID = 1; END";
        assert_eq!(
            split(&format!("{trigger}; DELETE FROM X;")),
            [trigger, "DELETE FROM X"]
        );

        let package = "CREATE PACKAGE P AS BEGIN PROCEDURE A; FUNCTION B RETURNS INT; END";
        assert_eq!(split(&format!("{package};select 1")), [package, "select 1"]);
    }

    #[test]
    fn a_module_without_a_body_ends_at_its_semicolon() {
        assert_eq!(
            split("ALTER TRIGGER T INACTIVE; SELECT 1"),
            ["ALTER TRIGGER T INACTIVE", "SELECT 1"]
        );
        assert_eq!(
            split(
                "CREATE FUNCTION F (X INT = CAST(1 AS INT)) RETURNS INT EXTERNAL NAME 'm!f' ENGINE UDR; SELECT 1"
            ),
            [
                "CREATE FUNCTION F (X INT = CAST(1 AS INT)) RETURNS INT EXTERNAL NAME 'm!f' ENGINE UDR",
                "SELECT 1"
            ]
        );
    }

    #[test]
    fn set_term_changes_the_terminator_and_is_never_sent() {
        let script = "SET TERM ^ ;\nCREATE PROCEDURE P AS\nBEGIN\n  DELETE FROM T; -- ^ in a comment\nEND^\nSELECT ';' FROM RDB$DATABASE^\nSET TERM ; ^\nSELECT 2 FROM RDB$DATABASE;";
        assert_eq!(
            split(script),
            [
                "CREATE PROCEDURE P AS\nBEGIN\n  DELETE FROM T; -- ^ in a comment\nEND",
                "SELECT ';' FROM RDB$DATABASE",
                "SELECT 2 FROM RDB$DATABASE"
            ]
        );
        // Written together, and a longer terminator.
        assert_eq!(
            split(
                "set term !!;\nselect 1 from rdb$database; select 2 from rdb$database!!\nset term ;!!\nselect 3"
            ),
            [
                "select 1 from rdb$database; select 2 from rdb$database",
                "select 3"
            ]
        );
        // SET TERM is the client's only at a statement's start.
        assert_eq!(split("select 1 set term ^ ;"), ["select 1 set term ^"]);
    }

    #[test]
    fn set_term_lines_are_code_but_no_statement() {
        let script = "SET TERM ^ ;\nSELECT 1 FROM RDB$DATABASE^";
        let code: Vec<&str> = FirebirdDialect
            .code_ranges(script)
            .into_iter()
            .map(|r| &script[r])
            .collect();
        assert_eq!(code.concat(), script);
    }

    #[test]
    fn client_command_lines_are_statements_of_their_own() {
        assert_eq!(
            split("@set x = 1\nselect 1 from rdb$database"),
            ["@set x = 1", "select 1 from rdb$database"]
        );
        assert!(FirebirdDialect.refuse_statement("@set x = 1").is_some());
        assert!(FirebirdDialect.refuse_statement("select 1").is_none());
    }

    #[test]
    fn a_statement_holding_a_client_line_is_refused() {
        // Under `SET TERM ^` the `@` line is part of the statement; on its own, where `;` ends
        // statements, it is a command line (SDB-663): never sent, whichever reading.
        let script = "SET TERM ^ ;\nselect 1 from rdb$database;\n@x 'a\n'^";
        let spans = FirebirdDialect.split_statements(script);
        assert_eq!(spans.len(), 1);
        let text = spans[0].text(script);
        assert_eq!(text, "select 1 from rdb$database;\n@x 'a\n'");
        assert!(FirebirdDialect.refuse_statement(text).is_some(), "{text:?}");
        // A `SET TERM` line read on its own anywhere in a statement.
        assert!(
            FirebirdDialect
                .refuse_statement("select 1 from rdb$database;\nset term ;")
                .is_some()
        );
        // A `;` alone, an `@` in a string or a module's body are no reason.
        for fine in [
            "select 1 from rdb$database;\nselect 2 from rdb$database",
            "select 'x;\n@y' from rdb$database",
            "execute block as begin x = 1;\nsuspend; end",
            "select 1 from rdb$database",
        ] {
            assert!(FirebirdDialect.refuse_statement(fine).is_none(), "{fine:?}");
        }
    }

    #[test]
    fn words_and_q_strings_start_after_white_space_outside_ascii() {
        for space in ['\u{a0}', '\u{85}', '\u{3000}'] {
            assert_eq!(
                split(&format!("select{space}q'[it's;]' from t; select 2")),
                [
                    format!("select{space}q'[it's;]' from t").as_str(),
                    "select 2"
                ]
            );
            // The word that opens a module's body is read after it too.
            let block = "execute block as begin suspend; end";
            assert_eq!(
                split(&format!("{space}{block}; select 2")),
                [block, "select 2"]
            );
        }
    }

    #[test]
    fn white_space_alone_is_no_statement() {
        assert!(split(" ;\u{a0};\u{3000}\n;").is_empty());
        assert!(split("SET TERM ^ ;\n^ ^").is_empty());
    }

    #[test]
    fn names_are_always_quoted() {
        assert_eq!(
            FirebirdDialect.quote_identifier("CUSTOMERS"),
            "\"CUSTOMERS\""
        );
        assert_eq!(FirebirdDialect.quote_identifier("a\"b"), "\"a\"\"b\"");
    }
}
