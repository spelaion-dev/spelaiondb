//! CouchDB's routes, for the HTTP request language (ADR-056, SDB-333). The request is the
//! one every HTTP engine shares (`to_request`); what is CouchDB's own is which routes read,
//! write, drop or run code, and what the explorer opens.
//!
//! The explorer's contract with the plugin: each database is a schema, and its objects are
//! [`ALL_DOCS`] (the database's documents), each design document (`_design/<name>`) and each
//! of its views (`_design/<name>/_view/<view>`), all of kind `Collection`.

use spelaion_driver_api::RequestClass;

/// The object that stands for a database's documents in the explorer.
pub const ALL_DOCS: &str = "_all_docs";

/// How many documents or rows the explorer's requests ask for.
const BROWSE_LIMIT: u32 = 200;

/// Path segments that run a design document's JavaScript on the server (show, list, update
/// and rewrite functions): the core cannot see what that code does.
const RUNS_CODE: [&str; 4] = ["_show", "_list", "_update", "_rewrite"];

/// Server routes and databases whose changes administer the server: its configuration, its
/// nodes, sessions, users and replications. A change there is not a data change the core can
/// name.
const ADMINISTERS: [&str; 8] = [
    "_node",
    "_config",
    "_session",
    "_replicate",
    "_reshard",
    "_cluster_setup",
    "_users",
    "_replicator",
];

/// What a CouchDB request is to the guard. `path` has been checked by `validate_path` and has
/// no trailing `/`. GET and HEAD read, unless they run a design document's code; POST reads
/// only on the routes that take a query in their body.
pub fn request_class(method: &str, path: &str) -> RequestClass {
    let segments: Vec<&str> = if path == "/" {
        Vec::new()
    } else {
        path.split('/').skip(1).collect()
    };
    // `/a//b` names something CouchDB might read differently from the core: not a route the
    // lists know.
    if segments.iter().any(|segment| segment.is_empty()) {
        return RequestClass::Unknown;
    }
    if segments.iter().any(|segment| RUNS_CODE.contains(segment)) {
        return RequestClass::Unknown;
    }
    match method {
        "GET" | "HEAD" => RequestClass::Read,
        "DELETE" => delete_class(&segments),
        "POST" if reads_with_post(&segments) => RequestClass::Read,
        "POST" | "PUT" | "PATCH" => {
            if administers(&segments) {
                RequestClass::Unknown
            } else if segments.get(1) == Some(&"_purge") {
                // Purging removes documents and their history for good, past any revision.
                RequestClass::Drop
            } else {
                RequestClass::Write
            }
        }
        _ => RequestClass::Unknown,
    }
}

fn administers(segments: &[&str]) -> bool {
    segments
        .first()
        .is_some_and(|first| ADMINISTERS.contains(first))
        || segments.get(1) == Some(&"_security")
}

fn delete_class(segments: &[&str]) -> RequestClass {
    if administers(segments) && segments.len() > 1 {
        return RequestClass::Unknown;
    }
    match segments {
        [] => RequestClass::Unknown,
        // A whole database, `_users` and `_replicator` included.
        [database] if !database.starts_with('_') || is_system_database(database) => {
            RequestClass::Drop
        }
        [_route] => RequestClass::Unknown,
        // A design document holds the database's views and indexes.
        [_, "_design", _] => RequestClass::Drop,
        [_, "_index", ..] => RequestClass::Drop,
        // One document, a local document or an attachment.
        [_, "_local", _] => RequestClass::Write,
        [_, "_design", _, _attachment, ..] => RequestClass::Write,
        [first, document, ..] if !first.starts_with('_') && !document.starts_with('_') => {
            RequestClass::Write
        }
        _ => RequestClass::Unknown,
    }
}

/// The routes where a POST only reads: its body is a query, a list of keys or of revisions.
fn reads_with_post(segments: &[&str]) -> bool {
    match segments {
        ["_dbs_info"] => true,
        [database, rest @ ..] if !database.starts_with('_') || is_system_database(database) => {
            reads_in_database(rest)
        }
        _ => false,
    }
}

fn is_system_database(name: &str) -> bool {
    matches!(name, "_users" | "_replicator" | "_global_changes")
}

fn reads_in_database(rest: &[&str]) -> bool {
    match rest {
        ["_find" | "_explain" | "_bulk_get" | "_revs_diff" | "_missing_revs" | "_changes"] => true,
        ["_all_docs" | "_design_docs" | "_local_docs"] => true,
        ["_all_docs" | "_design_docs" | "_local_docs", "queries"] => true,
        ["_design", _, "_view", _] => true,
        ["_design", _, "_view", _, "queries"] => true,
        // A partitioned database reads the same routes within one partition.
        ["_partition", _, inner @ ..] => {
            matches!(inner, ["_find" | "_explain" | "_all_docs"])
                || matches!(inner, ["_design", _, "_view", _])
        }
        _ => false,
    }
}

/// The request the explorer runs to open `name` of database `database`, or `None` when a name
/// would need escaping: the core's paths are plain, so such a name cannot be opened from the
/// explorer (it can still be typed with `_find` or `_all_docs` and its keys).
pub fn browse_statement(database: &str, name: &str) -> Option<String> {
    if !database_name(database) {
        return None;
    }
    if name == ALL_DOCS {
        return Some(format!(
            "POST /{database}/_find\n{{\"selector\": {{}}, \"limit\": {BROWSE_LIMIT}}}"
        ));
    }
    let design = name.strip_prefix("_design/")?;
    match design.split_once("/_view/") {
        None if plain(design) => Some(format!("GET /{database}/_design/{design}")),
        Some((design, view)) if plain(design) && plain(view) => Some(format!(
            "GET /{database}/_design/{design}/_view/{view}?limit={BROWSE_LIMIT}"
        )),
        _ => None,
    }
}

/// A database name as CouchDB allows it, without `/` (which a plain path cannot carry).
fn database_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b == b'_')
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_$()+-".contains(&b))
}

/// A design document's or a view's name that is one plain path segment.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | "..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::to_request;

    fn class(text: &str) -> RequestClass {
        crate::http::request_class("couchdb", &to_request(text).unwrap())
    }

    #[test]
    fn reads_are_gets_and_the_query_routes() {
        for text in [
            "GET /",
            "GET /_all_dbs",
            "GET /orders",
            "GET /orders/_all_docs?include_docs=true",
            "GET /orders/alice",
            "GET /orders/_design/app/_view/by_name?limit=10",
            "HEAD /orders/alice",
            "POST /orders/_find\n{\"selector\": {\"name\": \"Alice\"}}",
            "POST /orders/_explain\n{\"selector\": {}}",
            "POST /orders/_all_docs\n{\"keys\": [\"alice\"]}",
            "POST /orders/_design/app/_view/by_name\n{\"keys\": [\"Alice\"]}",
            "POST /orders/_design/app/_view/by_name/queries\n{\"queries\": []}",
            "POST /orders/_partition/p1/_find\n{\"selector\": {}}",
            "POST /_dbs_info\n{\"keys\": [\"orders\"]}",
            "POST /_users/_find\n{\"selector\": {}}",
        ] {
            assert_eq!(class(text), RequestClass::Read, "{text}");
        }
    }

    #[test]
    fn writes_drops_and_what_the_core_cannot_tell() {
        for (text, expected) in [
            ("PUT /orders", RequestClass::Write),
            (
                "PUT /orders/alice\n{\"name\": \"Alice\"}",
                RequestClass::Write,
            ),
            ("POST /orders\n{\"name\": \"Bob\"}", RequestClass::Write),
            (
                "POST /orders/_bulk_docs\n{\"docs\": []}",
                RequestClass::Write,
            ),
            (
                "POST /orders/_index\n{\"index\": {\"fields\": [\"name\"]}}",
                RequestClass::Write,
            ),
            (
                "PUT /orders/_design/app\n{\"views\": {}}",
                RequestClass::Write,
            ),
            ("POST /orders/_compact", RequestClass::Write),
            ("DELETE /orders/alice?rev=1-a", RequestClass::Write),
            (
                "DELETE /orders/alice/photo.png?rev=1-a",
                RequestClass::Write,
            ),
            ("DELETE /orders/_local/mark", RequestClass::Write),
            ("DELETE /orders", RequestClass::Drop),
            ("DELETE /_users", RequestClass::Drop),
            ("DELETE /orders/_design/app?rev=1-a", RequestClass::Drop),
            ("DELETE /orders/_index/app/json/by_name", RequestClass::Drop),
            (
                "POST /orders/_purge\n{\"alice\": [\"1-a\"]}",
                RequestClass::Drop,
            ),
            // Code on the server, its configuration, its users and its replications.
            (
                "GET /orders/_design/app/_show/page/alice",
                RequestClass::Unknown,
            ),
            (
                "POST /orders/_design/app/_update/stamp/alice",
                RequestClass::Unknown,
            ),
            (
                "GET /orders/_design/app/_list/all/by_name",
                RequestClass::Unknown,
            ),
            (
                "PUT /_node/_local/_config/admins/eve\n\"secret\"",
                RequestClass::Unknown,
            ),
            (
                "DELETE /_node/_local/_config/admins/eve",
                RequestClass::Unknown,
            ),
            ("PUT /orders/_security\n{}", RequestClass::Unknown),
            (
                "PUT /_users/org.couchdb.user:eve\n{}",
                RequestClass::Unknown,
            ),
            (
                "POST /_replicate\n{\"source\": \"a\", \"target\": \"b\"}",
                RequestClass::Unknown,
            ),
            ("POST /_replicator\n{}", RequestClass::Unknown),
            ("POST /_session\n{}", RequestClass::Unknown),
            ("POST /_node/_local/_restart", RequestClass::Unknown),
            ("GET /a//b", RequestClass::Unknown),
            ("DELETE /", RequestClass::Unknown),
        ] {
            assert_eq!(class(text), expected, "{text}");
        }
    }

    #[test]
    fn a_body_field_named_like_a_search_engines_route_changes_nothing() {
        assert_eq!(
            class("POST /orders/_find\n{\"selector\": {\"script\": \"x\"}}"),
            RequestClass::Read
        );
        assert_eq!(
            class("PUT /orders/x\n{\"remove_index\": 1, \"script\": 2}"),
            RequestClass::Write
        );
    }

    #[test]
    fn the_explorer_opens_bounded_requests_only_for_plain_names() {
        assert_eq!(
            browse_statement("orders", ALL_DOCS).unwrap(),
            "POST /orders/_find\n{\"selector\": {}, \"limit\": 200}"
        );
        assert_eq!(
            browse_statement("orders", "_design/app").unwrap(),
            "GET /orders/_design/app"
        );
        assert_eq!(
            browse_statement("orders", "_design/app/_view/by_name").unwrap(),
            "GET /orders/_design/app/_view/by_name?limit=200"
        );
        assert!(browse_statement("_users", ALL_DOCS).is_some());
        assert!(browse_statement("a$b(c)+d-e", ALL_DOCS).is_some());
        for (database, name) in [
            ("a/b", ALL_DOCS),
            ("Orders", ALL_DOCS),
            ("", ALL_DOCS),
            ("orders", "alice"),
            ("orders", "_design/a b"),
            ("orders", "_design/../x"),
            ("orders", "_design/app/_view/a?b"),
            ("orders", "_design/app/_view/"),
            ("orders", "_design/app/_show/x"),
        ] {
            assert!(
                browse_statement(database, name).is_none(),
                "{database} {name}"
            );
        }
        // What the explorer opens is a request the core reads, and a read.
        for name in [ALL_DOCS, "_design/app", "_design/app/_view/by_name"] {
            assert_eq!(
                class(&browse_statement("orders", name).unwrap()),
                RequestClass::Read
            );
        }
    }
}
