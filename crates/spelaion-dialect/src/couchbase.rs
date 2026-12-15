//! Couchbase's SQL++ (N1QL), as the core reads it (ADR-056): a language shaped like SQL whose
//! statements are sent as they are written, one per request to the cluster's Query Service, but
//! which `sqlparser` does not read (keyspaces named `bucket.scope.collection`, `USE KEYS`,
//! `UPSERT`, `NEST`, JSON literals, `META()`). Its splitter, quoting and guard lists are its
//! own, here.
//!
//! Every rule below was checked against Couchbase Server 8.0 (Community Edition):
//! - Strings are `'…'` and `"…"`. A backslash escapes the next character in both (`\n`, `\'`,
//!   `\\`, `ñ`, as JSON reads them); a single quote may also be doubled (`'it''s'`), a
//!   double quote may not (`"a""b"` is two strings to the server, which refuses them).
//! - Names are quoted in backticks: a backtick inside one is doubled or written `` \` ``, and a
//!   backslash escapes the next character there too. A trailing `i` (`` `name`i ``) makes the
//!   name match without regard to case; it is code after the name.
//! - Comments are `-- …` to the end of the line and `/* … */`, which do not nest. `#` and `//`
//!   are code (the server refuses them). `/*+ … */` is an optimizer hint, a comment here.
//! - Statements end at a `;` outside strings, names and comments. The server runs one statement
//!   per request and refuses a second one; a `;` at the end of the only one is allowed.
//! - The guard reads each statement's words ([`statement_class`]): `SELECT`, `WITH`, `EXPLAIN`,
//!   `ADVISE` and `INFER` read; `INSERT`, `UPSERT`, `MERGE`, an index's, a scope's, a
//!   collection's, a function's or a sequence's `CREATE` or `ALTER`, `BUILD INDEX`,
//!   `UPDATE STATISTICS`, `ANALYZE` and an `UPDATE` or `DELETE` with a `WHERE` or `USE KEYS`
//!   write; an `UPDATE` without either changes every document of its keyspace, a `DELETE`
//!   without either deletes every one; every `DROP` drops; users, groups, buckets, roles,
//!   prepared statements and anything else are unknown, never a read.
//! - A transaction (`BEGIN WORK`, `START TRANSACTION`, `COMMIT`, `ROLLBACK`, `SAVEPOINT`,
//!   `SET TRANSACTION`) is refused before it is sent ([`refuse_statement`]): the service ties a
//!   transaction's statements to the `txid` its first one returns, which each request must carry,
//!   and each statement here is a request of its own.

use spelaion_driver_api::{Dialect, RequestClass, RequestError, StatementSpan};

use crate::scanner::{self, Region, RegionKind};

/// Couchbase's SQL++.
#[derive(Debug, Clone, Copy, Default)]
pub struct CouchbaseDialect;

impl Dialect for CouchbaseDialect {
    fn name(&self) -> &'static str {
        "couchbase"
    }

    fn split_statements(&self, script: &str) -> Vec<StatementSpan> {
        scanner::statements(CouchbaseScanner::new(script))
    }

    /// A name in backticks: a backtick in it doubled, a backslash escaped (the server reads a
    /// backslash as escaping the character after it).
    fn quote_identifier(&self, ident: &str) -> String {
        format!("`{}`", ident.replace('\\', "\\\\").replace('`', "``"))
    }

    fn code_ranges(&self, script: &str) -> Vec<std::ops::Range<usize>> {
        scanner::code_ranges(CouchbaseScanner::new(script))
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

/// How many documents opening a collection shows: never the whole of it.
pub const BROWSE_LIMIT: u32 = 200;

/// The statement that shows a collection's first documents, each with its key first, as
/// `META().id`: a document's own `id` field is often there too, and is left as it is. `schema`
/// is the plugin's `bucket.scope` (a scope's name never holds a `.`, a bucket's may); `None`
/// when it is not one.
pub fn browse_statement(schema: &str, collection: &str) -> Option<String> {
    let (bucket, scope) = schema
        .rsplit_once('.')
        .filter(|(b, s)| !b.is_empty() && !s.is_empty())?;
    let d = CouchbaseDialect;
    Some(format!(
        "SELECT META(d).id AS `META().id`, d.* FROM {}.{}.{} AS d LIMIT {BROWSE_LIMIT}",
        d.quote_identifier(bucket),
        d.quote_identifier(scope),
        d.quote_identifier(collection)
    ))
}

// ------------------------------------------------------------------------------ splitting

/// The byte after a region quoted by `quote` that starts at `i`: a backslash escapes the next
/// byte, and a doubled quote stays inside when `doubles` says it may.
fn quoted_end(b: &[u8], i: usize, quote: u8, doubles: bool) -> usize {
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            c if c == quote => {
                if doubles && b.get(j + 1) == Some(&quote) {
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

/// Where the `--` comment that starts at `i` ends: at a carriage return or a line feed, as the
/// Query Service ends it (SDB-551).
fn line_end(script: &str, i: usize) -> usize {
    crate::line_break_from(script.as_bytes(), i)
}

/// The string, quoted name or comment that starts at byte `i`, with the byte after it; `None`
/// when none starts there. The scanner's one reading of them.
fn opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    let b = script.as_bytes();
    match *b.get(i)? {
        b'\'' => Some((RegionKind::String, quoted_end(b, i, b'\'', true))),
        b'"' => Some((RegionKind::String, quoted_end(b, i, b'"', false))),
        b'`' => Some((RegionKind::QuotedName, quoted_end(b, i, b'`', true))),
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

/// SQL++'s lexical scanner (ADR-065): the script as regions. Strings, names and comments are
/// read by [`opening`]; a statement ends at a `;` outside them. The splitter, `code_ranges` and
/// the guard's words all read it.
struct CouchbaseScanner<'a> {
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

impl<'a> CouchbaseScanner<'a> {
    fn new(script: &'a str) -> Self {
        Self {
            script,
            i: 0,
            start: 0,
            has_code: false,
            ended: false,
        }
    }

    /// The statement that ends at `end`, if it held code.
    fn statement(&mut self, end: usize) -> Option<StatementSpan> {
        let has_code = std::mem::take(&mut self.has_code);
        crate::trimmed(self.script, self.start, end).filter(|_| has_code)
    }
}

impl Iterator for CouchbaseScanner<'_> {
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
                    self.has_code = true;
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
                self.has_code = true;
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
    /// A word, upper case: letters, digits, `_` and `$` (a parameter's name is one word).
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
    for region in CouchbaseScanner::new(text) {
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
const STATEMENTS: &[&str] = &[
    "SELECT",
    "WITH",
    "EXPLAIN",
    "ADVISE",
    "INFER",
    "INSERT",
    "UPSERT",
    "MERGE",
    "UPDATE",
    "DELETE",
    "CREATE",
    "ALTER",
    "BUILD",
    "ANALYZE",
    "DROP",
    "GRANT",
    "REVOKE",
    "PREPARE",
    "EXECUTE",
    "BEGIN",
    "START",
    "COMMIT",
    "ROLLBACK",
    "SAVEPOINT",
    "SET",
];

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

/// Whether the words `words` follow one another in `tokens` outside every parenthesis.
fn at_top(tokens: &[Token], words: &[&str]) -> bool {
    let mut depth = 0usize;
    for (k, token) in tokens.iter().enumerate() {
        match token {
            Token::Sign('(') => depth += 1,
            Token::Sign(')') => depth = depth.saturating_sub(1),
            Token::Word(_)
                if depth == 0
                    && words
                        .iter()
                        .enumerate()
                        .all(|(n, w)| word(tokens, k + n) == *w) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// The statements inside parentheses (`(SELECT …)`), each read as what it runs: the worst of
/// them, or a read when there is none. Each is read once, with what it holds.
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

/// Whether an `UPDATE` or a `DELETE` names the documents it changes: a `WHERE` or `USE KEYS`
/// of its own (not of a subquery's).
fn bounded(tokens: &[Token]) -> bool {
    at_top(tokens, &["WHERE"]) || at_top(tokens, &["USE", "KEYS"])
}

/// What the guard makes of the statement in `tokens`.
fn classify(tokens: &[Token], depth: usize) -> RequestClass {
    if depth > MAX_DEPTH {
        return RequestClass::Unknown;
    }
    if tokens.first() == Some(&Token::Sign('(')) {
        // A query in parentheses, perhaps one side of a `UNION`: what each part runs.
        return match word(tokens, 1) {
            "SELECT" | "WITH" => worst(RequestClass::Read, nested(tokens, depth)),
            _ => RequestClass::Unknown,
        };
    }
    let class = match word(tokens, 0) {
        "SELECT" | "WITH" => RequestClass::Read,
        // The plan, the indexes the statement would want, or the documents' shape: the
        // statement named is not run.
        "EXPLAIN" | "ADVISE" => return RequestClass::Read,
        "INFER" => RequestClass::Read,
        "INSERT" | "UPSERT" | "MERGE" => RequestClass::Write,
        "UPDATE" if word(tokens, 1) == "STATISTICS" => RequestClass::Write,
        "UPDATE" if bounded(tokens) => RequestClass::Write,
        "UPDATE" => RequestClass::UpdateAll,
        "DELETE" if bounded(tokens) => RequestClass::Write,
        "DELETE" => RequestClass::DeleteAll,
        "CREATE" => {
            // `CREATE OR REPLACE FUNCTION`.
            let what = if word(tokens, 1) == "OR" && word(tokens, 2) == "REPLACE" {
                word(tokens, 3)
            } else {
                word(tokens, 1)
            };
            match what {
                "INDEX" | "PRIMARY" | "VECTOR" | "SCOPE" | "COLLECTION" | "FUNCTION"
                | "SEQUENCE" => RequestClass::Write,
                // Users, groups, buckets: the cluster's own administration.
                _ => RequestClass::Unknown,
            }
        }
        "ALTER" => match word(tokens, 1) {
            "INDEX" | "SEQUENCE" => RequestClass::Write,
            _ => RequestClass::Unknown,
        },
        // They build indexes or the optimizer's statistics.
        "BUILD" | "ANALYZE" => RequestClass::Write,
        "DROP" => RequestClass::Drop,
        // Roles, prepared statements (which run whatever was prepared), functions run by name
        // (which may write), transactions (refused anyway) and anything else.
        _ => RequestClass::Unknown,
    };
    worst(class, nested(tokens, depth))
}

/// What the guard makes of one SQL++ statement (of several, the worst: the splitter never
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

/// What the core will not send: a statement that begins, ends or marks a transaction. The
/// service ties a transaction's statements to the `txid` its first one returns, and each
/// statement here is a request of its own that carries none: a `BEGIN WORK` would leave a
/// transaction open on the server that nothing then runs in, and a `COMMIT` would commit nothing.
pub fn refuse_statement(statement: &str) -> Option<RequestError> {
    let tokens = tokens(statement);
    let first = word(&tokens, 0);
    let transaction = match first {
        "BEGIN" | "START" | "COMMIT" | "ROLLBACK" | "SAVEPOINT" => true,
        "SET" => word(&tokens, 1) == "TRANSACTION",
        _ => false,
    };
    if transaction {
        let position = statement.len() - statement.trim_start().len();
        return Some(RequestError {
            position,
            message: format!(
                "`{first}` is not run here: each Couchbase statement is sent in a request of its own, so a transaction cannot span statements"
            ),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(script: &str) -> Vec<&str> {
        CouchbaseDialect
            .split_statements(script)
            .iter()
            .map(|s| s.text(script))
            .collect()
    }

    #[test]
    fn statements_end_at_semicolons_outside_strings_names_and_comments() {
        let script = "SELECT * FROM b.s.c WHERE name = 'x;y\\'z' AND n = 'it''s;';\n\
                      INSERT INTO b.s.c (KEY, VALUE) VALUES (\"k;1\", {\"a;\": \"q\\\";\"});\n\
                      SELECT `we;ird`, `a``b;`, `c\\`d;` FROM b;\n\
                      /* block; */ SELECT 1 -- line; comment\n;\n\
                      SELECT 2";
        assert_eq!(
            texts(script),
            [
                "SELECT * FROM b.s.c WHERE name = 'x;y\\'z' AND n = 'it''s;'",
                "INSERT INTO b.s.c (KEY, VALUE) VALUES (\"k;1\", {\"a;\": \"q\\\";\"})",
                "SELECT `we;ird`, `a``b;`, `c\\`d;` FROM b",
                "/* block; */ SELECT 1 -- line; comment",
                "SELECT 2",
            ]
        );
        assert!(texts(";; /* only */ ; -- nothing\n;").is_empty());
    }

    /// A double quote is never doubled: `"a"";"` is the string `a`, then the string `;`, as the
    /// server reads them (and refuses).
    #[test]
    fn only_a_single_quote_or_a_backtick_is_doubled() {
        assert_eq!(texts("SELECT \"a\"\";\"; SELECT 2").len(), 2);
        assert_eq!(
            texts("SELECT \"a\";\"; SELECT 2"),
            ["SELECT \"a\"", "\"; SELECT 2"]
        );
        assert_eq!(texts("SELECT 'a'';'; SELECT 2").len(), 2);
    }

    #[test]
    fn hashes_and_double_slashes_are_code_and_comments_do_not_nest() {
        assert_eq!(
            texts("SELECT 1 # a; SELECT 2 // b; SELECT 3--c;\nSELECT 4"),
            ["SELECT 1 # a", "SELECT 2 // b", "SELECT 3--c;\nSELECT 4"]
        );
        // The first `*/` ends the comment, so the `;` after it ends the statement.
        assert_eq!(
            texts("SELECT /* a /* b */ 1; */ 2"),
            ["SELECT /* a /* b */ 1", "*/ 2"]
        );
        // An optimizer hint is a comment.
        assert_eq!(
            CouchbaseDialect.code_ranges("SELECT /*+ INDEX(c ix) */ 1"),
            [0..7, 25..27]
        );
    }

    #[test]
    fn what_never_closes_runs_to_the_end() {
        assert_eq!(texts("SELECT 'open; SELECT 2"), ["SELECT 'open; SELECT 2"]);
        assert_eq!(texts("SELECT `open; SELECT 2"), ["SELECT `open; SELECT 2"]);
        assert_eq!(
            texts("SELECT /* open; SELECT 2"),
            ["SELECT /* open; SELECT 2"]
        );
        // A backslash as the last byte of an open string.
        assert_eq!(texts("SELECT 'a\\"), ["SELECT 'a\\"]);
        assert_eq!(texts("SELECT 'ñ\\ñ'; SELECT 2").len(), 2);
    }

    #[test]
    fn the_guard_reads_what_each_statement_runs() {
        let class = statement_class;
        for read in [
            "SELECT * FROM `travel-sample`.inventory.airline LIMIT 10",
            "select raw name from system:keyspaces",
            "WITH a AS (SELECT 1) SELECT * FROM a",
            "EXPLAIN DELETE FROM b.s.c",
            "EXPLAIN FUNCTION f",
            "ADVISE SELECT * FROM b.s.c WHERE n = 1",
            "INFER b.s.c WITH {\"sample_size\": 10}",
            "(SELECT 1) UNION (SELECT 2)",
            "SELECT 'DROP INDEX x', `DELETE` FROM b /* DROP */ -- DELETE",
            "SELECT NEXT VALUE FOR b.s.seq",
        ] {
            assert_eq!(class(read), RequestClass::Read, "{read}");
        }
        for write in [
            "INSERT INTO b.s.c (KEY, VALUE) VALUES ('k', {'a': 1})",
            "INSERT INTO b.s.c (KEY k, VALUE v) SELECT META().id AS k, v FROM b.s.d AS v",
            "UPSERT INTO b.s.c (KEY, VALUE) VALUES ('k', {})",
            "MERGE INTO b.s.c AS t USING b.s.d AS s ON t.id = s.id WHEN MATCHED THEN DELETE",
            "UPDATE b.s.c SET n = 1 WHERE name = 'Ada'",
            "UPDATE b.s.c USE KEYS 'k1' SET n = 1",
            "UPDATE b.s.c AS d USE KEYS ['k1', 'k2'] UNSET d.n RETURNING d",
            "DELETE FROM b.s.c WHERE n < 3",
            "DELETE FROM b.s.c USE KEYS 'k1'",
            "CREATE PRIMARY INDEX ON b.s.c",
            "CREATE INDEX ix ON b.s.c(name)",
            "CREATE VECTOR INDEX vx ON b.s.c(v VECTOR) WITH {\"dimension\": 3}",
            "CREATE SCOPE b.s",
            "CREATE COLLECTION b.s.c",
            "CREATE FUNCTION f(x) { x + 1 }",
            "CREATE OR REPLACE FUNCTION f(x) { x + 2 }",
            "CREATE SEQUENCE b.s.seq",
            "ALTER INDEX ix ON b.s.c WITH {\"action\": \"move\"}",
            "BUILD INDEX ON b.s.c(ix)",
            "UPDATE STATISTICS FOR b.s.c(name)",
            "ANALYZE b.s.c(name)",
        ] {
            assert_eq!(class(write), RequestClass::Write, "{write}");
        }
        for update_all in [
            "UPDATE b.s.c SET n = 1",
            "UPDATE b.s.c USE INDEX (ix) SET n = 1",
            "UPDATE b.s.c SET n = (SELECT RAW 1 FROM b.s.d WHERE x = 1)[0]",
            "UPDATE b.s.c SET n = 1 /* WHERE x */ -- WHERE y",
        ] {
            assert_eq!(class(update_all), RequestClass::UpdateAll, "{update_all}");
        }
        for delete_all in [
            "DELETE FROM b.s.c",
            "DELETE FROM b.s.c AS d LIMIT 10",
            "delete from b.s.c returning meta().id",
        ] {
            assert_eq!(class(delete_all), RequestClass::DeleteAll, "{delete_all}");
        }
        for drop in [
            "DROP INDEX ix ON b.s.c",
            "DROP PRIMARY INDEX ON b.s.c",
            "DROP COLLECTION b.s.c",
            "DROP SCOPE b.s",
            "DROP FUNCTION f",
            "DROP SEQUENCE b.s.seq",
            "DROP BUCKET b",
            "DROP USER u",
        ] {
            assert_eq!(class(drop), RequestClass::Drop, "{drop}");
        }
        for unknown in [
            "CREATE USER u PASSWORD 'p'",
            "CREATE BUCKET b WITH {\"ramQuota\": 100}",
            "ALTER USER u PASSWORD 'p'",
            "GRANT query_select ON b TO u",
            "REVOKE query_select ON b FROM u",
            "PREPARE p FROM SELECT 1",
            "EXECUTE p",
            "EXECUTE FUNCTION f(1)",
            "(1)",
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
    fn a_transaction_is_refused_before_it_is_sent() {
        for statement in [
            " begin work",
            "BEGIN TRANSACTION",
            "START TRANSACTION",
            "commit",
            "ROLLBACK WORK",
            "ROLLBACK TO SAVEPOINT s",
            "SAVEPOINT s",
            "SET TRANSACTION ISOLATION LEVEL READ COMMITTED",
        ] {
            let refused = refuse_statement(statement).unwrap();
            assert!(
                refused
                    .message
                    .contains("a transaction cannot span statements"),
                "{}",
                refused.message
            );
        }
        assert_eq!(refuse_statement(" begin work").unwrap().position, 1);
        for sent in [
            "SELECT * FROM b.s.beginners",
            "/* commit */ SELECT 1",
            "SELECT 'BEGIN'",
            "SET",
        ] {
            assert!(refuse_statement(sent).is_none(), "{sent}");
        }
    }

    #[test]
    fn names_are_in_backticks_and_a_collection_opens_bounded() {
        let d = CouchbaseDialect;
        assert_eq!(d.quote_identifier("orders"), "`orders`");
        assert_eq!(d.quote_identifier("a`b\\c"), "`a``b\\\\c`");
        // The quoted name reads back as one name.
        let quoted = d.quote_identifier("we`ird\\");
        assert_eq!(
            opening(&quoted, 0),
            Some((RegionKind::QuotedName, quoted.len()))
        );
        assert_eq!(
            browse_statement("travel-sample.inventory", "airline").as_deref(),
            Some(
                "SELECT META(d).id AS `META().id`, d.* FROM `travel-sample`.`inventory`.`airline` AS d LIMIT 200"
            )
        );
        // A bucket's name may hold a `.`; a scope's never does.
        assert_eq!(
            browse_statement("a.b.s", "c").as_deref(),
            Some("SELECT META(d).id AS `META().id`, d.* FROM `a.b`.`s`.`c` AS d LIMIT 200")
        );
        assert_eq!(browse_statement("nodot", "c"), None);
        assert!(!d.is_sql());
        assert!(!d.reads_requests());
    }
}
