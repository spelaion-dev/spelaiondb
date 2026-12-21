//! H2 and HSQLDB connection files (ADR-059, SDB-317): files on this machine, opened through the
//! JDBC bridge. They load with a file's path, and what the bridge does not have is refused when
//! they load, never let through: read-only mode (no barrier of ours), a tunnel or a Kubernetes
//! route (the file is local) and a client certificate. Their files have users of their own, so
//! they take a user and a password, which SQLite and DuckDB do not (SDB-544).

use crate::common;

use common::{FakeBackend, Fixture, personal};
use spelaion_config::{
    ConnectionDraft, Engine, Password, PasswordChoice, Resolver, add_connection, connection_account,
};
use spelaion_driver_api::Secret;

fn problems(fx: &Fixture) -> String {
    fx.config()
        .problems
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn base(engine: &str) -> String {
    format!(
        "schema_version = 1\nname = \"Shop\"\nengine = \"{engine}\"\ndatabase = \"~/shop.mv.db\"\n"
    )
}

#[test]
fn an_h2_or_hsqldb_connection_is_a_local_file() {
    let _turn = crate::serial::file_turn(module_path!());
    for (name, engine) in [("h2", Engine::H2), ("hsqldb", Engine::Hsqldb)] {
        let fx = Fixture::new(&format!("jdbc-loads-{name}"));
        fx.write("user/connections/shop.toml", &base(name));
        assert_eq!(problems(&fx), "", "{name}");
        let config = fx.config();
        let resolved = Resolver::new(&config, &fx.untrusted(), &FakeBackend::default())
            .resolve(&personal("shop"))
            .unwrap();
        assert_eq!(resolved.engine, engine);
        // The path is resolved, as SQLite's and DuckDB's are: the core makes the URL from it.
        assert!(
            resolved.params.database.ends_with("shop.mv.db"),
            "{}",
            resolved.params.database
        );
        assert!(!resolved.params.database.starts_with('~'));
        assert_eq!(resolved.params.port, 0);
        assert!(engine.is_file() && engine.is_sql() && !engine.has_read_barrier());
        assert_eq!(Engine::parse(name), Some(engine));
    }
}

#[test]
fn an_h2_or_hsqldb_connection_needs_its_file() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("jdbc-database");
    fx.write(
        "user/connections/shop.toml",
        "schema_version = 1\nname = \"Shop\"\nengine = \"h2\"\n",
    );
    assert!(
        problems(&fx).contains("missing: database"),
        "{}",
        problems(&fx)
    );
}

#[test]
fn what_the_bridge_has_not_got_is_refused_when_the_file_loads() {
    let _turn = crate::serial::file_turn(module_path!());
    for name in ["h2", "hsqldb"] {
        let fx = Fixture::new(&format!("jdbc-refused-{name}"));
        for (extra, refusal) in [
            ("read_only = true\n", "no read-only mode"),
            ("[kubernetes]\nresource = \"svc/db\"\n", "is a local file"),
            (
                "[tls]\ncert = \"~/c.pem\"\nkey = \"~/k.pem\"\n",
                "a local file has no client certificate",
            ),
        ] {
            fx.write(
                "user/connections/shop.toml",
                &format!("{}{extra}", base(name)),
            );
            let problems = problems(&fx);
            assert!(problems.contains(refusal), "{name}, {extra}: {problems}");
            assert!(fx.config().connections.iter().all(|c| c.id.path != "shop"));
        }
    }
}

/// SDB-544: an H2 or HSQLDB file has users of its own, so its connection takes a user and a
/// password; SQLite and DuckDB have none, and a login there is refused when the file loads.
#[test]
fn only_h2_and_hsqldb_files_take_a_login() {
    let _turn = crate::serial::file_turn(module_path!());
    let login = "user = \"OWNER\"\npassword = { secret = \"prompt\" }\n";
    for (name, engine) in [("h2", Engine::H2), ("hsqldb", Engine::Hsqldb)] {
        let fx = Fixture::new(&format!("jdbc-login-{name}"));
        fx.write(
            "user/connections/shop.toml",
            &format!("{}{login}", base(name)),
        );
        assert_eq!(problems(&fx), "", "{name}");
        let config = fx.config();
        let resolved = Resolver::new(&config, &fx.untrusted(), &FakeBackend::default())
            .resolve(&personal("shop"))
            .unwrap();
        assert_eq!(resolved.params.user, "OWNER", "{name}");
        assert!(
            matches!(resolved.password, Password::Prompt { .. }),
            "{name}"
        );
        assert!(engine.is_file() && engine.takes_login() && engine.file_has_users());
    }
    for name in ["sqlite", "duckdb"] {
        let fx = Fixture::new(&format!("jdbc-no-login-{name}"));
        for (extra, refusal) in [
            ("user = \"me\"\n", "has no users: remove `user`"),
            (
                "password = { secret = \"prompt\" }\n",
                "has no users: remove `password`",
            ),
            (login, "has no users: remove `user` and `password`"),
        ] {
            fx.write(
                "user/connections/shop.toml",
                &format!("{}{extra}", base(name)),
            );
            let problems = problems(&fx);
            assert!(problems.contains(refusal), "{name}, {extra}: {problems}");
        }
        let engine = Engine::parse(name).unwrap();
        assert!(!engine.takes_login() && !engine.file_has_users());
    }
    // Every server logs in.
    assert!(Engine::Postgres.takes_login() && !Engine::Postgres.file_has_users());
}

/// The form of an H2 file, as the user fills it in.
fn h2_form(fx: &Fixture) -> ConnectionDraft {
    fx.write("user/connections/seed.toml", &base("h2"));
    let config = fx.config();
    let draft = ConnectionDraft::from_entry(config.connection(&personal("seed")).unwrap());
    std::fs::remove_file(fx.user().join("connections/seed.toml")).unwrap();
    ConnectionDraft {
        name: "Owned".into(),
        user: " OWNER ".into(),
        password: PasswordChoice::Keychain,
        ..draft
    }
}

/// SDB-544: the form's user is written to the file and its password goes to the keychain, as a
/// server's does, never to the file; the connection then logs in with both.
#[test]
fn an_h2_files_login_from_the_form_keeps_its_password_in_the_keychain() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("jdbc-login-form");
    let backend = FakeBackend::default();
    let config = fx.config();
    let id = add_connection(
        &config,
        &h2_form(&fx),
        Some(&Secret::new("kept-in-the-keychain")),
        &backend,
    )
    .unwrap();
    let text = fx.read(&format!("user/connections/{}.toml", id.path));
    assert!(!text.contains("kept-in-the-keychain"), "{text}");
    assert!(text.contains("user = \"OWNER\""), "{text}");
    assert!(text.contains("secret = \"keychain\""), "{text}");

    let config = fx.config();
    assert!(config.problems.is_empty(), "{:?}", config.problems);
    assert_eq!(
        backend
            .keychain
            .lock()
            .unwrap()
            .get(&connection_account(&config, &id))
            .map(String::as_str),
        Some("kept-in-the-keychain")
    );
    let resolved = Resolver::new(&config, &fx.untrusted(), &backend)
        .resolve(&id)
        .unwrap();
    assert_eq!(resolved.params.user, "OWNER");
    assert_eq!(
        resolved.password,
        Password::Value(Secret::new("kept-in-the-keychain"))
    );
    // With nothing in the keychain yet, it is asked for and offered to be remembered there, as a
    // server's is; `prompt` asks each time and offers no keychain.
    let empty = FakeBackend::default();
    let resolved = Resolver::new(&config, &fx.untrusted(), &empty)
        .resolve(&id)
        .unwrap();
    assert_eq!(
        resolved.password,
        Password::Prompt {
            save_to: Some(connection_account(&config, &id))
        }
    );
    fx.write(
        "user/connections/asked.toml",
        &format!(
            "{}user = \"OWNER\"\npassword = {{ secret = \"prompt\" }}\n",
            base("h2")
        ),
    );
    let config = fx.config();
    let asked = Resolver::new(&config, &fx.untrusted(), &empty)
        .resolve(&personal("asked"))
        .unwrap();
    assert_eq!(asked.password, Password::Prompt { save_to: None });

    // The same form for SQLite writes no login and keeps nothing.
    let sqlite = ConnectionDraft {
        name: "Plain".into(),
        engine: Engine::Sqlite,
        ..h2_form(&fx)
    };
    let backend = FakeBackend::default();
    let id = add_connection(&config, &sqlite, Some(&Secret::new("dropped")), &backend).unwrap();
    let text = fx.read(&format!("user/connections/{}.toml", id.path));
    assert!(
        !text.contains("user") && !text.contains("password"),
        "{text}"
    );
    assert!(backend.keychain.lock().unwrap().is_empty());
}

/// SDB-544: changing the engine keeps an H2 file's login for HSQLDB, whose files have users
/// too, and drops it for SQLite and DuckDB, which have none.
#[test]
fn a_files_login_follows_the_engine_only_where_files_have_users() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("jdbc-login-engine");
    let draft = h2_form(&fx);
    let (next, change) = draft.with_engine(Engine::Hsqldb);
    assert_eq!(
        (next.user.as_str(), &next.password),
        (" OWNER ", &PasswordChoice::Keychain)
    );
    assert!(change.kept.iter().any(|f| f == "user"), "{change:?}");
    assert!(change.kept.iter().any(|f| f == "password"), "{change:?}");
    for to in [Engine::Sqlite, Engine::Duckdb] {
        let (next, change) = draft.with_engine(to);
        assert_eq!(
            (next.user.as_str(), &next.password),
            ("", &PasswordChoice::None)
        );
        assert!(
            change.dropped.iter().any(|f| f == "user"),
            "{to:?}: {change:?}"
        );
        assert!(
            change.dropped.iter().any(|f| f == "password"),
            "{to:?}: {change:?}"
        );
        // What is left is a file the core accepts.
        let config = fx.config();
        next.to_file(&config)
            .unwrap_or_else(|e| panic!("{to:?}: {e}"));
    }
}
