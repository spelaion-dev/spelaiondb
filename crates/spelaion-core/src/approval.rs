//! A person approves an agent's write in the app (ADR-071, points 5, 6, 10 and 11): the
//! exchange between `spelaiondb mcp` and the app the user has open.
//!
//! It travels over the channel of [`crate::instance`]: the server reads `desktop-instance.json`
//! in its personal folder, connects to the app's port on 127.0.0.1 and sends one line of JSON
//! with the token, the kind `"approval"`, the protocol version and the request. The app answers
//! on that same connection: first `pending` (or `busy`, beyond [`MAX_PENDING`]), then, once a
//! person decides, approved or denied with the fingerprint of the statement it showed. The
//! answer carries no SQL: whoever holds the token can at most say yes to what an agent asked.
//!
//! - Server side: [`ask_approval`] ends in exactly one [`ApprovalOutcome`]. Dropping its future
//!   withdraws the request: the connection closes and the app sees it go.
//! - App side: [`Approvals`] holds the pending requests, oldest first, in memory only (the
//!   statement is written nowhere), and is what the adapter lists, answers and listens to. A
//!   request's lifecycle is [`ApprovalState`], moved only by [`Approvals`]' one transition.
//!
//! Anything that is not a well-formed answer for this request is never taken for a yes: an
//! older app answers `no` to a message it does not know, and the server reads that as nobody
//! to ask.

use std::collections::VecDeque;
use std::io::{BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use spelaion_store::AuditApproval;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::broadcast;

use crate::instance::{INSTANCE_FILE, InstanceFile, TIMEOUT};

mod summary;
pub use summary::{WriteSummary, summarize};

/// The message kind that tells an approval apart from a second launch's handover.
pub(crate) const KIND: &str = "approval";
/// The version of the approval messages. An app that does not know it answers `no`.
pub const PROTOCOL_VERSION: u32 = 1;
/// How many requests may wait for a person at once; beyond it a new one is refused at once.
pub const MAX_PENDING: usize = 5;
/// The longest a request may wait, whatever its deadline says (ADR-071 point 6: 10 minutes).
pub const MAX_WAIT: Duration = Duration::from_secs(10 * 60);
/// The longest note a denial carries back to the agent, in characters.
pub const MAX_NOTE: usize = 500;
/// How much later than the deadline the app lets a request go, so that the server, which waits
/// exactly until the deadline, reports "no answer in time" and not a dropped connection.
const EXPIRY_GRACE: Duration = Duration::from_secs(1);
/// The longest answer line the server reads: a fingerprint, an id and a note.
const MAX_ANSWER: u64 = 8 * 1024;

/// What the dialog shows, as `spelaiondb mcp` sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    /// The whole statement, as it will run.
    pub statement: String,
    pub connection_id: String,
    pub connection_name: String,
    /// The connection type's name, for its badge.
    pub connection_type: String,
    /// The connection's engine, as its file names it (`postgres`, `sqlite`…): the dialect the
    /// app reads the statement with for the dialog's summary ([`summarize`]). Empty from a
    /// server that does not send it: the summary then says it could not read the statement.
    #[serde(default)]
    pub engine: String,
    /// The workspace folder the server runs for, if it has one.
    pub workspace: Option<String>,
    /// The client's name, as the client says it.
    pub client_name: String,
    /// The server's audit session, so the dialog and the audit can be matched.
    pub audit_session: String,
    /// How many rows the write would change, as the engine's estimated plan says
    /// ([`crate::plan::estimate_write_rows`], ADR-071 point 9's note): shown as an estimate,
    /// never as a count. Only PostgreSQL and SQL Server have it, and `None` whenever the plan
    /// could not be had in time; it decides nothing. A server that does not send it, or an app
    /// that does not know it, does without it.
    #[serde(default)]
    pub estimated_rows: Option<u64>,
}

/// The fingerprint of a statement: what the app answers about and what the server checks.
pub fn statement_fingerprint(statement: &str) -> String {
    let digest = Sha256::digest(statement.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

// ---------------------------------------------------------------------------------------------
// The wire.

/// Server to app: the one line that asks.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct WireRequest {
    pub(crate) kind: String,
    pub(crate) version: u32,
    pub(crate) token: String,
    /// The server's id for this request; the answer must name it.
    pub(crate) request_id: String,
    /// Milliseconds since the Unix epoch.
    pub(crate) deadline_unix_ms: u64,
    pub(crate) request: ApprovalRequest,
}

/// App to server: what the app says on the request's connection. Never SQL (ADR-071 point 5):
/// a reply with any other field is refused.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case", deny_unknown_fields)]
enum WireReply {
    /// The request waits for a person.
    Pending,
    /// Too many requests wait already.
    Busy,
    Approved {
        request_id: String,
        fingerprint: String,
    },
    Denied {
        request_id: String,
        fingerprint: String,
        note: Option<String>,
    },
}

fn unix_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn short_note(note: Option<String>) -> Option<String> {
    note.map(|note| note.trim().chars().take(MAX_NOTE).collect::<String>())
        .filter(|note| !note.is_empty())
}

// ---------------------------------------------------------------------------------------------
// The server's side.

/// How asking ended, exactly one of these.
#[derive(Debug, PartialEq, Eq)]
pub enum ApprovalOutcome {
    /// A person approved this statement.
    Approved(WriteApproval),
    /// A person denied it, maybe with a note for the agent.
    Denied { note: Option<String> },
    /// Nobody could be asked, and nothing waits.
    NobodyToAsk(NobodyToAsk),
    /// The deadline passed; the request was withdrawn.
    NoAnswerInTime,
}

/// Why nobody could be asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NobodyToAsk {
    /// No app runs for this personal folder: no file, or nobody listening on its port.
    NoApp,
    /// The app refused the request: a wrong token, an app that does not know this version or
    /// serves no approvals, or a request it could not read.
    Refused,
    /// Too many requests already wait in the app.
    TooManyWaiting,
    /// The app closed, or the connection dropped, while the request waited.
    Lost,
    /// The app answered something that is not an answer for this request and this statement.
    UnreadableAnswer,
}

/// A person's approval of one statement, made only by [`ask_approval`]. A write that needs
/// approval runs only with the value made for its statement (ADR-071 point 7).
#[derive(Debug, PartialEq, Eq)]
pub struct WriteApproval {
    fingerprint: String,
}

impl WriteApproval {
    /// Whether this approval is for `statement`, byte for byte.
    pub fn covers(&self, statement: &str) -> bool {
        self.fingerprint == statement_fingerprint(statement)
    }

    /// The fingerprint of the statement approved.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// An approval of `statement`, for the core's own unit tests.
    #[cfg(test)]
    pub(crate) fn for_tests(statement: &str) -> Self {
        Self {
            fingerprint: statement_fingerprint(statement),
        }
    }
}

impl ApprovalOutcome {
    /// How it ended, as the audit keeps it (ADR-071, point 12).
    pub fn audit(&self) -> AuditApproval {
        match self {
            ApprovalOutcome::Approved(_) => AuditApproval::Approved,
            ApprovalOutcome::Denied { .. } => AuditApproval::Denied,
            ApprovalOutcome::NoAnswerInTime => AuditApproval::NoAnswer,
            ApprovalOutcome::NobodyToAsk(why) => match why {
                NobodyToAsk::NoApp => AuditApproval::NoApp,
                NobodyToAsk::Refused => AuditApproval::Refused,
                NobodyToAsk::TooManyWaiting => AuditApproval::TooManyWaiting,
                NobodyToAsk::Lost => AuditApproval::Lost,
                NobodyToAsk::UnreadableAnswer => AuditApproval::UnreadableAnswer,
            },
        }
    }

    /// Why a write on `connection` was refused, in words for the agent; `None` when it was
    /// approved. None of them says to run it again as it is: a person has to act first.
    pub fn refusal(&self, connection: &str) -> Option<String> {
        let asks =
            format!("connection {connection:?} asks a person to approve each write in SpelaionDB");
        Some(match self {
            ApprovalOutcome::Approved(_) => return None,
            ApprovalOutcome::Denied { note: Some(note) } => format!(
                "the user denied this write on connection {connection:?}, saying: {note:?}. Nothing ran. The denial is final for this statement"
            ),
            ApprovalOutcome::Denied { note: None } => format!(
                "the user denied this write on connection {connection:?}. Nothing ran. The denial is final for this statement"
            ),
            ApprovalOutcome::NoAnswerInTime => format!(
                "{asks}, and nobody answered in time: the request was withdrawn and nothing ran"
            ),
            ApprovalOutcome::NobodyToAsk(why) => match why {
                NobodyToAsk::NoApp | NobodyToAsk::Refused => format!(
                    "{asks}, and SpelaionDB is not open to ask (or is a version that cannot): nothing ran. The user has to open SpelaionDB first"
                ),
                NobodyToAsk::TooManyWaiting => format!(
                    "{asks}, and too many writes already wait for an answer there: nothing ran"
                ),
                NobodyToAsk::Lost => {
                    format!("{asks}, and SpelaionDB closed while the write waited: nothing ran")
                }
                NobodyToAsk::UnreadableAnswer => format!(
                    "{asks}, and its answer was not an answer for this statement: nothing ran"
                ),
            },
        })
    }
}

/// Asks the app running for `user_dir` to have a person approve `request`, waiting at most
/// `wait` (clamped to [`MAX_WAIT`]). It fails at once when nobody can answer.
///
/// Dropping the returned future withdraws the request: its connection closes and the app
/// takes it away. Nothing is retried and nothing is queued here.
pub async fn ask_approval(
    user_dir: &Path,
    request: ApprovalRequest,
    wait: Duration,
) -> ApprovalOutcome {
    let wait = wait.min(MAX_WAIT);
    let Ok(text) = tokio::fs::read_to_string(user_dir.join(INSTANCE_FILE)).await else {
        return ApprovalOutcome::NobodyToAsk(NobodyToAsk::NoApp);
    };
    let Ok(file) = serde_json::from_str::<InstanceFile>(&text) else {
        return ApprovalOutcome::NobodyToAsk(NobodyToAsk::NoApp);
    };
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, file.port));
    let Ok(Ok(stream)) =
        tokio::time::timeout(TIMEOUT, tokio::net::TcpStream::connect(address)).await
    else {
        return ApprovalOutcome::NobodyToAsk(NobodyToAsk::NoApp);
    };
    let started = tokio::time::Instant::now();
    let fingerprint = statement_fingerprint(&request.statement);
    let request_id = uuid::Uuid::new_v4().simple().to_string();
    let message = WireRequest {
        kind: KIND.to_string(),
        version: PROTOCOL_VERSION,
        token: file.token,
        request_id: request_id.clone(),
        deadline_unix_ms: unix_ms(SystemTime::now() + wait),
        request,
    };
    let Ok(mut line) = serde_json::to_string(&message) else {
        return ApprovalOutcome::NobodyToAsk(NobodyToAsk::Refused);
    };
    drop(message);
    line.push('\n');
    let (read, mut write) = stream.into_split();
    let sent = tokio::time::timeout(TIMEOUT, write.write_all(line.as_bytes())).await;
    drop(line);
    if !matches!(sent, Ok(Ok(()))) {
        return ApprovalOutcome::NobodyToAsk(NobodyToAsk::Refused);
    }
    let mut read = tokio::io::BufReader::new(read.take(2 * MAX_ANSWER));
    // The app says at once whether the request waits.
    match tokio::time::timeout(TIMEOUT, read_reply(&mut read)).await {
        Ok(Reply::Line(WireReply::Pending)) => {}
        Ok(Reply::Line(WireReply::Busy)) => {
            return ApprovalOutcome::NobodyToAsk(NobodyToAsk::TooManyWaiting);
        }
        Ok(Reply::Line(WireReply::Approved { .. } | WireReply::Denied { .. })) => {
            // An answer before the request was even shown is no person's answer.
            return ApprovalOutcome::NobodyToAsk(NobodyToAsk::UnreadableAnswer);
        }
        Ok(Reply::Closed | Reply::Unreadable) | Err(_) => {
            return ApprovalOutcome::NobodyToAsk(NobodyToAsk::Refused);
        }
    }
    let left = wait.saturating_sub(started.elapsed());
    let reply = match tokio::time::timeout(left, read_reply(&mut read)).await {
        Err(_) => return ApprovalOutcome::NoAnswerInTime,
        Ok(Reply::Closed) => return ApprovalOutcome::NobodyToAsk(NobodyToAsk::Lost),
        Ok(Reply::Unreadable) => {
            return ApprovalOutcome::NobodyToAsk(NobodyToAsk::UnreadableAnswer);
        }
        Ok(Reply::Line(reply)) => reply,
    };
    match reply {
        WireReply::Approved {
            request_id: answered,
            fingerprint: shown,
        } if answered == request_id && shown == fingerprint => {
            ApprovalOutcome::Approved(WriteApproval { fingerprint })
        }
        WireReply::Denied {
            request_id: answered,
            note,
            ..
        } if answered == request_id => ApprovalOutcome::Denied {
            note: short_note(note),
        },
        WireReply::Approved { .. }
        | WireReply::Denied { .. }
        | WireReply::Pending
        | WireReply::Busy => ApprovalOutcome::NobodyToAsk(NobodyToAsk::UnreadableAnswer),
    }
}

enum Reply {
    Line(WireReply),
    /// The connection closed before a whole line.
    Closed,
    /// A line that is not a reply (an older app's `no`, or anything else).
    Unreadable,
}

async fn read_reply<R: tokio::io::AsyncBufRead + Unpin>(read: &mut R) -> Reply {
    let mut line = String::new();
    match read.read_line(&mut line).await {
        Ok(0) | Err(_) => Reply::Closed,
        Ok(_) if !line.ends_with('\n') => Reply::Closed,
        Ok(_) if line.len() as u64 > MAX_ANSWER => Reply::Unreadable,
        Ok(_) => serde_json::from_str(&line).map_or(Reply::Unreadable, Reply::Line),
    }
}

// ---------------------------------------------------------------------------------------------
// The app's side.

/// The app's own id for a pending request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ApprovalId(pub u64);

/// A request's lifecycle (ADR-060): pending, then one ending. Only [`Approvals`] moves it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ApprovalState {
    Pending,
    Ended(ApprovalEnd),
}

/// How a request stopped waiting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "end", rename_all = "snake_case")]
pub enum ApprovalEnd {
    /// A person approved it, and the answer was sent.
    Approved,
    /// A person denied it, and the answer was sent.
    Denied { note: Option<String> },
    /// Its deadline passed.
    Expired,
    /// The server stopped waiting, or its connection dropped.
    Withdrawn,
}

/// A request waiting for a person, as the adapter shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PendingApproval {
    pub id: ApprovalId,
    pub request: ApprovalRequest,
    /// The kind of statement and its target, as the core's parser reads the statement with
    /// the connection's engine: what the dialog says beside the text, never from the text's
    /// comments (ADR-071, point 10).
    pub summary: WriteSummary,
    /// The fingerprint of the statement shown, sent back with the answer.
    pub fingerprint: String,
    /// When the server stops waiting, in milliseconds since the Unix epoch.
    pub deadline_unix_ms: u64,
}

/// What a person decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalDecision {
    Approve,
    Deny { note: Option<String> },
}

/// What the adapter is told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ApprovalEvent {
    Arrived(Box<PendingApproval>),
    Ended { id: ApprovalId, end: ApprovalEnd },
}

/// Why an answer changed nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AnswerError {
    #[error("this request no longer waits for an answer")]
    NotPending,
    #[error("this request's time ran out")]
    Expired,
}

struct Entry {
    view: PendingApproval,
    request_id: String,
    deadline: Instant,
    /// The request's connection, to answer on. Held only while pending.
    reply: TcpStream,
}

struct Board {
    next: u64,
    /// Oldest first.
    pending: VecDeque<Entry>,
    /// How the last few requests ended, newest last, so a page that missed an event can ask.
    ended: VecDeque<(ApprovalId, ApprovalEnd)>,
}

/// How many endings [`Approvals::state`] remembers.
const ENDINGS_KEPT: usize = 32;

/// The app's pending requests, in memory only. Cheap to clone; every clone is the same board.
#[derive(Clone)]
pub struct Approvals {
    board: Arc<Mutex<Board>>,
    events: broadcast::Sender<ApprovalEvent>,
}

impl Default for Approvals {
    fn default() -> Self {
        Self::new()
    }
}

impl Approvals {
    pub fn new() -> Self {
        Self {
            board: Arc::new(Mutex::new(Board {
                next: 1,
                pending: VecDeque::new(),
                ended: VecDeque::new(),
            })),
            events: broadcast::channel(64).0,
        }
    }

    fn board(&self) -> MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The requests waiting, oldest first.
    pub fn list(&self) -> Vec<PendingApproval> {
        self.board()
            .pending
            .iter()
            .map(|e| e.view.clone())
            .collect()
    }

    /// Where request `id` stands: pending, or how it ended (for the last few that ended).
    /// `None` for an id this board never had, or one that ended long ago.
    pub fn state(&self, id: ApprovalId) -> Option<ApprovalState> {
        let board = self.board();
        if board.pending.iter().any(|e| e.view.id == id) {
            return Some(ApprovalState::Pending);
        }
        board
            .ended
            .iter()
            .find(|(ended, _)| *ended == id)
            .map(|(_, end)| ApprovalState::Ended(end.clone()))
    }

    /// Tells the caller when a request arrives or stops waiting. A receiver that lags misses
    /// events: it reads [`Approvals::list`] again.
    pub fn subscribe(&self) -> broadcast::Receiver<ApprovalEvent> {
        self.events.subscribe()
    }

    /// A person's answer to `id`. It changes nothing once the request stopped waiting.
    pub fn answer(&self, id: ApprovalId, decision: ApprovalDecision) -> Result<(), AnswerError> {
        let end = match decision {
            ApprovalDecision::Approve => ApprovalEnd::Approved,
            ApprovalDecision::Deny { note } => ApprovalEnd::Denied {
                note: short_note(note),
            },
        };
        let Some((entry, end)) = self.end(id, end) else {
            return Err(AnswerError::NotPending);
        };
        answer_on(entry, &end);
        match end {
            ApprovalEnd::Expired => Err(AnswerError::Expired),
            ApprovalEnd::Approved | ApprovalEnd::Denied { .. } | ApprovalEnd::Withdrawn => Ok(()),
        }
    }

    /// The one transition: a pending request ends as `end`, once. A person's answer after the
    /// deadline ends it as expired. Returns the entry it took away, if it was pending.
    fn end(&self, id: ApprovalId, end: ApprovalEnd) -> Option<(Entry, ApprovalEnd)> {
        let (entry, end) = {
            let mut board = self.board();
            let at = board.pending.iter().position(|e| e.view.id == id)?;
            let entry = board.pending.remove(at)?;
            let end = match end {
                ApprovalEnd::Approved | ApprovalEnd::Denied { .. }
                    if Instant::now() >= entry.deadline =>
                {
                    ApprovalEnd::Expired
                }
                ApprovalEnd::Approved
                | ApprovalEnd::Denied { .. }
                | ApprovalEnd::Expired
                | ApprovalEnd::Withdrawn => end,
            };
            if board.ended.len() >= ENDINGS_KEPT {
                board.ended.pop_front();
            }
            board.ended.push_back((id, end.clone()));
            (entry, end)
        };
        let _ = self.events.send(ApprovalEvent::Ended {
            id,
            end: end.clone(),
        });
        Some((entry, end))
    }

    /// Admits a request and tells the server it waits, or tells it the board is full. The
    /// server hears `pending` before anyone can answer, so a quick answer never overtakes it.
    /// `None` when it does not wait.
    fn admit(&self, wire: WireRequest, reply: TcpStream) -> Option<(ApprovalId, Instant)> {
        let now = SystemTime::now();
        let left = Duration::from_millis(wire.deadline_unix_ms.saturating_sub(unix_ms(now)));
        let left = left.min(MAX_WAIT);
        let deadline = Instant::now() + left;
        // Read before the board is locked: parsing a long statement holds up nobody.
        let summary = summarize(&wire.request.engine, &wire.request.statement);
        let view = {
            let mut board = self.board();
            if board.pending.len() >= MAX_PENDING {
                let _ = write_reply(&reply, &WireReply::Busy);
                return None;
            }
            // A short line on a fresh local connection: it does not wait on the server.
            write_reply(&reply, &WireReply::Pending).ok()?;
            let id = ApprovalId(board.next);
            board.next += 1;
            let view = PendingApproval {
                id,
                summary,
                fingerprint: statement_fingerprint(&wire.request.statement),
                request: wire.request,
                deadline_unix_ms: unix_ms(now + left),
            };
            board.pending.push_back(Entry {
                view: view.clone(),
                request_id: wire.request_id,
                deadline,
                reply,
            });
            view
        };
        let id = view.id;
        let _ = self.events.send(ApprovalEvent::Arrived(Box::new(view)));
        Some((id, deadline))
    }
}

/// Sends a person's answer on the request's connection, then closes it.
fn answer_on(entry: Entry, end: &ApprovalEnd) {
    let reply = match end {
        ApprovalEnd::Approved => WireReply::Approved {
            request_id: entry.request_id,
            fingerprint: entry.view.fingerprint,
        },
        ApprovalEnd::Denied { note } => WireReply::Denied {
            request_id: entry.request_id,
            fingerprint: entry.view.fingerprint,
            note: note.clone(),
        },
        // Nothing is sent: the server reads the closed connection.
        ApprovalEnd::Expired | ApprovalEnd::Withdrawn => {
            let _ = entry.reply.shutdown(Shutdown::Both);
            return;
        }
    };
    let mut stream = entry.reply;
    if let Ok(mut line) = serde_json::to_string(&reply) {
        line.push('\n');
        let _ = stream.write_all(line.as_bytes());
    }
    let _ = stream.shutdown(Shutdown::Both);
}

/// Serves one approval request on its connection, on the connection's own thread, until it
/// stops waiting. `rest` is what is left to read of the connection after the request's line.
pub(crate) fn serve_request(
    approvals: &Approvals,
    wire: WireRequest,
    mut rest: BufReader<std::io::Take<TcpStream>>,
    stream: &TcpStream,
) {
    let Ok(reply) = stream.try_clone() else {
        return;
    };
    let Some((id, deadline)) = approvals.admit(wire, reply) else {
        return;
    };
    // The server sends nothing more: a byte, the end of the connection or an error means it
    // stopped waiting; silence until the deadline means the time ran out.
    let end = loop {
        let left = deadline
            .saturating_duration_since(Instant::now())
            .saturating_add(EXPIRY_GRACE);
        if left.is_zero()
            || rest
                .get_ref()
                .get_ref()
                .set_read_timeout(Some(left))
                .is_err()
        {
            break ApprovalEnd::Expired;
        }
        let mut byte = [0u8; 1];
        match rest.read(&mut byte) {
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if Instant::now() >= deadline + EXPIRY_GRACE {
                    break ApprovalEnd::Expired;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Ok(_) | Err(_) => break ApprovalEnd::Withdrawn,
        }
    };
    // Already answered (the answer closed the connection): nothing changes.
    if let Some((entry, end)) = approvals.end(id, end) {
        answer_on(entry, &end);
    }
}

fn write_reply(mut stream: &TcpStream, reply: &WireReply) -> std::io::Result<()> {
    let mut line = serde_json::to_string(reply).map_err(std::io::Error::other)?;
    line.push('\n');
    stream.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests;
