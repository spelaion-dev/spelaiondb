//! Whether a connection's name is taken where it would be saved (ADR-116): the check the form
//! asks while the name is typed, and the same rule on saving.

use crate::common;

use common::{FakeBackend, Fixture, personal, team};
use spelaion_config::{
    ConnectionDraft, ConnectionNameCheck, Source, add_connection, connection_name_taken,
    edited_connection_name_taken, paste_connection, update_connection,
};

const ORDERS: &str = r#"schema_version = 1
name = "Orders"
engine = "postgres"
host = "db.internal"
database = "orders"
user = "app"
"#;

/// A connection file named `name`, the rest as `ORDERS`.
fn named(name: &str) -> String {
    ORDERS.replace("\"Orders\"", &format!("{name:?}"))
}

fn taken(name: &str) -> ConnectionNameCheck {
    ConnectionNameCheck::Taken { name: name.into() }
}

#[test]
fn connection_names_taken_are_those_with_the_same_file_name_in_the_same_folder() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("names-taken");
    fx.write("user/connections/orders.toml", ORDERS);
    // Renamed after it was saved: its file keeps the old name.
    fx.write("user/connections/old-billing.toml", &named("Billing"));
    fx.write("user/connections/prod/stock.toml", &named("Stock"));
    let config = fx.config();
    let check =
        |folder: &str, name: &str| connection_name_taken(&config, Source::User, folder, name, None);

    // Case, accents and punctuation aside, as the file name is made.
    assert_eq!(check("", "Orders"), taken("Orders"));
    assert_eq!(check("", "  orders! "), taken("Orders"));
    assert_eq!(check("", "Órders"), taken("Orders"));
    // Another connection's name, whatever its file is called.
    assert_eq!(check("", "billing"), taken("Billing"));
    // Another connection's file, whatever its name says.
    assert_eq!(check("", "Old billing"), taken("Billing"));
    // Another folder, another layer or another name is free.
    assert_eq!(check("prod", "Orders"), ConnectionNameCheck::Free);
    assert_eq!(check("", "Stock"), ConnectionNameCheck::Free);
    assert_eq!(check("prod", "stock"), taken("Stock"));
    assert_eq!(
        connection_name_taken(&config, Source::Workspace, "", "Orders", None),
        ConnectionNameCheck::Free
    );
    assert_eq!(check("", "Orders 2"), ConnectionNameCheck::Free);
    // An empty name, or one without a letter or digit, is left to saving's own error.
    assert_eq!(check("", ""), ConnectionNameCheck::Free);
    assert_eq!(check("", "!!"), ConnectionNameCheck::Free);
}

#[test]
fn connection_names_never_collide_with_the_connection_being_edited() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("names-edited");
    fx.write("user/connections/orders.toml", ORDERS);
    fx.write("user/connections/billing.toml", &named("Billing"));
    let config = fx.config();
    let orders = personal("orders");
    let check = |name: &str| connection_name_taken(&config, Source::User, "", name, Some(&orders));

    assert_eq!(check("Orders"), ConnectionNameCheck::Free);
    assert_eq!(check("ORDERS"), ConnectionNameCheck::Free);
    assert_eq!(check("Billing"), taken("Billing"));
}

#[test]
fn connection_names_kept_by_an_edit_are_free_as_saving_decides() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("names-edit-check");
    let backend = FakeBackend::default();
    // Two connections whose names already clash, as an older version could save them.
    fx.write("user/connections/orders.toml", ORDERS);
    fx.write("user/connections/orders-copy.toml", ORDERS);
    fx.write("user/connections/billing.toml", &named("Billing"));
    fx.write("user/connections/prod/orders.toml", ORDERS);
    let config = fx.config();
    let copy = personal("orders-copy");
    let check = |name: &str| edited_connection_name_taken(&config, &copy, name);

    // The form opened on the copy, its name untouched: free, and saving agrees.
    assert_eq!(check("Orders"), ConnectionNameCheck::Free);
    assert_eq!(check("  Orders "), ConnectionNameCheck::Free);
    let mut draft = ConnectionDraft::from_entry(config.connection(&copy).unwrap());
    draft.host = "other.internal".into();
    update_connection(&config, &copy, &draft, None, &backend).unwrap();

    // A changed name is checked in its own folder, and saving refuses the same.
    let config = fx.config();
    let check = |name: &str| edited_connection_name_taken(&config, &copy, name);
    assert_eq!(check("ORDERS"), taken("Orders"));
    assert_eq!(check("Billing"), taken("Billing"));
    assert_eq!(check("Stock"), ConnectionNameCheck::Free);
    let mut draft = ConnectionDraft::from_entry(config.connection(&copy).unwrap());
    draft.name = "ORDERS".into();
    let refused = update_connection(&config, &copy, &draft, None, &backend)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("already exists here"), "{refused}");

    // A connection that no longer exists is left to saving's own error.
    assert_eq!(
        edited_connection_name_taken(&config, &personal("gone"), "Orders"),
        ConnectionNameCheck::Free
    );
}

#[test]
fn connection_names_count_a_file_that_did_not_load() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("names-broken");
    fx.write(
        "repo/.spelaion/connections/broken.toml",
        "this is not toml [",
    );
    let config = fx.config();

    assert_eq!(
        connection_name_taken(&config, Source::Workspace, "", "Broken", None),
        taken("broken")
    );
    assert_eq!(
        connection_name_taken(&config, Source::User, "", "Broken", None),
        ConnectionNameCheck::Free
    );
}

#[test]
fn connection_names_in_use_are_refused_on_saving_with_the_same_rule() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("names-saving");
    let backend = FakeBackend::default();
    fx.write("user/connections/old-billing.toml", &named("Billing"));
    fx.write("repo/.spelaion/connections/orders.toml", ORDERS);
    fx.write("user/connections/orders.toml", ORDERS);
    let config = fx.config();
    let mut draft = ConnectionDraft::from_entry(config.connection(&personal("orders")).unwrap());

    // A new connection: its file would be free, but another connection has the name.
    draft.name = "BILLING".into();
    let refused = add_connection(&config, &draft, None, &backend).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("a connection named \"Billing\" already exists here: choose another name"),
        "{refused}"
    );
    assert!(!fx.user().join("connections/billing.toml").exists());

    // An edit that renames it to a name in use, in its own layer only.
    draft.name = "Billing".into();
    let refused = update_connection(&config, &personal("orders"), &draft, None, &backend)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("already exists here"), "{refused}");
    let mut team_draft = ConnectionDraft::from_entry(config.connection(&team("orders")).unwrap());
    team_draft.name = "Billing".into();
    update_connection(&config, &team("orders"), &team_draft, None, &backend).unwrap();

    // An edit that keeps its name is not checked, even when it clashes already.
    fx.write("user/connections/second-billing.toml", &named("Billing"));
    let config = fx.config();
    let mut second =
        ConnectionDraft::from_entry(config.connection(&personal("second-billing")).unwrap());
    second.host = "other.internal".into();
    update_connection(
        &config,
        &personal("second-billing"),
        &second,
        None,
        &backend,
    )
    .unwrap();
    // Renaming it to its own name in another case is its own name.
    let config = fx.config();
    let mut orders = ConnectionDraft::from_entry(config.connection(&personal("orders")).unwrap());
    orders.name = "ORDERS".into();
    update_connection(&config, &personal("orders"), &orders, None, &backend).unwrap();
}

#[test]
fn connection_names_pasted_skip_a_name_in_use() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("names-paste");
    let backend = FakeBackend::default();
    // "Orders" is taken by name, though no file is called orders.toml.
    fx.write("user/connections/legacy.toml", ORDERS);
    let config = fx.config();
    let pasted = paste_connection(&config, ORDERS, &backend).unwrap();
    assert_eq!(pasted.name, "Orders (copy)");
}
