//! The MCP page's Activity tab counts which functions agents were refused (ADR-072, point 7;
//! SDB-494): the core's query over the audit, per connection and function, matches the audit's
//! own `function_not_listed` entries.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use spelaion_core::{
    AgentFunctions, AuditDecision, AuditFilter, AuditFolder, FailureCode, QueryHistory,
    RefusedFunctionCount, check_agent_write, classify_agent_read,
};
use spelaion_dialect::PostgresDialect;
use spelaion_store::{AuditEntry, Store};

fn temp_store() -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "spelaion-refused-functions-{}-{nonce}.db",
        std::process::id()
    ))
}

/// What the MCP server records for an agent's read the list refuses: the refusal's own text.
fn refused_read(connection: &str, folder: Option<&str>, sql: &str) -> AuditEntry {
    let error = classify_agent_read("postgres", sql, &AgentFunctions::default()).unwrap_err();
    let mut entry = AuditEntry::now("smoke-agent", connection, sql, AuditDecision::Rejected);
    entry.tool = Some("run_query".into());
    entry.code = Some(FailureCode::FunctionNotListed);
    entry.detail = Some(error.to_string());
    entry.folder = folder.map(str::to_string);
    entry
}

/// The same for a write, which the server prefixes with `write: ` and the tool's sentence.
fn refused_write(connection: &str, folder: Option<&str>, sql: &str) -> AuditEntry {
    let error = check_agent_write(&PostgresDialect, sql, &AgentFunctions::default()).unwrap_err();
    let mut entry = AuditEntry::now("smoke-agent", connection, sql, AuditDecision::Rejected);
    entry.tool = Some("execute_write".into());
    entry.code = Some(FailureCode::FunctionNotListed);
    entry.detail = Some(format!("write: Write {error}"));
    entry.folder = folder.map(str::to_string);
    entry
}

#[tokio::test]
async fn refused_functions_are_counted_per_connection_as_the_audit_records_them() {
    let _turn = crate::serial::file_turn(module_path!());
    let path = temp_store();
    {
        let store = Store::open(&path).unwrap();
        for entry in [
            refused_read("shop", None, "select pg_sleep(1)"),
            refused_read("shop", None, "select pg_sleep(2)"),
            refused_write("shop", None, "insert into t (a) values (pg_sleep(3))"),
            refused_read("shop", None, "select reporting.order_total(1)"),
            refused_read("billing", Some("/repo"), "select reporting.order_total(2)"),
            refused_read("billing", Some("/repo"), "select pg_sleep(4)"),
        ] {
            store.record(&entry).unwrap();
        }
        // Other refusals and calls are not counted.
        let mut other = AuditEntry::now(
            "smoke-agent",
            "shop",
            "select pg_read_file('x')",
            AuditDecision::Rejected,
        );
        other.code = Some(FailureCode::RefusedByGuard);
        other.detail = Some("rejected: pg_read_file reaches outside the database".into());
        store.record(&other).unwrap();
        store
            .record(&AuditEntry::now(
                "smoke-agent",
                "shop",
                "select 1",
                AuditDecision::Executed,
            ))
            .unwrap();
    }

    let history = QueryHistory::open(path.clone()).unwrap();
    let counts = history
        .audit_refused_functions(AuditFilter::default())
        .await
        .unwrap();
    let got: Vec<_> = counts
        .iter()
        .map(|c| {
            (
                c.folder.as_deref(),
                c.connection.as_str(),
                c.function.as_str(),
                c.count,
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (None, "shop", "pg_sleep", 3),
            (None, "shop", "reporting.order_total", 1),
            (Some("/repo"), "billing", "pg_sleep", 1),
            (Some("/repo"), "billing", "reporting.order_total", 1),
        ]
    );

    // The counts are the audit's: the filter by the refusal keeps those entries, no others.
    let refused = AuditFilter {
        code: Some(FailureCode::FunctionNotListed),
        ..AuditFilter::default()
    };
    let (events, total) = history.audit_events(refused.clone(), 100, 0).await.unwrap();
    assert_eq!(total, counts.iter().map(|c| c.count).sum::<i64>());
    for c in &counts {
        let matching = events
            .iter()
            .filter(|e| {
                e.entry.connection == c.connection
                    && e.entry.folder == c.folder
                    && e.entry
                        .detail
                        .as_deref()
                        .and_then(spelaion_core::refused_function)
                        == Some(c.function.clone())
            })
            .count();
        assert_eq!(matching as i64, c.count, "{c:?}");
    }
    assert!(
        events
            .iter()
            .all(|e| e.entry.code == Some(FailureCode::FunctionNotListed))
    );

    // The other filters narrow the counts the same way.
    let one_folder = history
        .audit_refused_functions(AuditFilter {
            folder: Some(AuditFolder::Folder("/repo".into())),
            ..AuditFilter::default()
        })
        .await
        .unwrap();
    assert_eq!(
        one_folder,
        vec![
            RefusedFunctionCount {
                folder: Some("/repo".into()),
                connection: "billing".into(),
                function: "pg_sleep".into(),
                count: 1,
            },
            RefusedFunctionCount {
                folder: Some("/repo".into()),
                connection: "billing".into(),
                function: "reporting.order_total".into(),
                count: 1,
            },
        ]
    );
    let writes = history
        .audit_refused_functions(AuditFilter {
            tool: Some("execute_write".into()),
            ..AuditFilter::default()
        })
        .await
        .unwrap();
    assert_eq!(writes.len(), 1);
    assert_eq!(
        (writes[0].function.as_str(), writes[0].count),
        ("pg_sleep", 1)
    );

    drop(history);
    let _ = std::fs::remove_file(&path);
}
