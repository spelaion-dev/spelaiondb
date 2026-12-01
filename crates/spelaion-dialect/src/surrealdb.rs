//! SurrealQL, as the core reads it (ADR-056): a language shaped like SQL whose statements are
//! sent as they are written to the server's HTTP API, but which `sqlparser` does not read
//! (records named `person:tobie`, graph edges `->knows->`, `LET`, `DEFINE`, blocks, regular
//! expressions). Its splitter, quoting and guard lists are its own, here.
//!
//! Every rule below was checked against SurrealDB 4.0's server (`POST /sql`):
//! - Strings are `'…'` and `"…"`, also after a prefix (`d'…'`, `u'…'`, `r'…'`, `s'…'`, `b"…"`,
//!   `f"…"`); a backslash escapes the next character, and a quote is never doubled.
//! - Names are quoted in backticks or in `⟨…⟩`; a backslash escapes the next character.
//! - Comments are `/* … */` (they do not nest), and `--`, `//` and `#` to the end of the line.
//! - A regular expression is `/…/`, a backslash escaping the next character; it may span lines.
//!   Whether a `/` starts one or divides is the server's parser's choice: where no value can end
//!   before it (a statement's start, `(`, `,`, `=`, an operator), it starts one, and the scanner
//!   reads it as a literal; after a value (a number, a `$parameter`, a string, `)`, `]`, `}`) it
//!   divides. After a word it depends on the word: `value / 2` is a regular expression to the
//!   server (`VALUE` is a keyword), `in / 2` a division. The scanner reads a `/` after a word as a
//!   division, and [`refuse_statement`] refuses a statement where a `/` after one of SurrealQL's
//!   keywords ([`KEYWORDS`]) would hide a quote, a comment, a `;` or a bracket if it were a
//!   regular expression: the two readings could then disagree on what runs.
//! - Statements end at a `;` outside strings, names, comments, regular expressions and
//!   `{ … }`: a block (`IF … { …; …; }`, `FOR … { … }`, `{ LET $x = 1; $x }`) is one statement.
//! - **A transaction is one statement**: from a statement that starts with `BEGIN` to the `;`
//!   after the next one that starts with `COMMIT` or `CANCEL` (or the end of the script). The
//!   server runs a request's statements in order and a transaction inside one, and nothing
//!   lasts past a request, so the whole transaction is sent in one. One never committed is not
//!   run (the server answers "Missing COMMIT statement").
//! - The server parses a whole request before it runs any of it: a request it cannot read runs
//!   nothing.
//! - The guard reads each statement's words ([`statement_class`]): `SELECT`, `RETURN`, `INFO`,
//!   `SHOW`, `LIVE` read; `CREATE`, `INSERT`, `RELATE`, `DEFINE`, `ALTER`, `REBUILD`, `KILL` and
//!   an `UPDATE`, `UPSERT` or `DELETE` with a `WHERE` (or of records named by their ids) write;
//!   an `UPDATE` or `UPSERT` of a whole table changes every record, a `DELETE` of one deletes
//!   them; `REMOVE` drops. Users and access methods, `OPTION`, a custom function (`fn::…`), an
//!   HTTP call (`http::…`), an API's (`api::…`) and anything else are unknown, never a read.
//!   `LET`, blocks, the statements inside parentheses and every statement of a transaction are
//!   read as what they run.
//! - `USE` on its own is refused ([`refuse_statement`]): it would last one request, and the
//!   next statement would run where the session is. The database picker moves a session. So are
//!   `COMMIT` and `CANCEL` on their own: no transaction is open.

use spelaion_driver_api::{Dialect, RequestClass, RequestError, StatementSpan};

use crate::scanner::{self, Region, RegionKind};

/// SurrealQL.
#[derive(Debug, Clone, Copy, Default)]
pub struct SurrealdbDialect;

impl Dialect for SurrealdbDialect {
    fn name(&self) -> &'static str {
        "surrealdb"
    }

    fn split_statements(&self, script: &str) -> Vec<StatementSpan> {
        scanner::statements(SurrealScanner::new(script))
    }

    /// A name in backticks, `\` and `` ` `` in it escaped with a backslash.
    fn quote_identifier(&self, ident: &str) -> String {
        format!("`{}`", ident.replace('\\', "\\\\").replace('`', "\\`"))
    }

    fn code_ranges(&self, script: &str) -> Vec<std::ops::Range<usize>> {
        scanner::code_ranges(SurrealScanner::new(script))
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

/// How many records opening a table shows: never the whole of it.
pub const BROWSE_LIMIT: u32 = 200;

/// The statement that shows a table's first records.
pub fn browse_statement(table: &str) -> String {
    format!(
        "SELECT * FROM {} LIMIT {BROWSE_LIMIT}",
        SurrealdbDialect.quote_identifier(table)
    )
}

/// SurrealQL's keywords, upper case: the reserved ones, the operators written as words and the
/// clauses an expression may follow. A `/` after one of them may start a regular expression
/// (see the module's comment). The list errs on the side of more words: a keyword missing here
/// is a `/` the scanner always reads as a division.
pub const KEYWORDS: &[&str] = &[
    // Reserved: never an identifier.
    "ALTER",
    "BEGIN",
    "BREAK",
    "CANCEL",
    "COMMIT",
    "CONTINUE",
    "CREATE",
    "DEFINE",
    "DELETE",
    "FOR",
    "IF",
    "INFO",
    "INSERT",
    "KILL",
    "LIVE",
    "OPTION",
    "REBUILD",
    "RETURN",
    "RELATE",
    "REMOVE",
    "SELECT",
    "LET",
    "SHOW",
    "SLEEP",
    "THROW",
    "UPDATE",
    "UPSERT",
    "USE",
    "DIFF",
    "RAND",
    "NONE",
    "NULL",
    "AFTER",
    "BEFORE",
    "VALUE",
    "BY",
    "ALL",
    "TRUE",
    "FALSE",
    "WHERE",
    "TABLE",
    "TB",
    "SEQUENCE",
    "FUNCTION",
    // Operators written as words.
    "AND",
    "OR",
    "IS",
    "NOT",
    "IN",
    "INSIDE",
    "OUTSIDE",
    "INTERSECTS",
    "CONTAINS",
    "CONTAINSALL",
    "CONTAINSANY",
    "CONTAINSNONE",
    "CONTAINSNOT",
    "ALLINSIDE",
    "ANYINSIDE",
    "NONEINSIDE",
    "NOTINSIDE",
    "MATCHES",
    "KNN",
    // Clauses an expression follows.
    "THEN",
    "ELSE",
    "END",
    "WHEN",
    "LIMIT",
    "START",
    "SET",
    "UNSET",
    "CONTENT",
    "MERGE",
    "PATCH",
    "REPLACE",
    "DEFAULT",
    "ASSERT",
    "FROM",
    "ONLY",
    "INTO",
    "VALUES",
    "SPLIT",
    "GROUP",
    "ORDER",
    "OMIT",
    "FETCH",
    "TIMEOUT",
    "WITH",
    "AS",
    "AT",
    "ON",
    "TO",
    "COMMENT",
    "PERMISSIONS",
    "FULL",
    "VERSION",
    "EXPLAIN",
    "PARALLEL",
    "TEMPFILES",
    "DURATION",
    "ACCESS",
    "GRANT",
    "REVOKE",
    "PURGE",
    "COMPUTED",
    "READONLY",
    "TYPE",
    "FLEXIBLE",
];

// ------------------------------------------------------------------------------ splitting

/// The last significant thing the scanner passed in the code, which decides what a `/` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Before {
    /// Nothing yet in the statement, or a sign after which no value has ended (`(`, `,`, `=`,
    /// `+`, `->`…): a `/` starts a regular expression.
    Expecting,
    /// A value: a number, a `$parameter`, a string, a name, a regular expression, `)`, `]` or
    /// `}`: a `/` divides.
    Value,
    /// A word: a `/` divides after an identifier, and may do either after a keyword
    /// ([`KEYWORDS`]).
    Word,
}

/// Whether `word` is one of [`KEYWORDS`], in any case.
fn is_keyword(word: &str) -> bool {
    KEYWORDS.iter().any(|k| k.eq_ignore_ascii_case(word))
}

/// The string, quoted name, comment or regular expression that starts at byte `i`, with the
/// byte after it; `None` when none starts there. `regex`: whether a `/` here starts a regular
/// expression (the caller knows what came before). The scanner's one reading of them.
fn opening(script: &str, i: usize, regex: bool) -> Option<(RegionKind, usize)> {
    let b = script.as_bytes();
    let escaped_to = |from: usize, end: &[u8]| -> usize {
        let mut j = from;
        while j < b.len() {
            if b[j] == b'\\' {
                j += 2;
            } else if b[j..].starts_with(end) {
                return j + end.len();
            } else {
                j += 1;
            }
        }
        b.len()
    };
    match *b.get(i)? {
        quote @ (b'\'' | b'"') => Some((RegionKind::String, escaped_to(i + 1, &[quote]))),
        b'`' => Some((RegionKind::QuotedName, escaped_to(i + 1, b"`"))),
        _ if script[i..].starts_with('⟨') => Some((
            RegionKind::QuotedName,
            escaped_to(i + '⟨'.len_utf8(), "⟩".as_bytes()),
        )),
        b'/' if b.get(i + 1) == Some(&b'*') => Some((
            RegionKind::Comment,
            script[i + 2..]
                .find("*/")
                .map_or(b.len(), |end| i + 2 + end + 2),
        )),
        b'/' if b.get(i + 1) == Some(&b'/') => Some((RegionKind::Comment, line_end(b, i))),
        b'-' if b.get(i + 1) == Some(&b'-') => Some((RegionKind::Comment, line_end(b, i))),
        b'#' => Some((RegionKind::Comment, line_end(b, i))),
        b'/' if regex => Some((RegionKind::String, escaped_to(i + 1, b"/"))),
        _ => None,
    }
}

/// The byte after the line comment that starts at `i`, its newline included.
fn line_end(b: &[u8], i: usize) -> usize {
    b[i..]
        .iter()
        .position(|&c| c == b'\n')
        .map_or(b.len(), |n| i + n + 1)
}

/// The character at byte `i` (a character boundary), its width, and whether it continues a
/// word: letters, digits, `_`, `$`, and any character outside ASCII that is not white space
/// or `⟩` (a letter of another script).
fn char_at(script: &str, i: usize) -> (usize, bool) {
    let c = script.as_bytes()[i];
    if c < 0x80 {
        return (1, c.is_ascii_alphanumeric() || c == b'_' || c == b'$');
    }
    match script[i..].chars().next() {
        Some(ch) => (ch.len_utf8(), !ch.is_whitespace() && ch != '⟩'),
        None => (1, false),
    }
}

/// SurrealQL's lexical scanner (ADR-065): the script as regions. Strings, names, comments and
/// regular expressions are read by [`opening`]; a statement ends at a `;` outside them and
/// outside every `{ … }` of its code, unless it is a transaction not yet committed. A `}` with
/// no `{` before it is code that closes nothing. The splitter, `code_ranges` and the guard's
/// words all read it.
struct SurrealScanner<'a> {
    script: &'a str,
    /// Where the next region starts.
    i: usize,
    /// Where the current statement starts.
    start: usize,
    /// Whether the current statement holds anything but white space and comments.
    has_code: bool,
    /// How many `{` of the current statement's code are open.
    braces: usize,
    /// What came last in the code, for a `/`.
    before: Before,
    /// Where the word being read started, if one is.
    word: Option<usize>,
    /// The last word read, when `before` is [`Before::Word`].
    last_word: std::ops::Range<usize>,
    /// Whether the next word starts a statement of the script (or of the transaction).
    first_word: bool,
    /// The statement is a transaction: it started with `BEGIN`.
    transaction: bool,
    /// The transaction's `COMMIT` or `CANCEL` has started: its `;` ends the statement.
    closing: bool,
    /// Where a `/` came right after a keyword ([`refuse_statement`] looks at each).
    after_keyword: Vec<usize>,
    /// The end of the script was reached.
    ended: bool,
}

impl<'a> SurrealScanner<'a> {
    fn new(script: &'a str) -> Self {
        Self {
            script,
            i: 0,
            start: 0,
            has_code: false,
            braces: 0,
            before: Before::Expecting,
            word: None,
            last_word: 0..0,
            first_word: true,
            transaction: false,
            closing: false,
            after_keyword: Vec::new(),
            ended: false,
        }
    }

    /// Ends the word being read, if one is, at `end`.
    fn end_word(&mut self, end: usize) {
        let Some(start) = self.word.take() else {
            return;
        };
        let text = &self.script[start..end];
        let first = text.as_bytes()[0];
        if first.is_ascii_digit() || first == b'$' {
            self.before = Before::Value;
        } else {
            self.before = Before::Word;
            self.last_word = start..end;
        }
        if std::mem::take(&mut self.first_word) && self.braces == 0 {
            if !self.transaction && text.eq_ignore_ascii_case("BEGIN") {
                self.transaction = true;
            } else if self.transaction
                && (text.eq_ignore_ascii_case("COMMIT") || text.eq_ignore_ascii_case("CANCEL"))
            {
                self.closing = true;
            }
        }
    }

    /// The statement that ends at `end`, if it held code.
    fn statement(&mut self, end: usize) -> Option<StatementSpan> {
        let has_code = std::mem::take(&mut self.has_code);
        self.braces = 0;
        self.before = Before::Expecting;
        self.first_word = true;
        self.transaction = false;
        self.closing = false;
        crate::trimmed(self.script, self.start, end).filter(|_| has_code)
    }
}

impl Iterator for SurrealScanner<'_> {
    type Item = Region;

    fn next(&mut self) -> Option<Region> {
        let script = self.script;
        let b = script.as_bytes();
        let len = b.len();
        let code = self.i;
        while self.i < len {
            let i = self.i;
            let regex = matches!(self.before, Before::Expecting) && self.word.is_none();
            if let Some((kind, end)) = opening(script, i, regex) {
                if code < i {
                    self.end_word(i);
                    return Some(Region {
                        kind: RegionKind::Code,
                        range: code..i,
                    });
                }
                if kind != RegionKind::Comment {
                    self.has_code = true;
                    self.before = Before::Value;
                    self.first_word = false;
                }
                self.i = end.max(i + 1);
                return Some(Region {
                    kind,
                    range: i..self.i,
                });
            }
            let c = b[i];
            let (width, in_word) = char_at(script, i);
            if in_word {
                if self.word.is_none() {
                    self.word = Some(i);
                }
                self.has_code = true;
                self.i += width;
                continue;
            }
            self.end_word(i);
            let white = crate::is_white_space_at(script, i);
            match c {
                b';' if self.braces == 0 => {
                    if self.transaction && !self.closing {
                        // Inside a transaction: the next statement is the transaction's.
                        self.before = Before::Expecting;
                        self.first_word = true;
                    } else {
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
                }
                b'{' => {
                    self.braces += 1;
                    self.before = Before::Expecting;
                }
                b'}' => {
                    self.braces = self.braces.saturating_sub(1);
                    self.before = Before::Value;
                }
                b')' | b']' => self.before = Before::Value,
                b'/' => {
                    // Not a regular expression here (`opening` said so): a division.
                    if self.before == Before::Word && is_keyword(&script[self.last_word.clone()]) {
                        self.after_keyword.push(i);
                    }
                    self.before = Before::Expecting;
                }
                _ if white => {}
                _ => self.before = Before::Expecting,
            }
            if !white {
                self.has_code = true;
                if c != b';' {
                    self.first_word = false;
                }
            }
            self.i += width;
        }
        if code < len {
            self.end_word(len);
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
    /// A string, a quoted name or a regular expression: never a word of the statement.
    Quoted,
}

/// The tokens of `text`'s code, in order: what the scanner reads as code, with strings, names
/// and regular expressions as [`Token::Quoted`] and comments left out.
fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    for region in SurrealScanner::new(text) {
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
/// `(`, after `=` of a `LET`, and inside a block.
const STATEMENTS: &[&str] = &[
    "SELECT", "RETURN", "INFO", "SHOW", "LIVE", "SLEEP", "CREATE", "INSERT", "UPSERT", "UPDATE",
    "DELETE", "RELATE", "DEFINE", "REMOVE", "ALTER", "REBUILD", "KILL", "LET", "IF", "FOR",
    "BEGIN", "COMMIT", "CANCEL", "USE", "THROW", "BREAK", "CONTINUE", "OPTION", "ACCESS",
];

fn word(tokens: &[Token], n: usize) -> &str {
    match tokens.get(n) {
        Some(Token::Word(w)) => w,
        _ => "",
    }
}

/// The index of the token that closes the `(`, `[` or `{` at `open`, or the end of `tokens`.
fn closing(tokens: &[Token], open: usize) -> usize {
    let (up, down) = match tokens[open] {
        Token::Sign('{') => ('{', '}'),
        Token::Sign('[') => ('[', ']'),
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

/// Whether `word` appears in `tokens` outside every parenthesis, bracket and brace.
fn at_top(tokens: &[Token], word: &str) -> bool {
    let mut depth = 0usize;
    tokens.iter().any(|token| match token {
        Token::Sign('(' | '[' | '{') => {
            depth += 1;
            false
        }
        Token::Sign(')' | ']' | '}') => {
            depth = depth.saturating_sub(1);
            false
        }
        Token::Word(w) => depth == 0 && w == word,
        _ => false,
    })
}

/// Whether the braces at `open` hold an object (`{}`, `{ key: … }`) rather than a block.
fn is_object(tokens: &[Token], open: usize) -> bool {
    match tokens.get(open + 1) {
        Some(Token::Sign('}')) => true,
        Some(Token::Word(_) | Token::Quoted) => tokens.get(open + 2) == Some(&Token::Sign(':')),
        _ => false,
    }
}

/// What the code of `tokens` runs besides its first statement: every statement inside
/// parentheses (`(DELETE …)`), every block (`{ DELETE …; 1 }`, each of its statements), and
/// every call that may write or reach outside (`fn::…`, `http::…`, `api::…`): the worst of
/// them, or a read when there is none.
fn nested(tokens: &[Token], depth: usize) -> RequestClass {
    if depth > MAX_DEPTH {
        return RequestClass::Unknown;
    }
    let mut class = RequestClass::Read;
    let mut k = 0;
    while k < tokens.len() {
        match &tokens[k] {
            Token::Sign('(') => {
                if let Some(Token::Word(w)) = tokens.get(k + 1)
                    && STATEMENTS.contains(&w.as_str())
                {
                    let end = closing(tokens, k);
                    class = worst(class, classify(&tokens[k + 1..end], depth + 1));
                    k = end;
                }
            }
            Token::Sign('{') if !is_object(tokens, k) => {
                let end = closing(tokens, k);
                class = worst(class, block(&tokens[k + 1..end], depth + 1));
                k = end;
            }
            Token::Word(w)
                if matches!(w.as_str(), "FN" | "HTTP" | "API")
                    && tokens.get(k + 1) == Some(&Token::Sign(':'))
                    && tokens.get(k + 2) == Some(&Token::Sign(':')) =>
            {
                class = worst(class, RequestClass::Unknown);
            }
            _ => {}
        }
        k += 1;
    }
    class
}

/// The statements of `tokens`, split at each `;` outside brackets: the worst of them, or a read
/// when there is none (an empty statement runs nothing). `inner`: inside a block, where a
/// statement may be an expression (`$x + 1`), read as what it holds.
fn sequence(tokens: &[Token], depth: usize, inner: bool) -> RequestClass {
    let mut class = RequestClass::Read;
    let mut level = 0usize;
    let mut from = 0;
    let one = |part: &[Token], class: &mut RequestClass| {
        if part.is_empty() {
            return;
        }
        let this = if inner && !STATEMENTS.contains(&word(part, 0)) {
            nested(part, depth)
        } else {
            classify(part, depth)
        };
        *class = worst(*class, this);
    };
    for (n, token) in tokens.iter().enumerate() {
        match token {
            Token::Sign('{' | '(' | '[') => level += 1,
            Token::Sign('}' | ')' | ']') => level = level.saturating_sub(1),
            Token::Sign(';') if level == 0 => {
                one(&tokens[from..n], &mut class);
                from = n + 1;
            }
            _ => {}
        }
    }
    one(&tokens[from..], &mut class);
    class
}

/// A block's statements.
fn block(tokens: &[Token], depth: usize) -> RequestClass {
    if depth > MAX_DEPTH {
        return RequestClass::Unknown;
    }
    sequence(tokens, depth, true)
}

/// The words that end the targets of an `UPDATE`, `UPSERT` or `DELETE`.
const AFTER_TARGETS: &[&str] = &[
    "SET", "UNSET", "MERGE", "CONTENT", "PATCH", "REPLACE", "WHERE", "RETURN", "TIMEOUT",
    "PARALLEL", "EXPLAIN", "WITH",
];

/// Whether every target from `tokens[at]` names records rather than a whole table: a record id
/// (`person:tobie`, `person:⟨x⟩`, `person:1..5`, `person:tobie->knows`) or a list
/// (`[person:a, …]`). A table, a `$parameter` or a subquery may be a whole table.
fn record_targets(tokens: &[Token], at: usize) -> bool {
    let mut k = if word(tokens, at) == "ONLY" {
        at + 1
    } else {
        at
    };
    loop {
        let record = match tokens.get(k) {
            Some(Token::Sign('[')) => true,
            Some(Token::Word(w)) if !w.starts_with('$') => {
                tokens.get(k + 1) == Some(&Token::Sign(':'))
                    && tokens.get(k + 2) != Some(&Token::Sign(':'))
            }
            _ => false,
        };
        if !record {
            return false;
        }
        // To the next target, past this one's brackets.
        let mut depth = 0usize;
        loop {
            match tokens.get(k) {
                None => return true,
                Some(Token::Sign('(' | '[' | '{')) => depth += 1,
                Some(Token::Sign(')' | ']' | '}')) => depth = depth.saturating_sub(1),
                Some(Token::Sign(',')) if depth == 0 => {
                    k += 1;
                    break;
                }
                Some(Token::Word(w)) if depth == 0 && AFTER_TARGETS.contains(&w.as_str()) => {
                    return true;
                }
                _ => {}
            }
            k += 1;
        }
    }
}

/// What the guard makes of the statement in `tokens`.
fn classify(tokens: &[Token], depth: usize) -> RequestClass {
    if depth > MAX_DEPTH {
        return RequestClass::Unknown;
    }
    let first = word(tokens, 0);
    let class = match first {
        "SELECT" | "RETURN" | "INFO" | "SHOW" | "LIVE" => RequestClass::Read,
        // They wait, raise an error, leave or go on in a loop, or open and close a
        // transaction: what a transaction runs is read statement by statement.
        "SLEEP" | "THROW" | "BREAK" | "CONTINUE" | "BEGIN" | "COMMIT" | "CANCEL" => {
            RequestClass::Read
        }
        // Inside a transaction, where it holds; on its own it is refused.
        "USE" => RequestClass::Read,
        "LET" => {
            let Some(eq) = tokens.iter().position(|t| *t == Token::Sign('=')) else {
                return RequestClass::Unknown;
            };
            let value = &tokens[eq + 1..];
            if STATEMENTS.contains(&word(value, 0)) {
                return classify(value, depth + 1);
            }
            // An expression: what it holds.
            RequestClass::Read
        }
        "IF" | "FOR" => RequestClass::Read,
        "CREATE" | "INSERT" | "RELATE" | "REBUILD" | "KILL" => RequestClass::Write,
        "DEFINE" | "ALTER" => match word(tokens, 1) {
            // Who may log in, and how.
            "USER" | "ACCESS" | "SCOPE" | "TOKEN" => RequestClass::Unknown,
            _ => RequestClass::Write,
        },
        "UPDATE" | "UPSERT" => {
            if at_top(tokens, "WHERE") || record_targets(tokens, 1) {
                RequestClass::Write
            } else {
                RequestClass::UpdateAll
            }
        }
        "DELETE" => {
            let target = if word(tokens, 1) == "FROM" { 2 } else { 1 };
            if at_top(tokens, "WHERE") || record_targets(tokens, target) {
                RequestClass::Write
            } else {
                RequestClass::DeleteAll
            }
        }
        "REMOVE" => RequestClass::Drop,
        // Access grants, session options, and anything else.
        _ => RequestClass::Unknown,
    };
    worst(class, nested(tokens, depth))
}

/// What the guard makes of one SurrealQL statement: a transaction's worst statement, and of
/// several (the splitter gives one, but a `;` the guard is given still separates them) the
/// worst.
pub fn statement_class(statement: &str) -> RequestClass {
    let tokens = tokens(statement);
    if tokens.iter().all(|t| *t == Token::Sign(';')) {
        return RequestClass::Unknown;
    }
    sequence(&tokens, 0, false)
}

/// What the core will not send:
/// - `USE` on its own: it would last one request (the database picker moves a session);
/// - `COMMIT` or `CANCEL` on their own: no transaction is open;
/// - a statement where a `/` after a keyword would hide code if the server read it as a
///   regular expression (see the module's comment).
pub fn refuse_statement(statement: &str) -> Option<RequestError> {
    let lead = statement.len() - statement.trim_start().len();
    let tokens = tokens(statement);
    let refused = |message: String| {
        Some(RequestError {
            position: lead,
            message,
        })
    };
    match word(&tokens, 0) {
        "USE" => {
            return refused(
                "`USE` is not run here: each SurrealDB request names its namespace and database, so it would last one statement. Pick another namespace and database in the database picker".into(),
            );
        }
        first @ ("COMMIT" | "CANCEL") => {
            return refused(format!(
                "`{first}` has no transaction to end: a SurrealDB transaction runs whole, from BEGIN to COMMIT, in one request"
            ));
        }
        _ => {}
    }
    let mut scanner = SurrealScanner::new(statement);
    for _ in scanner.by_ref() {}
    for &at in &scanner.after_keyword {
        if hides_code(statement, at) {
            return Some(RequestError {
                position: at,
                message: "SpelaionDB cannot tell whether this `/` after a keyword starts a regular expression or divides, and the two would run different things: put what it divides in parentheses, `(value) / 2`, or the regular expression after `=` or in parentheses".into(),
            });
        }
    }
    None
}

/// Whether the `/` at byte `at`, read as the start of a regular expression, would cover what
/// the scanner reads otherwise: a quote, a name's quotes, a comment, a `;` or a bracket between
/// it and the `/` that would end it, or a comment that would start at that end. A `/` with no
/// end after it would be a regular expression the server cannot read: nothing would run.
fn hides_code(statement: &str, at: usize) -> bool {
    let b = statement.as_bytes();
    let mut j = at + 1;
    let end = loop {
        match b.get(j) {
            None => return false,
            Some(b'\\') => j += 2,
            Some(b'/') => break j,
            Some(_) => j += 1,
        }
    };
    let covered = &statement.as_bytes()[at..(end + 2).min(b.len())];
    covered.iter().any(|c| b"'\"`#;{}()[]".contains(c))
        || covered
            .windows(2)
            .any(|w| w == b"--" || w == b"//" || w == b"/*")
        || statement[at..(end + 1).min(statement.len())].contains(['⟨', '⟩'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(script: &str) -> Vec<&str> {
        SurrealdbDialect
            .split_statements(script)
            .iter()
            .map(|s| s.text(script))
            .collect()
    }

    #[test]
    fn statements_end_at_semicolons_outside_strings_names_comments_and_blocks() {
        let script = "SELECT * FROM person WHERE name = 'x;y\\'z';\n\
                      CREATE person CONTENT { a: \"b;\", n: [1, { m: 2 }] };\n\
                      SELECT * FROM `we;ird`, ⟨an;other⟩;\n\
                      /* block; */ RETURN \"say \\\"hi;\\\"\";\n\
                      IF $x { CREATE n SET i = 1; IF true { RETURN 2; } };\n\
                      FOR $i IN [1, 2] { CREATE n SET i = $i; };\n\
                      RETURN d'2020-01-01;' + r'p:q;'";
        assert_eq!(
            texts(script),
            [
                "SELECT * FROM person WHERE name = 'x;y\\'z'",
                "CREATE person CONTENT { a: \"b;\", n: [1, { m: 2 }] }",
                "SELECT * FROM `we;ird`, ⟨an;other⟩",
                "/* block; */ RETURN \"say \\\"hi;\\\"\"",
                "IF $x { CREATE n SET i = 1; IF true { RETURN 2; } }",
                "FOR $i IN [1, 2] { CREATE n SET i = $i; }",
                "RETURN d'2020-01-01;' + r'p:q;'",
            ]
        );
        assert!(texts(";; /* only */ ; -- x\n # y\n // z").is_empty());
    }

    #[test]
    fn line_comments_are_dashes_hashes_and_slashes_and_block_comments_do_not_nest() {
        assert_eq!(
            texts("RETURN 1 -- a; b\n; RETURN 2 # c; d\n; RETURN 3 // e; f\n; RETURN 4"),
            [
                "RETURN 1 -- a; b",
                "RETURN 2 # c; d",
                "RETURN 3 // e; f",
                "RETURN 4"
            ]
        );
        assert_eq!(
            texts("RETURN /* a /* b */ 1; */ 2"),
            ["RETURN /* a /* b */ 1", "*/ 2"]
        );
    }

    #[test]
    fn a_slash_where_no_value_ended_starts_a_regular_expression() {
        assert_eq!(
            texts("RETURN 'a;b' = /a;b/; RETURN [/x;/, (/y;/)]; SELECT * FROM t WHERE a = /'/"),
            [
                "RETURN 'a;b' = /a;b/",
                "RETURN [/x;/, (/y;/)]",
                "SELECT * FROM t WHERE a = /'/"
            ]
        );
        // An escaped slash does not end it, and it may span lines.
        assert_eq!(texts("RETURN /a\\/;\nb/; RETURN 2").len(), 2);
        // After a value, a slash divides.
        assert_eq!(
            texts("RETURN 6 / 3; RETURN (8) / 2; RETURN $x / 2; RETURN 'a' / 2; RETURN 7"),
            [
                "RETURN 6 / 3",
                "RETURN (8) / 2",
                "RETURN $x / 2",
                "RETURN 'a' / 2",
                "RETURN 7"
            ]
        );
        // After a word too (`in / 2` is a division to the server).
        assert_eq!(
            texts("SELECT in / 2 FROM e; RETURN 1"),
            ["SELECT in / 2 FROM e", "RETURN 1"]
        );
    }

    #[test]
    fn a_transaction_is_one_statement() {
        assert_eq!(
            texts(
                "BEGIN; CREATE t:1; IF true { CREATE t:2; }; COMMIT; RETURN 1;\n\
                 begin transaction; delete t; cancel transaction; RETURN 2"
            ),
            [
                "BEGIN; CREATE t:1; IF true { CREATE t:2; }; COMMIT",
                "RETURN 1",
                "begin transaction; delete t; cancel transaction",
                "RETURN 2",
            ]
        );
        // Never committed: the rest of the script, which the server does not run.
        assert_eq!(
            texts("RETURN 0; BEGIN; CREATE t:1; RETURN 2"),
            ["RETURN 0", "BEGIN; CREATE t:1; RETURN 2"]
        );
        // `begin` as a field, or COMMIT inside a block, does not open or close one.
        assert_eq!(
            texts("SELECT begin FROM t; RETURN 1"),
            ["SELECT begin FROM t", "RETURN 1"]
        );
        assert_eq!(
            texts("BEGIN; IF true { COMMIT; }; CREATE t:3; COMMIT; RETURN 4"),
            ["BEGIN; IF true { COMMIT; }; CREATE t:3; COMMIT", "RETURN 4"]
        );
    }

    #[test]
    fn a_closing_brace_with_no_opening_one_closes_nothing() {
        assert_eq!(
            texts("RETURN '}' }; RETURN 2"),
            ["RETURN '}' }", "RETURN 2"]
        );
        assert_eq!(
            texts("IF true { RETURN 1; RETURN 2"),
            ["IF true { RETURN 1; RETURN 2"]
        );
    }

    #[test]
    fn the_guard_reads_what_each_statement_runs() {
        let class = statement_class;
        for read in [
            "SELECT * FROM person",
            "SELECT ->knows->person.name AS friends FROM person:tobie",
            "SELECT * FROM person WHERE name = 'DELETE person' /* REMOVE TABLE x */",
            "RETURN 1 + 1",
            "RETURN { a: 1, b: [2] }",
            "INFO FOR DB",
            "INFO FOR TABLE person STRUCTURE",
            "SHOW CHANGES FOR TABLE person SINCE 1",
            "LIVE SELECT * FROM person",
            "SLEEP 1s",
            "THROW 'no'",
            "LET $a = SELECT * FROM person",
            "LET $a = 1",
            "IF $a { SELECT * FROM person } ELSE { RETURN 1 }",
            "FOR $p IN (SELECT * FROM person) { RETURN $p.name; }",
            "RETURN { LET $x = 1; $x + 1 }",
            "BEGIN; SELECT * FROM person; COMMIT",
            "SELECT count() FROM person GROUP ALL",
        ] {
            assert_eq!(class(read), RequestClass::Read, "{read}");
        }
        for write in [
            "CREATE person SET name = 'Bob'",
            "CREATE person:bob CONTENT { name: 'Bob' }",
            "INSERT INTO person [{ name: 'a' }, { name: 'b' }]",
            "RELATE person:a->knows->person:b SET since = 1",
            "UPDATE person SET age = 1 WHERE name = 'Ada'",
            "UPDATE person:ada SET age = 1",
            "UPDATE ONLY person:ada MERGE { age: 1 }",
            "UPDATE person:1..5 SET age = 1",
            "UPDATE [person:a, person:b] SET age = 1",
            "UPSERT person:ada SET age = 1",
            "DELETE person WHERE age < 3",
            "DELETE FROM person WHERE age < 3",
            "DELETE person:ada",
            "DELETE person:⟨a b⟩",
            "DEFINE TABLE person SCHEMAFULL",
            "DEFINE FIELD name ON person TYPE string",
            "DEFINE NAMESPACE shop",
            "ALTER TABLE person COMMENT 'x'",
            "REBUILD INDEX idx ON person",
            "KILL u'0195f0a6-6ac1-7000-8000-000000000000'",
            "LET $a = CREATE person",
            "IF true { CREATE person; }",
            "BEGIN; CREATE t:1; UPDATE t:1 SET a = 1; COMMIT",
            "SELECT * FROM (CREATE person RETURN AFTER)",
        ] {
            assert_eq!(class(write), RequestClass::Write, "{write}");
        }
        for update_all in [
            "UPDATE person SET age = 1",
            "UPSERT person SET age = 1",
            "UPDATE person SET a = (SELECT * FROM x WHERE y = 1)",
            "UPDATE $table SET a = 1",
            "UPDATE person:ada, dog SET x = 1",
            "BEGIN; CREATE t:1; UPDATE t SET a = 1; COMMIT",
        ] {
            assert_eq!(class(update_all), RequestClass::UpdateAll, "{update_all}");
        }
        for delete_all in [
            "DELETE person",
            "DELETE FROM person",
            "DELETE person:a, person",
            "delete person RETURN BEFORE",
            // A comment's `WHERE` is not the statement's.
            "DELETE person /* WHERE x */",
            "DELETE person -- WHERE x",
            "LET $gone = DELETE person",
            "IF true { SELECT * FROM t; DELETE person; }",
            "FOR $x IN [1] { IF true { DELETE person; } }",
            "RETURN { DELETE person; 1 }",
            "SELECT * FROM (DELETE person RETURN BEFORE)",
            "BEGIN; DELETE person; COMMIT",
        ] {
            assert_eq!(class(delete_all), RequestClass::DeleteAll, "{delete_all}");
        }
        for drop in [
            "REMOVE TABLE person",
            "remove field name ON person",
            "REMOVE NAMESPACE shop",
            "REMOVE USER u ON ROOT",
            "BEGIN; CREATE t:1; REMOVE TABLE t; COMMIT",
            "IF true { REMOVE TABLE t }",
        ] {
            assert_eq!(class(drop), RequestClass::Drop, "{drop}");
        }
        for unknown in [
            "DEFINE USER u ON ROOT PASSWORD 'p' ROLES OWNER",
            "DEFINE ACCESS a ON DATABASE TYPE RECORD",
            "ACCESS a GRANT FOR USER u",
            "OPTION IMPORT",
            "RETURN fn::mine(1)",
            "SELECT fn::mine(id) FROM person",
            "RETURN http::post('https://example.com', {})",
            "RETURN api::invoke('/x')",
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
            "{}RETURN 1{}",
            "IF true { ".repeat(MAX_DEPTH + 2),
            " }".repeat(MAX_DEPTH + 2)
        );
        assert_eq!(statement_class(&deep), RequestClass::Unknown);
        let fine = format!("{}RETURN 1{}", "IF true { ".repeat(4), " }".repeat(4));
        assert_eq!(statement_class(&fine), RequestClass::Read);
    }

    #[test]
    fn use_and_an_end_with_no_transaction_are_refused_before_they_are_sent() {
        for (statement, says) in [
            (" use ns shop db orders", "database picker"),
            ("USE DB other", "database picker"),
            ("COMMIT", "no transaction"),
            ("cancel transaction", "no transaction"),
        ] {
            let refused = refuse_statement(statement).unwrap();
            assert!(refused.message.contains(says), "{}", refused.message);
        }
        assert_eq!(refuse_statement(" use ns x").unwrap().position, 1);
        for sent in [
            "SELECT * FROM users",
            "BEGIN; USE DB other; CREATE t:1; COMMIT",
            "/* use */ RETURN 1",
            "RETURN 6 / 3",
            "SELECT in / 2, x / (y) FROM e",
            "SELECT price / 100, name FROM t WHERE name = 'x/y'",
            "SELECT value / 2 FROM t",
            "SELECT * FROM t WHERE a = /x;'y/",
        ] {
            assert!(refuse_statement(sent).is_none(), "{sent}");
        }
    }

    /// A `/` after a keyword may start a regular expression: where that would cover code the
    /// scanner reads otherwise, the two readings could run different things, and the statement
    /// is refused.
    #[test]
    fn a_slash_after_a_keyword_that_could_hide_code_is_refused() {
        for statement in [
            "RETURN value /'/; DELETE person; RETURN ''",
            "SELECT VALUE /#/ FROM t",
            "SELECT value /a\\// FROM t",
            "RETURN true /;DELETE person;/",
            "RETURN x IN /(/ WHERE (1)",
            "SELECT value /--/ FROM t",
            "RETURN 1 AND /⟨/",
        ] {
            let refused = refuse_statement(statement).unwrap_or_else(|| panic!("{statement}"));
            assert!(
                refused.message.contains("regular expression"),
                "{}",
                refused.message
            );
            assert_eq!(&statement[refused.position..=refused.position], "/");
        }
    }

    #[test]
    fn names_are_in_backticks() {
        let d = SurrealdbDialect;
        assert_eq!(d.quote_identifier("person"), "`person`");
        assert_eq!(d.quote_identifier("a`b\\c"), "`a\\`b\\\\c`");
        assert_eq!(
            browse_statement("we;ird"),
            "SELECT * FROM `we;ird` LIMIT 200"
        );
        // The quoted name reads back as one name.
        let quoted = d.quote_identifier("we`i\\rd\\");
        assert_eq!(
            opening(&quoted, 0, false),
            Some((RegionKind::QuotedName, quoted.len()))
        );
        assert!(!d.is_sql());
        assert!(!d.reads_requests());
    }
}
