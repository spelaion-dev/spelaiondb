//! A Harper connection file (ADR-056, ADR-096, SDB-335): it loads with what Harper's operations
//! API needs (where the server is and the user that logs in; the database is optional), and what
//! Harper has not got in SpelaionDB yet is refused when it loads, never let through: read-only
//! mode (no barrier the server keeps is checked), session setup statements and client
//! certificates.

use crate::common;

use common::{FakeBackend, Fixture, personal};
use spelaion_config::{Engine, Resolver};

const BASE: &str = "schema_version = 1\nname = \"Records\"\nengine = \"harper\"\nhost = \"harper.internal\"\nuser = \"reader\"\n";

fn problems(fx: &Fixture) -> String {
    fx.config()
        .problems
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_harper_connection_loads_and_resolves_with_the_operations_port() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("harper-loads");
    fx.write("user/connections/records.toml", BASE);
    fx.write(
        "user/connections/dev.toml",
        &BASE
            .replace("\"Records\"", "\"Dev\"")
            .replace("user = ", "database = \"dev\"\nuser = "),
    );
    assert_eq!(problems(&fx), "");
    let config = fx.config();
    let trust = fx.untrusted();
    let backend = FakeBackend::default();
    let resolver = Resolver::new(&config, &trust, &backend);
    let resolved = resolver.resolve(&personal("records")).unwrap();
    assert_eq!(resolved.engine, Engine::Harper);
    assert_eq!(resolved.params.port, 9925);
    // No database: the explorer shows every database the user may see.
    assert_eq!(resolved.params.database, "");
    assert_eq!(resolved.params.user, "reader");
    assert!(!resolved.params.read_only);
    assert_eq!(
        resolver.resolve(&personal("dev")).unwrap().params.database,
        "dev"
    );
    assert!(!Engine::Harper.is_sql());
    assert!(!Engine::Harper.is_file());
    assert!(!Engine::Harper.has_read_barrier());
    assert!(!Engine::Harper.reads_as_standard_sql());
    assert!(!Engine::Harper.opens_other_databases());
    assert_eq!(Engine::parse("harper"), Some(Engine::Harper));
    assert_eq!(Engine::Harper.label(), "Harper");
}

#[test]
fn a_harper_connection_needs_its_server_and_user() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("harper-missing");
    fx.write(
        "user/connections/records.toml",
        "schema_version = 1\nname = \"Records\"\nengine = \"harper\"\n",
    );
    assert!(
        problems(&fx).contains("missing: host, user"),
        "{}",
        problems(&fx)
    );
}

#[test]
fn read_only_is_refused_on_harper_rather_than_let_writes_through() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("harper-read-only");
    fx.write(
        "user/connections/records.toml",
        &format!("{BASE}read_only = true\n"),
    );
    let problems = problems(&fx);
    assert!(
        problems.contains("Harper has no read-only mode in SpelaionDB yet"),
        "{problems}"
    );
    assert!(
        fx.config()
            .connections
            .iter()
            .all(|c| c.id.path != "records")
    );
}

#[test]
fn session_setup_is_refused_on_harper() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("harper-session");
    for session in [
        "\n[session]\nsetup = \"SELECT 1\"\n",
        "\n[session]\nisolation = \"read-committed\"\n",
    ] {
        fx.write("user/connections/records.toml", &format!("{BASE}{session}"));
        let problems = problems(&fx);
        assert!(
            problems.contains("Harper sessions run no setup statements"),
            "{session}: {problems}"
        );
    }
}

#[test]
fn a_client_certificate_is_refused_on_harper() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("harper-cert");
    fx.write(
        "user/connections/records.toml",
        &format!("{BASE}\n[tls]\ncert = \"~/c.pem\"\nkey = \"~/k.pem\"\n"),
    );
    let problems = problems(&fx);
    assert!(
        problems.contains("Harper connections log in with a user and a password"),
        "{problems}"
    );
}
