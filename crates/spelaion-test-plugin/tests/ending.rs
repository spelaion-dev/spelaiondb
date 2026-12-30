//! The program's end (ADR-041, point 3): no plugin outlives it. In a program of its own, since it
//! stops every plugin the program has.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use spelaion_core::plugins;
use spelaion_driver_api::{ConnectParams, Connection, Driver, ExecOptions};

const PROGRAM: &str = env!("CARGO_BIN_EXE_spelaion-test-plugin");

/// A copy of the plugin's program: the same file would be the same process.
fn copy(folder: &Path, name: &str) -> PathBuf {
    let program = folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(PROGRAM, &program).expect("the plugin is copied");
    program
}

async fn connect(program: &Path, database: String) -> Box<dyn Connection> {
    let params = ConnectParams {
        host: "db.test".into(),
        user: "app".into(),
        database,
        ..Default::default()
    };
    plugins::plugin_at(program)
        .driver("test")
        .connect(&params)
        .await
        .expect("connecting")
}

async fn run(connection: &dyn Connection, statement: &str) {
    let mut events = connection
        .execute(statement, &ExecOptions::default())
        .await
        .expect("the statement starts");
    while let Some(event) = events.next().await {
        event.expect("the statement runs");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_plugin_goes_on_after_the_end() {
    let folder = std::env::temp_dir().join(format!("spelaion-ending-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    // One that closes its file as it should, and one that would take ten minutes over it.
    let (closes, hangs) = (copy(&folder, "closes"), copy(&folder, "hangs"));
    let kept = folder.join("kept");
    let open = connect(&closes, format!("file:{}", kept.display())).await;
    run(open.as_ref(), "keep a-line").await;
    let busy = connect(
        &hangs,
        format!("file-hang:{}", folder.join("lost").display()),
    )
    .await;
    run(busy.as_ref(), "keep never-written").await;
    assert_eq!(plugins::running().await.len(), 2);

    let started = Instant::now();
    plugins::stop_all().await;
    let took = started.elapsed();
    assert!(took < Duration::from_secs(20), "stopping took {took:?}");
    assert!(plugins::running().await.is_empty(), "one goes on");
    // Asked to end before it is stopped: it wrote what it held.
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "a-line\nclosed\n");
    drop((open, busy));
    std::fs::remove_dir_all(&folder).expect("nothing holds a file of the folder");
}
