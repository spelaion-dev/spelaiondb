//! The MCP tools reference (`docs/reference/mcp-tools.md`) is written from the tool router, and
//! this test fails when the committed page differs from it (SDB-685). To rewrite the page after
//! changing a tool, an argument or a description:
//! `SPELAION_UPDATE_DOCS=1 cargo test -p spelaion-mcp --test reference`.

use std::path::PathBuf;

fn page() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/mcp-tools.md")
}

#[test]
fn the_mcp_tools_reference_is_up_to_date() {
    let expected = spelaion_mcp::reference::render();
    let path = page();
    if std::env::var_os("SPELAION_UPDATE_DOCS").is_some_and(|value| value == "1") {
        std::fs::write(&path, &expected).unwrap();
        return;
    }
    // A checkout on Windows may have turned the line endings into CRLF.
    let committed = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        committed == expected,
        "docs/reference/mcp-tools.md is out of date with the tool router. Rewrite it with \
         `SPELAION_UPDATE_DOCS=1 cargo test -p spelaion-mcp --test reference` and commit it \
         (see docs/reference/README.md)."
    );
}

#[test]
fn the_reference_names_every_tool() {
    let page = spelaion_mcp::reference::render();
    for tool in [
        "list_connections",
        "list_objects",
        "describe_table",
        "search_schema",
        "run_query",
        "execute_write",
        "explain_query",
    ] {
        assert!(page.contains(&format!("### `{tool}`")), "{tool} is missing");
    }
}
