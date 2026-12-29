//! Firestore's language, as the core reads it (ADR-056, SDB-336): the query builder of
//! Firestore's own client libraries, a closed subset parsed here and never evaluated. Each
//! statement becomes the exact request the plugin sends to Firestore's REST API:
//!
//! - `collection("users").where("age", ">=", 18).orderBy("age", "desc").limit(50)` is
//!   `{"runQuery": {"parent": "projects/p/databases/d/documents", "structuredQuery": {…}}}`,
//!   the body of `:runQuery` with its parent;
//! - `collectionGroup("orders")` queries every collection of that name, at any depth;
//! - `doc("users/alice")` is `{"get": {"name": "projects/p/databases/d/documents/users/alice"}}`;
//! - `doc("users/alice").set({…})`, `.update({…})` and `.delete()` are the body of `:commit`
//!   with their one write: `{"commit": {"writes": [{"update": {…}}]}}` or `[{"delete": "…"}]`;
//! - `collection("users").add({…})` is the new document and where it goes (`createDocument`):
//!   `{"create": {"parent": "…/documents", "collectionId": "users", "document": {"fields": {…}}}}`.
//!   The server gives it its id, so the request says all there is to check: an id made up here
//!   would differ between the reading the guard checks and the one that is sent.
//!
//! What is read: an optional `db.` first; `collection(path)`, `collectionGroup(id)` or
//! `doc(path)`; then, for a query, `where(field, op, value)`, `orderBy(field[, "asc"|"desc"])`,
//! `limit(n)`, `offset(n)` and `select(field, …)` chained in any order; and an optional `get()`
//! last. A write is one call after `doc(path)` or `collection(path)`, and nothing follows it:
//! `set(data)` replaces the document or creates it, `set(data, {"merge": true})` changes only the
//! fields given, `update(data)` does so on a document that exists, its keys being field paths
//! (`"address.city"`), `delete()` deletes one document (not what is below it). Operators are the
//! libraries' own: `==`, `!=`, `<`, `<=`, `>`, `>=`, `array-contains`, `array-contains-any`, `in`
//! and `not-in`. Values are JSON (strings also in single quotes) and `timestamp("…")` and
//! `ref("path")`. Everything else is refused with its position.
//!
//! A field that `set` or `update` writes may also be one of the libraries' special values
//! ([`Special`]). `serverTimestamp()`, `increment(n)`, `arrayUnion(…)` and `arrayRemove(…)` are
//! worked out by the server, in the write's `updateTransforms`; `deleteField()` is a path in the
//! `updateMask` with no value. `add` takes none: `createDocument` has no transforms.
//!
//! Every write is of one document, which the statement names or `add` makes: no statement
//! changes or deletes by a filter. The guard reads the request, not the text
//! ([`request_class`]).

use std::collections::HashSet;

use serde_json::{Map, Value, json};
use spelaion_driver_api::{
    Dialect, ObjectInfo, ObjectKind, RequestClass, RequestError, StatementSpan,
};

/// How many maps and lists Firestore takes one inside another in a field's value. It also bounds
/// how far the reading of a value calls itself, so that no text can run out of stack.
const MAX_DEPTH: usize = 20;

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

/// What the guard makes of a request [`to_request`] wrote: a query or a document reads, a
/// `create` or a `commit` of writes it knows writes. Anything else is unknown, never a read.
pub fn request_class(request: &Value) -> RequestClass {
    let Some(object) = request.as_object() else {
        return RequestClass::Unknown;
    };
    if object.len() != 1 {
        return RequestClass::Unknown;
    }
    match object.keys().next().map(String::as_str) {
        Some("runQuery") | Some("get") => RequestClass::Read,
        Some("create") => RequestClass::Write,
        Some("commit") if commit_is_known(&object["commit"]) => RequestClass::Write,
        _ => RequestClass::Unknown,
    }
}

/// Whether a `commit` holds writes and nothing else, each one of the two kinds written here: a
/// document's fields or its deletion.
fn commit_is_known(commit: &Value) -> bool {
    let Some(commit) = commit.as_object().filter(|c| c.len() == 1) else {
        return false;
    };
    let Some(writes) = commit.get("writes").and_then(Value::as_array) else {
        return false;
    };
    let known = |write: &Value| {
        write.as_object().is_some_and(|write| {
            let one_kind = write.contains_key("update") != write.contains_key("delete");
            one_kind
                && write.iter().all(|(key, value)| match key.as_str() {
                    "update" | "delete" | "updateMask" | "currentDocument" => true,
                    "updateTransforms" => {
                        write.contains_key("update")
                            && value
                                .as_array()
                                .is_some_and(|t| !t.is_empty() && t.iter().all(transform_is_known))
                    }
                    _ => false,
                })
        })
    };
    !writes.is_empty() && writes.iter().all(known)
}

/// Whether a write's transform is one of those written here ([`Special::transform`]): a field's
/// path and one thing to do with it.
fn transform_is_known(transform: &Value) -> bool {
    let Some(transform) = transform.as_object().filter(|t| t.len() == 2) else {
        return false;
    };
    transform.iter().all(|(key, value)| match key.as_str() {
        "fieldPath" => value.is_string(),
        "setToServerValue" => value == "REQUEST_TIME",
        "increment" | "appendMissingElements" | "removeAllFromArray" => value.is_object(),
        _ => false,
    }) && transform.contains_key("fieldPath")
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

/// Firestore's field path from what was written ([`field_segments`]), each segment that is not
/// a plain name in backticks.
fn field_path(text: &str, at: usize) -> Result<String, RequestError> {
    Ok(joined(&field_segments(text, at)?))
}

/// The field path of these names.
fn joined(segments: &[String]) -> String {
    let quoted: Vec<String> = segments.iter().map(|s| quoted_segment(s)).collect();
    quoted.join(".")
}

/// One name as a field path writes it: plain, or in backticks when it needs them.
fn quoted_segment(name: &str) -> String {
    let plain = name
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if plain {
        name.to_string()
    } else {
        format!("`{}`", name.replace('\\', "\\\\").replace('`', "\\`"))
    }
}

/// The names of a field path as it was written: separated by dots, each a name as it is or one
/// in backticks (`a.b`, with \` and \\ inside).
fn field_segments(text: &str, at: usize) -> Result<Vec<String>, RequestError> {
    if text.is_empty() {
        return Err(error(at, "a field's name is empty"));
    }
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    loop {
        if bytes.get(i) == Some(&b'`') {
            i += 1;
            let mut name = String::new();
            loop {
                match bytes.get(i) {
                    None => return Err(error(at, "a field's backtick is not closed")),
                    Some(b'\\') => {
                        match bytes.get(i + 1) {
                            Some(b'`') => name.push('`'),
                            Some(b'\\') => name.push('\\'),
                            _ => {
                                return Err(error(
                                    at,
                                    "only \\` and \\\\ are escapes in a field's backticks",
                                ));
                            }
                        }
                        i += 2;
                    }
                    Some(b'`') => {
                        i += 1;
                        break;
                    }
                    Some(_) => {
                        let c = text[i..].chars().next().expect("inside the text");
                        name.push(c);
                        i += c.len_utf8();
                    }
                }
            }
            if name.is_empty() {
                return Err(error(at, "a field's segment is empty"));
            }
            out.push(name);
        } else {
            let end = text[i..].find('.').map(|n| i + n).unwrap_or(text.len());
            let segment = &text[i..end];
            if segment.is_empty() {
                return Err(error(at, "a field's segment is empty"));
            }
            if segment.contains('`') {
                return Err(error(at, "a backtick only opens a field's segment"));
            }
            out.push(segment.to_string());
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
    Ok(out)
}

/// Refuses a name Firestore takes for no field of a document that is written: an empty one or
/// one it reserves (`__…__`).
fn writable_name(name: &str, at: usize) -> Result<(), RequestError> {
    if name.is_empty() {
        return Err(error(at, "a field's name is empty"));
    }
    if name.len() >= 4 && name.starts_with("__") && name.ends_with("__") {
        return Err(error(at, format!("{name:?} is a name Firestore reserves")));
    }
    Ok(())
}

/// Every name in `value`, at any depth, is one that can be written.
fn writable(value: &Literal, at: usize) -> Result<(), RequestError> {
    match value {
        Literal::Map(entries) => entries.iter().try_for_each(|(name, item)| {
            writable_name(name, at)?;
            writable(item, at)
        }),
        Literal::Array(items) => items.iter().try_for_each(|item| writable(item, at)),
        Literal::Null
        | Literal::Bool(_)
        | Literal::Integer(_)
        | Literal::Double(_)
        | Literal::String(_)
        | Literal::Timestamp(_)
        | Literal::Reference(_) => Ok(()),
    }
}

/// Puts `value` at `path` in a document's `fields`, with the maps on the way to it.
fn put_field(fields: &mut Map<String, Value>, path: &[String], value: Value) {
    let (name, below) = path.split_first().expect("a path has a segment");
    if below.is_empty() {
        fields.insert(name.clone(), value);
        return;
    }
    let map = fields
        .entry(name.clone())
        .or_insert_with(|| json!({"mapValue": {"fields": {}}}));
    let inner = map["mapValue"]["fields"]
        .as_object_mut()
        .expect("only maps are above a field: no path is inside another");
    put_field(inner, below, value);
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
    /// How many maps and lists are one inside another here: 0 for a plain value.
    fn depth(&self) -> usize {
        match self {
            Literal::Array(items) => 1 + items.iter().map(Literal::depth).max().unwrap_or(0),
            Literal::Map(entries) => 1 + entries.iter().map(|(_, v)| v.depth()).max().unwrap_or(0),
            Literal::Null
            | Literal::Bool(_)
            | Literal::Integer(_)
            | Literal::Double(_)
            | Literal::String(_)
            | Literal::Timestamp(_)
            | Literal::Reference(_) => 0,
        }
    }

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

/// What a field is given that is not a value: the libraries' special values.
#[derive(Debug, Clone)]
enum Special {
    /// `serverTimestamp()`: when the server applies the write.
    ServerTime,
    /// `increment(n)`: the number there and `n`, or `n` when there is no number.
    Increment(Literal),
    /// `arrayUnion(…)`: those of these that the list does not have, at its end.
    Union(Vec<Literal>),
    /// `arrayRemove(…)`: the list without any of these.
    Remove(Vec<Literal>),
    /// `deleteField()`: the field is no longer there.
    Delete,
}

impl Special {
    /// The names they are written with.
    const NAMES: [&'static str; 5] = [
        "serverTimestamp",
        "increment",
        "arrayUnion",
        "arrayRemove",
        "deleteField",
    ];

    /// What the server does with the field at `path`, or `None` for one that is deleted, which
    /// the mask says.
    fn transform(&self, path: &[String], root: &str) -> Option<Value> {
        let list = |items: &[Literal]| {
            let values: Vec<Value> = items.iter().map(|item| item.value(root)).collect();
            json!({"values": values})
        };
        let (kind, value) = match self {
            Special::ServerTime => ("setToServerValue", json!("REQUEST_TIME")),
            Special::Increment(by) => ("increment", by.value(root)),
            Special::Union(items) => ("appendMissingElements", list(items)),
            Special::Remove(items) => ("removeAllFromArray", list(items)),
            Special::Delete => return None,
        };
        Some(json!({"fieldPath": joined(path), kind: value}))
    }
}

/// What a write gives a field.
#[derive(Debug, Clone)]
enum Field {
    /// A plain value that is not a map.
    Value(Literal),
    /// A map, in which there may be special values.
    Map(Vec<(String, Field)>),
    /// A special value and where it was written.
    Special(Special, usize),
}

impl Field {
    /// How many maps and lists are one inside another here, as [`Literal::depth`] counts them.
    fn depth(&self) -> usize {
        match self {
            Field::Value(value) => value.depth(),
            Field::Map(entries) => 1 + entries.iter().map(|(_, f)| f.depth()).max().unwrap_or(0),
            Field::Special(Special::Union(items) | Special::Remove(items), _) => {
                1 + items.iter().map(Literal::depth).max().unwrap_or(0)
            }
            Field::Special(Special::ServerTime | Special::Increment(_) | Special::Delete, _) => 0,
        }
    }

    /// Every name in it, at any depth, is one that can be written.
    fn writable(&self, at: usize) -> Result<(), RequestError> {
        match self {
            Field::Value(value) => writable(value, at),
            Field::Map(entries) => entries.iter().try_for_each(|(name, item)| {
                writable_name(name, at)?;
                item.writable(at)
            }),
            Field::Special(Special::Union(items) | Special::Remove(items), _) => {
                items.iter().try_for_each(|item| writable(item, at))
            }
            Field::Special(Special::ServerTime | Special::Increment(_) | Special::Delete, _) => {
                Ok(())
            }
        }
    }

    /// Its REST form, without the special values in it; `None` when it is one.
    fn value(&self, root: &str) -> Option<Value> {
        match self {
            Field::Value(value) => Some(value.value(root)),
            Field::Map(entries) => Some(json!({"mapValue": {"fields": fields_of(entries, root)}})),
            Field::Special(..) => None,
        }
    }

    /// Where the first `deleteField()` in it was written.
    fn deletion(&self) -> Option<usize> {
        match self {
            Field::Special(Special::Delete, at) => Some(*at),
            Field::Map(entries) => entries.iter().find_map(|(_, item)| item.deletion()),
            Field::Value(_) | Field::Special(..) => None,
        }
    }

    /// Where the first special value in it was written.
    fn special(&self) -> Option<usize> {
        match self {
            Field::Special(_, at) => Some(*at),
            Field::Map(entries) => entries.iter().find_map(|(_, item)| item.special()),
            Field::Value(_) => None,
        }
    }

    /// Adds to `out` what the server is to do with this field, at `path`, and with those in it.
    fn transforms(&self, path: &mut Vec<String>, root: &str, out: &mut Vec<Value>) {
        match self {
            Field::Value(_) => {}
            Field::Map(entries) => {
                for (name, item) in entries {
                    path.push(name.clone());
                    item.transforms(path, root, out);
                    path.pop();
                }
            }
            Field::Special(special, _) => out.extend(special.transform(path, root)),
        }
    }

    /// Adds to `out` the paths a merge of this field, at `path`, changes: each value in it that
    /// is not a map with something inside, and each field it deletes. A field beside them, at any
    /// depth, is not among them and stays as it is; what the server works out is in the
    /// transforms.
    fn merged_paths(&self, path: &mut Vec<String>, out: &mut Vec<String>) {
        match self {
            Field::Map(entries) if !entries.is_empty() => {
                for (name, item) in entries {
                    path.push(name.clone());
                    item.merged_paths(path, out);
                    path.pop();
                }
            }
            Field::Value(_) | Field::Map(_) | Field::Special(Special::Delete, _) => {
                out.push(joined(path));
            }
            Field::Special(..) => {}
        }
    }
}

/// The REST form of a document's fields, without its special values.
fn fields_of(entries: &[(String, Field)], root: &str) -> Value {
    let fields: Map<String, Value> = entries
        .iter()
        .filter_map(|(name, item)| Some((name.clone(), item.value(root)?)))
        .collect();
    Value::Object(fields)
}

/// Gives a write its transforms, if it has any.
fn transformed(mut write: Value, transforms: Vec<Value>) -> Value {
    if !transforms.is_empty() {
        write["updateTransforms"] = Value::Array(transforms);
    }
    write
}

/// The whole name of what a collection is in: a document, or the root when `parent` is empty.
fn parent_name(root: &str, parent: &[String]) -> String {
    if parent.is_empty() {
        root.to_string()
    } else {
        format!("{root}/{}", parent.join("/"))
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
                self.document(root, &format!("{root}/{path}"))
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

    /// What follows `doc(path)`: nothing or `get()`, which read it, or one write of it. `name`
    /// is the document's whole name.
    fn document(&mut self, root: &str, name: &str) -> Result<Value, RequestError> {
        let get = json!({"get": {"name": name}});
        self.skip_space();
        if self.peek() != Some(b'.') {
            return Ok(get);
        }
        self.pos += 1;
        let (method, at) = self.call()?;
        let write = match method {
            "get" => {
                self.expect(b')')?;
                return Ok(get);
            }
            "set" => self.set(root, name)?,
            "update" => self.update(root, name)?,
            "delete" => {
                self.expect(b')')?;
                json!({"delete": name})
            }
            _ => {
                return Err(error(
                    at,
                    format!(
                        "{method}(…) does not follow doc(…): only get(), set(…), update(…) and delete()"
                    ),
                ));
            }
        };
        self.nothing_after(method)?;
        Ok(json!({"commit": {"writes": [write]}}))
    }

    /// A write is the whole statement: a call after it is refused, saying so.
    fn nothing_after(&mut self, method: &str) -> Result<(), RequestError> {
        self.skip_space();
        if self.peek() == Some(b'.') {
            return Err(self.error(format!("nothing follows {method}(…)")));
        }
        Ok(())
    }

    /// A document's data, `{…}`, and where it starts.
    fn data(&mut self, method: &str) -> Result<(Vec<(String, Field)>, usize), RequestError> {
        self.skip_space();
        let at = self.pos;
        // The document's own brackets are not a level of any field's value.
        match self.field_within(MAX_DEPTH + 1) {
            Ok(Field::Map(entries)) => Ok((entries, at)),
            Ok(Field::Value(_) | Field::Special(..)) => Err(error(
                at,
                format!("{method}(…) takes a document's fields: {{ \"name\": value }}"),
            )),
            Err(refused) => Err(refused),
        }
    }

    /// `set(data)` or `set(data, {"merge": true})`, after its bracket: the whole document, or
    /// the fields given of it. Either creates it when it is not there.
    fn set(&mut self, root: &str, name: &str) -> Result<Value, RequestError> {
        let (entries, at) = self.data("set")?;
        let mut merge = false;
        if self.more_arguments()? {
            self.skip_space();
            let options_at = self.pos;
            merge = match self.literal()? {
                Literal::Map(options) => match options.as_slice() {
                    [(key, Literal::Bool(merge))] if key == "merge" => Some(*merge),
                    _ => None,
                },
                _ => None,
            }
            .ok_or_else(|| error(options_at, "set's only option is {\"merge\": true}"))?;
            self.expect(b')')?;
        }
        let data = Field::Map(entries);
        data.writable(at)?;
        if !merge && let Some(deletion_at) = data.deletion() {
            return Err(error(
                deletion_at,
                "deleteField() needs {\"merge\": true} here: without it, set(…) leaves only the fields it is given",
            ));
        }
        let Field::Map(entries) = &data else {
            unreachable!("made above");
        };
        let mut write = json!({"update": {"name": name, "fields": fields_of(entries, root)}});
        if merge {
            let mut paths = Vec::new();
            for (name, item) in entries {
                item.merged_paths(&mut vec![name.clone()], &mut paths);
            }
            write["updateMask"] = json!({"fieldPaths": paths});
        }
        let mut transforms = Vec::new();
        data.transforms(&mut Vec::new(), root, &mut transforms);
        Ok(transformed(write, transforms))
    }

    /// `update(data)`, after its bracket: each key is a field's path, whose whole value is
    /// replaced, on a document that must exist.
    fn update(&mut self, root: &str, name: &str) -> Result<Value, RequestError> {
        let (entries, at) = self.data("update")?;
        self.expect(b')')?;
        if entries.is_empty() {
            return Err(error(at, "update(…) takes at least one field"));
        }
        let mut changes: Vec<(Vec<String>, Field)> = Vec::new();
        for (key, item) in entries {
            let path = field_segments(&key, at)?;
            path.iter().try_for_each(|name| writable_name(name, at))?;
            item.writable(at)?;
            if let Field::Map(_) = &item
                && let Some(deletion_at) = item.deletion()
            {
                return Err(error(
                    deletion_at,
                    "in update(…), deleteField() is given to a field's whole path: \"a.b\": deleteField()",
                ));
            }
            // Each name of the path but the first is inside a map.
            if path.len() - 1 + item.depth() > MAX_DEPTH {
                return Err(too_deep(at));
            }
            changes.push((path, item));
        }
        // A field given twice, or inside another that is given, has no one value.
        let mut given: HashSet<&[String]> = HashSet::new();
        for (path, _) in &changes {
            if !given.insert(path) {
                return Err(error(at, format!("{} is given twice", joined(path))));
            }
        }
        for (path, _) in &changes {
            if let Some(above) = (1..path.len()).find(|n| given.contains(&path[..*n])) {
                return Err(error(
                    at,
                    format!(
                        "{} is inside {}, which is given too",
                        joined(path),
                        joined(&path[..above])
                    ),
                ));
            }
        }
        // A field the server works out is not in the mask, which would first delete it; one that is
        // deleted is there without a value.
        let mut paths = Vec::new();
        let mut fields = Map::new();
        let mut transforms = Vec::new();
        for (path, item) in &changes {
            match item.value(root) {
                Some(value) => {
                    paths.push(joined(path));
                    put_field(&mut fields, path, value);
                }
                None if item.deletion().is_some() => paths.push(joined(path)),
                None => {}
            }
            item.transforms(&mut path.clone(), root, &mut transforms);
        }
        Ok(transformed(
            json!({
                "update": {"name": name, "fields": fields},
                "updateMask": {"fieldPaths": paths},
                "currentDocument": {"exists": true},
            }),
            transforms,
        ))
    }

    /// `add(data)`, after its bracket: a new document of the collection, whose id the server
    /// gives.
    fn add(&mut self, root: &str, parent: &[String], id: &str) -> Result<Value, RequestError> {
        let (entries, at) = self.data("add")?;
        self.expect(b')')?;
        self.nothing_after("add")?;
        let data = Field::Map(entries);
        data.writable(at)?;
        if let Some(special_at) = data.special() {
            return Err(error(
                special_at,
                "add(…) takes no special value: give the document an id, doc(\"collection/id\").set(…)",
            ));
        }
        Ok(json!({"create": {
            "parent": parent_name(root, parent),
            "collectionId": id,
            "document": {"fields": data.value(root).expect("a map")["mapValue"]["fields"]},
        }}))
    }

    fn query(&mut self, root: &str, source: Source) -> Result<Value, RequestError> {
        let mut filters: Vec<Value> = Vec::new();
        let mut order: Vec<Value> = Vec::new();
        let mut limit: Option<i64> = None;
        let mut offset: Option<i64> = None;
        let mut select: Option<Vec<Value>> = None;
        let mut ended = false;
        let mut first = true;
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
            let alone = std::mem::replace(&mut first, false);
            match name {
                "add" => match &source {
                    Source::Collection { parent, id } if alone => {
                        return self.add(root, parent, id);
                    }
                    Source::Collection { .. } | Source::Group { .. } => {
                        return Err(error(at, "add(…) follows collection(…) and nothing else"));
                    }
                },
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
                            "{name}(…) is not read: a query takes where, orderBy, limit, offset, select and get, and a collection takes add"
                        ),
                    ));
                }
            }
        }
        let (parent, from) = match &source {
            Source::Collection { parent, id } => (
                parent_name(root, parent),
                json!({"collectionId": id, "allDescendants": false}),
            ),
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
        self.literal_within(MAX_DEPTH)
    }

    /// A value with at most `levels` maps and lists one inside another.
    fn literal_within(&mut self, levels: usize) -> Result<Literal, RequestError> {
        self.skip_space();
        let at = self.pos;
        match self.peek() {
            Some(b'[' | b'{') if levels == 0 => Err(too_deep(at)),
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
                    items.push(self.literal_within(levels - 1)?);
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
            Some(b'{') => Ok(Literal::Map(
                self.entries(|parser| parser.literal_within(levels - 1))?,
            )),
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
                        check_timestamp(&text).map_err(|why| error(text_at, why))?;
                        Ok(Literal::Timestamp(text))
                    }
                    "ref" => {
                        self.expect(b'(')?;
                        let (path, path_at) = self.string_argument()?;
                        self.expect(b')')?;
                        document_path(&path, path_at)?;
                        Ok(Literal::Reference(path))
                    }
                    _ if Special::NAMES.contains(&word) => Err(error(
                        at,
                        format!(
                            "{word}(…) is only what a field is given in set(…) or update(…), not in a list or a query"
                        ),
                    )),
                    _ => Err(error(at, format!("{word} is not a value"))),
                }
            }
            None => Err(self.error("expected a value")),
        }
    }

    /// A map from its `{` to its `}`, each value read by `item`.
    fn entries<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Result<T, RequestError>,
    ) -> Result<Vec<(String, T)>, RequestError> {
        self.expect(b'{')?;
        let mut entries: Vec<(String, T)> = Vec::new();
        self.skip_space();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(entries);
        }
        loop {
            let (key, key_at) = self.string_argument()?;
            if entries.iter().any(|(k, _)| *k == key) {
                return Err(error(key_at, format!("the key {key:?} is given twice")));
            }
            self.expect(b':')?;
            entries.push((key, item(self)?));
            self.skip_space();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(entries);
                }
                _ => return Err(self.error("expected `,` or `}`")),
            }
        }
    }

    /// What a write gives a field, with at most `levels` maps and lists one inside another: a
    /// value or a special one, itself or inside maps.
    fn field_within(&mut self, levels: usize) -> Result<Field, RequestError> {
        self.skip_space();
        let at = self.pos;
        if self.peek() == Some(b'{') {
            if levels == 0 {
                return Err(too_deep(at));
            }
            return Ok(Field::Map(
                self.entries(|parser| parser.field_within(levels - 1))?,
            ));
        }
        let special = match self.word() {
            Some("serverTimestamp") => {
                self.expect(b'(')?;
                self.expect(b')')?;
                Special::ServerTime
            }
            Some("deleteField") => {
                self.expect(b'(')?;
                self.expect(b')')?;
                Special::Delete
            }
            Some("increment") => {
                self.expect(b'(')?;
                self.skip_space();
                let by_at = self.pos;
                let by = match self.literal()? {
                    by @ (Literal::Integer(_) | Literal::Double(_)) => by,
                    _ => return Err(error(by_at, "increment(…) takes a number")),
                };
                self.expect(b')')?;
                Special::Increment(by)
            }
            Some(name @ "arrayUnion") => Special::Union(self.elements(name, levels, at)?),
            Some(name @ "arrayRemove") => Special::Remove(self.elements(name, levels, at)?),
            _ => {
                self.pos = at;
                return Ok(Field::Value(self.literal_within(levels)?));
            }
        };
        Ok(Field::Special(special, at))
    }

    /// The elements `name` (`arrayUnion` or `arrayRemove`), written at `at`, is given: at least
    /// one. The list they are for is a level.
    fn elements(
        &mut self,
        name: &str,
        levels: usize,
        at: usize,
    ) -> Result<Vec<Literal>, RequestError> {
        let within = levels.checked_sub(1).ok_or_else(|| too_deep(at))?;
        self.expect(b'(')?;
        let mut items = vec![self.element(name, within)?];
        while self.more_arguments()? {
            items.push(self.element(name, within)?);
        }
        Ok(items)
    }

    /// One element for `name`. Not a list: Firestore keeps none directly inside another, and the
    /// emulator, which does, would hide that the elements were meant one by one.
    fn element(&mut self, name: &str, levels: usize) -> Result<Literal, RequestError> {
        self.skip_space();
        if self.peek() == Some(b'[') {
            return Err(self.error(format!(
                r#"{name}(…) takes the elements one by one, not a list of them: {name}("a", "b")"#
            )));
        }
        self.literal_within(levels)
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
        } else if !lexeme.contains(['.', 'e', 'E']) && lexeme.parse::<i64>().is_err() {
            // As a decimal it would be rounded without a word.
            Err(error(
                start,
                format!(
                    "a whole number is from {} to {}: write {lexeme}.0 for a decimal, which may be rounded",
                    i64::MIN,
                    i64::MAX
                ),
            ))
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

/// The refusal of a value with more than [`MAX_DEPTH`] levels.
fn too_deep(at: usize) -> RequestError {
    error(
        at,
        format!("a value has at most {MAX_DEPTH} maps and lists one inside another"),
    )
}

/// RFC 3339 as Firestore takes it: `YYYY-MM-DDTHH:MM:SS`, optional fraction, `Z` or `±HH:MM`,
/// of a day and a time that exist. A server may take February 30 as March 2 without a word
/// (the emulator does), so a mistake would be kept as another day.
fn check_timestamp(text: &str) -> Result<(), String> {
    let parts = timestamp_parts(text)
        .ok_or("a timestamp is RFC 3339: 2024-05-01T12:00:00Z or with an offset")?;
    let [
        year,
        month,
        day,
        hour,
        minute,
        second,
        ahead_hour,
        ahead_minute,
    ] = parts;
    let within = |what: &str, value: u32, from: u32, to: u32| {
        if (from..=to).contains(&value) {
            Ok(())
        } else {
            Err(format!(
                "a timestamp's {what} is from {from:02} to {to:02}, not {value:02}"
            ))
        }
    };
    if year == 0 {
        return Err("a timestamp's year is from 0001 to 9999".to_string());
    }
    within("month", month, 1, 12)?;
    let leap = year.is_multiple_of(4) && !year.is_multiple_of(100) || year.is_multiple_of(400);
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1..=days).contains(&day) {
        return Err(format!(
            "{} does not exist: that month has {days} days",
            &text[..10]
        ));
    }
    within("hour", hour, 0, 23)?;
    within("minute", minute, 0, 59)?;
    // Firestore keeps no leap second: 23:59:60 would become the next day.
    within("second", second, 0, 59)?;
    within("offset's hours", ahead_hour, 0, 23)?;
    within("offset's minutes", ahead_minute, 0, 59)
}

/// The numbers of an RFC 3339 timestamp (year, month, day, hour, minute, second and its offset's
/// hours and minutes, 0 for `Z`), or nothing when it is not written as one.
fn timestamp_parts(text: &str) -> Option<[u32; 8]> {
    let b = text.as_bytes();
    let number = |range: std::ops::Range<usize>| {
        b.get(range)?.iter().try_fold(0u32, |n, c| {
            c.is_ascii_digit().then(|| n * 10 + u32::from(c - b'0'))
        })
    };
    let is = |at: usize, wanted: &[u8]| b.get(at).is_some_and(|c| wanted.contains(c));
    if !(is(4, b"-") && is(7, b"-") && is(10, b"Tt") && is(13, b":") && is(16, b":")) {
        return None;
    }
    let mut end = 19;
    if is(end, b".") {
        let digits = b[end + 1..].iter().take_while(|c| c.is_ascii_digit());
        let count = digits.count();
        if !(1..=9).contains(&count) {
            return None;
        }
        end += 1 + count;
    }
    let (ahead_hour, ahead_minute) = match b.get(end..)? {
        [b'Z' | b'z'] => (0, 0),
        [b'+' | b'-', _, _, b':', _, _] => (number(end + 1..end + 3)?, number(end + 4..end + 6)?),
        _ => return None,
    };
    Some([
        number(0..4)?,
        number(5..7)?,
        number(8..10)?,
        number(11..13)?,
        number(14..16)?,
        number(17..19)?,
        ahead_hour,
        ahead_minute,
    ])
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
    fn a_date_or_a_time_that_does_not_exist_is_refused() {
        let read =
            |t: &str| to_request(&format!(r#"doc("a/b").set({{"t": timestamp("{t}")}})"#), DB);
        for good in [
            "2024-02-29T00:00:00Z",
            "2000-02-29T00:00:00Z",
            "2023-02-28T23:59:59.999999999Z",
            "2024-04-30T00:00:00Z",
            "2024-12-31T00:00:00-23:59",
            "0001-01-01T00:00:00Z",
            "9999-12-31T23:59:59Z",
        ] {
            assert!(read(good).is_ok(), "{good}");
        }
        for (bad, why) in [
            (
                "2023-02-29T00:00:00Z",
                "2023-02-29 does not exist: that month has 28 days",
            ),
            ("1900-02-29T00:00:00Z", "28 days"),
            ("2024-02-30T00:00:00Z", "29 days"),
            ("2024-04-31T00:00:00Z", "30 days"),
            ("2024-01-32T00:00:00Z", "31 days"),
            ("2024-01-00T00:00:00Z", "does not exist"),
            ("0000-01-01T00:00:00Z", "year is from 0001"),
            ("2024-00-01T00:00:00Z", "month is from 01 to 12, not 00"),
            ("2024-13-01T00:00:00Z", "month is from 01 to 12, not 13"),
            ("2024-01-01T24:00:00Z", "hour is from 00 to 23"),
            ("2024-01-01T00:60:00Z", "minute is from 00 to 59"),
            ("2016-12-31T23:59:60Z", "second is from 00 to 59"),
            ("2024-01-01T00:00:00+24:00", "offset's hours"),
            ("2024-01-01T00:00:00+01:60", "offset's minutes"),
            ("2024-01-01T00:00:00", "RFC 3339"),
            ("2024-01-01T00:00:00.Z", "RFC 3339"),
            ("2024-01-01T00:00:00.1234567890Z", "RFC 3339"),
            ("2024-01-01T00:00:0", "RFC 3339"),
            ("2024-01-01T00:00:00Zé", "RFC 3339"),
            ("20é4-01-01T00:00:00Z", "RFC 3339"),
        ] {
            let e = read(bad).expect_err(bad);
            assert!(e.message.contains(why), "{bad}: {}", e.message);
            assert_eq!(e.position, 31, "{bad}: at the text of the timestamp");
        }
    }

    #[test]
    fn a_value_nested_too_deep_is_refused_before_going_down() {
        let lists = |n: usize| format!("{}1{}", "[".repeat(n), "]".repeat(n));
        let maps = |n: usize| format!("{}1{}", r#"{"a":"#.repeat(n), "}".repeat(n));
        // The most Firestore takes in a field's value: the document's own brackets do not count.
        for value in [lists(MAX_DEPTH), maps(MAX_DEPTH)] {
            write(&format!(r#"doc("a/b").set({{"f": {value}}})"#));
            write(&format!(r#"doc("a/b").update({{"f": {value}}})"#));
            request(&format!(r#"collection("c").add({{"f": {value}}})"#));
        }
        request(&format!(
            r#"collection("c").where("f", "==", {})"#,
            maps(MAX_DEPTH)
        ));
        for n in [MAX_DEPTH + 1, 100_000] {
            for value in [lists(n), maps(n)] {
                for before in [
                    r#"doc("a/b").set({"f": "#,
                    r#"doc("a/b").update({"f": "#,
                    r#"collection("c").add({"f": "#,
                    r#"collection("c").where("f", "==", "#,
                ] {
                    let e = refused(&format!("{before}{value}"));
                    assert!(e.message.contains("at most 20"), "{before}: {}", e.message);
                    let level = if value.starts_with('[') { 1 } else { 5 };
                    assert_eq!(e.position, before.len() + MAX_DEPTH * level, "{before}");
                }
            }
        }
        // A path's names are levels too.
        let path = |names: usize| vec!["a"; names].join(".");
        write(&format!(r#"doc("a/b").update({{"{}": 1}})"#, path(21)));
        write(&format!(r#"doc("a/b").update({{"{}": [1]}})"#, path(20)));
        for (names, value) in [(22, "1"), (21, "[1]"), (100_000, "1")] {
            let e = refused(&format!(
                r#"doc("a/b").update({{"{}": {value}}})"#,
                path(names)
            ));
            assert!(e.message.contains("at most 20"), "{names}: {}", e.message);
        }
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
        let e = refused(r#"collection("users").count()"#);
        assert_eq!(e.position, 20);
        assert!(e.message.contains("count(…) is not read"));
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
            refused(r#"doc("users/alice").collection("orders")"#)
                .message
                .contains("only get(), set(…), update(…) and delete()")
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

    /// The one write of a `commit`.
    fn write(statement: &str) -> Value {
        let mut r = request(statement);
        assert_eq!(request_class(&r), RequestClass::Write, "{statement}");
        let writes = r["commit"]["writes"].as_array_mut().expect("writes");
        assert_eq!(writes.len(), 1);
        writes.remove(0)
    }

    #[test]
    fn set_replaces_a_document_or_merges_the_fields_given() {
        let name = format!("{ROOT}/users/alice");
        assert_eq!(
            write(r#"db.doc("users/alice").set({"n": 1, "address": {"city": "Madrid"}});"#),
            json!({"update": {"name": name, "fields": {
                "n": {"integerValue": "1"},
                "address": {"mapValue": {"fields": {"city": {"stringValue": "Madrid"}}}},
            }}})
        );
        // Only the values are in the mask: what is beside them stays. A list and an empty map
        // are values; a name that is not plain is quoted.
        let merged = write(
            r#"doc("users/alice").set({"a": {"b": 1, "c d": {"e.f": [1]}, "m": {}}, "n": null}, {"merge": true})"#,
        );
        assert_eq!(
            merged["updateMask"],
            json!({"fieldPaths": ["a.b", "a.`c d`.`e.f`", "a.m", "n"]})
        );
        assert!(merged.get("currentDocument").is_none());
        // Nothing to merge changes nothing: the mask is there, and empty.
        assert_eq!(
            write(r#"doc("users/alice").set({}, {"merge": true})"#),
            json!({"update": {"name": name, "fields": {}}, "updateMask": {"fieldPaths": []}})
        );
        assert!(
            write(r#"doc("users/alice").set({"a": 1}, {"merge": false})"#)
                .get("updateMask")
                .is_none()
        );
    }

    #[test]
    fn update_changes_fields_by_their_path_on_a_document_that_exists() {
        assert_eq!(
            write(
                r#"doc("users/alice").update({"address.city": "Lugo", "address.`zip code`": "1", "tags": {"x": 1}})"#
            ),
            json!({
                "update": {"name": format!("{ROOT}/users/alice"), "fields": {
                    "address": {"mapValue": {"fields": {
                        "city": {"stringValue": "Lugo"},
                        "zip code": {"stringValue": "1"},
                    }}},
                    "tags": {"mapValue": {"fields": {"x": {"integerValue": "1"}}}},
                }},
                "updateMask": {"fieldPaths": ["address.city", "address.`zip code`", "tags"]},
                "currentDocument": {"exists": true},
            })
        );
        for (statement, why) in [
            (r#"doc("u/a").update({})"#, "at least one field"),
            (
                r#"doc("u/a").update({"a": 1, "a.b": 2})"#,
                "a.b is inside a",
            ),
            (
                r#"doc("u/a").update({"a.b.c": 1, "a": 2})"#,
                "a.b.c is inside a",
            ),
            (
                r#"doc("u/a").update({"a": 1, "`a`": 2})"#,
                "a is given twice",
            ),
            (r#"doc("u/a").update({"a..b": 1})"#, "segment is empty"),
            (r#"doc("u/a").update({"__name__": 1})"#, "reserves"),
        ] {
            let e = refused(statement);
            assert!(e.message.contains(why), "{statement}: {e}");
        }
    }

    #[test]
    fn what_the_server_works_out_is_a_transform_and_not_in_the_mask() {
        let name = format!("{ROOT}/users/alice");
        assert_eq!(
            write(
                r#"doc("users/alice").update({"n": increment(-2), "x.`y z`": increment(0.5), "seen": serverTimestamp(), "tags": arrayUnion("a", {"b": 1}), "old": arrayRemove(ref("users/bob")), "gone.away": deleteField(), "m": {"at": serverTimestamp(), "k": 1}})"#
            ),
            json!({
                "update": {"name": name, "fields": {
                    "m": {"mapValue": {"fields": {"k": {"integerValue": "1"}}}},
                }},
                "updateMask": {"fieldPaths": ["gone.away", "m"]},
                "currentDocument": {"exists": true},
                "updateTransforms": [
                    {"fieldPath": "n", "increment": {"integerValue": "-2"}},
                    {"fieldPath": "x.`y z`", "increment": {"doubleValue": 0.5}},
                    {"fieldPath": "seen", "setToServerValue": "REQUEST_TIME"},
                    {"fieldPath": "tags", "appendMissingElements": {"values": [
                        {"stringValue": "a"},
                        {"mapValue": {"fields": {"b": {"integerValue": "1"}}}}]}},
                    {"fieldPath": "old", "removeAllFromArray": {"values": [
                        {"referenceValue": format!("{ROOT}/users/bob")}]}},
                    {"fieldPath": "m.at", "setToServerValue": "REQUEST_TIME"},
                ],
            })
        );
        // A write of nothing else has a mask, and empty: without one it would replace the document.
        assert_eq!(
            write(r#"doc("users/alice").update({"n": increment(1)})"#)["updateMask"],
            json!({"fieldPaths": []})
        );
        // The whole document, and the fields the server works out: no mask.
        assert_eq!(
            write(r#"doc("users/alice").set({"a": 1, "at": serverTimestamp()})"#),
            json!({
                "update": {"name": name, "fields": {"a": {"integerValue": "1"}}},
                "updateTransforms": [{"fieldPath": "at", "setToServerValue": "REQUEST_TIME"}],
            })
        );
        let merged = write(
            r#"doc("users/alice").set({"m": {"n": increment(1), "gone": deleteField()}, "only": {"at": serverTimestamp()}}, {"merge": true})"#,
        );
        assert_eq!(merged["updateMask"], json!({"fieldPaths": ["m.gone"]}));
        assert_eq!(
            merged["updateTransforms"],
            json!([
                {"fieldPath": "m.n", "increment": {"integerValue": "1"}},
                {"fieldPath": "only.at", "setToServerValue": "REQUEST_TIME"},
            ])
        );
        // Deleting a field takes no transform.
        assert!(
            write(r#"doc("users/alice").update({"a": deleteField()})"#)
                .get("updateTransforms")
                .is_none()
        );
    }

    #[test]
    fn a_special_value_where_it_means_nothing_is_refused_at_its_place() {
        for (statement, place, why) in [
            (
                r#"doc("u/a").set({"a": {"b": deleteField()}})"#,
                "deleteField",
                "needs {\"merge\": true}",
            ),
            (
                r#"doc("u/a").update({"a": {"b": deleteField()}})"#,
                "deleteField",
                "whole path",
            ),
            (
                r#"collection("u").add({"n": 1, "at": serverTimestamp()})"#,
                "serverTimestamp",
                "add(…) takes no special value",
            ),
            (
                r#"doc("u/a").set({"a": [serverTimestamp()]})"#,
                "serverTimestamp",
                "not in a list",
            ),
            (
                r#"doc("u/a").update({"a": arrayUnion(increment(1))})"#,
                "increment",
                "not in a list",
            ),
            (
                r#"collection("u").where("a", "<", serverTimestamp())"#,
                "serverTimestamp",
                "or a query",
            ),
            (
                r#"doc("u/a").update({"a": increment("1")})"#,
                r#""1""#,
                "takes a number",
            ),
            (
                r#"doc("u/a").update({"a": increment()})"#,
                ")})",
                "expected a value",
            ),
            (
                r#"doc("u/a").update({"a": arrayUnion()})"#,
                ")})",
                "expected a value",
            ),
            (
                r#"doc("u/a").update({"a": serverTimestamp(1)})"#,
                "1)",
                "expected `)`",
            ),
            (
                r#"doc("u/a").set(serverTimestamp())"#,
                "serverTimestamp",
                "takes a document's fields",
            ),
            (
                r#"doc("u/a").update({"a": arrayUnion({"__x__": 1})})"#,
                "{\"a\"",
                "reserves",
            ),
            (
                r#"doc("u/a").update({"a": increment(1), "a.b": 1})"#,
                "{\"a\"",
                "a.b is inside a",
            ),
        ] {
            let e = refused(statement);
            assert!(e.message.contains(why), "{statement}: {e}");
            assert_eq!(e.position, statement.find(place).unwrap(), "{statement}");
        }
        // The list the elements are for is a level of the field's value.
        let nested = |n: usize| {
            let (open, close) = (r#"{"b":"#.repeat(n), "}".repeat(n));
            format!(r#"doc("u/a").set({{"a": arrayUnion({open}1{close})}})"#)
        };
        assert!(to_request(&nested(MAX_DEPTH - 1), DB).is_ok());
        assert!(refused(&nested(MAX_DEPTH)).message.contains("20"));
        assert!(to_request(&nested(100_000), DB).is_err());
    }

    #[test]
    fn a_list_given_to_a_list_change_is_refused_with_what_to_write() {
        for name in ["arrayUnion", "arrayRemove"] {
            for (given, place) in [(r#"["a", "b"]"#, "["), ("[]", "["), (r#""a", ["b"]"#, "[")] {
                let statement = format!(r#"doc("u/a").update({{"a": {name}({given})}})"#);
                let e = refused(&statement);
                assert!(
                    e.message.contains(&format!(r#"{name}("a", "b")"#)),
                    "{statement}: {e}"
                );
                assert_eq!(e.position, statement.find(place).unwrap(), "{statement}");
            }
            // A list inside an element that is a map is one Firestore takes.
            write(&format!(
                r#"doc("u/a").update({{"a": {name}({{"b": [1]}})}})"#
            ));
        }
    }

    #[test]
    fn a_whole_number_firestore_cannot_keep_is_refused_and_not_rounded() {
        let sent = |number: &str| {
            let plain = request(&format!(r#"collection("u").where("a", "==", {number})"#));
            let by = write(&format!(
                r#"doc("u/a").update({{"a": increment({number})}})"#
            ));
            let value =
                plain["runQuery"]["structuredQuery"]["where"]["fieldFilter"]["value"].clone();
            assert!(by.to_string().contains(&value.to_string()), "{by}");
            value
        };
        for whole in ["9223372036854775807", "-9223372036854775808", "0"] {
            assert_eq!(sent(whole), json!({"integerValue": whole}));
        }
        // With a point or an exponent it is a decimal, as it says itself.
        assert_eq!(
            sent("99999999999999999999.0"),
            json!({"doubleValue": 99999999999999999999.0})
        );
        assert_eq!(sent("1e20"), json!({"doubleValue": 1e20}));
        assert_eq!(sent("-0"), json!({"doubleValue": -0.0}));
        for number in [
            "9223372036854775808",
            "18446744073709551616",
            "99999999999999999999",
            "-9223372036854775809",
        ] {
            for statement in [
                format!(r#"doc("u/a").update({{"a": increment({number})}})"#),
                format!(r#"doc("u/a").set({{"a": [{number}]}})"#),
                format!(r#"collection("u").add({{"a": {number}}})"#),
                format!(r#"collection("u").where("a", ">", {number})"#),
            ] {
                let e = refused(&statement);
                assert!(
                    e.message.contains(&format!("{number}.0")),
                    "{statement}: {e}"
                );
                assert_eq!(e.position, statement.find(number).unwrap(), "{statement}");
            }
        }
    }

    #[test]
    fn delete_is_of_one_document_and_add_leaves_its_id_to_the_server() {
        assert_eq!(
            write(r#"doc("users/alice").delete()"#),
            json!({"delete": format!("{ROOT}/users/alice")})
        );
        let added = request(r#"collection("users/alice/orders").add({"by": ref("users/bob")})"#);
        assert_eq!(
            added,
            json!({"create": {
                "parent": format!("{ROOT}/users/alice"),
                "collectionId": "orders",
                "document": {"fields": {"by": {"referenceValue": format!("{ROOT}/users/bob")}}},
            }})
        );
        assert_eq!(request_class(&added), RequestClass::Write);
        // The guard's reading and the one that is sent are the same.
        let statement = r#"collection("users").add({})"#;
        assert_eq!(request(statement), request(statement));
        assert_eq!(request(statement)["create"]["parent"], ROOT);
    }

    #[test]
    fn a_write_that_is_not_whole_is_refused() {
        for (statement, why) in [
            (r#"doc("u/a").set()"#, "expected a value"),
            (r#"doc("u/a").set(1)"#, "takes a document's fields"),
            (r#"doc("u/a").set([{"a": 1}])"#, "takes a document's fields"),
            (r#"doc("u/a").set({"a": 1}, {"merge": 1})"#, "only option"),
            (
                r#"doc("u/a").set({"a": 1}, {"mergeFields": ["a"]})"#,
                "only option",
            ),
            (
                r#"doc("u/a").set({"a": 1}, {"merge": true}, 1)"#,
                "expected",
            ),
            (r#"doc("u/a").set({"a": now()})"#, "is not a value"),
            (r#"doc("u/a").set({"": 1})"#, "name is empty"),
            (r#"doc("u/a").set({"m": [{"__x__": 1}]})"#, "reserves"),
            (r#"doc("u/a").set({"a": 1}).get()"#, "nothing follows set"),
            (r#"doc("u/a").delete().delete()"#, "nothing follows delete"),
            (r#"doc("u/a").delete({"exists": true})"#, "expected"),
            (r#"doc("u/a").add({"a": 1})"#, "does not follow doc"),
            (r#"doc("u").set({"a": 1})"#, "even"),
            (
                r#"collection("u").add({"a": 1}).get()"#,
                "nothing follows add",
            ),
            (r#"collection("u").add("a")"#, "takes a document's fields"),
            (
                r#"collection("u").where("a", "==", 1).add({})"#,
                "nothing else",
            ),
            (r#"collectionGroup("u").add({})"#, "nothing else"),
            // Nothing writes by a filter.
            (r#"collection("u").delete()"#, "is not read"),
            (
                r#"collection("u").where("a", "==", 1).delete()"#,
                "is not read",
            ),
            (r#"collection("u").update({"a": 1})"#, "is not read"),
        ] {
            let e = refused(statement);
            assert!(e.message.contains(why), "{statement}: {e}");
        }
    }

    #[test]
    fn only_the_requests_of_this_language_are_known() {
        assert_eq!(
            request_class(&request(r#"collection("u")"#)),
            RequestClass::Read
        );
        assert_eq!(request_class(&request(r#"doc("u/a")"#)), RequestClass::Read);
        for unknown in [
            json!({"commit": {}}),
            json!({"commit": {"writes": []}}),
            json!({"commit": {"writes": {}}}),
            json!({"commit": {"writes": [{}]}}),
            json!({"commit": {"writes": [{"transform": {}}]}}),
            json!({"commit": {"writes": [{"delete": "x"}, {"verify": "x"}]}}),
            json!({"commit": {"writes": [{"delete": "x", "update": {}}]}}),
            json!({"commit": {"writes": [{"update": {}, "updateTransforms": []}]}}),
            json!({"commit": {"writes": [{"update": {}, "updateTransforms": {}}]}}),
            json!({"commit": {"writes": [{"update": {}, "updateTransforms": [{"fieldPath": "a"}]}]}}),
            json!({"commit": {"writes": [{"update": {}, "updateTransforms": [
                {"fieldPath": "a", "maximum": {"integerValue": "1"}}]}]}}),
            json!({"commit": {"writes": [{"update": {}, "updateTransforms": [
                {"increment": {}, "setToServerValue": "REQUEST_TIME"}]}]}}),
            json!({"commit": {"writes": [{"update": {}, "updateTransforms": [
                {"fieldPath": "a", "increment": {"integerValue": "1"}},
                {"fieldPath": "b", "setToServerValue": "OTHER"}]}]}}),
            json!({"commit": {"writes": [{"delete": "x", "updateTransforms": [
                {"fieldPath": "a", "setToServerValue": "REQUEST_TIME"}]}]}}),
            json!({"commit": {"writes": [{"delete": "x"}], "transaction": "t"}}),
            json!({"get": {}, "commit": {}}),
            json!({"batchWrite": {}}),
        ] {
            assert_eq!(request_class(&unknown), RequestClass::Unknown, "{unknown}");
        }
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
