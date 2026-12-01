//! A SurrealDB connection file (ADR-056, SDB-334): it loads with what SurrealDB's HTTP API
//! needs (where the server is, the namespace and database every request names, written
//! `namespace/database`, and the user that logs in), and what SurrealDB has not got in
//! SpelaionDB yet is refused when it loads, never let through: read-only mode (no barrier the
//! server keeps is checked), session setup statements and client certificates. A tab chooses
//! its namespace and database from the server's list, which `databases` narrows.

use crate::common;

use common::{FakeBackend, Fixture, personal};
use spelaion_config::{Engine, Resolver};

const BASE: &str = "schema_version = 1\nname = \"Shop\"\nengine = \"surrealdb\"\nhost = \"surreal.internal\"\ndatabase = \"shop/orders\"\nuser = \"reader\"\n";

fn problems(fx: &Fixture) -> String {
    fx.config()
        .problems
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_surrealdb_connection_loads_and_resolves_with_its_http_port() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("surrealdb-loads");
    fx.write("user/connections/shop.toml", BASE);
    assert_eq!(problems(&fx), "");
    let config = fx.config();
    let resolved = Resolver::new(&config, &fx.untrusted(), &FakeBackend::default())
        .resolve(&personal("shop"))
        .unwrap();
    assert_eq!(resolved.engine, Engine::Surrealdb);
    assert_eq!(resolved.params.port, 8000);
    assert_eq!(resolved.params.database, "shop/orders");
    assert_eq!(resolved.params.user, "reader");
    assert!(!resolved.params.read_only);
    assert!(!Engine::Surrealdb.is_sql());
    assert!(!Engine::Surrealdb.is_file());
    assert!(!Engine::Surrealdb.has_read_barrier());
    assert!(!Engine::Surrealdb.reads_as_standard_sql());
    assert!(Engine::Surrealdb.chooses_databases());
    assert!(!Engine::Surrealdb.opens_other_databases());
    // `Shop/orders` and `shop/orders` are two places.
    assert!(!Engine::Surrealdb.database_names_ignore_case());
    assert_eq!(Engine::parse("surrealdb"), Some(Engine::Surrealdb));
}

#[test]
fn a_surrealdb_connection_needs_its_server_place_and_user() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("surrealdb-missing");
    fx.write(
        "user/connections/shop.toml",
        "schema_version = 1\nname = \"Shop\"\nengine = \"surrealdb\"\n",
    );
    assert!(
        problems(&fx).contains("missing: host, database, user"),
        "{}",
        problems(&fx)
    );
}

#[test]
fn a_surrealdb_database_is_a_namespace_and_a_database() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("surrealdb-place");
    for database in ["orders", "shop/", "/orders", "a/b/c"] {
        fx.write(
            "user/connections/shop.toml",
            &BASE.replace("shop/orders", database),
        );
        let problems = problems(&fx);
        assert!(
            problems.contains("written namespace/database"),
            "{database}: {problems}"
        );
    }
    // A variable is expanded when the connection opens, and the plugin checks it then.
    fx.write(
        "user/connections/shop.toml",
        &BASE.replace("shop/orders", "${user.place}"),
    );
    assert!(!problems(&fx).contains("written namespace/database"));
}

#[test]
fn databases_narrow_the_places_a_tab_may_choose() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("surrealdb-databases");
    fx.write(
        "user/connections/shop.toml",
        &format!("{BASE}databases = [\"shop/orders\", \"shop/archive\"]\n"),
    );
    assert_eq!(problems(&fx), "");
}

#[test]
fn read_only_is_refused_on_surrealdb_rather_than_let_writes_through() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("surrealdb-read-only");
    fx.write(
        "user/connections/shop.toml",
        &format!("{BASE}read_only = true\n"),
    );
    let problems = problems(&fx);
    assert!(
        problems.contains("SurrealDB has no read-only mode in SpelaionDB yet"),
        "{problems}"
    );
    assert!(fx.config().connections.iter().all(|c| c.id.path != "shop"));
}

#[test]
fn session_setup_is_refused_on_surrealdb() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("surrealdb-session");
    for session in [
        "\n[session]\nsetup = \"RETURN 1\"\n",
        "\n[session]\nisolation = \"read-committed\"\n",
    ] {
        fx.write("user/connections/shop.toml", &format!("{BASE}{session}"));
        let problems = problems(&fx);
        assert!(
            problems.contains("SurrealDB sessions run no setup statements"),
            "{session}: {problems}"
        );
    }
}

#[test]
fn a_client_certificate_is_refused_on_surrealdb() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("surrealdb-cert");
    fx.write(
        "user/connections/shop.toml",
        &format!("{BASE}\n[tls]\ncert = \"~/c.pem\"\nkey = \"~/k.pem\"\n"),
    );
    let problems = problems(&fx);
    assert!(
        problems.contains("SurrealDB connections log in with a user and a password"),
        "{problems}"
    );
}
