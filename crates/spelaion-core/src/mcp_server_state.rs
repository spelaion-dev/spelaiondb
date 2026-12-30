//! What the MCP page can honestly say about the server (ADR-104).
//!
//! The app does not run `spelaiondb mcp`: each AI client starts its own over stdio and stops it
//! when it likes, and nothing tells the app. So the page never says the server is running. It
//! says the two things this computer proves: which AI clients' files set it up, and when a
//! `spelaiondb mcp` last recorded a call in the activity log.

use std::path::PathBuf;

use spelaion_config::mcp_clients::{self, ClientEnv, InstallState, McpClient, ServerCommand};
use spelaion_store::AuditSession;

use crate::history::{HistoryError, QueryHistory};

/// The MCP page's state, shown at the right of its header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpServerState {
    /// No AI client's file has the server, and no call is recorded.
    NotSetUp,
    /// `clients` AI clients' files have the server; no call is recorded (none yet, or the log
    /// was cleared).
    SetUp { clients: u32 },
    /// The latest call a `spelaiondb mcp` recorded: when, and the client that made it.
    /// `clients` is how many AI clients' files have the server, and may be 0 when it was set up
    /// some other way (a project's file, a client the page does not know).
    Called {
        at_ms: i64,
        client: String,
        clients: u32,
    },
}

impl McpServerState {
    /// From how many clients have the server and the most recent recorded session.
    pub fn decide(clients: u32, latest: Option<&AuditSession>) -> McpServerState {
        match latest {
            Some(session) => McpServerState::Called {
                at_ms: session.ended_ms,
                client: session.client.clone(),
                clients,
            },
            None if clients == 0 => McpServerState::NotSetUp,
            None => McpServerState::SetUp { clients },
        }
    }
}

/// Whether a client's file has our entry: with this command or another one (both start a
/// `spelaiondb mcp`). One whose command goes away when the app closes does not count, nor does
/// an unreadable file, which proves nothing.
fn has_server(state: &InstallState) -> bool {
    match state {
        InstallState::Installed | InstallState::Different => true,
        InstallState::NoFile
        | InstallState::NotInstalled
        | InstallState::Fleeting
        | InstallState::Unreadable(_) => false,
    }
}

/// How many of the AI clients the page knows have the server in their file.
pub fn mcp_clients_set_up(env: &ClientEnv, command: &ServerCommand) -> u32 {
    McpClient::ALL
        .into_iter()
        .filter(|&client| {
            let path: PathBuf = mcp_clients::config_path(client, env);
            has_server(&mcp_clients::install_state(client, &path, command))
        })
        .count() as u32
}

/// The page's state: the clients' files are read off the async runtime, the latest session
/// from the store.
pub async fn mcp_server_state(
    env: ClientEnv,
    command: ServerCommand,
    history: &QueryHistory,
) -> Result<McpServerState, HistoryError> {
    let clients = tokio::task::spawn_blocking(move || mcp_clients_set_up(&env, &command))
        .await
        .unwrap_or(0);
    let latest = history.audit_sessions(1).await?;
    Ok(McpServerState::decide(clients, latest.first()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use spelaion_config::mcp_clients::Os;
    use spelaion_store::{AuditEntry, Decision, Store};
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "spelaion-core-{name}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn session(client: &str, ended_ms: i64) -> AuditSession {
        AuditSession {
            session: "1-2".into(),
            client: client.into(),
            started_ms: ended_ms - 10,
            ended_ms,
            calls: 3,
            refused: 0,
            failed: 0,
        }
    }

    fn write_client(env: &ClientEnv, client: McpClient, command: &ServerCommand) {
        let path = mcp_clients::config_path(client, env);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, mcp_clients::manual_config(client, command)).unwrap();
    }

    #[test]
    fn nothing_set_up_and_no_call_is_not_set_up() {
        assert_eq!(McpServerState::decide(0, None), McpServerState::NotSetUp);
    }

    #[test]
    fn set_up_without_a_call_says_how_many_clients() {
        assert_eq!(
            McpServerState::decide(2, None),
            McpServerState::SetUp { clients: 2 }
        );
    }

    #[test]
    fn a_recorded_call_wins_even_without_a_client_set_up_here() {
        assert_eq!(
            McpServerState::decide(0, Some(&session("claude-code", 1_000))),
            McpServerState::Called {
                at_ms: 1_000,
                client: "claude-code".into(),
                clients: 0,
            }
        );
    }

    #[test]
    fn only_files_with_our_entry_count() {
        let root = temp_dir("mcp-state-clients");
        let env = ClientEnv::under(&root, Os::current());
        let command = ServerCommand::new(Path::new("/opt/spelaiondb"));
        assert_eq!(mcp_clients_set_up(&env, &command), 0);

        // Our entry with this command, our entry with another, one with an AppImage's own
        // command, a file without it, and one that cannot be read.
        write_client(&env, McpClient::ClaudeCode, &command);
        write_client(
            &env,
            McpClient::Cursor,
            &ServerCommand::new(Path::new("/old/spelaiondb")),
        );
        write_client(
            &env,
            McpClient::Codex,
            &ServerCommand::new(Path::new("/tmp/.mount_SpelaiAb/usr/bin/spelaiondb")),
        );
        let windsurf = mcp_clients::config_path(McpClient::Windsurf, &env);
        std::fs::create_dir_all(windsurf.parent().unwrap()).unwrap();
        std::fs::write(&windsurf, r#"{"mcpServers": {"other": {"command": "x"}}}"#).unwrap();
        let antigravity = mcp_clients::config_path(McpClient::Antigravity, &env);
        std::fs::create_dir_all(antigravity.parent().unwrap()).unwrap();
        std::fs::write(&antigravity, "{ not json").unwrap();

        assert_eq!(mcp_clients_set_up(&env, &command), 2);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn the_latest_recorded_session_gives_the_last_call() {
        let root = temp_dir("mcp-state-calls");
        let env = ClientEnv::under(&root.join("home"), Os::current());
        let command = ServerCommand::new(Path::new("/opt/spelaiondb"));
        let db = root.join("state.db");
        let history = QueryHistory::open(db.clone()).unwrap();
        assert_eq!(
            mcp_server_state(env.clone(), command.clone(), &history)
                .await
                .unwrap(),
            McpServerState::NotSetUp
        );

        // A clearing leaves a record with no session: it is no call.
        history.clear_audit().await.unwrap();
        write_client(&env, McpClient::Codex, &command);
        assert_eq!(
            mcp_server_state(env.clone(), command.clone(), &history)
                .await
                .unwrap(),
            McpServerState::SetUp { clients: 1 }
        );

        let store = Store::open(&db).unwrap();
        for (client, session, at_ms) in [("cursor", "10-1", 5_000), ("claude-code", "20-2", 9_000)]
        {
            let mut entry = AuditEntry::now(client, "~/c", "select 1", Decision::Executed);
            entry.session = Some(session.into());
            entry.at_ms = at_ms;
            store.record(&entry).unwrap();
        }
        drop(store);
        assert_eq!(
            mcp_server_state(env, command, &history).await.unwrap(),
            McpServerState::Called {
                at_ms: 9_000,
                client: "claude-code".into(),
                clients: 1,
            }
        );
        drop(history);
        // The store's actor may still hold the file on Windows for a moment.
        let _ = std::fs::remove_dir_all(root);
    }
}
