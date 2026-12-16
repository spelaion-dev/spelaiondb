//! The supported engines reference (`docs/reference/engines.md`) is written from the engine
//! catalog, and this test fails when the committed page differs from it (SDB-686). To rewrite
//! the page after changing the catalog or what an engine can do:
//! `SPELAION_UPDATE_DOCS=1 cargo test -p spelaion-core engines_page`.

use std::path::PathBuf;

fn page() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/engines.md")
}

#[test]
fn the_engines_reference_is_up_to_date() {
    let _turn = crate::serial::file_turn(module_path!());
    let expected = spelaion_core::reference::render_engines();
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
        "docs/reference/engines.md is out of date with the engine catalog. Rewrite it with \
         `SPELAION_UPDATE_DOCS=1 cargo test -p spelaion-core engines_page` and commit it (see \
         docs/reference/README.md)."
    );
}

#[test]
fn the_page_lists_every_catalog_entry_once() {
    let _turn = crate::serial::file_turn(module_path!());
    let page = spelaion_core::reference::render_engines();
    for info in spelaion_core::engine_catalog() {
        let cell = format!("| `{}`", info.id);
        assert_eq!(page.matches(&cell).count(), 1, "{}", info.id);
    }
}
