//! Firestore's language, as the core reads it (ADR-056, SDB-336): the query builder of
//! Firestore's own client libraries, a closed subset parsed here and never evaluated. Each
//! statement becomes the exact request the plugin sends to Firestore's REST API:
//!
//! - `collection("users").where("age", ">=", 18).orderBy("age", "desc").limit(50)` is
//!   `{"runQuery": {"parent": "projects/p/databases/d/documents", "structuredQuery": {…}}}`,
//!   the body of `:runQuery` with its parent;
//! - `collectionGroup("orders")` queries every collection of that name, at any depth;
//! - `doc("users/alice")` is `{"get": {"name": "projects/p/databases/d/documents/users/alice"}}`.
//!
//! What is read: an optional `db.` first; `collection(path)`, `collectionGroup(id)` or
//! `doc(path)`; then, for a query, `where(field, op, value)`, `orderBy(field[, "asc"|"desc"])`,
//! `limit(n)`, `offset(n)` and `select(field, …)` chained in any order; and an optional `get()`
//! last. Operators are the libraries' own: `==`, `!=`, `<`, `<=`, `>`, `>=`, `array-contains`,
//! `array-contains-any`, `in` and `not-in`. Values are JSON (strings also in single quotes) and
//! `timestamp("…")` and `ref("path")`. Everything else is refused with its position.
//!
//! Every statement is a read: nothing in this language writes. The guard reads the request,
//! not the text ([`request_class`]).

use serde_json::{Map, Value, json};
use spelaion_driver_api::{
    Dialect, ObjectInfo, ObjectKind, RequestClass, RequestError, StatementSpan,
};

/// Firestore's language.
#[derive(Debug, Clone, Copy, Default)]
pub struct FirestoreDialect;

impl Dialect for FirestoreDialect {
    fn name(&self) -> &'static str {
        "firestore"
    }

    fn split_statements(&self, script: &str) -> Vec<StatementSpan> {
        split(script)
    }

    /// A name as the language writes a string: what `collection(…)` takes.
    fn quote_identifier(&self, ident: &str) -> String {
        Value::String(ident.to_string()).to_string()
    }

    // SQL's parameters mean nothing here: a colon in a value or a path is never one.
    fn code_ranges(&self, _script: &str) -> Vec<std::ops::Range<usize>> {
        Vec::new()
    }

    fn reads_requests(&self) -> bool {
        true
    }

    fn to_request(&self, statement: &str, database: &str) -> Option<Result<Value, RequestError>> {
        Some(to_request(statement, database))
    }

    fn request_class(&self, request: &Value) -> RequestClass {
        request_class(request)
    }

    fn browse_statement(&self, object: &ObjectInfo) -> Option<String> {
        (object.kind == ObjectKind::Collection).then(|| browse_statement(&object.name))
    }
}

/// How many documents opening a collection shows: never the whole of it.
pub const BROWSE_LIMIT: u32 = 200;

/// The statement that shows a collection's first documents.
pub fn browse_statement(collection: &str) -> String {
    format!(
        "collection({}).limit({BROWSE_LIMIT})",
        Value::String(collection.to_string())
    )
}

/// What the guard makes of a request [`to_request`] wrote: every one of them reads. Anything
/// else is unknown, never a read.
pub fn request_class(request: &Value) -> RequestClass {
    let Some(object) = request.as_object() else {
        return RequestClass::Unknown;
    };
    if object.len() != 1 {
        return RequestClass::Unknown;
    }
    match object.keys().next().map(String::as_str) {
        Some("runQuery") | Some("get") => RequestClass::Read,
        _ => RequestClass::Unknown,
    }
}

// ------------------------------------------------------------------------------ splitting

/// Where a string or a comment that starts at `i` ends, or `None` if none starts there.
fn skip_non_code(script: &str, i: usize) -> Option<usize> {
    let bytes = script.as_bytes();
    match bytes[i] {
        quote @ (b'"' | b'\'') => {
            let mut j = i + 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'\\' => j += 2,
                    c if c == quote => return Some(j + 1),
                    _ => j += 1,
                }
            }
            Some(bytes.len())
        }
        b'/' if bytes.get(i + 1) == Some(&b'/') => Some(
            script[i..]
                .find('\n')
                .map(|n| i + n + 1)
                .unwrap_or(bytes.len()),
        ),
        b'/' if bytes.get(i + 1) == Some(&b'*') => Some(
            script[i + 2..]
                .find("*/")
                .map(|n| i + 2 + n + 2)
                .unwrap_or(bytes.len()),
        ),
        _ => None,
    }
}

/// Statements end at a `;` outside brackets, strings and comments, or at the end of a line
/// whose brackets are all closed when the next line does not continue it (a line that starts
/// with `.` chains onto the one before).
fn split(script: &str) -> Vec<StatementSpan> {
    let bytes = script.as_bytes();
    let mut spans = Vec::new();
    let mut start = 0;
    let mut depth: i64 = 0;
    let mut i = 0;
    let push = |start: usize, end: usize, spans: &mut Vec<StatementSpan>| {
        if let Some(span) = trimmed(script, start, end) {
            spans.push(span);
        }
    };
    while i < bytes.len() {
        if let Some(next) = skip_non_code(script, i) {
            i = next;
            continue;
        }
        match bytes[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b';' if depth <= 0 => {
                push(start, i, &mut spans);
                start = i + 1;
                depth = 0;
            }
            b'\n' if depth <= 0 && !continues(script, i + 1) => {
                push(start, i, &mut spans);
                start = i + 1;
                depth = 0;
            }
            _ => {}
        }
        i += 1;
    }
    push(start, bytes.len(), &mut spans);
    spans
}

/// Whether the text from `from` continues the statement before it: its first code is `.`.
fn continues(script: &str, from: usize) -> bool {
    let bytes = script.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'/' if matches!(bytes.get(i + 1), Some(b'/') | Some(b'*')) => {
                i = skip_non_code(script, i).unwrap_or(bytes.len());
            }
            b'.' => return true,
            _ => return false,
        }
    }
    false
}

/// The span between `start` and `end` without the space and comments before it and the space
/// after it, `None` if it holds no code.
fn trimmed(script: &str, start: usize, end: usize) -> Option<StatementSpan> {
    let bytes = script.as_bytes();
    let mut first = start;
    while first < end {
        match bytes[first] {
            // White space by the one rule of every splitter (SDB-434).
            _ if crate::is_white_space_at(script, first) => first += 1,
            b'/' if matches!(bytes.get(first + 1), Some(b'/') | Some(b'*')) => {
                first = skip_non_code(script, first).unwrap_or(end).min(end);
            }
            _ => break,
        }
    }
    let text = &script[first..end];
    let trail = text.len() - text.trim_end().len();
    (first < end - trail).then(|| StatementSpan {
        start: first,
        end: end - trail,
    })
}

// ------------------------------------------------------------------------------- reading

/// The longest document or collection id Firestore takes, in bytes.
const MAX_ID: usize = 1500;

/// The canonical request of `statement`, against `database`
/// (`projects/<project>/databases/<database>`, as the session says it). What a statement is
/// does not depend on the database: a name that is not one (the guard reads statements without
/// a session) still gives the request, whose names its plugin then refuses, being outside the
/// connection's database.
pub fn to_request(statement: &str, database: &str) -> Result<Value, RequestError> {
    let root = documents_root(database).unwrap_or_else(|| format!("{database}/documents"));
    let mut parser = Parser {
        text: statement,
        pos: 0,
    };
    let request = parser.statement(&root)?;
    parser.skip_space();
    if parser.peek() == Some(b';') {
        parser.pos += 1;
        parser.skip_space();
    }
    if parser.pos < statement.len() {
        return Err(parser.error("something follows the end of the statement"));
    }
    Ok(request)
}

/// `projects/<p>/databases/<d>/documents`, from a database name that is exactly that shape.
fn documents_root(database: &str) -> Option<String> {
    let parts: Vec<&str> = database.split('/').collect();
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:()".contains(&b))
    };
    match parts.as_slice() {
        ["projects", project, "databases", name] if plain(project) && plain(name) => {
            Some(format!("{database}/documents"))
        }
        _ => None,
    }
}

fn error(position: usize, message: impl Into<String>) -> RequestError {
    RequestError {
        position,
        message: message.into(),
    }
}

/// The segments of a path below the database's documents, checked: none empty, no `.` or
/// `..`, no `__…__` id (Firestore reserves them), no control character, none too long.
fn segments(path: &str, at: usize) -> Result<Vec<&str>, RequestError> {
    if path.is_empty() {
        return Err(error(at, "the path is empty"));
    }
    let parts: Vec<&str> = path.split('/').collect();
    for part in &parts {
        if part.is_empty() {
            return Err(error(
                at,
                "a path has no empty segment (no leading, trailing or double /)",
            ));
        }
        if matches!(*part, "." | "..") {
            return Err(error(at, "a path has no . or .. segment"));
        }
        if part.len() > 4 && part.starts_with("__") && part.ends_with("__") {
            return Err(error(at, format!("{part:?} is an id Firestore reserves")));
        }
        if part.chars().any(char::is_control) {
            return Err(error(at, "a path has no control character"));
        }
        if part.len() > MAX_ID {
            return Err(error(at, format!("an id is at most {MAX_ID} bytes")));
        }
    }
    Ok(parts)
}

/// A collection's path: an odd number of segments.
fn collection_path(path: &str, at: usize) -> Result<Vec<&str>, RequestError> {
    let parts = segments(path, at)?;
    if parts.len() % 2 == 0 {
        return Err(error(
            at,
            "a collection's path has an odd number of segments (users, users/alice/orders)",
        ));
    }
    Ok(parts)
}

/// A document's path: an even number of segments.
fn document_path(path: &str, at: usize) -> Result<Vec<&str>, RequestError> {
    let parts = segments(path, at)?;
    if parts.len() % 2 == 1 {
        return Err(error(
            at,
            "a document's path has an even number of segments (users/alice)",
        ));
    }
    Ok(parts)
}

/// Firestore's field path from what was written: dotted segments, each a plain name or one in
/// backticks; a segment that is neither is put in backticks.
fn field_path(text: &str, at: usize) -> Result<String, RequestError> {
    if text.is_empty() {
        return Err(error(at, "a field's name is empty"));
    }
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    loop {
        if bytes.get(i) == Some(&b'`') {
            // A quoted segment, kept as written: `a.b`, with \` and \\ inside.
            let start = i;
            i += 1;
            loop {
                match bytes.get(i) {
                    None => return Err(error(at, "a field's backtick is not closed")),
                    Some(b'\\') => {
                        if !matches!(bytes.get(i + 1), Some(b'`') | Some(b'\\')) {
                            return Err(error(
                                at,
                                "only \\` and \\\\ are escapes in a field's backticks",
                            ));
                        }
                        i += 2;
                    }
                    Some(b'`') => {
                        i += 1;
                        break;
                    }
                    Some(_) => i += 1,
                }
            }
            if i == start + 2 {
                return Err(error(at, "a field's segment is empty"));
            }
            out.push(text[start..i].to_string());
        } else {
            let end = text[i..].find('.').map(|n| i + n).unwrap_or(text.len());
            let segment = &text[i..end];
            if segment.is_empty() {
                return Err(error(at, "a field's segment is empty"));
            }
            if segment.contains('`') {
                return Err(error(at, "a backtick only opens a field's segment"));
            }
            let plain = segment
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_');
            out.push(if plain {
                segment.to_string()
            } else {
                format!("`{}`", segment.replace('\\', "\\\\").replace('`', "\\`"))
            });
            i = end;
        }
        match bytes.get(i) {
            None => break,
            Some(b'.') => {
                i += 1;
                if i == bytes.len() {
                    return Err(error(at, "a field's segment is empty"));
                }
            }
            Some(_) => return Err(error(at, "a field's segments are separated by .")),
        }
    }
    Ok(out.join("."))
}

/// A literal as it was written, before it becomes a Firestore value.
#[derive(Debug, Clone)]
enum Literal {
    Null,
    Bool(bool),
    Integer(i64),
    Double(f64),
    String(String),
    Array(Vec<Literal>),
    Map(Vec<(String, Literal)>),
    Timestamp(String),
    Reference(String),
}

impl Literal {
    /// Firestore's REST form of this value; `root` turns a `ref(…)` into a document's name.
    fn value(&self, root: &str) -> Value {
        match self {
            Literal::Null => json!({"nullValue": null}),
            Literal::Bool(b) => json!({"booleanValue": b}),
            // Firestore's REST API writes 64-bit integers as strings.
            Literal::Integer(i) => json!({"integerValue": i.to_string()}),
            Literal::Double(d) => json!({"doubleValue": d}),
            Literal::String(s) => json!({"stringValue": s}),
            Literal::Array(items) => json!({"arrayValue": {
                "values": items.iter().map(|item| item.value(root)).collect::<Vec<_>>()
            }}),
            Literal::Map(entries) => {
                let mut fields = Map::new();
                for (key, item) in entries {
                    fields.insert(key.clone(), item.value(root));
                }
                json!({"mapValue": {"fields": fields}})
            }
            Literal::Timestamp(t) => json!({"timestampValue": t}),
            Literal::Reference(path) => json!({"referenceValue": format!("{root}/{path}")}),
        }
    }
}

/// What a query is about.
enum Source {
    /// `collection(path)`: its parent document's path (empty for a root collection) and its id.
    Collection { parent: Vec<String>, id: String },
    /// `collectionGroup(id)`.
    Group { id: String },
}

struct Parser<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn error(&self, message: impl Into<String>) -> RequestError {
        error(self.pos, message)
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.pos).copied()
    }

    fn skip_space(&mut self) {
        let bytes = self.text.as_bytes();
        while self.pos < bytes.len() {
            match bytes[self.pos] {
                b'/' if matches!(bytes.get(self.pos + 1), Some(b'/') | Some(b'*')) => {
                    self.pos = skip_non_code(self.text, self.pos).unwrap_or(bytes.len());
                }
                _ if crate::is_white_space_at(self.text, self.pos) => {
                    self.pos += self.text[self.pos..]
                        .chars()
                        .next()
                        .map(char::len_utf8)
                        .unwrap_or(1);
                }
                _ => break,
            }
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), RequestError> {
        self.skip_space();
        if self.peek() == Some(byte) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error(format!("expected `{}`", byte as char)))
        }
    }

    /// A name: letters, digits and `_`, starting with a letter or `_`.
    fn word(&mut self) -> Option<&'a str> {
        self.skip_space();
        let bytes = self.text.as_bytes();
        let start = self.pos;
        if !bytes
            .get(start)
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        {
            return None;
        }
        let mut end = start;
        while bytes
            .get(end)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            end += 1;
        }
        self.pos = end;
        Some(&self.text[start..end])
    }

    /// A method call's name and its opening bracket: `name(`.
    fn call(&mut self) -> Result<(&'a str, usize), RequestError> {
        self.skip_space();
        let at = self.pos;
        let name = self
            .word()
            .ok_or_else(|| error(at, "expected collection(…), collectionGroup(…) or doc(…)"))?;
        self.expect(b'(')?;
        Ok((name, at))
    }

    /// The end of a call's arguments: `)`, or `,` and the next one.
    fn more_arguments(&mut self) -> Result<bool, RequestError> {
        self.skip_space();
        match self.peek() {
            Some(b',') => {
                self.pos += 1;
                Ok(true)
            }
            Some(b')') => {
                self.pos += 1;
                Ok(false)
            }
            _ => Err(self.error("expected `,` or `)`")),
        }
    }

    fn statement(&mut self, root: &str) -> Result<Value, RequestError> {
        // `db.collection(…)`, as the namespaced libraries write it: `db` is no call.
        self.skip_space();
        let start = self.pos;
        if self.word() == Some("db") {
            self.expect(b'.')?;
        } else {
            self.pos = start;
        }
        let (name, at) = self.call()?;
        match name {
            "doc" => {
                let (path, path_at) = self.string_argument()?;
                self.expect(b')')?;
                document_path(&path, path_at)?;
                self.optional_get()?;
                Ok(json!({"get": {"name": format!("{root}/{path}")}}))
            }
            "collection" => {
                let (path, path_at) = self.string_argument()?;
                self.expect(b')')?;
                let mut parts: Vec<String> = collection_path(&path, path_at)?
                    .into_iter()
                    .map(str::to_string)
                    .collect();
                let id = parts.pop().expect("a path has a segment");
                self.query(root, Source::Collection { parent: parts, id })
            }
            "collectionGroup" => {
                let (id, id_at) = self.string_argument()?;
                self.expect(b')')?;
                let parts = segments(&id, id_at)?;
                if parts.len() != 1 {
                    return Err(error(id_at, "a collection group is one id, without /"));
                }
                self.query(root, Source::Group { id })
            }
            _ => Err(error(
                at,
                format!(
                    "{name}(…) is not read: a statement starts with collection(…), collectionGroup(…) or doc(…)"
                ),
            )),
        }
    }

    /// `.get()` at the end, which reads as nothing more.
    fn optional_get(&mut self) -> Result<(), RequestError> {
        self.skip_space();
        if self.peek() != Some(b'.') {
            return Ok(());
        }
        self.pos += 1;
        let (name, at) = self.call()?;
        if name != "get" {
            return Err(error(
                at,
                format!("{name}(…) does not follow doc(…): only get()"),
            ));
        }
        self.expect(b')')
    }

    fn query(&mut self, root: &str, source: Source) -> Result<Value, RequestError> {
        let mut filters: Vec<Value> = Vec::new();
        let mut order: Vec<Value> = Vec::new();
        let mut limit: Option<i64> = None;
        let mut offset: Option<i64> = None;
        let mut select: Option<Vec<Value>> = None;
        let mut ended = false;
        loop {
            self.skip_space();
            if self.peek() != Some(b'.') {
                break;
            }
            if ended {
                return Err(self.error("nothing follows get()"));
            }
            self.pos += 1;
            let (name, at) = self.call()?;
            match name {
                "where" => {
                    let (field, field_at) = self.string_argument()?;
                    self.expect(b',')?;
                    let (op, op_at) = self.string_argument()?;
                    self.expect(b',')?;
                    self.skip_space();
                    let value_at = self.pos;
                    let value = self.literal()?;
                    self.expect(b')')?;
                    filters.push(
                        self.filter(root, &source, &field, field_at, &op, op_at, value, value_at)?,
                    );
                }
                "orderBy" => {
                    let (field, field_at) = self.string_argument()?;
                    let direction = if self.more_arguments()? {
                        let (direction, direction_at) = self.string_argument()?;
                        self.expect(b')')?;
                        match direction.as_str() {
                            "asc" => "ASCENDING",
                            "desc" => "DESCENDING",
                            _ => {
                                return Err(error(
                                    direction_at,
                                    "a direction is \"asc\" or \"desc\"",
                                ));
                            }
                        }
                    } else {
                        "ASCENDING"
                    };
                    order.push(json!({
                        "field": {"fieldPath": field_path(&field, field_at)?},
                        "direction": direction,
                    }));
                }
                "limit" | "offset" => {
                    self.skip_space();
                    let n_at = self.pos;
                    let n = match self.literal()? {
                        Literal::Integer(n) if (0..=i64::from(i32::MAX)).contains(&n) => n,
                        _ => {
                            return Err(error(
                                n_at,
                                format!("{name}(…) takes a whole number from 0 to {}", i32::MAX),
                            ));
                        }
                    };
                    self.expect(b')')?;
                    let slot = if name == "limit" {
                        &mut limit
                    } else {
                        &mut offset
                    };
                    if slot.replace(n).is_some() {
                        return Err(error(at, format!("{name}(…) is given once")));
                    }
                }
                "select" => {
                    if select.is_some() {
                        return Err(error(at, "select(…) is given once"));
                    }
                    let mut fields = Vec::new();
                    self.skip_space();
                    if self.peek() == Some(b')') {
                        self.pos += 1;
                    } else {
                        loop {
                            let (field, field_at) = self.string_argument()?;
                            fields.push(json!({"fieldPath": field_path(&field, field_at)?}));
                            if !self.more_arguments()? {
                                break;
                            }
                        }
                    }
                    select = Some(fields);
                }
                "get" => {
                    self.expect(b')')?;
                    ended = true;
                }
                _ => {
                    return Err(error(
                        at,
                        format!(
                            "{name}(…) is not read: a query takes where, orderBy, limit, offset, select and get"
                        ),
                    ));
                }
            }
        }
        let (parent, from) = match &source {
            Source::Collection { parent, id } => {
                let parent = if parent.is_empty() {
                    root.to_string()
                } else {
                    format!("{root}/{}", parent.join("/"))
                };
                (parent, json!({"collectionId": id, "allDescendants": false}))
            }
            Source::Group { id } => (
                root.to_string(),
                json!({"collectionId": id, "allDescendants": true}),
            ),
        };
        let mut query = Map::new();
        if let Some(fields) = select {
            query.insert("select".into(), json!({"fields": fields}));
        }
        query.insert("from".into(), json!([from]));
        match filters.len() {
            0 => {}
            1 => {
                query.insert("where".into(), filters.remove(0));
            }
            _ => {
                query.insert(
                    "where".into(),
                    json!({"compositeFilter": {"op": "AND", "filters": filters}}),
                );
            }
        }
        if !order.is_empty() {
            query.insert("orderBy".into(), Value::Array(order));
        }
        if let Some(offset) = offset {
            query.insert("offset".into(), json!(offset));
        }
        if let Some(limit) = limit {
            query.insert("limit".into(), json!(limit));
        }
        Ok(json!({"runQuery": {"parent": parent, "structuredQuery": Value::Object(query)}}))
    }

    #[allow(clippy::too_many_arguments)]
    fn filter(
        &self,
        root: &str,
        source: &Source,
        field: &str,
        field_at: usize,
        op: &str,
        op_at: usize,
        value: Literal,
        value_at: usize,
    ) -> Result<Value, RequestError> {
        let path = field_path(field, field_at)?;
        let operator = match op {
            "==" => "EQUAL",
            "!=" => "NOT_EQUAL",
            "<" => "LESS_THAN",
            "<=" => "LESS_THAN_OR_EQUAL",
            ">" => "GREATER_THAN",
            ">=" => "GREATER_THAN_OR_EQUAL",
            "array-contains" => "ARRAY_CONTAINS",
            "array-contains-any" => "ARRAY_CONTAINS_ANY",
            "in" => "IN",
            "not-in" => "NOT_IN",
            _ => {
                return Err(error(
                    op_at,
                    "an operator is ==, !=, <, <=, >, >=, array-contains, array-contains-any, in or not-in",
                ));
            }
        };
        // `== null` and `!= null` are unary filters, as the libraries send them.
        if matches!(value, Literal::Null) {
            return match operator {
                "EQUAL" => {
                    Ok(json!({"unaryFilter": {"op": "IS_NULL", "field": {"fieldPath": path}}}))
                }
                "NOT_EQUAL" => {
                    Ok(json!({"unaryFilter": {"op": "IS_NOT_NULL", "field": {"fieldPath": path}}}))
                }
                _ => Err(error(value_at, "null is compared only with == or !=")),
            };
        }
        let list = matches!(operator, "ARRAY_CONTAINS_ANY" | "IN" | "NOT_IN");
        if list != matches!(value, Literal::Array(_)) {
            return Err(error(
                value_at,
                if list {
                    format!("{op} takes a list: [ … ]")
                } else {
                    format!("{op} takes one value, not a list")
                },
            ));
        }
        // The document's id: a string is the name of a document of the collection queried.
        let value = if path == "__name__" {
            self.document_names(root, source, value, value_at)?
        } else {
            value
        };
        Ok(json!({"fieldFilter": {
            "field": {"fieldPath": path},
            "op": operator,
            "value": value.value(root),
        }}))
    }

    /// For a filter on `__name__`: each string becomes a reference to that document, in the
    /// collection queried, or from the root when it holds a `/`.
    fn document_names(
        &self,
        _root: &str,
        source: &Source,
        value: Literal,
        at: usize,
    ) -> Result<Literal, RequestError> {
        let one = |item: Literal| -> Result<Literal, RequestError> {
            match item {
                Literal::String(id) => {
                    let path = if id.contains('/') {
                        id
                    } else {
                        match source {
                            Source::Collection {
                                parent,
                                id: collection,
                            } => {
                                let mut parts = parent.clone();
                                parts.push(collection.clone());
                                parts.push(id);
                                parts.join("/")
                            }
                            Source::Group { .. } => {
                                return Err(error(
                                    at,
                                    "in a collection group, __name__ is compared with a document's whole path",
                                ));
                            }
                        }
                    };
                    document_path(&path, at)?;
                    Ok(Literal::Reference(path))
                }
                reference @ Literal::Reference(_) => Ok(reference),
                _ => Err(error(
                    at,
                    "__name__ is compared with a document's id or path",
                )),
            }
        };
        match value {
            Literal::Array(items) => Ok(Literal::Array(
                items.into_iter().map(one).collect::<Result<_, _>>()?,
            )),
            other => one(other),
        }
    }

    /// A string argument and where it starts.
    fn string_argument(&mut self) -> Result<(String, usize), RequestError> {
        self.skip_space();
        let at = self.pos;
        match self.peek() {
            Some(b'"' | b'\'') => Ok((self.string()?, at)),
            _ => Err(self.error("expected a string")),
        }
    }

    /// A string in double or single quotes, with JSON's escapes.
    fn string(&mut self) -> Result<String, RequestError> {
        let bytes = self.text.as_bytes();
        let quote = bytes[self.pos];
        let start = self.pos;
        let mut i = self.pos + 1;
        let mut out = String::new();
        loop {
            match bytes.get(i) {
                None => return Err(error(start, "a string is not closed")),
                Some(&c) if c == quote => {
                    self.pos = i + 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    let escaped = bytes.get(i + 1).copied();
                    match escaped {
                        Some(b'"') => out.push('"'),
                        Some(b'\'') => out.push('\''),
                        Some(b'\\') => out.push('\\'),
                        Some(b'/') => out.push('/'),
                        Some(b'b') => out.push('\u{8}'),
                        Some(b'f') => out.push('\u{c}'),
                        Some(b'n') => out.push('\n'),
                        Some(b'r') => out.push('\r'),
                        Some(b't') => out.push('\t'),
                        Some(b'u') => {
                            let (c, used) = unicode_escape(self.text, i)
                                .ok_or_else(|| error(i, "an invalid \\u escape"))?;
                            out.push(c);
                            i += used;
                            continue;
                        }
                        _ => return Err(error(i, "an unknown escape")),
                    }
                    i += 2;
                }
                Some(&c) if c < b' ' => {
                    return Err(error(i, "a string holds no control character"));
                }
                Some(_) => {
                    let c = self.text[i..].chars().next().expect("inside the text");
                    out.push(c);
                    i += c.len_utf8();
                }
            }
        }
    }

    /// A value: JSON, a string in single quotes, `timestamp("…")` or `ref("path")`.
    fn literal(&mut self) -> Result<Literal, RequestError> {
        self.skip_space();
        let at = self.pos;
        match self.peek() {
            Some(b'"' | b'\'') => Ok(Literal::String(self.string()?)),
            Some(b'[') => {
                self.pos += 1;
                let mut items = Vec::new();
                self.skip_space();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(Literal::Array(items));
                }
                loop {
                    items.push(self.literal()?);
                    self.skip_space();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(Literal::Array(items));
                        }
                        _ => return Err(self.error("expected `,` or `]`")),
                    }
                }
            }
            Some(b'{') => {
                self.pos += 1;
                let mut entries: Vec<(String, Literal)> = Vec::new();
                self.skip_space();
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Ok(Literal::Map(entries));
                }
                loop {
                    let (key, key_at) = self.string_argument()?;
                    if entries.iter().any(|(k, _)| *k == key) {
                        return Err(error(key_at, format!("the key {key:?} is given twice")));
                    }
                    self.expect(b':')?;
                    entries.push((key, self.literal()?));
                    self.skip_space();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(Literal::Map(entries));
                        }
                        _ => return Err(self.error("expected `,` or `}`")),
                    }
                }
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => {
                let word = self.word().ok_or_else(|| self.error("expected a value"))?;
                match word {
                    "null" => Ok(Literal::Null),
                    "true" => Ok(Literal::Bool(true)),
                    "false" => Ok(Literal::Bool(false)),
                    "timestamp" => {
                        self.expect(b'(')?;
                        let (text, text_at) = self.string_argument()?;
                        self.expect(b')')?;
                        if !is_timestamp(&text) {
                            return Err(error(
                                text_at,
                                "a timestamp is RFC 3339: 2024-05-01T12:00:00Z or with an offset",
                            ));
                        }
                        Ok(Literal::Timestamp(text))
                    }
                    "ref" => {
                        self.expect(b'(')?;
                        let (path, path_at) = self.string_argument()?;
                        self.expect(b')')?;
                        document_path(&path, path_at)?;
                        Ok(Literal::Reference(path))
                    }
                    _ => Err(error(at, format!("{word} is not a value"))),
                }
            }
            None => Err(self.error("expected a value")),
        }
    }

    /// A number as JSON writes it.
    fn number(&mut self) -> Result<Literal, RequestError> {
        let bytes = self.text.as_bytes();
        let start = self.pos;
        let mut end = start;
        while bytes
            .get(end)
            .is_some_and(|b| b.is_ascii_digit() || b"+-.eE".contains(b))
        {
            end += 1;
        }
        let lexeme = &self.text[start..end];
        let number: serde_json::Number = serde_json::from_str(lexeme)
            .map_err(|_| error(start, format!("{lexeme} is not a number")))?;
        self.pos = end;
        if let Some(i) = number.as_i64() {
            Ok(Literal::Integer(i))
        } else if number.is_u64() {
            Err(error(start, "an integer is at most 9223372036854775807"))
        } else {
            number
                .as_f64()
                .map(Literal::Double)
                .ok_or_else(|| error(start, format!("{lexeme} is not a number")))
        }
    }
}

/// A `\uXXXX` escape at `i` (and its low surrogate after it, for a pair): the character and how
/// many bytes it took.
fn unicode_escape(text: &str, i: usize) -> Option<(char, usize)> {
    let hex = |at: usize| -> Option<u32> {
        let digits = text.get(at + 2..at + 6)?;
        if text.get(at..at + 2)? != "\\u" {
            return None;
        }
        u32::from_str_radix(digits, 16).ok()
    };
    let high = hex(i)?;
    if (0xD800..0xDC00).contains(&high) {
        let low = hex(i + 6)?;
        if !(0xDC00..0xE000).contains(&low) {
            return None;
        }
        let code = 0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00);
        return char::from_u32(code).map(|c| (c, 12));
    }
    char::from_u32(high).map(|c| (c, 6))
}

/// RFC 3339 as Firestore takes it: `YYYY-MM-DDTHH:MM:SS`, optional fraction, `Z` or `±HH:MM`.
fn is_timestamp(text: &str) -> bool {
    let b = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| {
        b.get(range.clone())
            .is_some_and(|part| part.iter().all(u8::is_ascii_digit))
    };
    if b.len() < 20
        || !digits(0..4)
        || b[4] != b'-'
        || !digits(5..7)
        || b[7] != b'-'
        || !digits(8..10)
        || !matches!(b[10], b'T' | b't')
        || !digits(11..13)
        || b[13] != b':'
        || !digits(14..16)
        || b[16] != b':'
        || !digits(17..19)
    {
        return false;
    }
    let mut i = 19;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start || i - start > 9 {
            return false;
        }
    }
    match &b[i..] {
        [b'Z' | b'z'] => true,
        [b'+' | b'-', h1, h2, b':', m1, m2] => [h1, h2, m1, m2].iter().all(|d| d.is_ascii_digit()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DB: &str = "projects/demo/databases/(default)";
    const ROOT: &str = "projects/demo/databases/(default)/documents";

    fn request(statement: &str) -> Value {
        to_request(statement, DB).unwrap_or_else(|e| panic!("{statement}: {e}"))
    }

    fn refused(statement: &str) -> RequestError {
        to_request(statement, DB).expect_err(statement)
    }

    fn texts(script: &str) -> Vec<&str> {
        split(script).iter().map(|s| s.text(script)).collect()
    }

    #[test]
    fn a_query_is_the_body_of_run_query() {
        assert_eq!(
            request(
                r#"collection("users").where("age", ">=", 18).orderBy("age", "desc").limit(50)"#
            ),
            json!({"runQuery": {"parent": ROOT, "structuredQuery": {
                "from": [{"collectionId": "users", "allDescendants": false}],
                "where": {"fieldFilter": {"field": {"fieldPath": "age"}, "op": "GREATER_THAN_OR_EQUAL",
                          "value": {"integerValue": "18"}}},
                "orderBy": [{"field": {"fieldPath": "age"}, "direction": "DESCENDING"}],
                "limit": 50,
            }}})
        );
    }

    #[test]
    fn several_filters_are_and_and_a_subcollection_has_its_parent() {
        let r = request(
            "db.collection('users/alice/orders')\n  .where('total', '>', 9.5)\n  .where(\"status\", \"in\", [\"paid\", \"sent\"])\n  .select('total')\n  .offset(10)\n  .get()",
        );
        assert_eq!(
            r,
            json!({"runQuery": {"parent": format!("{ROOT}/users/alice"), "structuredQuery": {
                "select": {"fields": [{"fieldPath": "total"}]},
                "from": [{"collectionId": "orders", "allDescendants": false}],
                "where": {"compositeFilter": {"op": "AND", "filters": [
                    {"fieldFilter": {"field": {"fieldPath": "total"}, "op": "GREATER_THAN",
                                     "value": {"doubleValue": 9.5}}},
                    {"fieldFilter": {"field": {"fieldPath": "status"}, "op": "IN",
                                     "value": {"arrayValue": {"values": [
                                         {"stringValue": "paid"}, {"stringValue": "sent"}]}}}},
                ]}},
                "offset": 10,
            }}})
        );
    }

    #[test]
    fn a_collection_group_and_a_document() {
        let r = request(r#"collectionGroup("orders").where("tags", "array-contains", "gift")"#);
        assert_eq!(
            r["runQuery"]["structuredQuery"]["from"],
            json!([{"collectionId": "orders", "allDescendants": true}])
        );
        assert_eq!(r["runQuery"]["parent"], json!(ROOT));
        assert_eq!(
            request(r#"doc("users/alice").get()"#),
            json!({"get": {"name": format!("{ROOT}/users/alice")}})
        );
    }

    #[test]
    fn null_comparisons_are_unary_filters() {
        let r = request(r#"collection("u").where("a", "==", null)"#);
        assert_eq!(
            r["runQuery"]["structuredQuery"]["where"],
            json!({"unaryFilter": {"op": "IS_NULL", "field": {"fieldPath": "a"}}})
        );
        let r = request(r#"collection("u").where("a", "!=", null)"#);
        assert_eq!(
            r["runQuery"]["structuredQuery"]["where"]["unaryFilter"]["op"],
            "IS_NOT_NULL"
        );
        assert!(
            refused(r#"collection("u").where("a", "<", null)"#)
                .message
                .contains("null")
        );
    }

    #[test]
    fn values_of_every_kind() {
        let r = request(
            r#"collection("u").where("m", "==", {"a": [1, -2.5e3, true, "x"], "t": timestamp("2024-05-01T12:00:00.5+02:00"), "r": ref("users/bob")})"#,
        );
        assert_eq!(
            r["runQuery"]["structuredQuery"]["where"]["fieldFilter"]["value"],
            json!({"mapValue": {"fields": {
                "a": {"arrayValue": {"values": [
                    {"integerValue": "1"}, {"doubleValue": -2500.0},
                    {"booleanValue": true}, {"stringValue": "x"}]}},
                "t": {"timestampValue": "2024-05-01T12:00:00.5+02:00"},
                "r": {"referenceValue": format!("{ROOT}/users/bob")},
            }}})
        );
    }

    #[test]
    fn field_paths_are_quoted_where_they_need_it() {
        assert_eq!(field_path("address.city", 0).unwrap(), "address.city");
        assert_eq!(field_path("first name", 0).unwrap(), "`first name`");
        assert_eq!(field_path("`a.b`.c", 0).unwrap(), "`a.b`.c");
        assert_eq!(
            field_path("a`b", 0).map_err(|e| e.message).unwrap_err(),
            "a backtick only opens a field's segment"
        );
        assert_eq!(field_path("x-y.z", 0).unwrap(), "`x-y`.z");
        assert!(field_path("a..b", 0).is_err());
        assert!(field_path("a.", 0).is_err());
        assert!(field_path("`a", 0).is_err());
    }

    #[test]
    fn a_document_id_filter_names_documents_of_the_collection() {
        let r = request(r#"collection("users").where("__name__", "in", ["alice", "teams/x"])"#);
        assert_eq!(
            r["runQuery"]["structuredQuery"]["where"]["fieldFilter"]["value"],
            json!({"arrayValue": {"values": [
                {"referenceValue": format!("{ROOT}/users/alice")},
                {"referenceValue": format!("{ROOT}/teams/x")},
            ]}})
        );
        assert!(
            refused(r#"collectionGroup("o").where("__name__", "==", "a")"#)
                .message
                .contains("whole path")
        );
    }

    #[test]
    fn what_is_not_read_is_refused_with_its_position() {
        let e = refused(r#"collection("users").add({"a": 1})"#);
        assert_eq!(e.position, 20);
        assert!(e.message.contains("add(…) is not read"));
        assert!(
            refused(r#"collection("users").where("a", "=~", 1)"#)
                .message
                .contains("operator")
        );
        assert!(
            refused(r#"collection("users").where("a", "in", 1)"#)
                .message
                .contains("list")
        );
        assert!(
            refused(r#"collection("users").where("a", "==", [1])"#)
                .message
                .contains("not a list")
        );
        assert!(
            refused(r#"collection("users").limit(-1)"#)
                .message
                .contains("whole number")
        );
        assert!(
            refused(r#"collection("users").limit(1).limit(2)"#)
                .message
                .contains("once")
        );
        assert!(
            refused(r#"collection("users").get().limit(1)"#)
                .message
                .contains("nothing follows")
        );
        assert!(
            refused(r#"collection("users") x"#)
                .message
                .contains("follows")
        );
        assert!(
            refused(r#"doc("users/alice").delete()"#)
                .message
                .contains("only get()")
        );
        assert!(
            refused("deleteDocument(\"users/a\")")
                .message
                .contains("is not read")
        );
        assert!(
            refused(r#"collection("users").where("a", "==", NaN)"#)
                .message
                .contains("not a value")
        );
        assert!(
            refused(r#"collection("users").where("a", "==", timestamp("yesterday"))"#)
                .message
                .contains("RFC 3339")
        );
    }

    #[test]
    fn paths_are_checked() {
        assert!(
            refused(r#"collection("users/alice")"#)
                .message
                .contains("odd")
        );
        assert!(refused(r#"doc("users")"#).message.contains("even"));
        assert!(
            refused(r#"collection("/users")"#)
                .message
                .contains("empty segment")
        );
        assert!(
            refused(r#"collection("a/../b/c/d")"#)
                .message
                .contains("..")
        );
        assert!(
            refused(r#"collection("__secret__")"#)
                .message
                .contains("reserves")
        );
        assert!(
            refused(r#"collectionGroup("a/b/c")"#)
                .message
                .contains("one id")
        );
        assert!(
            refused("collection(\"a\\u0000\")")
                .message
                .contains("control")
        );
    }

    #[test]
    fn what_a_statement_is_does_not_depend_on_the_database() {
        // The guard reads statements without a session: the request is the same shape, and
        // its names are outside any connection's database, which its plugin refuses.
        let r = to_request(r#"collection("u")"#, "guard").unwrap();
        assert_eq!(r["runQuery"]["parent"], "guard/documents");
        assert_eq!(request_class(&r), RequestClass::Read);
    }

    #[test]
    fn statements_split_at_semicolons_and_lines_not_continued() {
        assert_eq!(
            texts("collection(\"a\")\n  .limit(1)\n// note\ndoc(\"a/b\"); collection('x;y')\n\n"),
            vec![
                "collection(\"a\")\n  .limit(1)",
                "doc(\"a/b\")",
                "collection('x;y')"
            ]
        );
        assert_eq!(
            texts("collection(\"a\").where(\"b\", \"in\", [\n 1,\n 2])"),
            vec!["collection(\"a\").where(\"b\", \"in\", [\n 1,\n 2])"]
        );
    }

    #[test]
    fn every_request_reads_and_nothing_else_does() {
        assert_eq!(
            request_class(&request(r#"collection("u")"#)),
            RequestClass::Read
        );
        assert_eq!(request_class(&request(r#"doc("u/a")"#)), RequestClass::Read);
        assert_eq!(request_class(&json!({"commit": {}})), RequestClass::Unknown);
        assert_eq!(
            request_class(&json!({"get": {}, "commit": {}})),
            RequestClass::Unknown
        );
        assert_eq!(request_class(&json!("get")), RequestClass::Unknown);
    }

    #[test]
    fn browsing_a_collection_is_bounded_and_reads() {
        let statement = browse_statement("my \"orders\"");
        assert_eq!(statement, r#"collection("my \"orders\"").limit(200)"#);
        assert_eq!(
            request(&statement)["runQuery"]["structuredQuery"]["limit"],
            200
        );
    }

    #[test]
    fn strings_take_json_escapes_and_unicode() {
        let r = request(r#"collection("u").where("n", "==", "a\"bé😀'")"#);
        assert_eq!(
            r["runQuery"]["structuredQuery"]["where"]["fieldFilter"]["value"],
            json!({"stringValue": "a\"bé😀'"})
        );
        assert!(
            refused(r#"collection("u").where("n", "==", "\ud83d")"#)
                .message
                .contains("\\u")
        );
    }
}
