//! A session made from another one (SDB-426): after the user saves an edit, the source
//! session's resolution is the connection as it was, so the next session is opened from the
//! saved file instead; the typed password goes only to the same login on the same route.
//! Needs nothing external (SQLite is compiled in; the server connections are only resolved).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use spelaion_config::{
    ConnectionDraft, ConnectionId, ResolveError, ResolvedConnection, Resolver, Source,
    SystemBackend, TrustStore, load, update_connection,
};
use spelaion_core::session_source::{SourceSession, carried_password, source_session};
use spelaion_core::{
    Configuration, Engines, OpenConnection, OpenError, OpenOptions, OtherDatabaseError,
    ResultStore, TunnelPool, change_session_database, database_owner, open_connection,
};
use spelaion_driver_api::{ConnectParams, Connection, Driver, DriverError, Secret};
use spelaion_driver_sqlite::SqliteDriver;
use spelaion_ssh::{KnownHosts, NonInteractive};

struct Folder {
    base: PathBuf,
}

impl Folder {
    fn new(name: &str) -> Self {
        let base = std::env::temp_dir().join(format!(
            "spelaion-session-source-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("user/connections")).unwrap();
        std::fs::create_dir_all(base.join("user/tunnels")).unwrap();
        Self { base }
    }

    fn user(&self) -> PathBuf {
        self.base.join("user")
    }

    fn write(&self, relative: &str, content: &str) {
        std::fs::write(self.user().join(relative), content).unwrap();
    }

    fn config(&self) -> spelaion_config::Config {
        let config = load(None, &self.user());
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        config
    }

    fn resolve(&self, config: &spelaion_config::Config, id: &ConnectionId) -> ResolvedConnection {
        let trust = TrustStore::load(&self.user()).unwrap();
        Resolver::new(config, &trust, &SystemBackend)
            .resolve(id)
            .expect("resolving")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn personal(path: &str) -> ConnectionId {
    ConnectionId {
        source: Source::User,
        path: path.into(),
    }
}

#[tokio::test]
async fn after_a_saved_edit_a_session_made_from_an_open_one_uses_the_saved_file() {
    let _turn = crate::serial::file_turn(module_path!());
    let folder = Folder::new("edit");
    let db = folder
        .base
        .join("app.db")
        .display()
        .to_string()
        .replace('\\', "/");
    // An empty file is an empty SQLite database.
    std::fs::write(folder.base.join("app.db"), b"").unwrap();
    folder.write(
        "connections/local.toml",
        &format!(
            "schema_version = 1\nname = \"Local\"\nengine = \"sqlite\"\ndatabase = \"{db}\"\nstatement_timeout = 5\n"
        ),
    );
    let id = personal("local");
    let config = folder.config();
    let opened = config.connection_definition(&id, false).unwrap();
    let source = open_connection(
        folder.resolve(&config, &id),
        &Engines::builtin(),
        OpenOptions {
            tunnels: Arc::new(TunnelPool::new()),
            known_hosts: KnownHosts {
                team_files: Vec::new(),
                user_file: None,
                app_file: folder.user().join("known_hosts"),
            },
            interaction: Arc::new(NonInteractive),
            password: None,
            read_only_session: false,
        },
        Arc::new(ResultStore::new()),
    )
    .await
    .expect("opening");

    // Moved to another folder while it is open (SDB-717), the same session answers under its new
    // identifier, and so does what is opened from it.
    assert_eq!(source.connection_id(), id);
    source.moved_to(personal("prod/local"));
    assert_eq!(source.connection_id(), personal("prod/local"));
    assert_eq!(source.resolved_now().id, personal("prod/local"));
    assert_eq!(
        source.resolved_now().params.database,
        source.resolved.params.database
    );
    assert_eq!(source.liveness().lost(), None);
    source.moved_to(id.clone());

    // Nothing changed, or only another connection: the source's resolution is still current.
    assert_eq!(
        source_session(&opened, config.connection_definition(&id, false).as_ref()),
        SourceSession::Current
    );
    folder.write(
        "connections/other.toml",
        "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"other.db\"\n",
    );
    let config = folder.config();
    assert_eq!(
        source_session(&opened, config.connection_definition(&id, false).as_ref()),
        SourceSession::Current
    );

    // The user saves an edit. The open session still holds the connection as it was: that
    // is what a session made from it reused before SDB-426.
    let edited = ConnectionDraft {
        statement_timeout: Some(9),
        ..ConnectionDraft::from_entry(config.connection(&id).unwrap())
    };
    update_connection(&config, &id, &edited, None, &SystemBackend).unwrap();
    let config = folder.config();
    assert_eq!(
        source.resolved.statement_timeout,
        Some(Duration::from_secs(5))
    );
    let now = config.connection_definition(&id, false);
    assert_eq!(
        source_session(&opened, now.as_ref()),
        SourceSession::Changed
    );
    assert_eq!(
        folder.resolve(&config, &id).statement_timeout,
        Some(Duration::from_secs(9)),
        "the saved file"
    );

    // What else a session is opened from: user.toml (masking, variables) and whether the
    // repository is trusted. A removed connection is never reused either.
    let opened = now.unwrap();
    folder.write(
        "user.toml",
        "schema_version = 1\n[masking]\nalways = [\"*secret*\"]\n",
    );
    let config = folder.config();
    assert_eq!(
        source_session(&opened, config.connection_definition(&id, false).as_ref()),
        SourceSession::Changed
    );
    let opened = config.connection_definition(&id, false).unwrap();
    assert_eq!(
        source_session(&opened, config.connection_definition(&id, true).as_ref()),
        SourceSession::Changed
    );
    std::fs::remove_file(folder.user().join("connections/local.toml")).unwrap();
    let config = folder.config();
    assert_eq!(
        source_session(&opened, config.connection_definition(&id, false).as_ref()),
        SourceSession::Changed
    );
    source.close().await;
}

#[test]
fn the_typed_password_goes_only_to_the_same_login_on_the_same_route() {
    let _turn = crate::serial::file_turn(module_path!());
    let folder = Folder::new("password");
    folder.write(
        "tunnels/jump.toml",
        "schema_version = 1\n[[hops]]\nhost = \"jump.internal\"\nuser = \"ops\"\nauth = [\"agent\"]\n",
    );
    folder.write(
        "tunnels/other.toml",
        "schema_version = 1\n[[hops]]\nhost = \"elsewhere.example\"\nuser = \"ops\"\nauth = [\"agent\"]\n",
    );
    let base = "schema_version = 1\nengine = \"postgres\"\nhost = \"db.internal\"\ndatabase = \"app\"\nuser = \"app\"\npassword = { secret = \"prompt\" }\ntunnel = \"jump\"\n";
    let resolved = |text: &str| {
        folder.write("connections/pg.toml", text);
        let config = folder.config();
        folder.resolve(&config, &personal("pg"))
    };
    let old = resolved(base);
    let typed = Secret::new("typed-for-db.internal");

    // A setting that does not change where it logs in keeps the typed password.
    let same = resolved(&format!("{base}statement_timeout = 30\n"));
    assert_eq!(
        carried_password(&old, &same, Some(&typed)).map(|s| s.expose().to_string()),
        Some("typed-for-db.internal".into())
    );
    // Nor does its TLS mode: it is the same server (SDB-860).
    let tls = resolved(&format!("{base}[tls]\nmode = \"disable\"\n"));
    assert!(carried_password(&old, &tls, Some(&typed)).is_some());
    // Nothing typed, nothing carried.
    assert!(carried_password(&old, &same, None).is_none());

    // Another server, port, user, network profile or engine: asked again, never sent there.
    for (what, text) in [
        ("host", base.replace("db.internal", "evil.example")),
        ("port", format!("{base}port = 6543\n")),
        ("user", base.replace("user = \"app\"", "user = \"admin\"")),
        (
            "tunnel",
            base.replace("tunnel = \"jump\"", "tunnel = \"other\""),
        ),
        ("no tunnel", base.replace("tunnel = \"jump\"\n", "")),
        (
            "kubernetes",
            base.replace(
                "tunnel = \"jump\"\n",
                "[kubernetes]\nresource = \"svc/db\"\n",
            ),
        ),
        (
            "engine",
            base.replace("\"postgres\"", "\"mysql\"")
                .replace("database = \"app\"\n", ""),
        ),
    ] {
        let new = resolved(&text);
        assert!(
            carried_password(&old, &new, Some(&typed)).is_none(),
            "{what}: the typed password went to a changed login"
        );
    }
    // SDB-860: a context of the same name in another file may be another cluster.
    let cluster = |kubeconfig: &str| {
        resolved(&base.replace(
            "tunnel = \"jump\"\n",
            &format!("[kubernetes]\ncontext = \"prod\"\nresource = \"svc/db\"\n{kubeconfig}"),
        ))
    };
    let first = cluster("kubeconfig = \"one.yaml\"\n");
    let again = cluster("kubeconfig = \"one.yaml\"\n");
    assert!(carried_password(&first, &again, Some(&typed)).is_some());
    for other in ["kubeconfig = \"two.yaml\"\n", ""] {
        assert!(
            carried_password(&first, &cluster(other), Some(&typed)).is_none(),
            "{other:?}: the typed password went to another cluster"
        );
    }
    // A password that now comes from somewhere else (an environment variable here, one that is always set) is that
    // one, never the typed one.
    let from_env = resolved(&base.replace("{ secret = \"prompt\" }", "{ secret = \"env:PATH\" }"));
    assert!(carried_password(&old, &from_env, Some(&typed)).is_none());
}

/// A server and the password sent to it.
type Login = (String, Option<String>);

/// PostgreSQL's place, taken by an empty SQLite that keeps the server and the password of each
/// login.
#[derive(Default)]
struct Logins(Arc<Mutex<Vec<Login>>>);

#[async_trait::async_trait]
impl Driver for Logins {
    fn engine(&self) -> &str {
        "postgres"
    }

    async fn connect(&self, params: &ConnectParams) -> Result<Box<dyn Connection>, DriverError> {
        let password = params.password.as_ref().map(|p| p.expose().to_string());
        self.0.lock().unwrap().push((params.host.clone(), password));
        let memory = ConnectParams {
            database: ":memory:".into(),
            ..params.clone()
        };
        SqliteDriver::default().connect(&memory).await
    }
}

/// SDB-853: a tab on another database goes back to its connection's own, which opens as the file
/// says by then. The password typed for the tab goes there only if it is the same login.
#[tokio::test]
async fn going_back_to_the_own_database_takes_the_typed_password_only_to_the_same_login() {
    let _turn = crate::serial::file_turn(module_path!());
    let folder = Folder::new("back");
    folder.write(
        "tunnels/jump.toml",
        "schema_version = 1\n[[hops]]\nhost = \"127.0.0.1\"\nport = 1\nuser = \"ops\"\nauth = [\"agent\"]\n",
    );
    folder.write(
        "tunnels/proxy.toml",
        "schema_version = 1\n[proxy]\ntype = \"socks5\"\nhost = \"127.0.0.1\"\nport = 1\n",
    );
    let logins = Logins::default();
    let seen = logins.0.clone();
    let engines = Engines::builtin().with_driver(Arc::new(logins));
    let typed = "typed-for-db.internal";
    let options = || OpenOptions {
        tunnels: Arc::new(TunnelPool::new()),
        known_hosts: KnownHosts {
            team_files: Vec::new(),
            user_file: None,
            app_file: folder.user().join("known_hosts"),
        },
        interaction: Arc::new(NonInteractive),
        password: Some(Secret::new(typed)),
        read_only_session: false,
    };
    let own = "schema_version = 1\nengine = \"postgres\"\nhost = \"db.internal\"\ndatabase = \"app\"\ndatabases = [\"other\"]\nuser = \"app\"\npassword = { secret = \"prompt\" }\n";
    // The tab, on `other`.
    folder.write(
        "connections/pg.toml",
        &own.replace("database = \"app\"", "database = \"other\"")
            .replace("databases = [\"other\"]", "databases = [\"app\"]"),
    );
    let tab = folder.resolve(&folder.config(), &personal("pg"));
    let tab = open_connection(tab, &engines, options(), Arc::new(ResultStore::new()))
        .await
        .expect("opening the tab");
    assert_eq!(tab.resolved.params.database, "other");

    let back = async |file: &str| -> Result<OpenConnection, OtherDatabaseError> {
        seen.lock().unwrap().clear();
        folder.write("connections/pg.toml", file);
        let config = folder.config();
        let trust = TrustStore::load(&folder.user()).unwrap();
        let configuration = Configuration {
            config: &config,
            open: &[],
            trust: &trust,
            backend: &SystemBackend,
        };
        let results = Arc::new(ResultStore::new());
        change_session_database(&tab, "app", &configuration, &engines, options(), results).await
    };
    let logins = || seen.lock().unwrap().clone();

    // The same login, though something else changed: nothing is asked again.
    let same = back(&format!("{own}statement_timeout = 30\n"))
        .await
        .expect("the same login");
    assert_eq!(same.resolved.params.database, "app");
    assert_eq!(logins(), [("db.internal".into(), Some(typed.into()))]);
    same.close().await;

    for (what, file) in [
        ("server", own.replace("db.internal", "elsewhere.example")),
        ("port", format!("{own}port = 6543\n")),
        ("user", own.replace("user = \"app\"", "user = \"admin\"")),
        ("hop", format!("{own}tunnel = \"jump\"\n")),
        ("proxy", format!("{own}tunnel = \"proxy\"\n")),
    ] {
        let refused = back(&file).await.map(|_| ());
        assert!(
            matches!(
                refused,
                Err(OtherDatabaseError::Open(OpenError::PasswordRequired { .. }))
            ),
            "{what}: {refused:?}"
        );
        assert!(logins().is_empty(), "{what}: {:?}", logins());
    }

    // Another server with a password of its own (a variable that is always set) opens with it.
    let file = own
        .replace("db.internal", "elsewhere.example")
        .replace("{ secret = \"prompt\" }", "{ secret = \"env:PATH\" }");
    let elsewhere = back(&file).await.expect("its own password");
    let [(host, password)] = &logins()[..] else {
        panic!("{:?}", logins());
    };
    assert_eq!(host, "elsewhere.example");
    assert_eq!(password.as_deref(), std::env::var("PATH").ok().as_deref());
    elsewhere.close().await;
    tab.close().await;
}

/// SDB-865: a repository's connection changed and nobody reviewed it. Its own database was said not
/// to be one of its databases; what is said now is the change, and nothing is opened.
#[tokio::test]
async fn going_back_to_the_own_database_says_that_its_change_is_not_reviewed() {
    let _turn = crate::serial::file_turn(module_path!());
    let base = std::env::temp_dir().join(format!("spelaion-back-changed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (repo, user) = (base.join("repo"), base.join("user"));
    let connections = repo.join(".spelaion").join("connections");
    std::fs::create_dir_all(&connections).unwrap();
    std::fs::create_dir_all(&user).unwrap();
    let file = |host: &str, database: &str, other: &str| {
        format!(
            "schema_version = 1\nengine = \"postgres\"\nhost = \"{host}\"\ndatabase = \"{database}\"\ndatabases = [\"{other}\"]\nuser = \"app\"\npassword = {{ secret = \"prompt\" }}\n"
        )
    };
    let write = |name: &str, text: &str| std::fs::write(connections.join(name), text).unwrap();
    write("pg.toml", &file("db.internal", "other", "app"));
    // Another connection with the same login has it too: the tab's own still goes first.
    write("twin.toml", &file("db.internal", "app", "other"));
    let config = load(Some(&repo), &user);
    let mut trust = TrustStore::load(&user).unwrap();
    trust.trust(&config).unwrap();
    let id = ConnectionId {
        source: Source::Workspace,
        path: "pg".into(),
    };
    let resolved = Resolver::new(&config, &trust, &SystemBackend)
        .resolve(&id)
        .unwrap();
    let logins = Logins::default();
    let seen = logins.0.clone();
    let engines = Engines::builtin().with_driver(Arc::new(logins));
    let options = || OpenOptions {
        tunnels: Arc::new(TunnelPool::new()),
        known_hosts: KnownHosts {
            team_files: Vec::new(),
            user_file: None,
            app_file: user.join("known_hosts"),
        },
        interaction: Arc::new(NonInteractive),
        password: Some(Secret::new("typed")),
        read_only_session: false,
    };
    let results = || Arc::new(ResultStore::new());
    let tab = open_connection(resolved, &engines, options(), results())
        .await
        .expect("opening the tab");
    seen.lock().unwrap().clear();

    write("pg.toml", &file("elsewhere.example", "app", "other"));
    let config = load(Some(&repo), &user);
    let configuration = Configuration {
        config: &config,
        open: &[],
        trust: &trust,
        backend: &SystemBackend,
    };
    let refused =
        change_session_database(&tab, "app", &configuration, &engines, options(), results())
            .await
            .map(|_| ());
    assert!(
        matches!(
            refused,
            Err(OtherDatabaseError::Unusable(ResolveError::Changed { .. }))
        ),
        "{refused:?}"
    );
    assert!(seen.lock().unwrap().is_empty());
    // It is the tab's own, not another connection's.
    assert!(database_owner(&tab, "app", &configuration).is_none());
    // One that its file does not name is still said so.
    let refused = change_session_database(
        &tab,
        "third",
        &configuration,
        &engines,
        options(),
        results(),
    )
    .await
    .map(|_| ());
    assert!(
        !matches!(refused, Err(OtherDatabaseError::Unusable(_)) | Ok(())),
        "{refused:?}"
    );
    tab.close().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// SDB-876, SDB-859: with two folders open, the first tightens a personal connection's type, and
/// the second is the one shown. A tab that goes to another database and back has the same
/// safeguards and masked columns as when it connected.
#[tokio::test]
async fn going_back_to_the_own_database_keeps_what_every_open_folder_tightens() {
    let _turn = crate::serial::file_turn(module_path!());
    let base = std::env::temp_dir().join(format!("spelaion-back-folders-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let write = |relative: &str, content: &str| {
        let path = base.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    };
    let connection = |database: &str, other: &str| {
        format!(
            "schema_version = 1\nengine = \"postgres\"\nhost = \"db.internal\"\nenv = \"dev\"\ndatabase = \"{database}\"\ndatabases = [\"{other}\"]\nuser = \"app\"\npassword = {{ secret = \"prompt\" }}\n"
        )
    };
    write("user/connections/pg.toml", &connection("app", "other"));
    write(
        "a/.spelaion/connection-types.toml",
        "schema_version = 1\n\n[types.dev]\nconfirm_execution = true\nmanual_commit = true\nmask_columns = [\"*card*\"]\n",
    );
    write(
        "b/.spelaion/connections/local.toml",
        "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"b.db\"\n",
    );
    let user = base.join("user");
    let read = || {
        (
            load(Some(&base.join("a")), &user),
            load(Some(&base.join("b")), &user),
        )
    };
    let (a, b) = read();
    let mut trust = TrustStore::load(&user).unwrap();
    trust.trust(&a).unwrap();
    trust.trust(&b).unwrap();
    let connected = |a: &spelaion_config::Config, b: &spelaion_config::Config| {
        Resolver::new(b, &trust, &SystemBackend)
            .with_open_folders(&[a, b])
            .resolve(&personal("pg"))
            .expect("resolving")
    };
    let engines = Engines::builtin().with_driver(Arc::new(Logins::default()));
    let options = || OpenOptions {
        tunnels: Arc::new(TunnelPool::new()),
        known_hosts: KnownHosts {
            team_files: Vec::new(),
            user_file: None,
            app_file: user.join("known_hosts"),
        },
        interaction: Arc::new(NonInteractive),
        password: Some(Secret::new("typed")),
        read_only_session: false,
    };
    let results = || Arc::new(ResultStore::new());
    // The tab, on `other`: what it was opened from does not matter to where it goes back.
    write("user/connections/pg.toml", &connection("other", "app"));
    let (a_then, b_then) = read();
    let tab = open_connection(connected(&a_then, &b_then), &engines, options(), results())
        .await
        .expect("opening the tab");

    write("user/connections/pg.toml", &connection("app", "other"));
    let at_first = connected(&a, &b);
    let kind = at_first.kind.as_ref().expect("its type");
    assert!(kind.safeguards.confirm_execution && kind.safeguards.manual_commit);
    assert_eq!(at_first.masking.required, ["*card*"]);
    let configuration = Configuration {
        config: &b,
        open: &[&a, &b],
        trust: &trust,
        backend: &SystemBackend,
    };
    let back = change_session_database(&tab, "app", &configuration, &engines, options(), results())
        .await
        .expect("going back");
    assert_eq!(back.resolved.params.database, "app");
    assert_eq!(
        back.resolved.kind.as_ref().map(|kind| kind.safeguards),
        Some(kind.safeguards)
    );
    assert_eq!(back.resolved.masking, at_first.masking);
    back.close().await;
    tab.close().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// SDB-859: which connection a database belongs to is asked with every open folder too. Two
/// personal connections go through the network profile of a folder that is not the one shown.
#[tokio::test]
async fn a_databases_owner_is_found_through_another_open_folders_network_profile() {
    let _turn = crate::serial::file_turn(module_path!());
    let base = std::env::temp_dir().join(format!("spelaion-owner-folders-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let write = |relative: &str, content: &str| {
        let path = base.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    };
    let connection = |database: &str, other: &str, tunnel: &str| {
        format!(
            "schema_version = 1\nengine = \"postgres\"\nhost = \"db.internal\"\ndatabase = \"{database}\"\ndatabases = [\"{other}\"]\nuser = \"app\"\n{tunnel}"
        )
    };
    write("user/connections/pg.toml", &connection("app", "other", ""));
    // The same server, user and database by another way in: not the same login.
    write(
        "user/connections/away.toml",
        &connection("other", "app", "tunnel = \"jump\"\n"),
    );
    write(
        "a/.spelaion/tunnels/jump.toml",
        "schema_version = 1\n[[hops]]\nhost = \"127.0.0.1\"\nport = 1\nuser = \"ops\"\nauth = [\"agent\"]\n",
    );
    write(
        "b/.spelaion/connections/local.toml",
        "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"b.db\"\n",
    );
    let user = base.join("user");
    let a = load(Some(&base.join("a")), &user);
    let b = load(Some(&base.join("b")), &user);
    let mut trust = TrustStore::load(&user).unwrap();
    trust.trust(&a).unwrap();
    trust.trust(&b).unwrap();
    let open = [&a, &b];
    let resolved = Resolver::new(&b, &trust, &SystemBackend)
        .with_open_folders(&open)
        .resolve(&personal("pg"))
        .unwrap();
    let engines = Engines::builtin().with_driver(Arc::new(Logins::default()));
    let options = OpenOptions {
        tunnels: Arc::new(TunnelPool::new()),
        known_hosts: KnownHosts {
            team_files: Vec::new(),
            user_file: None,
            app_file: user.join("known_hosts"),
        },
        interaction: Arc::new(NonInteractive),
        password: None,
        read_only_session: false,
    };
    let own = open_connection(resolved, &engines, options, Arc::new(ResultStore::new()))
        .await
        .expect("opening");
    let configuration = Configuration {
        config: &b,
        open: &open,
        trust: &trust,
        backend: &SystemBackend,
    };
    assert_eq!(database_owner(&own, "other", &configuration), None);
    own.close().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// Several folders open (ADR-075, SDB-526): a personal connection's session is not reused
/// once a folder it reads changed (here folder B's types, which tighten it), while folder A's
/// connection, which never reads B, keeps reusing its own.
#[test]
fn a_change_in_another_open_folder_stops_reusing_a_personal_connections_session() {
    let _turn = crate::serial::file_turn(module_path!());
    let base = std::env::temp_dir().join(format!(
        "spelaion-session-source-folders-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let write = |relative: &str, content: &str| {
        let path = base.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    };
    let sqlite = |env: &str| {
        format!("schema_version = 1\nengine = \"sqlite\"\nenv = \"{env}\"\ndatabase = \"app.db\"\n")
    };
    write("user/connections/mine.toml", &sqlite("prod"));
    write("a/.spelaion/connections/orders.toml", &sqlite("prod"));
    write(
        "b/.spelaion/connection-types.toml",
        "schema_version = 1\n\n[types.prod]\nconfirm_execution = true\n",
    );
    let user = base.join("user");
    let definition = |id: &ConnectionId| {
        let a = load(Some(&base.join("a")), &user);
        let b = load(Some(&base.join("b")), &user);
        a.connection_definition_open(id, true, &[(&a, true), (&b, true)])
    };
    let mine = personal("mine");
    let orders = ConnectionId {
        source: Source::Workspace,
        path: "orders".into(),
    };
    let (opened_mine, opened_orders) = (definition(&mine).unwrap(), definition(&orders).unwrap());
    assert_eq!(
        source_session(&opened_mine, definition(&mine).as_ref()),
        SourceSession::Current
    );

    write(
        "b/.spelaion/connection-types.toml",
        "schema_version = 1\n\n[types.prod]\nconfirm_execution = true\nmanual_commit = true\n",
    );
    assert_eq!(
        source_session(&opened_mine, definition(&mine).as_ref()),
        SourceSession::Changed
    );
    assert_eq!(
        source_session(&opened_orders, definition(&orders).as_ref()),
        SourceSession::Current
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// SDB-527: a team change to the folder's `known_hosts` (a server's new key) stops a session of
/// a tunnelled connection from being made from one opened before: it is opened from the saved
/// configuration, which goes through ADR-022's review. A connection without a tunnel keeps
/// reusing its source's.
#[test]
fn a_changed_team_known_hosts_stops_reusing_a_tunnelled_connections_session() {
    let _turn = crate::serial::file_turn(module_path!());
    let base = std::env::temp_dir().join(format!(
        "spelaion-session-source-known-hosts-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let write = |relative: &str, content: &str| {
        let path = base.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    };
    write(
        "repo/.spelaion/tunnels/bastion.toml",
        "schema_version = 1\n\n[[hops]]\nhost = \"bastion.internal\"\nuser = \"ops\"\nauth = [\"agent\"]\n",
    );
    write(
        "repo/.spelaion/connections/orders.toml",
        "schema_version = 1\nengine = \"postgres\"\nhost = \"db.internal\"\ndatabase = \"orders\"\nuser = \"app\"\ntunnel = \"bastion\"\n",
    );
    write(
        "repo/.spelaion/connections/local.toml",
        "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"app.db\"\n",
    );
    write(
        "repo/.spelaion/known_hosts",
        "bastion.internal ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIC0Cx5aAdFPmIIPx6ZxdIYFKbARZbBbB5NV0QIO3Qdp2\n",
    );
    std::fs::create_dir_all(base.join("user")).unwrap();
    let definition = |path: &str| {
        let config = load(Some(&base.join("repo")), &base.join("user"));
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let id = ConnectionId {
            source: Source::Workspace,
            path: path.into(),
        };
        config.connection_definition(&id, true)
    };
    let (orders, local) = (definition("orders").unwrap(), definition("local").unwrap());
    assert_eq!(
        source_session(&orders, definition("orders").as_ref()),
        SourceSession::Current
    );

    write(
        "repo/.spelaion/known_hosts",
        "bastion.internal ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIA6rWI3G1sz07DnfFlrouTcysQlj2P+jpNSOEWD9OJ3X\n",
    );
    assert_eq!(
        source_session(&orders, definition("orders").as_ref()),
        SourceSession::Changed
    );
    assert_eq!(
        source_session(&local, definition("local").as_ref()),
        SourceSession::Current
    );
    let _ = std::fs::remove_dir_all(&base);
}
