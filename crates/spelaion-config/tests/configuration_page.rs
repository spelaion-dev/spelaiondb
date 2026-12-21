//! The configuration files reference (`docs/reference/configuration.md`) is written from the JSON
//! schemas, and this test fails when the committed page differs from them (SDB-688). To rewrite
//! the page after changing a key or its description:
//! `SPELAION_UPDATE_DOCS=1 cargo test -p spelaion-config configuration_page`.

use std::path::PathBuf;

fn page() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/configuration.md")
}

#[test]
fn the_configuration_reference_is_up_to_date() {
    let _turn = crate::serial::file_turn(module_path!());
    let expected = spelaion_config::reference::render();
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
        "docs/reference/configuration.md is out of date with the schemas. Rewrite it with \
         `SPELAION_UPDATE_DOCS=1 cargo test -p spelaion-config configuration_page` and commit it \
         (see docs/reference/README.md)."
    );
}

#[test]
fn the_reference_names_every_file_and_every_key_of_every_schema() {
    let _turn = crate::serial::file_turn(module_path!());
    let page = spelaion_config::reference::render();
    for (name, schema) in spelaion_config::json_schemas() {
        assert!(
            page.contains(&format!(
                "https://spelaion.dev/schema/db/{name}.schema.json"
            )),
            "{name}"
        );
        for key in schema["properties"].as_object().unwrap().keys() {
            assert!(page.contains(&format!("| `{key}` |")), "{name}: {key}");
        }
    }
}
