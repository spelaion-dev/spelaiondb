//! SpelaionDB local storage (ADR-011): a SQLite database in the personal directory.
//!
//! Query history, saved queries (snippets), the MCP audit log, and the editor's open tabs and
//! recent files (ADR-036), and the recently used connections (SDB-603). The schema cache will come here with its own migration.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

mod aside;
mod backup;
mod editor_snippets;
mod er_diagrams;
mod export;
mod last_databases;
mod library;
mod map;
mod portable;
mod recent_connections;
mod shortcuts;
mod side_panel;
mod table_filters;
mod tabs;
mod tasks;
#[cfg(test)]
mod typed_values_tests;
pub use aside::{aside_path, set_aside};
pub use backup::{BACKUP_TEXT_MAX, BackupPreferences};
pub use editor_snippets::{EditorSnippet, is_snippet_name};
pub use er_diagrams::{
    ER_DIAGRAM_DOCUMENT_MAX, ER_DIAGRAM_NAME_MAX, ErDiagramSave, MAX_ER_DIAGRAMS, StoredErDiagram,
    StoredErDiagramDocument,
};
pub use export::{
    EXPORT_ENCODINGS, EXPORT_FORMATS, EXPORT_KEYWORD_CASES, EXPORT_MAX_ROWS_PER_INSERT,
    EXPORT_NAME_CASES, EXPORT_NULL_TEXT_MAX, EXPORT_PATTERN_MAX, ExportPreferences,
};
pub use library::{
    HistoryFilter, HistoryOutcome, HistoryPage, HistoryStatus, SnippetFilter, SnippetFolder,
};
pub use map::{
    MapPreferences, TILE_ATTRIBUTION_MAX, TILE_NAME_MAX, TILE_URL_MAX, TileServerError,
    check_attribution_link, check_tile_server,
};
pub use portable::{
    PORTABLE_KEY_MAX, PORTABLE_VALUE_MAX, PortableReplace, is_portable_setting,
    is_this_computer_setting,
};
pub use recent_connections::{MAX_RECENT_CONNECTIONS, RecentConnection};
pub use shortcuts::{SHORTCUT_COMMAND_MAX, ShortcutOverride, is_command_id};
pub use side_panel::{
    SIDE_PANEL_DEFAULT_WIDTH, SIDE_PANEL_MAX_WIDTH, SIDE_PANEL_MIN_WIDTH, SidePanelPreferences,
    SidePanelWidthError,
};
pub use table_filters::{FilteredTable, TABLE_FILTER_HISTORY, TABLE_FILTER_MAX_CHARS};
pub use tabs::{
    FileEncoding, LineEnding, MAX_RECENT_FILES, RecentFile, SavedFile, SavedTab, SavedTabs,
};
pub use tasks::{
    MAX_TASKS, StoredTask, StoredTaskLog, StoredTaskRun, TASK_DOCUMENT_MAX, TASK_FOLDER_MAX,
    TASK_LOG_MAX, TASK_NAME_MAX, TASK_RUNS_KEPT, TASK_SUMMARY_MAX, TaskEnding, TaskOrigin,
    TaskSave,
};

#[derive(Debug, thiserror::Error)]
#[error("local store: {message}")]
pub struct StoreError {
    message: String,
    /// The schema version of a store a newer SpelaionDB wrote (see [`StoreError::newer_schema`]).
    newer_schema: Option<i64>,
}

impl StoreError {
    fn new(message: String) -> Self {
        Self {
            message,
            newer_schema: None,
        }
    }

    /// The store's schema version when it could not be opened because a newer SpelaionDB wrote
    /// it. That store is still in use by that version: it must not be started over, only opened
    /// by updating (SDB-283).
    pub fn newer_schema(&self) -> Option<i64> {
        self.newer_schema
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::new(e.to_string())
    }
}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> Self {
        Self::new(error.to_string())
    }
}

/// Migrations in order. A published one is never edited: another one is added.
const MIGRATIONS: &[&str] = &["create table audit (
        id            integer primary key,
        at_ms         integer not null,
        client        text not null,
        connection    text not null,
        statement     text not null,
        decision      text not null,
        rows          integer,
        duration_ms   integer,
        detail        text
    );
    create index audit_at on audit (at_ms);
    -- Append-only: the audit log is never edited or deleted from the application.
    create trigger audit_no_update before update on audit begin select raise(abort, 'the audit log cannot be modified'); end;
    create trigger audit_no_delete before delete on audit begin select raise(abort, 'the audit log cannot be deleted'); end;",
    "create table history (
        id            integer primary key,
        at_ms         integer not null,
        workspace     text not null,
        connection    text not null,
        statement     text not null,
        duration_ms   integer not null check (duration_ms >= 0),
        rows          integer not null check (rows >= 0),
        error         text
    );
    create index history_workspace_at on history (workspace, at_ms desc, id desc);
    create virtual table history_fts using fts5(
        connection, statement, content = 'history', content_rowid = 'id'
    );
    create trigger history_insert after insert on history begin
        insert into history_fts (rowid, connection, statement)
        values (new.id, new.connection, new.statement);
    end;
    create trigger history_delete after delete on history begin
        insert into history_fts (history_fts, rowid, connection, statement)
        values ('delete', old.id, old.connection, old.statement);
    end;
    create trigger history_update after update on history begin
        insert into history_fts (history_fts, rowid, connection, statement)
        values ('delete', old.id, old.connection, old.statement);
        insert into history_fts (rowid, connection, statement)
        values (new.id, new.connection, new.statement);
    end;
    create table history_preferences (
        workspace     text not null,
        connection    text not null,
        enabled       integer not null check (enabled in (0, 1)),
        primary key (workspace, connection)
    );",
    "create table personal_settings (
        key           text primary key,
        value         text not null,
        check (key <> 'language' or value in ('system', 'en', 'es'))
    );
    alter table history add column cancelled integer not null default 0 check (cancelled in (0, 1));",
    // SQLite cannot add a check constraint to an existing table: triggers enforce it.
    "create trigger personal_settings_theme_insert before insert on personal_settings
        when new.key = 'theme' and new.value not in ('system', 'light', 'dark')
        begin select raise(abort, 'unsupported theme'); end;
    create trigger personal_settings_theme_update before update on personal_settings
        when new.key = 'theme' and new.value not in ('system', 'light', 'dark')
        begin select raise(abort, 'unsupported theme'); end;",
    "create table snippets (
        id            integer primary key,
        workspace     text not null,
        name          text not null check (length(trim(name)) > 0),
        statement     text not null,
        connection    text not null,
        updated_ms    integer not null,
        unique (workspace, name)
    );",
    // Patterns one per line (ADR-025); a row with every list empty is deleted instead.
    "create table explorer_filters (
        workspace       text not null,
        connection      text not null,
        schema_include  text not null,
        schema_exclude  text not null,
        object_include  text not null,
        object_exclude  text not null,
        column_include  text not null,
        column_exclude  text not null,
        primary key (workspace, connection)
    );",
    // Explorer bookmarks (ADR-026): an object by its schema, name and kind, per workspace and
    // connection like the filters. `detail` tells apart overloads (a function's arguments).
    "create table explorer_bookmarks (
        workspace   text not null,
        connection  text not null,
        schema      text not null,
        name        text not null,
        kind        text not null,
        detail      text not null,
        created_ms  integer not null,
        primary key (workspace, connection, schema, name, kind, detail)
    );",
    // The MCP server's settings (ADR-033): read by `spelaiondb mcp` on every call, so a value
    // it does not know must never get in.
    "create trigger personal_settings_mcp_insert before insert on personal_settings
        when (new.key = 'mcp.read_only' and new.value not in ('on', 'off'))
          or (new.key = 'mcp.output_format' and new.value not in ('json', 'toon'))
        begin select raise(abort, 'unsupported MCP setting'); end;
    create trigger personal_settings_mcp_update before update on personal_settings
        when (new.key = 'mcp.read_only' and new.value not in ('on', 'off'))
          or (new.key = 'mcp.output_format' and new.value not in ('json', 'toon'))
        begin select raise(abort, 'unsupported MCP setting'); end;",
    // The MCP activity (ADR-033): which `spelaiondb mcp` process and which tool made each call.
    // Still append-only: the triggers above stay; clearing is `clear_audit`.
    "alter table audit add column session text;
    alter table audit add column tool text;
    create index audit_session on audit (session, at_ms);",
    // Open editor tabs per workspace (ADR-036), restored after a restart, disconnected: never
    // results, secrets, or a session's or transaction's state. A file tab keeps what it needs to
    // save the file the way it was read and to notice a change on disk.
    "create table open_tabs (
        workspace         text not null,
        position          integer not null check (position >= 0),
        active            integer not null check (active in (0, 1)),
        title             text,
        text              text not null,
        connection        text,
        pinned            integer not null check (pinned in (0, 1)),
        on_error          text check (on_error in ('stop', 'continue', 'ask')),
        timeout_seconds   integer check (timeout_seconds > 0),
        snippet_name      text,
        file_path         text check (length(file_path) > 0),
        file_hash         text,
        file_encoding     text check (file_encoding in
                            ('utf-8', 'utf-8-bom', 'utf-16le', 'utf-16be', 'windows-1252')),
        file_line_ending  text check (file_line_ending in ('lf', 'crlf', 'cr')),
        file_modified     integer check (file_modified in (0, 1)),
        primary key (workspace, position),
        check ((file_path is null) = (file_encoding is null)
           and (file_path is null) = (file_line_ending is null)
           and (file_path is null) = (file_modified is null))
    );
    create table recent_files (
        path       text primary key check (length(path) > 0),
        opened_ms  integer not null
    );
    create trigger personal_settings_editor_insert before insert on personal_settings
        when new.key = 'editor.reconnect_on_start' and new.value not in ('on', 'off')
        begin select raise(abort, 'unsupported editor setting'); end;
    create trigger personal_settings_editor_update before update on personal_settings
        when new.key = 'editor.reconnect_on_start' and new.value not in ('on', 'off')
        begin select raise(abort, 'unsupported editor setting'); end;",
    library::MIGRATION,
    // A connection's `${name}` variables for the editor's scripts (SDB-383), per workspace and
    // connection like its explorer filter. Local values the user typed: never sent anywhere,
    // never read by `spelaiondb mcp`.
    "create table connection_variables (
        workspace   text not null,
        connection  text not null,
        name        text not null check (length(name) between 1 and 64),
        value       text not null,
        primary key (workspace, connection, name)
    );",
    table_filters::MIGRATION,
    // A local MCP write restriction. A row means read-only; there is no writable override.
    "create table mcp_read_only_connections (
        workspace  text not null,
        connection text not null,
        primary key (workspace, connection)
    );",
    // Values kept as text are checked where they come in (SDB-376): an audit record's
    // decision, the update check, and one active tab per workspace. Rows that earlier builds
    // wrote stay as they are, and what this build does not know is read as unknown.
    "create trigger audit_decision_insert before insert on audit
        when new.decision not in ('executed', 'rejected', 'failed', 'cleared')
        begin select raise(abort, 'unknown audit decision'); end;
    create trigger personal_settings_update_check_insert before insert on personal_settings
        when new.key = 'update_check' and new.value not in ('on', 'off')
        begin select raise(abort, 'unsupported update check setting'); end;
    create trigger personal_settings_update_check_update before update on personal_settings
        when new.key = 'update_check' and new.value not in ('on', 'off')
        begin select raise(abort, 'unsupported update check setting'); end;
    create trigger open_tabs_one_active before insert on open_tabs
        when new.active = 1 and exists
            (select 1 from open_tabs where workspace = new.workspace and active = 1)
        begin select raise(abort, 'a workspace has one active tab'); end;",
    // Why an agent's call was refused or failed, as a stable code (SDB-374). Rows written
    // before have none; a code this build does not know is refused when written and read as
    // unknown.
    "alter table audit add column code text;
    create trigger audit_code_insert before insert on audit
        when new.code is not null and new.code not in ('session_lost', 'connection_unavailable',
            'not_exposed', 'not_trusted', 'read_only', 'refused_by_guard',
            'engine_without_barrier', 'plugin_missing', 'cancelled', 'timed_out',
            'statement_failed', 'invalid_arguments', 'internal')
        begin select raise(abort, 'unknown audit code'); end;",
    // The folder of the connection an entry is about (ADR-075, SDB-495): two repositories may
    // each have a `prod/orders`. Rows written before have none.
    "alter table audit add column folder text;",
    // Saved ER diagrams (ADR-084).
    er_diagrams::MIGRATION,
    // A PostgreSQL connection's other databases (ADR-074, SDB-505): bookmarks are kept per
    // database, empty for the connection's own, and a kept tab says which database it was
    // connected to (none: its connection's own). SQLite cannot change a primary key: the
    // bookmarks' table is made again with the database in it and every row copied as it was,
    // its database empty, so what a row meant it still means.
    "create table explorer_bookmarks_by_database (
        workspace   text not null,
        connection  text not null,
        database    text not null default '',
        schema      text not null,
        name        text not null,
        kind        text not null,
        detail      text not null,
        created_ms  integer not null,
        primary key (workspace, connection, database, schema, name, kind, detail)
    );
    insert into explorer_bookmarks_by_database
        (workspace, connection, database, schema, name, kind, detail, created_ms)
        select workspace, connection, '', schema, name, kind, detail, created_ms
        from explorer_bookmarks;
    drop table explorer_bookmarks;
    alter table explorer_bookmarks_by_database rename to explorer_bookmarks;
    alter table open_tabs add column database text check (length(database) > 0);",
    // The same for a table's filters (`table_filters.rs`).
    table_filters::BY_DATABASE,
    // A tab's place among the window's tabs across folders (ADR-075, SDB-501): each folder's
    // tabs are kept under it, and the window's order is put back from this. Rows written before
    // have none and keep their order within their folder.
    "alter table open_tabs add column window_position integer check (window_position >= 0);",
    // A kept notebook tab (ADR-087): its text is the notebook's document. Rows written before
    // have none and are editor tabs, as they were.
    "alter table open_tabs add column notebook integer check (notebook = 1);",
    // Saved tasks and their runs (ADR-089).
    tasks::MIGRATION,
    // The database an agent's statement ran in (SDB-32), where the engine has one to tell apart
    // from the connection: the session's current database on engines that switch it, the
    // connection's own on PostgreSQL. Rows written before have none.
    "alter table audit add column database text check (length(database) > 0);",
    // The connections the user used recently, for the welcome screen (SDB-603).
    recent_connections::MIGRATION,
    // Approval of agents' writes (ADR-071), read by `spelaiondb mcp` on every call. The wait is
    // whole seconds, from 10 to 600.
    "create trigger personal_settings_mcp_approval_insert before insert on personal_settings
        when (new.key = 'mcp.approval' and new.value not in ('off', 'writes'))
          or (new.key = 'mcp.approval_wait' and (new.value = '' or new.value glob '*[^0-9]*'
              or cast(new.value as integer) not between 10 and 600))
        begin select raise(abort, 'unsupported MCP setting'); end;
    create trigger personal_settings_mcp_approval_update before update on personal_settings
        when (new.key = 'mcp.approval' and new.value not in ('off', 'writes'))
          or (new.key = 'mcp.approval_wait' and (new.value = '' or new.value glob '*[^0-9]*'
              or cast(new.value as integer) not between 10 and 600))
        begin select raise(abort, 'unsupported MCP setting'); end;",
    // A call refused for a function that is not on the list agents may call (ADR-072): a code
    // of its own, so the Activity tab can show which functions agents were refused.
    "drop trigger audit_code_insert;
    create trigger audit_code_insert before insert on audit
        when new.code is not null and new.code not in ('session_lost', 'connection_unavailable',
            'not_exposed', 'not_trusted', 'read_only', 'refused_by_guard', 'function_not_listed',
            'engine_without_barrier', 'plugin_missing', 'cancelled', 'timed_out',
            'statement_failed', 'invalid_arguments', 'internal')
        begin select raise(abort, 'unknown audit code'); end;",
    // The database a connection's new query tabs open on (SDB-636).
    last_databases::MIGRATION,
    // A person's approval of an agent's write (ADR-071, point 12): three codes of their own,
    // and how the approval ended with when it was asked and when the wait ended. Rows written
    // before have none.
    "drop trigger audit_code_insert;
    create trigger audit_code_insert before insert on audit
        when new.code is not null and new.code not in ('session_lost', 'connection_unavailable',
            'not_exposed', 'not_trusted', 'read_only', 'refused_by_guard', 'function_not_listed',
            'engine_without_barrier', 'plugin_missing', 'cancelled', 'timed_out',
            'statement_failed', 'invalid_arguments', 'internal', 'approval_denied',
            'approval_unavailable', 'approval_timed_out')
        begin select raise(abort, 'unknown audit code'); end;
    alter table audit add column approval text;
    alter table audit add column approval_asked_ms integer;
    alter table audit add column approval_answered_ms integer;
    create trigger audit_approval_insert before insert on audit
        when (new.approval is not null and new.approval not in ('approved', 'denied', 'no_app',
            'refused', 'too_many_waiting', 'lost', 'unreadable_answer', 'no_answer',
            'withdrawn'))
          or (new.approval is null and (new.approval_asked_ms is not null
            or new.approval_answered_ms is not null))
        begin select raise(abort, 'unknown audit approval'); end;",
    // An intent and its outcome are immutable. Until the outcome is recorded the activity
    // view shows the intent as a call with unknown outcome. Clearing the log can race with
    // completion, so correlation keys must stay unique even when SQLite row IDs are reused.
    "alter table audit add column write_id text;
    drop trigger audit_decision_insert;
    create trigger audit_decision_insert before insert on audit
        when new.decision not in ('executed', 'rejected', 'failed', 'cleared')
          and not (new.decision = 'write_intent' and new.write_id is not null)
        begin select raise(abort, 'unknown audit decision'); end;
    create unique index audit_write_outcome on audit(write_id)
        where write_id is not null and decision <> 'write_intent';
    create unique index audit_write_intent on audit(write_id) where decision = 'write_intent';
    create view audit_activity as select a.* from audit a where a.decision <> 'write_intent'
        or not exists (select 1 from audit outcome where outcome.write_id = a.write_id
                       and outcome.decision <> 'write_intent');",
];

/// How long `spelaiondb mcp` waits for a person's approval when the user did not say, in
/// seconds, and the range the user may choose from (ADR-071, point 6).
pub const DEFAULT_APPROVAL_WAIT: u32 = 120;
pub const APPROVAL_WAIT_RANGE: std::ops::RangeInclusive<u32> = 10..=600;

/// How the user asks to approve agents' writes (ADR-071, points 2, 6 and 10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct McpApprovalSettings {
    /// `mcp.approval`: every agent's write waits for the user's approval. Off by default.
    pub ask: bool,
    /// `mcp.approval_wait`: how long the server waits, in seconds ([`APPROVAL_WAIT_RANGE`]).
    pub wait_seconds: u32,
    /// A system notification when a request arrives. On by default.
    pub notify: bool,
    /// Bring the window to the front when a request arrives. Off by default.
    pub raise_window: bool,
}

impl Default for McpApprovalSettings {
    fn default() -> Self {
        Self {
            ask: false,
            wait_seconds: DEFAULT_APPROVAL_WAIT,
            notify: true,
            raise_window: false,
        }
    }
}

/// The longest name of an editor variable (SDB-383), in bytes.
pub const MAX_VARIABLE_NAME: usize = 64;
/// The longest value of an editor variable, in bytes.
pub const MAX_VARIABLE_VALUE: usize = 64 * 1024;

/// Whether `name` can name an editor variable: a letter or `_`, then letters, digits and `_`.
pub fn is_variable_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= MAX_VARIABLE_NAME
        && bytes
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Whether `value` can be an editor variable's value: bounded, and without the NUL character.
pub fn is_variable_value(value: &str) -> bool {
    value.len() <= MAX_VARIABLE_VALUE && !value.contains('\0')
}

/// Milliseconds since 1970 (UTC); 0 if the clock is before it.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// A saved query. Like history, it belongs to a workspace (a repository's canonical root,
/// or empty outside one) and remembers the connection it was saved with (may be empty).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    pub id: i64,
    pub workspace: String,
    pub name: String,
    pub statement: String,
    pub connection: String,
    pub updated_ms: i64,
    pub folder_id: Option<i64>,
}

/// One execution from the desktop app, scoped to its workspace and connection identifier.
/// An empty workspace identifies a personal connection, visible from every workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewHistoryEntry {
    /// Time execution started, in milliseconds since 1970 (UTC).
    pub at_ms: i64,
    pub workspace: String,
    pub connection: String,
    pub statement: String,
    pub duration_ms: i64,
    /// Rows returned, including any partial results before an error or cancellation.
    pub rows: i64,
    /// The error or cancellation message; `None` means successful execution.
    pub error: Option<String>,
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: i64,
    pub at_ms: i64,
    pub workspace: String,
    pub connection: String,
    pub statement: String,
    pub duration_ms: i64,
    pub rows: i64,
    pub error: Option<String>,
    pub cancelled: bool,
    pub database: Option<String>,
    pub pinned: bool,
}

/// What was done with a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// It was executed.
    Executed,
    /// It was rejected before reaching the server (classifier, connection not exposed…).
    Rejected,
    /// It reached the server and failed.
    Failed,
    /// The user cleared the log: this record says when and how many entries went.
    Cleared,
    /// A write with no recorded outcome, or a decision this build does not recognize.
    /// Never written as a final decision (SDB-376).
    Unknown,
}

impl Decision {
    /// Every decision that is written, as its text in the store.
    const WRITTEN: [(Decision, &'static str); 4] = [
        (Decision::Executed, "executed"),
        (Decision::Rejected, "rejected"),
        (Decision::Failed, "failed"),
        (Decision::Cleared, "cleared"),
    ];

    /// Its text in the store; `None` for [`Decision::Unknown`], which is never written.
    fn as_str(self) -> Option<&'static str> {
        match self {
            Decision::Executed => Some("executed"),
            Decision::Rejected => Some("rejected"),
            Decision::Failed => Some("failed"),
            Decision::Cleared => Some("cleared"),
            Decision::Unknown => None,
        }
    }

    fn parse(s: &str) -> Self {
        Self::WRITTEN
            .iter()
            .find(|(_, text)| *text == s)
            .map_or(Decision::Unknown, |(decision, _)| *decision)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEntry {
    /// Milliseconds since 1970 (UTC).
    pub at_ms: i64,
    /// Client declared by the agent (informational: the client itself says so).
    pub client: String,
    pub connection: String,
    pub statement: String,
    pub decision: Decision,
    pub rows: Option<i64>,
    pub duration_ms: Option<i64>,
    /// Reason for the rejection or error message.
    pub detail: Option<String>,
    /// The `spelaiondb mcp` process that made the call (ADR-033); `None` before 0.7.
    pub session: Option<String>,
    /// The MCP tool called (`run_query`, `execute_write`…); `None` before 0.7.
    pub tool: Option<String>,
    /// Why a refused or failed call ended so (SDB-374); `None` when it was executed, and for
    /// entries written before 0.13.
    pub code: Option<FailureCode>,
    /// The folder of `connection` (ADR-075): the repository's canonical root as the MCP server
    /// serves it; `None` for a personal connection, and for entries written before 0.17.
    pub folder: Option<String>,
    /// The database the statement ran in (SDB-32), where the engine has one to tell apart from
    /// the connection; `None` otherwise, for a call that never reached a session, and for
    /// entries written before 0.18.
    pub database: Option<String>,
    /// How a person's approval of this write ended (ADR-071); `None` where none was asked, and
    /// for entries written before 0.19.
    pub approval: Option<AuditApproval>,
    /// When the approval was asked, in milliseconds since 1970 (UTC).
    pub approval_asked_ms: Option<i64>,
    /// When the wait for it ended: the answer, the refusal, the deadline or the withdrawal.
    pub approval_answered_ms: Option<i64>,
}

/// How asking a person to approve an agent's write ended (ADR-071), as the audit keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AuditApproval {
    /// A person approved this statement.
    Approved,
    /// A person denied it.
    Denied,
    /// No app was running to ask.
    NoApp,
    /// The app refused the request (another version, a wrong token, no approvals served).
    Refused,
    /// Too many requests already waited in the app.
    TooManyWaiting,
    /// The app closed, or its connection dropped, while the request waited.
    Lost,
    /// The app answered something that is not an answer for this request and statement.
    UnreadableAnswer,
    /// Nobody answered before the deadline; the request was withdrawn.
    NoAnswer,
    /// The AI client cancelled the call; the request was withdrawn.
    Withdrawn,
    /// A value this build does not know (written by a newer one). Never written.
    Unknown,
}

impl AuditApproval {
    /// Every value that is written.
    pub const WRITTEN: [AuditApproval; 9] = [
        AuditApproval::Approved,
        AuditApproval::Denied,
        AuditApproval::NoApp,
        AuditApproval::Refused,
        AuditApproval::TooManyWaiting,
        AuditApproval::Lost,
        AuditApproval::UnreadableAnswer,
        AuditApproval::NoAnswer,
        AuditApproval::Withdrawn,
    ];

    /// Its stable text; `None` for [`AuditApproval::Unknown`], which is never written.
    pub fn as_str(self) -> Option<&'static str> {
        Some(match self {
            AuditApproval::Approved => "approved",
            AuditApproval::Denied => "denied",
            AuditApproval::NoApp => "no_app",
            AuditApproval::Refused => "refused",
            AuditApproval::TooManyWaiting => "too_many_waiting",
            AuditApproval::Lost => "lost",
            AuditApproval::UnreadableAnswer => "unreadable_answer",
            AuditApproval::NoAnswer => "no_answer",
            AuditApproval::Withdrawn => "withdrawn",
            AuditApproval::Unknown => return None,
        })
    }

    /// The value `s` names, or [`AuditApproval::Unknown`].
    pub fn parse(s: &str) -> Self {
        Self::WRITTEN
            .into_iter()
            .find(|value| value.as_str() == Some(s))
            .unwrap_or(AuditApproval::Unknown)
    }
}

/// Why an agent's call was refused or failed, as a stable code agents and the Activity tab can
/// read without parsing English (ADR-060, SDB-374). The store keeps it beside the decision; the
/// core decides which one applies and whether running the call again makes sense
/// (`spelaion_core::agent_state`). A code carries no data: no secret, no SQL, no path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FailureCode {
    /// The session was lost during the call (the server ended it, the network or its tunnel
    /// went down). The next call opens a new one.
    SessionLost,
    /// The connection could not be opened.
    ConnectionUnavailable,
    /// The connection does not exist or is not exposed to agents, or nothing is exposed.
    NotExposed,
    /// A host key the user has not accepted, or one that changed.
    NotTrusted,
    /// Agents may only read this connection.
    ReadOnly,
    /// A barrier of SpelaionDB refused the statement before it was sent.
    RefusedByGuard,
    /// The statement calls a function that is not on the list agents may call on the
    /// connection (ADR-072); nothing was sent.
    FunctionNotListed,
    /// The engine or server has no barrier agents can rely on.
    EngineWithoutBarrier,
    /// The engine's plugin is not installed.
    PluginMissing,
    /// The statement was cancelled.
    Cancelled,
    /// The statement exceeded the time limit.
    TimedOut,
    /// The database refused or failed the statement.
    StatementFailed,
    /// The call's arguments do not go together (a plan page without a plan, for instance).
    InvalidArguments,
    /// Something went wrong inside SpelaionDB.
    Internal,
    /// A person denied the write in the app (ADR-071); nothing ran.
    ApprovalDenied,
    /// The write needs a person's approval and nobody could be asked (no app open, too many
    /// requests waiting, the app closed while it waited); nothing ran.
    ApprovalUnavailable,
    /// Nobody answered the request for approval in time; it was withdrawn and nothing ran.
    ApprovalTimedOut,
    /// A code this build does not know (written by a newer one): read as unknown, never as one
    /// of the others (SDB-376). Never written.
    Unknown,
}

impl FailureCode {
    /// Every code that is written, as its text: the same words agents get.
    pub const WRITTEN: [FailureCode; 17] = [
        FailureCode::SessionLost,
        FailureCode::ConnectionUnavailable,
        FailureCode::NotExposed,
        FailureCode::NotTrusted,
        FailureCode::ReadOnly,
        FailureCode::RefusedByGuard,
        FailureCode::FunctionNotListed,
        FailureCode::EngineWithoutBarrier,
        FailureCode::PluginMissing,
        FailureCode::Cancelled,
        FailureCode::TimedOut,
        FailureCode::StatementFailed,
        FailureCode::InvalidArguments,
        FailureCode::Internal,
        FailureCode::ApprovalDenied,
        FailureCode::ApprovalUnavailable,
        FailureCode::ApprovalTimedOut,
    ];

    /// Its stable text; `None` for [`FailureCode::Unknown`], which is never written.
    pub fn as_str(self) -> Option<&'static str> {
        Some(match self {
            FailureCode::SessionLost => "session_lost",
            FailureCode::ConnectionUnavailable => "connection_unavailable",
            FailureCode::NotExposed => "not_exposed",
            FailureCode::NotTrusted => "not_trusted",
            FailureCode::ReadOnly => "read_only",
            FailureCode::RefusedByGuard => "refused_by_guard",
            FailureCode::FunctionNotListed => "function_not_listed",
            FailureCode::EngineWithoutBarrier => "engine_without_barrier",
            FailureCode::PluginMissing => "plugin_missing",
            FailureCode::Cancelled => "cancelled",
            FailureCode::TimedOut => "timed_out",
            FailureCode::StatementFailed => "statement_failed",
            FailureCode::InvalidArguments => "invalid_arguments",
            FailureCode::Internal => "internal",
            FailureCode::ApprovalDenied => "approval_denied",
            FailureCode::ApprovalUnavailable => "approval_unavailable",
            FailureCode::ApprovalTimedOut => "approval_timed_out",
            FailureCode::Unknown => return None,
        })
    }

    /// The code `s` names, or [`FailureCode::Unknown`].
    pub fn parse(s: &str) -> Self {
        Self::WRITTEN
            .into_iter()
            .find(|code| code.as_str() == Some(s))
            .unwrap_or(FailureCode::Unknown)
    }
}

impl AuditEntry {
    pub fn now(client: &str, connection: &str, statement: &str, decision: Decision) -> Self {
        Self {
            at_ms: now_ms(),
            client: client.into(),
            connection: connection.into(),
            statement: statement.into(),
            decision,
            rows: None,
            duration_ms: None,
            detail: None,
            session: None,
            tool: None,
            code: None,
            folder: None,
            database: None,
            approval: None,
            approval_asked_ms: None,
            approval_answered_ms: None,
        }
    }
}

/// Which audit entries to show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditFilter {
    /// Text the statement contains (literal, case-insensitive for ASCII).
    pub search: String,
    pub tool: Option<String>,
    pub decision: Option<Decision>,
    pub session: Option<String>,
    /// Only the entries of one folder, or only those with none (ADR-075).
    pub folder: Option<AuditFolder>,
    /// Only the entries that ended with this code (ADR-072, point 7: `function_not_listed`).
    /// [`FailureCode::Unknown`] keeps the entries whose code this build does not know.
    pub code: Option<FailureCode>,
}

/// How many entries of one connection share a refusal text (ADR-072, point 7), for the
/// Activity tab's counts; the core reads the function's name from the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditDetailCount {
    pub folder: Option<String>,
    pub connection: String,
    pub detail: String,
    pub count: i64,
}

/// The folder an audit filter keeps (ADR-075).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditFolder {
    /// Entries whose connection is of this folder: its canonical root, as recorded.
    Folder(String),
    /// Entries with no folder: on a personal connection, or written before 0.17.
    NoFolder,
}

/// An audit entry with its position in the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRecord {
    pub id: i64,
    pub entry: AuditEntry,
}

/// The calls of one `spelaiondb mcp` process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditSession {
    pub session: String,
    pub client: String,
    pub started_ms: i64,
    pub ended_ms: i64,
    pub calls: i64,
    pub refused: i64,
    pub failed: i64,
}

/// `where …` and its parameters for a filter.
fn audit_where(filter: &AuditFilter) -> (String, Vec<String>) {
    let mut clauses = Vec::new();
    let mut params = Vec::new();
    if !filter.search.is_empty() {
        let escaped = filter
            .search
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        params.push(format!("%{escaped}%"));
        clauses.push(format!("statement like ?{} escape '\\'", params.len()));
    }
    if let Some(tool) = &filter.tool {
        params.push(tool.clone());
        clauses.push(format!("tool = ?{}", params.len()));
    }
    if let Some(decision) = filter.decision {
        match decision.as_str() {
            Some(text) => {
                params.push(text.into());
                clauses.push(format!("decision = ?{}", params.len()));
            }
            // Every record whose decision is none of the known ones.
            None => {
                let mut known = Vec::new();
                for (_, text) in Decision::WRITTEN {
                    params.push(text.into());
                    known.push(format!("?{}", params.len()));
                }
                clauses.push(format!("decision not in ({})", known.join(", ")));
            }
        }
    }
    if let Some(session) = &filter.session {
        params.push(session.clone());
        clauses.push(format!("session = ?{}", params.len()));
    }
    match &filter.folder {
        Some(AuditFolder::Folder(folder)) => {
            params.push(folder.clone());
            clauses.push(format!("folder = ?{}", params.len()));
        }
        Some(AuditFolder::NoFolder) => clauses.push("folder is null".into()),
        None => {}
    }
    if let Some(code) = filter.code {
        match code.as_str() {
            Some(text) => {
                params.push(text.into());
                clauses.push(format!("code = ?{}", params.len()));
            }
            // Every record with a code none of the known ones.
            None => {
                let mut known = Vec::new();
                for written in FailureCode::WRITTEN {
                    if let Some(text) = written.as_str() {
                        params.push(text.into());
                        known.push(format!("?{}", params.len()));
                    }
                }
                clauses.push(format!(
                    "code is not null and code not in ({})",
                    known.join(", ")
                ));
            }
        }
    }
    let clause = if clauses.is_empty() {
        String::new()
    } else {
        format!("where {}", clauses.join(" and "))
    };
    (clause, params)
}

fn audit_row(r: &rusqlite::Row) -> rusqlite::Result<AuditRecord> {
    let decision: String = r.get(5)?;
    let code: Option<String> = r.get(11)?;
    let approval: Option<String> = r.get(14)?;
    Ok(AuditRecord {
        id: r.get(0)?,
        entry: AuditEntry {
            at_ms: r.get(1)?,
            client: r.get(2)?,
            connection: r.get(3)?,
            statement: r.get(4)?,
            decision: Decision::parse(&decision),
            rows: r.get(6)?,
            duration_ms: r.get(7)?,
            detail: r.get(8)?,
            session: r.get(9)?,
            tool: r.get(10)?,
            code: code.as_deref().map(FailureCode::parse),
            folder: r.get(12)?,
            database: r.get(13)?,
            approval: approval.as_deref().map(AuditApproval::parse),
            approval_asked_ms: r.get(15)?,
            approval_answered_ms: r.get(16)?,
        },
    })
}

/// How `spelaiondb mcp` writes a query's rows for the agent when the call does not say
/// (ADR-033).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ToolOutput {
    /// An object with the columns and the rows as arrays.
    #[default]
    Json,
    /// TOON: one header with the column names, then one line of values per row.
    Toon,
}

impl ToolOutput {
    pub fn as_str(self) -> &'static str {
        match self {
            ToolOutput::Json => "json",
            ToolOutput::Toon => "toon",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "json" => Some(ToolOutput::Json),
            "toon" => Some(ToolOutput::Toon),
            _ => None,
        }
    }
}

/// Local database. Used by the app and `spelaiondb mcp` at the same time: WAL mode and waiting on locks.
/// A connection's explorer filter (ADR-025): include and exclude patterns for its schemas,
/// objects and columns. Empty lists show everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExplorerFilter {
    pub schema_include: Vec<String>,
    pub schema_exclude: Vec<String>,
    pub object_include: Vec<String>,
    pub object_exclude: Vec<String>,
    pub column_include: Vec<String>,
    pub column_exclude: Vec<String>,
}

impl ExplorerFilter {
    fn lists(&self) -> [&Vec<String>; 6] {
        [
            &self.schema_include,
            &self.schema_exclude,
            &self.object_include,
            &self.object_exclude,
            &self.column_include,
            &self.column_exclude,
        ]
    }

    pub fn is_empty(&self) -> bool {
        self.lists().iter().all(|list| list.is_empty())
    }

    fn lists_of(&mut self, kind: FilterKind) -> (&mut Vec<String>, &mut Vec<String>) {
        match kind {
            FilterKind::Schemas => (&mut self.schema_include, &mut self.schema_exclude),
            FilterKind::Objects => (&mut self.object_include, &mut self.object_exclude),
            FilterKind::Columns => (&mut self.column_include, &mut self.column_exclude),
        }
    }

    /// "Hide": adds a pattern to the excluded ones of a kind.
    pub fn hide(&mut self, kind: FilterKind, pattern: &str) {
        let (_, exclude) = self.lists_of(kind);
        if !exclude.iter().any(|p| p == pattern) {
            exclude.push(pattern.to_string());
        }
    }

    /// "Show only": the patterns become the only included ones of a kind, and stop being
    /// excluded.
    pub fn show_only(&mut self, kind: FilterKind, patterns: &[String]) {
        let (include, exclude) = self.lists_of(kind);
        *include = patterns.to_vec();
        exclude.retain(|p| !patterns.contains(p));
    }
}

/// The three kinds of names an explorer filter has patterns for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterKind {
    Schemas,
    Objects,
    Columns,
}

/// Patterns are kept one per line: blank ones are dropped and none may contain a line break.
fn pattern_lines(patterns: &[String]) -> Result<String, StoreError> {
    let mut lines = Vec::new();
    for pattern in patterns {
        let pattern = pattern.trim();
        if pattern.contains(['\n', '\r']) {
            return Err(StoreError::new(
                "a filter pattern cannot contain a line break".into(),
            ));
        }
        if !pattern.is_empty() {
            lines.push(pattern);
        }
    }
    Ok(lines.join("\n"))
}

fn patterns_of(lines: &str) -> Vec<String> {
    lines
        .lines()
        .filter(|line| !line.is_empty())
        .map(String::from)
        .collect()
}

/// An object bookmarked in the explorer (ADR-026), personal like the explorer filters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    pub connection: String,
    /// The other database of the connection it is in (ADR-074, SDB-505); `None` for the
    /// connection's own, as every bookmark made before databases had a level.
    pub database: Option<String>,
    /// The schema the object is in, or the schema itself (with an empty `name`).
    pub schema: String,
    pub name: String,
    pub kind: BookmarkKind,
    /// What tells same-name objects apart (a function's arguments); empty if nothing.
    pub detail: String,
}

/// What a bookmark points at (SDB-376): a schema, a relation or another object of a schema,
/// by the kinds the drivers give. Stored as its text; a row with a kind this build does not
/// know is not read as a bookmark at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookmarkKind {
    Schema,
    Table,
    PartitionedTable,
    View,
    MaterializedView,
    ForeignTable,
    Collection,
    NodeLabel,
    RelationshipType,
    Function,
    Procedure,
    Aggregate,
    Sequence,
    Trigger,
    Enum,
    Domain,
    Type,
    Event,
    Synonym,
    Sink,
    Connection,
    Secret,
}

impl BookmarkKind {
    pub const ALL: [BookmarkKind; 22] = [
        Self::Schema,
        Self::Table,
        Self::PartitionedTable,
        Self::View,
        Self::MaterializedView,
        Self::ForeignTable,
        Self::Collection,
        Self::NodeLabel,
        Self::RelationshipType,
        Self::Function,
        Self::Procedure,
        Self::Aggregate,
        Self::Sequence,
        Self::Trigger,
        Self::Enum,
        Self::Domain,
        Self::Type,
        Self::Event,
        Self::Synonym,
        Self::Sink,
        Self::Connection,
        Self::Secret,
    ];

    /// Its text in the store: the kind's name as the drivers give it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Schema => "schema",
            Self::Table => "table",
            Self::PartitionedTable => "partitioned_table",
            Self::View => "view",
            Self::MaterializedView => "materialized_view",
            Self::ForeignTable => "foreign_table",
            Self::Collection => "collection",
            Self::NodeLabel => "node_label",
            Self::RelationshipType => "relationship_type",
            Self::Function => "function",
            Self::Procedure => "procedure",
            Self::Aggregate => "aggregate",
            Self::Sequence => "sequence",
            Self::Trigger => "trigger",
            Self::Enum => "enum",
            Self::Domain => "domain",
            Self::Type => "type",
            Self::Event => "event",
            Self::Synonym => "synonym",
            Self::Sink => "sink",
            Self::Connection => "connection",
            Self::Secret => "secret",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == text)
    }
}

/// How the explorer shows its tree, shared by every workspace in this user directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExplorerPreferences {
    /// System schemas (`pg_catalog`, `information_schema`, `sys`…) and built-in roles and
    /// logins. Off by default.
    pub show_system: bool,
    /// Names in alphabetical order rather than the database's; on by default. Columns always
    /// keep their table's order.
    pub sort_alphabetically: bool,
    /// Alphabetical order ignores case (`b` between `A` and `C`); on by default.
    pub sort_ignore_case: bool,
    /// Folders (roles, tablespaces…) before the schemas next to them; off by default.
    pub folders_first: bool,
    /// Only the connections that are connected (opened in the explorer or used by a tab);
    /// off by default.
    pub connected_only: bool,
    /// Filters go into the catalog queries, so big catalogs are not read whole (ADR-025);
    /// on by default. Off, every name is read and filtered on this computer.
    pub server_side_filters: bool,
    /// The tree follows the active editor tab, showing its connection, schema and table
    /// ("Link with editor", ADR-026); off by default.
    pub link_with_editor: bool,
    /// How many recently used connections the explorer's "Recent connections" section lists
    /// (SDB-708), 1 to [`MAX_RECENT_CONNECTIONS`]; 5 by default.
    pub recent_connections: u32,
}

/// The default of [`ExplorerPreferences::recent_connections`].
pub const DEFAULT_SHOWN_RECENT_CONNECTIONS: u32 = 5;

impl Default for ExplorerPreferences {
    fn default() -> Self {
        Self {
            show_system: false,
            sort_alphabetically: true,
            sort_ignore_case: true,
            folders_first: false,
            connected_only: false,
            server_side_filters: true,
            link_with_editor: false,
            recent_connections: DEFAULT_SHOWN_RECENT_CONNECTIONS,
        }
    }
}

/// How many recent folders are remembered (SDB-397).
pub const MAX_RECENT_FOLDERS: usize = 10;

/// A path a recent folder may have: absolute, on one line, of a sane length.
fn valid_folder_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.chars().any(char::is_control)
        && std::path::Path::new(path).is_absolute()
}

/// Whether two paths name the same folder: case and slashes are ignored on Windows.
fn same_folder(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        let fold = |p: &str| p.replace('/', "\\").trim_end_matches('\\').to_lowercase();
        fold(a) == fold(b)
    } else {
        a.trim_end_matches('/') == b.trim_end_matches('/')
    }
}

/// The interface sizes the user may choose (SDB-389), in percent of the normal size: the
/// whole window is drawn at that scale, every size the other settings give included.
pub const INTERFACE_SIZES: [u16; 5] = [90, 100, 110, 125, 150];
/// The interface size until the user chooses another.
pub const DEFAULT_INTERFACE_SIZE: u16 = 100;
/// The editor's zoom steps (SDB-389), in percent of the editor's own font size and line
/// height: Ctrl+= and Ctrl+- move to the next step, Ctrl+0 goes back to 100.
pub const EDITOR_ZOOMS: [u16; 11] = [50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200];
/// The editor's zoom until the user zooms.
pub const DEFAULT_EDITOR_ZOOM: u16 = 100;

/// Personal SQL editor and formatter preferences. Values are checked before storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorPreferences {
    pub font: String,
    pub font_size: u8,
    pub line_height: u8,
    /// The editor's zoom, one of [`EDITOR_ZOOMS`]: it multiplies `font_size` and
    /// `line_height`, so going back to 100 gives the sizes chosen in Settings again.
    pub zoom: u16,
    pub tab_size: u8,
    pub line_numbers: bool,
    pub word_wrap: bool,
    pub keyword_case: String,
    pub indent: u8,
    pub comma_position: String,
}
impl Default for EditorPreferences {
    fn default() -> Self {
        Self {
            font: "system".into(),
            font_size: 13,
            line_height: 18,
            zoom: DEFAULT_EDITOR_ZOOM,
            tab_size: 2,
            line_numbers: true,
            word_wrap: false,
            keyword_case: "preserve".into(),
            indent: 2,
            comma_position: "trailing".into(),
        }
    }
}
impl EditorPreferences {
    fn validate(&self) -> Result<(), StoreError> {
        if !["system", "Consolas", "Cascadia Code", "Courier New"].contains(&self.font.as_str())
            || !(10..=32).contains(&self.font_size)
            || !(14..=48).contains(&self.line_height)
            || self.line_height < self.font_size
            || !EDITOR_ZOOMS.contains(&self.zoom)
            || !(1..=8).contains(&self.tab_size)
            || !(1..=8).contains(&self.indent)
            || !["preserve", "upper", "lower"].contains(&self.keyword_case.as_str())
            || !["leading", "trailing"].contains(&self.comma_position.as_str())
        {
            return Err(StoreError::new("invalid editor preferences".into()));
        }
        Ok(())
    }
}

/// The result tabs an editor tab keeps until the user chooses another number.
pub const DEFAULT_RESULT_TABS: u32 = 20;
/// The most result tabs an editor tab may be set to keep.
pub const MAX_RESULT_TABS: u32 = 100;

/// How the result grid draws its cells and how many result tabs an editor tab keeps, shared
/// by every workspace in this user directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridPreferences {
    /// Wrap long text in the cell viewer; on by default.
    pub viewer_wrap: bool,
    /// Every other row tinted; on by default.
    pub zebra: bool,
    /// NULL cells read `NULL` (dimmed); on by default. Off, they are drawn empty.
    pub null_text: bool,
    /// Boolean columns drawn as checkboxes instead of `true` / `false`; off by default.
    pub bool_checkboxes: bool,
    /// How many result tabs an editor tab keeps (SDB-378), from 1 to [`MAX_RESULT_TABS`]:
    /// past it, the oldest result that is not pinned is closed.
    pub result_tabs: u32,
    /// Values colored by their type (numbers, text, dates, booleans, NULL); off by default.
    pub colorize: bool,
    /// The column header shows the column's type under its name; on by default.
    pub header_type: bool,
    /// The column header shows the column's comment, where it is known; off by default.
    pub header_comment: bool,
    /// The grid's own font size in pixels (SDB-385), from [`MIN_GRID_FONT`] to
    /// [`MAX_GRID_FONT`]: not the editor's, nor the interface's.
    pub font_size: u32,
}

/// The grid's font size until the user chooses another, and its bounds, in pixels.
pub const DEFAULT_GRID_FONT: u32 = 12;
pub const MIN_GRID_FONT: u32 = 10;
pub const MAX_GRID_FONT: u32 = 20;

/// How the grid shows values (SDB-385), as the user set it: `strftime` patterns for dates,
/// times and timestamps, a number's marks, a display time zone and how binary reads. Kept as
/// text; the core checks it before it is saved and reads it leniently (a value it does not
/// know is the default). An empty text means "as the database prints it".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayPreferences {
    /// Everything as the database prints it, whatever the other settings say; on by default.
    pub as_stored: bool,
    pub date: String,
    pub time: String,
    pub timestamp: String,
    pub grouping: String,
    pub decimal: String,
    pub time_zone: String,
    pub binary: String,
}

impl Default for DisplayPreferences {
    fn default() -> Self {
        Self {
            as_stored: true,
            date: String::new(),
            time: String::new(),
            timestamp: String::new(),
            grouping: String::new(),
            decimal: String::new(),
            time_zone: String::new(),
            binary: String::new(),
        }
    }
}

impl Default for GridPreferences {
    fn default() -> Self {
        Self {
            viewer_wrap: true,
            zebra: true,
            null_text: true,
            bool_checkboxes: false,
            result_tabs: DEFAULT_RESULT_TABS,
            colorize: false,
            header_type: true,
            header_comment: false,
            font_size: DEFAULT_GRID_FONT,
        }
    }
}

/// The copy defaults (SDB-388): what "Copy special…" chose last, for every workspace in this
/// user directory. Kept as text; the core checks what they mean before they are saved and
/// reads them leniently (`spelaion-core`'s `History::copy_defaults`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyPreferences {
    /// One character.
    pub delimiter: String,
    /// One character, or empty: never quoted.
    pub quote: String,
    /// `lf` or `crlf`.
    pub row_delimiter: String,
    pub null_text: String,
    pub header: bool,
    pub row_numbers: bool,
}

impl Default for CopyPreferences {
    fn default() -> Self {
        Self {
            delimiter: "\t".into(),
            quote: "\"".into(),
            row_delimiter: "lf".into(),
            null_text: String::new(),
            header: true,
            row_numbers: false,
        }
    }
}

/// What a script run does by default when a statement fails (ADR-035); each run may choose
/// another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScriptErrorMode {
    #[default]
    Stop,
    Continue,
    Ask,
}

impl ScriptErrorMode {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "stop" => Some(ScriptErrorMode::Stop),
            "continue" => Some(ScriptErrorMode::Continue),
            "ask" => Some(ScriptErrorMode::Ask),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            ScriptErrorMode::Stop => "stop",
            ScriptErrorMode::Continue => "continue",
            ScriptErrorMode::Ask => "ask",
        }
    }
}

/// How scripts run from the editor, shared by every workspace in this user directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptPreferences {
    /// What a run does when a statement fails; stop by default.
    pub on_error: ScriptErrorMode,
    /// A system notification when a run that took at least `notify_after_seconds` finishes
    /// while the app is in the background; off by default.
    pub notify: bool,
    pub notify_after_seconds: u32,
    /// Seconds "Run anyway" stays disabled in the confirmation of a risky statement, so it is
    /// never pressed on reflex; 0 (the default) enables it at once. Only a pause: whether to
    /// confirm is the core's decision (`guard.rs`), never this setting's.
    pub confirm_delay_seconds: u32,
    /// In a transaction, roll back only a failed statement, with a savepoint the core sets
    /// before each one (ADR-086), on the engines whose errors abort the whole transaction; off
    /// by default: one more round trip per statement.
    pub statement_savepoints: bool,
}

impl ScriptPreferences {
    /// Longest notification threshold accepted: a day.
    pub const MAX_NOTIFY_AFTER: u32 = 86_400;
    /// Longest pause before "Run anyway".
    pub const MAX_CONFIRM_DELAY: u32 = 10;
}

impl Default for ScriptPreferences {
    fn default() -> Self {
        Self {
            on_error: ScriptErrorMode::Stop,
            notify: false,
            notify_after_seconds: 30,
            confirm_delay_seconds: 0,
            statement_savepoints: false,
        }
    }
}

/// Correlates a durable MCP write intent with its one final audit record.
#[derive(Debug)]
pub struct WriteIntent(String);

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| StoreError::new(e.to_string()))?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "wal")?;
        let mut store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    /// A store that lives only in memory, with every migration: for checking rows from outside
    /// (a settings file, SDB-31) with the same triggers and readers before the user's store is
    /// touched.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let mut store = Self {
            conn: Connection::open_in_memory()?,
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&mut self) -> Result<(), StoreError> {
        // Re-read the version only after taking the writer lock: another process may
        // have migrated while this connection waited for the lock.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let Ok(current) = usize::try_from(version) else {
            return Err(StoreError::new(format!(
                "the local database has an unknown schema version ({version})"
            )));
        };
        if current > MIGRATIONS.len() {
            return Err(StoreError {
                message: format!(
                    "the local database is from a newer version of SpelaionDB (schema {version})"
                ),
                newer_schema: Some(version),
            });
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
            // Which step failed tells a store left half-way by another build (SDB-283).
            let step = |e: rusqlite::Error| {
                StoreError::new(format!(
                    "could not update the local database to schema {}: {e}",
                    i + 1
                ))
            };
            tx.execute_batch(sql).map_err(step)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)
                .map_err(step)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn record(&self, entry: &AuditEntry) -> Result<(), StoreError> {
        self.record_outcome(entry, None)
    }

    /// Sync the intent to disk before dispatch. An interrupted write stays visible with
    /// unknown outcome until a matching completion arrives or the user clears the log.
    pub fn begin_write(&self, entry: &AuditEntry) -> Result<WriteIntent, StoreError> {
        self.conn.pragma_update(None, "synchronous", "FULL")?;
        let id = self
            .conn
            .query_row("select lower(hex(randomblob(16)))", [], |row| {
                row.get::<_, String>(0)
            })?;
        self.insert_audit(entry, "write_intent", Some(&id))?;
        Ok(WriteIntent(id))
    }

    pub fn finish_write(&self, intent: WriteIntent, entry: &AuditEntry) -> Result<(), StoreError> {
        self.record_outcome(entry, Some(&intent.0))
    }

    fn record_outcome(&self, entry: &AuditEntry, write_id: Option<&str>) -> Result<(), StoreError> {
        let Some(decision) = entry.decision.as_str() else {
            return Err(StoreError::new(
                "an audit record needs a known decision".into(),
            ));
        };
        self.insert_audit(entry, decision, write_id)
    }

    fn insert_audit(
        &self,
        entry: &AuditEntry,
        decision: &str,
        write_id: Option<&str>,
    ) -> Result<(), StoreError> {
        let code = match entry.code {
            None => None,
            Some(code) => Some(code.as_str().ok_or_else(|| {
                StoreError::new("an audit record's code must be a known one".into())
            })?),
        };
        let approval = match entry.approval {
            None => None,
            Some(approval) => Some(approval.as_str().ok_or_else(|| {
                StoreError::new("an audit record's approval must be a known one".into())
            })?),
        };
        self.conn.execute(
            "insert into audit (at_ms, client, connection, statement, decision, rows, duration_ms, detail, session, tool, code, folder, database, approval, approval_asked_ms, approval_answered_ms, write_id)
             values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                entry.at_ms,
                entry.client,
                entry.connection,
                entry.statement,
                decision,
                entry.rows,
                entry.duration_ms,
                entry.detail,
                entry.session,
                entry.tool,
                code,
                entry.folder,
                entry.database.as_deref().filter(|database| !database.is_empty()),
                approval,
                entry.approval_asked_ms,
                entry.approval_answered_ms,
                write_id
            ],
        )?;
        Ok(())
    }

    /// Latest entries, from newest to oldest.
    pub fn recent(&self, limit: usize) -> Result<Vec<AuditEntry>, StoreError> {
        Ok(self
            .audit_events(&AuditFilter::default(), limit, 0)?
            .into_iter()
            .map(|r| r.entry)
            .collect())
    }

    /// The entries `filter` keeps, newest first.
    pub fn audit_events(
        &self,
        filter: &AuditFilter,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<AuditRecord>, StoreError> {
        let (clause, mut params) = audit_where(filter);
        params.push(limit.min(i64::MAX as usize).to_string());
        params.push(offset.min(i64::MAX as usize).to_string());
        let sql = format!(
            "select id, at_ms, client, connection, statement, decision, rows, duration_ms, detail, session, tool, code, folder, database, approval, approval_asked_ms, approval_answered_ms
             from audit_activity {clause} order by id desc limit cast(?{} as integer) offset cast(?{} as integer)",
            params.len() - 1,
            params.len()
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), audit_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// How many entries `filter` keeps per folder, connection and detail, most first. Entries
    /// without a detail are left out.
    pub fn audit_detail_counts(
        &self,
        filter: &AuditFilter,
    ) -> Result<Vec<AuditDetailCount>, StoreError> {
        let (clause, params) = audit_where(filter);
        let clause = if clause.is_empty() {
            "where detail is not null".to_string()
        } else {
            format!("{clause} and detail is not null")
        };
        let mut stmt = self.conn.prepare(&format!(
            "select folder, connection, detail, count(*) from audit {clause}
             group by folder, connection, detail order by count(*) desc, connection, detail"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
            Ok(AuditDetailCount {
                folder: r.get(0)?,
                connection: r.get(1)?,
                detail: r.get(2)?,
                count: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// How many entries `filter` keeps.
    pub fn audit_count(&self, filter: &AuditFilter) -> Result<i64, StoreError> {
        let (clause, params) = audit_where(filter);
        Ok(self.conn.query_row(
            &format!("select count(*) from audit_activity {clause}"),
            rusqlite::params_from_iter(params.iter()),
            |r| r.get(0),
        )?)
    }

    /// The tools seen in the log, for the page's filter.
    pub fn audit_tools(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare(
            "select distinct tool from audit_activity where tool is not null order by tool",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The folders seen in the log (ADR-075), for the page's filter; entries with none are not
    /// in it.
    pub fn audit_folders(&self) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.conn.prepare(
            "select distinct folder from audit_activity where folder is not null order by folder",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The latest `spelaiondb mcp` processes and their calls, newest first. Calls recorded
    /// before sessions were (0.7) belong to none.
    pub fn audit_sessions(&self, limit: usize) -> Result<Vec<AuditSession>, StoreError> {
        let mut stmt = self.conn.prepare(
            "select session, min(client), min(at_ms), max(at_ms), count(*),
                    sum(decision = ?2), sum(decision = ?3)
             from audit_activity where session is not null
             group by session order by max(id) desc limit ?1",
        )?;
        let limit = limit.min(i64::MAX as usize) as i64;
        let rejected = Decision::Rejected.as_str();
        let failed = Decision::Failed.as_str();
        let rows = stmt.query_map(params![limit, rejected, failed], |r| {
            Ok(AuditSession {
                session: r.get(0)?,
                client: r.get(1)?,
                started_ms: r.get(2)?,
                ended_ms: r.get(3)?,
                calls: r.get(4)?,
                refused: r.get(5)?,
                failed: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Empties the audit log at the user's request, leaving one record that says when and how
    /// many entries went. The triggers that keep the log append-only are lifted only inside
    /// this transaction, so nothing else can delete or change an entry.
    pub fn clear_audit(&mut self, client: &str) -> Result<i64, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed: i64 = tx.query_row("select count(*) from audit_activity", [], |r| r.get(0))?;
        tx.execute_batch(
            "drop trigger audit_no_delete;
             delete from audit;
             create trigger audit_no_delete before delete on audit begin select raise(abort, 'the audit log cannot be deleted'); end;",
        )?;
        let mut record = AuditEntry::now(client, "", "", Decision::Cleared);
        record.detail = Some(format!("{removed} entries cleared"));
        tx.execute(
            "insert into audit (at_ms, client, connection, statement, decision, detail)
             values (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                record.at_ms,
                record.client,
                record.connection,
                record.statement,
                record.decision.as_str(),
                record.detail
            ],
        )?;
        tx.commit()?;
        Ok(removed)
    }

    /// Saves a query under `name` in `workspace`, replacing one with the same name there.
    /// Returns its identifier.
    pub fn save_snippet(
        &self,
        workspace: &str,
        name: &str,
        statement: &str,
        connection: &str,
    ) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "insert into snippets (workspace, name, statement, connection, updated_ms)
             values (?1, ?2, ?3, ?4, ?5)
             on conflict (workspace, name) do update set
                 statement = excluded.statement,
                 connection = excluded.connection,
                 updated_ms = excluded.updated_ms
             returning id",
            params![workspace, name, statement, connection, now_ms()],
            |r| r.get(0),
        )?)
    }

    /// Saved queries of `workspace` and the personal ones (empty workspace), by name; `search`
    /// keeps those whose name or SQL contains it, ignoring case.
    pub fn snippets(&self, workspace: &str, search: &str) -> Result<Vec<Snippet>, StoreError> {
        let pattern = format!(
            "%{}%",
            search
                .trim()
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let mut statement = self.conn.prepare(
            "select id, workspace, name, statement, connection, updated_ms, folder_id from snippets
             where workspace in (?1, '')
               and (name like ?2 escape '\\' or statement like ?2 escape '\\')
             order by name collate nocase, id",
        )?;
        let rows = statement.query_map(params![workspace, pattern], |r| {
            Ok(Snippet {
                id: r.get(0)?,
                workspace: r.get(1)?,
                name: r.get(2)?,
                statement: r.get(3)?,
                connection: r.get(4)?,
                updated_ms: r.get(5)?,
                folder_id: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Deletes a saved query; `false` if it did not exist.
    pub fn delete_snippet(&self, id: i64) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .execute("delete from snippets where id = ?1", params![id])?
            > 0)
    }

    /// Inserts only when history is currently enabled for this connection.
    pub fn record_history(&self, entry: &NewHistoryEntry) -> Result<(), StoreError> {
        self.conn.execute(
            "insert into history (at_ms, workspace, connection, statement, duration_ms, rows, error, cancelled)
             select ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8
             where coalesce((select enabled from history_preferences
                             where workspace = ?2 and connection = ?3), 1)",
            params![
                entry.at_ms,
                entry.workspace,
                entry.connection,
                entry.statement,
                entry.duration_ms,
                entry.rows,
                entry.error,
                entry.cancelled
            ],
        )?;
        Ok(())
    }

    /// A personal setting: no preference means history is enabled.
    pub fn history_enabled(&self, workspace: &str, connection: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .query_row(
                "select enabled from history_preferences where workspace = ?1 and connection = ?2",
                params![workspace, connection],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(true))
    }

    /// Stops future records without removing earlier history. `record_history` checks this
    /// setting atomically at insertion too, so disabling it also covers in-flight queries.
    pub fn set_history_enabled(
        &self,
        workspace: &str,
        connection: &str,
        enabled: bool,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "insert into history_preferences (workspace, connection, enabled) values (?1, ?2, ?3)
             on conflict (workspace, connection) do update set enabled = excluded.enabled",
            params![workspace, connection, enabled],
        )?;
        Ok(())
    }

    /// A connection moved to another folder: its explorer filter, bookmarks, history setting,
    /// place among the recent connections, last database and the saved open tabs that use it follow its new
    /// identifier. Earlier history, saved
    /// queries and the audit keep the identifier they were recorded with. `workspace` is the
    /// repository's for a repository connection, `None` for a personal one (every workspace
    /// shares it). What an older connection left under the new identifier is replaced, so a
    /// moved connection never takes another's settings (a history it had switched off stays off).
    pub fn move_connection_settings(
        &self,
        workspace: Option<&str>,
        from: &str,
        to: &str,
    ) -> Result<(), StoreError> {
        let transaction = self.conn.unchecked_transaction()?;
        for table in [
            "explorer_filters",
            "explorer_bookmarks",
            "history_preferences",
            "mcp_read_only_connections",
            "table_filter_history",
            "table_filter_defaults",
            "er_diagrams",
            "recent_connections",
            "last_databases",
            "connection_variables",
        ] {
            transaction.execute(
                &format!(
                    "delete from {table} where connection = ?2 and (?1 is null or workspace = ?1)"
                ),
                params![workspace, to],
            )?;
            transaction.execute(
                &format!(
                    "update {table} set connection = ?3
                     where connection = ?2 and (?1 is null or workspace = ?1)"
                ),
                params![workspace, from, to],
            )?;
        }
        transaction.execute(
            "update open_tabs set connection = ?3
             where connection = ?2 and (?1 is null or workspace = ?1)",
            params![workspace, from, to],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// A connection's explorer filter; empty if it has none.
    pub fn explorer_filter(
        &self,
        workspace: &str,
        connection: &str,
    ) -> Result<ExplorerFilter, StoreError> {
        Ok(self
            .conn
            .query_row(
                "select schema_include, schema_exclude, object_include, object_exclude,
                        column_include, column_exclude
                 from explorer_filters where workspace = ?1 and connection = ?2",
                params![workspace, connection],
                |r| {
                    Ok(ExplorerFilter {
                        schema_include: patterns_of(&r.get::<_, String>(0)?),
                        schema_exclude: patterns_of(&r.get::<_, String>(1)?),
                        object_include: patterns_of(&r.get::<_, String>(2)?),
                        object_exclude: patterns_of(&r.get::<_, String>(3)?),
                        column_include: patterns_of(&r.get::<_, String>(4)?),
                        column_exclude: patterns_of(&r.get::<_, String>(5)?),
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    /// Replaces a connection's explorer filter (blank patterns dropped); an empty one is
    /// removed.
    pub fn set_explorer_filter(
        &self,
        workspace: &str,
        connection: &str,
        filter: &ExplorerFilter,
    ) -> Result<(), StoreError> {
        let lines = filter
            .lists()
            .map(|list| pattern_lines(list))
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;
        if lines.iter().all(String::is_empty) {
            self.conn.execute(
                "delete from explorer_filters where workspace = ?1 and connection = ?2",
                params![workspace, connection],
            )?;
            return Ok(());
        }
        self.conn.execute(
            "insert into explorer_filters (workspace, connection, schema_include, schema_exclude,
                                           object_include, object_exclude, column_include,
                                           column_exclude)
             values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             on conflict (workspace, connection) do update set
                schema_include = excluded.schema_include, schema_exclude = excluded.schema_exclude,
                object_include = excluded.object_include, object_exclude = excluded.object_exclude,
                column_include = excluded.column_include, column_exclude = excluded.column_exclude",
            params![
                workspace, connection, lines[0], lines[1], lines[2], lines[3], lines[4], lines[5]
            ],
        )?;
        Ok(())
    }

    /// A connection's editor variables (SDB-383), by name.
    pub fn connection_variables(
        &self,
        workspace: &str,
        connection: &str,
    ) -> Result<Vec<(String, String)>, StoreError> {
        let mut statement = self.conn.prepare(
            "select name, value from connection_variables
             where workspace = ?1 and connection = ?2 order by name",
        )?;
        let rows = statement.query_map(params![workspace, connection], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Sets one of a connection's editor variables, or removes it (`None`). A name or a value
    /// that cannot be one is refused and nothing changes.
    pub fn set_connection_variable(
        &self,
        workspace: &str,
        connection: &str,
        name: &str,
        value: Option<&str>,
    ) -> Result<(), StoreError> {
        if !is_variable_name(name) {
            return Err(StoreError::new(
                "a variable's name is a letter or _ followed by letters, digits and _, at most 64"
                    .into(),
            ));
        }
        match value {
            None => {
                self.conn.execute(
                    "delete from connection_variables
                     where workspace = ?1 and connection = ?2 and name = ?3",
                    params![workspace, connection, name],
                )?;
            }
            Some(value) => {
                if !is_variable_value(value) {
                    return Err(StoreError::new(
                        "a variable's value is at most 64 KiB and has no NUL character".into(),
                    ));
                }
                self.conn.execute(
                    "insert into connection_variables (workspace, connection, name, value)
                     values (?1, ?2, ?3, ?4)
                     on conflict (workspace, connection, name) do update set value = excluded.value",
                    params![workspace, connection, name, value],
                )?;
            }
        }
        Ok(())
    }

    /// Personal interface language, shared by every workspace in this user directory.
    /// `system` follows the operating system; `en` and `es` are explicit overrides.
    /// Bookmarks an object; bookmarking it again changes nothing.
    pub fn add_bookmark(&self, workspace: &str, bookmark: &Bookmark) -> Result<(), StoreError> {
        self.conn.execute(
            "insert into explorer_bookmarks (workspace, connection, database, schema, name, kind,
                                             detail, created_ms)
             values (?1, ?2, ?8, ?3, ?4, ?5, ?6, ?7)
             on conflict do nothing",
            params![
                workspace,
                bookmark.connection,
                bookmark.schema,
                bookmark.name,
                bookmark.kind.as_str(),
                bookmark.detail,
                now_ms(),
                bookmark.database.as_deref().unwrap_or("")
            ],
        )?;
        Ok(())
    }

    /// Whether the bookmark was there.
    pub fn remove_bookmark(
        &self,
        workspace: &str,
        bookmark: &Bookmark,
    ) -> Result<bool, StoreError> {
        Ok(self.conn.execute(
            "delete from explorer_bookmarks
             where workspace = ?1 and connection = ?2 and database = ?7 and schema = ?3
               and name = ?4 and kind = ?5 and detail = ?6",
            params![
                workspace,
                bookmark.connection,
                bookmark.schema,
                bookmark.name,
                bookmark.kind.as_str(),
                bookmark.detail,
                bookmark.database.as_deref().unwrap_or("")
            ],
        )? > 0)
    }

    /// A workspace's bookmarks, by connection, schema and name.
    pub fn bookmarks(&self, workspace: &str) -> Result<Vec<Bookmark>, StoreError> {
        let mut statement = self.conn.prepare(
            "select connection, schema, name, kind, detail, database from explorer_bookmarks
             where workspace = ?1 order by connection, database, schema, name, kind, detail",
        )?;
        let rows = statement.query_map([workspace], |r| {
            let kind: String = r.get(3)?;
            let Some(kind) = BookmarkKind::parse(&kind) else {
                return Ok(None);
            };
            Ok(Some(Bookmark {
                connection: r.get(0)?,
                database: Some(r.get::<_, String>(5)?).filter(|d| !d.is_empty()),
                schema: r.get(1)?,
                name: r.get(2)?,
                kind,
                detail: r.get(4)?,
            }))
        })?;
        let mut bookmarks = Vec::new();
        for row in rows {
            // A kind this build does not know (a newer one wrote it) is left in the store.
            if let Some(bookmark) = row? {
                bookmarks.push(bookmark);
            }
        }
        Ok(bookmarks)
    }

    pub fn get_language(&self) -> Result<String, StoreError> {
        let language = self
            .conn
            .query_row(
                "select value from personal_settings where key = 'language'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .unwrap_or_else(|| "system".into());
        validate_language(&language)?;
        Ok(language)
    }

    pub fn set_language(&self, language: &str) -> Result<(), StoreError> {
        validate_language(language)?;
        self.set_personal_setting("language", language)
    }

    /// Personal interface theme, shared by every workspace in this user directory.
    /// `system` follows the operating system; `light` and `dark` are explicit overrides.
    pub fn get_theme(&self) -> Result<String, StoreError> {
        let theme = self
            .conn
            .query_row(
                "select value from personal_settings where key = 'theme'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .unwrap_or_else(|| "system".into());
        validate_theme(&theme)?;
        Ok(theme)
    }

    pub fn set_theme(&self, theme: &str) -> Result<(), StoreError> {
        validate_theme(theme)?;
        self.set_personal_setting("theme", theme)
    }

    /// The folders opened most recently (SDB-397), newest first, at most
    /// [`MAX_RECENT_FOLDERS`]. What cannot be a folder's path is left out.
    pub fn recent_folders(&self) -> Result<Vec<String>, StoreError> {
        Ok(self
            .personal_setting("recent_folders")?
            .unwrap_or_default()
            .lines()
            .filter(|path| valid_folder_path(path))
            .take(MAX_RECENT_FOLDERS)
            .map(str::to_string)
            .collect())
    }

    /// Puts `path` first in the recent folders (moving it if it was there already).
    pub fn add_recent_folder(&self, path: &str) -> Result<(), StoreError> {
        if !valid_folder_path(path) {
            return Err(StoreError::new("not a folder's path".into()));
        }
        let mut folders = self.recent_folders()?;
        folders.retain(|folder| !same_folder(folder, path));
        folders.insert(0, path.to_string());
        folders.truncate(MAX_RECENT_FOLDERS);
        self.set_personal_setting("recent_folders", &folders.join("\n"))
    }

    /// Takes `path` out of the recent folders; whether it was there. The folder is untouched.
    pub fn forget_recent_folder(&self, path: &str) -> Result<bool, StoreError> {
        let mut folders = self.recent_folders()?;
        let before = folders.len();
        folders.retain(|folder| !same_folder(folder, path));
        if folders.len() == before {
            return Ok(false);
        }
        self.set_personal_setting("recent_folders", &folders.join("\n"))?;
        Ok(true)
    }

    /// The interface size (SDB-389), one of [`INTERFACE_SIZES`], shared by every workspace in
    /// this user directory. A value that is not one of them reads as the default.
    pub fn get_interface_size(&self) -> Result<u16, StoreError> {
        Ok(self
            .personal_setting("interface_size")?
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|size| INTERFACE_SIZES.contains(size))
            .unwrap_or(DEFAULT_INTERFACE_SIZE))
    }

    /// Saves the interface size; anything but one of [`INTERFACE_SIZES`] is refused.
    pub fn set_interface_size(&self, size: u16) -> Result<(), StoreError> {
        if !INTERFACE_SIZES.contains(&size) {
            return Err(StoreError::new(format!(
                "the interface size is one of {INTERFACE_SIZES:?} percent"
            )));
        }
        self.set_personal_setting("interface_size", &size.to_string())
    }

    /// Whether the app checks for updates when it starts (ADR-021). On until turned off; a
    /// value this build does not know is an error, never read as on or off (SDB-376).
    pub fn get_update_check(&self) -> Result<bool, StoreError> {
        let value = self
            .conn
            .query_row(
                "select value from personal_settings where key = 'update_check'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        match value.as_deref() {
            None | Some("on") => Ok(true),
            Some("off") => Ok(false),
            Some(other) => Err(StoreError::new(format!(
                "unsupported update check setting: {other}"
            ))),
        }
    }

    pub fn set_update_check(&self, enabled: bool) -> Result<(), StoreError> {
        self.set_personal_setting("update_check", if enabled { "on" } else { "off" })
    }

    /// The pattern the connection form names new connections with (ADR-030); `None` until
    /// the user sets one (the app then uses its default). The core checks it before it is set.
    pub fn get_connection_name_pattern(&self) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "select value from personal_settings where key = 'connection_name_pattern'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?)
    }

    /// Sets the pattern, or with `None` goes back to the app's default.
    pub fn set_connection_name_pattern(&self, pattern: Option<&str>) -> Result<(), StoreError> {
        match pattern {
            Some(pattern) => self.set_personal_setting("connection_name_pattern", pattern),
            None => {
                self.conn.execute(
                    "delete from personal_settings where key = 'connection_name_pattern'",
                    [],
                )?;
                Ok(())
            }
        }
    }

    /// The explorer's preferences, each one at its default until it is changed.
    pub fn get_explorer_preferences(&self) -> Result<ExplorerPreferences, StoreError> {
        let defaults = ExplorerPreferences::default();
        Ok(ExplorerPreferences {
            show_system: self.get_flag("explorer.show_system", defaults.show_system)?,
            sort_alphabetically: self
                .get_flag("explorer.sort_alphabetically", defaults.sort_alphabetically)?,
            sort_ignore_case: self
                .get_flag("explorer.sort_ignore_case", defaults.sort_ignore_case)?,
            folders_first: self.get_flag("explorer.folders_first", defaults.folders_first)?,
            connected_only: self.get_flag("explorer.connected_only", defaults.connected_only)?,
            server_side_filters: self
                .get_flag("explorer.server_side_filters", defaults.server_side_filters)?,
            link_with_editor: self
                .get_flag("explorer.link_with_editor", defaults.link_with_editor)?,
            // A value that is not a number in range reads as the default.
            recent_connections: self
                .personal_setting("explorer.recent_connections")?
                .and_then(|value| value.parse::<u32>().ok())
                .filter(|count| (1..=MAX_RECENT_CONNECTIONS as u32).contains(count))
                .unwrap_or(defaults.recent_connections),
        })
    }

    pub fn set_explorer_preferences(
        &self,
        preferences: &ExplorerPreferences,
    ) -> Result<(), StoreError> {
        let ExplorerPreferences {
            show_system,
            sort_alphabetically,
            sort_ignore_case,
            folders_first,
            connected_only,
            server_side_filters,
            link_with_editor,
            recent_connections,
        } = *preferences;
        if !(1..=MAX_RECENT_CONNECTIONS as u32).contains(&recent_connections) {
            return Err(StoreError::new(format!(
                "the explorer lists 1 to {MAX_RECENT_CONNECTIONS} recent connections"
            )));
        }
        self.set_flag("explorer.show_system", show_system)?;
        self.set_flag("explorer.sort_alphabetically", sort_alphabetically)?;
        self.set_flag("explorer.sort_ignore_case", sort_ignore_case)?;
        self.set_flag("explorer.folders_first", folders_first)?;
        self.set_flag("explorer.connected_only", connected_only)?;
        self.set_flag("explorer.server_side_filters", server_side_filters)?;
        self.set_flag("explorer.link_with_editor", link_with_editor)?;
        self.set_personal_setting(
            "explorer.recent_connections",
            &recent_connections.to_string(),
        )
    }

    pub fn get_editor_preferences(&self) -> Result<EditorPreferences, StoreError> {
        let defaults = EditorPreferences::default();
        let preferences = EditorPreferences {
            font: self
                .personal_setting("editor.font")?
                .unwrap_or(defaults.font),
            font_size: self
                .personal_setting("editor.font_size")?
                .and_then(|s| s.parse().ok())
                .unwrap_or(defaults.font_size),
            line_height: self
                .personal_setting("editor.line_height")?
                .and_then(|s| s.parse().ok())
                .unwrap_or(defaults.line_height),
            // Read on its own: a zoom that is not a step is 100, and never resets the rest.
            zoom: self
                .personal_setting("editor.zoom")?
                .and_then(|s| s.parse().ok())
                .filter(|zoom| EDITOR_ZOOMS.contains(zoom))
                .unwrap_or(defaults.zoom),
            tab_size: self
                .personal_setting("editor.tab_size")?
                .and_then(|s| s.parse().ok())
                .unwrap_or(defaults.tab_size),
            line_numbers: self.get_flag("editor.line_numbers", defaults.line_numbers)?,
            word_wrap: self.get_flag("editor.word_wrap", defaults.word_wrap)?,
            keyword_case: self
                .personal_setting("editor.keyword_case")?
                .unwrap_or(defaults.keyword_case),
            indent: self
                .personal_setting("editor.indent")?
                .and_then(|s| s.parse().ok())
                .unwrap_or(defaults.indent),
            comma_position: self
                .personal_setting("editor.comma_position")?
                .unwrap_or(defaults.comma_position),
        };
        Ok(if preferences.validate().is_ok() {
            preferences
        } else {
            EditorPreferences::default()
        })
    }
    pub fn set_editor_preferences(
        &self,
        preferences: &EditorPreferences,
    ) -> Result<(), StoreError> {
        preferences.validate()?;
        let transaction = self.conn.unchecked_transaction()?;
        self.set_personal_setting("editor.font", &preferences.font)?;
        self.set_personal_setting("editor.font_size", &preferences.font_size.to_string())?;
        self.set_personal_setting("editor.line_height", &preferences.line_height.to_string())?;
        self.set_personal_setting("editor.zoom", &preferences.zoom.to_string())?;
        self.set_personal_setting("editor.tab_size", &preferences.tab_size.to_string())?;
        self.set_flag("editor.line_numbers", preferences.line_numbers)?;
        self.set_flag("editor.word_wrap", preferences.word_wrap)?;
        self.set_personal_setting("editor.keyword_case", &preferences.keyword_case)?;
        self.set_personal_setting("editor.indent", &preferences.indent.to_string())?;
        self.set_personal_setting("editor.comma_position", &preferences.comma_position)?;
        transaction.commit()?;
        Ok(())
    }

    /// The result grid's display preferences, each one at its default until it is changed.
    pub fn get_grid_preferences(&self) -> Result<GridPreferences, StoreError> {
        let defaults = GridPreferences::default();
        Ok(GridPreferences {
            viewer_wrap: self.get_flag("grid.viewer_wrap", defaults.viewer_wrap)?,
            zebra: self.get_flag("grid.zebra", defaults.zebra)?,
            null_text: self.get_flag("grid.null_text", defaults.null_text)?,
            bool_checkboxes: self.get_flag("grid.bool_checkboxes", defaults.bool_checkboxes)?,
            // A value that is not a number in range reads as the default.
            result_tabs: self
                .personal_setting("results.kept_tabs")?
                .and_then(|value| value.parse::<u32>().ok())
                .filter(|tabs| (1..=MAX_RESULT_TABS).contains(tabs))
                .unwrap_or(defaults.result_tabs),
            colorize: self.get_flag("grid.colorize", defaults.colorize)?,
            header_type: self.get_flag("grid.header_type", defaults.header_type)?,
            header_comment: self.get_flag("grid.header_comment", defaults.header_comment)?,
            font_size: self
                .personal_setting("grid.font_size")?
                .and_then(|value| value.parse::<u32>().ok())
                .filter(|size| (MIN_GRID_FONT..=MAX_GRID_FONT).contains(size))
                .unwrap_or(defaults.font_size),
        })
    }

    /// How the grid shows values, each setting at its default until it is changed.
    pub fn get_display_preferences(&self) -> Result<DisplayPreferences, StoreError> {
        let text = |key: &str| Ok::<_, StoreError>(self.personal_setting(key)?.unwrap_or_default());
        Ok(DisplayPreferences {
            as_stored: self.get_flag("display.as_stored", true)?,
            date: text("display.date")?,
            time: text("display.time")?,
            timestamp: text("display.timestamp")?,
            grouping: text("display.grouping")?,
            decimal: text("display.decimal")?,
            time_zone: text("display.time_zone")?,
            binary: text("display.binary")?,
        })
    }

    /// Saves how the grid shows values, all of it or nothing. Each text is one line of at
    /// most 128 bytes (the core has checked what it means).
    pub fn set_display_preferences(
        &self,
        preferences: &DisplayPreferences,
    ) -> Result<(), StoreError> {
        let texts = [
            ("display.date", &preferences.date),
            ("display.time", &preferences.time),
            ("display.timestamp", &preferences.timestamp),
            ("display.grouping", &preferences.grouping),
            ("display.decimal", &preferences.decimal),
            ("display.time_zone", &preferences.time_zone),
            ("display.binary", &preferences.binary),
        ];
        if texts
            .iter()
            .any(|(_, text)| text.len() > 128 || text.chars().any(char::is_control))
        {
            return Err(StoreError::new("invalid display preferences".into()));
        }
        let transaction = self.conn.unchecked_transaction()?;
        self.set_flag("display.as_stored", preferences.as_stored)?;
        for (key, text) in texts {
            self.set_personal_setting(key, text)?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn set_grid_preferences(&self, preferences: &GridPreferences) -> Result<(), StoreError> {
        let GridPreferences {
            viewer_wrap,
            zebra,
            null_text,
            bool_checkboxes,
            result_tabs,
            colorize,
            header_type,
            header_comment,
            font_size,
        } = *preferences;
        if !(1..=MAX_RESULT_TABS).contains(&result_tabs) {
            return Err(StoreError::new(format!(
                "an editor tab keeps from 1 to {MAX_RESULT_TABS} result tabs"
            )));
        }
        if !(MIN_GRID_FONT..=MAX_GRID_FONT).contains(&font_size) {
            return Err(StoreError::new(format!(
                "the grid's font size is from {MIN_GRID_FONT} to {MAX_GRID_FONT} pixels"
            )));
        }
        self.set_flag("grid.viewer_wrap", viewer_wrap)?;
        self.set_flag("grid.zebra", zebra)?;
        self.set_flag("grid.null_text", null_text)?;
        self.set_flag("grid.bool_checkboxes", bool_checkboxes)?;
        self.set_flag("grid.colorize", colorize)?;
        self.set_flag("grid.header_type", header_type)?;
        self.set_flag("grid.header_comment", header_comment)?;
        self.set_personal_setting("grid.font_size", &font_size.to_string())?;
        self.set_personal_setting("results.kept_tabs", &result_tabs.to_string())
    }

    /// The copy defaults (SDB-388), each at its default until it is changed.
    pub fn get_copy_preferences(&self) -> Result<CopyPreferences, StoreError> {
        let defaults = CopyPreferences::default();
        let text = |key: &str, default: String| {
            Ok::<_, StoreError>(self.personal_setting(key)?.unwrap_or(default))
        };
        Ok(CopyPreferences {
            delimiter: text("copy.delimiter", defaults.delimiter)?,
            quote: text("copy.quote", defaults.quote)?,
            row_delimiter: text("copy.row_delimiter", defaults.row_delimiter)?,
            null_text: text("copy.null_text", defaults.null_text)?,
            header: self.get_flag("copy.header", defaults.header)?,
            row_numbers: self.get_flag("copy.row_numbers", defaults.row_numbers)?,
        })
    }

    /// Saves the copy defaults, all of them or nothing: a delimiter of one character, a quote
    /// of at most one, a known row delimiter and a NULL text of one short line (the core has
    /// checked what they mean together).
    pub fn set_copy_preferences(&self, preferences: &CopyPreferences) -> Result<(), StoreError> {
        let one_char = |text: &str| text.chars().count() == 1;
        let valid = one_char(&preferences.delimiter)
            && (preferences.quote.is_empty() || one_char(&preferences.quote))
            && matches!(preferences.row_delimiter.as_str(), "lf" | "crlf")
            && preferences.null_text.len() <= 128
            && !preferences.null_text.chars().any(char::is_control);
        if !valid {
            return Err(StoreError::new("invalid copy preferences".into()));
        }
        let transaction = self.conn.unchecked_transaction()?;
        self.set_personal_setting("copy.delimiter", &preferences.delimiter)?;
        self.set_personal_setting("copy.quote", &preferences.quote)?;
        self.set_personal_setting("copy.row_delimiter", &preferences.row_delimiter)?;
        self.set_personal_setting("copy.null_text", &preferences.null_text)?;
        self.set_flag("copy.header", preferences.header)?;
        self.set_flag("copy.row_numbers", preferences.row_numbers)?;
        transaction.commit()?;
        Ok(())
    }

    /// The user's read-only mode for every agent (ADR-033). Off until turned on; any value
    /// other than `off` counts as on, so a damaged setting never lets agents write.
    pub fn mcp_read_only(&self) -> Result<bool, StoreError> {
        Ok(match self.personal_setting("mcp.read_only")? {
            None => false,
            Some(value) => value != "off",
        })
    }

    pub fn set_mcp_read_only(&self, read_only: bool) -> Result<(), StoreError> {
        self.set_flag("mcp.read_only", read_only)
    }

    /// Whether the user asks to approve every agent's write (ADR-071). Off until turned on; any
    /// value other than `off` counts as asking.
    pub fn mcp_approval(&self) -> Result<bool, StoreError> {
        Ok(match self.personal_setting("mcp.approval")? {
            None => false,
            Some(value) => value != "off",
        })
    }

    pub fn set_mcp_approval(&self, ask: bool) -> Result<(), StoreError> {
        self.set_personal_setting("mcp.approval", if ask { "writes" } else { "off" })
    }

    /// The seconds the server waits for that approval; an unusable value is the default.
    pub fn mcp_approval_wait(&self) -> Result<u32, StoreError> {
        Ok(self
            .personal_setting("mcp.approval_wait")?
            .and_then(|v| v.parse().ok())
            .filter(|seconds| APPROVAL_WAIT_RANGE.contains(seconds))
            .unwrap_or(DEFAULT_APPROVAL_WAIT))
    }

    pub fn set_mcp_approval_wait(&self, seconds: u32) -> Result<(), StoreError> {
        if !APPROVAL_WAIT_RANGE.contains(&seconds) {
            return Err(StoreError::new(format!(
                "the wait for an approval is in seconds, from {} to {}",
                APPROVAL_WAIT_RANGE.start(),
                APPROVAL_WAIT_RANGE.end()
            )));
        }
        self.set_personal_setting("mcp.approval_wait", &seconds.to_string())
    }

    /// How the user asks to approve agents' writes (ADR-071): the mode and the wait, which
    /// `spelaiondb mcp` reads, and how the app tells a request arrived, which only the app
    /// reads. A damaged mode reads as asking; the app's two never change what is approved.
    pub fn mcp_approval_settings(&self) -> Result<McpApprovalSettings, StoreError> {
        let defaults = McpApprovalSettings::default();
        Ok(McpApprovalSettings {
            ask: self.mcp_approval()?,
            wait_seconds: self.mcp_approval_wait()?,
            notify: self.get_flag("mcp.approval_notify", defaults.notify)?,
            raise_window: self.get_flag("mcp.approval_raise", defaults.raise_window)?,
        })
    }

    /// Saves all four together, or none: a wait out of range is refused.
    pub fn set_mcp_approval_settings(
        &self,
        settings: &McpApprovalSettings,
    ) -> Result<(), StoreError> {
        let transaction = self.conn.unchecked_transaction()?;
        self.set_mcp_approval(settings.ask)?;
        self.set_mcp_approval_wait(settings.wait_seconds)?;
        self.set_flag("mcp.approval_notify", settings.notify)?;
        self.set_flag("mcp.approval_raise", settings.raise_window)?;
        transaction.commit()?;
        Ok(())
    }

    /// A local restriction on one connection. Every read error is handled as read-only by
    /// the caller, and an absent row is the default for newly migrated stores.
    pub fn mcp_connection_read_only(
        &self,
        workspace: &str,
        connection: &str,
    ) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "select exists(select 1 from mcp_read_only_connections
                           where workspace = ?1 and connection = ?2)",
            params![workspace, connection],
            |row| row.get(0),
        )?)
    }

    pub fn set_mcp_connection_read_only(
        &self,
        workspace: &str,
        connection: &str,
        read_only: bool,
    ) -> Result<(), StoreError> {
        let sql = if read_only {
            "insert or ignore into mcp_read_only_connections (workspace, connection) values (?1, ?2)"
        } else {
            "delete from mcp_read_only_connections where workspace = ?1 and connection = ?2"
        };
        self.conn.execute(sql, params![workspace, connection])?;
        Ok(())
    }

    /// Keep both IDs restricted during a move. The new file may be seen by an MCP server
    /// as soon as it is written, before the old one and its settings are removed.
    pub fn stage_mcp_connection_move(
        &self,
        workspace: &str,
        from: &str,
        to: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "insert or ignore into mcp_read_only_connections (workspace, connection)
             select workspace, ?3 from mcp_read_only_connections
             where workspace = ?1 and connection = ?2",
            params![workspace, from, to],
        )?;
        Ok(())
    }

    /// The default output of the MCP server's query tools (ADR-033): JSON until changed.
    pub fn mcp_output_format(&self) -> Result<ToolOutput, StoreError> {
        Ok(self
            .personal_setting("mcp.output_format")?
            .as_deref()
            .and_then(ToolOutput::parse)
            .unwrap_or_default())
    }

    pub fn set_mcp_output_format(&self, format: ToolOutput) -> Result<(), StoreError> {
        self.set_personal_setting("mcp.output_format", format.as_str())
    }

    /// How scripts run, each preference at its default until it is changed.
    pub fn get_script_preferences(&self) -> Result<ScriptPreferences, StoreError> {
        let defaults = ScriptPreferences::default();
        let on_error = match self.personal_setting("script.on_error")?.as_deref() {
            Some("continue") => ScriptErrorMode::Continue,
            Some("ask") => ScriptErrorMode::Ask,
            Some(_) | None => defaults.on_error,
        };
        let notify_after_seconds = self
            .personal_setting("script.notify_after")?
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|s| (1..=ScriptPreferences::MAX_NOTIFY_AFTER).contains(s))
            .unwrap_or(defaults.notify_after_seconds);
        let confirm_delay_seconds = self
            .personal_setting("script.confirm_delay")?
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|s| *s <= ScriptPreferences::MAX_CONFIRM_DELAY)
            .unwrap_or(defaults.confirm_delay_seconds);
        Ok(ScriptPreferences {
            on_error,
            notify: self.get_flag("script.notify", defaults.notify)?,
            notify_after_seconds,
            confirm_delay_seconds,
            statement_savepoints: self
                .get_flag("script.statement_savepoints", defaults.statement_savepoints)?,
        })
    }

    pub fn set_script_preferences(
        &self,
        preferences: &ScriptPreferences,
    ) -> Result<(), StoreError> {
        let ScriptPreferences {
            on_error,
            notify,
            notify_after_seconds,
            confirm_delay_seconds,
            statement_savepoints,
        } = *preferences;
        if !(1..=ScriptPreferences::MAX_NOTIFY_AFTER).contains(&notify_after_seconds) {
            return Err(StoreError::new(format!(
                "the notification threshold is in seconds, from 1 to {}",
                ScriptPreferences::MAX_NOTIFY_AFTER
            )));
        }
        if confirm_delay_seconds > ScriptPreferences::MAX_CONFIRM_DELAY {
            return Err(StoreError::new(format!(
                "the pause before \"Run anyway\" is in seconds, from 0 to {}",
                ScriptPreferences::MAX_CONFIRM_DELAY
            )));
        }
        self.set_personal_setting("script.on_error", on_error.as_str())?;
        self.set_personal_setting("script.confirm_delay", &confirm_delay_seconds.to_string())?;
        self.set_flag("script.notify", notify)?;
        self.set_flag("script.statement_savepoints", statement_savepoints)?;
        self.set_personal_setting("script.notify_after", &notify_after_seconds.to_string())
    }

    fn personal_setting(&self, key: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "select value from personal_settings where key = ?1",
                [key],
                |r| r.get::<_, String>(0),
            )
            .optional()?)
    }

    fn get_flag(&self, key: &str, default: bool) -> Result<bool, StoreError> {
        let value = self
            .conn
            .query_row(
                "select value from personal_settings where key = ?1",
                [key],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(match value.as_deref() {
            Some("on") => true,
            Some("off") => false,
            _ => default,
        })
    }

    fn set_flag(&self, key: &str, value: bool) -> Result<(), StoreError> {
        self.set_personal_setting(key, if value { "on" } else { "off" })
    }

    fn set_personal_setting(&self, key: &str, value: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "insert into personal_settings (key, value) values (?1, ?2)
             on conflict (key) do update set value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    /// Newest executions for this workspace and personal connections first, with a maximum
    /// of 500 entries per request. Other workspaces' project connections stay private.
    /// Search is a literal FTS5 phrase (with a prefix on its last token), never FTS syntax.
    pub fn history(
        &self,
        workspace: &str,
        search: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<HistoryEntry>, StoreError> {
        let search = search.trim();
        let limit = limit.min(500) as i64;
        let offset = i64::try_from(offset).unwrap_or(i64::MAX);
        let read = |r: &rusqlite::Row<'_>| {
            Ok(HistoryEntry {
                id: r.get(0)?,
                at_ms: r.get(1)?,
                workspace: r.get(2)?,
                connection: r.get(3)?,
                statement: r.get(4)?,
                duration_ms: r.get(5)?,
                rows: r.get(6)?,
                error: r.get(7)?,
                cancelled: r.get(8)?,
                database: r.get(9)?,
                pinned: r.get(10)?,
            })
        };
        if search.is_empty() {
            let mut stmt = self.conn.prepare(
                "select id, at_ms, workspace, connection, statement, duration_ms, rows, error, cancelled, database, pinned
                 from history where (workspace = ?1 or workspace = '')
                 order by at_ms desc, id desc limit ?2 offset ?3",
            )?;
            let rows = stmt.query_map(params![workspace, limit, offset], read)?;
            Ok(rows.collect::<Result<_, _>>()?)
        } else {
            let phrase = format!("\"{}\"*", search.replace('"', "\"\""));
            let mut stmt = self.conn.prepare(
                "select h.id, h.at_ms, h.workspace, h.connection, h.statement,
                        h.duration_ms, h.rows, h.error, h.cancelled, h.database, h.pinned
                 from history h join history_fts on history_fts.rowid = h.id
                 where (h.workspace = ?1 or h.workspace = '') and history_fts match ?2
                 order by h.at_ms desc, h.id desc limit ?3 offset ?4",
            )?;
            let rows = stmt.query_map(params![workspace, phrase, limit, offset], read)?;
            Ok(rows.collect::<Result<_, _>>()?)
        }
    }
}

fn validate_language(language: &str) -> Result<(), StoreError> {
    if matches!(language, "system" | "en" | "es") {
        Ok(())
    } else {
        Err(StoreError::new(
            "unsupported language; expected system, en or es".into(),
        ))
    }
}

fn validate_theme(theme: &str) -> Result<(), StoreError> {
    if matches!(theme, "system" | "light" | "dark") {
        Ok(())
    } else {
        Err(StoreError::new(
            "unsupported theme; expected system, light or dark".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn history_entry(
        workspace: &str,
        connection: &str,
        statement: &str,
        at_ms: i64,
    ) -> NewHistoryEntry {
        NewHistoryEntry {
            at_ms,
            workspace: workspace.into(),
            connection: connection.into(),
            statement: statement.into(),
            duration_ms: 23,
            rows: 3,
            error: None,
            cancelled: false,
        }
    }

    pub(super) fn temp(name: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("spelaion-store-{name}-{}.db", std::process::id()));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
        path
    }

    #[test]
    fn snippets_are_saved_by_name_searched_and_deleted() {
        let path = temp("snippets");
        let store = Store::open(&path).unwrap();
        let first = store
            .save_snippet("/repo", "Top customers", "select * from customer", "shop")
            .unwrap();
        store
            .save_snippet("", "Personal 100%_done", "select 1", "")
            .unwrap();
        store
            .save_snippet("/other", "Elsewhere", "select 2", "")
            .unwrap();
        // Same name in the same workspace: replaced, same identifier.
        let again = store
            .save_snippet(
                "/repo",
                "Top customers",
                "select * from customer limit 5",
                "shop",
            )
            .unwrap();
        assert_eq!(again, first);
        let names = |search: &str| -> Vec<String> {
            store
                .snippets("/repo", search)
                .unwrap()
                .into_iter()
                .map(|s| s.name)
                .collect()
        };
        assert_eq!(names(""), ["Personal 100%_done", "Top customers"]);
        assert_eq!(names("LIMIT 5"), ["Top customers"]);
        assert_eq!(names("100%_"), ["Personal 100%_done"]);
        assert!(names("%").len() == 1, "% is literal");
        assert!(store.save_snippet("/repo", "  ", "select 3", "").is_err());
        assert!(store.delete_snippet(first).unwrap());
        assert!(!store.delete_snippet(first).unwrap());
        assert_eq!(names(""), ["Personal 100%_done"]);
    }

    #[test]
    fn records_and_reads_back_audit_entries() {
        let path = temp("audit");
        let store = Store::open(&path).unwrap();
        let mut entry =
            AuditEntry::now("claude-code", "prod/orders", "select 1", Decision::Executed);
        entry.rows = Some(1);
        store.record(&entry).unwrap();
        store
            .record(&AuditEntry::now(
                "claude-code",
                "prod/orders",
                "delete from t",
                Decision::Rejected,
            ))
            .unwrap();
        let recent = store.recent(10).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].decision, Decision::Rejected);
        assert_eq!(recent[1], entry);

        // Reopening neither repeats migrations nor loses data.
        drop(store);
        assert_eq!(Store::open(&path).unwrap().recent(10).unwrap().len(), 2);
    }

    /// Every code an agent can get is kept and read back as itself (SDB-374); one the build
    /// does not know is refused when written and read as unknown when a newer build wrote it.
    #[test]
    fn audit_codes_are_kept_and_unknown_ones_read_as_unknown() {
        let path = temp("audit-codes");
        let store = Store::open(&path).unwrap();
        for code in FailureCode::WRITTEN {
            let mut entry = AuditEntry::now("agent", "~/c", "select 1", Decision::Failed);
            entry.code = Some(code);
            store.record(&entry).unwrap();
            assert_eq!(store.recent(1).unwrap()[0].code, Some(code));
            assert_eq!(FailureCode::parse(code.as_str().unwrap()), code);
        }
        assert_eq!(FailureCode::parse("something_new"), FailureCode::Unknown);
        let mut unknown = AuditEntry::now("agent", "~/c", "select 1", Decision::Failed);
        unknown.code = Some(FailureCode::Unknown);
        assert!(store.record(&unknown).is_err());
        assert!(
            store
                .conn
                .execute(
                    "insert into audit (at_ms, client, connection, statement, decision, code)
                     values (1, 'agent', '~/c', 'select 1', 'failed', 'Session Lost')",
                    [],
                )
                .is_err()
        );
        // A row a newer build wrote, with a code this build does not know.
        store
            .conn
            .execute_batch(
                "drop trigger audit_code_insert;
                 insert into audit (at_ms, client, connection, statement, decision, code)
                 values (1, 'agent', '~/c', 'select 1', 'failed', 'something_new');",
            )
            .unwrap();
        assert_eq!(store.recent(1).unwrap()[0].code, Some(FailureCode::Unknown));
        // An executed call has no code.
        store
            .record(&AuditEntry::now(
                "agent",
                "~/c",
                "select 1",
                Decision::Executed,
            ))
            .unwrap();
        assert_eq!(store.recent(1).unwrap()[0].code, None);
    }

    /// How a person's approval ended, and both times, are kept and read back (ADR-071, point
    /// 12); a value the build does not know is refused when written and read as unknown when a
    /// newer build wrote it, and times without an approval are refused.
    #[test]
    fn audit_approvals_are_kept_with_both_times() {
        let path = temp("audit-approvals");
        let store = Store::open(&path).unwrap();
        for approval in AuditApproval::WRITTEN {
            let mut entry = AuditEntry::now(
                "agent",
                "~/c",
                "update t set a = 1 where b = 2",
                Decision::Rejected,
            );
            entry.approval = Some(approval);
            entry.approval_asked_ms = Some(10);
            entry.approval_answered_ms = Some(20);
            store.record(&entry).unwrap();
            let read = &store.recent(1).unwrap()[0];
            assert_eq!(read.approval, Some(approval));
            assert_eq!(read.approval_asked_ms, Some(10));
            assert_eq!(read.approval_answered_ms, Some(20));
            assert_eq!(AuditApproval::parse(approval.as_str().unwrap()), approval);
        }
        // None asked: none recorded.
        store
            .record(&AuditEntry::now("a", "~/c", "select 1", Decision::Executed))
            .unwrap();
        let read = &store.recent(1).unwrap()[0];
        assert_eq!(
            (
                read.approval,
                read.approval_asked_ms,
                read.approval_answered_ms
            ),
            (None, None, None)
        );
        let mut unknown = AuditEntry::now("agent", "~/c", "select 1", Decision::Rejected);
        unknown.approval = Some(AuditApproval::Unknown);
        assert!(store.record(&unknown).is_err());
        let mut timeless = AuditEntry::now("agent", "~/c", "select 1", Decision::Rejected);
        timeless.approval_asked_ms = Some(1);
        assert!(store.record(&timeless).is_err());
        assert!(
            store
                .conn
                .execute(
                    "insert into audit (at_ms, client, connection, statement, decision, approval)
                     values (1, 'agent', '~/c', 'select 1', 'rejected', 'Approved')",
                    [],
                )
                .is_err()
        );
        store
            .conn
            .execute_batch(
                "drop trigger audit_approval_insert;
                 insert into audit (at_ms, client, connection, statement, decision, approval)
                 values (1, 'agent', '~/c', 'select 1', 'rejected', 'something_new');",
            )
            .unwrap();
        assert_eq!(
            store.recent(1).unwrap()[0].approval,
            Some(AuditApproval::Unknown)
        );
    }

    #[test]
    fn audit_is_append_only() {
        let path = temp("append-only");
        let store = Store::open(&path).unwrap();
        store
            .record(&AuditEntry::now("x", "c", "select 1", Decision::Executed))
            .unwrap();
        assert!(
            store
                .conn
                .execute("update audit set statement = 'nothing'", [])
                .is_err()
        );
        assert!(store.conn.execute("delete from audit", []).is_err());
        assert_eq!(store.recent(10).unwrap()[0].statement, "select 1");
    }

    #[test]
    fn history_migration_preserves_existing_audit() {
        let path = temp("history-upgrade");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        conn.execute(
            "insert into audit (at_ms, client, connection, statement, decision)
             values (1, 'agent', 'shop', 'select 1', 'executed')",
            [],
        )
        .unwrap();
        drop(conn);

        let store = Store::open(&path).unwrap();
        assert_eq!(store.recent(10).unwrap()[0].statement, "select 1");
        store
            .record_history(&history_entry("/repo", "shop", "select 2", 2))
            .unwrap();
        assert_eq!(store.history("/repo", "select", 10, 0).unwrap().len(), 1);
        // The original audit protections survive the upgrade.
        assert!(store.conn.execute("delete from audit", []).is_err());
    }

    #[test]
    fn history_roundtrip_and_pagination_are_scoped_to_workspace() {
        let path = temp("history-roundtrip");
        let store = Store::open(&path).unwrap();
        store
            .record_history(&history_entry("/repo", "shop", "select 1", 100))
            .unwrap();
        let mut failed = history_entry("/repo", "shop", "select missing", 200);
        failed.error = Some("no such column: missing".into());
        failed.rows = 0;
        store.record_history(&failed).unwrap();
        store
            .record_history(&history_entry("/other-repo", "shop", "select 9", 300))
            .unwrap();
        drop(store);

        let store = Store::open(&path).unwrap();
        let rows = store.history("/repo", "", 10, 0).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].statement, failed.statement);
        assert_eq!(rows[0].error, failed.error);
        assert_eq!(rows[0].duration_ms, 23);
        assert_eq!(rows[0].rows, 0);
        assert_eq!(rows[1].rows, 3);
        assert!(rows[0].id > rows[1].id);
        assert_eq!(store.history("/repo", "", 1, 1).unwrap(), rows[1..]);
        assert!(store.history("/repo", "", 0, 0).unwrap().is_empty());
        assert!(
            store
                .history("/repo", "", 10, usize::MAX)
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.history("/other-repo", "", 10, 0).unwrap().len(), 1);
    }

    #[test]
    fn history_search_treats_sql_and_fts_punctuation_as_literal_text() {
        let path = temp("history-search");
        let store = Store::open(&path).unwrap();
        store
            .record_history(&history_entry(
                "/repo",
                "prod/orders",
                "SELECT * FROM \"order-items\" WHERE status = 'active'; -- comment",
                100,
            ))
            .unwrap();
        store
            .record_history(&history_entry(
                "/repo",
                "shop",
                "select count(*) from products",
                200,
            ))
            .unwrap();
        store
            .record_history(&history_entry(
                "/other",
                "prod/orders",
                "select * from order_items",
                300,
            ))
            .unwrap();
        for search in [
            "order-items",
            "\"order-items\"",
            "SELECT * FROM",
            "stat",
            "prod/orders",
        ] {
            let found = store.history("/repo", search, 10, 0).unwrap();
            assert_eq!(found.len(), 1, "search: {search}");
            assert!(found[0].statement.contains("'active'"));
        }
        for search in [
            "*",
            "\"",
            "()",
            "' OR 1=1 --",
            "statement:select",
            "active OR products",
        ] {
            assert!(
                store.history("/repo", search, 10, 0).unwrap().is_empty(),
                "search: {search}"
            );
        }
        assert_eq!(store.history("/repo", "select", 1, 1).unwrap().len(), 1);
        assert_eq!(store.history("/repo", "   ", 10, 0).unwrap().len(), 2);
    }

    #[test]
    fn personal_history_is_visible_from_all_workspaces_without_exposing_other_projects() {
        let path = temp("history-personal");
        let store = Store::open(&path).unwrap();
        for (workspace, statement, at_ms) in [
            ("", "select personal", 100),
            ("/repo", "select project_a", 200),
            ("/other", "select project_b", 300),
        ] {
            store
                .record_history(&history_entry(workspace, "shop", statement, at_ms))
                .unwrap();
        }
        for search in ["", "select"] {
            let first = store.history("/repo", search, 10, 0).unwrap();
            assert_eq!(first.len(), 2);
            assert_eq!(first[0].statement, "select project_a");
            assert_eq!(first[1].statement, "select personal");
            let other = store.history("/other", search, 10, 0).unwrap();
            assert_eq!(other.len(), 2);
            assert_eq!(other[0].statement, "select project_b");
            assert_eq!(other[1].statement, "select personal");
            let personal = store.history("", search, 10, 0).unwrap();
            assert_eq!(personal.len(), 1);
            assert_eq!(personal[0].statement, "select personal");
        }
    }

    #[test]
    fn disabled_history_skips_sql_and_errors_and_persists_personally() {
        let path = temp("history-preferences");
        let store = Store::open(&path).unwrap();
        assert!(store.history_enabled("/repo", "shop").unwrap());
        store
            .record_history(&history_entry("/repo", "shop", "select 1", 100))
            .unwrap();
        store.set_history_enabled("/repo", "shop", false).unwrap();
        let mut secret = history_entry(
            "/repo",
            "shop",
            "CREATE USER alice PASSWORD 'private_value'",
            200,
        );
        secret.error = Some("Error near private_value".into());
        store.record_history(&secret).unwrap();
        store
            .record_history(&history_entry("/repo", "shop", "select private_value", 250))
            .unwrap();
        assert_eq!(store.history("/repo", "", 10, 0).unwrap().len(), 1);
        assert!(
            store
                .history("/repo", "private_value", 10, 0)
                .unwrap()
                .is_empty()
        );
        let indexed: i64 = store
            .conn
            .query_row(
                "select count(*) from history_fts where history_fts match 'private'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(indexed, 0);
        drop(store);

        let store = Store::open(&path).unwrap();
        assert!(!store.history_enabled("/repo", "shop").unwrap());
        assert!(store.history_enabled("/other", "shop").unwrap());
        assert!(store.history_enabled("/repo", "another").unwrap());
        store.record_history(&secret).unwrap();
        assert_eq!(store.history("/repo", "", 10, 0).unwrap().len(), 1);
        store
            .record_history(&history_entry("/other", "shop", "select 2", 300))
            .unwrap();
        assert_eq!(store.history("/other", "", 10, 0).unwrap().len(), 1);
        store.set_history_enabled("/repo", "shop", true).unwrap();
        store
            .record_history(&history_entry("/repo", "shop", "select 3", 400))
            .unwrap();
        assert_eq!(store.history("/repo", "", 10, 0).unwrap().len(), 2);
    }

    #[test]
    fn language_migration_preserves_history_and_personal_preferences() {
        let path = temp("language-upgrade");
        let conn = Connection::open(&path).unwrap();
        for migration in &MIGRATIONS[..2] {
            conn.execute_batch(migration).unwrap();
        }
        conn.pragma_update(None, "user_version", 2).unwrap();
        conn.execute(
            "insert into history (at_ms, workspace, connection, statement, duration_ms, rows)
             values (1, '/repo', 'shop', 'select 42', 3, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "insert into history_preferences values ('/repo', 'shop', 0)",
            [],
        )
        .unwrap();
        drop(conn);

        let store = Store::open(&path).unwrap();
        assert_eq!(store.get_language().unwrap(), "system");
        store.set_language("es").unwrap();
        let history = store.history("/repo", "42", 10, 0).unwrap();
        assert_eq!(history.len(), 1);
        assert!(!history[0].cancelled);
        assert!(!store.history_enabled("/repo", "shop").unwrap());
        drop(store);
        assert_eq!(Store::open(&path).unwrap().get_language().unwrap(), "es");
    }

    #[test]
    fn cancellation_flag_is_independent_of_verbatim_database_errors() {
        let path = temp("history-cancellation");
        let store = Store::open(&path).unwrap();
        let mut database_error = history_entry("/repo", "shop", "select broken", 100);
        database_error.error = Some("Query cancelled".into());
        store.record_history(&database_error).unwrap();
        let mut cancelled = history_entry("/repo", "shop", "select many_rows", 200);
        cancelled.error = Some("canceling statement due to user request".into());
        cancelled.cancelled = true;
        store.record_history(&cancelled).unwrap();
        drop(store);

        let store = Store::open(&path).unwrap();
        for search in ["", "select"] {
            let history = store.history("/repo", search, 10, 0).unwrap();
            assert_eq!(history.len(), 2);
            assert!(history[0].cancelled);
            assert_eq!(history[0].error, cancelled.error);
            assert_eq!(history[0].rows, 3);
            assert!(!history[1].cancelled);
            assert_eq!(history[1].error, database_error.error);
        }
    }

    #[test]
    fn simultaneous_migrations_recheck_version_after_acquiring_writer_lock() {
        use std::cell::RefCell;
        use std::sync::mpsc;
        use std::time::Duration;

        // A per-thread busy hook lets the test wait for both writers to be blocked,
        // rather than relying on scheduling or sleeps to reproduce the race.
        thread_local! {
            static WAITING: RefCell<Option<mpsc::Sender<()>>> = const { RefCell::new(None) };
        }

        let path = temp("language-concurrent-upgrade");
        let mut blocker = Connection::open(&path).unwrap();
        blocker.pragma_update(None, "journal_mode", "wal").unwrap();
        for migration in &MIGRATIONS[..2] {
            blocker.execute_batch(migration).unwrap();
        }
        blocker.pragma_update(None, "user_version", 2).unwrap();
        let connections = [
            Connection::open(&path).unwrap(),
            Connection::open(&path).unwrap(),
        ];
        for conn in &connections {
            assert_eq!(
                conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                    .unwrap(),
                2
            );
        }
        let lock = blocker
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let (waiting, ready) = mpsc::channel();
        let workers = connections.map(|mut conn| {
            let waiting = waiting.clone();
            std::thread::spawn(move || {
                WAITING.with(|slot| slot.replace(Some(waiting)));
                conn.busy_handler(Some(|_| {
                    WAITING.with(|slot| {
                        if let Some(waiting) = slot.borrow_mut().take() {
                            let _ = waiting.send(());
                        }
                    });
                    std::thread::sleep(Duration::from_millis(1));
                    true
                }))
                .unwrap();
                Store { conn }.migrate()
            })
        });
        for _ in 0..2 {
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        lock.commit().unwrap();
        for worker in workers {
            worker.join().unwrap().unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.get_language().unwrap(), "system");
        assert!(store.history("/repo", "", 10, 0).unwrap().is_empty());
        assert_eq!(
            store
                .conn
                .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap(),
            MIGRATIONS.len() as i64
        );
    }

    /// The store 0.8.0 met on 2026-11-13 (SDB-283): schema 10 by its version, but its history
    /// table without the `cancelled` column migration 3 adds, left by a development build.
    #[test]
    fn a_store_left_half_way_by_another_build_is_an_error_that_names_the_step() {
        let path = temp("half-way");
        {
            let conn = Connection::open(&path).unwrap();
            for (i, migration) in MIGRATIONS[..10].iter().enumerate() {
                let sql = if i == 2 {
                    migration.replace(
                        "alter table history add column cancelled integer not null default 0 check (cancelled in (0, 1));",
                        "",
                    )
                } else {
                    (*migration).to_string()
                };
                conn.execute_batch(&sql).unwrap();
            }
            conn.pragma_update(None, "user_version", 10).unwrap();
        }
        let error = Store::open(&path)
            .err()
            .expect("the broken store must not open");
        assert_eq!(error.newer_schema(), None);
        let message = error.to_string();
        assert!(
            message.contains("schema 11") && message.contains("cancelled"),
            "{message}"
        );
        // Nothing was half-applied: the version is still the one the file had.
        let conn = Connection::open(&path).unwrap();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, 10);
    }

    #[test]
    fn a_store_from_a_newer_version_is_an_error_that_says_so_and_is_left_as_it_is() {
        let path = temp("newer");
        drop(Store::open(&path).unwrap());
        let newer = MIGRATIONS.len() as i64 + 5;
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", newer)
            .unwrap();
        let error = Store::open(&path)
            .err()
            .expect("a newer store must not open");
        assert_eq!(error.newer_schema(), Some(newer));
        assert!(error.to_string().contains("newer version"), "{error}");
        let version: i64 = Connection::open(&path)
            .unwrap()
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, newer);
    }

    #[test]
    fn a_negative_schema_version_is_an_error_not_a_newer_store() {
        let path = temp("negative");
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", -1)
            .unwrap();
        let error = Store::open(&path).err().expect("must not open");
        assert_eq!(error.newer_schema(), None);
        assert!(error.to_string().contains("unknown schema"), "{error}");
    }

    #[test]
    fn language_is_validated_persistent_and_isolated_by_user_directory() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let user_dirs = std::env::temp_dir().join(format!(
            "spelaion-store-language-users-{}-{nonce}",
            std::process::id()
        ));
        let first_path = user_dirs.join("first-user/state.db");
        let second_path = user_dirs.join("second-user/state.db");
        let first = Store::open(&first_path).unwrap();
        let second = Store::open(&second_path).unwrap();
        assert_eq!(first.get_language().unwrap(), "system");
        first.set_language("es").unwrap();
        assert_eq!(second.get_language().unwrap(), "system");
        second.set_language("en").unwrap();
        for invalid in ["", "fr", "ES", "es-ES", " system", "en' OR 1=1 --"] {
            assert!(first.set_language(invalid).is_err(), "{invalid}");
            assert_eq!(first.get_language().unwrap(), "es");
        }
        assert!(
            first
                .conn
                .execute(
                    "update personal_settings set value = 'invalid' where key = 'language'",
                    []
                )
                .is_err()
        );
        first.set_language("system").unwrap();
        drop(first);
        drop(second);
        assert_eq!(
            Store::open(&first_path).unwrap().get_language().unwrap(),
            "system"
        );
        assert_eq!(
            Store::open(&second_path).unwrap().get_language().unwrap(),
            "en"
        );
    }

    #[test]
    fn explorer_filters_are_per_workspace_and_connection() {
        let path = temp("explorer-filters");
        let store = Store::open(&path).unwrap();
        assert!(store.explorer_filter("/repo", "shop").unwrap().is_empty());
        let filter = ExplorerFilter {
            schema_include: vec![" tenant_* ".into(), "".into(), "public".into()],
            object_exclude: vec!["*_old".into()],
            column_exclude: vec!["password".into()],
            ..ExplorerFilter::default()
        };
        store.set_explorer_filter("/repo", "shop", &filter).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        let saved = store.explorer_filter("/repo", "shop").unwrap();
        // Trimmed, blank patterns dropped.
        assert_eq!(saved.schema_include, ["tenant_*", "public"]);
        assert_eq!(saved.object_exclude, ["*_old"]);
        assert_eq!(saved.column_exclude, ["password"]);
        assert!(saved.schema_exclude.is_empty() && saved.object_include.is_empty());
        // Another workspace's connection with the same id has its own.
        assert!(store.explorer_filter("/other", "shop").unwrap().is_empty());
        assert!(store.explorer_filter("/repo", "other").unwrap().is_empty());
        // A line break would split one pattern into two: refused.
        let broken = ExplorerFilter {
            object_include: vec!["a\nb".into()],
            ..ExplorerFilter::default()
        };
        assert!(store.set_explorer_filter("/repo", "shop", &broken).is_err());
        assert_eq!(store.explorer_filter("/repo", "shop").unwrap(), saved);
        // Clearing it removes the row.
        store
            .set_explorer_filter("/repo", "shop", &ExplorerFilter::default())
            .unwrap();
        assert!(store.explorer_filter("/repo", "shop").unwrap().is_empty());
    }

    #[test]
    fn hide_and_show_only_edit_one_kind() {
        let mut filter = ExplorerFilter {
            object_include: vec!["a*".into(), "b*".into()],
            object_exclude: vec!["orders".into()],
            ..ExplorerFilter::default()
        };
        filter.hide(FilterKind::Objects, "audit");
        filter.hide(FilterKind::Objects, "audit");
        assert_eq!(filter.object_exclude, ["orders", "audit"]);
        filter.show_only(FilterKind::Objects, &["orders".into()]);
        assert_eq!(filter.object_include, ["orders"]);
        assert_eq!(filter.object_exclude, ["audit"]);
        filter.hide(FilterKind::Columns, "password");
        filter.show_only(FilterKind::Schemas, &["public".into(), "audit".into()]);
        assert_eq!(filter.column_exclude, ["password"]);
        assert_eq!(filter.schema_include, ["public", "audit"]);
        assert!(filter.schema_exclude.is_empty() && filter.column_include.is_empty());
    }

    #[test]
    fn explorer_preferences_start_at_their_defaults_and_persist() {
        let path = temp("explorer");
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.get_explorer_preferences().unwrap(),
            ExplorerPreferences::default()
        );
        let defaults = ExplorerPreferences::default();
        assert!(
            defaults.sort_alphabetically
                && defaults.sort_ignore_case
                && defaults.server_side_filters
        );
        assert!(
            !defaults.show_system
                && !defaults.folders_first
                && !defaults.connected_only
                && !defaults.link_with_editor
        );
        assert_eq!(defaults.recent_connections, 5);
        // Every field is saved on its own: each one flipped from its default.
        let changed = ExplorerPreferences {
            show_system: true,
            sort_alphabetically: false,
            sort_ignore_case: false,
            folders_first: true,
            connected_only: true,
            server_side_filters: false,
            link_with_editor: true,
            recent_connections: 12,
        };
        store.set_explorer_preferences(&changed).unwrap();
        for count in [0, MAX_RECENT_CONNECTIONS as u32 + 1] {
            let refused = ExplorerPreferences {
                recent_connections: count,
                ..changed
            };
            assert!(store.set_explorer_preferences(&refused).is_err());
        }
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.get_explorer_preferences().unwrap(), changed);
        // Another setting does not touch them.
        reopened.set_theme("light").unwrap();
        assert_eq!(reopened.get_explorer_preferences().unwrap(), changed);
    }

    #[test]
    fn editor_preferences_persist_and_reject_invalid_values_without_partial_writes() {
        let path = std::env::temp_dir().join(format!("spelaion-editor-{}.db", std::process::id()));
        let store = Store::open(&path).unwrap();
        let defaults = EditorPreferences::default();
        assert_eq!(store.get_editor_preferences().unwrap(), defaults);
        let changed = EditorPreferences {
            font: "Consolas".into(),
            font_size: 16,
            line_height: 24,
            zoom: 125,
            keyword_case: "upper".into(),
            word_wrap: true,
            ..defaults.clone()
        };
        store.set_editor_preferences(&changed).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.get_editor_preferences().unwrap(), changed);
        for invalid in [
            EditorPreferences {
                tab_size: 0,
                ..defaults.clone()
            },
            EditorPreferences {
                font: "url(evil)".into(),
                ..defaults.clone()
            },
            EditorPreferences {
                line_height: 1,
                ..defaults.clone()
            },
            EditorPreferences {
                comma_position: "unknown".into(),
                ..defaults.clone()
            },
            // Only the zoom steps: never a size of its own, nor nothing.
            EditorPreferences {
                zoom: 0,
                ..defaults.clone()
            },
            EditorPreferences {
                zoom: 133,
                ..defaults.clone()
            },
            EditorPreferences {
                zoom: 1000,
                ..defaults
            },
        ] {
            assert!(store.set_editor_preferences(&invalid).is_err());
            assert_eq!(store.get_editor_preferences().unwrap(), changed);
        }
        // A damaged zoom reads as 100 and leaves the other preferences as they were.
        store.set_personal_setting("editor.zoom", "9999").unwrap();
        assert_eq!(
            store.get_editor_preferences().unwrap(),
            EditorPreferences {
                zoom: DEFAULT_EDITOR_ZOOM,
                ..changed
            }
        );
        drop(store);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn recent_folders_are_newest_first_bounded_and_forgotten_on_request() {
        let path = temp("recent-folders");
        let store = Store::open(&path).unwrap();
        assert!(store.recent_folders().unwrap().is_empty());
        let folder = |n: usize| {
            if cfg!(windows) {
                format!("C:\\work\\repo{n}")
            } else {
                format!("/work/repo{n}")
            }
        };
        for n in 0..12 {
            store.add_recent_folder(&folder(n)).unwrap();
        }
        let recent = store.recent_folders().unwrap();
        assert_eq!(recent.len(), MAX_RECENT_FOLDERS);
        assert_eq!(recent[0], folder(11));
        // Opened again: first, once.
        store.add_recent_folder(&folder(5)).unwrap();
        let recent = store.recent_folders().unwrap();
        assert_eq!(recent[0], folder(5));
        assert_eq!(recent.iter().filter(|f| **f == folder(5)).count(), 1);
        assert!(store.forget_recent_folder(&folder(5)).unwrap());
        assert!(!store.forget_recent_folder(&folder(5)).unwrap());
        assert!(!store.recent_folders().unwrap().contains(&folder(5)));
        for refused in ["", "relative/path", "C:\\a\nb", "/a\u{7}b"] {
            assert!(store.add_recent_folder(refused).is_err(), "{refused:?}");
        }
        // A damaged value keeps only what can be a folder's path.
        store
            .set_personal_setting(
                "recent_folders",
                &format!("{}\nrelative\n\u{1}x", folder(1)),
            )
            .unwrap();
        assert_eq!(store.recent_folders().unwrap(), vec![folder(1)]);
        drop(store);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn interface_size_is_one_of_its_steps_and_persists() {
        let path = temp("interface-size");
        let store = Store::open(&path).unwrap();
        assert_eq!(store.get_interface_size().unwrap(), DEFAULT_INTERFACE_SIZE);
        store.set_interface_size(150).unwrap();
        for refused in [0, 1, 99, 101, 151, 200, u16::MAX] {
            assert!(store.set_interface_size(refused).is_err(), "{refused}");
        }
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.get_interface_size().unwrap(), 150);
        // What is not a step (a damaged file) reads as the default.
        for damaged in ["abc", "", "-1", "1000", "99"] {
            store
                .set_personal_setting("interface_size", damaged)
                .unwrap();
            assert_eq!(
                store.get_interface_size().unwrap(),
                DEFAULT_INTERFACE_SIZE,
                "{damaged}"
            );
        }
        drop(store);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn connection_variables_are_kept_per_workspace_and_connection() {
        let path = temp("variables");
        let store = Store::open(&path).unwrap();
        assert!(store.connection_variables("w", "shop").unwrap().is_empty());
        store
            .set_connection_variable("w", "shop", "customer", Some("42"))
            .unwrap();
        store
            .set_connection_variable("w", "shop", "_cols", Some("id, name\n-- with a comment"))
            .unwrap();
        store
            .set_connection_variable("w", "shop", "customer", Some("43"))
            .unwrap();
        store
            .set_connection_variable("w", "other", "customer", Some("1"))
            .unwrap();
        store
            .set_connection_variable("elsewhere", "shop", "customer", Some("2"))
            .unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.connection_variables("w", "shop").unwrap(),
            [
                (
                    "_cols".to_string(),
                    "id, name\n-- with a comment".to_string()
                ),
                ("customer".to_string(), "43".to_string()),
            ]
        );
        assert_eq!(store.connection_variables("w", "other").unwrap().len(), 1);
        // Removing one leaves the others, and removing it again changes nothing.
        store
            .set_connection_variable("w", "shop", "customer", None)
            .unwrap();
        store
            .set_connection_variable("w", "shop", "customer", None)
            .unwrap();
        assert_eq!(store.connection_variables("w", "shop").unwrap().len(), 1);
        assert_eq!(
            store.connection_variables("elsewhere", "shop").unwrap(),
            [("customer".to_string(), "2".to_string())]
        );
    }

    #[test]
    fn a_variable_that_cannot_be_one_is_refused_and_nothing_is_saved() {
        let store = Store::open(&temp("variables-refused")).unwrap();
        for name in [
            "",
            "1x",
            "a b",
            "a-b",
            "env:HOME",
            "user.name",
            &"a".repeat(65),
        ] {
            assert!(
                store
                    .set_connection_variable("w", "shop", name, Some("1"))
                    .is_err(),
                "{name}"
            );
            assert!(!is_variable_name(name), "{name}");
        }
        for value in ["a\0b".to_string(), "x".repeat(MAX_VARIABLE_VALUE + 1)] {
            assert!(
                store
                    .set_connection_variable("w", "shop", "v", Some(&value))
                    .is_err()
            );
        }
        assert!(store.connection_variables("w", "shop").unwrap().is_empty());
        // The longest name and value are accepted.
        store
            .set_connection_variable(
                "w",
                "shop",
                &"a".repeat(MAX_VARIABLE_NAME),
                Some(&"x".repeat(MAX_VARIABLE_VALUE)),
            )
            .unwrap();
        assert_eq!(store.connection_variables("w", "shop").unwrap().len(), 1);
    }

    #[test]
    fn display_preferences_start_as_the_database_prints_and_persist() {
        let path = temp("display");
        let store = Store::open(&path).unwrap();
        let defaults = DisplayPreferences::default();
        assert!(defaults.as_stored);
        assert_eq!(store.get_display_preferences().unwrap(), defaults);
        let changed = DisplayPreferences {
            as_stored: false,
            date: "%d/%m/%Y".into(),
            time: "%H:%M".into(),
            timestamp: "%d/%m/%Y %H:%M:%S".into(),
            grouping: "dot".into(),
            decimal: "comma".into(),
            time_zone: "Europe/Madrid".into(),
            binary: "base64".into(),
        };
        store.set_display_preferences(&changed).unwrap();
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.get_display_preferences().unwrap(), changed);
        // A text that is not one short line is refused, and nothing changes.
        for bad in ["%Y\n%m".to_string(), "x".repeat(129)] {
            let refused = DisplayPreferences {
                date: bad,
                as_stored: true,
                ..changed.clone()
            };
            assert!(reopened.set_display_preferences(&refused).is_err());
        }
        assert_eq!(reopened.get_display_preferences().unwrap(), changed);
        // The grid's other preferences are kept apart.
        assert_eq!(
            reopened.get_grid_preferences().unwrap(),
            GridPreferences::default()
        );
    }

    #[test]
    fn copy_preferences_start_at_their_defaults_and_persist() {
        let path = temp("copy");
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.get_copy_preferences().unwrap(),
            CopyPreferences::default()
        );
        // Every field is saved on its own: each one changed from its default.
        let changed = CopyPreferences {
            delimiter: ";".into(),
            quote: String::new(),
            row_delimiter: "crlf".into(),
            null_text: "NULL".into(),
            header: false,
            row_numbers: true,
        };
        store.set_copy_preferences(&changed).unwrap();
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.get_copy_preferences().unwrap(), changed);
        // What could not be read back is refused, and nothing of it is saved.
        for refused in [
            CopyPreferences {
                delimiter: String::new(),
                ..changed.clone()
            },
            CopyPreferences {
                delimiter: ";;".into(),
                ..changed.clone()
            },
            CopyPreferences {
                quote: "''".into(),
                ..changed.clone()
            },
            CopyPreferences {
                row_delimiter: "cr".into(),
                ..changed.clone()
            },
            CopyPreferences {
                null_text: "a\nb".into(),
                ..changed.clone()
            },
            CopyPreferences {
                null_text: "x".repeat(129),
                header: true,
                ..changed.clone()
            },
        ] {
            assert!(
                reopened.set_copy_preferences(&refused).is_err(),
                "{refused:?}"
            );
        }
        assert_eq!(reopened.get_copy_preferences().unwrap(), changed);
        // The grid's preferences are kept apart.
        assert_eq!(
            reopened.get_grid_preferences().unwrap(),
            GridPreferences::default()
        );
    }

    #[test]
    fn grid_preferences_start_at_their_defaults_and_persist() {
        let path = temp("grid");
        let store = Store::open(&path).unwrap();
        let defaults = GridPreferences::default();
        assert_eq!(store.get_grid_preferences().unwrap(), defaults);
        assert!(defaults.zebra && defaults.null_text && !defaults.bool_checkboxes);
        assert_eq!(defaults.result_tabs, 20);
        // Every field is saved on its own: each one changed from its default.
        let changed = GridPreferences {
            viewer_wrap: false,
            zebra: false,
            null_text: false,
            bool_checkboxes: true,
            result_tabs: 5,
            colorize: true,
            header_type: false,
            header_comment: true,
            font_size: 15,
        };
        for font_size in [MIN_GRID_FONT - 1, MAX_GRID_FONT + 1] {
            let out_of_range = GridPreferences {
                font_size,
                ..changed
            };
            assert!(store.set_grid_preferences(&out_of_range).is_err());
        }
        assert!(!defaults.colorize && defaults.header_type && !defaults.header_comment);
        assert_eq!(defaults.font_size, 12);
        // A number of result tabs out of range is refused, and nothing is saved.
        for result_tabs in [0, MAX_RESULT_TABS + 1] {
            let out_of_range = GridPreferences {
                result_tabs,
                ..changed
            };
            assert!(store.set_grid_preferences(&out_of_range).is_err());
        }
        assert_eq!(store.get_grid_preferences().unwrap(), defaults);
        store.set_grid_preferences(&changed).unwrap();
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.get_grid_preferences().unwrap(), changed);
        // The explorer's preferences are kept apart.
        assert_eq!(
            reopened.get_explorer_preferences().unwrap(),
            ExplorerPreferences::default()
        );
        let one = GridPreferences {
            null_text: true,
            ..changed
        };
        reopened.set_grid_preferences(&one).unwrap();
        assert_eq!(reopened.get_grid_preferences().unwrap(), one);
    }

    #[test]
    fn script_preferences_start_at_their_defaults_and_persist() {
        let path = temp("script");
        let store = Store::open(&path).unwrap();
        let defaults = ScriptPreferences::default();
        assert_eq!(store.get_script_preferences().unwrap(), defaults);
        assert_eq!(defaults.on_error, ScriptErrorMode::Stop);
        assert!(!defaults.notify, "notifications are opt-in");
        for on_error in [
            ScriptErrorMode::Continue,
            ScriptErrorMode::Ask,
            ScriptErrorMode::Stop,
        ] {
            let changed = ScriptPreferences {
                on_error,
                notify: true,
                notify_after_seconds: 120,
                confirm_delay_seconds: 3,
                statement_savepoints: true,
            };
            store.set_script_preferences(&changed).unwrap();
            assert_eq!(store.get_script_preferences().unwrap(), changed);
        }
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(
            reopened
                .get_script_preferences()
                .unwrap()
                .notify_after_seconds,
            120
        );
        // A threshold out of range never reaches the store.
        for bad in [0, ScriptPreferences::MAX_NOTIFY_AFTER + 1] {
            let wrong = ScriptPreferences {
                notify_after_seconds: bad,
                ..defaults
            };
            assert!(reopened.set_script_preferences(&wrong).is_err());
        }
        assert_eq!(
            reopened
                .get_script_preferences()
                .unwrap()
                .notify_after_seconds,
            120
        );
        assert_eq!(
            reopened.get_grid_preferences().unwrap(),
            GridPreferences::default()
        );
        // The pause before "Run anyway": none by default, and at most a few seconds.
        assert_eq!(defaults.confirm_delay_seconds, 0);
        assert_eq!(
            reopened
                .get_script_preferences()
                .unwrap()
                .confirm_delay_seconds,
            3
        );
        let wrong = ScriptPreferences {
            confirm_delay_seconds: ScriptPreferences::MAX_CONFIRM_DELAY + 1,
            ..defaults
        };
        assert!(reopened.set_script_preferences(&wrong).is_err());
        // A value written by hand out of range reads as the default.
        reopened
            .set_personal_setting("script.confirm_delay", "3600")
            .unwrap();
        assert_eq!(
            reopened
                .get_script_preferences()
                .unwrap()
                .confirm_delay_seconds,
            0
        );
    }

    #[test]
    fn an_agent_restriction_covers_both_connection_ids_while_it_moves() {
        let path = temp("stage-mcp-restriction");
        let store = Store::open(&path).unwrap();
        store
            .set_mcp_connection_read_only("/repo", "notes", true)
            .unwrap();
        store
            .stage_mcp_connection_move("/repo", "notes", "new/notes")
            .unwrap();
        assert!(store.mcp_connection_read_only("/repo", "notes").unwrap());
        assert!(
            store
                .mcp_connection_read_only("/repo", "new/notes")
                .unwrap()
        );
        assert!(
            !store
                .mcp_connection_read_only("/other", "new/notes")
                .unwrap()
        );

        store
            .move_connection_settings(Some("/repo"), "notes", "new/notes")
            .unwrap();
        assert!(!store.mcp_connection_read_only("/repo", "notes").unwrap());
        assert!(
            store
                .mcp_connection_read_only("/repo", "new/notes")
                .unwrap()
        );
    }

    #[test]
    fn a_moved_connection_keeps_its_settings_and_never_takes_another_s() {
        let path = temp("move-settings");
        let mut store = Store::open(&path).unwrap();
        let filter = ExplorerFilter {
            schema_include: vec!["sales".into()],
            ..ExplorerFilter::default()
        };
        let bookmark = |connection: &str| Bookmark {
            connection: connection.into(),
            database: None,
            schema: "public".into(),
            name: "orders".into(),
            kind: BookmarkKind::Table,
            detail: String::new(),
        };
        let tabs = |connection: &str| SavedTabs {
            tabs: vec![SavedTab {
                text: "select 1".into(),
                connection: Some(connection.into()),
                ..SavedTab::default()
            }],
            active: Some(0),
        };
        // A repository connection in /repo, and the same identifier in another repository.
        for workspace in ["/repo", "/other"] {
            store
                .set_explorer_filter(workspace, "eu/orders", &filter)
                .unwrap();
            store
                .add_bookmark(workspace, &bookmark("eu/orders"))
                .unwrap();
            store
                .set_history_enabled(workspace, "eu/orders", false)
                .unwrap();
            store.save_open_tabs(workspace, &tabs("eu/orders")).unwrap();
        }
        store
            .set_connection_variable("/repo", "eu/orders", "region", Some("eu"))
            .unwrap();
        // An older connection left a history setting under the new identifier.
        store
            .set_history_enabled("/repo", "prod/orders", true)
            .unwrap();

        store
            .move_connection_settings(Some("/repo"), "eu/orders", "prod/orders")
            .unwrap();
        assert_eq!(
            store.explorer_filter("/repo", "prod/orders").unwrap(),
            filter
        );
        assert_eq!(
            store.explorer_filter("/repo", "eu/orders").unwrap(),
            ExplorerFilter::default()
        );
        assert_eq!(store.bookmarks("/repo").unwrap(), [bookmark("prod/orders")]);
        assert_eq!(
            store.connection_variables("/repo", "prod/orders").unwrap(),
            [("region".to_string(), "eu".to_string())]
        );
        assert!(
            !store.history_enabled("/repo", "prod/orders").unwrap(),
            "history switched off stays off"
        );
        assert_eq!(store.open_tabs("/repo").unwrap(), tabs("prod/orders"));
        // Another repository's connection of the same identifier is someone else's.
        assert_eq!(
            store.explorer_filter("/other", "eu/orders").unwrap(),
            filter
        );
        assert_eq!(store.bookmarks("/other").unwrap(), [bookmark("eu/orders")]);
        assert!(!store.history_enabled("/other", "eu/orders").unwrap());
        assert_eq!(store.open_tabs("/other").unwrap(), tabs("eu/orders"));

        // A personal connection is the same in every workspace: all of them follow.
        for workspace in ["/repo", ""] {
            store
                .set_explorer_filter(workspace, "~/local", &filter)
                .unwrap();
            store
                .set_history_enabled(workspace, "~/local", false)
                .unwrap();
        }
        // A stale "off" under the new identifier, from an older connection, goes with it.
        store.set_history_enabled("", "~/dev/local", false).unwrap();
        store.set_history_enabled("/repo", "~/old", false).unwrap();
        store
            .move_connection_settings(None, "~/old", "~/dev/old")
            .unwrap();
        assert!(!store.history_enabled("/repo", "~/dev/old").unwrap());
        store
            .move_connection_settings(None, "~/local", "~/dev/local")
            .unwrap();
        for workspace in ["/repo", ""] {
            assert_eq!(
                store.explorer_filter(workspace, "~/dev/local").unwrap(),
                filter
            );
            assert!(!store.history_enabled(workspace, "~/dev/local").unwrap());
            assert!(store.history_enabled(workspace, "~/local").unwrap());
        }
        // Moving one with no settings clears what an older one left under the new name.
        store.set_history_enabled("", "~/target", false).unwrap();
        store
            .move_connection_settings(None, "~/plain", "~/target")
            .unwrap();
        assert!(store.history_enabled("", "~/target").unwrap());
    }

    #[test]
    fn bookmarks_are_kept_per_workspace_once_each() {
        let path = temp("bookmarks");
        let store = Store::open(&path).unwrap();
        let orders = Bookmark {
            connection: "shop".into(),
            database: None,
            schema: "public".into(),
            name: "orders".into(),
            kind: BookmarkKind::Table,
            detail: String::new(),
        };
        let total = Bookmark {
            name: "total".into(),
            kind: BookmarkKind::Function,
            detail: "integer".into(),
            ..orders.clone()
        };
        store.add_bookmark("/repo", &orders).unwrap();
        store.add_bookmark("/repo", &orders).unwrap();
        store.add_bookmark("/repo", &total).unwrap();
        store.add_bookmark("", &orders).unwrap();
        assert_eq!(
            store.bookmarks("/repo").unwrap(),
            [orders.clone(), total.clone()]
        );
        assert_eq!(store.bookmarks("").unwrap(), std::slice::from_ref(&orders));
        assert!(store.bookmarks("/other").unwrap().is_empty());
        // An overload with other arguments is another bookmark.
        let other = Bookmark {
            detail: "text".into(),
            ..total.clone()
        };
        assert!(!store.remove_bookmark("/repo", &other).unwrap());
        assert!(store.remove_bookmark("/repo", &total).unwrap());
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.bookmarks("/repo").unwrap(), [orders]);
    }

    /// ADR-074, SDB-505: a same-named table of two databases of one connection is two
    /// bookmarks, and the connection's own database is the one bookmarks always had.
    #[test]
    fn bookmarks_of_two_databases_of_a_connection_are_kept_apart() {
        let store = Store::open(&temp("bookmarks-by-database")).unwrap();
        let own = Bookmark {
            connection: "tenants".into(),
            database: None,
            schema: "public".into(),
            name: "orders".into(),
            kind: BookmarkKind::Table,
            detail: String::new(),
        };
        let billing = Bookmark {
            database: Some("billing".into()),
            ..own.clone()
        };
        store.add_bookmark("/repo", &own).unwrap();
        store.add_bookmark("/repo", &billing).unwrap();
        assert_eq!(
            store.bookmarks("/repo").unwrap(),
            [own.clone(), billing.clone()]
        );
        assert!(store.remove_bookmark("/repo", &billing).unwrap());
        assert_eq!(store.bookmarks("/repo").unwrap(), [own]);
    }

    /// ADR-074, SDB-505: a store written before databases had a level keeps every bookmark,
    /// table filter and kept tab, each on its connection's own database.
    #[test]
    fn a_store_from_before_databases_keeps_its_rows_on_the_connections_own_database() {
        let path = temp("by-database-upgrade");
        // Every migration before the two that gave databases a level.
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.contains("explorer_bookmarks_by_database"))
            .unwrap();
        {
            let conn = Connection::open(&path).unwrap();
            for migration in &MIGRATIONS[..before] {
                conn.execute_batch(migration).unwrap();
            }
            conn.pragma_update(None, "user_version", before as i64)
                .unwrap();
            conn.execute_batch(
                "insert into explorer_bookmarks values ('/repo', 'shop', 'public', 'orders', 'table', '', 1);
                 insert into table_filter_history values ('/repo', 'shop', 'public', 'orders', 'id > 1', 2);
                 insert into table_filter_defaults values ('/repo', 'shop', 'public', 'orders', 'id > 1');
                 insert into open_tabs (workspace, position, active, text, connection, pinned)
                     values ('/repo', 0, 1, 'select 1', 'shop', 0);",
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.bookmarks("/repo").unwrap(),
            [Bookmark {
                connection: "shop".into(),
                database: None,
                schema: "public".into(),
                name: "orders".into(),
                kind: BookmarkKind::Table,
                detail: String::new(),
            }]
        );
        let table = FilteredTable {
            workspace: "/repo".into(),
            connection: "shop".into(),
            database: None,
            schema: "public".into(),
            name: "orders".into(),
        };
        assert_eq!(store.table_filter_history(&table).unwrap(), ["id > 1"]);
        assert_eq!(
            store.table_default_filter(&table).unwrap().as_deref(),
            Some("id > 1")
        );
        let tabs = store.open_tabs("/repo").unwrap();
        assert_eq!(tabs.tabs[0].connection.as_deref(), Some("shop"));
        assert_eq!(tabs.tabs[0].database, None);
        // Another database of the same connection has nothing of the own one's.
        let billing = FilteredTable {
            database: Some("billing".into()),
            ..table
        };
        assert!(store.table_filter_history(&billing).unwrap().is_empty());
        assert_eq!(store.table_default_filter(&billing).unwrap(), None);
    }

    #[test]
    fn connection_name_pattern_is_unset_until_chosen_and_persistent() {
        let path = temp("connection-name-pattern");
        let store = Store::open(&path).unwrap();
        assert_eq!(store.get_connection_name_pattern().unwrap(), None);
        store
            .set_connection_name_pattern(Some("{engine} {host}"))
            .unwrap();
        store.set_theme("dark").unwrap();
        let reopened = Store::open(&path).unwrap();
        assert_eq!(
            reopened.get_connection_name_pattern().unwrap().as_deref(),
            Some("{engine} {host}")
        );
        reopened.set_connection_name_pattern(Some("")).unwrap();
        assert_eq!(
            reopened.get_connection_name_pattern().unwrap().as_deref(),
            Some("")
        );
        reopened.set_connection_name_pattern(None).unwrap();
        assert_eq!(reopened.get_connection_name_pattern().unwrap(), None);
        assert_eq!(reopened.get_theme().unwrap(), "dark");
    }

    #[test]
    fn update_check_is_on_until_turned_off_and_persistent() {
        let path = temp("update-check");
        let store = Store::open(&path).unwrap();
        assert!(store.get_update_check().unwrap());
        store.set_update_check(false).unwrap();
        assert!(!store.get_update_check().unwrap());
        store.set_theme("dark").unwrap();
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert!(!reopened.get_update_check().unwrap());
        assert_eq!(reopened.get_theme().unwrap(), "dark");
        reopened.set_update_check(true).unwrap();
        assert!(reopened.get_update_check().unwrap());
    }

    #[test]
    fn theme_is_validated_persistent_and_independent_of_language() {
        let path = temp("theme");
        let store = Store::open(&path).unwrap();
        assert_eq!(store.get_theme().unwrap(), "system");
        store.set_language("es").unwrap();
        store.set_theme("dark").unwrap();
        for invalid in ["", "Dark", "blue", " light", "dark' OR 1=1 --"] {
            assert!(store.set_theme(invalid).is_err(), "{invalid}");
            assert_eq!(store.get_theme().unwrap(), "dark");
        }
        // The database rejects invalid values even if they bypass the Rust validation.
        for sql in [
            "update personal_settings set value = 'blue' where key = 'theme'",
            "insert or replace into personal_settings (key, value) values ('theme', 'blue')",
        ] {
            assert!(store.conn.execute(sql, []).is_err(), "{sql}");
        }
        store.set_theme("light").unwrap();
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.get_theme().unwrap(), "light");
        assert_eq!(reopened.get_language().unwrap(), "es");
    }

    #[test]
    fn theme_migration_preserves_existing_settings() {
        let path = temp("theme-upgrade");
        {
            let mut conn = Connection::open(&path).unwrap();
            let tx = conn.transaction().unwrap();
            for migration in &MIGRATIONS[..3] {
                tx.execute_batch(migration).unwrap();
            }
            tx.pragma_update(None, "user_version", 3).unwrap();
            tx.execute(
                "insert into personal_settings (key, value) values ('language', 'es')",
                [],
            )
            .unwrap();
            tx.commit().unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.get_language().unwrap(), "es");
        assert_eq!(store.get_theme().unwrap(), "system");
    }

    #[test]
    fn mcp_settings_start_permissive_as_before_and_persist() {
        let path = temp("mcp-settings");
        let store = Store::open(&path).unwrap();
        assert!(!store.mcp_read_only().unwrap());
        assert_eq!(store.mcp_output_format().unwrap(), ToolOutput::Json);
        store.set_mcp_read_only(true).unwrap();
        store.set_mcp_output_format(ToolOutput::Toon).unwrap();
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert!(reopened.mcp_read_only().unwrap());
        assert_eq!(reopened.mcp_output_format().unwrap(), ToolOutput::Toon);
        reopened.set_mcp_read_only(false).unwrap();
        assert!(!reopened.mcp_read_only().unwrap());
    }

    #[test]
    fn mcp_read_only_cannot_be_switched_off_by_a_strange_value() {
        let path = temp("mcp-read-only-values");
        let store = Store::open(&path).unwrap();
        store.set_mcp_read_only(true).unwrap();
        store.set_mcp_output_format(ToolOutput::Json).unwrap();
        // The database refuses any other value, through any statement.
        for sql in [
            "update personal_settings set value = 'no' where key = 'mcp.read_only'",
            "update personal_settings set value = 'OFF' where key = 'mcp.read_only'",
            "update personal_settings set value = '' where key = 'mcp.read_only'",
            "insert or replace into personal_settings (key, value) values ('mcp.read_only', 'false')",
            "update personal_settings set value = 'yaml' where key = 'mcp.output_format'",
            "insert into personal_settings (key, value) values ('mcp.output_format', 'markdown')",
        ] {
            assert!(store.conn.execute(sql, []).is_err(), "{sql}");
        }
        assert!(store.mcp_read_only().unwrap());
        // Even if one got in (an older or damaged database), only `off` lets agents write.
        store
            .conn
            .execute_batch(
                "drop trigger personal_settings_mcp_update;
                 update personal_settings set value = 'false' where key = 'mcp.read_only';",
            )
            .unwrap();
        assert!(store.mcp_read_only().unwrap());
    }

    /// ADR-071: nothing asks until the user says so, and the wait has a default and bounds.
    #[test]
    fn mcp_approval_starts_off_persists_and_keeps_its_wait_in_bounds() {
        let path = temp("mcp-approval");
        let store = Store::open(&path).unwrap();
        assert!(!store.mcp_approval().unwrap());
        assert_eq!(store.mcp_approval_wait().unwrap(), 120);
        store.set_mcp_approval(true).unwrap();
        store.set_mcp_approval_wait(600).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert!(store.mcp_approval().unwrap());
        assert_eq!(store.mcp_approval_wait().unwrap(), 600);
        store.set_mcp_approval(false).unwrap();
        assert!(!store.mcp_approval().unwrap());
        store.set_mcp_approval_wait(10).unwrap();
        for seconds in [0, 9, 601, u32::MAX] {
            assert!(store.set_mcp_approval_wait(seconds).is_err(), "{seconds}");
        }
        assert_eq!(store.mcp_approval_wait().unwrap(), 10);
    }

    /// ADR-071, point 10: the app's notification is on and bringing the window forward off until
    /// changed; the four are saved together, or none when the wait is out of bounds.
    #[test]
    fn mcp_approval_settings_save_together_with_the_apps_preferences() {
        let path = temp("mcp-approval-settings");
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.mcp_approval_settings().unwrap(),
            McpApprovalSettings {
                ask: false,
                wait_seconds: 120,
                notify: true,
                raise_window: false,
            }
        );
        let chosen = McpApprovalSettings {
            ask: true,
            wait_seconds: 45,
            notify: false,
            raise_window: true,
        };
        store.set_mcp_approval_settings(&chosen).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.mcp_approval_settings().unwrap(), chosen);
        assert!(store.mcp_approval().unwrap());
        assert_eq!(store.mcp_approval_wait().unwrap(), 45);
        let refused = McpApprovalSettings {
            ask: false,
            wait_seconds: 5,
            notify: true,
            raise_window: false,
        };
        assert!(store.set_mcp_approval_settings(&refused).is_err());
        assert_eq!(store.mcp_approval_settings().unwrap(), chosen);
    }

    #[test]
    fn mcp_approval_cannot_be_switched_off_by_a_strange_value() {
        let path = temp("mcp-approval-values");
        let store = Store::open(&path).unwrap();
        store.set_mcp_approval(true).unwrap();
        store.set_mcp_approval_wait(30).unwrap();
        for sql in [
            "update personal_settings set value = 'no' where key = 'mcp.approval'",
            "update personal_settings set value = 'OFF' where key = 'mcp.approval'",
            "update personal_settings set value = '' where key = 'mcp.approval'",
            "insert or replace into personal_settings (key, value) values ('mcp.approval', 'on')",
            "update personal_settings set value = '9' where key = 'mcp.approval_wait'",
            "update personal_settings set value = '601' where key = 'mcp.approval_wait'",
            "update personal_settings set value = '30s' where key = 'mcp.approval_wait'",
            "update personal_settings set value = '' where key = 'mcp.approval_wait'",
            "insert or replace into personal_settings (key, value) values ('mcp.approval_wait', '-30')",
        ] {
            assert!(store.conn.execute(sql, []).is_err(), "{sql}");
        }
        // Even if one got in, only `off` stops asking, and an unusable wait is the default.
        store
            .conn
            .execute_batch(
                "drop trigger personal_settings_mcp_approval_update;
                 update personal_settings set value = 'never' where key = 'mcp.approval';
                 update personal_settings set value = '99999' where key = 'mcp.approval_wait';",
            )
            .unwrap();
        assert!(store.mcp_approval().unwrap());
        assert_eq!(store.mcp_approval_wait().unwrap(), 120);
    }

    /// SDB-32: an entry keeps the database its statement ran in; a store from before the column
    /// opens with its entries intact, without one, and an empty database is kept as none.
    #[test]
    fn audit_entries_keep_their_database_and_older_entries_survive_the_migration() {
        let path = temp("audit-database");
        let before = MIGRATIONS
            .iter()
            .position(|m| m.contains("alter table audit add column database text"))
            .unwrap();
        {
            let conn = Connection::open(&path).unwrap();
            for migration in &MIGRATIONS[..before] {
                conn.execute_batch(migration).unwrap();
            }
            conn.pragma_update(None, "user_version", before as i64)
                .unwrap();
            conn.execute(
                "insert into audit (at_ms, client, connection, statement, decision, session, tool, folder)
                 values (1, 'claude-code', 'prod/orders', 'select 1', 'executed', 's0', 'run_query', '/work/a')",
                [],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let mut sales = AuditEntry::now("claude-code", "~/mysql", "select 2", Decision::Executed);
        sales.database = Some("sales".into());
        let mut empty = AuditEntry::now("claude-code", "~/mysql", "select 3", Decision::Failed);
        empty.database = Some(String::new());
        store.record(&sales).unwrap();
        store.record(&empty).unwrap();
        let entries = store.audit_events(&AuditFilter::default(), 10, 0).unwrap();
        let databases: Vec<(&str, Option<&str>)> = entries
            .iter()
            .rev()
            .map(|r| (r.entry.statement.as_str(), r.entry.database.as_deref()))
            .collect();
        assert_eq!(
            databases,
            [
                ("select 1", None),
                ("select 2", Some("sales")),
                ("select 3", None)
            ]
        );
        // The old entry is whole: its folder, session and tool are still there.
        let old = &entries.last().unwrap().entry;
        assert_eq!(
            (
                old.folder.as_deref(),
                old.session.as_deref(),
                old.tool.as_deref()
            ),
            (Some("/work/a"), Some("s0"), Some("run_query"))
        );
    }

    /// ADR-075 (SDB-495): an entry keeps its connection's folder, so two repositories'
    /// `prod/orders` are told apart; a store from before the column opens with its entries
    /// intact, without a folder.
    #[test]
    fn audit_entries_keep_their_folder_and_older_entries_survive_the_migration() {
        let path = temp("audit-folder");
        // Found by its text, never as "the last one" (later migrations follow it).
        let before = MIGRATIONS
            .iter()
            .position(|m| m.contains("alter table audit add column folder text"))
            .unwrap();
        {
            let conn = Connection::open(&path).unwrap();
            for migration in &MIGRATIONS[..before] {
                conn.execute_batch(migration).unwrap();
            }
            conn.pragma_update(None, "user_version", before as i64)
                .unwrap();
            conn.execute(
                "insert into audit (at_ms, client, connection, statement, decision, session, tool)
                 values (1, 'claude-code', 'prod/orders', 'select 1', 'executed', 's0', 'run_query')",
                [],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let mut a = AuditEntry::now("claude-code", "prod/orders", "select 2", Decision::Executed);
        a.folder = Some("/work/service-a".into());
        let mut b = AuditEntry::now("claude-code", "prod/orders", "select 3", Decision::Executed);
        b.folder = Some("/work/service-b".into());
        store.record(&a).unwrap();
        store.record(&b).unwrap();
        store
            .record(&AuditEntry::now(
                "claude-code",
                "~/local",
                "select 4",
                Decision::Executed,
            ))
            .unwrap();
        let entries = store.audit_events(&AuditFilter::default(), 10, 0).unwrap();
        let folders: Vec<(&str, Option<&str>)> = entries
            .iter()
            .rev()
            .map(|r| (r.entry.statement.as_str(), r.entry.folder.as_deref()))
            .collect();
        assert_eq!(
            folders,
            [
                ("select 1", None),
                ("select 2", Some("/work/service-a")),
                ("select 3", Some("/work/service-b")),
                ("select 4", None),
            ]
        );
        // The old entry is whole: its session and tool are still there.
        let old = &entries.last().unwrap().entry;
        assert_eq!(
            (old.session.as_deref(), old.tool.as_deref()),
            (Some("s0"), Some("run_query"))
        );
    }

    #[test]
    fn audit_entries_are_filtered_by_folder() {
        // ADR-075: two servers started in two folders, both on `prod/orders`.
        let path = temp("audit-by-folder");
        let store = Store::open(&path).unwrap();
        for (statement, folder) in [
            ("select a", Some("/work/service-a")),
            ("select b", Some("/work/service-b")),
            ("select a2", Some("/work/service-a")),
            ("select personal", None),
        ] {
            let mut entry =
                AuditEntry::now("claude-code", "prod/orders", statement, Decision::Executed);
            entry.folder = folder.map(Into::into);
            store.record(&entry).unwrap();
        }
        let by = |folder: AuditFolder| {
            let filter = AuditFilter {
                folder: Some(folder),
                ..AuditFilter::default()
            };
            let statements: Vec<String> = store
                .audit_events(&filter, 10, 0)
                .unwrap()
                .into_iter()
                .map(|r| r.entry.statement)
                .collect();
            assert_eq!(store.audit_count(&filter).unwrap(), statements.len() as i64);
            statements
        };
        assert_eq!(
            by(AuditFolder::Folder("/work/service-a".into())),
            ["select a2", "select a"]
        );
        assert_eq!(
            by(AuditFolder::Folder("/work/service-b".into())),
            ["select b"]
        );
        assert_eq!(by(AuditFolder::NoFolder), ["select personal"]);
        assert_eq!(
            store.audit_folders().unwrap(),
            ["/work/service-a", "/work/service-b"]
        );
    }

    fn call(session: &str, tool: &str, statement: &str, decision: Decision) -> AuditEntry {
        let mut entry = AuditEntry::now("claude-code", "~/shop", statement, decision);
        entry.session = Some(session.into());
        entry.tool = Some(tool.into());
        entry
    }

    #[test]
    fn audit_events_are_filtered_counted_and_grouped_by_session() {
        let path = temp("audit-activity");
        let store = Store::open(&path).unwrap();
        // An entry from before sessions were recorded.
        store
            .record(&AuditEntry::now("old", "c", "select 0", Decision::Executed))
            .unwrap();
        store
            .record(&call("s1", "run_query", "select 1", Decision::Executed))
            .unwrap();
        store
            .record(&call(
                "s1",
                "execute_write",
                "drop table t",
                Decision::Rejected,
            ))
            .unwrap();
        store
            .record(&call(
                "s2",
                "run_query",
                "select 100% of_it",
                Decision::Failed,
            ))
            .unwrap();
        store
            .record(&call("s2", "list_objects", "schemas", Decision::Executed))
            .unwrap();

        let all = AuditFilter::default();
        assert_eq!(store.audit_count(&all).unwrap(), 5);
        let newest = store.audit_events(&all, 2, 0).unwrap();
        assert_eq!(newest[0].entry.statement, "schemas");
        assert_eq!(newest[1].entry.statement, "select 100% of_it");
        assert_eq!(store.audit_events(&all, 2, 4).unwrap().len(), 1);

        let by = |filter: AuditFilter| {
            store
                .audit_events(&filter, 100, 0)
                .unwrap()
                .into_iter()
                .map(|r| r.entry.statement)
                .collect::<Vec<_>>()
        };
        // Search is literal: `%` and `_` are not wildcards.
        assert_eq!(
            by(AuditFilter {
                search: "100%".into(),
                ..all.clone()
            }),
            ["select 100% of_it"]
        );
        assert_eq!(
            by(AuditFilter {
                search: "_".into(),
                ..all.clone()
            }),
            ["select 100% of_it"]
        );
        assert_eq!(
            by(AuditFilter {
                search: "DROP Table".into(),
                ..all.clone()
            }),
            ["drop table t"]
        );
        assert_eq!(
            by(AuditFilter {
                tool: Some("run_query".into()),
                ..all.clone()
            }),
            ["select 100% of_it", "select 1"]
        );
        assert_eq!(
            by(AuditFilter {
                decision: Some(Decision::Rejected),
                ..all.clone()
            }),
            ["drop table t"]
        );
        assert_eq!(
            by(AuditFilter {
                session: Some("s1".into()),
                ..all.clone()
            }),
            ["drop table t", "select 1"]
        );
        assert_eq!(
            store
                .audit_count(&AuditFilter {
                    session: Some("s2".into()),
                    ..all.clone()
                })
                .unwrap(),
            2
        );
        assert_eq!(
            store.audit_tools().unwrap(),
            ["execute_write", "list_objects", "run_query"]
        );
        let sessions = store.audit_sessions(10).unwrap();
        assert_eq!(
            sessions.len(),
            2,
            "entries without a session belong to none"
        );
        assert_eq!(sessions[0].session, "s2");
        assert_eq!(
            (sessions[0].calls, sessions[0].refused, sessions[0].failed),
            (2, 0, 1)
        );
        assert_eq!(
            (sessions[1].calls, sessions[1].refused, sessions[1].failed),
            (2, 1, 0)
        );
        assert!(sessions[1].started_ms <= sessions[1].ended_ms);
    }

    #[test]
    fn clearing_an_inflight_write_does_not_link_its_outcome_to_a_later_call() {
        let path = temp("audit-clear-during-write");
        let store = Store::open(&path).unwrap();
        let mut app = Store::open(&path).unwrap();
        let mut entry = AuditEntry::now("client", "notes", "first", Decision::Unknown);
        let first = store.begin_write(&entry).unwrap();
        assert_eq!(app.clear_audit("desktop").unwrap(), 1);
        entry.statement = "second".into();
        let _still_open = store.begin_write(&entry).unwrap();
        entry.statement = "first".into();
        entry.decision = Decision::Executed;
        store.finish_write(first, &entry).unwrap();
        let entries = app.recent(3).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].decision, Decision::Executed);
        assert_eq!(entries[1].statement, "second");
        assert_eq!(entries[1].decision, Decision::Unknown);
        assert_eq!(entries[2].decision, Decision::Cleared);
    }

    #[test]
    fn clearing_the_audit_log_leaves_a_record_and_keeps_it_append_only() {
        let path = temp("audit-clear");
        let mut store = Store::open(&path).unwrap();
        for n in 0..3 {
            store
                .record(&call(
                    "s1",
                    "run_query",
                    &format!("select {n}"),
                    Decision::Executed,
                ))
                .unwrap();
        }
        assert_eq!(store.clear_audit("SpelaionDB").unwrap(), 3);
        let left = store.audit_events(&AuditFilter::default(), 10, 0).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].entry.decision, Decision::Cleared);
        assert_eq!(left[0].entry.detail.as_deref(), Some("3 entries cleared"));
        assert_eq!(left[0].entry.client, "SpelaionDB");
        // The protections are back: the record of the clearing cannot go either.
        assert!(store.conn.execute("delete from audit", []).is_err());
        assert!(
            store
                .conn
                .execute("update audit set detail = 'x'", [])
                .is_err()
        );
        assert!(
            store
                .conn
                .execute("delete from audit where decision = 'cleared'", [])
                .is_err()
        );
        // A second clear removes that record and leaves its own.
        assert_eq!(store.clear_audit("SpelaionDB").unwrap(), 1);
        assert_eq!(store.audit_count(&AuditFilter::default()).unwrap(), 1);
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert!(reopened.conn.execute("delete from audit", []).is_err());
    }

    #[test]
    fn the_activity_migration_keeps_the_old_audit_log() {
        let path = temp("audit-upgrade");
        {
            let mut conn = Connection::open(&path).unwrap();
            let tx = conn.transaction().unwrap();
            // Every migration before the activity's (the ninth).
            let before = 8;
            for migration in &MIGRATIONS[..before] {
                tx.execute_batch(migration).unwrap();
            }
            tx.pragma_update(None, "user_version", before as i64)
                .unwrap();
            tx.execute(
                "insert into audit (at_ms, client, connection, statement, decision)
                 values (1, 'old', 'c', 'select 1', 'executed')",
                [],
            )
            .unwrap();
            tx.commit().unwrap();
        }
        let store = Store::open(&path).unwrap();
        let old = &store.recent(1).unwrap()[0];
        assert_eq!(old.statement, "select 1");
        assert_eq!((old.session.as_deref(), old.tool.as_deref()), (None, None));
        assert!(store.conn.execute("delete from audit", []).is_err());
    }
}
