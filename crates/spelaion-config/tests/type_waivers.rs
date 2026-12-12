//! A user's waivers of a type's questions (ADR-098): a personal `waive_confirm_data_changes` or
//! `waive_confirm_execution` turns that question off in the editor, for this user only, on a
//! built-in or personal type, and `waive_smart_commit` turns its smart commit off the same way
//! (ADR-101); a type a team defines stays as strict as the team set it, a team
//! file can never waive, and nothing but the editor's safeguards changes. Temporary
//! directories; no keychain, environment or command is touched.

use std::path::PathBuf;

use spelaion_config::{
    ConnectionId, ConnectionTypes, ResolvedConnection, Resolver, SecretBackend, Source, TrustStore,
    WaivedQuestion, load, personal_waiver_notes, set_personal_waiver,
};

struct Fixture {
    base: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let base =
            std::env::temp_dir().join(format!("spelaion-waivers-{name}-{}", std::process::id()));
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

    fn trusted(&self) -> TrustStore {
        let mut trust = TrustStore::load(&self.user()).unwrap();
        trust
            .trust(&load(Some(&self.repo()), &self.user()))
            .unwrap();
        trust
    }

    fn untrusted(&self) -> TrustStore {
        TrustStore::load(&self.user()).unwrap()
    }

    fn resolve(&self, trust: &TrustStore, id: &ConnectionId) -> ResolvedConnection {
        let config = load(Some(&self.repo()), &self.user());
        Resolver::new(&config, trust, &NoSecrets)
            .resolve(id)
            .expect("resolved")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// These connections have no secrets: nothing may be read.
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

fn sqlite(env: &str) -> String {
    format!("schema_version = 1\nengine = \"sqlite\"\nenv = \"{env}\"\ndatabase = \"app.db\"\n")
}

#[test]
fn a_personal_waiver_turns_off_only_the_editors_question_on_production() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("production");
    fx.write(
        "user/connection-types.toml",
        "schema_version = 1\n[types.prod]\nwaive_confirm_data_changes = true\n\n[types.lab]\nname = \"Lab\"\nconfirm_execution = true\nwaive_confirm_execution = true\n",
    );
    fx.write("user/connections/live.toml", &sqlite("prod"));
    fx.write("user/connections/bench.toml", &sqlite("lab"));
    let trust = fx.untrusted();
    let config = load(Some(&fx.repo()), &fx.user());

    let live = fx.resolve(&trust, &personal("live"));
    assert!(live.is_production());
    // The type itself is as strict as ever: session setup, tasks and agents read this.
    let strict = live.safeguards();
    assert!(strict.confirm_data_changes);
    assert!(strict.smart_commit);
    // The editor's run and table edits no longer ask before data changes; smart commit stays.
    let editor = live.editor_safeguards(&config);
    assert!(!editor.confirm_data_changes);
    assert!(editor.smart_commit);
    let kind = live.kind.clone().unwrap();
    assert!(kind.waivable());
    assert!(kind.waivers.data_changes && !kind.waivers.execution);

    // A personal type of the user's own may be waived too.
    let bench = fx.resolve(&trust, &personal("bench"));
    assert!(bench.safeguards().confirm_execution);
    assert!(!bench.editor_safeguards(&config).confirm_execution);

    // Without a waiver nothing changes.
    fx.write("user/connection-types.toml", "schema_version = 1\n");
    let config = load(Some(&fx.repo()), &fx.user());
    assert!(live.editor_safeguards(&config).confirm_data_changes);
}

#[test]
fn a_type_the_team_defines_stays_as_strict_as_the_team_set_it() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("team");
    // The team only changes Production's badge, and defines a type that asks before every run.
    fx.write(
        "repo/.spelaion/connection-types.toml",
        "schema_version = 1\n[types.prod]\nname = \"Prod EU\"\n\n[types.critical]\nname = \"Critical\"\nconfirm_execution = true\n",
    );
    fx.write("repo/.spelaion/connections/live.toml", &sqlite("prod"));
    fx.write("repo/.spelaion/connections/money.toml", &sqlite("critical"));
    fx.write("user/connections/mine.toml", &sqlite("prod"));
    let trust = fx.trusted();
    fx.write(
        "user/connection-types.toml",
        "schema_version = 1\n[types.prod]\nwaive_confirm_data_changes = true\n\n[types.critical]\nwaive_confirm_execution = true\n",
    );
    let config = load(Some(&fx.repo()), &fx.user());
    for (id, data_changes, execution) in [
        (ws("live"), true, false),
        (ws("money"), false, true),
        // A personal connection of a type a trusted, open folder defines: the team's rule too.
        (personal("mine"), true, false),
    ] {
        let resolved = fx.resolve(&trust, &id);
        let kind = resolved.kind.clone().unwrap();
        assert!(!kind.waivable(), "{id:?}");
        assert_eq!(kind.waivers, Default::default(), "{id:?}");
        let editor = resolved.editor_safeguards(&config);
        assert_eq!(editor.confirm_data_changes, data_changes, "{id:?}");
        assert_eq!(editor.confirm_execution, execution, "{id:?}");
        assert_eq!(editor, resolved.safeguards(), "{id:?}");
    }
    // Neither does the notes' list tell a waiver that does not apply.
    assert!(personal_waiver_notes(&config, &trust).is_empty());
}

#[test]
fn a_team_file_can_never_waive() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("team-file");
    for key in [
        "waive_confirm_data_changes",
        "waive_confirm_execution",
        "waive_smart_commit",
    ] {
        let path = fx.write(
            "repo/.spelaion/connection-types.toml",
            &format!("schema_version = 1\n[types.prod]\n{key} = true\n"),
        );
        fx.write("repo/.spelaion/connections/live.toml", &sqlite("prod"));
        let config = load(Some(&fx.repo()), &fx.user());
        assert!(
            config
                .problems
                .iter()
                .any(|p| p.file == path && p.message.contains("never in a team's")),
            "{key}: {:?}",
            config.problems
        );
        // The typed connections wait until the file is fixed, as for any team file that does
        // not load: a missing type would loosen it.
        let trust = fx.trusted();
        let types = ConnectionTypes::load(&config, &trust);
        assert!(types.resolve(Some("prod")).is_err(), "{key}");
    }
}

#[test]
fn a_waiver_set_or_cleared_applies_to_a_connection_already_resolved() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("live");
    fx.write(
        "user/connection-types.toml",
        "# my types\nschema_version = 1\n\n[types.lab]\nname = \"Lab\" # mine\nconfirm_execution = true\n",
    );
    fx.write("user/connections/live.toml", &sqlite("prod"));
    let trust = fx.untrusted();
    let live = fx.resolve(&trust, &personal("live"));
    let editor = |fx: &Fixture| live.editor_safeguards(&load(Some(&fx.repo()), &fx.user()));
    assert!(editor(&fx).confirm_data_changes);

    set_personal_waiver(&fx.user(), "prod", WaivedQuestion::DataChanges, true).unwrap();
    assert!(!editor(&fx).confirm_data_changes);
    let text = std::fs::read_to_string(fx.user().join("connection-types.toml")).unwrap();
    assert!(
        text.contains("[types.prod]\nwaive_confirm_data_changes = true"),
        "{text}"
    );
    // The rest of the file, comments included, is as it was.
    assert!(text.starts_with("# my types\n"), "{text}");
    assert!(text.contains("name = \"Lab\" # mine"), "{text}");

    set_personal_waiver(&fx.user(), "prod", WaivedQuestion::DataChanges, false).unwrap();
    assert!(editor(&fx).confirm_data_changes);
    let text = std::fs::read_to_string(fx.user().join("connection-types.toml")).unwrap();
    assert!(!text.contains("waive_confirm_data_changes"), "{text}");

    // A personal type keeps its table when its waiver goes.
    set_personal_waiver(&fx.user(), "lab", WaivedQuestion::Execution, true).unwrap();
    set_personal_waiver(&fx.user(), "lab", WaivedQuestion::Execution, false).unwrap();
    let types = ConnectionTypes::load(&load(Some(&fx.repo()), &fx.user()), &trust);
    assert_eq!(types.get("lab").unwrap().name, "Lab");

    // Clearing a waiver where there is no file writes none.
    std::fs::remove_file(fx.user().join("connection-types.toml")).unwrap();
    set_personal_waiver(&fx.user(), "prod", WaivedQuestion::Execution, false).unwrap();
    assert!(!fx.user().join("connection-types.toml").exists());
}

#[test]
fn check_notes_each_production_type_this_user_waived() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("notes");
    let trust = fx.untrusted();
    let notes = || personal_waiver_notes(&load(Some(&fx.repo()), &fx.user()), &trust);
    assert!(notes().is_empty());
    fx.write(
        "user/connection-types.toml",
        "schema_version = 1\n[types.prod]\nwaive_confirm_data_changes = true\n\n[types.dev]\nwaive_confirm_data_changes = true\n",
    );
    // Development does not confirm data changes: there is nothing to tell about it.
    let told = notes();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("before data changes on Production (prod)"),
        "{}",
        told[0]
    );
    assert!(told[0].contains("still ask"), "{}", told[0]);
}

/// ADR-101: a personal `waive_smart_commit` turns smart commit off in the editor's safeguards
/// only, leaving the questions, `manual_commit` and idle rollback, and the type's own
/// safeguards, as they were; Production's description stops saying that writes wait.
#[test]
fn a_smart_commit_waiver_turns_off_only_smart_commit_in_the_editor() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("smart-commit");
    fx.write(
        "user/connection-types.toml",
        "schema_version = 1\n[types.prod]\nwaive_smart_commit = true\n\n[types.lab]\nname = \"Lab\"\nmanual_commit = true\nsmart_commit = true\nclose_idle_transaction_after = 600\nwaive_smart_commit = true\n",
    );
    fx.write("user/connections/live.toml", &sqlite("prod"));
    fx.write("user/connections/bench.toml", &sqlite("lab"));
    let trust = fx.untrusted();
    let config = load(Some(&fx.repo()), &fx.user());

    let live = fx.resolve(&trust, &personal("live"));
    // The type itself keeps smart commit: whatever is not the editor reads this.
    assert!(live.safeguards().smart_commit);
    let editor = live.editor_safeguards(&config);
    assert!(!editor.smart_commit);
    // The question before data changes still asks: it is waived on its own, or not at all.
    assert!(editor.confirm_data_changes);
    let kind = live.kind.clone().unwrap();
    assert!(kind.waivers.smart_commit);
    assert!(!kind.waivers.data_changes && !kind.waivers.execution);
    assert_eq!(
        kind.description.as_deref(),
        Some("Production database: every change is confirmed")
    );

    // A personal type keeps its manual commit and idle rollback.
    let bench = fx.resolve(&trust, &personal("bench"));
    let editor = bench.editor_safeguards(&config);
    assert!(bench.safeguards().smart_commit && !editor.smart_commit);
    assert!(editor.manual_commit);
    assert_eq!(editor.close_idle_transaction_after, Some(600));

    // Without the waiver, smart commit and the description are back.
    fx.write("user/connection-types.toml", "schema_version = 1\n");
    let config = load(Some(&fx.repo()), &fx.user());
    assert!(live.editor_safeguards(&config).smart_commit);
    let types = ConnectionTypes::load(&config, &trust);
    assert_eq!(
        types.get("prod").unwrap().description.as_deref(),
        Some("Production database: every change is confirmed, and writes wait for Commit")
    );
}

/// ADR-101: on a type a trusted folder defines, the smart commit waiver is ignored.
#[test]
fn a_type_the_team_defines_keeps_its_smart_commit() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("team-smart-commit");
    fx.write(
        "repo/.spelaion/connection-types.toml",
        "schema_version = 1\n[types.prod]\nname = \"Prod EU\"\n",
    );
    fx.write("repo/.spelaion/connections/live.toml", &sqlite("prod"));
    let trust = fx.trusted();
    fx.write(
        "user/connection-types.toml",
        "schema_version = 1\n[types.prod]\nwaive_smart_commit = true\n",
    );
    let config = load(Some(&fx.repo()), &fx.user());
    let live = fx.resolve(&trust, &ws("live"));
    let kind = live.kind.clone().unwrap();
    assert!(!kind.waivable());
    assert!(!kind.waivers.smart_commit);
    assert!(live.editor_safeguards(&config).smart_commit);
    assert!(personal_waiver_notes(&config, &trust).is_empty());
}

/// ADR-101: Settings writes the smart commit waiver as one key, and `spelaiondb check` tells it.
#[test]
fn a_smart_commit_waiver_is_written_alone_and_noted_by_check() {
    let _turn = crate::serial::file_turn(module_path!());
    let fx = Fixture::new("smart-commit-write");
    fx.write("user/connections/live.toml", &sqlite("prod"));
    let trust = fx.untrusted();
    let live = fx.resolve(&trust, &personal("live"));
    let editor = |fx: &Fixture| live.editor_safeguards(&load(Some(&fx.repo()), &fx.user()));
    assert!(editor(&fx).smart_commit);

    set_personal_waiver(&fx.user(), "prod", WaivedQuestion::SmartCommit, true).unwrap();
    assert!(!editor(&fx).smart_commit);
    assert!(editor(&fx).confirm_data_changes);
    let text = std::fs::read_to_string(fx.user().join("connection-types.toml")).unwrap();
    assert!(
        text.contains("[types.prod]\nwaive_smart_commit = true"),
        "{text}"
    );
    let notes = personal_waiver_notes(&load(Some(&fx.repo()), &fx.user()), &trust);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].contains("your writes on Production (prod) connections commit as they run"),
        "{}",
        notes[0]
    );

    set_personal_waiver(&fx.user(), "prod", WaivedQuestion::SmartCommit, false).unwrap();
    assert!(editor(&fx).smart_commit);
    let text = std::fs::read_to_string(fx.user().join("connection-types.toml")).unwrap();
    assert!(!text.contains("waive_smart_commit"), "{text}");
    assert!(personal_waiver_notes(&load(Some(&fx.repo()), &fx.user()), &trust).is_empty());
}
