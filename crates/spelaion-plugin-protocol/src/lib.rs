//! The protocol between the core and an engine plugin (ADR-041), as `docs/plugin-protocol.md`
//! describes it: frames over the plugin's standard input and output, JSON-RPC 2.0 messages for
//! control and Arrow IPC for rows.
//!
//! This crate is only the wire: the types of the messages, the frames and the Arrow encoding.
//! The plugin's side is `spelaion-plugin-sdk`, the core's side is `spelaion-plugin-host`.

mod frame;
pub mod ipc;
mod message;

pub use frame::{Frame, FrameError, MAX_FRAME, read_frame, write_frame};
pub use message::{
    CatalogRequest, Connect, ConnectResult, CreateDatabase, ErrorData, Execute, Initialize,
    InitializeResult, InsertRows, InsertRowsResult, Message, PlanRun, Program, RenewPassword,
    RpcError, Run, SessionRequest, StreamCredit, StreamDone, StreamError, StreamId, StreamNotice,
    Version, code, method,
};

/// The version this build of the protocol speaks.
pub const VERSION: Version = Version { major: 1, minor: 5 };

/// The version that added requests (`Run::Request`) and connection options (ADR-056).
pub const REQUESTS: Version = Version { major: 1, minor: 1 };

/// The version that added a relation's properties, partitions and dependencies (SDB-393).
pub const DETAILS: Version = Version { major: 1, minor: 2 };

/// The version that added the schema object kinds `sink`, `connection` and `secret`, the server
/// object kinds `cluster` and `cluster_replica`, and `server_object_definition` (ADR-082).
pub const CATALOG_KINDS: Version = Version { major: 1, minor: 3 };

/// Also in 1.3: columns of bytes in `insert_rows` and the `insert_bytes` capability (SDB-464). A
/// plugin built on 1.3's first SDK (`plugin-sdk-v0.4.0`) does not say `insert_bytes`, which
/// reads as false: it is never sent bytes.
pub const BYTES: Version = Version { major: 1, minor: 3 };

/// The version that added `describe_tables`: every table of a schema described in one request
/// (SDB-220). A plugin of an older version is not asked, and the core describes each table.
/// 1.4 is SpelaionDB 0.17's version: whatever else 0.17 adds to the protocol joins it, with a
/// constant of its own, rather than another version.
pub const BATCHED_TABLES: Version = Version { major: 1, minor: 4 };

/// The version that added `renew_password`: a new password for an open session, with which the
/// core renews short-lived credentials (ADR-095). 1.5 is SpelaionDB 0.20's version: whatever else
/// 0.20 adds to the protocol joins it, with a constant of its own.
pub const RENEWED_PASSWORDS: Version = Version { major: 1, minor: 5 };

/// How many record batches a plugin may have sent on a stream without credit given back, when
/// it has no reason to choose otherwise.
pub const DEFAULT_CREDIT: u32 = 8;
