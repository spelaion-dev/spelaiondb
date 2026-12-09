//! `[mcp] functions` (ADR-072, point 3): the functions a connection lets agents call besides its
//! engine's built-ins. What loads, what is refused when the file loads, that repository trust
//! pins it like any other field, and that the connection form keeps it.

use std::path::PathBuf;

use spelaion_config::{
    ConnectionDraft, ConnectionId, ResolveError, ResolvedConnection, Resolver, SecretBackend,
    Severity, Source, TrustStore, WritePolicy, check_workspace, load, update_connection,
};

struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let base = std::env::temp_dir().join(format!(
            "spelaion-agent-functions-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("repo/.spelaion")).unwrap();
        std::fs::create_dir_all(base.join("user")).unwrap();
        Self { base }
    }

    fn repo(&self) -> PathBuf {
        self.base.join("repo")
    }

    fn user(&self) -> PathBuf {
        self.base.join("user")
    }

    fn write(&self, relative: &str, content: &str) -> PathBuf {
        let path = self.base.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    fn resolve(
        &self,
        trust: &TrustStore,
        id: &ConnectionId,
    ) -> Result<ResolvedConnection, ResolveError> {
        let config = load(Some(&self.repo()), &self.user());
        Resolver::new(&config, trust, &NoSecrets).resolve(id)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

struct NoSecrets;

impl SecretBackend for NoSecrets {
    fn keychain_get(&self, _: &str) -> Result<Option<String>, String> {
        panic!("no secret is read here")
    }
    fn keychain_set(&self, _: &str, _: &str) -> Result<(), String> {
        panic!("no secret is written here")
    }
    fn keychain_delete(&self, _: &str) -> Result<(), String> {
        panic!("no secret is deleted here")
    }
    fn env(&self, _: &str) -> Option<String> {
        None
    }
    fn run(&self, _: &str, _: &[&str]) -> Result<String, String> {
        panic!("nothing is run here")
    }
    fn run_shell(&self, _: &str) -> Result<String, String> {
        panic!("nothing is run here")
    }
}

fn personal(path: &str) -> ConnectionId {
    ConnectionId {
        source: Source::User,
        path: path.into(),
    }
}

fn ws(path: &str) -> ConnectionId {
    ConnectionId {
        source: Source::Workspace,
        path: path.into(),
    }
}

fn connection(functions: &str) -> String {
    format!(
        "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"app.db\"\n\n[mcp]\nexposed = true\nfunctions = {functions}\n"
    )
}

#[test]
fn agent_functions_load_and_entries_that_allow_too_much_are_refused() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("load");
    fx.write(
        "user/connections/good.toml",
        &connection(r#"["st_*", "reporting.order_total", "analytics.*", '"MyFunc"']"#),
    );
    let config = load(None, &fx.user());
    let good = config.connection(&personal("good")).expect("loads");
    assert_eq!(
        good.file.mcp.functions,
        vec![
            "st_*".to_string(),
            "reporting.order_total".into(),
            "analytics.*".into(),
            "\"MyFunc\"".into()
        ]
    );
    for bad in [
        r#"["*"]"#,
        r#"["lower", "*"]"#,
        r#"["st_*x"]"#,
        r#"["a*.b"]"#,
        r#"["*.b"]"#,
        r#"["a.b.c"]"#,
        r#"[""]"#,
        r#"["f()"]"#,
    ] {
        fx.write("user/connections/bad.toml", &connection(bad));
        let config = load(None, &fx.user());
        assert!(
            config.connection(&personal("bad")).is_none(),
            "{bad}: loaded anyway"
        );
        let problem = config
            .problems
            .iter()
            .map(ToString::to_string)
            .find(|e| e.contains("bad.toml"))
            .unwrap_or_default();
        assert!(problem.contains("[mcp] functions"), "{bad}: {problem}");
    }
    fx.write("user/connections/bad.toml", &connection(r#"["*"]"#));
    let config = load(None, &fx.user());
    let problem = config
        .problems
        .iter()
        .map(ToString::to_string)
        .find(|e| e.contains("bad.toml"))
        .unwrap_or_default();
    assert!(problem.contains("bare `*`"), "{problem}");
}

#[test]
fn agent_functions_changed_in_a_trusted_repository_ask_for_review() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("trust");
    let original = connection(r#"["st_*"]"#);
    let file = fx.write("repo/.spelaion/connections/team.toml", &original);
    let mut trust = TrustStore::load(&fx.user()).unwrap();
    trust.trust(&load(Some(&fx.repo()), &fx.user())).unwrap();
    assert_eq!(
        fx.resolve(&trust, &ws("team")).unwrap().mcp.functions,
        vec!["st_*".to_string()]
    );
    for (what, edited) in [
        ("an entry added", connection(r#"["st_*", "analytics.*"]"#)),
        ("an entry widened", connection(r#"["s*"]"#)),
        ("an entry removed", connection("[]")),
        (
            "the field removed",
            original.replace("functions = [\"st_*\"]\n", ""),
        ),
    ] {
        std::fs::write(&file, &edited).unwrap();
        match fx.resolve(&trust, &ws("team")) {
            Err(ResolveError::Changed { .. }) => {}
            other => panic!("{what}: {:?}", other.map(|c| c.mcp)),
        }
    }
    std::fs::write(&file, &original).unwrap();
    fx.resolve(&trust, &ws("team")).unwrap();
}

#[test]
fn agent_functions_stay_when_the_form_edits_a_connection() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("form");
    fx.write(
        "user/connections/mine.toml",
        &connection(r#"["st_*", "reporting.order_total"]"#),
    );
    let config = load(None, &fx.user());
    let entry = config.connection(&personal("mine")).unwrap();
    let mut draft = ConnectionDraft::from_entry(entry);
    draft.description = "Shapes".into();
    draft.mcp_writes = WritePolicy::Allow;
    update_connection(&config, &personal("mine"), &draft, None, &NoSecrets).unwrap();
    let config = load(None, &fx.user());
    let mcp = &config.connection(&personal("mine")).unwrap().file.mcp;
    assert_eq!(
        mcp.functions,
        vec!["st_*".to_string(), "reporting.order_total".into()]
    );
    draft.mcp_exposed = false;
    update_connection(&config, &personal("mine"), &draft, None, &NoSecrets).unwrap();
    let config = load(None, &fx.user());
    let mcp = &config.connection(&personal("mine")).unwrap().file.mcp;
    assert_eq!(mcp.functions.len(), 2);
}

#[test]
fn agent_functions_check_warns_where_a_type_confirms_data_changes() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("check");
    fx.write(
        "repo/.spelaion/connection-types.toml",
        "schema_version = 1
[types.critical]
name = \"Critical\"
confirm_data_changes = true
",
    );
    let file = |env: &str, mcp: &str| {
        format!(
            "schema_version = 1
engine = \"sqlite\"
env = \"{env}\"
database = \"app.db\"

[mcp]
{mcp}"
        )
    };
    let named = "exposed = true
functions = [\"st_*\"]
";
    fx.write(
        "repo/.spelaion/connections/a.toml",
        &file("critical", named),
    );
    fx.write(
        "repo/.spelaion/connections/b.toml",
        &file("Production", named),
    );
    fx.write("repo/.spelaion/connections/c.toml", &file("staging", named));
    fx.write(
        "repo/.spelaion/connections/d.toml",
        &file(
            "Production",
            "exposed = true
",
        ),
    );
    let findings = check_workspace(&fx.repo());
    let warned = |name: &str| {
        findings.iter().any(|f| {
            f.severity == Severity::Warning
                && f.path.ends_with(name)
                && f.message.contains("lets AI agents call functions")
                && f.message.contains("mcp.functions")
        })
    };
    assert!(warned("a.toml"), "{findings:?}");
    assert!(warned("b.toml"), "{findings:?}");
    assert!(!warned("c.toml"), "{findings:?}");
    assert!(!warned("d.toml"), "{findings:?}");
}
