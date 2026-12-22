//! The program a network profile runs before its route opens (`[before]`, ADR-076): what a file
//! may say, what a connection gets from it, and trust, which the tests below try to get around
//! as a repository could. Nothing here starts it: `spelaion-core`'s `tests/before.rs` does.

use crate::common;

use common::{FakeBackend, Fixture};
use spelaion_config::{
    BeforeDraft, BeforeProgram, ConnectionId, ResolveError, ResolvedConnection, Resolver, Source,
    TrustStore, TunnelDraft, TunnelDraftOptions, TunnelPasswords, add_tunnel, update_tunnel,
};

const PROFILE: &str = "schema_version = 1\n\n[before]\nprogram = \"tailscale\"\nargs = [\"up\", \"--operator=${user.me}\"]\ntimeout = 60\n";
const DIRECT: &str = "schema_version = 1\nengine = \"postgres\"\nhost = \"db.internal\"\ndatabase = \"app\"\nuser = \"app\"\ntunnel = \"vpn\"\n";

fn id(source: Source, path: &str) -> ConnectionId {
    ConnectionId {
        source,
        path: path.into(),
    }
}

fn resolve(
    fx: &Fixture,
    trust: &TrustStore,
    id: &ConnectionId,
) -> Result<ResolvedConnection, ResolveError> {
    let config = fx.config();
    assert!(config.problems.is_empty(), "{:?}", config.problems);
    Resolver::new(&config, trust, &FakeBackend::default()).resolve(id)
}

fn message<T>(result: Result<T, ResolveError>) -> String {
    match result {
        Ok(_) => panic!("it resolved"),
        Err(e) => e.to_string(),
    }
}

/// A repository whose connection uses the profile, and a personal one that does too.
fn repository(name: &str, profile: &str) -> Fixture {
    let fx = Fixture::new(name);
    fx.write(
        "user/user.toml",
        "schema_version = 1\n[vars]\nme = \"ana\"\n",
    );
    fx.write("repo/.spelaion/tunnels/vpn.toml", profile);
    fx.write("repo/.spelaion/connections/db.toml", DIRECT);
    fx.write("user/connections/mine.toml", DIRECT);
    fx
}

#[test]
fn a_profile_with_only_a_program_prepares_a_direct_route() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = repository("before-alone", PROFILE);
    let db = resolve(&fx, &fx.trusted(), &id(Source::Workspace, "db")).unwrap();
    assert!(db.tunnel.is_none() && db.kubernetes.is_none());
    assert_eq!(db.params.host, "db.internal");
    let before = db.before.expect("what runs first");
    assert_eq!(before.program, BeforeProgram::OnPath("tailscale".into()));
    assert_eq!(before.args, ["up", "--operator=ana"]);
    assert_eq!(before.timeout.as_secs(), 60);
    assert_eq!(before.folder, Some(fx.repo()));

    // Nothing that needs a tunnel goes through it.
    for (file, why) in [
        (format!("{DIRECT}local_port = 5433\n"), "local_port"),
        (
            "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"/srv/app.db\"\ntunnel = \"vpn\"\n".into(),
            "SQLite file on a server",
        ),
        (DIRECT.replace("host = \"db.internal\"\n", ""), "missing: host"),
    ] {
        fx.write("repo/.spelaion/connections/db.toml", &file);
        let error = message(resolve(&fx, &fx.trusted(), &id(Source::Workspace, "db")));
        assert!(error.contains(why), "{why}: {error}");
        assert!(!error.contains("last hop"), "{error}");
    }
}

#[test]
fn it_goes_with_every_route() {
    let _turn = crate::serial::file_turn(module_path!());
    for (route, kube) in [
        ("[[hops]]\nhost = \"bastion\"\nuser = \"ops\"\n", false),
        (
            "[proxy]\ntype = \"http\"\nhost = \"proxy\"\nport = 3128\n",
            false,
        ),
        ("[ssm]\ntarget = \"i-0123456789abcdef0\"\n", false),
        ("[kubernetes]\nresource = \"svc/db\"\n", true),
    ] {
        let fx = repository("before-routes", &format!("{PROFILE}\n{route}"));
        let db = resolve(&fx, &fx.trusted(), &id(Source::Workspace, "db")).unwrap();
        assert!(db.before.is_some(), "{route}");
        assert_eq!(
            (db.tunnel.is_some(), db.kubernetes.is_some()),
            (!kube, kube),
            "{route}"
        );
    }
}

#[test]
fn a_file_that_says_anything_else_does_not_load() {
    let _turn = crate::serial::file_turn(module_path!());
    for (before, why) in [
        ("program = \"\"", "empty"),
        ("args = [\"up\"]", "program"),
        ("program = \"./vpn.sh\"", "relative"),
        ("program = \"scripts/vpn.sh\"", "relative"),
        ("program = \"vpn\"\nargs = \"up --all\"", "sequence"),
        (
            "program = \"vpn\"\nargs = [\"${env:AWS_SECRET_ACCESS_KEY}\"]",
            "${user.",
        ),
        ("program = \"${env:SHELL}\"", "${user."),
        ("program = \"vpn\"\nargs = [\"a\\nb\"]", "hidden"),
        ("program = \"vpn\"\ntimeout = 0", "timeout"),
        ("program = \"vpn\"\ntimeout = 601", "timeout"),
        ("program = \"vpn\"\nwait = false", "wait"),
    ] {
        let fx = Fixture::new("before-refused");
        // With Kubernetes too, whose profiles are checked apart.
        for route in ["", "\n[kubernetes]\nresource = \"svc/db\"\n"] {
            fx.write(
                "repo/.spelaion/tunnels/vpn.toml",
                &format!("schema_version = 1\n\n[before]\n{before}\n{route}"),
            );
            let problems = fx.config().problems;
            assert_eq!(problems.len(), 1, "{before}: {problems:?}");
            assert!(
                problems[0].message.contains(why),
                "{before}: {}",
                problems[0].message
            );
        }
    }
    // A connection file has no place for a program.
    let fx = Fixture::new("before-connection");
    fx.write(
        "repo/.spelaion/connections/db.toml",
        &format!("{DIRECT}\n[before]\nprogram = \"vpn\"\n"),
    );
    assert_eq!(fx.config().problems.len(), 1);
}

/// Added, or changed in any part, by a pull: reviewed before it resolves, for the repository's
/// connections and for a personal one that uses the profile.
#[test]
fn a_pull_cannot_add_or_change_it_without_a_review() {
    let _turn = crate::serial::file_turn(module_path!());
    let hop = "\n[[hops]]\nhost = \"bastion\"\nuser = \"ops\"\n";
    let without = format!("schema_version = 1\n{hop}");
    let fx = repository("before-trust", &without);
    let both = [id(Source::Workspace, "db"), id(Source::User, "mine")];
    let trust = fx.trusted();
    for id in &both {
        assert!(resolve(&fx, &trust, id).unwrap().before.is_none());
    }
    let pinned = format!("{PROFILE}{hop}");
    fx.write("repo/.spelaion/tunnels/vpn.toml", &pinned);
    for id in &both {
        assert!(matches!(
            resolve(&fx, &trust, id),
            Err(ResolveError::Changed { .. })
        ));
    }
    let trust = fx.trusted();
    for id in &both {
        assert!(resolve(&fx, &trust, id).unwrap().before.is_some());
    }
    for (field, from, to) in [
        ("before.program", "\"tailscale\"", "\"curl\""),
        ("before.args", "\"up\"", "\"down\""),
        ("before.args", "\"up\", ", ""),
        ("before.timeout", "60", "600"),
    ] {
        fx.write("repo/.spelaion/tunnels/vpn.toml", &pinned.replace(from, to));
        for id in &both {
            match resolve(&fx, &trust, id) {
                Err(ResolveError::Changed { change, .. }) => assert!(
                    change.fields.iter().any(|f| f.field.starts_with(field)),
                    "{field}: {change:?}"
                ),
                other => panic!("{field}: {other:?}"),
            }
        }
        // Its editor's test is no way around it: the form was filled from the changed file.
        let config = fx.config();
        let draft = TunnelDraft::from_entry(config.tunnel_for(Source::Workspace, "vpn").unwrap());
        assert!(
            matches!(
                Resolver::new(&config, &trust, &FakeBackend::default())
                    .resolve_tunnel_draft(&draft),
                Err(ResolveError::Changed { .. })
            ),
            "{field}"
        );
    }
}

/// Its content would not be pinned: a pull could change what runs without changing the profile.
#[test]
fn a_repositorys_program_is_never_one_of_its_files() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = repository("before-inside", PROFILE);
    let script = fx.write("repo/tools/vpn", "");
    let other = fx.repo().join("docs/../tools/vpn");
    fx.write("repo/docs/readme", "");
    let write = |program: &str, layer: &str| {
        fx.write(
            &format!("{layer}/tunnels/vpn.toml"),
            &format!("schema_version = 1\n\n[before]\nprogram = '{program}'\n"),
        );
    };
    for program in [script.display().to_string(), other.display().to_string()] {
        write(&program, "repo/.spelaion");
        let error = message(resolve(&fx, &fx.trusted(), &id(Source::Workspace, "db")));
        assert!(
            error.contains("inside the repository"),
            "{program}: {error}"
        );
    }
    // Nor through a variable, whatever the user set it to.
    fx.write(
        "user/user.toml",
        &format!(
            "schema_version = 1\n[vars]\ntool = '{}'\n",
            script.display()
        ),
    );
    write("${user.tool}", "repo/.spelaion");
    let error = message(resolve(&fx, &fx.trusted(), &id(Source::Workspace, "db")));
    assert!(error.contains("inside the repository"), "{error}");
    // Nor a link outside it that leads there.
    #[cfg(unix)]
    {
        let link = fx.user().join("vpn-link");
        std::os::unix::fs::symlink(&script, &link).unwrap();
        write(&link.display().to_string(), "repo/.spelaion");
        let error = message(resolve(&fx, &fx.trusted(), &id(Source::Workspace, "db")));
        assert!(error.contains("inside the repository"), "{error}");
    }
    // The user's own profile names what they want.
    write(&script.display().to_string(), "user");
    fx.write("user/connections/mine.toml", DIRECT);
    std::fs::remove_file(fx.repo().join(".spelaion/tunnels/vpn.toml")).unwrap();
    let mine = resolve(&fx, &fx.trusted(), &id(Source::User, "mine")).unwrap();
    assert_eq!(mine.before.unwrap().program, BeforeProgram::File(script));
}

#[test]
fn the_form_writes_it_and_an_edit_keeps_the_rest_of_the_file() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("before-form");
    let backend = FakeBackend::default();
    let mut draft = TunnelDraft {
        source: Source::User,
        name: "Corp VPN".into(),
        hops: Vec::new(),
        options: TunnelDraftOptions::default(),
        proxy: None,
        ssm: None,
        kubernetes: None,
        before: Some(BeforeDraft {
            program: " tailscale ".into(),
            args: vec!["up".into(), "--name=a b".into()],
            timeout: Some(30),
        }),
    };
    let none = TunnelPasswords::default();
    add_tunnel(&fx.config(), &draft, &none, &backend).unwrap();
    let path = fx.user().join("tunnels/corp-vpn.toml");
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(
        written.contains("[before]\nprogram = \"tailscale\"\n"),
        "{written}"
    );
    assert!(
        !written.contains("timeout"),
        "the default is left out: {written}"
    );

    std::fs::write(
        &path,
        written.replace("program =", "# the team's network\nprogram ="),
    )
    .unwrap();
    draft.before = Some(BeforeDraft {
        program: "tailscale".into(),
        args: Vec::new(),
        timeout: Some(90),
    });
    let config = fx.config();
    let saved = update_tunnel(&config, Source::User, "corp-vpn", &draft, &none, &backend).unwrap();
    let before = saved.before.unwrap();
    assert_eq!((before.args.len(), before.timeout), (0, Some(90)));
    let edited = std::fs::read_to_string(&path).unwrap();
    assert!(edited.contains("# the team's network"), "{edited}");
    assert!(!edited.contains("args"), "{edited}");
    let config = fx.config();
    let entry = config.tunnel_for(Source::User, "corp-vpn").unwrap();
    assert_eq!(TunnelDraft::from_entry(entry).before, draft.before);

    // Taken off, the profile must still open something.
    draft.before = None;
    assert!(update_tunnel(&config, Source::User, "corp-vpn", &draft, &none, &backend).is_err());
}
