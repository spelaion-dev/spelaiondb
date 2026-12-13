use super::*;
use crate::instance::{InstanceServer, hand_over};
use std::io::{BufRead as _, BufReader};
use std::net::TcpListener;
use std::path::PathBuf;

const STATEMENT: &str = "UPDATE orders SET status = 'shipped' WHERE id = 42";

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("spelaion-approval-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn request(statement: &str) -> ApprovalRequest {
    ApprovalRequest {
        statement: statement.to_string(),
        connection_id: "shop".into(),
        connection_name: "Shop".into(),
        connection_type: "Production".into(),
        engine: "postgres".into(),
        workspace: Some("C:/work/shop".into()),
        client_name: "Some client".into(),
        audit_session: "session-1".into(),
        estimated_rows: Some(42),
    }
}

/// An app that serves approvals for `user_dir`, and its events.
fn app(user_dir: &Path) -> (Approvals, broadcast::Receiver<ApprovalEvent>, PathBuf) {
    let server = InstanceServer::listen(user_dir).unwrap();
    let file = server.file().to_path_buf();
    let approvals = Approvals::new();
    let events = approvals.subscribe();
    server.serve_with_approvals(|_, _| {}, approvals.clone());
    (approvals, events, file)
}

async fn next(events: &mut broadcast::Receiver<ApprovalEvent>) -> ApprovalEvent {
    tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("an event in time")
        .unwrap()
}

async fn arrived(events: &mut broadcast::Receiver<ApprovalEvent>) -> PendingApproval {
    match next(events).await {
        ApprovalEvent::Arrived(pending) => *pending,
        other => panic!("expected an arrival, got {other:?}"),
    }
}

fn ask(
    user_dir: &Path,
    statement: &str,
    wait: Duration,
) -> tokio::task::JoinHandle<ApprovalOutcome> {
    let user_dir = user_dir.to_path_buf();
    let request = request(statement);
    tokio::spawn(async move { ask_approval(&user_dir, request, wait).await })
}

async fn outcome(task: tokio::task::JoinHandle<ApprovalOutcome>) -> ApprovalOutcome {
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("an outcome in time")
        .unwrap()
}

/// The estimate of the rows a write changes travels with the request (ADR-071, point 9's note),
/// and a request from a server that does not send it reads as having none.
#[test]
fn a_request_carries_its_estimate_and_one_without_it_has_none() {
    let sent = serde_json::to_value(request(STATEMENT)).unwrap();
    assert_eq!(sent["estimated_rows"], 42);
    let mut older = sent.clone();
    older.as_object_mut().unwrap().remove("estimated_rows");
    let read: ApprovalRequest = serde_json::from_value(older).unwrap();
    assert_eq!(read.estimated_rows, None);
    assert_eq!(read.statement, STATEMENT);
}

fn instance_file(path: &Path) -> InstanceFile {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approval_comes_back_for_the_statement_that_was_sent() {
    let user_dir = dir("approved");
    let (approvals, mut events, _) = app(&user_dir);
    let task = ask(&user_dir, STATEMENT, Duration::from_secs(30));
    let pending = arrived(&mut events).await;
    assert_eq!(pending.request, request(STATEMENT));
    assert_eq!(pending.fingerprint, statement_fingerprint(STATEMENT));
    // What the dialog says beside the text is the app's own reading of it.
    assert_eq!(
        pending.summary,
        WriteSummary {
            kind: Some("UPDATE".into()),
            target: Some("orders".into())
        }
    );
    assert_eq!(approvals.list(), vec![pending.clone()]);
    assert_eq!(approvals.state(pending.id), Some(ApprovalState::Pending));
    approvals
        .answer(pending.id, ApprovalDecision::Approve)
        .unwrap();
    let ApprovalOutcome::Approved(approval) = outcome(task).await else {
        panic!("approved");
    };
    assert!(approval.covers(STATEMENT));
    assert!(!approval.covers(&format!("{STATEMENT} ")));
    assert_eq!(approval.fingerprint(), statement_fingerprint(STATEMENT));
    assert_eq!(
        next(&mut events).await,
        ApprovalEvent::Ended {
            id: pending.id,
            end: ApprovalEnd::Approved
        }
    );
    assert!(approvals.list().is_empty());
    assert_eq!(
        approvals.state(pending.id),
        Some(ApprovalState::Ended(ApprovalEnd::Approved))
    );
    // A second answer changes nothing.
    assert_eq!(
        approvals.answer(pending.id, ApprovalDecision::Approve),
        Err(AnswerError::NotPending)
    );
    let _ = std::fs::remove_dir_all(&user_dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denial_carries_its_note_back() {
    let user_dir = dir("denied");
    let (approvals, mut events, _) = app(&user_dir);
    let task = ask(&user_dir, STATEMENT, Duration::from_secs(30));
    let pending = arrived(&mut events).await;
    let long = "x".repeat(MAX_NOTE + 50);
    approvals
        .answer(
            pending.id,
            ApprovalDecision::Deny {
                note: Some(format!("  Add a WHERE on the customer too {long}")),
            },
        )
        .unwrap();
    let ApprovalOutcome::Denied { note: Some(note) } = outcome(task).await else {
        panic!("denied with a note");
    };
    assert!(note.starts_with("Add a WHERE on the customer too"));
    assert_eq!(note.chars().count(), MAX_NOTE);
    // And without one.
    let task = ask(&user_dir, STATEMENT, Duration::from_secs(30));
    let _ = next(&mut events).await; // the first one's ending
    let pending = arrived(&mut events).await;
    approvals
        .answer(pending.id, ApprovalDecision::Deny { note: None })
        .unwrap();
    assert_eq!(outcome(task).await, ApprovalOutcome::Denied { note: None });
    let _ = std::fs::remove_dir_all(&user_dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_to_ask_without_a_file_or_anyone_listening() {
    let user_dir = dir("nobody");
    assert_eq!(
        outcome(ask(&user_dir, STATEMENT, Duration::from_secs(30))).await,
        ApprovalOutcome::NobodyToAsk(NobodyToAsk::NoApp)
    );
    let gone = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = gone.local_addr().unwrap().port();
    drop(gone);
    std::fs::write(
        user_dir.join(INSTANCE_FILE),
        format!("{{\"port\":{port},\"token\":\"t\"}}"),
    )
    .unwrap();
    let started = Instant::now();
    assert_eq!(
        outcome(ask(&user_dir, STATEMENT, Duration::from_secs(30))).await,
        ApprovalOutcome::NobodyToAsk(NobodyToAsk::NoApp)
    );
    assert!(started.elapsed() < Duration::from_secs(5), "at once");
    let _ = std::fs::remove_dir_all(&user_dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_token_is_refused_and_nothing_waits() {
    let user_dir = dir("token");
    let (approvals, _, file) = app(&user_dir);
    let mut written = instance_file(&file);
    written.token.push('x');
    std::fs::write(&file, serde_json::to_string(&written).unwrap()).unwrap();
    assert_eq!(
        outcome(ask(&user_dir, STATEMENT, Duration::from_secs(30))).await,
        ApprovalOutcome::NobodyToAsk(NobodyToAsk::Refused)
    );
    written.token.clear();
    std::fs::write(&file, serde_json::to_string(&written).unwrap()).unwrap();
    assert_eq!(
        outcome(ask(&user_dir, STATEMENT, Duration::from_secs(30))).await,
        ApprovalOutcome::NobodyToAsk(NobodyToAsk::Refused)
    );
    assert!(approvals.list().is_empty());
    let _ = std::fs::remove_dir_all(&user_dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_that_serves_no_approvals_or_another_version_says_no() {
    // An app without a board (today's desktop, or one that cannot show a dialog).
    let user_dir = dir("version");
    let server = InstanceServer::listen(&user_dir).unwrap();
    let file = instance_file(server.file());
    server.serve(|_, _| {});
    assert_eq!(
        outcome(ask(&user_dir, STATEMENT, Duration::from_secs(30))).await,
        ApprovalOutcome::NobodyToAsk(NobodyToAsk::Refused)
    );
    // An app with a board, asked in a version it does not know, or a kind it does not know.
    let other = dir("version-board");
    let (approvals, _, path) = app(&other);
    let file_b = instance_file(&path);
    for (kind, version) in [(KIND, PROTOCOL_VERSION + 1), (KIND, 0), ("approval2", 1)] {
        let message = WireRequest {
            kind: kind.to_string(),
            version,
            token: file_b.token.clone(),
            request_id: "r".into(),
            deadline_unix_ms: unix_ms(SystemTime::now() + Duration::from_secs(30)),
            request: request(STATEMENT),
        };
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, file_b.port)).unwrap();
        let mut line = serde_json::to_string(&message).unwrap();
        line.push('\n');
        stream.write_all(line.as_bytes()).unwrap();
        let mut answer = String::new();
        BufReader::new(stream).read_line(&mut answer).unwrap();
        assert_eq!(answer.trim(), "no", "{kind} {version}");
    }
    assert!(approvals.list().is_empty());
    // An app older than approvals reads the message as a handover it cannot parse: `no`.
    let old = WireRequest {
        kind: KIND.into(),
        version: PROTOCOL_VERSION,
        token: file.token,
        request_id: "r".into(),
        deadline_unix_ms: 0,
        request: request(STATEMENT),
    };
    let value = serde_json::to_value(&old).unwrap();
    assert!(value.get("cwd").is_none() && value.get("args").is_none());
    let _ = std::fs::remove_dir_all(&user_dir);
    let _ = std::fs::remove_dir_all(&other);
}

/// A fake app for `user_dir`: it takes one request and answers with `replies`, line by line,
/// then keeps the connection open for `hold`.
fn fake_app(
    user_dir: &Path,
    replies: impl FnOnce(&WireRequest) -> Vec<String> + Send + 'static,
    hold: Duration,
) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::fs::write(
        user_dir.join(INSTANCE_FILE),
        format!("{{\"port\":{port},\"token\":\"secret\"}}"),
    )
    .unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let wire: WireRequest = serde_json::from_str(&line).unwrap();
        assert_eq!(wire.token, "secret");
        for reply in replies(&wire) {
            stream.write_all(reply.as_bytes()).unwrap();
            stream.write_all(b"\n").unwrap();
        }
        std::thread::sleep(hold);
    });
}

/// What a fake app answers to a request.
type Replies = dyn FnOnce(&WireRequest) -> Vec<String> + Send;

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_for_another_request_or_statement_is_never_a_yes() {
    let fingerprint = statement_fingerprint(STATEMENT);
    let forged: Vec<Box<Replies>> = vec![
        // Another request's id.
        Box::new(|_| {
            vec![
                r#"{"reply":"pending"}"#.into(),
                format!(
                    r#"{{"reply":"approved","request_id":"other","fingerprint":"{}"}}"#,
                    statement_fingerprint(STATEMENT)
                ),
            ]
        }),
        // Another statement's fingerprint.
        Box::new(|wire| {
            vec![
                r#"{"reply":"pending"}"#.into(),
                format!(
                    r#"{{"reply":"approved","request_id":"{}","fingerprint":"{}"}}"#,
                    wire.request_id,
                    statement_fingerprint("DELETE FROM orders")
                ),
            ]
        }),
        // SQL from the app: refused, whatever else it says.
        Box::new(move |wire| {
            vec![
                r#"{"reply":"pending"}"#.into(),
                format!(
                    r#"{{"reply":"approved","request_id":"{}","fingerprint":"{fingerprint}","statement":"DROP TABLE orders"}}"#,
                    wire.request_id,
                ),
            ]
        }),
        // An answer before the request was even shown.
        Box::new(|wire| {
            vec![format!(
                r#"{{"reply":"approved","request_id":"{}","fingerprint":"{}"}}"#,
                wire.request_id,
                statement_fingerprint(STATEMENT)
            )]
        }),
        // Not JSON at all.
        Box::new(|_| vec![r#"{"reply":"pending"}"#.into(), "yes".into()]),
    ];
    for (n, replies) in forged.into_iter().enumerate() {
        let user_dir = dir(&format!("forged-{n}"));
        fake_app(&user_dir, replies, Duration::from_secs(2));
        assert_eq!(
            outcome(ask(&user_dir, STATEMENT, Duration::from_secs(30))).await,
            ApprovalOutcome::NobodyToAsk(NobodyToAsk::UnreadableAnswer),
            "forged answer {n}"
        );
        let _ = std::fs::remove_dir_all(&user_dir);
    }
    // On the app's side, an id that is not pending changes nothing.
    let approvals = Approvals::new();
    assert_eq!(
        approvals.answer(ApprovalId(7), ApprovalDecision::Approve),
        Err(AnswerError::NotPending)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_gone_mid_wait_is_nobody_to_ask() {
    let user_dir = dir("gone");
    fake_app(
        &user_dir,
        |_| vec![r#"{"reply":"pending"}"#.into()],
        Duration::from_millis(200),
    );
    let started = Instant::now();
    assert_eq!(
        outcome(ask(&user_dir, STATEMENT, Duration::from_secs(30))).await,
        ApprovalOutcome::NobodyToAsk(NobodyToAsk::Lost)
    );
    assert!(started.elapsed() < Duration::from_secs(5), "at once");
    let _ = std::fs::remove_dir_all(&user_dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_answer_in_time_and_a_late_answer_changes_nothing() {
    let user_dir = dir("late");
    let (approvals, mut events, _) = app(&user_dir);
    let task = ask(&user_dir, STATEMENT, Duration::from_millis(400));
    let pending = arrived(&mut events).await;
    assert_eq!(outcome(task).await, ApprovalOutcome::NoAnswerInTime);
    // The server stopped waiting: the request goes.
    let ApprovalEvent::Ended { id, end } = next(&mut events).await else {
        panic!("ended");
    };
    assert_eq!(id, pending.id);
    assert!(matches!(end, ApprovalEnd::Withdrawn | ApprovalEnd::Expired));
    assert!(approvals.list().is_empty());
    assert_eq!(
        approvals.answer(pending.id, ApprovalDecision::Approve),
        Err(AnswerError::NotPending)
    );
    let _ = std::fs::remove_dir_all(&user_dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_after_the_deadline_expires_the_request_and_sends_nothing() {
    // A server that keeps its connection open past the deadline.
    let user_dir = dir("deadline");
    let (approvals, mut events, path) = app(&user_dir);
    let file = instance_file(&path);
    let message = WireRequest {
        kind: KIND.into(),
        version: PROTOCOL_VERSION,
        token: file.token,
        request_id: "r1".into(),
        deadline_unix_ms: unix_ms(SystemTime::now() + Duration::from_millis(200)),
        request: request(STATEMENT),
    };
    let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, file.port)).unwrap();
    let mut line = serde_json::to_string(&message).unwrap();
    line.push('\n');
    (&stream).write_all(line.as_bytes()).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut ack = String::new();
    reader.read_line(&mut ack).unwrap();
    assert_eq!(ack.trim(), r#"{"reply":"pending"}"#);
    let pending = arrived(&mut events).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        approvals.answer(pending.id, ApprovalDecision::Approve),
        Err(AnswerError::Expired)
    );
    assert_eq!(
        next(&mut events).await,
        ApprovalEvent::Ended {
            id: pending.id,
            end: ApprovalEnd::Expired
        }
    );
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut rest = String::new();
    let _ = reader.read_line(&mut rest);
    assert_eq!(rest, "", "no answer was sent");
    let _ = std::fs::remove_dir_all(&user_dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawn_request_goes_and_its_answer_changes_nothing() {
    let user_dir = dir("withdrawn");
    let (approvals, mut events, _) = app(&user_dir);
    let task = ask(&user_dir, STATEMENT, Duration::from_secs(30));
    let pending = arrived(&mut events).await;
    // The server stops waiting (the client cancelled the call).
    task.abort();
    assert_eq!(
        next(&mut events).await,
        ApprovalEvent::Ended {
            id: pending.id,
            end: ApprovalEnd::Withdrawn
        }
    );
    assert!(approvals.list().is_empty());
    assert_eq!(
        approvals.answer(pending.id, ApprovalDecision::Approve),
        Err(AnswerError::NotPending)
    );
    assert_eq!(
        approvals.state(pending.id),
        Some(ApprovalState::Ended(ApprovalEnd::Withdrawn))
    );
    let _ = std::fs::remove_dir_all(&user_dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn beyond_the_cap_a_request_is_refused_at_once_oldest_first() {
    let user_dir = dir("cap");
    let (approvals, mut events, _) = app(&user_dir);
    let mut tasks = Vec::new();
    for n in 0..MAX_PENDING {
        tasks.push(ask(
            &user_dir,
            &format!("UPDATE t SET a = {n} WHERE id = 1"),
            Duration::from_secs(30),
        ));
        // One at a time, so the order is known.
        arrived(&mut events).await;
    }
    let listed = approvals.list();
    assert_eq!(listed.len(), MAX_PENDING);
    for (n, pending) in listed.iter().enumerate() {
        assert_eq!(
            pending.request.statement,
            format!("UPDATE t SET a = {n} WHERE id = 1")
        );
    }
    let started = Instant::now();
    assert_eq!(
        outcome(ask(&user_dir, STATEMENT, Duration::from_secs(30))).await,
        ApprovalOutcome::NobodyToAsk(NobodyToAsk::TooManyWaiting)
    );
    assert!(started.elapsed() < Duration::from_secs(5), "at once");
    assert_eq!(approvals.list().len(), MAX_PENDING);
    // Once one is answered there is room again.
    approvals
        .answer(listed[0].id, ApprovalDecision::Deny { note: None })
        .unwrap();
    assert_eq!(
        outcome(tasks.remove(0)).await,
        ApprovalOutcome::Denied { note: None }
    );
    let _ = next(&mut events).await;
    let task = ask(&user_dir, STATEMENT, Duration::from_secs(30));
    assert_eq!(arrived(&mut events).await.request.statement, STATEMENT);
    task.abort();
    for task in tasks {
        task.abort();
    }
    let _ = std::fs::remove_dir_all(&user_dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_launch_is_handed_over_while_a_request_waits() {
    let user_dir = dir("handover");
    let server = InstanceServer::listen(&user_dir).unwrap();
    let approvals = Approvals::new();
    let mut events = approvals.subscribe();
    let (tx, rx) = std::sync::mpsc::channel();
    server.serve_with_approvals(move |args, _| tx.send(args).unwrap(), approvals.clone());
    let task = ask(&user_dir, STATEMENT, Duration::from_secs(30));
    let pending = arrived(&mut events).await;
    let handed = {
        let user_dir = user_dir.clone();
        tokio::task::spawn_blocking(move || hand_over(&user_dir, &["b.sql".into()], Path::new("/")))
            .await
            .unwrap()
    };
    assert!(handed);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        vec!["b.sql".to_string()]
    );
    // The request still waits, and is still answered.
    assert_eq!(approvals.list(), vec![pending.clone()]);
    approvals
        .answer(pending.id, ApprovalDecision::Approve)
        .unwrap();
    assert!(matches!(outcome(task).await, ApprovalOutcome::Approved(_)));
    let _ = std::fs::remove_dir_all(&user_dir);
}
