//! A CouchDB connection file (ADR-056, SDB-333): it loads with where the server is, an optional
//! user and an optional database (a user who is not an administrator cannot list the server's
//! databases, so naming one is how that user browses it), and what CouchDB has not got in
//! SpelaionDB is refused when it loads, never let through: read-only mode (no barrier the server
//! keeps is checked) and session setup.

use crate::common;

use common::{FakeBackend, Fixture, personal};
use spelaion_config::{Engine, Resolver};

const BASE: &str = "schema_version = 1\nname = \"Docs\"\nengine = \"couchdb\"\nhost = \"docs.internal\"\nuser = \"reader\"\n";

fn problems(fx: &Fixture) -> String {
    fx.config()
        .problems
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_couchdb_connection_loads_and_resolves_with_its_http_port() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("couchdb-loads");
    fx.write(
        "user/connections/docs.toml",
        &format!("{BASE}database = \"orders\"\n"),
    );
    assert_eq!(problems(&fx), "");
    let config = fx.config();
    let resolved = Resolver::new(&config, &fx.untrusted(), &FakeBackend::default())
        .resolve(&personal("docs"))
        .unwrap();
    assert_eq!(resolved.engine, Engine::Couchdb);
    assert_eq!(resolved.params.port, 5984);
    assert_eq!(resolved.params.database, "orders");
    assert_eq!(resolved.params.user, "reader");
    assert!(!resolved.params.read_only);
    assert!(!Engine::Couchdb.is_sql());
    assert!(!Engine::Couchdb.is_file());
    assert!(!Engine::Couchdb.has_read_barrier());
    assert!(!Engine::Couchdb.reads_as_standard_sql());
    assert!(!Engine::Couchdb.opens_other_databases());
    assert_eq!(Engine::parse("couchdb"), Some(Engine::Couchdb));
    assert_eq!(Engine::Couchdb.label(), "CouchDB");
}

#[test]
fn a_couchdb_connection_needs_only_its_server() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("couchdb-missing");
    fx.write(
        "user/connections/docs.toml",
        "schema_version = 1\nname = \"Docs\"\nengine = \"couchdb\"\n",
    );
    assert!(problems(&fx).contains("missing: host"), "{}", problems(&fx));
    fx.write(
        "user/connections/docs.toml",
        "schema_version = 1\nname = \"Docs\"\nengine = \"couchdb\"\nhost = \"docs.internal\"\n",
    );
    assert_eq!(problems(&fx), "");
}

#[test]
fn read_only_and_session_setup_are_refused_on_couchdb() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("couchdb-refused");
    for extra in [
        "read_only = true\n",
        "\n[session]\nsetup = \"DELETE /orders\"\n",
        "\n[session]\nschema = \"elsewhere\"\n",
    ] {
        fx.write("user/connections/docs.toml", &format!("{BASE}{extra}"));
        let config = fx.config();
        assert!(!config.problems.is_empty(), "accepted {extra}");
        assert!(config.connections.iter().all(|c| c.id.path != "docs"));
    }
    fx.write(
        "user/connections/docs.toml",
        &format!("{BASE}read_only = true\n"),
    );
    let problems = problems(&fx);
    assert!(
        problems.contains("CouchDB has no read-only mode in SpelaionDB yet"),
        "{problems}"
    );
}
