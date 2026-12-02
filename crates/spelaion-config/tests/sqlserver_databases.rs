//! The other databases a SQL Server connection opens (ADR-094, extending ADR-074): `databases`
//! names them, as it already narrowed the tab's picker (SDB-396), and `all_databases` opens every
//! one the server lists. The configuration only: what loads and what is refused, what the
//! resolved connection carries, how the form writes it, what a paste, a copy and an engine change
//! keep, and what a trusted repository pins.

use crate::common;

use common::{FakeBackend, Fixture, personal, team};
use spelaion_config::{
    ConnectionDraft, Engine, OtherDatabases, ResolveError, Resolver, connection_clipboard_text,
    paste_connection, update_connection,
};

fn problems(fx: &Fixture) -> String {
    fx.config()
        .problems
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

const MSSQL: &str = "schema_version = 1\nname = \"Certs\"\nengine = \"sqlserver\"\nhost = \"rds.internal\"\n\
                     port = 1433\ndatabase = \"master\"\nuser = \"admin\"\n";

fn resolved(fx: &Fixture, name: &str) -> spelaion_config::ResolvedConnection {
    let config = fx.config();
    Resolver::new(&config, &fx.untrusted(), &FakeBackend::default())
        .resolve(&personal(name))
        .unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn a_sql_server_connection_names_or_opens_all_of_its_servers_databases() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("mssqldbs-load");
    fx.write("user/connections/own.toml", MSSQL);
    fx.write(
        "user/connections/named.toml",
        &format!("{MSSQL}databases = [\"cert_cpt\", \"Cert_Luckia\"]\n"),
    );
    fx.write(
        "user/connections/all.toml",
        &format!("{MSSQL}all_databases = true\n"),
    );
    assert_eq!(problems(&fx), "");

    // Without either key: nothing opens under it, and the picker shows every database, as
    // before (ADR-094 point 2).
    let own = resolved(&fx, "own");
    assert_eq!(own.other_databases, OtherDatabases::None);
    assert_eq!(own.databases, None);

    // `databases` is both what opens and what the picker shows: the same names.
    let named = resolved(&fx, "named");
    let names = vec!["cert_cpt".to_string(), "Cert_Luckia".to_string()];
    assert_eq!(named.other_databases, OtherDatabases::Named(names.clone()));
    assert_eq!(named.databases, Some(names));

    // All of them: the picker is not narrowed either.
    let all = resolved(&fx, "all");
    assert_eq!(all.other_databases, OtherDatabases::All);
    assert_eq!(all.databases, None);

    // A file without either key reads and writes as before: nothing new in it.
    let config = fx.config();
    let own = config.connection(&personal("own")).unwrap();
    assert!(own.file.databases.is_none() && !own.file.all_databases);
    let written = toml::to_string(&own.file).unwrap();
    assert!(!written.contains("databases"), "{written}");
}

#[test]
fn what_adr_094_refuses_is_refused_when_the_file_loads() {
    let _turn = crate::serial::file_turn(module_path!());
    for (name, text, says) in [
        (
            "both",
            format!("{MSSQL}databases = [\"cert_cpt\"]\nall_databases = true\n"),
            "cannot both be set",
        ),
        (
            "empty",
            format!("{MSSQL}databases = []\n"),
            "databases names at most",
        ),
        (
            "long",
            format!("{MSSQL}databases = [\"{}\"]\n", "x".repeat(129)),
            "databases names at most",
        ),
        (
            "pooler",
            format!("{MSSQL}pooler = \"session\"\nall_databases = true\n"),
            "pooler is for PostgreSQL",
        ),
    ] {
        let fx = Fixture::new(&format!("mssqldbs-refused-{name}"));
        fx.write("user/connections/db.toml", &text);
        let problems = problems(&fx);
        assert!(problems.contains(says), "{name}: {problems}");
    }
}

#[test]
fn the_form_saves_and_reads_back_each_of_the_three_choices() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("mssqldbs-form");
    let text = format!("# The RDS server.\n{MSSQL}[tls]\nmode = \"require\" # encrypted\n");
    let path = fx.write("user/connections/certs.toml", &text);
    let backend = FakeBackend::default();
    let config = fx.config();
    let id = personal("certs");
    let own = ConnectionDraft::from_entry(config.connection(&id).unwrap());
    assert!(own.databases.is_empty() && !own.all_databases);

    // These databases: trimmed, blanks left out, each once without regard to case, as SQL
    // Server's names and the picker's filter are (SDB-396).
    let named = ConnectionDraft {
        databases: vec![
            " cert_cpt ".into(),
            String::new(),
            "Cert_CPT".into(),
            "cert_luckia".into(),
        ],
        ..own.clone()
    };
    update_connection(&config, &id, &named, None, &backend).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(
        saved.contains("databases = [\"cert_cpt\", \"cert_luckia\"]"),
        "{saved}"
    );
    assert!(!saved.contains("all_databases"), "{saved}");
    assert!(saved.contains("# The RDS server.") && saved.contains("# encrypted"));

    // All of them: `databases` goes, whatever the form still held.
    let config = fx.config();
    let back = ConnectionDraft::from_entry(config.connection(&id).unwrap());
    let all = ConnectionDraft {
        all_databases: true,
        ..back.clone()
    };
    update_connection(&config, &id, &all, None, &backend).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains("all_databases = true"), "{saved}");
    assert!(!saved.contains("databases = ["), "{saved}");
    let config = fx.config();
    let back = ConnectionDraft::from_entry(config.connection(&id).unwrap());
    assert!(back.all_databases && back.databases.is_empty());

    // Only its own: the file is again exactly what it was.
    update_connection(&config, &id, &own, None, &backend).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

    // Changing the engine keeps neither key: what they open is this server's, and on MySQL or
    // PostgreSQL `databases` means something else (ADR-094 point 12).
    for to in [Engine::Mysql, Engine::Postgres] {
        let (other, change) = all.with_engine(to);
        assert!(!other.all_databases, "{to:?}");
        assert!(
            change.dropped.iter().any(|f| f == "all_databases"),
            "{to:?}: {change:?}"
        );
        let (other, change) = named.with_engine(to);
        assert!(other.databases.is_empty(), "{to:?}");
        assert!(
            change.dropped.iter().any(|f| f == "databases"),
            "{to:?}: {change:?}"
        );
    }
    // Nor into SQL Server from PostgreSQL or MySQL.
    let pg = ConnectionDraft {
        engine: Engine::Postgres,
        all_databases: true,
        databases: Vec::new(),
        ..own.clone()
    };
    let (mssql, _) = pg.with_engine(Engine::Sqlserver);
    assert!(!mssql.all_databases);
    let mysql = ConnectionDraft {
        engine: Engine::Mysql,
        databases: vec!["sales".into()],
        ..own.clone()
    };
    let (mssql, _) = mysql.with_engine(Engine::Sqlserver);
    assert!(mssql.databases.is_empty());
}

#[test]
fn a_paste_or_a_copy_keeps_the_list_and_leaves_all_databases_out() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("mssqldbs-paste");
    let backend = FakeBackend::default();
    // Without its list the picker would show every database: the list is kept (ADR-094
    // point 12).
    let pasted = paste_connection(
        &fx.config(),
        &format!("{MSSQL}databases = [\"cert_cpt\"]\n"),
        &backend,
    )
    .unwrap();
    assert!(
        !pasted.left_out.iter().any(|f| f == "databases"),
        "{:?}",
        pasted.left_out
    );
    let config = fx.config();
    assert_eq!(
        config.connection(&pasted.id).unwrap().file.databases,
        Some(vec!["cert_cpt".to_string()])
    );
    // `all_databases` is turned on by the user, never brought by text.
    let pasted = paste_connection(
        &fx.config(),
        &format!("{MSSQL}all_databases = true\n").replace("Certs", "Wide"),
        &backend,
    )
    .unwrap();
    assert!(pasted.left_out.iter().any(|f| f == "all_databases"));
    let config = fx.config();
    assert!(!config.connection(&pasted.id).unwrap().file.all_databases);

    fx.write(
        "user/connections/wide.toml",
        &format!("{MSSQL}all_databases = true\n"),
    );
    let config = fx.config();
    let copied =
        connection_clipboard_text(&config, &fx.untrusted(), &personal("wide"), &backend).unwrap();
    assert!(!copied.text.contains("all_databases"), "{}", copied.text);
    assert!(copied.left_out.iter().any(|f| f == "all_databases"));
}

#[test]
fn a_pulled_change_to_either_key_needs_the_repository_trusted_again() {
    let _turn = crate::serial::file_turn(module_path!());
    for (name, before, after, field) in [
        (
            "named",
            format!("{MSSQL}databases = [\"cert_cpt\"]\n"),
            format!("{MSSQL}databases = [\"cert_cpt\", \"payroll\"]\n"),
            "databases",
        ),
        (
            "all",
            MSSQL.to_string(),
            format!("{MSSQL}all_databases = true\n"),
            "all_databases",
        ),
    ] {
        let fx = Fixture::new(&format!("mssqldbs-trust-{name}"));
        fx.write("repo/.spelaion/connections/db.toml", &before);
        let trust = fx.trusted();
        let backend = FakeBackend::default();
        let config = fx.config();
        Resolver::new(&config, &trust, &backend)
            .resolve(&team("db"))
            .unwrap();
        fx.write("repo/.spelaion/connections/db.toml", &after);
        let config = fx.config();
        match Resolver::new(&config, &trust, &backend).resolve(&team("db")) {
            Err(ResolveError::Changed { change, .. }) => {
                let fields: Vec<&str> = change.fields.iter().map(|f| f.field.as_str()).collect();
                assert!(
                    !fields.is_empty()
                        && fields
                            .iter()
                            .all(|f| *f == field || f.starts_with(&format!("{field}."))),
                    "{name}: {fields:?}"
                );
            }
            other => panic!("{name}: {other:?}"),
        }
    }
}
