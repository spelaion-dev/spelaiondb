//! The command-line reference (`docs/reference/cli.md`) is written from clap's definition, and
//! this test fails when the committed page differs from it (SDB-684). To rewrite the page after
//! changing a command, a flag or its help text:
//! `SPELAION_UPDATE_DOCS=1 cargo test -p spelaion-cli --test reference`.

use std::path::PathBuf;

fn page() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/cli.md")
}

#[test]
fn the_cli_reference_is_up_to_date() {
    let expected = spelaion_cli::reference::render();
    let path = page();
    if std::env::var_os("SPELAION_UPDATE_DOCS").is_some_and(|value| value == "1") {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &expected).unwrap();
        return;
    }
    // A checkout on Windows may have turned the line endings into CRLF.
    let committed = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        committed == expected,
        "docs/reference/cli.md is out of date with the command line. Rewrite it with \
         `SPELAION_UPDATE_DOCS=1 cargo test -p spelaion-cli --test reference` and commit it \
         (see docs/reference/README.md)."
    );
}

#[test]
fn the_reference_names_every_command() {
    let page = spelaion_cli::reference::render();
    for command in [
        "spelaiondb plan",
        "spelaiondb mcp",
        "spelaiondb connections",
        "spelaiondb trust",
        "spelaiondb check",
        "spelaiondb audit",
        "spelaiondb task list",
        "spelaiondb task run",
        "spelaiondb task history",
    ] {
        assert!(
            page.contains(&format!("`{command}`")),
            "{command} is missing"
        );
    }
}
