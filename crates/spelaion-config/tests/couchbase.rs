//! A Couchbase connection file (ADR-056, SDB-332): it loads with what the cluster's Query
//! Service needs (where the server is and the user that logs in; the bucket is optional), and
//! what Couchbase has not got in SpelaionDB yet is refused when it loads, never let through:
//! read-only mode (no barrier the server keeps is checked), session setup statements and client
//! certificates.

use crate::common;

use common::{FakeBackend, Fixture, personal};
use spelaion_config::{Engine, Resolver};

const BASE: &str = "schema_version = 1\nname = \"Docs\"\nengine = \"couchbase\"\nhost = \"cluster.internal\"\nuser = \"reader\"\n";

fn problems(fx: &Fixture) -> String {
    fx.config()
        .problems
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_couchbase_connection_loads_and_resolves_with_the_query_services_port() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("couchbase-loads");
    fx.write("user/connections/docs.toml", BASE);
    fx.write(
        "user/connections/travel.toml",
        &BASE
            .replace("\"Docs\"", "\"Travel\"")
            .replace("user = ", "database = \"travel-sample\"\nuser = "),
    );
    assert_eq!(problems(&fx), "");
    let config = fx.config();
    let trust = fx.untrusted();
    let backend = FakeBackend::default();
    let resolver = Resolver::new(&config, &trust, &backend);
    let resolved = resolver.resolve(&personal("docs")).unwrap();
    assert_eq!(resolved.engine, Engine::Couchbase);
    assert_eq!(resolved.params.port, 8093);
    // No bucket: the explorer shows every bucket the user may read.
    assert_eq!(resolved.params.database, "");
    assert_eq!(resolved.params.user, "reader");
    assert!(!resolved.params.read_only);
    let travel = resolver.resolve(&personal("travel")).unwrap();
    assert_eq!(travel.params.database, "travel-sample");
    assert!(!Engine::Couchbase.is_sql());
    assert!(!Engine::Couchbase.is_file());
    assert!(!Engine::Couchbase.has_read_barrier());
    assert!(!Engine::Couchbase.reads_as_standard_sql());
    assert!(!Engine::Couchbase.opens_other_databases());
    assert!(!Engine::Couchbase.chooses_databases());
    assert_eq!(Engine::parse("couchbase"), Some(Engine::Couchbase));
    assert_eq!(Engine::Couchbase.label(), "Couchbase");
}

#[test]
fn a_couchbase_connection_needs_its_server_and_user() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("couchbase-missing");
    fx.write(
        "user/connections/docs.toml",
        "schema_version = 1\nname = \"Docs\"\nengine = \"couchbase\"\n",
    );
    assert!(
        problems(&fx).contains("missing: host, user"),
        "{}",
        problems(&fx)
    );
}

#[test]
fn read_only_is_refused_on_couchbase_rather_than_let_writes_through() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("couchbase-read-only");
    fx.write(
        "user/connections/docs.toml",
        &format!("{BASE}read_only = true\n"),
    );
    let problems = problems(&fx);
    assert!(
        problems.contains("Couchbase has no read-only mode in SpelaionDB yet"),
        "{problems}"
    );
    assert!(fx.config().connections.iter().all(|c| c.id.path != "docs"));
}

#[test]
fn session_setup_is_refused_on_couchbase() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("couchbase-session");
    for session in [
        "\n[session]\nsetup = \"SELECT 1\"\n",
        "\n[session]\nisolation = \"read-committed\"\n",
    ] {
        fx.write("user/connections/docs.toml", &format!("{BASE}{session}"));
        let problems = problems(&fx);
        assert!(
            problems.contains("Couchbase sessions run no setup statements"),
            "{session}: {problems}"
        );
    }
}

#[test]
fn a_client_certificate_is_refused_on_couchbase() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("couchbase-cert");
    fx.write(
        "user/connections/docs.toml",
        &format!("{BASE}\n[tls]\ncert = \"~/c.pem\"\nkey = \"~/k.pem\"\n"),
    );
    let problems = problems(&fx);
    assert!(
        problems.contains("Couchbase connections log in with a user and a password"),
        "{problems}"
    );
}
