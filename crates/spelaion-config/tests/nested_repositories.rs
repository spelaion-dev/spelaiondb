//! A repository nested in another's folder (ADR-113): neither reads the other's keychain
//! entries, through a connection's id, a network profile's name or a named reference, under the
//! names entries have now or under the names they had before. The fake backend never touches the
//! real keychain.

use std::path::{Path, PathBuf};

use spelaion_config::{
    Config, ConnectionId, Password, Resolver, Source, TrustStore, connection_account,
    connection_password_stored, delete_connection, load, named_account, proxy_account,
    tunnel_account,
};
use spelaion_driver_api::Secret;

use crate::common::{FakeBackend, Fixture};

fn ws(path: &str) -> ConnectionId {
    ConnectionId {
        source: Source::Workspace,
        path: path.into(),
    }
}

fn connection(secret: &str) -> String {
    format!(
        "schema_version = 1\nengine = \"postgres\"\nhost = \"h\"\ndatabase = \"d\"\nuser = \"u\"\npassword = {{ secret = '{secret}' }}\n"
    )
}

/// The repository at `relative` of the fixture's folder, with a connection file per
/// `(id, secret reference)`.
fn repository(fx: &Fixture, relative: &str, connections: &[(&str, &str)]) -> PathBuf {
    std::fs::create_dir_all(fx.base.join(relative).join(".spelaion")).unwrap();
    for (id, secret) in connections {
        fx.write(
            &format!("{relative}/.spelaion/connections/{id}.toml"),
            &connection(secret),
        );
    }
    fx.base.join(relative)
}

/// Trusts each repository as it is now and returns the store that knows them all.
fn trust_all(fx: &Fixture, roots: &[&Path]) -> TrustStore {
    for root in roots {
        let mut trust = TrustStore::load(&fx.user()).unwrap();
        trust.trust(&load(Some(root), &fx.user())).unwrap();
    }
    TrustStore::load(&fx.user()).unwrap()
}

/// The name a repository's entry had before ADR-113: its canonical root and one `/`.
fn old_name(root: &Path, own: &str) -> String {
    format!(
        "repo:{}/{own}",
        std::fs::canonicalize(root).unwrap().display()
    )
}

fn password(config: &Config, trust: &TrustStore, backend: &FakeBackend, id: &str) -> Password {
    Resolver::new(config, trust, backend)
        .resolve(&ws(id))
        .unwrap()
        .password
}

fn asked(password: &Password) -> bool {
    matches!(password, Password::Prompt { save_to: Some(_) })
}

#[test]
fn nested_repositories_never_share_a_keychain_name() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("nested-names");
    let outer = fx.repo();
    let sub = repository(&fx, "repo/sub", &[]);
    // Where an outer profile's entries started before: `repo:<outer>/tunnel/…`.
    let tunnel = repository(&fx, "repo/tunnel", &[]);
    let outer_config = load(Some(&outer), &fx.user());

    // Every name the outer repository's files can choose that once met a nested one's, with
    // `\` as typed on Windows too.
    let mut outer_names = Vec::new();
    for id in ["sub/orders", "tunnel/a/1", "sub\\orders"] {
        outer_names.push(connection_account(&outer_config, &ws(id)));
    }
    for name in [
        "sub/orders/password",
        "sub//orders/password",
        "sub\\orders/password",
        "/sub/orders/password",
        "\\sub/orders/password",
        "tunnel/a/1/password",
        "sub",
    ] {
        outer_names.push(named_account(&outer_config, Source::Workspace, name).unwrap());
    }
    for profile in ["a", "sub", "a\\b"] {
        outer_names.push(tunnel_account(&outer_config, Source::Workspace, profile, 0));
        outer_names.push(proxy_account(&outer_config, Source::Workspace, profile));
    }

    for nested in [&sub, &tunnel] {
        let config = load(Some(nested), &fx.user());
        let mut names = Vec::new();
        for id in ["orders", "a/1", "password"] {
            names.push(connection_account(&config, &ws(id)));
        }
        for name in ["orders/password", "a/1/password", "password", "x"] {
            names.push(named_account(&config, Source::Workspace, name).unwrap());
        }
        for profile in ["a", "orders"] {
            names.push(tunnel_account(&config, Source::Workspace, profile, 0));
            names.push(proxy_account(&config, Source::Workspace, profile));
        }
        for name in &names {
            assert!(
                !outer_names.contains(name),
                "{} shares {name} with the outer repository",
                nested.display()
            );
        }
    }
}

#[test]
fn neither_nested_repository_reads_the_others_password() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("nested-reads");
    let outer = repository(
        &fx,
        "repo",
        &[
            ("sub/orders", "keychain"),
            ("named", "keychain:orders/password"),
        ],
    );
    let nested = repository(&fx, "repo/sub", &[("orders", "keychain")]);
    let trust = trust_all(&fx, &[&outer, &nested]);
    let outer_config = load(Some(&outer), &fx.user());
    let nested_config = load(Some(&nested), &fx.user());
    let backend = FakeBackend::default();

    // The nested repository's password, remembered where its first connection asks.
    let Password::Prompt {
        save_to: Some(nested_entry),
    } = password(&nested_config, &trust, &backend, "orders")
    else {
        panic!("the nested repository's first connection asks");
    };
    Resolver::new(&nested_config, &trust, &backend)
        .remember_password(&nested_entry, &Secret::new("nested-secret"))
        .unwrap();
    assert_eq!(
        password(&nested_config, &trust, &backend, "orders"),
        Password::Value(Secret::new("nested-secret"))
    );

    // The outer repository's connection at `sub/orders` and a named reference that spells the
    // nested one's path ask for their own: neither reads it.
    assert!(asked(&password(
        &outer_config,
        &trust,
        &backend,
        "sub/orders"
    )));
    assert!(asked(&password(&outer_config, &trust, &backend, "named")));
    for name in [
        "sub/orders/password",
        "sub\\orders\\password",
        "/orders/password",
    ] {
        fx.write(
            "repo/.spelaion/connections/named.toml",
            &connection(&format!("keychain:{name}")),
        );
        let trust = trust_all(&fx, &[&outer]);
        let config = load(Some(&outer), &fx.user());
        assert!(
            asked(&password(&config, &trust, &backend, "named")),
            "{name}"
        );
    }

    // The outer one remembers its own; each reads its own from then on.
    Resolver::new(&outer_config, &trust, &backend)
        .remember_password(
            &connection_account(&outer_config, &ws("sub/orders")),
            &Secret::new("outer-secret"),
        )
        .unwrap();
    assert_eq!(
        password(&outer_config, &trust, &backend, "sub/orders"),
        Password::Value(Secret::new("outer-secret"))
    );
    assert_eq!(
        password(&nested_config, &trust, &backend, "orders"),
        Password::Value(Secret::new("nested-secret"))
    );
}

#[test]
fn an_old_name_another_repository_could_have_written_is_not_read_nor_deleted() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("nested-old-names");
    let outer = repository(&fx, "repo", &[("sub/orders", "keychain")]);
    let nested = repository(&fx, "repo/sub", &[("orders", "keychain")]);
    let trust = trust_all(&fx, &[&outer, &nested]);
    let outer_config = load(Some(&outer), &fx.user());
    let nested_config = load(Some(&nested), &fx.user());

    // The nested repository's password under its name before ADR-113: on Linux and macOS also
    // the outer one's old name for `sub/orders`.
    let nested_old = old_name(&nested, "orders/password");
    let backend = FakeBackend::default();
    backend
        .keychain
        .lock()
        .unwrap()
        .insert(nested_old.clone(), "nested-secret".into());
    assert!(asked(&password(
        &outer_config,
        &trust,
        &backend,
        "sub/orders"
    )));
    let outer_entry = outer_config.connection(&ws("sub/orders")).unwrap().clone();
    assert!(!connection_password_stored(
        &outer_config,
        &outer_entry,
        &backend
    ));
    // Deleting the outer connection leaves the nested one's entry alone.
    delete_connection(&outer_config, &ws("sub/orders"), &backend).unwrap();
    assert_eq!(
        backend.keychain.lock().unwrap().get(&nested_old).cloned(),
        Some("nested-secret".to_string())
    );

    // The outer repository's password under its old name is not read by the nested one.
    let outer_old = old_name(&outer, "sub/orders/password");
    let backend = FakeBackend::default();
    backend
        .keychain
        .lock()
        .unwrap()
        .insert(outer_old.clone(), "outer-secret".into());
    assert!(asked(&password(&nested_config, &trust, &backend, "orders")));
    assert_eq!(
        backend.keychain.lock().unwrap().get(&outer_old).cloned(),
        Some("outer-secret".to_string())
    );
}

/// On Linux and macOS a nested repository's old names are the outer one's too, and one that is
/// not on disk now still counts while the trust store names it.
#[cfg(unix)]
#[test]
fn an_old_name_of_a_nested_repository_gone_from_disk_is_still_not_read() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("nested-gone");
    let outer = repository(&fx, "repo", &[("sub/orders", "keychain")]);
    let nested = repository(&fx, "repo/sub", &[("orders", "keychain")]);
    let nested_old = old_name(&nested, "orders/password");
    trust_all(&fx, &[&outer, &nested]);
    std::fs::remove_dir_all(&nested).unwrap();
    let trust = TrustStore::load(&fx.user()).unwrap();
    let outer_config = load(Some(&outer), &fx.user());
    let backend = FakeBackend::default();
    backend
        .keychain
        .lock()
        .unwrap()
        .insert(nested_old, "nested-secret".into());
    assert!(asked(&password(
        &outer_config,
        &trust,
        &backend,
        "sub/orders"
    )));
}

#[test]
fn an_old_name_only_its_repository_could_have_written_is_read_and_moved() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("nested-moved");
    let root = repository(
        &fx,
        "repo",
        &[("prod/orders", "keychain"), ("named", "keychain:shared-db")],
    );
    let trust = trust_all(&fx, &[&root]);
    let config = load(Some(&root), &fx.user());
    let backend = FakeBackend::default();
    let old_connection = old_name(&root, "prod/orders/password");
    let old_named = old_name(&root, "shared-db");
    {
        let mut keychain = backend.keychain.lock().unwrap();
        keychain.insert(old_connection.clone(), "orders-secret".into());
        keychain.insert(old_named.clone(), "shared-secret".into());
    }
    let entry = config.connection(&ws("prod/orders")).unwrap().clone();
    assert!(connection_password_stored(&config, &entry, &backend));

    assert_eq!(
        password(&config, &trust, &backend, "prod/orders"),
        Password::Value(Secret::new("orders-secret"))
    );
    assert_eq!(
        password(&config, &trust, &backend, "named"),
        Password::Value(Secret::new("shared-secret"))
    );
    // Moved to the names they have now.
    let keychain = backend.keychain.lock().unwrap().clone();
    assert_eq!(
        keychain[&connection_account(&config, &ws("prod/orders"))],
        "orders-secret"
    );
    assert_eq!(
        keychain[&named_account(&config, Source::Workspace, "shared-db").unwrap()],
        "shared-secret"
    );
    assert!(!keychain.contains_key(&old_connection));
    assert!(!keychain.contains_key(&old_named));
}
