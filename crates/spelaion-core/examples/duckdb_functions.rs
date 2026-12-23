//! Prints the catalog of the DuckDB that the pinned plugin carries, for
//! `scripts/suggested-functions-duckdb.sh`: its version and every built-in function of
//! `duckdb_functions()`, with the `json` and `icu` extensions loaded. DuckDB loads those two by
//! itself when one of their functions is called.
//!
//! ```text
//! cargo run -p spelaion-core --example duckdb_functions
//! ```
//!
//! One line each, its fields separated by tabs:
//! - `version`, `v2.x.y`;
//! - `function`, name, type (`scalar`, `aggregate`, `window`, `macro`, `table`, `table_macro`,
//!   `pragma`): one per name and type, whatever its number of forms.
//!
//! It opens an empty database in memory, through the core as the app does. DuckDB downloads the two
//! extensions if this machine lacks them. A development build finds the plugin in
//! `SPELAION_DEV_PLUGIN_DUCKDB`.

use std::sync::Arc;

use futures_util::StreamExt;
use spelaion_config::Engine;
use spelaion_core::{CoreEvent, Engines, ResultStore, Session};
use spelaion_driver_api::{ConnectParams, Value};

#[tokio::main]
async fn main() {
    let driver = Engines::builtin()
        .get(Engine::Duckdb)
        .expect("DuckDB has a driver");
    let params = ConnectParams {
        database: ":memory:".into(),
        ..Default::default()
    };
    let session = Session::new(
        driver.connect(&params).await.expect("opening :memory:"),
        spelaion_dialect::for_engine(driver.engine()).expect("a dialect"),
        Arc::new(ResultStore::new()),
    );
    let load = "install json; load json; install icu; load icu";
    let events: Vec<CoreEvent> = session.run_script(load).collect().await;
    assert!(
        matches!(
            events.last(),
            Some(CoreEvent::ScriptFinished { failed: false, .. })
        ),
        "{load}: {events:?}"
    );
    print_lines(&session, "select 'version' || chr(9) || version()").await;
    print_lines(
        &session,
        "select distinct 'function' || chr(9) || function_name || chr(9) || function_type as line \
         from duckdb_functions() where internal order by line",
    )
    .await;
}

/// Prints the first column of every row of `sql`.
async fn print_lines(session: &Session, sql: &str) {
    let events: Vec<CoreEvent> = session.run_script(sql).collect().await;
    let result = events
        .iter()
        .find_map(|event| match event {
            CoreEvent::ResultStarted { result, .. } => Some(*result),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{sql}: {events:?}"));
    let stored = session.results().get(result).expect("the result");
    let stored = stored.read().expect("the result");
    for batch in stored.window(0, usize::MAX) {
        for row in 0..batch.num_rows() {
            let line = Value::from_array(
                batch.column(0).as_ref(),
                row,
                stored.schema().columns[0].logical,
            )
            .expect("a text");
            println!("{line}");
        }
    }
}
