//! DBeaver's import (`dbeaver.rs`) of a connection's shell commands, against
//! `tests/fixtures/dbeaver` (written by hand from DBeaver's serializer, see its README): each
//! enabled command is listed as not imported with its event and its text, a disabled one is left
//! out, one that seems to hold a password is shown without it, and nothing is run or kept
//! (ADR-039 point 4, ADR-076 point 2).

use std::path::PathBuf;

use spelaion_config::{Config, Engine, Source, TargetFolder, import_plan, read_dbeaver};

fn project() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dbeaver/General")
}

#[test]
fn dbeaver_shell_commands_are_listed_never_run_nor_kept() {
    let _turn = crate::serial::file_turn(module_path!());
    let found = read_dbeaver(&project()).unwrap();
    assert_eq!(found.len(), 1);
    let orders = &found[0];
    assert_eq!(orders.name, "Orders with shell commands");
    assert_eq!(orders.engine, Ok(Engine::Postgres));
    assert_eq!(
        orders.unmapped,
        [
            "Shell command before connecting (never run here): vpn-up.cmd --profile office",
            "Shell command before disconnecting (never run here): a command (it seems to hold a password)",
            "Shell command after disconnecting (never run here): vpn-down.cmd",
        ]
    );
    // The disabled one is left out, and the password never reaches the preview.
    assert!(
        !orders
            .unmapped
            .iter()
            .any(|line| line.contains("notify-send"))
    );
    assert!(!orders.unmapped.iter().any(|line| line.contains("hunter2")));
    // Nothing of them goes into the connection: no session setup, no profile, no file text.
    assert!(orders.session.setup.is_empty());
    let folder = TargetFolder {
        folder: String::new(),
        keep_client_folders: true,
    };
    let plan = import_plan(orders, Engine::Postgres, Source::User, false, "", &folder);
    assert!(plan.tunnel.is_none());
    let file = plan.connection.to_file(&Config::default()).unwrap();
    let text = toml::to_string(&file).unwrap();
    for command in ["vpn-up", "vpn-down", "notify-send", "hunter2", "psql"] {
        assert!(!text.contains(command), "{command} in {text}");
    }
}
