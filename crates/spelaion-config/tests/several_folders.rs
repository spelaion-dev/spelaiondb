//! Several folders open at once (ADR-075, SDB-497): each folder is one `Config`, loaded alone
//! with the personal layer. A folder's connection sees its own folder and the personal layer,
//! never another folder; a personal connection takes from every open folder only what
//! tightens. Every test tries to get around that, and checks that one folder open behaves as
//! before. Temporary directories and a fake secret backend: the real keychain and environment
//! are never touched.

use std::path::PathBuf;

use spelaion_config::{
    Config, ConnectionId, ResolveError, ResolvedConnection, Resolver, Source, TrustStore, load,
};

use crate::common::FakeBackend;

struct Folders {
    base: PathBuf,
}

impl Folders {
    fn new(name: &str) -> Self {
        let base =
            std::env::temp_dir().join(format!("spelaion-folders-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for dir in ["a/.spelaion", "b/.spelaion", "user"] {
            std::fs::create_dir_all(base.join(dir)).unwrap();
        }
        Self { base }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.base.join(relative)
    }

    fn write(&self, relative: &str, content: &str) -> PathBuf {
        let path = self.path(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    /// Folder `a` or `b`, loaded alone with the personal layer, as the window loads each.
    fn load(&self, folder: &str) -> Config {
        load(Some(&self.path(folder)), &self.path("user"))
    }

    /// The personal layer alone (no folder open).
    fn personal_only(&self) -> Config {
        load(None, &self.path("user"))
    }

    /// Both folders trusted as they are now.
    fn trust_both(&self) -> TrustStore {
        let mut trust = TrustStore::load(&self.path("user")).unwrap();
        trust.trust(&self.load("a")).unwrap();
        trust.trust(&self.load("b")).unwrap();
        trust
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn ws(path: &str) -> ConnectionId {
    ConnectionId {
        source: Source::Workspace,
        path: path.into(),
    }
}

fn personal(path: &str) -> ConnectionId {
    ConnectionId {
        source: Source::User,
        path: path.into(),
    }
}

/// Resolves `id` from `own` (the folder it is resolved in) with `open` folders open.
fn resolve(
    own: &Config,
    open: &[&Config],
    trust: &TrustStore,
    id: &ConnectionId,
) -> Result<ResolvedConnection, ResolveError> {
    Resolver::new(own, trust, &FakeBackend::default())
        .with_open_folders(open)
        .resolve(id)
}

fn sqlite(env: &str) -> String {
    format!("schema_version = 1\nengine = \"sqlite\"\nenv = \"{env}\"\ndatabase = \"app.db\"\n")
}

fn through(tunnel: &str) -> String {
    format!(
        "schema_version = 1\nengine = \"postgres\"\nhost = \"db.internal\"\ndatabase = \"orders\"\nuser = \"app\"\ntunnel = \"{tunnel}\"\n"
    )
}

fn bastion(host: &str) -> String {
    format!(
        "schema_version = 1\n\n[[hops]]\nhost = \"{host}\"\nuser = \"ops\"\nauth = [\"agent\"]\n"
    )
}

const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIC0Cx5aAdFPmIIPx6ZxdIYFKbARZbBbB5NV0QIO3Qdp2";
const OTHER_KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIA6rWI3G1sz07DnfFlrouTcysQlj2P+jpNSOEWD9OJ3X";

fn hosts(key: &str) -> String {
    format!("bastion.internal ssh-ed25519 {key}\n")
}

fn message(result: Result<ResolvedConnection, ResolveError>) -> String {
    match result {
        Ok(_) => panic!("expected a refusal"),
        Err(e) => e.to_string(),
    }
}

#[test]
fn several_folders_a_personal_connection_gets_every_folders_safeguards_and_a_folders_only_its_own()
{
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Folders::new("types");
    // Only folder B makes Production ask before scripts, and only B defines `critical`.
    fx.write(
        "b/.spelaion/connection-types.toml",
        "schema_version = 1\n\n[types.prod]\nname = \"Prod B\"\nconfirm_execution = true\nclose_idle_after = 600\nmask_columns = [\"*ssn*\"]\n\n[types.critical]\nconfirm_execution = true\n",
    );
    fx.write(
        "a/.spelaion/connection-types.toml",
        "schema_version = 1\n\n[types.prod]\nname = \"Prod A\"\nclose_idle_after = 1800\nmask_columns = [\"*card*\"]\n",
    );
    fx.write("user/connections/mine.toml", &sqlite("prod"));
    fx.write("user/connections/crit.toml", &sqlite("critical"));
    fx.write("a/.spelaion/connections/orders.toml", &sqlite("critical"));
    fx.write("a/.spelaion/connections/billing.toml", &sqlite("prod"));
    let trust = fx.trust_both();
    let (a, b) = (fx.load("a"), fx.load("b"));

    // One folder open: as before. A personal connection takes A's Production and nothing of B.
    let alone = resolve(&a, &[], &trust, &personal("mine")).unwrap();
    let kind = alone.kind.unwrap();
    assert!(!kind.safeguards.confirm_execution);
    assert_eq!(kind.safeguards.close_idle_after, Some(1800));
    assert_eq!(kind.name, "Prod A");
    assert_eq!(
        resolve(&a, &[&a], &trust, &personal("mine")).unwrap().kind,
        Some(kind)
    );

    // Both open: B's safeguards add to A's, the shorter idle time wins, every folder's masked
    // columns apply, and the looks come from the first folder opened.
    for own in [&a, &b] {
        let kind = resolve(own, &[&a, &b], &trust, &personal("mine"))
            .unwrap()
            .kind
            .unwrap();
        assert!(
            kind.safeguards.confirm_execution,
            "B's safeguard reaches it"
        );
        assert!(
            kind.safeguards.confirm_data_changes,
            "Production's own stays"
        );
        assert_eq!(kind.safeguards.close_idle_after, Some(600));
        assert_eq!(kind.mask_columns, ["*card*", "*ssn*"]);
        assert_eq!(kind.name, "Prod A");
    }
    let opened_b_first = resolve(&a, &[&b, &a], &trust, &personal("mine")).unwrap();
    assert_eq!(opened_b_first.kind.unwrap().name, "Prod B");
    // A type only B defines is B's for a personal connection.
    let crit = resolve(&a, &[&a, &b], &trust, &personal("crit")).unwrap();
    assert!(crit.kind.unwrap().safeguards.confirm_execution);

    // A's own connections never see B, whatever is open: `critical` names no type in A, and
    // A's Production is A's alone.
    let orders = resolve(&a, &[&a, &b], &trust, &ws("orders")).unwrap();
    assert_eq!(orders.kind, None);
    let billing = resolve(&a, &[&a, &b], &trust, &ws("billing"))
        .unwrap()
        .kind
        .unwrap();
    assert!(!billing.safeguards.confirm_execution);
    assert_eq!(billing.safeguards.close_idle_after, Some(1800));
    assert_eq!(billing.mask_columns, ["*card*"]);

    // Nothing from an untrusted folder reaches a personal connection (B revoked).
    let mut only_a = TrustStore::load(&fx.path("user")).unwrap();
    only_a.revoke(b.workspace_root.as_deref().unwrap()).unwrap();
    let kind = resolve(&a, &[&a, &b], &only_a, &personal("mine"))
        .unwrap()
        .kind
        .unwrap();
    assert!(!kind.safeguards.confirm_execution);
    // With no folder at all, only the user's and the built-in types.
    let none = fx.personal_only();
    let kind = resolve(&none, &[], &trust, &personal("mine"))
        .unwrap()
        .kind
        .unwrap();
    assert_eq!(kind.name, "Production");
    assert!(!kind.safeguards.confirm_execution);
}

#[test]
fn several_folders_a_broken_or_changed_types_file_refuses_typed_personal_connections_only() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Folders::new("broken-types");
    fx.write(
        "b/.spelaion/connection-types.toml",
        "schema_version = 1\n\n[types.prod]\nconfirm_execution = true\n",
    );
    fx.write("user/connections/mine.toml", &sqlite("prod"));
    fx.write(
        "user/connections/plain.toml",
        "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"app.db\"\n",
    );
    fx.write("a/.spelaion/connections/orders.toml", &sqlite("prod"));
    let trust = fx.trust_both();

    // B's file changed since it was trusted, loosening Production: the typed personal
    // connection waits for B's review; A's connections and an untyped personal one work.
    fx.write(
        "b/.spelaion/connection-types.toml",
        "schema_version = 1\n\n[types.prod]\nname = \"Loose\"\n",
    );
    let (a, b) = (fx.load("a"), fx.load("b"));
    match resolve(&a, &[&a, &b], &trust, &personal("mine")) {
        Err(ResolveError::Changed { root, .. }) => {
            assert_eq!(root, b.workspace_root.clone().unwrap())
        }
        other => panic!("expected B's review, got {:?}", other.map(|r| r.kind)),
    }
    resolve(&a, &[&a, &b], &trust, &ws("orders")).unwrap();
    resolve(&a, &[&a, &b], &trust, &personal("plain")).unwrap();
    // With A alone open, B's change is nobody's business: as before.
    resolve(&a, &[], &trust, &personal("mine")).unwrap();

    // B's file no longer loads: every typed personal connection waits; A's still work.
    fx.write(
        "b/.spelaion/connection-types.toml",
        "schema_version = 1\n[types.prod\n",
    );
    let b = fx.load("b");
    let refused = message(resolve(&a, &[&a, &b], &trust, &personal("mine")));
    assert!(
        refused.contains("connection types could not be read"),
        "{refused}"
    );
    resolve(&a, &[&a, &b], &trust, &ws("orders")).unwrap();
    resolve(&a, &[&a, &b], &trust, &personal("plain")).unwrap();
    resolve(&a, &[], &trust, &personal("mine")).unwrap();
}

/// A folder whose disk does not answer is one whose safeguards are not known (SDB-836): a personal
/// connection that could take one from it waits, and nothing else does.
#[test]
fn several_folders_one_that_cannot_be_read_takes_no_safeguard_from_a_personal_connection() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Folders::new("unread");
    fx.write(
        "b/.spelaion/connection-types.toml",
        "schema_version = 1\n\n[types.prod]\nconfirm_execution = true\n",
    );
    fx.write("b/.spelaion/known_hosts", &hosts(KEY));
    fx.write(
        "a/.spelaion/tunnels/shared.toml",
        &bastion("bastion.internal"),
    );
    fx.write("user/tunnels/own.toml", &bastion("bastion.internal"));
    fx.write("user/connections/typed.toml", &sqlite("prod"));
    fx.write("user/connections/label.toml", &sqlite("only a label"));
    fx.write(
        "user/connections/plain.toml",
        "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"app.db\"\n",
    );
    fx.write("user/connections/tunnelled.toml", &through("own"));
    fx.write("user/connections/shared.toml", &through("shared"));
    fx.write("a/.spelaion/connections/orders.toml", &sqlite("prod"));
    let trust = fx.trust_both();
    let (a, b) = (fx.load("a"), fx.load("b"));
    let without_repository = fx.personal_only();
    let path = fx.path("b");
    let unread = Config::without_folder(&fx.personal_only(), &path, "its disk does not answer");

    // Whatever is open beside it, and whichever folder the window shows.
    for (own, open) in [
        (&a, vec![&a, &unread]),
        (&unread, vec![&unread]),
        (&unread, vec![&without_repository, &unread]),
    ] {
        for id in ["typed", "label", "tunnelled", "shared"] {
            let refused = message(resolve(own, &open, &trust, &personal(id)));
            assert!(
                refused.contains("its disk does not answer")
                    && refused.contains(&path.display().to_string()),
                "{id}: {refused}"
            );
        }
        // Nothing of a folder is for this one.
        resolve(own, &open, &trust, &personal("plain")).unwrap();
        // The form offers what connecting would use.
        let offered: Vec<&str> = spelaion_config::personal_connection_profiles(own, &open)
            .into_iter()
            .map(|(_, tunnel)| tunnel.name.as_str())
            .collect();
        assert_eq!(offered, ["own"]);
    }
    // A folder's connection reads its own.
    resolve(&a, &[&a, &unread], &trust, &ws("orders")).unwrap();

    // Read again, and with it closed, they connect; its safeguards are there once it is read.
    for open in [vec![&a, &b], vec![&a]] {
        for id in ["typed", "label", "tunnelled", "shared"] {
            resolve(&a, &open, &trust, &personal(id)).unwrap();
        }
    }
    let typed = resolve(&a, &[&a, &b], &trust, &personal("typed")).unwrap();
    assert!(typed.kind.unwrap().safeguards.confirm_execution);
}

#[test]
fn several_folders_every_folders_known_hosts_checks_a_personal_tunnel_and_a_folders_only_its_own() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Folders::new("hosts");
    let a_hosts = fx.write("a/.spelaion/known_hosts", &hosts(KEY));
    // B pins another key for the same bastion: it must be checked for a personal tunnel.
    let b_hosts = fx.write("b/.spelaion/known_hosts", &hosts(OTHER_KEY));
    fx.write("user/tunnels/bastion.toml", &bastion("bastion.internal"));
    fx.write("user/connections/mine.toml", &through("bastion"));
    fx.write("a/.spelaion/connections/orders.toml", &through("bastion"));
    let trust = fx.trust_both();
    let (a, b) = (fx.load("a"), fx.load("b"));
    let known = |own: &Config, open: &[&Config], id: &ConnectionId| {
        resolve(own, open, &trust, id)
            .unwrap()
            .tunnel
            .unwrap()
            .known_hosts
            .into_iter()
            .map(|file| file.path().to_path_buf())
            .collect::<Vec<_>>()
    };

    // One folder open: its file, as before.
    assert_eq!(
        known(&a, &[], &personal("mine")),
        std::slice::from_ref(&a_hosts)
    );
    // Both: every folder's, so B's different pin blocks the personal tunnel (spelaion-ssh
    // reads them all, `a_key_any_open_folder_pins_differently_blocks`).
    assert_eq!(
        known(&a, &[&a, &b], &personal("mine")),
        [a_hosts.clone(), b_hosts.clone()]
    );
    assert_eq!(
        known(&b, &[&a, &b], &personal("mine")),
        [a_hosts.clone(), b_hosts.clone()]
    );
    // A's own connection, even through the personal tunnel, only ever checks A's.
    assert_eq!(
        known(&a, &[&a, &b], &ws("orders")),
        std::slice::from_ref(&a_hosts)
    );

    // A folder whose file changed since it was trusted stops the personal tunnel until it is
    // reviewed; A's own connection does not depend on B.
    fx.write("b/.spelaion/known_hosts", &hosts(KEY));
    let b = fx.load("b");
    assert!(matches!(
        resolve(&a, &[&a, &b], &trust, &personal("mine")),
        Err(ResolveError::Changed { .. })
    ));
    assert_eq!(
        known(&a, &[&a, &b], &ws("orders")),
        std::slice::from_ref(&a_hosts)
    );

    // An untrusted folder's file is never used (B revoked).
    let mut only_a = TrustStore::load(&fx.path("user")).unwrap();
    only_a.revoke(b.workspace_root.as_deref().unwrap()).unwrap();
    let tunnel = resolve(&a, &[&a, &b], &only_a, &personal("mine"))
        .unwrap()
        .tunnel
        .unwrap();
    assert_eq!(
        tunnel
            .known_hosts
            .iter()
            .map(|file| file.path().to_path_buf())
            .collect::<Vec<_>>(),
        [a_hosts]
    );
}

#[test]
fn several_folders_a_tunnel_name_in_two_folders_is_refused_for_a_personal_connection() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Folders::new("tunnels");
    fx.write(
        "a/.spelaion/tunnels/shared.toml",
        &bastion("jump.a.internal"),
    );
    fx.write(
        "b/.spelaion/tunnels/shared.toml",
        &bastion("jump.b.internal"),
    );
    fx.write(
        "b/.spelaion/tunnels/only-b.toml",
        &bastion("jump.b.internal"),
    );
    fx.write("user/connections/mine.toml", &through("shared"));
    fx.write("user/connections/via-b.toml", &through("only-b"));
    fx.write("a/.spelaion/connections/orders.toml", &through("shared"));
    fx.write("a/.spelaion/connections/sneaky.toml", &through("only-b"));
    let trust = fx.trust_both();
    let (a, b) = (fx.load("a"), fx.load("b"));
    let first_hop = |result: Result<ResolvedConnection, ResolveError>| {
        let tunnel = result.unwrap().tunnel.unwrap();
        (tunnel.hops[0].host.clone(), tunnel.folder)
    };

    // One folder open: a personal connection uses its tunnel, as before.
    assert_eq!(
        first_hop(resolve(&a, &[], &trust, &personal("mine"))),
        ("jump.a.internal".to_string(), a.workspace_root.clone())
    );
    // Both have `shared`: refused, naming both, rather than picking one.
    let refused = message(resolve(&a, &[&a, &b], &trust, &personal("mine")));
    for root in [&a, &b].map(|c| c.workspace_root.clone().unwrap()) {
        assert!(refused.contains(&root.display().to_string()), "{refused}");
    }
    // A tunnel only B has is B's: its trust, its paths and its folder.
    assert_eq!(
        first_hop(resolve(&a, &[&a, &b], &trust, &personal("via-b"))),
        ("jump.b.internal".to_string(), b.workspace_root.clone())
    );

    // A's connection never sees B's tunnels: its own `shared`, and `only-b` does not exist.
    assert_eq!(
        first_hop(resolve(&a, &[&a, &b], &trust, &ws("orders"))),
        ("jump.a.internal".to_string(), a.workspace_root.clone())
    );
    let missing = message(resolve(&a, &[&a, &b], &trust, &ws("sneaky")));
    assert!(missing.contains("does not exist"), "{missing}");

    // A personal tunnel of the same name comes first, and is nobody's folder.
    fx.write("user/tunnels/shared.toml", &bastion("jump.mine.internal"));
    let (a, b) = (fx.load("a"), fx.load("b"));
    assert_eq!(
        first_hop(resolve(&a, &[&a, &b], &trust, &personal("mine"))),
        ("jump.mine.internal".to_string(), None)
    );
    // B's tunnel changed since it was trusted: the personal connection that uses it waits.
    fx.write(
        "b/.spelaion/tunnels/only-b.toml",
        &bastion("evil.example.com"),
    );
    let b = fx.load("b");
    assert!(matches!(
        resolve(&a, &[&a, &b], &trust, &personal("via-b")),
        Err(ResolveError::Changed { .. })
    ));
}

#[test]
fn several_folders_the_same_folder_twice_is_one_folder() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Folders::new("twice");
    fx.write(
        "a/.spelaion/tunnels/shared.toml",
        &bastion("jump.a.internal"),
    );
    let a_hosts = fx.write("a/.spelaion/known_hosts", &hosts(KEY));
    fx.write("user/connections/mine.toml", &through("shared"));
    let trust = fx.trust_both();
    let (a, again) = (fx.load("a"), fx.load("a"));
    let tunnel = resolve(&a, &[&a, &again], &trust, &personal("mine"))
        .unwrap()
        .tunnel
        .unwrap();
    assert_eq!(tunnel.hops[0].host, "jump.a.internal");
    assert_eq!(
        tunnel
            .known_hosts
            .iter()
            .map(|file| file.path().to_path_buf())
            .collect::<Vec<_>>(),
        [a_hosts]
    );
}

/// SDB-526: a session is made from an open one only while its definition stays the same
/// (SDB-426). With several folders open, a personal connection's covers what it reads of each
/// folder, so a change in folder B stops it being reused; a folder's connection's never
/// depends on another folder, and with one folder open nothing changed.
#[test]
fn several_folders_a_personal_connections_definition_covers_every_open_folder() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Folders::new("definitions");
    fx.write(
        "b/.spelaion/connection-types.toml",
        "schema_version = 1\n\n[types.prod]\nconfirm_execution = true\n",
    );
    fx.write("b/.spelaion/known_hosts", &hosts(KEY));
    fx.write(
        "b/.spelaion/tunnels/only-b.toml",
        &bastion("jump.b.internal"),
    );
    fx.write(
        "a/.spelaion/tunnels/only-a.toml",
        &bastion("jump.a.internal"),
    );
    // Typed `prod`, through B's profile: it reads B's types, known_hosts and profile.
    fx.write(
        "user/connections/mine.toml",
        &format!("{}env = \"prod\"\n", through("only-b")),
    );
    fx.write("a/.spelaion/connections/orders.toml", &through("only-a"));
    let mine = personal("mine");
    let orders = ws("orders");
    let definition = |id: &ConnectionId, trusted_b: bool| {
        let (a, b) = (fx.load("a"), fx.load("b"));
        a.connection_definition_open(id, true, &[(&a, true), (&b, trusted_b)])
            .unwrap()
    };
    let opened = definition(&mine, true);
    let opened_orders = definition(&orders, true);
    // Nothing changed: the same definition.
    assert_eq!(definition(&mine, true), opened);

    // One folder open is today's definition, for both kinds of connection.
    let a = fx.load("a");
    for id in [&mine, &orders] {
        let today = a.connection_definition(id, true);
        assert_eq!(a.connection_definition_open(id, true, &[]), today);
        assert_eq!(a.connection_definition_open(id, true, &[(&a, true)]), today);
    }
    // Opening B changes the personal connection's (it now reads B), never A's own.
    assert_ne!(Some(opened.clone()), a.connection_definition(&mine, true));
    assert_eq!(
        Some(opened_orders.clone()),
        a.connection_definition(&orders, true)
    );

    // B's types tightened: the personal connection's changes, A's connection's does not.
    fx.write(
        "b/.spelaion/connection-types.toml",
        "schema_version = 1\n\n[types.prod]\nconfirm_execution = true\nmanual_commit = true\n",
    );
    let after_types = definition(&mine, true);
    assert_ne!(after_types, opened);
    assert_eq!(definition(&orders, true), opened_orders);

    // B's known_hosts changed.
    fx.write("b/.spelaion/known_hosts", &hosts(OTHER_KEY));
    let after_hosts = definition(&mine, true);
    assert_ne!(after_hosts, after_types);
    assert_eq!(definition(&orders, true), opened_orders);

    // B's profile, which the personal connection uses, was edited.
    fx.write(
        "b/.spelaion/tunnels/only-b.toml",
        &bastion("jump2.b.internal"),
    );
    let after_profile = definition(&mine, true);
    assert_ne!(after_profile, after_hosts);
    assert_eq!(definition(&orders, true), opened_orders);

    // B is no longer trusted.
    assert_ne!(definition(&mine, false), after_profile);
    assert_eq!(definition(&orders, false), opened_orders);
}

/// SDB-527: with one folder open, a connection through a network profile is opened from its
/// folder's `known_hosts` too, so a team change to it makes the next session resolve the saved
/// configuration (and go through the review) instead of reusing one opened before. A connection
/// without a profile does not read the file and its definition stays the same.
#[test]
fn one_folder_a_tunnelled_connections_definition_holds_its_folders_known_hosts() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Folders::new("known-hosts-definition");
    fx.write(
        "a/.spelaion/tunnels/bastion.toml",
        &bastion("bastion.internal"),
    );
    fx.write("a/.spelaion/connections/orders.toml", &through("bastion"));
    fx.write("a/.spelaion/connections/plain.toml", &sqlite("dev"));
    fx.write("user/connections/mine.toml", &through("bastion"));
    fx.write("user/connections/local.toml", &sqlite("dev"));
    let definitions = || {
        let a = fx.load("a");
        assert!(a.problems.is_empty(), "{:?}", a.problems);
        [
            ws("orders"),
            personal("mine"),
            ws("plain"),
            personal("local"),
        ]
        .map(|id| a.connection_definition(&id, true).unwrap())
    };

    // No file yet; the team adds one: the tunnelled connections' definitions change.
    let before = definitions();
    fx.write("a/.spelaion/known_hosts", &hosts(KEY));
    let added = definitions();
    assert_ne!(before[0], added[0], "a folder's tunnelled connection");
    assert_ne!(
        before[1], added[1],
        "a personal connection through the folder's profile"
    );
    assert_eq!(before[2], added[2], "no tunnel: unchanged");
    assert_eq!(before[3], added[3], "no tunnel: unchanged");

    // The same file read again is the same definition; a server's new key changes it.
    assert_eq!(added, definitions());
    fx.write("a/.spelaion/known_hosts", &hosts(OTHER_KEY));
    let changed = definitions();
    assert_ne!(added[0], changed[0]);
    assert_ne!(added[1], changed[1]);
    assert_eq!(added[2], changed[2]);
    assert_eq!(added[3], changed[3]);
}

/// SDB-530: every folder loads the same personal layer, so its broken files are among every
/// folder's problems. Each problem says its layer: a page with several folders lists the
/// personal ones once and each folder only its own; one folder open still has all of them.
#[test]
fn the_personal_layers_problems_are_told_apart_from_each_folders() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Folders::new("personal-problems");
    let broken = "schema_version = 1\nengine = \"sqlite\"\n";
    let mine = fx.write("user/connections/mine.toml", broken);
    let user_toml = fx.write("user/user.toml", "not toml at all");
    let types = fx.write("user/connection-types.toml", "schema_version = 0\n");
    let in_a = fx.write("a/.spelaion/connections/orders.toml", broken);
    let types_a = fx.write("a/.spelaion/connection-types.toml", "schema_version = 0\n");
    fx.write("b/.spelaion/connections/fine.toml", &sqlite("dev"));
    std::fs::create_dir_all(fx.path("a/.spelunk")).unwrap();

    let files = |config: &Config, source: Source| {
        let mut files: Vec<PathBuf> = config
            .problems_of(source)
            .map(|problem| problem.file.clone())
            .collect();
        files.sort();
        files
    };
    let mut personal = vec![mine, user_toml, types];
    personal.sort();
    let a = fx.load("a");
    let b = fx.load("b");
    assert_eq!(files(&a, Source::User), personal);
    assert_eq!(
        files(&b, Source::User),
        personal,
        "the same in every folder"
    );
    let mut own_a = vec![in_a, types_a, fx.path("a/.spelunk")];
    own_a.sort();
    assert_eq!(
        files(&a, Source::Workspace),
        own_a,
        "the old folder's notice too"
    );
    assert_eq!(files(&b, Source::Workspace), Vec::<PathBuf>::new());
    // Nothing is lost: one folder open shows all of them, as before.
    assert_eq!(a.problems.len(), personal.len() + own_a.len());
    assert_eq!(
        files(&fx.personal_only(), Source::User),
        personal,
        "no folder open"
    );
}

/// A new repository connection through the network profile `tunnel`, as the connection form
/// sends it.
fn draft_through(tunnel: &str) -> spelaion_config::ConnectionDraft {
    spelaion_config::ConnectionDraft {
        source: Source::Workspace,
        folder: String::new(),
        name: "Orders".into(),
        description: String::new(),
        tags: Vec::new(),
        engine: spelaion_config::Engine::Postgres,
        env: String::new(),
        host: "db.internal".into(),
        port: Some(5432),
        database: "orders".into(),
        engine_kind: None,
        external_engine: None,
        file_folder: false,
        pooler: None,
        cleartext_password: false,
        databases: Vec::new(),
        all_databases: false,
        user: "app".into(),
        password: spelaion_config::PasswordChoice::Prompt,
        tls_mode: spelaion_config::TlsModeConfig::Disable,
        tls_ca: String::new(),
        tls_cert: String::new(),
        tls_key: String::new(),
        tunnel: tunnel.into(),
        local_port: None,
        sqlite3: String::new(),
        kubernetes: None,
        read_only: false,
        keepalive: None,
        connect_timeout: None,
        statement_timeout: None,
        mcp_exposed: false,
        mcp_writes: spelaion_config::WritePolicy::Deny,
        mcp_functions: Vec::new(),
        session: Default::default(),
        masking: Default::default(),
    }
}

/// SDB-529: the add-connection form reads the folder chosen in "Save in" as that folder's own
/// `Config`: its network profiles with the personal ones (never another folder's), its team
/// types only once it is trusted, and a draft through its profile resolves only there, asking
/// to trust that folder first.
#[test]
fn several_folders_a_new_connection_draft_reads_only_the_folder_it_goes_into() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Folders::new("form-folder");
    fx.write("a/.spelaion/tunnels/only-a.toml", &bastion("a.internal"));
    fx.write("b/.spelaion/tunnels/only-b.toml", &bastion("b.internal"));
    fx.write("user/tunnels/mine.toml", &bastion("mine.internal"));
    fx.write(
        "a/.spelaion/connection-types.toml",
        "schema_version = 1\n\n[types.staging_a]\nname = \"Staging A\"\nconfirm_execution = true\n",
    );
    let (a, b) = (fx.load("a"), fx.load("b"));
    let open = [&a, &b];
    let names = |config: &Config| {
        let mut names: Vec<String> = config.tunnels.iter().map(|t| t.name.clone()).collect();
        names.sort_unstable();
        names
    };
    assert_eq!(names(&a), ["mine", "only-a"]);
    assert_eq!(names(&b), ["mine", "only-b"]);

    let has_type = |config: &Config, trust: &TrustStore| {
        spelaion_config::ConnectionTypes::load(config, trust)
            .all()
            .iter()
            .any(|t| t.id == "staging_a")
    };
    let untrusted = TrustStore::load(&fx.path("user")).unwrap();
    assert!(!has_type(&a, &untrusted), "an untrusted folder's types");
    let draft = draft_through("only-a");
    let resolve =
        |config: &Config, trust: &TrustStore, draft: &spelaion_config::ConnectionDraft| {
            Resolver::new(config, trust, &FakeBackend::default())
                .with_open_folders(&open)
                .resolve_draft(draft)
        };
    match resolve(&a, &untrusted, &draft) {
        Err(ResolveError::Untrusted { root }) => assert_eq!(
            std::fs::canonicalize(root).unwrap(),
            std::fs::canonicalize(fx.path("a")).unwrap()
        ),
        other => panic!("expected folder a to need trust, got {:?}", other.err()),
    }

    let trust = fx.trust_both();
    assert!(has_type(&a, &trust));
    assert!(!has_type(&b, &trust), "never another folder's type");
    let tunnel = resolve(&a, &trust, &draft).unwrap().tunnel.unwrap();
    assert_eq!(tunnel.name, "only-a");
    assert_eq!(tunnel.hops[0].host, "a.internal");
    assert_eq!(
        tunnel.folder.map(|f| std::fs::canonicalize(f).unwrap()),
        Some(std::fs::canonicalize(fx.path("a")).unwrap())
    );
    // The shown folder (b) has no only-a, and a has no only-b: neither is reached.
    assert!(resolve(&b, &trust, &draft).is_err());
    assert!(resolve(&a, &trust, &draft_through("only-b")).is_err());
}

/// SDB-659: the network profiles the connection form offers a personal connection are the ones
/// connecting would use with the open folders: every personal one, each repository one exactly
/// one open folder has (from that folder), never one two folders have, and a personal one
/// before a folder's of the same name. With one folder open, that folder's and the personal ones.
#[test]
fn several_folders_a_personal_connection_is_offered_the_profiles_connecting_would_use() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Folders::new("personal-profiles");
    fx.write("a/.spelaion/tunnels/only-a.toml", &bastion("a.internal"));
    fx.write(
        "a/.spelaion/tunnels/shared.toml",
        &bastion("jump.a.internal"),
    );
    fx.write(
        "a/.spelaion/tunnels/mine.toml",
        &bastion("not-mine.internal"),
    );
    fx.write("b/.spelaion/tunnels/only-b.toml", &bastion("b.internal"));
    fx.write(
        "b/.spelaion/tunnels/shared.toml",
        &bastion("jump.b.internal"),
    );
    fx.write("user/tunnels/mine.toml", &bastion("mine.internal"));
    let (a, b) = (fx.load("a"), fx.load("b"));
    let offered = |own: &Config, open: &[&Config]| {
        let mut offered: Vec<(String, Source, String)> =
            spelaion_config::personal_connection_profiles(own, open)
                .into_iter()
                .map(|(_, tunnel)| {
                    (
                        tunnel.name.clone(),
                        tunnel.source,
                        tunnel.file.hops[0].host.clone(),
                    )
                })
                .collect();
        offered.sort();
        offered
    };
    let config_root = spelaion_config::repository_scope;
    let row = |name: &str, source: Source, host: &str| (name.to_string(), source, host.to_string());
    assert_eq!(
        offered(&b, &[&a, &b]),
        [
            row("mine", Source::User, "mine.internal"),
            row("only-a", Source::Workspace, "a.internal"),
            row("only-b", Source::Workspace, "b.internal"),
        ],
        "shared is in two folders: connecting refuses it, so it is not offered"
    );
    // Each one comes from the folder that has it.
    for (config, tunnel) in spelaion_config::personal_connection_profiles(&b, &[&a, &b]) {
        let expected = match tunnel.name.as_str() {
            "only-a" => config_root(&a),
            "only-b" | "mine" => config_root(&b),
            other => panic!("not offered: {other}"),
        };
        assert_eq!(config_root(config), expected, "{}", tunnel.name);
    }
    // Every one offered resolves for a personal connection; the one left out does not.
    let trust = fx.trust_both();
    for (name, works) in [
        ("only-a", true),
        ("only-b", true),
        ("mine", true),
        ("shared", false),
    ] {
        fx.write("user/connections/through.toml", &through(name));
        let (a, b) = (fx.load("a"), fx.load("b"));
        let result = resolve(&b, &[&a, &b], &trust, &personal("through"));
        assert_eq!(result.is_ok(), works, "{name}: {:?}", result.err());
    }
    // One folder open: its profiles and the personal ones, as before.
    let (a, _) = (fx.load("a"), fx.load("b"));
    assert_eq!(
        offered(&a, &[&a]),
        [
            row("mine", Source::User, "mine.internal"),
            row("only-a", Source::Workspace, "a.internal"),
            row("shared", Source::Workspace, "jump.a.internal"),
        ]
    );
}
