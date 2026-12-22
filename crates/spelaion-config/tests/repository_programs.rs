//! What a repository's files can start, listed before the user trusts it (ADR-022, ADR-076
//! point 7; SDB-507): every kind of key that runs or names a program, read as written, and
//! nothing resolved, read or run to build the list.

use spelaion_config::{ProgramKind, RepositoryProgram, repository_programs};

use crate::common::{FakeBackend, Fixture};

fn item(file: &str, key: &str, kind: ProgramKind, text: Option<&str>) -> RepositoryProgram {
    RepositoryProgram {
        file: file.into(),
        key: key.into(),
        kind,
        text: text.map(str::to_string),
    }
}

/// A repository holding each kind of item.
fn every_kind(fx: &Fixture) {
    let pg = "schema_version = 1\nengine = \"postgres\"\nhost = \"db\"\nport = 5432\ndatabase = \"app\"\nuser = \"app\"\n";
    fx.write(
        "repo/.spelaion/connections/cmd.toml",
        &format!("{pg}password = {{ secret = \"cmd:pass show ${{env:HOME}}/db\" }}\n"),
    );
    fx.write(
        "repo/.spelaion/connections/team/op.toml",
        &format!("{pg}password = {{ secret = \"op://Infra/db/password\" }}\n"),
    );
    // A keychain, environment or prompt secret runs nothing.
    fx.write(
        "repo/.spelaion/connections/keychain.toml",
        &format!("{pg}password = {{ secret = \"env:DB_PASSWORD\" }}\n"),
    );
    fx.write(
        "repo/.spelaion/connections/k8s.toml",
        "schema_version = 1\nengine = \"postgres\"\nport = 5432\ndatabase = \"app\"\nuser = \"app\"\n\
         [kubernetes]\nresource = \"svc/db\"\nkubectl = \"${user.kubectl}\"\nkubeconfig = \"/nowhere/kubeconfig\"\n",
    );
    fx.write(
        "repo/.spelaion/connections/k8s-default.toml",
        "schema_version = 1\nengine = \"postgres\"\nport = 5432\ndatabase = \"app\"\nuser = \"app\"\n\
         [kubernetes]\nresource = \"svc/db\"\n",
    );
    // Through the repository's Kubernetes profile: the profile lists its `kubectl`.
    fx.write(
        "repo/.spelaion/connections/via-cluster.toml",
        "schema_version = 1\nengine = \"postgres\"\nport = 5432\ndatabase = \"app\"\nuser = \"app\"\n\
         tunnel = \"cluster\"\n[kubernetes]\nresource = \"svc/db\"\n",
    );
    fx.write(
        "repo/.spelaion/connections/remote.toml",
        "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"data/app.db\"\ntunnel = \"jump\"\n\
         sqlite3 = \"/opt/sqlite/bin/sqlite3\"\n",
    );
    fx.write(
        "repo/.spelaion/connections/remote-default.toml",
        "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"data/app.db\"\ntunnel = \"jump\"\n",
    );
    fx.write(
        "repo/.spelaion/connections/local.toml",
        "schema_version = 1\nengine = \"sqlserver\"\nengine_kind = \"localdb\"\n\
         host = '(localdb)\\MSSQLLocalDB'\ndatabase = \"app\"\n",
    );
    fx.write(
        "repo/.spelaion/connections/shop.toml",
        "schema_version = 1\nengine = \"h2\"\ndatabase = \"data/shop.mv.db\"\n",
    );
    fx.write(
        "repo/.spelaion/connections/theirs.toml",
        "schema_version = 1\nengine = \"external\"\nexternal_engine = \"acme-testdb\"\nhost = \"db\"\nport = 7000\n",
    );
    fx.write(
        "repo/.spelaion/tunnels/jump.toml",
        "schema_version = 1\n\n[[hops]]\nhost = \"jump.example.com\"\nuser = \"deploy\"\n\
         command = \"nc\\u202e %h %p\"\n\n[[hops]]\nhost = \"db.internal\"\nuser = \"deploy\"\n\
         auth = [\"password\"]\npassword = { secret = \"cmd:vault read secret/hop\" }\n",
    );
    fx.write(
        "repo/.spelaion/tunnels/proxied.toml",
        "schema_version = 1\n\n[proxy]\ntype = \"socks5\"\nhost = \"proxy\"\nport = 1080\nuser = \"me\"\n\
         password = { secret = \"op://Infra/proxy/password\" }\n",
    );
    fx.write(
        "repo/.spelaion/tunnels/ssm.toml",
        "schema_version = 1\n\n[ssm]\ntarget = \"i-0123456789abcdef0\"\naws = \"C:/Tools/aws.exe\"\n",
    );
    fx.write(
        "repo/.spelaion/tunnels/vpn.toml",
        "schema_version = 1\n\n[before]\nprogram = \"tailscale\"\nargs = [\"up\", \"--operator=${user.me}\"]\n",
    );
    fx.write(
        "repo/.spelaion/tunnels/ssm-default.toml",
        "schema_version = 1\n\n[ssm]\ntarget = \"i-0123456789abcdef0\"\n",
    );
    fx.write(
        "repo/.spelaion/tunnels/cluster.toml",
        "schema_version = 1\n\n[kubernetes]\nnamespace = \"data\"\nkubeconfig = \"~/.kube/team\"\n",
    );
}

#[test]
fn repository_programs_lists_each_kind_as_written_and_runs_nothing() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("programs-every-kind");
    every_kind(&fx);
    let backend = FakeBackend::default();
    let config = fx.config();
    assert!(
        config.problems.iter().all(|p| !p.blocks()),
        "{:?}",
        config.problems
    );
    let listed = repository_programs(&config).expect("a repository is open");
    use ProgramKind::*;
    let c = |name: &str| format!(".spelaion/connections/{name}.toml");
    let t = |name: &str| format!(".spelaion/tunnels/{name}.toml");
    let expected = vec![
        item(
            &c("cmd"),
            "password.secret",
            SecretCommand,
            Some("cmd:pass show ${env:HOME}/db"),
        ),
        item(
            &c("k8s"),
            "kubernetes.kubectl",
            Kubectl,
            Some("${user.kubectl}"),
        ),
        item(
            &c("k8s"),
            "kubernetes.kubeconfig",
            Kubeconfig,
            Some("/nowhere/kubeconfig"),
        ),
        item(&c("k8s-default"), "kubernetes.kubectl", Kubectl, None),
        item(
            &c("local"),
            "host",
            LocalDb,
            Some("(localdb)\\MSSQLLocalDB"),
        ),
        item(
            &c("remote"),
            "sqlite3",
            RemoteSqlite3,
            Some("/opt/sqlite/bin/sqlite3"),
        ),
        item(&c("remote-default"), "sqlite3", RemoteSqlite3, None),
        item(&c("shop"), "engine", Java, Some("h2")),
        item(
            &c("team/op"),
            "password.secret",
            OnePassword,
            Some("op://Infra/db/password"),
        ),
        item(
            &c("theirs"),
            "external_engine",
            ExternalPlugin,
            Some("acme-testdb"),
        ),
        item(&t("cluster"), "kubernetes.kubectl", Kubectl, None),
        item(
            &t("cluster"),
            "kubernetes.kubeconfig",
            Kubeconfig,
            Some("~/.kube/team"),
        ),
        // The direction mark is shown as its escape, never raw.
        item(
            &t("jump"),
            "hops.0.command",
            HopCommand,
            Some("nc\\u{202e} %h %p"),
        ),
        item(
            &t("jump"),
            "hops.1.password.secret",
            SecretCommand,
            Some("cmd:vault read secret/hop"),
        ),
        item(
            &t("proxied"),
            "proxy.password.secret",
            OnePassword,
            Some("op://Infra/proxy/password"),
        ),
        item(&t("ssm"), "ssm.aws", AwsCli, Some("C:/Tools/aws.exe")),
        item(&t("ssm-default"), "ssm.aws", AwsCli, None),
        item(
            &t("vpn"),
            "before.program",
            BeforeRoute,
            Some("tailscale up --operator=${user.me}"),
        ),
    ];
    let mut got = listed.programs.clone();
    got.sort_by(|a, b| (&a.file, &a.key).cmp(&(&b.file, &b.key)));
    let mut want = expected;
    want.sort_by(|a, b| (&a.file, &a.key).cmp(&(&b.file, &b.key)));
    assert_eq!(got, want);
    assert!(listed.unread.is_empty(), "{:?}", listed.unread);
    assert!(!listed.starts_nothing());
    // The list takes no secret backend at all, so it can run and read nothing: the backend the
    // resolver would use stays untouched, and every `${…}` above is shown as written.
    assert!(backend.runs.lock().unwrap().is_empty());
    assert!(backend.reads.lock().unwrap().is_empty());
}

#[test]
fn repository_programs_a_repository_that_starts_nothing_says_so() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("programs-none");
    fx.write(
        "repo/.spelaion/connections/plain.toml",
        "schema_version = 1\nengine = \"postgres\"\nhost = \"db\"\nport = 5432\ndatabase = \"app\"\n\
         user = \"app\"\npassword = { secret = \"keychain\" }\ntunnel = \"jump\"\n",
    );
    fx.write(
        "repo/.spelaion/connections/file.toml",
        "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"data/app.db\"\n",
    );
    fx.write(
        "repo/.spelaion/tunnels/jump.toml",
        "schema_version = 1\n\n[[hops]]\nhost = \"jump.example.com\"\nuser = \"deploy\"\n",
    );
    // A personal connection's command is the user's own: never listed.
    fx.write(
        "user/connections/mine.toml",
        "schema_version = 1\nengine = \"postgres\"\nhost = \"db\"\nport = 5432\ndatabase = \"app\"\n\
         user = \"app\"\npassword = { secret = \"cmd:pass show db\" }\n",
    );
    let listed = repository_programs(&fx.config()).expect("a repository is open");
    assert_eq!(listed.programs, vec![]);
    assert!(listed.unread.is_empty(), "{:?}", listed.unread);
    assert!(listed.starts_nothing());
}

#[test]
fn repository_programs_a_file_that_does_not_load_is_never_read_as_starting_nothing() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("programs-unread");
    fx.write(
        "repo/.spelaion/connections/broken.toml",
        "schema_version = 1\nengine = \"postgres\"\npassword = { secret = \"cmd:x\" \n",
    );
    fx.write(
        "repo/.spelaion/tunnels/odd.toml",
        "schema_version = 1\nnot_a_key = true\n",
    );
    let listed = repository_programs(&fx.config()).expect("a repository is open");
    assert!(listed.programs.is_empty());
    let files: Vec<&str> = listed.unread.iter().map(|u| u.file.as_str()).collect();
    assert_eq!(
        files,
        [
            ".spelaion/connections/broken.toml",
            ".spelaion/tunnels/odd.toml"
        ]
    );
    assert!(listed.unread.iter().all(|u| !u.problem.is_empty()));
    assert!(!listed.starts_nothing());
}

#[test]
fn repository_programs_long_text_is_bounded() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("programs-long");
    let long = "x".repeat(5_000);
    fx.write(
        "repo/.spelaion/connections/long.toml",
        &format!(
            "schema_version = 1\nengine = \"postgres\"\nhost = \"db\"\nport = 5432\ndatabase = \"app\"\n\
             user = \"app\"\npassword = {{ secret = \"cmd:{long}\" }}\n"
        ),
    );
    let listed = repository_programs(&fx.config()).expect("a repository is open");
    let text = listed.programs[0].text.as_deref().unwrap();
    assert_eq!(
        text.chars().count(),
        spelaion_config::PROGRAM_TEXT_SHOWN + 1
    );
    assert!(text.ends_with('…'));
}

#[test]
fn repository_programs_without_a_repository_there_is_no_list() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("programs-no-repo");
    let config = spelaion_config::load(None, &fx.user());
    assert_eq!(repository_programs(&config), None);
}
