//! `[mcp] functions` (ADR-072, point 3): the functions a connection lets agents call besides its
//! engine's built-ins. What loads, what is refused when the file loads, that repository trust
//! pins it like any other field, and that the connection form keeps it, adds to it, changes
//! and removes entries, and refuses one the core refuses (SDB-494).

use std::path::PathBuf;

use spelaion_config::{
    ConnectionDraft, ConnectionId, FunctionEntry, FunctionEntryProblem, MAX_AGENT_FUNCTIONS,
    ResolveError, ResolvedConnection, Resolver, SecretBackend, Severity, Source, TrustStore,
    WritePolicy, check_workspace, function_entry_problems, load, update_connection,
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
    fn run(&self, _: &str, _: &[&str]) -> Result<String, spelaion_config::CommandError> {
        panic!("nothing is run here")
    }
    fn run_shell(&self, _: &str) -> Result<String, spelaion_config::CommandError> {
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

/// The connection form's field (SDB-494): an entry added, changed and removed through the
/// core's draft, each saved as the form left it, trimmed and once.
#[test]
fn agent_functions_form_adds_changes_and_removes_entries() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("form-edit");
    let file = fx.write(
        "user/connections/mine.toml",
        "schema_version = 1\nengine = \"sqlite\"\n# kept\ndatabase = \"app.db\"\n\n[mcp]\nexposed = true\n",
    );
    let id = personal("mine");
    let functions = |fx: &Fixture| {
        load(None, &fx.user())
            .connection(&id)
            .unwrap()
            .file
            .mcp
            .functions
            .clone()
    };
    let save = |fx: &Fixture, lines: &[&str]| {
        let config = load(None, &fx.user());
        let mut draft = ConnectionDraft::from_entry(config.connection(&id).unwrap());
        draft.mcp_functions = lines.iter().map(|l| l.to_string()).collect();
        update_connection(&config, &id, &draft, None, &NoSecrets)
    };

    let config = load(None, &fx.user());
    assert!(
        ConnectionDraft::from_entry(config.connection(&id).unwrap())
            .mcp_functions
            .is_empty()
    );
    save(&fx, &[" st_* ", "", "reporting.order_total", "st_*"]).unwrap();
    assert_eq!(
        functions(&fx),
        vec!["st_*".to_string(), "reporting.order_total".into()]
    );
    assert_eq!(
        ConnectionDraft::from_entry(load(None, &fx.user()).connection(&id).unwrap()).mcp_functions,
        vec!["st_*".to_string(), "reporting.order_total".into()]
    );
    save(&fx, &["st_distance", "reporting.order_total"]).unwrap();
    assert_eq!(
        functions(&fx),
        vec!["st_distance".to_string(), "reporting.order_total".into()]
    );
    save(&fx, &["", "  "]).unwrap();
    assert!(functions(&fx).is_empty());
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("functions"), "{text}");
    assert!(
        text.contains("# kept"),
        "the rest of the file stays: {text}"
    );
    // Agents that do not see the connection keep its list for when they do.
    let config = load(None, &fx.user());
    let mut draft = ConnectionDraft::from_entry(config.connection(&id).unwrap());
    draft.mcp_exposed = false;
    draft.mcp_functions = vec!["st_*".into()];
    update_connection(&config, &id, &draft, None, &NoSecrets).unwrap();
    assert_eq!(functions(&fx), vec!["st_*".to_string()]);
}

/// An entry the core refuses: the form is told which line and why, in the core's words, and
/// saving it is refused with the same words, the file left as it was.
#[test]
fn agent_functions_form_refuses_an_invalid_entry_with_the_cores_message() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("form-invalid");
    let file = fx.write("user/connections/mine.toml", &connection(r#"["st_*"]"#));
    let lines: Vec<String> = ["st_*", "", "*", "a.b.c", "analytics.*", "*"]
        .map(String::from)
        .to_vec();
    let problems = function_entry_problems(&lines);
    let reason = |entry: &str| FunctionEntry::parse(entry).unwrap_err();
    assert_eq!(
        problems,
        vec![
            FunctionEntryProblem {
                line: 2,
                message: reason("*"),
            },
            FunctionEntryProblem {
                line: 3,
                message: reason("a.b.c"),
            },
        ]
    );
    assert!(problems[0].message.contains("bare `*`"), "{problems:?}");
    assert!(function_entry_problems(&["st_*".into(), "reporting.f".into()]).is_empty());
    let many: Vec<String> = (0..=MAX_AGENT_FUNCTIONS).map(|i| format!("f{i}")).collect();
    assert_eq!(
        function_entry_problems(&many)
            .iter()
            .map(|p| p.line)
            .collect::<Vec<_>>(),
        vec![MAX_AGENT_FUNCTIONS]
    );

    let before = std::fs::read_to_string(&file).unwrap();
    let config = load(None, &fx.user());
    let mut draft = ConnectionDraft::from_entry(config.connection(&personal("mine")).unwrap());
    draft.mcp_functions = vec!["st_*".into(), "a.b.c".into()];
    let error = update_connection(&config, &personal("mine"), &draft, None, &NoSecrets)
        .unwrap_err()
        .to_string();
    assert!(error.contains(&reason("a.b.c")), "{error}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
}

/// ADR-072, point 3: a repository's connection names its functions in the repository's file
/// only. The form writes them there, where trust asks for them to be reviewed; nothing goes to
/// the personal layer.
#[test]
fn agent_functions_form_on_a_repository_connection_writes_the_repository_file() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("form-repo");
    let file = fx.write(
        "repo/.spelaion/connections/team.toml",
        &connection(r#"["st_*"]"#),
    );
    let mut trust = TrustStore::load(&fx.user()).unwrap();
    trust.trust(&load(Some(&fx.repo()), &fx.user())).unwrap();
    let config = load(Some(&fx.repo()), &fx.user());
    let mut draft = ConnectionDraft::from_entry(config.connection(&ws("team")).unwrap());
    assert_eq!(draft.mcp_functions, vec!["st_*".to_string()]);
    draft.mcp_functions.push("analytics.*".into());
    update_connection(&config, &ws("team"), &draft, None, &NoSecrets).unwrap();
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains(r#"functions = ["st_*", "analytics.*"]"#)
    );
    assert!(
        !fx.user().join("connections").exists()
            || std::fs::read_dir(fx.user().join("connections"))
                .unwrap()
                .next()
                .is_none(),
        "nothing personal is written"
    );
    match fx.resolve(&trust, &ws("team")) {
        Err(ResolveError::Changed { .. }) => {}
        other => panic!(
            "the added entry is not reviewed: {:?}",
            other.map(|c| c.mcp)
        ),
    }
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
