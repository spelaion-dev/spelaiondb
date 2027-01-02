//! The MCP activity log as the app shows and exports it (ADR-033): what `spelaiondb mcp`
//! recorded, with secrets masked, as CSV or JSON. The log itself is the store's append-only
//! `audit` table (ADR-008); clearing it is the store's `clear_audit`, which leaves a record.

use std::io::Write;
use std::ops::Range;
use std::path::Path;

use spelaion_config::atomic_file::{AtomicWriter, NewFileMode};
use spelaion_store::{AuditEntry, Decision};

/// What replaces a secret.
const MASK: &str = "'***'";

/// The words after which a quoted literal is a secret: `PASSWORD 'x'`, `IDENTIFIED BY 'x'`,
/// `SECRET 'x'`…, with an optional `=` between them.
const SECRET_WORDS: [&str; 5] = ["password", "identified by", "secret", "pwd", "token"];

/// `statement` with the secrets it may carry masked: quoted literals after `PASSWORD`,
/// `IDENTIFIED BY`, `SECRET`, `PWD` or `TOKEN`, the text those names have in a JSON, and the
/// password of URLs (`user:pass@host`).
/// A heuristic: it catches what statements usually carry, not a determined attempt.
pub fn redact_secrets(statement: &str) -> String {
    redact_urls(&redact_literals(&redact_inserts(statement)))
}

fn redact_literals(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let lower = lower.as_bytes();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut around = Around::default();
    // How far the brackets of the values were read: once each.
    let mut grouped_to = 0;
    let mut i = 0;
    while i < bytes.len() {
        around.read_to(bytes, i);
        // Bytes, not `str` slices: `i` may fall inside a multi-byte character.
        let Some(word_end) = sensitive_word_end(lower, bytes, i) else {
            i += 1;
            continue;
        };
        let name = around.name_start..word_end;
        // As JSON and a program's own text have it: `"password": "…"`, `pwd: '…'`; not `:=`.
        if let Some(after) = after_name(text, name.clone())
            .filter(|a| text[word_end..a.value].contains(':') && bytes.get(a.value) != Some(&b'='))
        {
            // `'Password: ' || …`: that quote ends the text the name is in.
            let ends_the_text = !after.quoted
                && around.open.is_some()
                && bytes.get(after.value).copied() == around.open
                && bytes.get(after.value + 1).copied() != around.open;
            let value = if ends_the_text {
                None
            } else {
                quoted_text(text, after.value).or_else(|| number(bytes, &after))
            };
            if let Some(value) = value {
                if !value.inside.is_empty() {
                    out.push_str(&text[copied..value.inside.start]);
                    out.push_str("***");
                    copied = value.inside.end;
                }
                i = value.end;
            } else {
                i = after.value;
            }
            if after.quoted {
                around.open = None;
            }
            around.skip_to(i);
            continue;
        }
        // Of a longer name, `access_token`, only what JSON gives it.
        if i > 0 && bytes[i - 1] == b'_' {
            i = word_end;
            continue;
        }
        // The quote that closes a name in quotes starts no literal.
        let name_end = match closes_name(bytes, &name) {
            Some(length) => {
                around.open = None;
                around.skip_to(word_end + length);
                word_end + length
            }
            None => word_end,
        };
        i = name_end;
        for value in values_after(lower, name_end, &mut grouped_to) {
            out.push_str(&text[copied..value.start]);
            out.push_str(MASK);
            copied = value.end;
            i = copied;
        }
        around.skip_to(i);
    }
    out.push_str(&text[copied..]);
    out
}

/// What is around a place of a text that is read from its start.
#[derive(Default)]
pub(crate) struct Around {
    read: usize,
    /// Where the name that reaches the place starts: `db.password`, `x-auth-token`.
    pub name_start: usize,
    /// The quote of the text that is open there.
    open: Option<u8>,
}

impl Around {
    pub(crate) fn read_to(&mut self, bytes: &[u8], at: usize) {
        while self.read < at {
            let i = self.read;
            let byte = bytes[i];
            if !(is_word(byte) || matches!(byte, b'-' | b'.')) {
                self.name_start = i + 1;
            }
            if matches!(byte, b'\'' | b'"') {
                if self.open == Some(byte) {
                    self.open = None;
                } else if self.open.is_none() && opens_text(bytes, i) {
                    self.open = Some(byte);
                }
            }
            self.read += 1;
        }
    }

    /// Goes on at `at`, without what is before it: a value that was read whole.
    pub(crate) fn skip_to(&mut self, at: usize) {
        if at > self.read {
            self.read = at;
            self.name_start = at;
        }
    }
}

/// Whether the quote at `at` may open a text: not the one of `can't`, but that of `N'…'`.
fn opens_text(bytes: &[u8], at: usize) -> bool {
    let before = |back: usize| at.checked_sub(back).is_some_and(|i| is_word(bytes[i]));
    !before(1) || !before(2)
}

fn skip_spaces(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).copied().is_some_and(is_sql_whitespace) {
        at += 1;
    }
    at
}

/// Where the SQL literal whose quote is at `at` ends: after the next one that is not doubled (nor
/// escaped, with `escapes`), or at the text's end.
fn literal_end(bytes: &[u8], at: usize, escapes: bool) -> usize {
    let quote = bytes[at];
    let mut k = at + 1;
    while k < bytes.len() {
        if escapes && bytes[k] == b'\\' {
            k += 2;
        } else if bytes[k] != quote {
            k += 1;
        } else if bytes.get(k + 1) == Some(&quote) {
            k += 2;
        } else {
            return k + 1;
        }
    }
    bytes.len()
}

/// A piece of SQL.
#[derive(Clone, Copy, PartialEq)]
enum Piece {
    /// `'…'` or `$tag$…$tag$`; a prefix, as in `N'…'`, is not of it. `true` when it is empty.
    Text(bool),
    /// `"…"`.
    Quoted,
    Number,
    /// A name, a keyword or a parameter: `token`, `$2`, `:t`, `@t`.
    Word,
    Comment,
    Sign,
}

/// The piece at `at`, which is not a space, and where it is. With `escapes`, as MySQL reads:
/// a backslash escapes in every text, and `--` starts a comment only before a space.
fn piece(bytes: &[u8], at: usize, escapes: bool) -> (Piece, Range<usize>) {
    let byte = bytes[at];
    let next = bytes.get(at + 1).copied();
    let word_end = |from: usize| {
        from + bytes[from..]
            .iter()
            .take_while(|b| is_word(**b) || !b.is_ascii())
            .count()
    };
    let text = |quote: usize, escapes: bool| {
        let end = literal_end(bytes, quote, escapes);
        let empty = end == quote + 2 && bytes[quote + 1] == bytes[quote];
        (Piece::Text(empty), quote..end)
    };
    match byte {
        b'\'' => text(at, escapes),
        b'"' => (Piece::Quoted, at..literal_end(bytes, at, escapes)),
        _ if next == Some(b'\'') && b"nebxu".contains(&byte.to_ascii_lowercase()) => {
            text(at + 1, escapes || byte.eq_ignore_ascii_case(&b'e'))
        }
        b'-' if next == Some(b'-')
            && (!escapes || bytes.get(at + 2).is_none_or(|b| is_sql_whitespace(*b))) =>
        {
            let length = bytes[at..].iter().position(|b| *b == b'\n');
            (Piece::Comment, at..at + length.unwrap_or(bytes.len() - at))
        }
        b'/' if next == Some(b'*') => {
            let end = find(bytes, at + 2, b"*/").unwrap_or(bytes.len());
            (Piece::Comment, at..end)
        }
        b':' if next == Some(b':') => (Piece::Sign, at..at + 2),
        b'$' => {
            let tag = word_end(at + 1);
            if bytes.get(tag) == Some(&b'$') && !next.is_some_and(|b| b.is_ascii_digit()) {
                let end = find(bytes, tag + 1, &bytes[at..=tag]).unwrap_or(bytes.len());
                return (Piece::Text(end == tag + 1 + (tag + 1 - at)), at..end);
            }
            (Piece::Word, at..tag)
        }
        b':' | b'@' | b'?' => (Piece::Word, at..word_end(at + 1)),
        _ if byte.is_ascii_digit() => {
            let mut end = at;
            while bytes.get(end).is_some_and(|b| is_word(*b) || *b == b'.') {
                end += 1;
            }
            (Piece::Number, at..end)
        }
        _ if is_word(byte) || !byte.is_ascii() => (Piece::Word, at..word_end(at)),
        _ => (Piece::Sign, at..at + 1),
    }
}

/// After spaces and short comments: a long one, read after each name, would take the square of the
/// text's size.
fn skip_short_blank(bytes: &[u8], mut at: usize) -> usize {
    const SHORT: usize = 200;
    loop {
        at = skip_spaces(bytes, at);
        let near = &bytes[at.min(bytes.len())..bytes.len().min(at + SHORT)];
        let close: &[u8] = if near.starts_with(b"/*") {
            b"*/"
        } else if near.starts_with(b"--") {
            b"\n"
        } else {
            return at;
        };
        let Some(end) = find(near, 2, close) else {
            return at;
        };
        at += end;
    }
}

/// Whether a comment starts at `at`. Asked first where one ends the reading: to read it whole after
/// each name would take the square of the text's size.
fn starts_comment(bytes: &[u8], at: usize) -> bool {
    bytes
        .get(at..)
        .is_some_and(|rest| rest.starts_with(b"--") || rest.starts_with(b"/*"))
}

/// Whether `$$` or `$tag$` starts at `at`.
fn opens_dollar_text(bytes: &[u8], at: usize) -> bool {
    bytes.get(at) == Some(&b'$')
        && !bytes.get(at + 1).is_some_and(u8::is_ascii_digit)
        && bytes[at + 1..]
            .iter()
            .find(|b| !(is_word(**b) || !b.is_ascii()))
            == Some(&b'$')
}

/// Where the first `mark` from `from` on ends.
fn find(bytes: &[u8], from: usize, mark: &[u8]) -> Option<usize> {
    bytes
        .get(from..)?
        .windows(mark.len())
        .position(|window| window == mark)
        .map(|at| from + at + mark.len())
}

/// After spaces and comments.
fn skip_blank(bytes: &[u8], mut at: usize) -> usize {
    loop {
        at = skip_spaces(bytes, at);
        if !starts_comment(bytes, at) {
            return at.min(bytes.len());
        }
        at = piece(bytes, at, false).1.end;
    }
}

/// After the word `word` at `at` and the spaces that follow it.
fn after_word(lower: &[u8], at: usize, word: &str) -> Option<usize> {
    let end = at + word.len();
    (lower.get(at..)?.starts_with(word.as_bytes()) && !lower.get(end).copied().is_some_and(is_word))
        .then(|| skip_spaces(lower, end))
}

/// Where the value that a name ending at `name_end` is compared with, or set to, starts, and
/// whether it is a `BETWEEN`. The name may have a cast or be a function's: `lower(token) = '…'`.
fn after_comparison(lower: &[u8], name_end: usize) -> Option<(usize, bool)> {
    let mut at = skip_short_blank(lower, name_end);
    // A few: after each name of a long chain of them, all would take the square of its size.
    for _ in 0..8 {
        if lower.get(at) == Some(&b')') {
            at = skip_short_blank(lower, at + 1);
        } else if lower.get(at..)?.starts_with(b"::") {
            at = skip_short_blank(lower, skip_cast(lower, at));
        } else {
            break;
        }
    }
    // `:=`, of a variable or an argument.
    if lower.get(at..)?.starts_with(b":=") {
        return Some((skip_short_blank(lower, at + 2), false));
    }
    let signs = lower[at..]
        .iter()
        .take_while(|b| b"=<>!~*".contains(b))
        .count();
    if signs > 0 {
        let mut value = skip_short_blank(lower, at + signs);
        while lower.get(value) == Some(&b'=') {
            value = skip_short_blank(lower, value + 1);
        }
        return Some((value, false));
    }
    if let Some(at) = after_word(lower, at, "is") {
        let at = after_word(lower, at, "not").unwrap_or(at);
        let at = after_word(lower, at, "distinct")?;
        return Some((after_word(lower, at, "from")?, false));
    }
    let at = after_word(lower, at, "not").unwrap_or(at);
    if let Some(value) = after_word(lower, at, "between") {
        return Some((value, true));
    }
    if let Some(at) = after_word(lower, at, "similar") {
        return Some((after_word(lower, at, "to")?, false));
    }
    // A column that is created: `token varchar(20) not null default '…'`.
    if let Some(value) = after_default(lower, at) {
        return Some((value, false));
    }
    ["in", "like", "ilike", "rlike", "regexp"]
        .iter()
        .find_map(|word| after_word(lower, at, word))
        .map(|value| (value, false))
}

/// After the `DEFAULT` that comes a few words after a column's name, with its type between.
fn after_default(lower: &[u8], mut at: usize) -> Option<usize> {
    for _ in 0..8 {
        if let Some(value) = after_word(lower, at, "default") {
            return Some(value);
        }
        let word = lower[at..]
            .iter()
            .take(64)
            .take_while(|b| is_word(**b))
            .count();
        if word == 0 {
            return None;
        }
        at = skip_spaces(lower, at + word);
        if lower.get(at) == Some(&b'(') {
            let near = &lower[at..lower.len().min(at + 32)];
            at = skip_spaces(lower, at + find(near, 1, b")")?);
        }
    }
    None
}

/// After the `::type` at `at`.
fn skip_cast(bytes: &[u8], at: usize) -> usize {
    let at = skip_spaces(bytes, at + 2);
    let Some(byte) = bytes.get(at) else { return at };
    if *byte == b'"' {
        return literal_end(bytes, at, false);
    }
    at + bytes[at..]
        .iter()
        .take_while(|b| is_word(**b) || b"[].".contains(b))
        .count()
}

/// The texts of the value of a secret's name that ends at `name_end`: of `PASSWORD '…'`, and all
/// those of what the name is compared with or set to, `crypt('…', …)`, `'…' || '…'`, `('…', '…')`.
/// A bracket before `grouped_to` was read already.
fn values_after(lower: &[u8], name_end: usize, grouped_to: &mut usize) -> Vec<Range<usize>> {
    let mut texts = Vec::new();
    let Some((mut at, between)) = after_comparison(lower, name_end) else {
        let at = skip_spaces(lower, name_end);
        // Not a word, which is read whole and may be long.
        if (matches!(lower.get(at), Some(b'\'' | b'"' | b'$')) || lower.get(at + 1) == Some(&b'\''))
            && at < lower.len()
            && !starts_comment(lower, at)
            && let (Piece::Text(false) | Piece::Quoted, range) = piece(lower, at, false)
        {
            texts.push(range);
        }
        return texts;
    };
    if at < lower.len()
        && !starts_comment(lower, at)
        && let (Piece::Quoted, range) = piece(lower, at, false)
    {
        texts.push(range);
        return texts;
    }
    at = value_texts(lower, at, &mut texts, grouped_to);
    if between && let Some(at) = after_word(lower, at, "and") {
        value_texts(lower, at, &mut texts, grouped_to);
    }
    texts
}

/// Adds the texts of the value at `at`, and gives where it ends.
fn value_texts(
    lower: &[u8],
    mut at: usize,
    texts: &mut Vec<Range<usize>>,
    grouped_to: &mut usize,
) -> usize {
    while at < lower.len() && !starts_comment(lower, at) {
        let (kind, range) = piece(lower, at, false);
        let mut end = range.end;
        match kind {
            Piece::Text(empty) => {
                if !empty {
                    texts.push(range);
                }
            }
            Piece::Quoted | Piece::Word | Piece::Number => {
                while lower.get(end) == Some(&b'.') && end + 1 < lower.len() {
                    end = piece(lower, end + 1, false).1.end;
                }
                if matches!(lower.get(end), Some(b'(' | b'[')) {
                    let Some(closed) = group_texts(lower, end, texts, grouped_to) else {
                        return end;
                    };
                    end = closed;
                }
            }
            Piece::Sign if matches!(lower[at], b'(' | b'[') => {
                let inside = skip_spaces(lower, at + 1);
                // Another statement: its names are read on their own.
                if ["select", "with"]
                    .iter()
                    .any(|word| after_word(lower, inside, word).is_some())
                {
                    return at;
                }
                let Some(closed) = group_texts(lower, at, texts, grouped_to) else {
                    return at;
                };
                end = closed;
            }
            Piece::Sign | Piece::Comment => return at,
        }
        at = skip_spaces(lower, end);
        while lower[at..].starts_with(b"::") {
            at = skip_spaces(lower, skip_cast(lower, at));
        }
        if lower[at..].starts_with(b"||") {
            at = skip_short_blank(lower, at + 2);
        } else if lower.get(at) == Some(&b'+') {
            at = skip_short_blank(lower, at + 1);
        } else {
            return at;
        }
    }
    at.min(lower.len())
}

/// Adds the texts inside the bracket at `at`, and gives where it is closed; `None` when it was
/// read already, with what follows it.
fn group_texts(
    lower: &[u8],
    at: usize,
    texts: &mut Vec<Range<usize>>,
    grouped_to: &mut usize,
) -> Option<usize> {
    if at < *grouped_to {
        return None;
    }
    let mut depth = 0usize;
    let mut i = at;
    while i < lower.len() {
        let (kind, range) = piece(lower, i, false);
        match kind {
            Piece::Text(false) => texts.push(range.clone()),
            Piece::Sign if matches!(lower[i], b'(' | b'[') => depth += 1,
            Piece::Sign if matches!(lower[i], b')' | b']') => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        i = range.end;
        if depth == 0 {
            break;
        }
    }
    *grouped_to = i;
    Some(i)
}

/// The number that a name in quotes has in a JSON.
fn number(bytes: &[u8], after: &AfterName) -> Option<NamedText> {
    let length = bytes[after.value.min(bytes.len())..]
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'+' | b'.'))
        .count();
    let starts = bytes
        .get(after.value)
        .is_some_and(|b| b.is_ascii_digit() || *b == b'-');
    (after.quoted && starts).then(|| NamedText {
        inside: after.value..after.value + length,
        end: after.value + length,
    })
}

/// The texts and numbers in the values that an `INSERT INTO t (…, password) VALUES (…, '…')` gives
/// to the columns with a secret's name.
fn redact_inserts(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut from = 0;
    while let Some(found) = lower[from..].find("in") {
        let start = from + found;
        from = start + "in".len();
        if start > 0 && is_word(bytes[start - 1]) {
            continue;
        }
        // SQL Server and a `MERGE` need no `INTO`; a `REPLACE INTO` has no `INSERT`.
        let into = after_word(bytes, start, "into");
        let Some(at) = into.or_else(|| after_word(bytes, start, "insert")) else {
            continue;
        };
        let (columns, end) = column_list(bytes, at, into.is_some());
        // Nothing is read twice, or a long text would take the square of its size.
        from = skip_blank(bytes, end);
        if !columns.contains(&true) {
            continue;
        }
        let mut at = from;
        if let Some(whose) = after_word(bytes, at, "overriding") {
            at = ["system", "user"]
                .iter()
                .find_map(|word| after_word(bytes, whose, word))
                .and_then(|at| after_word(bytes, at, "value"))
                .unwrap_or(at);
        }
        let Some(at) = after_word(bytes, at, "values") else {
            continue;
        };
        let read = [false, true]
            .into_iter()
            .find_map(|escapes| secret_values(bytes, at, &columns, escapes));
        let Some((values, end)) = read else {
            // Which value is which cannot be told.
            out.push_str(&text[copied..at]);
            out.push_str("***");
            return out;
        };
        for value in values {
            out.push_str(&text[copied..value.start]);
            out.push_str(MASK);
            copied = value.end;
        }
        from = end;
    }
    out.push_str(&text[copied..]);
    out
}

/// After a table's name, its columns in brackets: whether each has a secret's name (none, when it
/// is no such list), and how far it was read. Another `INSERT` or `INTO` is left to be read.
fn column_list(bytes: &[u8], from: usize, mut into: bool) -> (Vec<bool>, usize) {
    let mut columns = Vec::new();
    let mut inside = false;
    let mut secret = false;
    let mut i = skip_blank(bytes, from);
    while i < bytes.len() {
        let byte = bytes[i];
        // A text is no name, and is not read: another `INTO` may come before its end.
        if byte == b'\'' || opens_dollar_text(bytes, i) || bytes.get(i + 1) == Some(&b'\'') {
            return (Vec::new(), i);
        }
        let (kind, mut range) = piece(bytes, i, false);
        match kind {
            _ if matches!(byte, b'`' | b'[') => {
                let close = if byte == b'[' { b']' } else { byte };
                range.end = find(bytes, i + 1, &[close]).unwrap_or(bytes.len());
                secret = is_secret_name(&bytes[i + 1..(range.end - 1).max(i + 1)]);
            }
            Piece::Quoted => {
                secret = is_secret_name(&bytes[i + 1..(range.end - 1).max(i + 1)]);
            }
            Piece::Word | Piece::Number => {
                // `app$users`: inside a name, a `$` is of it.
                range.end += bytes[range.end..]
                    .iter()
                    .take_while(|b| is_word(**b) || !b.is_ascii() || **b == b'$')
                    .count();
                let word = &bytes[range.clone()];
                if !inside && (word == b"insert" || (word == b"into" && into)) {
                    return (Vec::new(), i);
                }
                into |= word == b"into";
                secret = is_secret_name(word);
            }
            Piece::Sign if byte == b'(' && !inside => inside = true,
            Piece::Sign if matches!(byte, b',' | b')') && inside => {
                columns.push(std::mem::take(&mut secret));
                if byte == b')' {
                    return (columns, i + 1);
                }
            }
            Piece::Sign if matches!(byte, b'.' | b'#') => {}
            Piece::Text(_) | Piece::Comment | Piece::Sign => return (Vec::new(), i),
        }
        i = skip_blank(bytes, range.end);
    }
    (Vec::new(), bytes.len())
}

/// `password`, `user_password`, `db-token`; not `passwords`.
fn is_secret_name(lower: &[u8]) -> bool {
    SECRET_WORDS.iter().any(|word| {
        lower
            .strip_suffix(word.as_bytes())
            .is_some_and(|before| !before.last().is_some_and(u8::is_ascii_alphanumeric))
    })
}

/// What to hide of the rows at `at`: the texts and numbers in the values of the `columns` that are
/// secret; and where the rows end. Nothing when a row has another number of values: it was not read
/// as the server does.
fn secret_values(
    bytes: &[u8],
    at: usize,
    columns: &[bool],
    escapes: bool,
) -> Option<(Vec<Range<usize>>, usize)> {
    let mut values = Vec::new();
    let mut i = skip_blank(bytes, at);
    loop {
        if bytes.get(i) != Some(&b'(') {
            return None;
        }
        i += 1;
        let mut column = 0;
        let mut depth = 0usize;
        // A `"…"` that is the whole value is a text (MySQL); in a longer one it is a name.
        let mut alone: Option<Range<usize>> = None;
        let mut pieces = 0;
        loop {
            i = skip_spaces(bytes, i);
            let byte = *bytes.get(i)?;
            let (kind, range) = piece(bytes, i, escapes);
            i = range.end;
            if kind == Piece::Comment {
                continue;
            }
            if depth == 0 && matches!(byte, b',' | b')') {
                let secret = *columns.get(column)?;
                if let Some(text) = alone.take()
                    && secret
                    && pieces == 1
                    && text.len() > 2
                {
                    values.push(text);
                }
                pieces = 0;
                column += 1;
                if byte == b')' {
                    break;
                }
                continue;
            }
            pieces += 1;
            // The statement is inside a text, `exec('insert … values (\'\'x\'\')')`: `''` opens and
            // closes its own texts.
            if kind == Piece::Text(true) && byte != b'$' && opens_doubled(bytes, i) {
                let end = find(bytes, i, b"''")?;
                if *columns.get(column)? {
                    // One quote of each two stays, beside the mask's own.
                    values.push(i - 1..end - 1);
                }
                i = end;
                continue;
            }
            match kind {
                Piece::Text(false) | Piece::Number if *columns.get(column)? => values.push(range),
                Piece::Quoted => alone = Some(range),
                Piece::Sign if matches!(byte, b'(' | b'[' | b'{') => depth += 1,
                Piece::Sign if matches!(byte, b')' | b']' | b'}') => {
                    depth = depth.saturating_sub(1);
                }
                _ => {}
            }
        }
        if column != columns.len() {
            return None;
        }
        let next = skip_blank(bytes, i);
        if bytes.get(next) != Some(&b',') {
            return Some((values, i));
        }
        i = skip_blank(bytes, next + 1);
    }
}

/// Whether a text goes on right after the `''` that ends at `at`: none of what may follow an empty
/// one is there.
fn opens_doubled(bytes: &[u8], at: usize) -> bool {
    let rest = bytes.get(at..).unwrap_or_default();
    rest.first()
        .is_some_and(|b| !is_sql_whitespace(*b) && !b",)]}+".contains(b))
        && !["::", "||", "--", "/*"]
            .iter()
            .any(|sign| rest.starts_with(sign.as_bytes()))
}

/// End of a sensitive keyword or the whitespace-flexible `IDENTIFIED BY` phrase.
fn sensitive_word_end(lower: &[u8], bytes: &[u8], start: usize) -> Option<usize> {
    if start > 0 && bytes[start - 1].is_ascii_alphanumeric() {
        return None;
    }
    let tail = &lower[start..];
    for word in SECRET_WORDS {
        let end = if word == "identified by" {
            let identified = b"identified";
            if !tail.starts_with(identified) {
                continue;
            }
            let mut cursor = start + identified.len();
            if cursor >= bytes.len() || !is_sql_whitespace(bytes[cursor]) {
                continue;
            }
            while cursor < bytes.len() && is_sql_whitespace(bytes[cursor]) {
                cursor += 1;
            }
            if !lower[cursor..].starts_with(b"by") {
                continue;
            }
            cursor + 2
        } else {
            if !tail.starts_with(word.as_bytes()) {
                continue;
            }
            start + word.len()
        };
        if !bytes.get(end).copied().is_some_and(is_word) {
            return Some(end);
        }
    }
    None
}

fn is_sql_whitespace(byte: u8) -> bool {
    byte.is_ascii_whitespace() || byte == b'\x0b'
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// A value written as text after a secret's name.
pub(crate) struct NamedText {
    /// What is between its quotes.
    pub inside: Range<usize>,
    /// Where what follows its closing quote starts, or the text's end without one.
    pub end: usize,
}

/// What follows a secret's name.
pub(crate) struct AfterName {
    /// The name was in quotes, which it closes.
    pub quoted: bool,
    /// Where the value starts, after a `:` or `=`.
    pub value: usize,
}

/// The run of backslashes at `at` and the quote after it: how many there are, and the quote.
fn quote_at(bytes: &[u8], at: usize) -> Option<(usize, u8)> {
    let slashes = bytes[at.min(bytes.len())..]
        .iter()
        .take_while(|b| **b == b'\\')
        .count();
    let quote = *bytes.get(at + slashes)?;
    matches!(quote, b'\'' | b'"').then_some((slashes, quote))
}

/// Reads on after a name that is at `name`: the quote that closes one in quotes, and the `:` or
/// `=` before its value. A `::` is a cast.
pub(crate) fn after_name(text: &str, name: Range<usize>) -> Option<AfterName> {
    let bytes = text.as_bytes();
    // A name with spaces, `"the password": …`, starts further back than it was read.
    let quote = quote_at(bytes, name.end).map(|(slashes, _)| slashes + 1);
    let closing = closes_name(bytes, &name);
    let at = skip_spaces(bytes, name.end + quote.unwrap_or(0));
    let separator = *bytes.get(at)?;
    if quote.is_some() && closing.is_none() && separator != b':' {
        return None;
    }
    if !matches!(separator, b':' | b'=') || (separator == b':' && bytes.get(at + 1) == Some(&b':'))
    {
        return None;
    }
    Some(AfterName {
        quoted: quote.is_some(),
        value: skip_spaces(bytes, at + 1),
    })
}

/// How long the quote that closes the name at `name` is, with its backslashes, when the same one
/// opens it.
fn closes_name(bytes: &[u8], name: &Range<usize>) -> Option<usize> {
    let (slashes, quote) = quote_at(bytes, name.end)?;
    (name.start > 0 && bytes[name.start - 1] == quote).then_some(slashes + 1)
}

/// The text in quotes that starts at `at`, also inside a `Some(…)`. Its quotes may be escaped, once
/// or more, as in a JSON inside another: a quote within it has more backslashes than they do. SQL
/// doubles one instead.
pub(crate) fn quoted_text(text: &str, at: usize) -> Option<NamedText> {
    let bytes = text.as_bytes();
    let at = if text.get(at..)?.starts_with("Some(") {
        at + "Some(".len()
    } else {
        at
    };
    let (depth, quote) = quote_at(bytes, at)?;
    let start = at + depth + 1;
    let mut i = start;
    while i < bytes.len() {
        let slashes = bytes[i..].iter().take_while(|b| **b == b'\\').count();
        let here = i + slashes;
        if bytes.get(here) != Some(&quote) {
            i = here + 1;
            continue;
        }
        // Each level of escaping doubles the backslashes and adds one before the quote.
        if slashes >= depth && ((slashes - depth) / (depth + 1)) % 2 == 1 {
            i = here + 1;
            continue;
        }
        if depth == 0 && bytes.get(here + 1) == Some(&quote) {
            i = here + 2;
            continue;
        }
        return Some(NamedText {
            inside: start..here - slashes.min(depth),
            end: here + 1,
        });
    }
    Some(NamedText {
        inside: start.min(bytes.len())..bytes.len(),
        end: bytes.len(),
    })
}

/// The options after an address whose value is a secret.
const NAMED_IN_AN_ADDRESS: [&str; 6] = [
    "password=",
    "passwd=",
    "pwd=",
    "secret=",
    "token=",
    "passphrase=",
];

/// `scheme://user:password@host` → `scheme://user:***@host`. The user stays: who connected is what
/// an audit is for.
fn redact_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for place in crate::addresses::credentials(text, "'\"/)") {
        if place.start < copied {
            continue;
        }
        if let Some(colon) = text[place.clone()].find(':') {
            out.push_str(&text[copied..=place.start + colon]);
            out.push_str("***");
            copied = place.end;
            // `host:1433;password=p@ss`: the `@` is the password's, and so is what follows it.
            let hidden = text[place.clone()].to_ascii_lowercase();
            if NAMED_IN_AN_ADDRESS.iter().any(|name| hidden.contains(name)) {
                copied += text[copied..]
                    .find(|c: char| c.is_whitespace() || ";&,'\"".contains(c))
                    .unwrap_or(text.len() - copied);
            }
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// An entry as the app shows it: secrets masked in its statement and detail.
pub fn redacted(entry: &AuditEntry) -> AuditEntry {
    AuditEntry {
        statement: redact_secrets(&entry.statement),
        detail: entry.detail.as_deref().map(redact_secrets),
        ..entry.clone()
    }
}

/// How an entry ended, in the page's words.
pub fn status(decision: Decision) -> &'static str {
    match decision {
        Decision::Executed => "ok",
        Decision::Failed => "error",
        Decision::Rejected => "refused",
        Decision::Cleared => "cleared",
        Decision::Unknown => "unknown",
    }
}

/// What kind of call an entry records (SDB-32), read from its tool so the Activity tab can say
/// "read", "write" or "catalog" beside how it ended: a refused write then reads as one at a
/// glance. An entry without a tool (written before 0.7, or the log being cleared) or with one
/// this build does not know is `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditAction {
    /// A statement that only reads: `run_query`, `explain_query`.
    Read,
    /// A statement that may write: `execute_write`.
    Write,
    /// A look at the catalog or the connections, no statement of the agent's:
    /// `list_connections`, `list_objects`, `describe_table`, `search_schema`.
    Catalog,
    Unknown,
}

/// The kind of call `tool` makes.
pub fn action(tool: Option<&str>) -> AuditAction {
    match tool {
        Some("run_query" | "explain_query") => AuditAction::Read,
        Some("execute_write") => AuditAction::Write,
        Some("list_connections" | "list_objects" | "describe_table" | "search_schema") => {
            AuditAction::Catalog
        }
        Some(_) | None => AuditAction::Unknown,
    }
}

/// `YYYY-MM-DDTHH:MM:SS.mmmZ`.
pub fn iso_time(at_ms: i64) -> String {
    let secs = at_ms.div_euclid(1000);
    let ms = at_ms.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let s = secs.rem_euclid(86_400);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{ms:03}Z",
        s / 3600,
        s % 3600 / 60,
        s % 60
    )
}

/// The formats of an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditFormat {
    Csv,
    Json,
}

/// A CSV field: quoted when it must be, and never read as a formula by a spreadsheet (a
/// statement written by an agent is untrusted).
fn csv_field(text: &str) -> String {
    let guarded = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text.to_string()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

/// Writes `entries` (already redacted by the caller or not: they are redacted here) to `out`.
pub fn write_audit(
    entries: &[AuditEntry],
    format: AuditFormat,
    out: &mut impl Write,
) -> std::io::Result<()> {
    match format {
        AuditFormat::Csv => {
            writeln!(
                out,
                "time,session,client,connection,tool,statement,status,rows,duration_ms,detail,folder,database"
            )?;
            for entry in entries.iter().map(redacted) {
                let fields = [
                    iso_time(entry.at_ms),
                    entry.session.clone().unwrap_or_default(),
                    entry.client.clone(),
                    entry.connection.clone(),
                    entry.tool.clone().unwrap_or_default(),
                    entry.statement.clone(),
                    status(entry.decision).to_string(),
                    entry.rows.map(|n| n.to_string()).unwrap_or_default(),
                    entry.duration_ms.map(|n| n.to_string()).unwrap_or_default(),
                    entry.detail.clone().unwrap_or_default(),
                    // The connection's folder (ADR-075); empty for a personal connection and
                    // for entries written before 0.17.
                    entry.folder.clone().unwrap_or_default(),
                    // The database the statement ran in (SDB-32); empty where the engine has
                    // none to tell apart from the connection, and before 0.18.
                    entry.database.clone().unwrap_or_default(),
                ];
                let line = fields
                    .iter()
                    .map(|f| csv_field(f))
                    .collect::<Vec<_>>()
                    .join(",");
                writeln!(out, "{line}")?;
            }
        }
        AuditFormat::Json => {
            let items: Vec<serde_json::Value> = entries
                .iter()
                .map(redacted)
                .map(|e| {
                    serde_json::json!({
                        "time": iso_time(e.at_ms),
                        "session": e.session,
                        "client": e.client,
                        "connection": e.connection,
                        "tool": e.tool,
                        "statement": e.statement,
                        "status": status(e.decision),
                        "rows": e.rows,
                        "duration_ms": e.duration_ms,
                        "detail": e.detail,
                        "folder": e.folder,
                        "database": e.database,
                    })
                })
                .collect();
            serde_json::to_writer_pretty(&mut *out, &items)?;
            writeln!(out)?;
        }
    }
    Ok(())
}

/// Writes `entries` to the file at `path`, through a uniquely named file beside it renamed over
/// it at the end (`atomic_file::AtomicWriter`: the old file's mode is kept and a symbolic
/// link stays a link).
pub fn export_audit(
    entries: &[AuditEntry],
    format: AuditFormat,
    path: &Path,
) -> std::io::Result<()> {
    let file = AtomicWriter::create(path, NewFileMode::Default)?;
    let mut out = std::io::BufWriter::new(file);
    write_audit(entries, format, &mut out)?;
    out.into_inner().map_err(|e| e.into_error())?.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_in_statements_are_masked() {
        for (sql, expect) in [
            (
                "alter user bob password 'hunter2'",
                "alter user bob password '***'",
            ),
            (
                "CREATE USER x IDENTIFIED BY \"s3cr3t\"",
                "CREATE USER x IDENTIFIED BY '***'",
            ),
            (
                "CREATE USER x PASSWORD\n'line-feed-secret'",
                "CREATE USER x PASSWORD\n'***'",
            ),
            (
                "CREATE USER x PASSWORD\x0b'vertical-tab-secret'",
                "CREATE USER x PASSWORD\x0b'***'",
            ),
            (
                "CREATE USER x PASSWORD\t= \x0c'form-feed-secret'",
                "CREATE USER x PASSWORD\t= \x0c'***'",
            ),
            (
                "CREATE USER x PASSWORD\r\n=\r\nN'crlf-secret'",
                "CREATE USER x PASSWORD\r\n=\r\nN'***'",
            ),
            (
                "CREATE USER x IDENTIFIED\r\nBY\n'identified-secret'",
                "CREATE USER x IDENTIFIED\r\nBY\n'***'",
            ),
            (
                "CREATE USER x IDENTIFIED\x0bBY\x0b'identified-vtab-secret'",
                "CREATE USER x IDENTIFIED\x0bBY\x0b'***'",
            ),
            (
                "create user y with password = 'it''s'",
                "create user y with password = '***'",
            ),
            (
                "select * from dblink('postgres://admin:topsecret@db/prod', 'select 1')",
                "select * from dblink('postgres://admin:***@db/prod', 'select 1')",
            ),
            (
                "create secret s (token 'abc')",
                "create secret s (token '***')",
            ),
            (
                "insert into t (passwords) values ('kept')",
                "insert into t (passwords) values ('kept')",
            ),
            ("select password from users", "select password from users"),
            ("select 'x' -- nothing", "select 'x' -- nothing"),
            ("password '", "password '***'"),
            (
                "CREATE LOGIN [a] WITH PASSWORD = N'Top''secret', CHECK_POLICY = OFF",
                "CREATE LOGIN [a] WITH PASSWORD = N'***', CHECK_POLICY = OFF",
            ),
            (
                r"ALTER ROLE a PASSWORD E'it\'s secret' VALID UNTIL 'infinity'",
                "ALTER ROLE a PASSWORD E'***' VALID UNTIL 'infinity'",
            ),
            (
                r#"db.createUser({user: "app", pwd: "hunter2", roles: []})"#,
                r#"db.createUser({user: "app", pwd: "***", roles: []})"#,
            ),
            (
                r#"insert into c values ('{"password" : "a\"b, c", "n": 1}')"#,
                r#"insert into c values ('{"password" : "***", "n": 1}')"#,
            ),
            (
                r#"{"body":"{\"token\":\"a\\\"b\\\\\",\"n\":1}"}"#,
                r#"{"body":"{\"token\":\"***\",\"n\":1}"}"#,
            ),
            (
                r#"{"token":"","user":"kept"}"#,
                r#"{"token":"","user":"kept"}"#,
            ),
            (
                r#"where "password" = N'x' and "token" = 'y'"#,
                r#"where "password" = N'***' and "token" = '***'"#,
            ),
            (
                r#"select "password", "token" from "users" where a = 'kept'"#,
                r#"select "password", "token" from "users" where a = 'kept'"#,
            ),
            (
                "select password::text, 'kept' from users where token = :t and a = 'kept'",
                "select password::text, 'kept' from users where token = :t and a = 'kept'",
            ),
            (
                "SELECT url('http://es1:9200,http://user:pw@es2:9200')",
                "SELECT url('http://es1:9200,http://user:***@es2:9200')",
            ),
            (
                "SELECT url('http://a:pa@es1:9200;http://b:p#b?@es2:9200/x')",
                "SELECT url('http://a:***@es1:9200;http://b:***@es2:9200/x')",
            ),
            (
                r#"{"u":"https:\/\/user:pw@host\/x"}"#,
                r#"{"u":"https:\/\/user:***@host\/x"}"#,
            ),
            ("password = name", "password = name"),
            (
                "select 'Token: ' || token from t where a = 'b'",
                "select 'Token: ' || token from t where a = 'b'",
            ),
            (
                "insert into labels (es, en) values ('x:', 'Password:'), ('Usuario:', 'User:')",
                "insert into labels (es, en) values ('x:', 'Password:'), ('Usuario:', 'User:')",
            ),
            (
                "it can't open {pwd: 'x'}, password: 'a''b' c",
                "it can't open {pwd: '***'}, password: '***' c",
            ),
            (
                r#"insert into "users" ("name", "password") values ('ann', 'x'), ('it''s (', null)"#,
                r#"insert into "users" ("name", "password") values ('ann', '***'), ('it''s (', null)"#,
            ),
            (
                "insert into u (user_password, n) values (crypt('x', f(1, 2)), 'kept')",
                "insert into u (user_password, n) values (crypt('***', f('***', '***')), 'kept')",
            ),
            (
                r"insert into u (n, token) values ('it\'s', 'x, y')",
                r"insert into u (n, token) values ('it\'s', '***')",
            ),
            (
                "insert into u (n, token) values ('a', 'b', 'x')",
                "insert into u (n, token) values ***",
            ),
            (
                "insert into s (n, token) values (1, new.token), (2, $2), (3, ?), (4, @t), (5, md5(random()::text)), (6, (select token from t)), (7, true), (8, '')",
                "insert into s (n, token) values (1, new.token), (2, $2), (3, ?), (4, @t), (5, md5(random()::text)), (6, (select token from t)), (7, true), (8, '')",
            ),
            (
                "insert into s (n, /* it's */ token) values /* don't */ ($$it's$$, 'x' -- can't\n), ($a$'$a$, $$y$$)",
                "insert into s (n, /* it's */ token) values /* don't */ ($$it's$$, '***' -- can't\n), ($a$'$a$, '***')",
            ),
            (
                r#"insert "t" ("id", "token") values (1, N'x'), (2, "y"), (3, 98765)"#,
                r#"insert "t" ("id", "token") values (1, N'***'), (2, '***'), (3, '***')"#,
            ),
            (
                r#"select dblink_exec('dbname=x', 'insert into "users" ("id", "password") values (7, ''x'')')"#,
                r#"select dblink_exec('dbname=x', 'insert into "users" ("id", "password") values (7, ''***'')')"#,
            ),
            (
                "exec sp_executesql N'insert into u (n, password, a) values (N''a, b'', N''x, (y'', 1), (''c'', ''it''''s'', ''kept'')'",
                "exec sp_executesql N'insert into u (n, password, a) values (N''a, b'', N''***'', 1), (''c'', ''***''''***'', ''kept'')'",
            ),
            (
                "insert into u (n, password) values ('' || 'a', ''::text), (''||n, ''||'x')",
                "insert into u (n, password) values ('' || 'a', ''::text), (''||n, ''||'***')",
            ),
            (
                "insert into app$users (id, a$b, c$d$, password) values (1, 2, 'kept', 'x')",
                "insert into app$users (id, a$b, c$d$, password) values (1, 2, 'kept', '***')",
            ),
            (
                "when not matched then insert (n, token) overriding system value values ('a', 'x')",
                "when not matched then insert (n, token) overriding system value values ('a', '***')",
            ),
            (
                "replace into [t] ([n], [token]) values ('a', 'x'); select 'kept'",
                "replace into [t] ([n], [token]) values ('a', '***'); select 'kept'",
            ),
            (
                "where password <> '' and a = 'kept'",
                "where password <> '' and a = 'kept'",
            ),
            (
                r#""password" = hashbytes('SHA2_256', 'x') and a = 'kept'"#,
                r#""password" = hashbytes('***', '***') and a = 'kept'"#,
            ),
            (
                "set password = 'salt' || 'x'::text || lower(n), a = 'kept'",
                "set password = '***' || '***'::text || lower(n), a = 'kept'",
            ),
            (
                r#""password" = encode(digest('x', 'sha256'), 'hex'), a = 'kept'"#,
                r#""password" = encode(digest('***', '***'), '***'), a = 'kept'"#,
            ),
            (
                r#""token"::text = 'x' or lower("token") = 'y' or token = any(array['z']) or a = 'kept'"#,
                r#""token"::text = '***' or lower("token") = '***' or token = any(array['***']) or a = 'kept'"#,
            ),
            (
                "token ~ 'x' or token >= 'y' or token between 'v' and 'w' or token is distinct from 'z' and a = 'kept'",
                "token ~ '***' or token >= '***' or token between '***' and '***' or token is distinct from '***' and a = 'kept'",
            ),
            (
                r#"token := 'x'; "token" /* c */ = -- d
 'y' or token similar to 'z' or a = 'kept'"#,
                r#"token := '***'; "token" /* c */ = -- d
 '***' or token similar to '***' or a = 'kept'"#,
            ),
            (
                r#"create table t ("token" varchar(20) not null default 'x', a text default 'kept')"#,
                r#"create table t ("token" varchar(20) not null default '***', a text default 'kept')"#,
            ),
            (
                "token in (select t from s where a = 'kept') and length(token) = 32",
                "token in (select t from s where a = 'kept') and length(token) = 32",
            ),
            (
                r#"where "token" in ('x', 'y') and token not in ('z') and n in ('kept')"#,
                r#"where "token" in ('***', '***') and token not in ('***') and n in ('kept')"#,
            ),
            (
                r#"where "token" like 'x' or token <> 'y' or pwd = crypt('z', pwd)"#,
                r#"where "token" like '***' or token <> '***' or pwd = crypt('***', pwd)"#,
            ),
            (
                r#"{"password": 98765, "x-auth-token":"a", "db.password":"b", "access_token":"c"}"#,
                r#"{"password": ***, "x-auth-token":"***", "db.password":"***", "access_token":"***"}"#,
            ),
            (r#"{"the password": "x"}"#, r#"{"the password": "***"}"#),
            (
                r#"select token::"char" from t"#,
                r#"select token::"char" from t"#,
            ),
            ("access_token = 'kept'", "access_token = 'kept'"),
            ("at http://u:p@ss@h/x", "at http://u:***@h/x"),
            (
                "(http://h:80)@kept http://h:80/a@kept http://@h:80",
                "(http://h:80)@kept http://h:80/a@kept http://@h:80",
            ),
            (
                "jdbc:sqlserver://h:1433;user=sa;password=p@x;encrypt=true",
                "jdbc:sqlserver://h:***;encrypt=true",
            ),
            ("password = n", "password = n"),
            (
                "select 'ñandú' where pwd = 'clave'",
                "select 'ñandú' where pwd = '***'",
            ),
        ] {
            assert_eq!(redact_secrets(sql), expect, "{sql}");
            // What is masked is masked again when it is read.
            assert_eq!(redact_secrets(expect), expect, "{sql}");
        }
    }

    /// The time to mask a text grows with its size, not with its square.
    #[test]
    fn a_long_odd_text_is_masked_in_a_moment() {
        for piece in [
            "token-",
            "token_",
            "\"password\":{",
            "password:",
            "password ",
            "insert into [",
            "insert into t (token) values (",
            "http://",
            "token in (",
            "pwd=f(",
            "'",
            "\\",
            "into ",
            "insert ",
            "insert x into ",
            "insert --",
            "insert /*",
            "insert into t (token) --",
            "insert into t (token) values ('",
            "insert into \"",
            "password=--",
            "password=a||",
            "token=(token=(",
            "passwordé",
            "token::",
            "token /* a */ ",
            "token text ",
            "token--",
            "token/*",
            "token=/*",
            "token)",
            "token between ",
            "$",
            "$a$",
            "$token",
            "into a$",
            "into a$b$ ",
            "into $a",
            "password='x'||",
        ] {
            for end in ["", ";", "'", ")", "\n"] {
                masked_in_a_moment(piece, &(piece.repeat(300_000 / piece.len()) + end));
            }
        }
        // Each opens another text, and one inside another with more after it.
        for word in ["into", "insert"] {
            let text: String = (0..20_000).map(|n| format!("{word} $a{n}$ ")).collect();
            masked_in_a_moment(word, &text);
        }
        let nested = "token=f(".repeat(20_000) + &")".repeat(20_000) + &"||a".repeat(40_000);
        masked_in_a_moment("nested", &nested);
    }

    fn masked_in_a_moment(shape: &str, text: &str) {
        let started = std::time::Instant::now();
        let _ = crate::app_log::scrub(text);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{shape}: {:?}",
            started.elapsed()
        );
    }

    fn entry(statement: &str, decision: Decision) -> AuditEntry {
        AuditEntry {
            at_ms: 1_762_550_000_123,
            session: Some("s1".into()),
            tool: Some("run_query".into()),
            rows: Some(2),
            duration_ms: Some(5),
            detail: Some("note, with \"quotes\"".into()),
            ..AuditEntry::now("claude-code", "~/shop", statement, decision)
        }
    }

    #[test]
    fn csv_is_quoted_never_a_formula_and_masks_secrets() {
        let mut out = Vec::new();
        write_audit(
            &[
                entry("select 1,\n2", Decision::Executed),
                entry("=HYPERLINK(\"http://x\")", Decision::Rejected),
                entry("alter user a password 'p'", Decision::Failed),
            ],
            AuditFormat::Csv,
            &mut out,
        )
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        let mut lines = text.split("\r\n").flat_map(|l| l.split('\n'));
        assert_eq!(
            lines.next(),
            Some(
                "time,session,client,connection,tool,statement,status,rows,duration_ms,detail,folder,database"
            )
        );
        assert!(
            text.contains("2025-11-07T21:13:20.123Z,s1,claude-code,~/shop,run_query,\"select 1,\n2\",ok,2,5,\"note, with \"\"quotes\"\"\",,\n"),
            "{text}"
        );
        assert!(
            text.contains(",\"'=HYPERLINK(\"\"http://x\"\")\",refused,"),
            "{text}"
        );
        assert!(
            text.contains(",alter user a password '***',error,"),
            "{text}"
        );
        assert!(!text.contains("'p'"));
    }

    #[test]
    fn csv_and_json_exports_mask_multiline_sql_secrets() {
        let statement = "CREATE USER x IDENTIFIED\r\nBY\n'multiline-secret'";
        for format in [AuditFormat::Csv, AuditFormat::Json] {
            let mut out = Vec::new();
            write_audit(&[entry(statement, Decision::Failed)], format, &mut out).unwrap();
            let exported = String::from_utf8(out).unwrap();
            assert!(!exported.contains("multiline-secret"), "{exported}");
            assert!(exported.contains("'***'"), "{exported}");
        }
    }

    #[test]
    fn json_export_reads_back() {
        let mut out = Vec::new();
        write_audit(
            &[entry("alter user a password 'p'", Decision::Rejected)],
            AuditFormat::Json,
            &mut out,
        )
        .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(parsed[0]["statement"], "alter user a password '***'");
        assert_eq!(parsed[0]["status"], "refused");
        assert_eq!(parsed[0]["time"], "2025-11-07T21:13:20.123Z");
        assert_eq!(parsed[0]["tool"], "run_query");
        assert_eq!(parsed[0]["folder"], serde_json::Value::Null);
    }

    #[test]
    fn both_exports_carry_the_folder() {
        // ADR-075: two folders' `prod/orders` are told apart in an export too.
        let of = |folder: &str| AuditEntry {
            folder: Some(folder.into()),
            ..entry("select 1", Decision::Executed)
        };
        let entries = [of("/work/service-a"), of("/work/service-b")];
        let mut csv = Vec::new();
        write_audit(&entries, AuditFormat::Csv, &mut csv).unwrap();
        let csv = String::from_utf8(csv).unwrap();
        assert!(
            csv.contains(",ok,2,5,\"note, with \"\"quotes\"\"\",/work/service-a,\n"),
            "{csv}"
        );
        assert!(csv.contains(",/work/service-b,\n"), "{csv}");
        let mut json = Vec::new();
        write_audit(&entries, AuditFormat::Json, &mut json).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(parsed[0]["folder"], "/work/service-a");
        assert_eq!(parsed[1]["folder"], "/work/service-b");
    }

    #[test]
    fn both_exports_carry_the_database() {
        // SDB-32: the database a statement ran in, empty where there is none.
        let sales = AuditEntry {
            database: Some("sales".into()),
            ..entry("select 1", Decision::Executed)
        };
        let none = entry("select 2", Decision::Executed);
        let mut csv = Vec::new();
        write_audit(&[sales.clone(), none.clone()], AuditFormat::Csv, &mut csv).unwrap();
        let csv = String::from_utf8(csv).unwrap();
        assert!(csv.contains(",select 1,ok,2,5,"), "{csv}");
        assert!(
            csv.contains("\"note, with \"\"quotes\"\"\",,sales\n"),
            "{csv}"
        );
        assert!(csv.ends_with("\"note, with \"\"quotes\"\"\",,\n"), "{csv}");
        let mut json = Vec::new();
        write_audit(&[sales, none], AuditFormat::Json, &mut json).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(parsed[0]["database"], "sales");
        assert_eq!(parsed[1]["database"], serde_json::Value::Null);
    }

    #[test]
    fn a_calls_action_comes_from_its_tool() {
        assert_eq!(action(Some("run_query")), AuditAction::Read);
        assert_eq!(action(Some("explain_query")), AuditAction::Read);
        assert_eq!(action(Some("execute_write")), AuditAction::Write);
        for tool in [
            "list_connections",
            "list_objects",
            "describe_table",
            "search_schema",
        ] {
            assert_eq!(action(Some(tool)), AuditAction::Catalog, "{tool}");
        }
        assert_eq!(action(None), AuditAction::Unknown);
        assert_eq!(
            action(Some("a_tool_from_a_later_version")),
            AuditAction::Unknown
        );
    }

    #[test]
    fn times_are_utc() {
        assert_eq!(iso_time(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_time(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }

    #[cfg(unix)]
    #[test]
    fn an_export_keeps_the_files_mode_and_writes_through_a_link() {
        let entries = [entry("select 1", Decision::Executed)];
        crate::test_files::assert_keeps_mode_and_links("audit", |path| {
            export_audit(&entries, AuditFormat::Csv, path).unwrap();
        });
    }

    // Unix: Windows may refuse a rename onto a file another rename is replacing that moment.
    #[cfg(unix)]
    #[test]
    fn two_exports_to_one_file_at_once_both_succeed() {
        let dir = std::env::temp_dir().join(format!("spelaion-audit-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("audit.json");
        let entries: Vec<AuditEntry> = (0..2_000)
            .map(|n| entry(&format!("select {n}"), Decision::Executed))
            .collect();
        let mut expected = Vec::new();
        write_audit(&entries, AuditFormat::Json, &mut expected).unwrap();
        for _ in 0..10 {
            let start = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                let runs: Vec<_> = (0..2)
                    .map(|_| {
                        scope.spawn(|| {
                            start.wait();
                            export_audit(&entries, AuditFormat::Json, &path)
                        })
                    })
                    .collect();
                for run in runs {
                    run.join().unwrap().unwrap();
                }
            });
            assert_eq!(std::fs::read(&path).unwrap(), expected);
            let names: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
            assert_eq!(names.len(), 1, "a temporary file was left behind");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
