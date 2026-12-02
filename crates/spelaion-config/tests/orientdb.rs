//! An OrientDB connection file (ADR-056, SDB-346): it loads with what OrientDB's HTTP API needs
//! (where the server is, the database every request names and the user that logs in), and what
//! OrientDB has not got in SpelaionDB yet is refused when it loads, never let through: read-only
//! mode (no barrier the server keeps is checked), session setup statements and client
//! certificates.

use crate::common;

use common::{FakeBackend, Fixture, personal};
use spelaion_config::{Engine, Resolver};

const BASE: &str = "schema_version = 1\nname = \"Graph\"\nengine = \"orientdb\"\nhost = \"graph.internal\"\ndatabase = \"social\"\nuser = \"reader\"\n";

fn problems(fx: &Fixture) -> String {
    fx.config()
        .problems
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn an_orientdb_connection_loads_and_resolves_with_its_http_port() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("orientdb-loads");
    fx.write("user/connections/graph.toml", BASE);
    assert_eq!(problems(&fx), "");
    let config = fx.config();
    let resolved = Resolver::new(&config, &fx.untrusted(), &FakeBackend::default())
        .resolve(&personal("graph"))
        .unwrap();
    assert_eq!(resolved.engine, Engine::Orientdb);
    assert_eq!(resolved.params.port, 2480);
    assert_eq!(resolved.params.database, "social");
    assert_eq!(resolved.params.user, "reader");
    assert!(!resolved.params.read_only);
    assert!(!Engine::Orientdb.is_sql());
    assert!(!Engine::Orientdb.is_file());
    assert!(!Engine::Orientdb.has_read_barrier());
    assert!(!Engine::Orientdb.reads_as_standard_sql());
    assert_eq!(Engine::parse("orientdb"), Some(Engine::Orientdb));
}

#[test]
fn an_orientdb_connection_needs_its_server_database_and_user() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("orientdb-missing");
    fx.write(
        "user/connections/graph.toml",
        "schema_version = 1\nname = \"Graph\"\nengine = \"orientdb\"\n",
    );
    assert!(
        problems(&fx).contains("missing: host, database, user"),
        "{}",
        problems(&fx)
    );
}

#[test]
fn read_only_is_refused_on_orientdb_rather_than_let_writes_through() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("orientdb-read-only");
    fx.write(
        "user/connections/graph.toml",
        &format!("{BASE}read_only = true\n"),
    );
    let problems = problems(&fx);
    assert!(
        problems.contains("OrientDB has no read-only mode in SpelaionDB yet"),
        "{problems}"
    );
    assert!(fx.config().connections.iter().all(|c| c.id.path != "graph"));
}

#[test]
fn session_setup_is_refused_on_orientdb() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("orientdb-session");
    for session in [
        "\n[session]\nsetup = \"SELECT 1\"\n",
        "\n[session]\nisolation = \"read-committed\"\n",
    ] {
        fx.write("user/connections/graph.toml", &format!("{BASE}{session}"));
        let problems = problems(&fx);
        assert!(
            problems.contains("OrientDB sessions run no setup statements"),
            "{session}: {problems}"
        );
    }
}

#[test]
fn a_client_certificate_is_refused_on_orientdb() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("orientdb-cert");
    fx.write(
        "user/connections/graph.toml",
        &format!("{BASE}\n[tls]\ncert = \"~/c.pem\"\nkey = \"~/k.pem\"\n"),
    );
    let problems = problems(&fx);
    assert!(
        problems.contains("OrientDB connections log in with a user and a password"),
        "{problems}"
    );
}
