use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use spelaion_driver_api::{Dialect, StatementSpan};

use crate::scanner::{Region, RegionKind};
use crate::{is_white_space_at, trimmed, white_space_before};

/// PostgreSQL dialect.
pub struct PostgresDialect;

impl Dialect for PostgresDialect {
    fn name(&self) -> &'static str {
        "postgres"
    }

    fn split_statements(&self, script: &str) -> Vec<StatementSpan> {
        PostgresScanner::script(script)
            .filter_map(|region| region.kind.statement())
            .collect()
    }

    /// The data of a `COPY … FROM STDIN` (SDB-162): from the line after its `;` up to the line
    /// `\.`, as `psql` reads it.
    fn copy_data(&self, script: &str, span: &StatementSpan) -> Option<Range<usize>> {
        if copy_stdio(span.text(script)) != Some(CopyStdio::FromStdin) {
            return None;
        }
        held_copy_data(script, span)
    }

    /// A psql meta-command (`\connect`, `\i`, `\set`…) is psql's, not SQL, and a client command
    /// line (ADR-078) is resolved only by the editor's run: neither is ever sent. Nor is a
    /// `COPY … FROM STDIN` behind punctuation, whose data the script holds apart (SDB-513).
    fn refuse_statement(&self, statement: &str) -> Option<spelaion_driver_api::RequestError> {
        if statement.starts_with('\\') {
            return Some(spelaion_driver_api::RequestError {
                position: 0,
                message: "this is a psql command, not SQL, and SpelaionDB only runs SQL".into(),
            });
        }
        // A `COPY … FROM STDIN` behind punctuation (SDB-513): the lines after it were read as
        // its data, which is never sent, so neither is the statement.
        if read_copy(statement)
            .is_some_and(|copy| copy.stdio == CopyStdio::FromStdin && !copy.starts_with_copy)
        {
            return Some(spelaion_driver_api::RequestError {
                position: 0,
                message: "this COPY … FROM STDIN does not start with COPY, so the server would \
                          not read it as one: start the statement with COPY"
                    .into(),
            });
        }
        crate::refuse_client_command(statement)
    }

    /// What lies outside strings, quoted names and comments, and outside the data of every
    /// `COPY … FROM STDIN` (SDB-162), as the scanner reads them: a psql meta-command line is
    /// code as a whole, with no strings or comments in it (SDB-436), and COPY data is no code
    /// at all.
    fn code_ranges(&self, script: &str) -> Vec<Range<usize>> {
        let mut ranges = Vec::new();
        for region in PostgresScanner::script(script) {
            if region.kind.is_code() {
                push_code(&mut ranges, region.range);
            }
        }
        ranges
    }

    fn quote_identifier(&self, ident: &str) -> String {
        let simple = ident
            .bytes()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == b'_')
            && ident
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            && !RESERVED.contains(&ident);
        if simple {
            ident.to_string()
        } else {
            format!("\"{}\"", ident.replace('"', "\"\""))
        }
    }

    fn with_backslash_like(&self) -> Option<Arc<dyn Dialect>> {
        Some(Arc::new(BackslashLikeDialect))
    }
}

/// PostgreSQL's dialect for a server whose `LIKE` takes only `\` as its escape character
/// (GreptimeDB's PostgreSQL port). Everything else is read as [`PostgresDialect`] reads it: a
/// method that one gains is passed on here too.
struct BackslashLikeDialect;

impl Dialect for BackslashLikeDialect {
    fn name(&self) -> &'static str {
        PostgresDialect.name()
    }

    fn split_statements(&self, script: &str) -> Vec<StatementSpan> {
        PostgresDialect.split_statements(script)
    }

    fn copy_data(&self, script: &str, span: &StatementSpan) -> Option<Range<usize>> {
        PostgresDialect.copy_data(script, span)
    }

    fn refuse_statement(&self, statement: &str) -> Option<spelaion_driver_api::RequestError> {
        PostgresDialect.refuse_statement(statement)
    }

    fn code_ranges(&self, script: &str) -> Vec<Range<usize>> {
        PostgresDialect.code_ranges(script)
    }

    fn quote_identifier(&self, ident: &str) -> String {
        PostgresDialect.quote_identifier(ident)
    }

    fn with_backslash_like(&self) -> Option<Arc<dyn Dialect>> {
        PostgresDialect.with_backslash_like()
    }

    fn like_escapes_with_backslash(&self) -> bool {
        true
    }
}

/// The data the script holds apart after the statement at `span`, as the splitter skips it:
/// [`Dialect::copy_data`]'s, and also that of a `COPY … FROM STDIN` behind punctuation
/// (`/\ncopy t from stdin;`, SDB-513), which no statement is given and which is no SQL either:
/// that statement is refused, and neither it nor its data is ever sent.
pub fn held_copy_data(script: &str, span: &StatementSpan) -> Option<Range<usize>> {
    if !read_copy(span.text(script)).is_some_and(|copy| copy.stdio == CopyStdio::FromStdin) {
        return None;
    }
    let rest = &script[span.end..];
    let semicolon = span.end + (rest.len() - rest.trim_start().len());
    if script.as_bytes().get(semicolon) != Some(&b';') {
        return None;
    }
    Some(copy_block(script, semicolon + 1).data)
}

/// PostgreSQL reserved words that cannot be used unquoted as identifiers.
const RESERVED: &[&str] = &[
    "all",
    "analyse",
    "analyze",
    "and",
    "any",
    "array",
    "as",
    "asc",
    "asymmetric",
    "both",
    "case",
    "cast",
    "check",
    "collate",
    "column",
    "constraint",
    "create",
    "current_catalog",
    "current_date",
    "current_role",
    "current_time",
    "current_timestamp",
    "current_user",
    "default",
    "deferrable",
    "desc",
    "distinct",
    "do",
    "else",
    "end",
    "except",
    "false",
    "fetch",
    "for",
    "foreign",
    "from",
    "grant",
    "group",
    "having",
    "in",
    "initially",
    "intersect",
    "into",
    "lateral",
    "leading",
    "limit",
    "localtime",
    "localtimestamp",
    "not",
    "null",
    "offset",
    "on",
    "only",
    "or",
    "order",
    "placing",
    "primary",
    "references",
    "returning",
    "select",
    "session_user",
    "some",
    "symmetric",
    "system_user",
    "table",
    "then",
    "to",
    "trailing",
    "true",
    "union",
    "unique",
    "user",
    "using",
    "variadic",
    "when",
    "where",
    "window",
    "with",
];

fn is_ident_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80
}

/// Whether a word starts at byte `i`: a letter, `_` or a byte outside ASCII that no name byte
/// comes before. White space outside ASCII is no part of a word, and a word may follow it
/// (SDB-434).
fn word_starts(script: &str, i: usize) -> bool {
    let b = script.as_bytes();
    let c = b[i];
    (c.is_ascii_alphabetic() || c == b'_' || c >= 0x80)
        && (i == 0 || !is_ident_byte(b[i - 1]) || white_space_before(script, i))
        && !is_white_space_at(script, i)
}

/// The byte after the word that starts at `i`: at the first byte no name holds, or at white
/// space (SDB-434).
fn word_end(script: &str, i: usize) -> usize {
    let b = script.as_bytes();
    (i..b.len())
        .find(|&j| {
            !is_ident_byte(b[j]) || (script.is_char_boundary(j) && is_white_space_at(script, j))
        })
        .unwrap_or(b.len())
}

/// `CREATE [OR REPLACE] FUNCTION | PROCEDURE`: its SQL-standard body (`BEGIN ATOMIC … END`,
/// PostgreSQL 14) is not quoted and holds semicolons.
fn is_routine(words: &[String]) -> bool {
    let kind = match words {
        [create, or, replace, kind, ..]
            if create == "create" && or == "or" && replace == "replace" =>
        {
            kind
        }
        [create, kind, ..] if create == "create" => kind,
        _ => return false,
    };
    kind == "function" || kind == "procedure"
}

/// Whether byte `i` is the first one on its line but for blanks.
fn at_line_start(b: &[u8], i: usize) -> bool {
    b[..i]
        .iter()
        .rev()
        .take_while(|&&c| c != b'\n')
        .all(|&c| c == b' ' || c == b'\t' || c == b'\r')
}

/// The newline that ends the line byte `i` is on, or the end of the script.
fn line_end(b: &[u8], i: usize) -> usize {
    b[i..]
        .iter()
        .position(|&c| c == b'\n')
        .map_or(b.len(), |p| i + p)
}

/// `\restrict <key>` or `\unrestrict <key>`, the lines a plain pg_dump file starts and ends with.
fn is_restrict(line: &str) -> bool {
    let command = line[1..].split_ascii_whitespace().next().unwrap_or("");
    command == "restrict" || command == "unrestrict"
}

/// The data of a `COPY … FROM STDIN` in a script (SDB-162).
#[derive(Debug, Clone, PartialEq, Eq)]
struct CopyBlock {
    /// The data lines, without the terminating `\.` line.
    data: Range<usize>,
    /// The byte after the terminating line (or the end of the script): where SQL goes on.
    resume: usize,
}

/// Adds `range` to `ranges`, joined to the last one when they touch: code ranges never touch.
fn push_code(ranges: &mut Vec<Range<usize>>, range: Range<usize>) {
    if range.is_empty() {
        return;
    }
    match ranges.last_mut() {
        Some(last) if last.end >= range.start => last.end = last.end.max(range.end),
        _ => ranges.push(range),
    }
}

/// The data that follows a `COPY … FROM STDIN` whose `;` ends just before `after`. As `psql`
/// reads it, it starts on the next line (the rest of the statement's line may only hold blanks
/// or a `--` comment; anything else is data) and ends before a line that holds only `\.` (a
/// `\r` before its newline allowed), or at the end of the script.
fn copy_block(script: &str, after: usize) -> CopyBlock {
    let b = script.as_bytes();
    let line_end = line_end(b, after);
    let rest = script[after..line_end].trim();
    let start = if rest.is_empty() || rest.starts_with("--") {
        (line_end + 1).min(b.len())
    } else {
        after
    };
    let mut line = start;
    while line < b.len() {
        let end = self::line_end(b, line);
        let text = &script[line..end];
        if text.strip_suffix('\r').unwrap_or(text) == "\\." {
            return CopyBlock {
                data: start..line,
                resume: (end + 1).min(b.len()),
            };
        }
        line = end + 1;
    }
    CopyBlock {
        data: start..b.len(),
        resume: b.len(),
    }
}

/// PostgreSQL's lexical scanner (ADR-065): the one reader of what is code in PostgreSQL text.
/// The splitter, `code_ranges` and `copy_stdio`'s word reader all read it.
///
/// Statements end at `;` outside quotes, comments and `$tag$` bodies. In a `CREATE FUNCTION`
/// or `PROCEDURE`, as `psql` does, an unquoted `BEGIN` or `CASE` opens a block and `END` closes
/// one, and a `;` inside a block ends nothing: a `BEGIN ATOMIC` body stays whole, and its `END`
/// (a synonym of `COMMIT` on its own) is never sent alone. Elsewhere `BEGIN;` and `END;` are
/// statements of their own. The data after a `COPY … FROM STDIN` (SDB-162) and each psql
/// meta-command line (from a `\` where a statement could begin to the end of its line) are
/// regions of their own: they are not SQL.
struct PostgresScanner<'a> {
    script: &'a str,
    /// Where the next region starts.
    i: usize,
    /// Whether the data after a `COPY … FROM STDIN;` is read as such (a script), or the text
    /// is one statement read on its own (`copy_stdio`).
    reads_copy_data: bool,
    /// Where the current statement starts.
    start: usize,
    /// Whether the current statement holds code yet: a string, a name, a word or any other
    /// character that is not white space. Comments do not count.
    has_code: bool,
    /// The current statement's first words, lowercased (up to four).
    words: Vec<String>,
    /// The current statement's block depth (`BEGIN ATOMIC … END`).
    depth: usize,
    /// Regions already read, given before anything else: what follows a COPY's `;`.
    queued: VecDeque<Region>,
    /// The end of the script was reached.
    ended: bool,
}

/// What starts at the scanner's position, other than code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opening {
    MetaLine,
    String,
    QuotedName,
    Comment,
    QuotedBody,
    StatementEnd,
}

impl<'a> PostgresScanner<'a> {
    /// A script: statements, psql lines and COPY data.
    fn script(script: &'a str) -> Self {
        Self {
            script,
            i: 0,
            reads_copy_data: true,
            start: 0,
            has_code: false,
            words: Vec::with_capacity(4),
            depth: 0,
            queued: VecDeque::with_capacity(4),
            ended: false,
        }
    }

    /// One statement's text, read on its own: no COPY data follows a `;` in it.
    fn statement(sql: &'a str) -> Self {
        Self {
            reads_copy_data: false,
            ..Self::script(sql)
        }
    }

    /// What starts at the position, other than code, and the byte after it.
    fn opening(&self) -> Option<(Opening, usize)> {
        let script = self.script;
        let b = script.as_bytes();
        let i = self.i;
        match b[i] {
            // A psql meta-command where a statement could begin, up to the end of its line,
            // wherever on the line it starts: after a `;` too (`select 1;\echo x`), as psql
            // reads it, so the statement after that `;` reads alike on its own, where it starts
            // with the `\` (SDB-514). A `\` after code in a statement is SQL, which the server
            // refuses (no PostgreSQL token starts with one).
            b'\\' if !self.has_code => Some((Opening::MetaLine, line_end(b, i))),
            // A client command line (ADR-078), where a statement could begin: a statement of
            // its own, refused as psql's lines are.
            b'@' if !self.has_code => crate::scanner::command_line(script, i, self.start)
                .map(|end| (Opening::MetaLine, end)),
            // E'…' supports backslash escapes.
            b'\'' => Some((
                Opening::String,
                skip_quoted(b, i, b'\'', escape_string(script, i)),
            )),
            b'"' => Some((Opening::QuotedName, skip_quoted(b, i, b'"', false))),
            // To a carriage return or a line feed: the server's and psql's lexers read
            // `non_newline` as `[^\n\r]` (SDB-551).
            b'-' if b.get(i + 1) == Some(&b'-') => {
                Some((Opening::Comment, crate::through_line_break(b, i)))
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                Some((Opening::Comment, block_comment_end(b, i)))
            }
            // `$1` and a `$` that opens no tag are code.
            b'$' if i == 0 || !is_ident_byte(b[i - 1]) || white_space_before(script, i) => {
                let tag_end = dollar_tag(b, i)?;
                let tag = &script[i..=tag_end];
                let end = script[tag_end + 1..]
                    .find(tag)
                    .map_or(b.len(), |p| tag_end + 1 + p + tag.len());
                Some((Opening::QuotedBody, end))
            }
            b';' if self.depth == 0 => Some((Opening::StatementEnd, i + 1)),
            _ => None,
        }
    }

    /// Reads the region that `opening` starts at the position, up to `end`.
    fn take(&mut self, opening: Opening, end: usize) -> Region {
        let range = self.i..end;
        let kind = match opening {
            // A plain pg_dump file (PostgreSQL 17.6 and later) wraps itself in
            // `\restrict <key>` and `\unrestrict <key>`, which only keep psql from running
            // other meta-commands, and SpelaionDB runs none: they are skipped, on lines of their
            // own as pg_dump writes them (one after a `;` on its line is refused). Any other is a
            // statement of its own, which the session refuses (`refuse_statement`), never
            // glued to the next one. Its newline is code of what follows.
            Opening::MetaLine => {
                let line = &self.script[range.clone()];
                let statement =
                    if is_restrict(line) && at_line_start(self.script.as_bytes(), range.start) {
                        None
                    } else {
                        trimmed(self.script, range.start, range.end)
                    };
                self.start = end;
                self.words.clear();
                RegionKind::MetaLine { statement }
            }
            Opening::String => {
                self.has_code = true;
                RegionKind::String
            }
            Opening::QuotedName => {
                self.has_code = true;
                RegionKind::QuotedName
            }
            Opening::Comment => RegionKind::Comment,
            Opening::QuotedBody => {
                self.has_code = true;
                RegionKind::QuotedBody
            }
            Opening::StatementEnd => {
                let statement =
                    trimmed(self.script, self.start, range.start).filter(|_| self.has_code);
                let mut next = end;
                // Its data follows: a region of its own, never read as SQL. A `COPY` behind
                // punctuation (`/\ncopy t from stdin;`) has data too, which no statement is
                // given (`copy_stdio` reads no `COPY` there, SDB-513): the server refuses that
                // statement, and its data lines must not run as SQL instead.
                if let Some(span) = statement
                    && self.reads_copy_data
                    && self.words.first().map(String::as_str) == Some("copy")
                    && read_copy(span.text(self.script))
                        .is_some_and(|copy| copy.stdio == CopyStdio::FromStdin)
                {
                    let block = copy_block(self.script, end);
                    self.queue_copy(end, &block);
                    next = block.resume;
                }
                self.start = next;
                self.has_code = false;
                self.words.clear();
                self.i = next;
                return Region {
                    kind: RegionKind::StatementEnd { statement },
                    range,
                };
            }
        };
        self.i = end;
        Region { kind, range }
    }

    /// Queues what follows a `COPY … FROM STDIN` whose `;` ends just before `after`: the rest
    /// of the statement's line (blanks, perhaps a `--` comment), its data and the line that ends
    /// it.
    fn queue_copy(&mut self, after: usize, block: &CopyBlock) {
        let data = block.data.clone();
        if data.start > after {
            let rest = &self.script[after..data.start];
            let comment = after + (rest.len() - rest.trim_start().len());
            if comment < data.start && self.script[comment..].starts_with("--") {
                if after < comment {
                    self.queued.push_back(Region {
                        kind: RegionKind::Code,
                        range: after..comment,
                    });
                }
                self.queued.push_back(Region {
                    kind: RegionKind::Comment,
                    range: comment..data.start,
                });
            } else {
                self.queued.push_back(Region {
                    kind: RegionKind::Code,
                    range: after..data.start,
                });
            }
        }
        self.queued.push_back(Region {
            kind: RegionKind::CopyData,
            range: data.clone(),
        });
        if data.end < block.resume {
            self.queued.push_back(Region {
                kind: RegionKind::CopyEnd,
                range: data.end..block.resume,
            });
        }
    }

    /// Reads one byte of code, or a whole word: a word may open or close a routine's block.
    fn code_step(&mut self) {
        let script = self.script;
        let i = self.i;
        if word_starts(script, i) {
            let end = word_end(script, i);
            let word = &script[i..end];
            if self.words.len() < 4 {
                self.words.push(word.to_ascii_lowercase());
            }
            if is_routine(&self.words) {
                if word.eq_ignore_ascii_case("begin") || word.eq_ignore_ascii_case("case") {
                    self.depth += 1;
                } else if word.eq_ignore_ascii_case("end") {
                    self.depth = self.depth.saturating_sub(1);
                }
            }
            self.has_code = true;
            self.i = end;
        } else {
            if !is_white_space_at(script, i) {
                self.has_code = true;
            }
            self.i += 1;
        }
    }
}

impl Iterator for PostgresScanner<'_> {
    type Item = Region;

    fn next(&mut self) -> Option<Region> {
        if let Some(region) = self.queued.pop_front() {
            return Some(region);
        }
        let len = self.script.len();
        let code = self.i;
        while self.i < len {
            if let Some((opening, end)) = self.opening() {
                if code < self.i {
                    return Some(Region {
                        kind: RegionKind::Code,
                        range: code..self.i,
                    });
                }
                return Some(self.take(opening, end));
            }
            self.code_step();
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
        let statement = trimmed(self.script, self.start, len).filter(|_| self.has_code)?;
        Some(Region {
            kind: RegionKind::StatementEnd {
                statement: Some(statement),
            },
            range: len..len,
        })
    }
}

/// A `COPY` whose data goes through the connection, apart from the statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyStdio {
    /// `COPY … FROM STDIN`: the client sends the rows.
    FromStdin,
    /// `COPY … TO STDOUT`: the client reads them.
    ToStdout,
}

/// Whether `sql` is a `COPY … FROM STDIN` or `COPY … TO STDOUT`: its first word is `COPY` and,
/// outside quotes, comments, `$tag$` bodies and parentheses (a query or a column list),
/// `FROM STDIN` or `TO STDOUT` follow. `COPY … FROM` / `TO` a file or a `PROGRAM` is neither,
/// and nor is psql's `\copy` (SDB-437): a meta-command, which the session refuses before
/// anything is sent, never a `COPY` with data of its own. Read from the scanner's regions, so
/// its words are the splitter's (SDB-439).
///
/// A statement whose first code is not a word (`/`, `0{`, `$é%`, a string or a quoted name
/// before the `copy`) has no first word, so it is no `COPY` (SDB-513): the server reads that
/// code first and refuses the statement.
pub fn copy_stdio(sql: &str) -> Option<CopyStdio> {
    read_copy(sql).and_then(|copy| copy.starts_with_copy.then_some(copy.stdio))
}

/// How a statement reads as a `COPY` through the connection: what [`copy_stdio`] reads, before
/// it asks whether the statement's first code is the word `COPY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CopyReading {
    stdio: CopyStdio,
    /// Whether `COPY` is the statement's first code, not only its first word: no punctuation,
    /// string or name before it.
    starts_with_copy: bool,
}

/// The words of `sql` as the scanner reads them, and whether they make a `COPY … FROM STDIN` or
/// `COPY … TO STDOUT`, the first word taken after anything that is not a word (see
/// [`CopyReading::starts_with_copy`]).
///
/// The scanner reads a script's COPY data with this, so that the data lines of a `COPY`
/// behind punctuation (`/\ncopy t from stdin;`) are still never read as SQL: the statement
/// gets no data ([`copy_stdio`] says `None`) and is refused, and its data is no statement.
fn read_copy(sql: &str) -> Option<CopyReading> {
    let b = sql.as_bytes();
    // Each word, lowercased, and an empty one for each string, name or `$tag$` body after the
    // first word.
    let mut words: Vec<String> = Vec::new();
    // Whether the first code is a word: false after any other code before the first word.
    let mut word_first = true;
    let mut parens = 0usize;
    for region in PostgresScanner::statement(sql) {
        match region.kind {
            RegionKind::Code => {
                let mut i = region.range.start;
                while i < region.range.end {
                    if words.is_empty() && !word_starts(sql, i) && !is_white_space_at(sql, i) {
                        word_first = false;
                    }
                    match b[i] {
                        b'\\' if words.is_empty() => return None,
                        b'(' => parens += 1,
                        b')' => parens = parens.saturating_sub(1),
                        _ if word_starts(sql, i) => {
                            let end = word_end(sql, i);
                            if words.is_empty() || parens == 0 {
                                words.push(sql[i..end].to_ascii_lowercase());
                            }
                            // Only a `COPY` reads on: any other statement is read no further.
                            if words.len() == 1 && words[0] != "copy" {
                                return None;
                            }
                            i = end;
                            continue;
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            // Before the first word, they are code that is not a word, as punctuation is.
            RegionKind::String | RegionKind::QuotedName | RegionKind::QuotedBody => {
                if words.is_empty() {
                    word_first = false;
                } else {
                    words.push(String::new());
                }
            }
            // PostgreSQL's scanner gives no executable comments: MySQL's.
            RegionKind::Comment | RegionKind::ExecutableComment => {}
            // A meta-command line only comes before any word: psql's, not a COPY.
            RegionKind::MetaLine { .. } => return None,
            RegionKind::StatementEnd { .. } | RegionKind::CopyData | RegionKind::CopyEnd => break,
        }
    }
    if words.first().map(String::as_str) != Some("copy") {
        return None;
    }
    let stdio = words
        .windows(2)
        .find_map(|pair| match (pair[0].as_str(), pair[1].as_str()) {
            ("from", "stdin") => Some(CopyStdio::FromStdin),
            ("to", "stdout") => Some(CopyStdio::ToStdout),
            _ => None,
        })?;
    Some(CopyReading {
        stdio,
        starts_with_copy: word_first,
    })
}

/// The byte after a block comment that starts at `i` (`/*`); block comments nest.
pub(crate) fn block_comment_end(b: &[u8], mut i: usize) -> usize {
    let mut depth = 0usize;
    while i < b.len() {
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            depth += 1;
            i += 2;
        } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    b.len()
}

/// Whether the `'` at `i` opens an `E'…'` string, where backslashes escape: the `E` starts a
/// word, after white space outside ASCII too (SDB-515).
fn escape_string(script: &str, i: usize) -> bool {
    let b = script.as_bytes();
    i > 0
        && matches!(b[i - 1], b'E' | b'e')
        && (i < 2 || !is_ident_byte(b[i - 2]) || white_space_before(script, i - 1))
}

/// Skips a quoted string starting at `i` (the opening quote).
/// A doubled quote is an escaped quote.
fn skip_quoted(b: &[u8], i: usize, quote: u8, backslash_escapes: bool) -> usize {
    let mut j = i + 1;
    while j < b.len() {
        if backslash_escapes && b[j] == b'\\' {
            j += 2;
        } else if b[j] == quote {
            if b.get(j + 1) == Some(&quote) {
                j += 2;
            } else {
                return j + 1;
            }
        } else {
            j += 1;
        }
    }
    b.len()
}

/// If a `$tag$` (or `$$`) starts at `i`, returns the position of its closing `$`.
/// `$1` is not a tag: it is a parameter.
fn dollar_tag(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    if b.get(j).is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] >= 0x80) {
        j += 1;
    }
    (b.get(j) == Some(&b'$')).then_some(j)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(script: &str) -> Vec<&str> {
        PostgresDialect
            .split_statements(script)
            .iter()
            .map(|s| s.text(script))
            .collect()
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
    fn respects_quotes_and_comments() {
        let script = "select 'a;b', \"c;d\", E'e\\';f' -- g;h\n; /* i; /* j; */ k; */ select 2";
        assert_eq!(
            parts(script),
            [
                "select 'a;b', \"c;d\", E'e\\';f' -- g;h",
                "/* i; /* j; */ k; */ select 2"
            ]
        );
    }

    #[test]
    fn doubled_quotes_do_not_end_strings() {
        assert_eq!(
            parts("select 'it''s; fine'; select 2"),
            ["select 'it''s; fine'", "select 2"]
        );
    }

    #[test]
    fn respects_dollar_quoted_bodies() {
        let script = "create function f() returns int as $body$ begin; return 1; end $body$ language plpgsql; select $$;$$, $1";
        assert_eq!(
            parts(script),
            [
                "create function f() returns int as $body$ begin; return 1; end $body$ language plpgsql",
                "select $$;$$, $1"
            ]
        );
    }

    #[test]
    fn begin_atomic_bodies_are_one_statement() {
        let function = "CREATE OR REPLACE FUNCTION add_one(a int) RETURNS int\nLANGUAGE sql\nBEGIN ATOMIC\n  SELECT a + 1;\n  SELECT CASE WHEN a > 0 THEN a ELSE -a END;\nEND";
        assert_eq!(
            parts(&format!("{function};\nselect 1;")),
            [function, "select 1"]
        );
        let procedure =
            "create procedure p() language sql begin atomic insert into t values (1); end";
        assert_eq!(
            parts(&format!("{procedure}; call p()")),
            [procedure, "call p()"]
        );
        // A transaction's BEGIN and END are still statements of their own.
        assert_eq!(parts("begin; select 1; end;"), ["begin", "select 1", "end"]);
        assert_eq!(
            parts("BEGIN WORK; select case when true then 1 end; END WORK;"),
            ["BEGIN WORK", "select case when true then 1 end", "END WORK"]
        );
        // The SQL-standard RETURN form has no block; words in quotes, comments and $$ bodies
        // do not count.
        assert_eq!(
            parts("create function f() returns int language sql return 1; select 2"),
            [
                "create function f() returns int language sql return 1",
                "select 2"
            ]
        );
        assert_eq!(
            parts(
                "create function \"begin\"() returns text language sql /* begin */ return 'begin'; select 3"
            ),
            [
                "create function \"begin\"() returns text language sql /* begin */ return 'begin'",
                "select 3"
            ]
        );
        assert_eq!(
            parts(
                "create function g() returns int as $$ begin return 1; end $$ language plpgsql; select 4"
            ),
            [
                "create function g() returns int as $$ begin return 1; end $$ language plpgsql",
                "select 4"
            ]
        );
    }

    #[test]
    fn dollar_inside_identifiers_is_not_a_tag() {
        assert_eq!(
            parts("select a$b$ from t; select 2"),
            ["select a$b$ from t", "select 2"]
        );
    }

    #[test]
    fn unterminated_string_keeps_rest_as_one_statement() {
        assert_eq!(parts("select 'abc; select 2"), ["select 'abc; select 2"]);
    }

    #[test]
    fn copy_through_the_connection_is_recognised() {
        for sql in [
            "COPY t FROM STDIN",
            "copy public.t (a, b) from stdin with (format csv);",
            "-- rows\n/* and /* nested */ */ CoPy t FROM stdin",
            "copy \"T\" from stdin",
        ] {
            assert_eq!(copy_stdio(sql), Some(CopyStdio::FromStdin), "{sql}");
        }
        for sql in [
            "COPY t TO STDOUT",
            "copy (select 'from stdin', $$ to $$) to stdout with csv header",
            "copy t (a) to stdout",
        ] {
            assert_eq!(copy_stdio(sql), Some(CopyStdio::ToStdout), "{sql}");
        }
        for sql in [
            "select 'copy t from stdin'",
            "COPY t FROM '/tmp/x'",
            "copy t from 'stdin'",
            "copy t to program 'cat'",
            "copy (select * from stdin) to '/tmp/x'",
            "copy (select 1 as stdout) to '/tmp/x'",
            "-- copy t from stdin\nselect 1",
            "do $$ begin copy t from stdin; end $$",
            "with x as (select 1) select * from x",
            // psql's meta-command, not SQL (SDB-437).
            "\\copy t from stdin",
            "\\copy t to stdout",
            "-- rows\n\\copy t from stdin",
        ] {
            assert_eq!(copy_stdio(sql), None, "{sql}");
        }
    }

    #[test]
    fn a_psql_copy_line_has_no_data_and_is_refused() {
        let d = PostgresDialect;
        // Followed by a `;` on the next line, as `COPY … FROM STDIN;` would be (SDB-437): the
        // text after it is SQL of its own, not the meta-command's data.
        for script in [
            "\\copy t from stdin;\n;\nselect 1",
            "\\copy t from stdin\n;1\t2\n\\.\n",
        ] {
            let spans = d.split_statements(script);
            assert!(spans[0].text(script).starts_with("\\copy"), "{script:?}");
            assert_eq!(d.copy_data(script, &spans[0]), None, "{script:?}");
            assert!(d.refuse_statement(spans[0].text(script)).is_some());
        }
    }

    #[test]
    fn copy_stdio_reads_the_first_word_as_the_splitter_does() {
        // After white space outside ASCII a word starts, and at it one ends (SDB-439): the first
        // word here is `a` or `go`, not the `copy` after it, so no text is taken as COPY data.
        let d = PostgresDialect;
        for script in [
            "$\u{85}a\u{b}copy t from stdin;\n'",
            "0\u{a0}GO`copy t from stdin;\n//",
        ] {
            let spans = d.split_statements(script);
            assert_eq!(copy_stdio(spans[0].text(script)), None, "{script:?}");
            for span in &spans {
                assert_eq!(d.copy_data(script, span), None, "{script:?}");
            }
        }
        assert_eq!(
            copy_stdio("\u{a0}copy t from stdin"),
            Some(CopyStdio::FromStdin)
        );
        assert_eq!(copy_stdio("x\u{3000}copy t from stdin"), None);
        assert_eq!(
            copy_stdio("copy\u{a0}t\u{a0}from\u{a0}stdin"),
            Some(CopyStdio::FromStdin)
        );
    }

    #[test]
    fn a_copy_behind_punctuation_has_no_data_and_its_lines_are_no_sql() {
        // The server reads the punctuation first and refuses the statement (SDB-513): it gets
        // no data, is refused before anything is sent, and its data lines are no statements.
        let d = PostgresDialect;
        for script in [
            "/\ncopy t (a) from stdin;\ndrop table t;\n\\.\nselect 1",
            "0{copy t (a) from stdin;\ndrop table t;\n\\.\nselect 1",
            "$é%copy t (a) from stdin;\ndrop table t;\n\\.\nselect 1",
            "'x' copy t (a) from stdin;\ndrop table t;\n\\.\nselect 1",
            "\"x\"copy t (a) from stdin;\ndrop table t;\n\\.\nselect 1",
        ] {
            let spans = d.split_statements(script);
            let texts: Vec<&str> = spans.iter().map(|s| s.text(script)).collect();
            assert_eq!(texts.len(), 2, "{script:?}: {texts:?}");
            assert_eq!(texts[1], "select 1", "{script:?}");
            assert_eq!(copy_stdio(texts[0]), None, "{script:?}");
            assert_eq!(d.copy_data(script, &spans[0]), None, "{script:?}");
            assert!(d.refuse_statement(texts[0]).is_some(), "{script:?}");
            let code: String = d
                .code_ranges(script)
                .into_iter()
                .map(|r| &script[r])
                .collect();
            assert!(!code.contains("drop"), "{script:?}: {code:?}");
        }
        // A `COPY` that starts its statement is neither refused nor changed.
        assert!(d.refuse_statement("copy t (a) from stdin").is_none());
        assert!(
            d.refuse_statement("-- rows\ncopy t (a) from stdin")
                .is_none()
        );
        assert!(d.refuse_statement("/ copy t to stdout").is_none());
    }

    #[test]
    fn quotes_identifiers_only_when_needed() {
        let d = PostgresDialect;
        assert_eq!(d.quote_identifier("orders"), "orders");
        assert_eq!(d.quote_identifier("Orders"), "\"Orders\"");
        assert_eq!(d.quote_identifier("user"), "\"user\"");
        assert_eq!(d.quote_identifier("a\"b"), "\"a\"\"b\"");
        assert_eq!(d.quote_identifier("1x"), "\"1x\"");
    }

    /// What a plain `pg_dump` writes: the data after `COPY … FROM stdin;`, up to `\.`.
    const DUMP: &str = "SET client_encoding = 'UTF8';\n\
        COPY public.t (id, note) FROM stdin;\n\
        1\tit's; not -- SQL\n\
        2\t:name and ${var} and $$\n\
        3\t\\N\n\
        \\.\n\
        SELECT setval('public.t_id_seq', 3, true);\n";

    #[test]
    fn the_data_of_copy_from_stdin_is_skipped_and_given_apart() {
        let d = PostgresDialect;
        let spans = d.split_statements(DUMP);
        let texts: Vec<&str> = spans.iter().map(|s| s.text(DUMP)).collect();
        assert_eq!(
            texts,
            [
                "SET client_encoding = 'UTF8'",
                "COPY public.t (id, note) FROM stdin",
                "SELECT setval('public.t_id_seq', 3, true)",
            ]
        );
        let data = d.copy_data(DUMP, &spans[1]).expect("its data");
        assert_eq!(
            &DUMP[data],
            "1\tit's; not -- SQL\n2\t:name and ${var} and $$\n3\t\\N\n"
        );
        // Only that statement has data.
        assert_eq!(d.copy_data(DUMP, &spans[0]), None);
        assert_eq!(d.copy_data(DUMP, &spans[2]), None);
    }

    #[test]
    fn copy_data_ends_at_its_terminator_line_or_the_end_of_the_script() {
        let d = PostgresDialect;
        // Windows line endings, and a comment after the statement's `;`.
        let crlf = "copy t from stdin; -- rows\r\na\r\nb\r\n\\.\r\nselect 1;\r\n";
        let spans = d.split_statements(crlf);
        assert_eq!(spans.len(), 2, "{spans:?}");
        assert_eq!(&crlf[d.copy_data(crlf, &spans[0]).unwrap()], "a\r\nb\r\n");
        assert_eq!(spans[1].text(crlf), "select 1");
        // No terminator: the data runs to the end, and nothing after it is SQL.
        let open = "copy t from stdin;\n1\n2";
        let spans = d.split_statements(open);
        assert_eq!(spans.len(), 1);
        assert_eq!(&open[d.copy_data(open, &spans[0]).unwrap()], "1\n2");
        // No data at all.
        let empty = "copy t from stdin;\n\\.\n";
        let spans = d.split_statements(empty);
        assert_eq!(d.copy_data(empty, &spans[0]), Some(19..19));
        // A `\.` inside a line is data; only a line of its own ends it.
        let inner = "copy t from stdin;\na\\.b\n \\.\n\\.\nselect 2";
        let spans = d.split_statements(inner);
        assert_eq!(
            &inner[d.copy_data(inner, &spans[0]).unwrap()],
            "a\\.b\n \\.\n"
        );
        assert_eq!(spans[1].text(inner), "select 2");
    }

    #[test]
    fn other_copies_and_copy_words_have_no_data() {
        let d = PostgresDialect;
        for script in [
            "copy t to stdout;\nselect 1",
            "copy t from '/tmp/x';\nselect 1",
            "select 'copy t from stdin';\nselect 1",
            "do $$ begin copy t from stdin; end $$;\nselect 1",
            "copy t from stdin",
        ] {
            let spans = d.split_statements(script);
            assert!(
                spans.iter().all(|s| d.copy_data(script, s).is_none()),
                "{script}"
            );
        }
        // Without its `;`, nothing follows the statement as its data.
        assert_eq!(
            parts("copy t to stdout;\nselect 1"),
            ["copy t to stdout", "select 1"]
        );
    }

    #[test]
    fn psql_meta_commands_are_never_glued_to_a_statement() {
        let d = PostgresDialect;
        // How pg_dump 17.6 and later starts and ends a plain dump: skipped.
        let dump = "--\n-- PostgreSQL database dump\n--\n\n\\restrict AbC123\n\nSET a = 1;\nselect 2;\n\n\\unrestrict AbC123\n";
        assert_eq!(parts(dump), ["SET a = 1", "select 2"]);
        // Any other is a statement of its own, which the session refuses.
        let other = "select 1;\n  \\connect other\nselect 2;\n\\i /tmp/x.sql\n";
        assert_eq!(
            parts(other),
            ["select 1", "\\connect other", "select 2", "\\i /tmp/x.sql"]
        );
        assert!(d.refuse_statement("\\connect other").is_some());
        assert!(d.refuse_statement("select 1").is_none());
        // A backslash inside a statement or a string is not one.
        assert_eq!(
            parts("select 'a\n\\b';\nselect E'\\\\x'\n  , 1;"),
            ["select 'a\n\\b'", "select E'\\\\x'\n  , 1"]
        );
    }

    #[test]
    fn a_meta_command_after_a_semicolon_on_its_line_is_a_psql_line() {
        // As psql reads it, up to the end of its line, so the statement reads alike in its
        // script and on its own, where it starts with the `\` (SDB-514).
        let d = PostgresDialect;
        for (script, expected) in [
            (
                "select 1;\\echo 'x\nselect 2",
                vec!["select 1", "\\echo 'x", "select 2"],
            ),
            ("E'E';\\/*!", vec!["E'E'", "\\/*!"]),
            (
                "select 1; /* c */ \\i x;\nselect 2",
                vec!["select 1", "\\i x;", "select 2"],
            ),
        ] {
            assert_eq!(parts(script), expected, "{script:?}");
            for span in d.split_statements(script) {
                let text = span.text(script);
                let in_script: Vec<Range<usize>> = d
                    .code_ranges(script)
                    .into_iter()
                    .filter_map(|r| {
                        let (start, end) = (r.start.max(span.start), r.end.min(span.end));
                        (start < end).then(|| start - span.start..end - span.start)
                    })
                    .collect();
                assert_eq!(in_script, d.code_ranges(text), "{text:?} in {script:?}");
            }
        }
        assert!(d.refuse_statement("\\echo 'x").is_some());
        // pg_dump's `\restrict` is skipped only on a line of its own; after a `;` it is refused.
        assert_eq!(
            parts("select 1;\\restrict k\n"),
            ["select 1", "\\restrict k"]
        );
        // After code in its statement, a `\` stays SQL, which the server refuses.
        assert_eq!(
            parts("select 1 \\echo x; select 2"),
            ["select 1 \\echo x", "select 2"]
        );
    }

    #[test]
    fn copy_data_is_not_code() {
        let d = PostgresDialect;
        let code: String = d.code_ranges(DUMP).into_iter().map(|r| &DUMP[r]).collect();
        // Neither the placeholder nor the variable in the data is code, and the quote in the
        // data does not make the SQL after it look like a string.
        assert!(
            !code.contains(":name") && !code.contains("${var}"),
            "{code}"
        );
        assert!(code.contains("SELECT setval("), "{code}");
        assert!(
            code.contains("COPY public.t (id, note) FROM stdin;"),
            "{code}"
        );
    }

    #[test]
    fn meta_command_lines_are_code_without_strings_or_comments() {
        let d = PostgresDialect;
        let code = |script: &str| -> String {
            d.code_ranges(script)
                .into_iter()
                .map(|r| &script[r])
                .collect()
        };
        // The quote in a meta-command line opens no string: the next statement's placeholder
        // stays code, as the splitter reads it (SDB-436).
        let script = "\\echo it's\nselect :x";
        assert_eq!(parts(script), ["\\echo it's", "select :x"]);
        assert_eq!(code(script), script);
        // Nor does a comment opener: the SQL after it stays code, and a real comment after it
        // stays a comment.
        let script = "\\echo /* x\nselect 1; -- c\n\\restrict k $$\nselect '$$'";
        assert_eq!(parts(script), ["\\echo /* x", "select 1", "select '$$'"]);
        assert_eq!(
            code(script),
            "\\echo /* x\nselect 1; \\restrict k $$\nselect "
        );
        // A backslash inside a statement is SQL, read as the splitter reads it.
        let script = "select 1\n\\echo 'a;\n';";
        assert_eq!(parts(script), ["select 1\n\\echo 'a;\n'"]);
        assert_eq!(code(script), "select 1\n\\echo ;");
        // Code ranges never touch, even around a meta-command line.
        let script = "select 1;\n\\i x\n\\i y\nselect 2";
        let ranges = d.code_ranges(script);
        assert_eq!(ranges.len(), 1, "{ranges:?}");
        assert_eq!((ranges[0].start, ranges[0].end), (0, script.len()));
    }

    #[test]
    fn dollar_bodies_and_escape_strings_open_after_white_space_outside_ascii() {
        // SDB-515: the byte before is white space, not part of a name, so the statement reads
        // the same in its script as it does alone.
        for space in ["\u{a0}", "\u{85}", "\u{3000}"] {
            let script = format!("select{space}$$a;b$$");
            assert_eq!(parts(&script), [script.as_str()]);
            let script = format!("select{space}E'\\';'");
            assert_eq!(parts(&script), [script.as_str()]);
        }
    }
}
