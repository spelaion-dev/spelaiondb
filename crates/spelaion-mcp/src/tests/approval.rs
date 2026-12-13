//! `execute_write` where a person approves each write (ADR-071, SDB-481), end to end: a test
//! app answers on the instance channel as the app the user has open would, and the statements
//! run on real databases (SQLite files, and PostgreSQL where `SPELAION_TEST_PG` is set). Most
//! tests try to get around the approval: a refused statement, another statement's fingerprint,
//! an app that goes away, a user who changes their mind while the request waits, a client that
//! cancels.

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::time::Instant;

use spelaion_core::approval::{
    ApprovalDecision, ApprovalEnd, ApprovalEvent, Approvals, PendingApproval, statement_fingerprint,
};
use spelaion_core::instance::{INSTANCE_FILE, InstanceServer};
use spelaion_store::AuditApproval;
use tokio::sync::broadcast;

use super::*;

/// The app the user has open, serving approvals, and what it is told.
struct App {
    approvals: Approvals,
    events: broadcast::Receiver<ApprovalEvent>,
}

impl App {
    fn open(user_dir: &Path) -> Self {
        let server = InstanceServer::listen(user_dir).unwrap();
        let approvals = Approvals::new();
        let events = approvals.subscribe();
        server.serve_with_approvals(|_, _| {}, approvals.clone());
        Self { approvals, events }
    }

    async fn next(&mut self) -> ApprovalEvent {
        tokio::time::timeout(Duration::from_secs(20), self.events.recv())
            .await
            .expect("an event in time")
            .unwrap()
    }

    /// The next request, as the dialog shows it, past how earlier ones ended.
    async fn arrived(&mut self) -> PendingApproval {
        loop {
            match self.next().await {
                ApprovalEvent::Arrived(pending) => return *pending,
                ApprovalEvent::Ended { .. } => {}
            }
        }
    }

    /// How the next request that stops waiting ended.
    async fn ended(&mut self) -> ApprovalEnd {
        match self.next().await {
            ApprovalEvent::Ended { end, .. } => end,
            other => panic!("expected an ending, got {other:?}"),
        }
    }

    /// Nothing reached the app.
    fn asked_nothing(&mut self) {
        loop {
            match self.events.try_recv() {
                Ok(ApprovalEvent::Arrived(pending)) => panic!("the app was asked: {pending:?}"),
                Ok(ApprovalEvent::Ended { .. }) => {}
                Err(broadcast::error::TryRecvError::Empty) => break,
                Err(other) => panic!("{other:?}"),
            }
        }
        assert!(self.approvals.list().is_empty());
    }

    fn approve(&self, pending: &PendingApproval) {
        self.approvals
            .answer(pending.id, ApprovalDecision::Approve)
            .unwrap();
    }
}

/// A personal connection that asks for approval of each write (`writes = "confirm"`), with
/// its file, and a server already running.
fn asking() -> (Personal, PathBuf) {
    let p = personal(false);
    let file = p.user_dir.join("connections/notes.toml");
    rewrite(&file, &confirm(&writable_connection(&p.db, "")));
    (p, file)
}

fn confirm(file: &str) -> String {
    file.replace("writes = \"allow\"", "writes = \"confirm\"")
}

/// The audit entry of the latest call.
fn last(user_dir: &Path) -> AuditEntry {
    app_store(user_dir).recent(1).unwrap().remove(0)
}

/// The latest call was recorded with how asking ended, and when it was asked and answered.
fn assert_asked(user_dir: &Path, approval: AuditApproval) -> AuditEntry {
    let entry = last(user_dir);
    assert_eq!(entry.tool.as_deref(), Some("execute_write"));
    assert_eq!(entry.approval, Some(approval), "{entry:?}");
    let asked = entry.approval_asked_ms.expect("when it was asked");
    let answered = entry.approval_answered_ms.expect("when it was answered");
    assert!(asked > 0 && answered >= asked, "{entry:?}");
    entry
}

/// A test app that is not ours: it listens where the instance file says, reads the request,
/// says it waits, and then does `then` with the connection and the request.
fn fake_app(user_dir: &Path, then: impl FnOnce(TcpStream, serde_json::Value) + Send + 'static) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::fs::write(
        user_dir.join(INSTANCE_FILE),
        format!("{{\"port\":{port},\"token\":\"fake-token\"}}"),
    )
    .unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        stream.write_all(b"{\"reply\":\"pending\"}\n").unwrap();
        then(stream, request);
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approved_write_runs_and_is_committed() {
    let (p, _) = asking();
    let mut app = App::open(&p.user_dir);
    let (result, pending) = tokio::join!(write(&p.server, "~/notes", INSERT), async {
        let pending = app.arrived().await;
        // Nothing runs while the person decides.
        assert_eq!(rows(&p.db), 1);
        app.approve(&pending);
        pending
    });
    assert!(!refused(&result), "{}", body(&result));
    assert!(body(&result).contains("committed"), "{}", body(&result));
    assert_eq!(rows(&p.db), 2);
    // The dialog showed the statement as it ran, and who asked.
    assert_eq!(pending.request.statement, INSERT);
    assert_eq!(pending.fingerprint, statement_fingerprint(INSERT));
    assert_eq!(pending.request.connection_id, "~/notes");
    assert_eq!(pending.request.connection_name, "Notes");
    assert_eq!(pending.request.client_name, "test");
    assert_eq!(pending.request.audit_session, p.server.state.audit_session);
    // SQLite's plan has no figure of the rows a write changes: the dialog shows none.
    assert_eq!(pending.request.estimated_rows, None);
    let entry = assert_asked(&p.user_dir, AuditApproval::Approved);
    assert_eq!(entry.decision, Decision::Executed);
    assert_eq!(entry.code, None);
    assert_eq!(entry.statement, INSERT);
}

#[tokio::test(flavor = "multi_thread")]
async fn each_source_that_asks_waits_for_the_person_and_says_so_before() {
    let p = personal(false);
    let file = p.user_dir.join("connections/notes.toml");
    let allow = writable_connection(&p.db, "");
    let mut app = App::open(&p.user_dir);
    let mut expected = 1;
    let mut approved = async |source: &str| {
        let listed = listed(&p.server).await;
        assert!(listed.contains("approves each write"), "{source}: {listed}");
        let access = p.server.begin().await;
        let state = p
            .server
            .list_connections_inner(&access)
            .await
            .unwrap()
            .structured_content
            .unwrap();
        assert_eq!(
            state["connections"][0]["access"], "write_after_approval",
            "{source}"
        );
        let (result, ()) = tokio::join!(write(&p.server, "~/notes", INSERT), async {
            let pending = app.arrived().await;
            app.approve(&pending);
        });
        assert!(!refused(&result), "{source}: {}", body(&result));
        expected += 1;
        assert_eq!(rows(&p.db), expected, "{source}");
        assert_asked(&p.user_dir, AuditApproval::Approved);
    };

    // The connection asks.
    rewrite(&file, &confirm(&allow));
    approved("the connection").await;
    // Its type asks.
    std::fs::write(
        p.user_dir.join("connection-types.toml"),
        "schema_version = 1\n[types.ledger]\nconfirm_agent_writes = true\n",
    )
    .unwrap();
    rewrite(&file, &writable_connection(&p.db, "env = \"ledger\""));
    approved("the type").await;
    // The user asks, on a running server.
    std::fs::remove_file(p.user_dir.join("connection-types.toml")).unwrap();
    rewrite(&file, &allow);
    app_store(&p.user_dir).set_mcp_approval(true).unwrap();
    approved("the user").await;

    // Nothing asking: it runs unattended, and nobody is asked.
    app_store(&p.user_dir).set_mcp_approval(false).unwrap();
    let done = write(&p.server, "~/notes", INSERT).await;
    assert!(!refused(&done), "{}", body(&done));
    assert_eq!(rows(&p.db), expected + 1);
    assert_eq!(last(&p.user_dir).approval, None);
    app.asked_nothing();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denied_write_changes_nothing_and_returns_the_note() {
    let (p, _) = asking();
    let mut app = App::open(&p.user_dir);
    let (result, ()) = tokio::join!(write(&p.server, "~/notes", INSERT), async {
        let pending = app.arrived().await;
        app.approvals
            .answer(
                pending.id,
                ApprovalDecision::Deny {
                    note: Some("use the archive table".into()),
                },
            )
            .unwrap();
    });
    assert_eq!(code(&result), ("approval_denied".into(), false));
    assert!(
        body(&result).contains("denied") && body(&result).contains("use the archive table"),
        "{}",
        body(&result)
    );
    assert_eq!(rows(&p.db), 1);
    let entry = assert_asked(&p.user_dir, AuditApproval::Denied);
    assert_eq!(entry.decision, Decision::Rejected);
    assert_eq!(entry.code, Some(FailureCode::ApprovalDenied));
    assert!(
        entry
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("use the archive table")),
        "{entry:?}"
    );

    // Without a note.
    let (result, ()) = tokio::join!(write(&p.server, "~/notes", INSERT), async {
        let pending = app.arrived().await;
        app.approvals
            .answer(pending.id, ApprovalDecision::Deny { note: None })
            .unwrap();
    });
    assert_eq!(code(&result), ("approval_denied".into(), false));
    assert_eq!(rows(&p.db), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_app_to_ask_the_refusal_is_immediate() {
    let (p, _) = asking();
    let started = Instant::now();
    let result = write(&p.server, "~/notes", INSERT).await;
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(code(&result), ("approval_unavailable".into(), false));
    assert!(
        body(&result).contains("SpelaionDB is not open"),
        "{}",
        body(&result)
    );
    assert_eq!(rows(&p.db), 1);
    let entry = assert_asked(&p.user_dir, AuditApproval::NoApp);
    assert_eq!(entry.code, Some(FailureCode::ApprovalUnavailable));

    // An app that serves no approvals (one older than them) refuses at once as well.
    InstanceServer::listen(&p.user_dir)
        .unwrap()
        .serve(|_, _| {});
    let started = Instant::now();
    let result = write(&p.server, "~/notes", INSERT).await;
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(code(&result), ("approval_unavailable".into(), false));
    assert_eq!(rows(&p.db), 1);
    assert_asked(&p.user_dir, AuditApproval::Refused);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_answer_in_time_refuses_and_withdraws_the_request() {
    let (p, _) = asking();
    app_store(&p.user_dir).set_mcp_approval_wait(10).unwrap();
    let mut app = App::open(&p.user_dir);
    let started = Instant::now();
    let (result, ()) = tokio::join!(write(&p.server, "~/notes", INSERT), async {
        app.arrived().await;
    });
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(9) && waited < Duration::from_secs(20),
        "{waited:?}"
    );
    assert_eq!(code(&result), ("approval_timed_out".into(), false));
    assert!(body(&result).contains("in time"), "{}", body(&result));
    assert_eq!(rows(&p.db), 1);
    // The app hears that the agent stopped waiting, and nothing is left to answer.
    assert_eq!(app.ended().await, ApprovalEnd::Withdrawn);
    assert!(app.approvals.list().is_empty());
    let entry = assert_asked(&p.user_dir, AuditApproval::NoAnswer);
    assert_eq!(entry.code, Some(FailureCode::ApprovalTimedOut));
    let (asked, answered) = (
        entry.approval_asked_ms.unwrap(),
        entry.approval_answered_ms.unwrap(),
    );
    assert!(answered - asked >= 9_000, "{asked} {answered}");
}

/// ADR-071, point 4: a statement a barrier refuses is refused at once, and the person is never
/// asked about it.
#[tokio::test(flavor = "multi_thread")]
async fn a_statement_the_barriers_refuse_never_reaches_the_app() {
    let (p, _) = asking();
    let mut app = App::open(&p.user_dir);
    for sql in [
        "drop table notes",
        "delete from notes",
        "insert into notes (body) values ('a'); insert into notes (body) values ('b')",
        "begin",
        "attach database 'other.db' as other",
        "select * from notes",
    ] {
        let result = write(&p.server, "~/notes", sql).await;
        assert_eq!(code(&result), ("refused_by_guard".into(), false), "{sql}");
        let entry = last(&p.user_dir);
        assert_eq!(entry.code, Some(FailureCode::RefusedByGuard), "{sql}");
        assert_eq!(entry.approval, None, "{sql}");
        assert_eq!(entry.approval_asked_ms, None, "{sql}");
    }
    app.asked_nothing();
    assert_eq!(rows(&p.db), 1);
}

/// ADR-071, point 7: an answer is a yes only for the statement the server holds.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_with_another_statements_fingerprint_runs_nothing() {
    let (p, _) = asking();
    fake_app(&p.user_dir, |mut stream, request| {
        let answer = serde_json::json!({
            "reply": "approved",
            "request_id": request["request_id"],
            "fingerprint": statement_fingerprint("delete from notes where id = 1"),
        });
        stream.write_all(format!("{answer}\n").as_bytes()).unwrap();
    });
    let result = write(&p.server, "~/notes", INSERT).await;
    assert_eq!(code(&result), ("approval_unavailable".into(), false));
    assert_eq!(rows(&p.db), 1);
    assert_asked(&p.user_dir, AuditApproval::UnreadableAnswer);

    // Nor does an answer that carries a statement of its own.
    fake_app(&p.user_dir, |mut stream, request| {
        let answer = serde_json::json!({
            "reply": "approved",
            "request_id": request["request_id"],
            "fingerprint": statement_fingerprint(INSERT),
            "statement": "delete from notes",
        });
        stream.write_all(format!("{answer}\n").as_bytes()).unwrap();
    });
    let result = write(&p.server, "~/notes", INSERT).await;
    assert_eq!(code(&result), ("approval_unavailable".into(), false));
    assert_eq!(rows(&p.db), 1);
    assert_asked(&p.user_dir, AuditApproval::UnreadableAnswer);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_app_closing_while_the_write_waits_runs_nothing() {
    let (p, _) = asking();
    fake_app(&p.user_dir, |stream, _| {
        std::thread::sleep(Duration::from_millis(200));
        stream.shutdown(std::net::Shutdown::Both).unwrap();
    });
    let result = write(&p.server, "~/notes", INSERT).await;
    assert_eq!(code(&result), ("approval_unavailable".into(), false));
    assert!(body(&result).contains("closed"), "{}", body(&result));
    assert_eq!(rows(&p.db), 1);
    assert_asked(&p.user_dir, AuditApproval::Lost);
}

/// ADR-071, point 7: every check runs again after the click, so what the user changed while
/// the request waited wins over the approval.
#[tokio::test(flavor = "multi_thread")]
async fn what_the_user_changes_while_the_request_waits_wins_over_the_approval() {
    let (p, file) = asking();
    let mut app = App::open(&p.user_dir);
    let asks = confirm(&writable_connection(&p.db, ""));
    let cases: [(&str, &str, FailureCode); 4] = [
        ("every agent read-only", "read_only", FailureCode::ReadOnly),
        ("hidden", "not_exposed", FailureCode::NotExposed),
        ("writes denied", "read_only", FailureCode::ReadOnly),
        ("restricted", "read_only", FailureCode::ReadOnly),
    ];
    for (change, expected, recorded) in cases {
        let (result, ()) = tokio::join!(write(&p.server, "~/notes", INSERT), async {
            let pending = app.arrived().await;
            match change {
                "every agent read-only" => {
                    app_store(&p.user_dir).set_mcp_read_only(true).unwrap();
                }
                "hidden" => rewrite(&file, &asks.replace("exposed = true", "exposed = false")),
                "writes denied" => {
                    rewrite(
                        &file,
                        &asks.replace("writes = \"confirm\"", "writes = \"deny\""),
                    );
                }
                "restricted" => app_store(&p.user_dir)
                    .set_mcp_connection_read_only("", "~/notes", true)
                    .unwrap(),
                other => panic!("{other}"),
            }
            app.approve(&pending);
        });
        assert_eq!(code(&result), (expected.into(), false), "{change}");
        assert_eq!(rows(&p.db), 1, "{change}");
        let entry = assert_asked(&p.user_dir, AuditApproval::Approved);
        assert_eq!(entry.decision, Decision::Rejected, "{change}");
        assert_eq!(entry.code, Some(recorded), "{change}");
        // Put back.
        app_store(&p.user_dir).set_mcp_read_only(false).unwrap();
        app_store(&p.user_dir)
            .set_mcp_connection_read_only("", "~/notes", false)
            .unwrap();
        rewrite(&file, &asks);
    }
    // And with nothing changed, the same approval runs.
    let (result, ()) = tokio::join!(write(&p.server, "~/notes", INSERT), async {
        let pending = app.arrived().await;
        app.approve(&pending);
    });
    assert!(!refused(&result), "{}", body(&result));
    assert_eq!(rows(&p.db), 2);
}

/// ADR-071, point 6: a client that cancels its call withdraws the request, and an approval
/// that comes after it runs nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_call_withdraws_its_request() {
    let (p, _) = asking();
    let mut app = App::open(&p.user_dir);
    let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
    let cancelled = async {
        let _ = cancelled.await;
    };
    let call = call("execute_write");
    let (result, ()) = tokio::join!(p.server.write(&call, "~/notes", INSERT, cancelled), async {
        let pending = app.arrived().await;
        cancel.send(()).unwrap();
        assert_eq!(app.ended().await, ApprovalEnd::Withdrawn);
        // The person's click arrives too late: it has nowhere to land.
        assert!(
            app.approvals
                .answer(pending.id, ApprovalDecision::Approve)
                .is_err()
        );
    });
    let result = result.unwrap();
    assert_eq!(code(&result), ("cancelled".into(), true));
    assert!(body(&result).contains("withdrawn"), "{}", body(&result));
    assert_eq!(rows(&p.db), 1);
    let entry = assert_asked(&p.user_dir, AuditApproval::Withdrawn);
    assert_eq!(entry.code, Some(FailureCode::Cancelled));
    assert!(app.approvals.list().is_empty());
}

/// The same on a database server: an approved write is committed, a denied one changes
/// nothing, each in a session opened only after the answer.
#[tokio::test(flavor = "multi_thread")]
async fn on_postgresql_an_approved_write_is_committed_and_a_denied_one_is_not() {
    let Ok(address) = std::env::var("SPELAION_TEST_PG") else {
        eprintln!("SPELAION_TEST_PG not set: approved writes not tested on PostgreSQL");
        return;
    };
    let (host, port) = address.rsplit_once(':').unwrap();
    let user_dir = temp("approval-pg");
    std::fs::create_dir_all(user_dir.join("connections")).unwrap();
    let tag = format!("sdb481-{}", std::process::id());
    std::fs::write(
        user_dir.join("connections/pg.toml"),
        confirm(&postgres_connection(host, Some(port), &tag, "", true)),
    )
    .unwrap();
    std::fs::write(
        user_dir.join("connections/admin.toml"),
        postgres_connection(host, Some(port), &format!("{tag}-admin"), "", false),
    )
    .unwrap();
    let server = server(None, &user_dir, false);
    let admin = admin_connection(&server, "admin", &user_dir).await;
    let table = format!("approval_probe_{}", std::process::id());
    admin_run(&admin, &format!("drop table if exists {table}")).await;
    admin_run(&admin, &format!("create table {table} (id int)")).await;
    let mut app = App::open(&user_dir);
    cleaning_up(
        async {
            let insert = format!("insert into {table} values (1)");
            let (result, ()) = tokio::join!(write(&server, "~/pg", &insert), async {
                let pending = app.arrived().await;
                // The figure the dialog shows, from the estimated plan on the read session
                // (ADR-071, point 9's note): one row.
                assert_eq!(pending.request.estimated_rows, Some(1));
                // No session of the agent's writes is open while the person decides.
                assert!(
                    !server
                        .state
                        .sessions
                        .lock()
                        .await
                        .contains_key(&("~/pg".to_string(), Use::Write))
                );
                app.approve(&pending);
            });
            assert!(!refused(&result), "{}", body(&result));
            assert_asked(&user_dir, AuditApproval::Approved);

            let insert = format!("insert into {table} values (2)");
            let (result, ()) = tokio::join!(write(&server, "~/pg", &insert), async {
                let pending = app.arrived().await;
                app.approvals
                    .answer(pending.id, ApprovalDecision::Deny { note: None })
                    .unwrap();
            });
            assert_eq!(code(&result), ("approval_denied".into(), false));
            assert_asked(&user_dir, AuditApproval::Denied);

            // A plan that fails (no such table) leaves the dialog without a figure, and the
            // person is asked all the same.
            let missing = format!("insert into {table}_missing values (3)");
            let (result, ()) = tokio::join!(write(&server, "~/pg", &missing), async {
                let pending = app.arrived().await;
                assert_eq!(pending.request.estimated_rows, None);
                app.approvals
                    .answer(pending.id, ApprovalDecision::Deny { note: None })
                    .unwrap();
            });
            assert_eq!(code(&result), ("approval_denied".into(), false));

            let count = read_value(&server, "~/pg", &format!("select count(*) from {table}")).await;
            assert_eq!(count.to_string().trim_matches('"'), "1");
            let ids = read_value(&server, "~/pg", &format!("select max(id) from {table}")).await;
            assert_eq!(ids.to_string().trim_matches('"'), "1");
        },
        || async { admin_run(&admin, &format!("drop table if exists {table}")).await },
    )
    .await;
}
