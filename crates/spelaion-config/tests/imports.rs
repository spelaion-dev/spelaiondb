//! The import flow every client shares (`import.rs`): which connections already exist, what a
//! replacement keeps, where imported connections go, and the passwords another client keeps
//! in the keychain. Temporary directories and a fake secret backend: the real keychain is
//! never touched.

use crate::common;

use common::{FakeBackend, Fixture, personal, team};
use spelaion_config::{
    ConnectionDraft, ConnectionNameCheck, Engine, ImportClient, ImportedConnection,
    ImportedPassword, ImportedProxy, ImportedSsh, ImportedTls, KeychainItem, PasswordChoice,
    SessionDraft, Source, TargetFolder, TlsModeConfig, add_connection, connection_account,
    connection_folders, connection_name_taken, find_duplicate, import_names, import_plan,
    read_stored_passwords, replacement_draft, update_connection,
};
use spelaion_driver_api::Secret;

const ORDERS: &str = r#"schema_version = 1
name = "Orders"
engine = "postgres"
host = "db.internal"
database = "orders"
user = "app"
password = { secret = "keychain" }
read_only = true
statement_timeout = 30
description = "The team's orders database."

[mcp]
exposed = true
"#;

fn imported(name: &str) -> ImportedConnection {
    ImportedConnection {
        id: format!("id-{name}"),
        name: name.into(),
        description: String::new(),
        tags: Vec::new(),
        folder: String::new(),
        engine: Ok(Engine::Postgres),
        engine_kind: None,
        host: "db.internal".into(),
        port: Some(5432),
        database: "orders".into(),
        user: "app".into(),
        password: ImportedPassword::None,
        env: String::new(),
        read_only: false,
        ssh: None,
        proxy: None,
        tls: None,
        session: SessionDraft::default(),
        unmapped: Vec::new(),
    }
}

fn top_level() -> TargetFolder {
    TargetFolder::default()
}

#[test]
fn duplicates_are_found_by_name_or_by_the_database_they_reach() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("import-dup");
    fx.write("user/connections/orders.toml", ORDERS);
    fx.write(
        "repo/.spelaion/connections/files/local.toml",
        "schema_version = 1\nname = \"Local\"\nengine = \"sqlite\"\ndatabase = \"C:\\\\data\\\\local.db\"\n",
    );
    let config = fx.config();

    // The same name, whatever the case, in the same place.
    let mut other = imported("ORDERS");
    other.host = "elsewhere".into();
    assert_eq!(
        find_duplicate(&config, &other, Source::User).map(|e| e.id.clone()),
        Some(personal("orders"))
    );
    // Another name that reaches the same database (the default port counts as 5432).
    let same = imported("Orders on prod");
    assert_eq!(
        find_duplicate(&config, &same, Source::User).map(|e| e.id.clone()),
        Some(personal("orders"))
    );
    // Only among the connections of where the import goes.
    assert!(find_duplicate(&config, &same, Source::Workspace).is_none());
    // Another user, database or engine is another connection.
    for change in [
        |c: &mut ImportedConnection| c.user = "reporting".into(),
        |c: &mut ImportedConnection| c.database = "orders_test".into(),
        |c: &mut ImportedConnection| c.engine = Ok(Engine::Mysql),
        |c: &mut ImportedConnection| c.port = Some(6543),
    ] {
        let mut different = imported("Something else");
        change(&mut different);
        assert!(find_duplicate(&config, &different, Source::User).is_none());
    }
    // A file is the same file whatever the slashes (and, on Windows, the case).
    let mut file = imported("Another name");
    file.engine = Ok(Engine::Sqlite);
    file.database = if cfg!(windows) {
        "c:/DATA/local.db".into()
    } else {
        "C:\\data\\local.db".into()
    };
    assert_eq!(
        find_duplicate(&config, &file, Source::Workspace).map(|e| e.id.clone()),
        Some(team("files/local"))
    );
    // A connection the engine cannot open duplicates nothing by its address.
    let mut oracle = imported("Legacy");
    oracle.engine = Err("oracle is not supported yet".into());
    assert!(find_duplicate(&config, &oracle, Source::User).is_none());
}

#[test]
fn a_copy_takes_the_clients_name_after_its_own() {
    let _turn = crate::serial::file_turn(module_path!());
    let names: Vec<String> = import_names("Orders", ImportClient::Datagrip)
        .take(3)
        .collect();
    assert_eq!(
        names,
        ["Orders", "Orders (DataGrip)", "Orders (DataGrip 2)"]
    );
    assert_eq!(import_names("x", ImportClient::Dbeaver).count(), 10);
}

#[test]
fn the_target_folder_holds_the_clients_folders_or_replaces_them() {
    let _turn = crate::serial::file_turn(module_path!());
    let keep = TargetFolder {
        folder: "Imported/DataGrip".into(),
        keep_client_folders: true,
    };
    assert_eq!(keep.for_connection("Prod/EU"), "Imported/DataGrip/Prod/EU");
    assert_eq!(keep.for_connection(""), "Imported/DataGrip");
    let flat = TargetFolder {
        folder: " /Imported/ ".into(),
        keep_client_folders: false,
    };
    assert_eq!(flat.for_connection("Prod"), "Imported");
    assert_eq!(top_level().for_connection("Prod"), "");
    let kept = TargetFolder {
        folder: String::new(),
        keep_client_folders: true,
    };
    assert_eq!(kept.for_connection("Prod"), "Prod");
    // A folder that cannot be a folder is refused before anything is written.
    let fx = Fixture::new("target-folder");
    let config = fx.config();
    assert!(keep.check(&config, Source::User).is_ok());
    let bad = TargetFolder {
        folder: "..".into(),
        keep_client_folders: false,
    };
    assert!(bad.check(&config, Source::User).is_err());

    let plan = import_plan(
        &ImportedConnection {
            folder: "Prod".into(),
            ..imported("Orders")
        },
        Engine::Postgres,
        Source::User,
        false,
        "",
        &keep,
    );
    assert_eq!(plan.connection.folder, "Imported/DataGrip/Prod");
    // Nothing of it exists: every part is made a slug.
    assert_eq!(
        plan.connection.id(&config).unwrap(),
        personal("imported/datagrip/prod/orders")
    );
}

/// SDB-720: an existing folder keeps its name on disk, so the identifier answered, and the
/// password's entry, are the ones the configuration loads.
#[test]
fn a_connection_created_or_imported_into_an_existing_folder_has_the_identifier_that_loads() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("into-named-folder");
    let backend = FakeBackend::default();
    const FOLDERS: [&str; 5] = ["Prod", "EU West", "Año", "Prod/Sub Dir", "日本"];
    for source in [Source::User, Source::Workspace] {
        let (dir, id) = match source {
            Source::User => ("user/connections", personal as fn(&str) -> _),
            Source::Workspace => ("repo/.spelaion/connections", team as fn(&str) -> _),
        };
        for folder in FOLDERS {
            fx.write(&format!("{dir}/{folder}/x.toml"), ORDERS);
        }
        let before = connection_folders(&fx.config(), source);
        let plan = |name: &str, client_folder: &str, target: &TargetFolder| {
            target.check(&fx.config(), source).unwrap();
            let connection = ImportedConnection {
                folder: client_folder.into(),
                password: ImportedPassword::Read(Secret::new("s3cret")),
                ..imported(name)
            };
            import_plan(&connection, Engine::Postgres, source, true, "", target)
        };
        for folder in FOLDERS {
            // Typed in the form, and imported into it or into the client's folder of that name.
            let mut typed = plan("Typed", "", &top_level());
            typed.connection.folder = folder.into();
            let into = plan(
                "Into",
                "Other",
                &TargetFolder {
                    folder: folder.into(),
                    keep_client_folders: false,
                },
            );
            let kept = plan(
                "Kept",
                folder,
                &TargetFolder {
                    folder: String::new(),
                    keep_client_folders: true,
                },
            );
            for (name, plan) in [("typed", typed), ("into", into), ("kept", kept)] {
                let draft = &plan.connection;
                let config = fx.config();
                let expected = id(&format!("{folder}/{name}"));
                assert_eq!(draft.id(&config).unwrap(), expected);
                let free = |config| {
                    connection_name_taken(config, source, &draft.folder, &draft.name, None)
                        == ConnectionNameCheck::Free
                };
                assert!(free(&config), "{expected}");
                let answered =
                    add_connection(&config, draft, plan.password.as_ref(), &backend).unwrap();
                assert_eq!(answered, expected);
                let config = fx.config();
                assert!(config.connection(&answered).is_some(), "{answered}");
                assert!(
                    backend
                        .keychain
                        .lock()
                        .unwrap()
                        .contains_key(&connection_account(&config, &answered)),
                    "{answered}"
                );
                assert!(!free(&config), "{expected}");
                add_connection(&config, draft, None, &backend).unwrap_err();
            }
        }
        assert_eq!(connection_folders(&fx.config(), source), before);

        // Under an existing folder only the new part is made a slug, spaces around `/` aside.
        let mut nested = plan("Nested", "", &top_level());
        nested.connection.folder = "EU West / New One".into();
        let answered = add_connection(&fx.config(), &nested.connection, None, &backend).unwrap();
        assert_eq!(answered, id("EU West/new-one/nested"));
        assert!(fx.config().connection(&answered).is_some());

        // `prod` is `Prod` where the disk ignores case, and a new folder where it does not:
        // either way the answer is what loads.
        let mut lower = plan("Lower", "", &top_level());
        lower.connection.folder = "prod".into();
        let answered = add_connection(&fx.config(), &lower.connection, None, &backend).unwrap();
        assert!(fx.config().connection(&answered).is_some(), "{answered}");
    }
}

#[test]
fn tls_and_read_only_come_with_the_connection_but_not_to_a_file() {
    let _turn = crate::serial::file_turn(module_path!());
    let mut connection = imported("Orders");
    connection.read_only = true;
    connection.tls = Some(ImportedTls {
        mode: TlsModeConfig::VerifyCa,
        ca: "C:\\certs\\ca.crt".into(),
        cert: "C:\\certs\\client.crt".into(),
        key: "C:\\certs\\client.key".into(),
    });
    let plan = import_plan(
        &connection,
        Engine::Postgres,
        Source::User,
        true,
        "",
        &top_level(),
    );
    let draft = &plan.connection;
    assert!(draft.read_only);
    assert_eq!(draft.tls_mode, TlsModeConfig::VerifyCa);
    assert_eq!(
        (
            draft.tls_ca.as_str(),
            draft.tls_cert.as_str(),
            draft.tls_key.as_str()
        ),
        (
            "C:\\certs\\ca.crt",
            "C:\\certs\\client.crt",
            "C:\\certs\\client.key"
        )
    );
    let fx = Fixture::new("import-tls");
    let config = fx.config();
    let file = draft.to_file(&config).unwrap();
    assert_eq!(file.tls.mode, TlsModeConfig::VerifyCa);

    let mut sqlite = connection.clone();
    sqlite.engine = Ok(Engine::Sqlite);
    sqlite.database = "C:\\data\\x.db".into();
    let plan = import_plan(
        &sqlite,
        Engine::Sqlite,
        Source::User,
        true,
        "",
        &top_level(),
    );
    assert_eq!(plan.connection.tls_mode, TlsModeConfig::default());
    assert!(plan.connection.tls_ca.is_empty());
}

#[test]
fn replacing_takes_the_clients_settings_and_keeps_everything_else() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("import-replace");
    fx.write("user/connections/orders.toml", ORDERS);
    let config = fx.config();
    let backend = FakeBackend::default();
    let account = connection_account(&config, &personal("orders"));
    backend
        .keychain
        .lock()
        .unwrap()
        .insert(account.clone(), "old".into());

    let mut incoming = imported("Orders");
    incoming.host = "db2.internal".into();
    incoming.port = Some(6432);
    incoming.user = "app2".into();
    incoming.password = ImportedPassword::Read(Secret::new("from-the-client"));
    incoming.tls = Some(ImportedTls {
        mode: TlsModeConfig::Require,
        ca: String::new(),
        cert: String::new(),
        key: String::new(),
    });
    let existing = find_duplicate(&config, &incoming, Source::User).unwrap();
    let plan = import_plan(
        &incoming,
        Engine::Postgres,
        Source::User,
        true,
        "",
        &TargetFolder {
            folder: "imported".into(),
            keep_client_folders: false,
        },
    );
    let draft = replacement_draft(existing, &plan.connection);
    // The name, folder, description, timeouts and agents' access stay; read-only stays on.
    assert_eq!(draft.name, "Orders");
    assert_eq!(draft.folder, "");
    assert!(draft.read_only && draft.mcp_exposed);
    assert_eq!(draft.statement_timeout, Some(30));
    assert_eq!(draft.description, "The team's orders database.");
    assert_eq!(
        (draft.host.as_str(), draft.port, draft.user.as_str()),
        ("db2.internal", Some(6432), "app2")
    );
    assert_eq!(draft.password, PasswordChoice::Keychain);
    update_connection(
        &config,
        &personal("orders"),
        &draft,
        plan.password.as_ref(),
        &backend,
    )
    .unwrap();
    let text = fx.read("user/connections/orders.toml");
    assert!(text.contains("host = \"db2.internal\""), "{text}");
    assert!(text.contains("statement_timeout = 30"), "{text}");
    assert!(text.contains("[mcp]"), "{text}");
    assert!(
        !text.contains("from-the-client"),
        "a password reached the file: {text}"
    );
    // The client's password replaced the stored one, in the keychain only.
    assert_eq!(
        backend
            .keychain
            .lock()
            .unwrap()
            .get(&account)
            .map(String::as_str),
        Some("from-the-client")
    );
    // Still one connection: replaced, not added.
    assert_eq!(fx.config().connections.len(), 1);
}

#[test]
fn passwords_in_another_apps_keychain_are_read_only_when_asked_and_never_written_to_files() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("import-keychain");
    let config = fx.config();
    let backend = FakeBackend::default();
    backend.other_apps.lock().unwrap().insert(
        ("IntelliJ Platform DB — 1234".into(), "app".into()),
        "kept-by-datagrip".into(),
    );
    let mut connections = vec![
        ImportedConnection {
            password: ImportedPassword::InKeychain(KeychainItem {
                service: "IntelliJ Platform DB — 1234".into(),
                account: "app".into(),
            }),
            ..imported("Orders")
        },
        // Saved, but the entry is gone: asked when connecting.
        ImportedConnection {
            password: ImportedPassword::InKeychain(KeychainItem {
                service: "IntelliJ Platform DB — 5678".into(),
                account: "app".into(),
            }),
            ..imported("Gone")
        },
        imported("Nothing saved"),
    ];
    assert!(connections[0].has_password() && !connections[2].has_password());
    // Nothing is read before this call (the preview never reads the keychain).
    assert!(backend.other_app_reads.lock().unwrap().is_empty());
    let failed = read_stored_passwords(&mut connections, &backend);
    assert!(failed.is_empty());
    assert_eq!(backend.other_app_reads.lock().unwrap().len(), 2);
    assert_eq!(
        connections[0].password.secret().map(Secret::expose),
        Some("kept-by-datagrip")
    );
    assert!(connections[1].password.is_none() && connections[2].password.is_none());

    let plan = import_plan(
        &connections[0],
        Engine::Postgres,
        Source::User,
        true,
        "",
        &top_level(),
    );
    let id = add_connection(&config, &plan.connection, plan.password.as_ref(), &backend).unwrap();
    let account = connection_account(&config, &id);
    assert_eq!(
        backend
            .keychain
            .lock()
            .unwrap()
            .get(&account)
            .map(String::as_str),
        Some("kept-by-datagrip")
    );
    let text = fx.read("user/connections/orders.toml");
    assert!(!text.contains("kept-by-datagrip"), "{text}");
    let gone = import_plan(
        &connections[1],
        Engine::Postgres,
        Source::User,
        true,
        "",
        &top_level(),
    );
    assert_eq!(gone.connection.password, PasswordChoice::Prompt);

    // A keychain that refuses to read leaves the password out and says which connection.
    let locked = FakeBackend {
        fail_get: true,
        ..FakeBackend::default()
    };
    let mut again = vec![ImportedConnection {
        password: ImportedPassword::InKeychain(KeychainItem {
            service: "IntelliJ Platform DB — 1234".into(),
            account: "app".into(),
        }),
        ..imported("Orders")
    }];
    let failed = read_stored_passwords(&mut again, &locked);
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].0, "Orders");
    assert!(again[0].password.is_none());
}

#[test]
fn a_password_can_be_saved_even_if_only_a_network_profile_has_one() {
    let _turn = crate::serial::file_turn(module_path!());
    let mut connection = imported("Behind bastion");
    assert!(!connection.has_importable_password());
    connection.ssh = Some(ImportedSsh {
        host: "bastion.example".into(),
        port: None,
        user: "tunnel".into(),
        auth: spelaion_config::SshAuth::Password,
        key_path: String::new(),
        password: Some(Secret::new("test password")),
        keepalive_interval: None,
        keepalive_count: None,
        connect_timeout: None,
        local_port: None,
    });
    assert!(!connection.has_password());
    assert!(connection.has_importable_password());

    connection.ssh = None;
    connection.proxy = Some(ImportedProxy {
        host: "proxy.example".into(),
        port: None,
        user: "proxy".into(),
        password: Some(Secret::new("test password")),
    });
    assert!(connection.has_importable_password());

    connection.engine = Err("unsupported engine".into());
    assert!(!connection.has_importable_password());
}

#[test]
fn an_ssh_key_tunnel_becomes_a_network_profile_without_a_password() {
    let _turn = crate::serial::file_turn(module_path!());
    let mut connection = imported("Behind bastion");
    connection.host = "postgres".into();
    connection.ssh = Some(ImportedSsh {
        host: "127.0.0.1".into(),
        port: Some(2221),
        user: "spelaion".into(),
        auth: spelaion_config::SshAuth::Key,
        key_path: "C:\\keys\\id_ed25519".into(),
        password: None,
        keepalive_interval: None,
        keepalive_count: None,
        connect_timeout: None,
        local_port: None,
    });
    let name = connection.tunnel_name().unwrap();
    assert_eq!(name, "spelaion-127-0-0-1");
    let plan = import_plan(
        &connection,
        Engine::Postgres,
        Source::User,
        true,
        &name,
        &top_level(),
    );
    let (tunnel, secrets) = plan.tunnel.unwrap();
    assert_eq!(tunnel.hops[0].identity_file, "C:\\keys\\id_ed25519");
    assert_eq!(tunnel.hops[0].password, PasswordChoice::None);
    assert!(secrets.hops[0].is_none());
    assert_eq!(plan.connection.tunnel, name);
    let _: &ConnectionDraft = &plan.connection;
}
