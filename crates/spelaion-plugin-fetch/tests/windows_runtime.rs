//! The pinned plugins start on a Windows without the Visual C++ Redistributable (SDB-803): each
//! has the runtime linked in (`.cargo/config.toml` in its repository). The hash of a pinned
//! program is what the installers carry and the app starts, so what passes here is what ships.
//!
//! It reads the programs `spelaion-fetch-plugins` fetched and the environment names, as in CI's
//! Windows job. Without them it is skipped, saying so, and in CI it fails.

#![cfg(windows)]

use spelaion_core::plugins::{dev_plugin_variable, pins::Pins};

/// The builds released before their repositories linked the runtime in. A pin that moves leaves
/// this list, and nothing is added to it.
const BEFORE: [(&str, &str); 27] = [
    ("spelaiondb-plugin-cassandra", "0.1.0"),
    ("spelaiondb-plugin-clickhouse", "0.1.4"),
    ("spelaiondb-plugin-couchbase", "0.1.0"),
    ("spelaiondb-plugin-couchdb", "0.1.0"),
    ("spelaiondb-plugin-databend", "0.1.0"),
    ("spelaiondb-plugin-duckdb", "0.1.6"),
    ("spelaiondb-plugin-firebird", "0.1.1"),
    ("spelaiondb-plugin-firestore", "0.1.1"),
    ("spelaiondb-plugin-firestore", "0.1.2"),
    ("spelaiondb-plugin-flightsql", "0.1.3"),
    ("spelaiondb-plugin-harper", "0.1.0"),
    ("spelaiondb-plugin-hive", "0.1.0"),
    ("spelaiondb-plugin-jdbc", "0.1.1"),
    ("spelaiondb-plugin-libsql", "0.1.1"),
    ("spelaiondb-plugin-mongodb", "0.1.1"),
    ("spelaiondb-plugin-mysql", "0.1.11"),
    ("spelaiondb-plugin-neo4j", "0.1.0"),
    ("spelaiondb-plugin-oracle", "0.1.2"),
    ("spelaiondb-plugin-orientdb", "0.1.0"),
    ("spelaiondb-plugin-postgres", "0.1.11"),
    ("spelaiondb-plugin-redis", "0.1.0"),
    ("spelaiondb-plugin-search", "0.1.1"),
    ("spelaiondb-plugin-spanner", "0.2.0"),
    ("spelaiondb-plugin-sqlserver", "0.1.6"),
    ("spelaiondb-plugin-surrealdb", "0.1.0"),
    ("spelaiondb-plugin-tdengine", "0.1.0"),
    ("spelaiondb-plugin-trino", "0.1.0"),
];

/// Whether a program names a DLL of the Redistributable (`VCRUNTIME140.dll`, `MSVCP140.dll`), to
/// import it or to ask for it as it runs. The Universal C Runtime is part of Windows.
fn needs_visual_c(program: &[u8]) -> bool {
    let program = program.to_ascii_lowercase();
    ["vcruntime", "msvcp", "concrt"].iter().any(|name| {
        program
            .windows(name.len() + 1)
            .any(|bytes| bytes.starts_with(name.as_bytes()) && bytes[name.len()].is_ascii_digit())
    })
}

#[test]
fn a_pinned_plugin_needs_no_visual_c_runtime() {
    let mut read = 0;
    let mut wrong = Vec::new();
    for plugin in Pins::shipped().plugins() {
        let Some(program) = std::env::var_os(dev_plugin_variable(&plugin.engines[0])) else {
            continue;
        };
        read += 1;
        let before = BEFORE.contains(&(plugin.name.as_str(), plugin.version.as_str()));
        if !before && needs_visual_c(&std::fs::read(program).unwrap()) {
            wrong.push(format!("{} {}", plugin.name, plugin.version));
        }
    }
    if read == 0 {
        // CI fetches them first: there, nothing to read is a check that no longer checks.
        assert!(
            std::env::var_os("CI").is_none(),
            "CI fetched no pinned plugin"
        );
        eprintln!("skipped: no pinned plugin was fetched (spelaion-fetch-plugins --into …)");
    }
    assert!(
        wrong.is_empty(),
        "these need Visual C++ installed: {wrong:?}. Their repositories link it in \
         (.cargo/config.toml, `+crt-static`): release them again and pin that build"
    );
}
