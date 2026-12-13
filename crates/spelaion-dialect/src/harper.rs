//! Harper's SQL, as the core reads it (ADR-056, ADR-096): a SQL subset (`SELECT`, `INSERT`,
//! `UPDATE`, `DELETE`) that Harper parses with AlaSQL 4.22 and runs through its operations API's
//! `sql` operation, one statement per request. Its strings, names and comments are AlaSQL's, not
//! standard SQL's, so its splitter, quoting and guard lists are its own, here.
//!
//! Every rule below was checked against Harper 5.4.3:
//! - `'…'` and `"…"` are both strings (`"name"` is the text `name`, not a column). A backslash
//!   escapes the next character; a doubled quote is two strings side by side, which AlaSQL joins
//!   (`'it''s'`), and reads the same here.
//! - Names are in backticks (no backtick or `'` inside) or in brackets (no `]` or `'` inside). A
//!   `[` right after `@` opens an array, not a name.
//! - Comments are `-- …` to the end of the line and `/* … */`, which do not nest. AlaSQL strips
//!   them before it reads the statement, minding `'`, `"` and brackets but not backticks, so a
//!   `--` or `/*` inside a backtick name starts a comment to the server: such a statement is
//!   refused ([`refuse_statement`]). `#` and `//` are code (the server refuses them).
//! - Statements end at a `;` outside strings, names and comments, and start at their first word:
//!   the comments before a statement are not part of it. Harper runs only the first statement of
//!   a request and drops the rest without a word, so each is sent alone.
//! - **Harper names a statement by the text before its first space**: one that begins with a
//!   comment or `(`, or whose first word is followed by a line break, a tab or a sign, is refused
//!   by the server (`unsupported SQL type`), and before it is sent here ([`refuse_statement`]).
//! - The guard reads each statement's words ([`statement_class`]): `SELECT` reads, `INSERT`
//!   writes, an `UPDATE` or `DELETE` with its own `WHERE` writes and without one changes or
//!   deletes every record of its table; anything else is unknown (the server refuses it too).

use spelaion_driver_api::{Dialect, RequestClass, RequestError, StatementSpan};

use crate::scanner::{self, Region, RegionKind};

/// Harper's SQL.
#[derive(Debug, Clone, Copy, Default)]
pub struct HarperDialect;

impl Dialect for HarperDialect {
    fn name(&self) -> &'static str {
        "harper"
    }

    fn split_statements(&self, script: &str) -> Vec<StatementSpan> {
        scanner::statements(HarperScanner::new(script))
    }

    /// A name in backticks. Harper refuses a backtick in a name; a name holding `'`, `--` or
    /// `/*` cannot be written in Harper's SQL at all ([`writable_name`]), and is still quoted
    /// this way, for the server to refuse.
    fn quote_identifier(&self, ident: &str) -> String {
        format!("`{ident}`")
    }

    fn code_ranges(&self, script: &str) -> Vec<std::ops::Range<usize>> {
        scanner::code_ranges(HarperScanner::new(script))
    }

    fn is_sql(&self) -> bool {
        false
    }

    fn statement_class(&self, statement: &str) -> Option<RequestClass> {
        Some(statement_class(statement))
    }

    fn refuse_statement(&self, statement: &str) -> Option<RequestError> {
        refuse_statement(statement)
    }

    fn browse_statement(&self, object: &spelaion_driver_api::ObjectInfo) -> Option<String> {
        browse_statement(&object.schema, &object.name)
    }
}

/// How many records opening a table shows: never the whole of it.
pub const BROWSE_LIMIT: u32 = 200;

/// Whether `name` can be written in Harper's SQL: in backticks, a name holds no backtick and
/// no `'`, and no `--` or `/*`, which the server would read as a comment.
pub fn writable_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['`', '\'']) && !name.contains("--") && !name.contains("/*")
}

/// The statement that shows a table's first records; `None` when its database's or its own
/// name cannot be written in Harper's SQL.
pub fn browse_statement(database: &str, table: &str) -> Option<String> {
    if !writable_name(database) || !writable_name(table) {
        return None;
    }
    let d = HarperDialect;
    Some(format!(
        "SELECT * FROM {}.{} LIMIT {BROWSE_LIMIT}",
        d.quote_identifier(database),
        d.quote_identifier(table)
    ))
}

// ------------------------------------------------------------------------------ splitting

/// The byte after the string quoted by `quote` that starts at `i`: a backslash escapes the next
/// byte, and a doubled quote stays inside (two strings side by side, which AlaSQL joins).
fn string_end(b: &[u8], i: usize, quote: u8) -> usize {
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            c if c == quote => {
                if b.get(j + 1) == Some(&quote) {
                    j += 2;
                    continue;
                }
                return j + 1;
            }
            _ => j += 1,
        }
    }
    b.len()
}

/// The byte after the first `close` from `i + 1`, or the end.
fn closed_by(b: &[u8], i: usize, close: u8) -> usize {
    b[i + 1..]
        .iter()
        .position(|&c| c == close)
        .map_or(b.len(), |at| i + 1 + at + 1)
}

/// Where the `--` comment that starts at `i` ends: at a carriage return or a line feed, as
/// Harper ends it (SDB-551).
fn line_end(script: &str, i: usize) -> usize {
    crate::line_break_from(script.as_bytes(), i)
}

/// The string, quoted name or comment that starts at byte `i`, with the byte after it; `None`
/// when none starts there. The scanner's one reading of them.
fn opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    let b = script.as_bytes();
    match *b.get(i)? {
        quote @ (b'\'' | b'"') => Some((RegionKind::String, string_end(b, i, quote))),
        b'`' => Some((RegionKind::QuotedName, closed_by(b, i, b'`'))),
        // `@[` opens an array literal; any other `[` a name.
        b'[' if i == 0 || b[i - 1] != b'@' => Some((RegionKind::QuotedName, closed_by(b, i, b']'))),
        b'-' if b.get(i + 1) == Some(&b'-') => Some((RegionKind::Comment, line_end(script, i))),
        b'/' if b.get(i + 1) == Some(&b'*') => Some((
            RegionKind::Comment,
            script[i + 2..]
                .find("*/")
                .map_or(b.len(), |end| i + 2 + end + 2),
        )),
        _ => None,
    }
}

/// Harper's lexical scanner (ADR-065): the script as regions. Strings, names and comments are
/// read by [`opening`]; a statement ends at a `;` outside them. The splitter, `code_ranges` and
/// the guard's words all read it.
struct HarperScanner<'a> {
    script: &'a str,
    /// Where the next region starts.
    i: usize,
    /// Where the current statement starts.
    start: usize,
    /// Whether the current statement holds anything but white space and comments.
    has_code: bool,
    /// The end of the script was reached.
    ended: bool,
}

impl<'a> HarperScanner<'a> {
    fn new(script: &'a str) -> Self {
        Self {
            script,
            i: 0,
            start: 0,
            has_code: false,
            ended: false,
        }
    }

    /// Code at byte `i`: the statement starts there when it is its first, so the comments before
    /// a statement are not part of it (Harper names a statement by its first word, and refuses
    /// one that begins with a comment).
    fn first_code(&mut self, i: usize) {
        if !self.has_code {
            self.has_code = true;
            self.start = i;
        }
    }

    /// The statement that ends at `end`, if it held code.
    fn statement(&mut self, end: usize) -> Option<StatementSpan> {
        let has_code = std::mem::take(&mut self.has_code);
        crate::trimmed(self.script, self.start, end).filter(|_| has_code)
    }
}

impl Iterator for HarperScanner<'_> {
    type Item = Region;

    fn next(&mut self) -> Option<Region> {
        let script = self.script;
        let b = script.as_bytes();
        let len = b.len();
        let code = self.i;
        while self.i < len {
            let i = self.i;
            if let Some((kind, end)) = opening(script, i) {
                if code < i {
                    return Some(Region {
                        kind: RegionKind::Code,
                        range: code..i,
                    });
                }
                if kind != RegionKind::Comment {
                    self.first_code(i);
                }
                // A backslash at the very end may step past it.
                self.i = end.clamp(i + 1, len);
                return Some(Region {
                    kind,
                    range: i..self.i,
                });
            }
            if b[i] == b';' {
                if code < i {
                    return Some(Region {
                        kind: RegionKind::Code,
                        range: code..i,
                    });
                }
                let statement = self.statement(i);
                self.i = i + 1;
                self.start = i + 1;
                return Some(Region {
                    kind: RegionKind::StatementEnd { statement },
                    range: i..i + 1,
                });
            }
            if !crate::is_white_space_at(script, i) {
                self.first_code(i);
            }
            self.i += 1;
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
        let statement = self.statement(len)?;
        Some(Region {
            kind: RegionKind::StatementEnd {
                statement: Some(statement),
            },
            range: len..len,
        })
    }
}

// ------------------------------------------------------------------------------ the guard

/// A piece of a statement's code, as the guard reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// A word, upper case: letters, digits, `_` and `$`.
    Word(String),
    /// Any other character of the code that is not white space.
    Sign(char),
    /// A string or a quoted name: never a word of the statement.
    Quoted,
}

/// The tokens of `text`'s code, in order: what the scanner reads as code, with strings and
/// names as [`Token::Quoted`] and comments left out.
fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    for region in HarperScanner::new(text) {
        match region.kind {
            RegionKind::String | RegionKind::QuotedName => out.push(Token::Quoted),
            RegionKind::Code | RegionKind::StatementEnd { .. } => {
                let mut word = String::new();
                for c in text[region.range].chars() {
                    if c.is_alphanumeric() || c == '_' || c == '$' {
                        word.push(c.to_ascii_uppercase());
                        continue;
                    }
                    if !word.is_empty() {
                        out.push(Token::Word(std::mem::take(&mut word)));
                    }
                    if !c.is_whitespace() {
                        out.push(Token::Sign(c));
                    }
                }
                if !word.is_empty() {
                    out.push(Token::Word(word));
                }
            }
            RegionKind::Comment
            | RegionKind::ExecutableComment
            | RegionKind::QuotedBody
            | RegionKind::MetaLine { .. }
            | RegionKind::CopyData
            | RegionKind::CopyEnd => {}
        }
    }
    out
}

/// How much a class asks for: a statement is as risky as the riskiest thing it runs.
fn weight(class: RequestClass) -> u8 {
    match class {
        RequestClass::Read => 0,
        RequestClass::Write => 1,
        RequestClass::Unknown => 2,
        RequestClass::UpdateAll => 3,
        RequestClass::DeleteAll => 4,
        RequestClass::Drop => 5,
    }
}

fn worst(a: RequestClass, b: RequestClass) -> RequestClass {
    if weight(b) > weight(a) { b } else { a }
}

/// How deep parentheses are read: anything deeper is unknown.
const MAX_DEPTH: usize = 32;

/// The words that start a statement, which the guard reads as one inside parentheses too.
const STATEMENTS: &[&str] = &["SELECT", "INSERT", "UPDATE", "DELETE"];

fn word(tokens: &[Token], n: usize) -> &str {
    match tokens.get(n) {
        Some(Token::Word(w)) => w,
        _ => "",
    }
}

/// The index of the token that closes the `(` at `open`, or the end of `tokens`.
fn closing(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0usize;
    for (k, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::Sign('(') => depth += 1,
            Token::Sign(')') => {
                depth -= 1;
                if depth == 0 {
                    return k;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

/// Whether `word` appears in `tokens` outside every parenthesis.
fn at_top(tokens: &[Token], wanted: &str) -> bool {
    let mut depth = 0usize;
    tokens.iter().any(|token| match token {
        Token::Sign('(') => {
            depth += 1;
            false
        }
        Token::Sign(')') => {
            depth = depth.saturating_sub(1);
            false
        }
        Token::Word(w) => depth == 0 && w == wanted,
        _ => false,
    })
}

/// The statements inside parentheses (`(SELECT …)`), each read as what it runs: the worst of
/// them, or a read when there is none.
fn nested(tokens: &[Token], depth: usize) -> RequestClass {
    let mut class = RequestClass::Read;
    let mut k = 0;
    while k < tokens.len() {
        if tokens[k] == Token::Sign('(')
            && let Some(Token::Word(w)) = tokens.get(k + 1)
            && STATEMENTS.contains(&w.as_str())
        {
            let end = closing(tokens, k);
            class = worst(class, classify(&tokens[k + 1..end], depth + 1));
            k = end;
        }
        k += 1;
    }
    class
}

/// What the guard makes of the statement in `tokens`.
fn classify(tokens: &[Token], depth: usize) -> RequestClass {
    if depth > MAX_DEPTH {
        return RequestClass::Unknown;
    }
    let class = match word(tokens, 0) {
        "SELECT" => RequestClass::Read,
        "INSERT" => RequestClass::Write,
        "UPDATE" if at_top(tokens, "WHERE") => RequestClass::Write,
        "UPDATE" => RequestClass::UpdateAll,
        "DELETE" if at_top(tokens, "WHERE") => RequestClass::Write,
        "DELETE" => RequestClass::DeleteAll,
        // Harper's SQL has nothing else: the server refuses it.
        _ => RequestClass::Unknown,
    };
    worst(class, nested(tokens, depth))
}

/// What the guard makes of one Harper statement (of several, the worst: the splitter never
/// gives the guard two, but a `;` the guard is given still separates them).
pub fn statement_class(statement: &str) -> RequestClass {
    let tokens = tokens(statement);
    let mut class = None;
    for part in tokens.split(|t| *t == Token::Sign(';')) {
        if part.is_empty() {
            continue;
        }
        let this = classify(part, 0);
        class = Some(class.map_or(this, |c| worst(c, this)));
    }
    // Nothing to run is never a read.
    class.unwrap_or(RequestClass::Unknown)
}

/// What the core will not send, because Harper would misread it:
/// - a statement whose first word is not followed by a space: one that begins with a comment
///   or a sign, or whose first word is followed by a line break, a tab or a sign. Harper names a
///   statement by the text before its first space, and refuses one it cannot name;
/// - a statement with `--` or `/*` inside a backtick name: Harper strips comments before it
///   reads a statement, without minding backticks, so it would cut the name there.
pub fn refuse_statement(statement: &str) -> Option<RequestError> {
    let start = statement.len() - statement.trim_start().len();
    let text = &statement[start..];
    let first_word_len = text
        .char_indices()
        .find(|(_, c)| !(c.is_alphanumeric() || *c == '_'))
        .map_or(text.len(), |(at, _)| at);
    let refuse = |position: usize, message: &str| {
        Some(RequestError {
            position,
            message: message.to_string(),
        })
    };
    if text.starts_with("--") || text.starts_with("/*") {
        return refuse(
            start,
            "Harper reads a statement's kind from its first word: move the comment after it (`SELECT /* … */ …`)",
        );
    }
    if first_word_len == 0 {
        return refuse(
            start,
            "Harper reads a statement's kind from its first word: begin the statement with SELECT, INSERT, UPDATE or DELETE",
        );
    }
    // A statement that is one word alone is the server's to refuse; after the first word, a
    // space and nothing else.
    if let Some(next) = text[first_word_len..].chars().next()
        && next != ' '
    {
        return refuse(
            start + first_word_len,
            "Harper reads a statement's kind from the text before its first space: write a space right after the first word (`SELECT name`, then a line break where you like)",
        );
    }
    for region in HarperScanner::new(statement) {
        if region.kind == RegionKind::QuotedName {
            let name = &statement[region.range.clone()];
            if name.starts_with('`')
                && let Some(at) = ["--", "/*"].iter().filter_map(|c| name.find(c)).min()
            {
                return refuse(
                    region.range.start + at,
                    "Harper reads `--` and `/*` inside a backtick name as a comment: this name cannot be written in Harper's SQL",
                );
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(script: &str) -> Vec<&str> {
        HarperDialect
            .split_statements(script)
            .iter()
            .map(|s| s.text(script))
            .collect()
    }

    #[test]
    fn statements_end_at_semicolons_outside_strings_names_and_comments() {
        let script = "SELECT * FROM dev.dog WHERE name = 'x;y\\'z' AND n = 'it''s;';\n\
                      SELECT \"a;b\" AS s, `we;ird`, [we;ird too] FROM dev.dog;\n\
                      SELECT 1 /* block; */ AS one -- line; comment\n;\n\
                      SELECT @[1, 2] AS a;\n\
                      SELECT 2";
        assert_eq!(
            texts(script),
            [
                "SELECT * FROM dev.dog WHERE name = 'x;y\\'z' AND n = 'it''s;'",
                "SELECT \"a;b\" AS s, `we;ird`, [we;ird too] FROM dev.dog",
                "SELECT 1 /* block; */ AS one -- line; comment",
                "SELECT @[1, 2] AS a",
                "SELECT 2",
            ]
        );
        assert!(texts(";; /* only */ ; -- nothing\n;").is_empty());
    }

    /// The comments before a statement are not part of it: Harper would refuse a statement that
    /// begins with one. The ones inside it are.
    #[test]
    fn a_statement_starts_at_its_first_word() {
        assert_eq!(
            texts(
                "-- The dogs.\n/* all of them */ SELECT * FROM dev.dog; -- next\nSELECT /* in */ 2"
            ),
            ["SELECT * FROM dev.dog", "SELECT /* in */ 2"]
        );
    }

    #[test]
    fn hashes_and_double_slashes_are_code_and_comments_do_not_nest() {
        assert_eq!(
            texts("SELECT 1 # a; SELECT 2 // b; SELECT 3--c;\nSELECT 4"),
            ["SELECT 1 # a", "SELECT 2 // b", "SELECT 3--c;\nSELECT 4"]
        );
        assert_eq!(
            texts("SELECT /* a /* b */ 1; */ 2"),
            ["SELECT /* a /* b */ 1", "*/ 2"]
        );
    }

    #[test]
    fn what_never_closes_runs_to_the_end() {
        assert_eq!(texts("SELECT 'open; SELECT 2"), ["SELECT 'open; SELECT 2"]);
        assert_eq!(texts("SELECT `open; SELECT 2"), ["SELECT `open; SELECT 2"]);
        assert_eq!(texts("SELECT [open; SELECT 2"), ["SELECT [open; SELECT 2"]);
        assert_eq!(texts("SELECT 'a\\"), ["SELECT 'a\\"]);
    }

    #[test]
    fn the_guard_reads_what_each_statement_runs() {
        let class = statement_class;
        for read in [
            "SELECT * FROM dev.dog",
            "select d.name, o.who from dev.dog as d inner join dev.owner as o on o.dog_id = d.id",
            "SELECT COUNT(*) FROM dev.dog WHERE id IN (SELECT id FROM dev.dog)",
            "SELECT 'DELETE FROM x', `UPDATE` FROM dev.dog /* DELETE */ -- UPDATE",
            "SELECT * FROM system.hdb_user",
        ] {
            assert_eq!(class(read), RequestClass::Read, "{read}");
        }
        for write in [
            "INSERT INTO dev.dog (id, name) VALUES (1, 'Penny')",
            "UPDATE dev.dog SET age = 1 WHERE id = 1",
            "DELETE FROM dev.dog WHERE id = 1",
        ] {
            assert_eq!(class(write), RequestClass::Write, "{write}");
        }
        for update_all in [
            "UPDATE dev.dog SET age = 1",
            "UPDATE dev.dog SET age = 1 /* WHERE x */ -- WHERE y",
        ] {
            assert_eq!(class(update_all), RequestClass::UpdateAll, "{update_all}");
        }
        for delete_all in ["DELETE FROM dev.dog", "delete from dev.dog -- where id = 1"] {
            assert_eq!(class(delete_all), RequestClass::DeleteAll, "{delete_all}");
        }
        for unknown in [
            "CREATE TABLE dev.cat (id INT)",
            "DROP TABLE dev.dog",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "(SELECT 1)",
            "NOSUCH thing",
            "'just a string'",
            "",
            "/* only */",
            ";",
        ] {
            assert_eq!(class(unknown), RequestClass::Unknown, "{unknown:?}");
        }
    }

    #[test]
    fn parentheses_deeper_than_the_guard_reads_are_unknown() {
        let nested =
            |depth: usize| format!("{}SELECT 1{}", "SELECT (".repeat(depth), ")".repeat(depth));
        assert_eq!(
            statement_class(&nested(MAX_DEPTH + 2)),
            RequestClass::Unknown
        );
        assert_eq!(statement_class(&nested(4)), RequestClass::Read);
    }

    #[test]
    fn what_harper_would_misread_is_refused_before_it_is_sent() {
        for (statement, position, says) in [
            ("/* lead */ SELECT 1", 0, "move the comment after it"),
            ("-- lead\nSELECT 1", 0, "move the comment after it"),
            (
                "  SELECT\n  name FROM dev.dog",
                8,
                "write a space right after the first word",
            ),
            (
                "SELECT\tname FROM dev.dog",
                6,
                "write a space right after the first word",
            ),
            (
                "SELECT* FROM dev.dog",
                6,
                "write a space right after the first word",
            ),
            ("(SELECT 1)", 0, "begin the statement with SELECT"),
            (
                "SELECT `a--b` FROM dev.dog",
                9,
                "cannot be written in Harper's SQL",
            ),
            (
                "SELECT * FROM dev.`x/*y`",
                20,
                "cannot be written in Harper's SQL",
            ),
        ] {
            let refused = refuse_statement(statement)
                .unwrap_or_else(|| panic!("{statement:?} was not refused"));
            assert!(
                refused.message.contains(says),
                "{statement:?}: {}",
                refused.message
            );
            assert_eq!(refused.position, position, "{statement:?}");
        }
        for sent in [
            "SELECT name\nFROM dev.dog\nWHERE id = 1",
            "select name from dev.dog",
            "SELECT /* inline */ 1",
            "SELECT [a--b] FROM dev.dog",
            "SELECT 'a--b' AS s",
            "COMMIT",
            "INSERT INTO dev.dog (id) VALUES (1)",
        ] {
            assert!(refuse_statement(sent).is_none(), "{sent:?}");
        }
    }

    #[test]
    fn names_are_in_backticks_and_a_table_opens_bounded() {
        let d = HarperDialect;
        assert_eq!(d.quote_identifier("dog"), "`dog`");
        assert_eq!(
            browse_statement("dev", "a b").as_deref(),
            Some("SELECT * FROM `dev`.`a b` LIMIT 200")
        );
        assert_eq!(
            browse_statement("dev", "a-b.c").as_deref(),
            Some("SELECT * FROM `dev`.`a-b.c` LIMIT 200")
        );
        for unwritable in ["we'ird", "a--b", "x/*y", ""] {
            assert_eq!(browse_statement("dev", unwritable), None, "{unwritable:?}");
            assert!(!writable_name(unwritable));
        }
        let statement = browse_statement("dev", "dog").unwrap();
        assert!(refuse_statement(&statement).is_none());
        assert_eq!(statement_class(&statement), RequestClass::Read);
        assert!(!d.is_sql());
        assert!(!d.reads_requests());
    }
}
