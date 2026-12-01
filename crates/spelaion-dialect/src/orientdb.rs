//! OrientDB's SQL, as the core reads it (ADR-056): a language shaped like SQL whose statements
//! are sent as they are written, one per request to the server's HTTP API, but which `sqlparser`
//! does not read (classes, vertices and edges, `MATCH`, `TRAVERSE`, records named `#12:0`, JSON
//! content, script blocks). Its splitter, quoting and guard lists are its own, here. Gremlin, the
//! server's other language, is not read, so it is not offered.
//!
//! Every rule below was checked against OrientDB 3.2's server (the HTTP API's `sql` language):
//! - Strings are `'…'` and `"…"`; a backslash escapes the next character, and a quote is never
//!   doubled (`'it''s'` is two strings to the server, which refuses it).
//! - Names are quoted in backticks; `` \` `` is a backtick inside one. The server's lexer takes
//!   the longest quoted name it can: a backtick right after a backslash may end the name or be
//!   part of it, and it is part of it when a later backtick can end the name
//!   (`` `a\` from t where x = `b` `` is one name). [`opening`] reads it the same way.
//! - Comments are `/* … */` only, and they do not nest. `--`, `//` and `#` are code: the server
//!   refuses `SELECT 1 -- note`, and `#12:0` names a record.
//! - Statements end at a `;` outside strings, names, comments and `{ … }`: a script block
//!   (`IF (…) { …; …; }`) is one statement, which the server runs in one request, and so is JSON
//!   content. The server never runs two statements of one request: it refuses the second.
//! - The guard reads each statement's words ([`statement_class`]): `SELECT`, `MATCH`, `TRAVERSE`
//!   and `EXPLAIN` read; `INSERT`, `CREATE`, `ALTER`, `MOVE` and an `UPDATE` or `DELETE` with a
//!   `WHERE` (or of one record) write; an `UPDATE` without one changes every record of its class,
//!   a `DELETE` without one, and `TRUNCATE CLASS`, delete every record; `DROP` and `IMPORT` drop;
//!   users, permissions, backups and anything else are unknown, never a read. `LET`, `PROFILE`
//!   and the statements inside a block, or inside parentheses, are read as what they run.
//! - `BEGIN`, `COMMIT` and `ROLLBACK` on their own are refused before they are sent
//!   ([`refuse_statement`]): each statement is a request of its own, so a transaction cannot span
//!   two of them. Inside a block they run in its request, as the server does.

use spelaion_driver_api::{Dialect, RequestClass, RequestError, StatementSpan};

use crate::scanner::{self, Region, RegionKind};

/// OrientDB's SQL.
#[derive(Debug, Clone, Copy, Default)]
pub struct OrientdbDialect;

impl Dialect for OrientdbDialect {
    fn name(&self) -> &'static str {
        "orientdb"
    }

    fn split_statements(&self, script: &str) -> Vec<StatementSpan> {
        scanner::statements(OrientdbScanner::new(script))
    }

    /// A name in backticks, a backtick in it written `` \` ``. A backslash is not escaped (the
    /// server reads `\\` in a name as two backslashes), so a name that ends in a backslash cannot
    /// be written in a way the server reads back; OrientDB refuses such class names anyway.
    fn quote_identifier(&self, ident: &str) -> String {
        format!("`{}`", ident.replace('`', "\\`"))
    }

    fn code_ranges(&self, script: &str) -> Vec<std::ops::Range<usize>> {
        scanner::code_ranges(OrientdbScanner::new(script))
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
        Some(browse_statement(&object.name))
    }
}

/// How many records opening a class shows: never the whole of it.
pub const BROWSE_LIMIT: u32 = 200;

/// The statement that shows a class's first records (its subclasses' too, as OrientDB reads
/// `FROM` a class).
pub fn browse_statement(class: &str) -> String {
    format!(
        "SELECT FROM {} LIMIT {BROWSE_LIMIT}",
        OrientdbDialect.quote_identifier(class)
    )
}

// ------------------------------------------------------------------------------ splitting

/// The string, quoted name or comment that starts at byte `i`, with the byte after it; `None`
/// when none starts there. The scanner's one reading of them.
fn opening(script: &str, i: usize) -> Option<(RegionKind, usize)> {
    let b = script.as_bytes();
    match *b.get(i)? {
        quote @ (b'\'' | b'"') => {
            let mut j = i + 1;
            while j < b.len() {
                match b[j] {
                    b'\\' => j += 2,
                    c if c == quote => return Some((RegionKind::String, j + 1)),
                    _ => j += 1,
                }
            }
            Some((RegionKind::String, b.len()))
        }
        b'`' => Some((RegionKind::QuotedName, quoted_name_end(b, i))),
        b'/' if b.get(i + 1) == Some(&b'*') => Some((
            RegionKind::Comment,
            script[i + 2..]
                .find("*/")
                .map_or(b.len(), |end| i + 2 + end + 2),
        )),
        _ => None,
    }
}

/// The byte after the quoted name that starts at `i`, read as the server's lexer reads it: the
/// longest text from `i` that is a backtick, then characters that are not backticks or are a
/// backtick right after a backslash, then a backtick. A backtick after a backslash may end the
/// name, but the name goes on to a later backtick when one can end it; one that does not follow
/// a backslash always ends it. With no backtick to end it, the name runs to the end of the text.
fn quoted_name_end(b: &[u8], i: usize) -> usize {
    let mut last_possible = None;
    let mut j = i + 1;
    while j < b.len() {
        if b[j] == b'`' {
            // `b[i]` is the opening backtick, so the byte before `j` is inside the name.
            if b[j - 1] == b'\\' {
                last_possible = Some(j + 1);
            } else {
                return j + 1;
            }
        }
        j += 1;
    }
    last_possible.unwrap_or(b.len())
}

/// OrientDB's lexical scanner (ADR-065): the script as regions. Strings, names and comments are
/// read by [`opening`]; a statement ends at a `;` outside them and outside every `{ … }` of its
/// code (a block, JSON content). A `}` with no `{` before it is code that closes nothing. The
/// splitter, `code_ranges` and the guard's words all read it.
struct OrientdbScanner<'a> {
    script: &'a str,
    /// Where the next region starts.
    i: usize,
    /// Where the current statement starts.
    start: usize,
    /// Whether the current statement holds anything but white space and comments.
    has_code: bool,
    /// How many `{` of the current statement's code are open.
    braces: usize,
    /// The end of the script was reached.
    ended: bool,
}

impl<'a> OrientdbScanner<'a> {
    fn new(script: &'a str) -> Self {
        Self {
            script,
            i: 0,
            start: 0,
            has_code: false,
            braces: 0,
            ended: false,
        }
    }

    /// The statement that ends at `end`, if it held code.
    fn statement(&mut self, end: usize) -> Option<StatementSpan> {
        let has_code = std::mem::take(&mut self.has_code);
        self.braces = 0;
        crate::trimmed(self.script, self.start, end).filter(|_| has_code)
    }
}

impl Iterator for OrientdbScanner<'_> {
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
                self.i = end.max(i + 1);
                return Some(Region {
                    kind,
                    range: i..self.i,
                });
            }
            match b[i] {
                b';' if self.braces == 0 => {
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
                b'{' => self.braces += 1,
                b'}' => self.braces = self.braces.saturating_sub(1),
                _ => {}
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
    /// A word, upper case: letters, digits, `_` and `$` (a variable's name is one word).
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
    for region in OrientdbScanner::new(text) {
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

/// How deep blocks and parentheses are read: anything deeper is unknown.
const MAX_DEPTH: usize = 32;

/// The words that start a statement, which the guard reads as one wherever it starts: after
/// `(` or `=` of a `LET`, and inside a block.
const STATEMENTS: &[&str] = &[
    "SELECT", "MATCH", "TRAVERSE", "EXPLAIN", "PROFILE", "FIND", "INSERT", "CREATE", "UPDATE",
    "DELETE", "TRUNCATE", "DROP", "ALTER", "MOVE", "REBUILD", "OPTIMIZE", "CHECK", "GRANT",
    "REVOKE", "BACKUP", "EXPORT", "IMPORT", "HA", "LET", "IF", "WHILE", "FOREACH", "BEGIN",
    "COMMIT", "ROLLBACK", "RETURN", "SLEEP", "CONSOLE", "BREAK",
];

fn word(tokens: &[Token], n: usize) -> &str {
    match tokens.get(n) {
        Some(Token::Word(w)) => w,
        _ => "",
    }
}

/// The index of the token that closes the `(` or `{` at `open`, or the end of `tokens`.
fn closing(tokens: &[Token], open: usize) -> usize {
    let (up, down) = match tokens[open] {
        Token::Sign('{') => ('{', '}'),
        _ => ('(', ')'),
    };
    let mut depth = 0usize;
    for (k, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::Sign(c) if *c == up => depth += 1,
            Token::Sign(c) if *c == down => {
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
fn at_top(tokens: &[Token], word: &str) -> bool {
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
        Token::Word(w) => depth == 0 && w == word,
        _ => false,
    })
}

/// The statements inside parentheses (`(INSERT …)`, `(DELETE …)`), each read as what it runs:
/// the worst of them, or a read when there is none. Each is read once, with what it holds.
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

/// The statements of `tokens`, split at each `;` outside braces: the worst of them, or a read
/// when there is none (an empty statement runs nothing).
fn sequence(tokens: &[Token], depth: usize) -> RequestClass {
    let mut class = RequestClass::Read;
    let mut level = 0usize;
    let mut from = 0;
    for (n, token) in tokens.iter().enumerate() {
        match token {
            Token::Sign('{') => level += 1,
            Token::Sign('}') => level = level.saturating_sub(1),
            Token::Sign(';') if level == 0 => {
                if from < n {
                    class = worst(class, classify(&tokens[from..n], depth));
                }
                from = n + 1;
            }
            _ => {}
        }
    }
    if from < tokens.len() {
        class = worst(class, classify(&tokens[from..], depth));
    }
    class
}

/// The statements of every `{ … }` block of `tokens` outside parentheses: the worst of them, or
/// a read when there is none.
fn blocks(tokens: &[Token], depth: usize) -> RequestClass {
    let mut class = RequestClass::Read;
    let mut parens = 0usize;
    let mut k = 0;
    while k < tokens.len() {
        match tokens[k] {
            Token::Sign('(') => parens += 1,
            Token::Sign(')') => parens = parens.saturating_sub(1),
            Token::Sign('{') if parens == 0 => {
                let end = closing(tokens, k);
                class = worst(class, sequence(&tokens[k + 1..end], depth + 1));
                k = end;
            }
            _ => {}
        }
        k += 1;
    }
    class
}

/// Whether the target after `tokens[..at]` is one record or a list of records (`#12:0`,
/// `[#12:0, #12:1]`): a change to it is a change of those records, not of a whole class.
fn record_target(tokens: &[Token], at: usize) -> bool {
    matches!(tokens.get(at), Some(Token::Sign('#' | '[')))
}

/// What the guard makes of the statement in `tokens`.
fn classify(tokens: &[Token], depth: usize) -> RequestClass {
    if depth > MAX_DEPTH {
        return RequestClass::Unknown;
    }
    let first = word(tokens, 0);
    let class = match first {
        "SELECT" | "MATCH" | "TRAVERSE" | "FIND" | "RETURN" => RequestClass::Read,
        // The plan, without running the statement.
        "EXPLAIN" => return RequestClass::Read,
        // Runs the statement, and returns its plan.
        "PROFILE" => return classify(&tokens[1..], depth + 1),
        // They print to the server's log, wait, or leave a loop.
        "SLEEP" | "CONSOLE" | "BREAK" => RequestClass::Read,
        "LET" => {
            let Some(eq) = tokens.iter().position(|t| *t == Token::Sign('=')) else {
                return RequestClass::Unknown;
            };
            let value = &tokens[eq + 1..];
            if STATEMENTS.contains(&word(value, 0)) {
                return classify(value, depth + 1);
            }
            // An expression: what it holds in parentheses.
            RequestClass::Read
        }
        "IF" | "WHILE" | "FOREACH" | "BEGIN" | "COMMIT" | "ROLLBACK" => {
            worst(RequestClass::Read, blocks(tokens, depth))
        }
        "INSERT" | "MOVE" => RequestClass::Write,
        "CREATE" => match word(tokens, 1) {
            "VERTEX" | "EDGE" | "CLASS" | "PROPERTY" | "INDEX" | "SEQUENCE" | "LINK"
            | "CLUSTER" | "BLOB" | "VIEW" | "FUNCTION" | "TRIGGER" => RequestClass::Write,
            // Users, the server's users, security policies, databases.
            _ => RequestClass::Unknown,
        },
        "ALTER" => match word(tokens, 1) {
            "CLASS" | "PROPERTY" | "CLUSTER" | "SEQUENCE" | "DATABASE" | "INDEX" | "VIEW" => {
                RequestClass::Write
            }
            _ => RequestClass::Unknown,
        },
        // They rebuild or check what holds the data.
        "REBUILD" | "OPTIMIZE" | "CHECK" => RequestClass::Write,
        "UPDATE" => {
            let target = if word(tokens, 1) == "EDGE" { 2 } else { 1 };
            if at_top(tokens, "WHERE") || record_target(tokens, target) {
                RequestClass::Write
            } else {
                RequestClass::UpdateAll
            }
        }
        "DELETE" => {
            let target = match word(tokens, 1) {
                "VERTEX" | "EDGE" | "FROM" => 2,
                _ => 1,
            };
            let edges_between =
                word(tokens, 1) == "EDGE" && (at_top(tokens, "FROM") || at_top(tokens, "TO"));
            if at_top(tokens, "WHERE") || record_target(tokens, target) || edges_between {
                RequestClass::Write
            } else {
                RequestClass::DeleteAll
            }
        }
        "TRUNCATE" => match word(tokens, 1) {
            // One record, by its id.
            "RECORD" => RequestClass::Write,
            _ => RequestClass::DeleteAll,
        },
        // `IMPORT DATABASE` replaces what the database holds.
        "DROP" | "IMPORT" => RequestClass::Drop,
        "HA" if word(tokens, 1) == "STATUS" => RequestClass::Read,
        // Users and permissions, files written on the server, the cluster's own commands, and
        // anything else.
        _ => RequestClass::Unknown,
    };
    worst(class, nested(tokens, depth))
}

/// What the guard makes of one OrientDB statement (of several, the worst: the splitter never
/// gives the guard two, but a `;` the guard is given still separates them).
pub fn statement_class(statement: &str) -> RequestClass {
    let tokens = tokens(statement);
    if tokens.iter().all(|t| *t == Token::Sign(';')) {
        return RequestClass::Unknown;
    }
    sequence(&tokens, 0)
}

/// What the core will not send: `BEGIN`, `COMMIT` or `ROLLBACK` on their own. Each statement is
/// a request of its own, so a transaction begun in one would not hold the next: the server
/// would write what the user meant to be able to roll back.
pub fn refuse_statement(statement: &str) -> Option<RequestError> {
    let tokens = tokens(statement);
    let first = word(&tokens, 0);
    if matches!(first, "BEGIN" | "COMMIT" | "ROLLBACK") {
        let position = statement.len() - statement.trim_start().len();
        return Some(RequestError {
            position,
            message: format!(
                "`{first}` is not run here: each OrientDB statement is sent in a request of its own, so a transaction cannot span statements"
            ),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(script: &str) -> Vec<&str> {
        OrientdbDialect
            .split_statements(script)
            .iter()
            .map(|s| s.text(script))
            .collect()
    }

    #[test]
    fn statements_end_at_semicolons_outside_strings_names_comments_and_blocks() {
        let script = "SELECT FROM Person WHERE name = 'x;y\\'z';\n\
                      INSERT INTO Doc CONTENT {\"a;\": [1, {\"b\": 2}]};\n\
                      CREATE CLASS `we;ird` EXTENDS V;\n\
                      /* block; */ SELECT \"say \\\"hi;\\\"\" AS s;\n\
                      IF ($x = 1) { INSERT INTO Num SET n = 1; IF (1 = 1) { SELECT 2; } };\n\
                      SELECT FROM #12:0";
        assert_eq!(
            texts(script),
            [
                "SELECT FROM Person WHERE name = 'x;y\\'z'",
                "INSERT INTO Doc CONTENT {\"a;\": [1, {\"b\": 2}]}",
                "CREATE CLASS `we;ird` EXTENDS V",
                "/* block; */ SELECT \"say \\\"hi;\\\"\" AS s",
                "IF ($x = 1) { INSERT INTO Num SET n = 1; IF (1 = 1) { SELECT 2; } }",
                "SELECT FROM #12:0",
            ]
        );
        assert!(texts(";; /* only */ ;").is_empty());
    }

    /// The server refuses `--`, `//` and `#` as comments: they are code here too, and a `;` after
    /// them ends the statement.
    #[test]
    fn only_block_comments_are_comments_and_they_do_not_nest() {
        assert_eq!(
            texts("SELECT 1 -- a; SELECT 2 // b; SELECT 3 # c"),
            ["SELECT 1 -- a", "SELECT 2 // b", "SELECT 3 # c"]
        );
        // The first `*/` ends the comment, so the `;` after it ends the statement.
        assert_eq!(
            texts("SELECT /* a /* b */ 1; */ 2"),
            ["SELECT /* a /* b */ 1", "*/ 2"]
        );
    }

    #[test]
    fn a_backtick_after_a_backslash_ends_a_name_only_when_nothing_later_can() {
        let d = OrientdbDialect;
        // As the server reads them: `a\` alone; `a\` from Num where n = ` as one name.
        assert_eq!(
            texts("SELECT 1 AS `a\\`; SELECT 2"),
            ["SELECT 1 AS `a\\`", "SELECT 2"]
        );
        assert_eq!(
            texts("SELECT 1 AS `a\\` FROM Num; WHERE n = `; SELECT 2"),
            ["SELECT 1 AS `a\\` FROM Num; WHERE n = `", "SELECT 2"]
        );
        assert_eq!(texts("SELECT FROM `we\\`ird`; SELECT 2").len(), 2);
        // A name that never closes runs to the end.
        assert_eq!(texts("SELECT `open; SELECT 2"), ["SELECT `open; SELECT 2"]);
        assert_eq!(
            d.code_ranges("`a\\`b`"),
            Vec::<std::ops::Range<usize>>::new()
        );
    }

    #[test]
    fn a_closing_brace_with_no_opening_one_closes_nothing() {
        assert_eq!(
            texts("SELECT '}' }; SELECT 2"),
            ["SELECT '}' }", "SELECT 2"]
        );
        assert_eq!(
            texts("IF (1 = 1) { SELECT 1; SELECT 2"),
            ["IF (1 = 1) { SELECT 1; SELECT 2"]
        );
    }

    #[test]
    fn the_guard_reads_what_each_statement_runs() {
        let class = statement_class;
        for read in [
            "SELECT FROM Person",
            "select expand(out('Knows')) from Person where name = 'Ada'",
            "MATCH {class: Person, as: p} RETURN p.name",
            "TRAVERSE out() FROM #12:0",
            "EXPLAIN SELECT FROM Person",
            "EXPLAIN DELETE FROM Person",
            "PROFILE SELECT 1",
            "FIND REFERENCES #12:0",
            "SLEEP 10",
            "CONSOLE.log 'hi'",
            "LET $a = SELECT 1",
            "IF (1 = 1) { SELECT 1; RETURN $a; }",
            "HA STATUS -all",
            "SELECT 'DROP CLASS x', `DELETE` FROM Person /* DROP */",
        ] {
            assert_eq!(class(read), RequestClass::Read, "{read}");
        }
        for write in [
            "INSERT INTO Person SET name = 'Bob'",
            "CREATE VERTEX Person SET name = 'Bob'",
            "CREATE EDGE Knows FROM #12:0 TO #12:1",
            "CREATE CLASS Person EXTENDS V",
            "CREATE PROPERTY Person.name STRING",
            "CREATE INDEX Person.name UNIQUE",
            "ALTER CLASS Person SUPERCLASS +Named",
            "MOVE VERTEX #12:0 TO CLASS:Other",
            "UPDATE Person SET age = 1 WHERE name = 'Ada'",
            "UPDATE #12:0 SET age = 1",
            "UPDATE [#12:0, #12:1] SET age = 1",
            "UPDATE EDGE Knows SET since = 1 WHERE since = 0",
            "DELETE FROM Person WHERE name = 'Ada'",
            "DELETE VERTEX #12:0",
            "DELETE VERTEX Person WHERE name = 'Ada'",
            "DELETE EDGE FROM #12:0 TO #12:1",
            "DELETE EDGE Knows WHERE since < 2000",
            "TRUNCATE RECORD #12:0",
            "REBUILD INDEX *",
            "LET $a = INSERT INTO Num SET n = 1",
            "IF (1 = 1) { INSERT INTO Num SET n = 1; }",
            "INSERT INTO Num SET n = (SELECT 1)",
        ] {
            assert_eq!(class(write), RequestClass::Write, "{write}");
        }
        for update_all in [
            "UPDATE Person SET age = 1",
            "UPDATE Person SET age = (SELECT 1 FROM Num WHERE n = 1)",
            "UPDATE EDGE Knows SET since = 1",
        ] {
            assert_eq!(class(update_all), RequestClass::UpdateAll, "{update_all}");
        }
        for delete_all in [
            "DELETE FROM Person",
            "DELETE VERTEX Person",
            "DELETE EDGE Knows",
            // A comment's `WHERE` is not the statement's. (`-- WHERE` is code: the server reads
            // the words after `--` and refuses them.)
            "DELETE FROM Person /* WHERE x */",
            "TRUNCATE CLASS Person UNSAFE",
            "TRUNCATE CLUSTER person",
            "LET $gone = DELETE VERTEX Person",
            "IF (1 = 1) { SELECT 1; DELETE FROM Num; }",
            "WHILE ($i < 3) { IF ($i = 2) { DELETE FROM Num; } }",
            "PROFILE DELETE FROM Num",
            "SELECT $a LET $a = (DELETE FROM Num)",
        ] {
            assert_eq!(class(delete_all), RequestClass::DeleteAll, "{delete_all}");
        }
        for drop in [
            "DROP CLASS Person UNSAFE",
            "drop property Person.name",
            "DROP INDEX Person.name",
            "IMPORT DATABASE /tmp/db.json.gz",
            "FOREACH ($c IN ['A']) { DROP CLASS A; }",
            "BEGIN; DROP CLASS A",
            "COMMIT RETRY 3 ELSE { DROP CLASS A; }",
            "SELECT (DROP CLASS A)",
        ] {
            assert_eq!(class(drop), RequestClass::Drop, "{drop}");
        }
        for unknown in [
            "CREATE USER u IDENTIFIED BY p ROLE admin",
            "CREATE SYSTEM USER u IDENTIFIED BY p ROLE root",
            "GRANT UPDATE ON database.class.Person TO writer",
            "REVOKE ALL ON database TO reader",
            "ALTER SECURITY POLICY p SET READ = (true)",
            "BACKUP DATABASE /tmp/x.zip",
            "EXPORT DATABASE /tmp/x.json",
            "HA SYNC DATABASE",
            "NOSUCH thing",
            "'just a string'",
            "LET $a",
            "",
            "/* only */",
        ] {
            assert_eq!(class(unknown), RequestClass::Unknown, "{unknown:?}");
        }
    }

    #[test]
    fn blocks_and_parentheses_deeper_than_the_guard_reads_are_unknown() {
        let deep = format!(
            "{}SELECT 1{}",
            "IF (1 = 1) { ".repeat(MAX_DEPTH + 2),
            " }".repeat(MAX_DEPTH + 2)
        );
        assert_eq!(statement_class(&deep), RequestClass::Unknown);
        let fine = format!("{}SELECT 1{}", "IF (1 = 1) { ".repeat(4), " }".repeat(4));
        assert_eq!(statement_class(&fine), RequestClass::Read);
    }

    #[test]
    fn a_transaction_on_its_own_is_refused_before_it_is_sent() {
        for statement in [" begin", "COMMIT", "rollback", "COMMIT RETRY 3"] {
            let refused = refuse_statement(statement).unwrap();
            assert!(
                refused
                    .message
                    .contains("a transaction cannot span statements"),
                "{}",
                refused.message
            );
        }
        assert_eq!(refuse_statement(" begin").unwrap().position, 1);
        for sent in [
            "SELECT FROM Beginners",
            "IF (1 = 1) { BEGIN; INSERT INTO Num SET n = 1; COMMIT; }",
            "/* begin */ SELECT 1",
        ] {
            assert!(refuse_statement(sent).is_none(), "{sent}");
        }
    }

    #[test]
    fn names_are_in_backticks() {
        let d = OrientdbDialect;
        assert_eq!(d.quote_identifier("Person"), "`Person`");
        assert_eq!(d.quote_identifier("a`b"), "`a\\`b`");
        assert_eq!(browse_statement("Person"), "SELECT FROM `Person` LIMIT 200");
        // The quoted name reads back as one name.
        let quoted = d.quote_identifier("we`ird");
        assert_eq!(
            opening(&quoted, 0),
            Some((RegionKind::QuotedName, quoted.len()))
        );
        assert!(!d.is_sql());
        assert!(!d.reads_requests());
    }
}
