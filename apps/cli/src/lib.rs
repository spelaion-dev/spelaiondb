//! `spelaiondb`'s command line: what it accepts (`Cli`, `Command`) and the reference page
//! written from that definition (`reference`). The binary in `main.rs` runs it.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

pub mod reference;
pub mod task;

#[derive(Parser)]
#[command(
    name = "spelaiondb",
    version,
    about = "SpelaionDB from the command line"
)]
pub struct Cli {
    /// Personal configuration directory (defaults to the system one).
    #[arg(long, global = true, env = "SPELAION_USER_DIR")]
    pub user_dir: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Opens a saved PostgreSQL, MySQL, MariaDB, SQL Server, SQLite, DuckDB or ClickHouse
    /// execution plan locally, without connecting or executing SQL.
    Plan {
        /// The saved execution plan file.
        path: PathBuf,
        /// Export the complete normalized table as formula-safe CSV instead of JSON.
        #[arg(long)]
        csv: Option<PathBuf>,
        /// Node offset of the bounded JSON page.
        #[arg(long, default_value_t = 0)]
        offset: usize,
        /// Number of nodes in the JSON page.
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Read-only MCP server over stdio, for AI agents.
    Mcp {
        /// Directory from which to search for `.spelaion/` (defaults to the current one).
        #[arg(long)]
        workspace: Option<PathBuf>,
        /// Maximum time per query, in seconds.
        #[arg(long, default_value_t = 30)]
        timeout: u64,
        /// Every connection read-only for this server, whatever each one allows (ADR-033).
        #[arg(long)]
        read_only: bool,
    },
    /// Lists the visible connections and whether they are exposed to the MCP.
    Connections {
        /// Directory from which to search for `.spelaion/` (defaults to the current one).
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Trusts a repository: allows resolving the secrets and commands of its `.spelaion/`.
    Trust {
        /// Repository directory (defaults to the one containing the current directory).
        path: Option<PathBuf>,
        /// Revokes trust instead of granting it.
        #[arg(long)]
        revoke: bool,
    },
    /// Checks a repository's `.spelaion/` for a team's CI or pre-commit hook: files that do
    /// not load, passwords written in commands, private keys in the repository… Exits with 1
    /// when it finds an error (or a warning, with --strict). It reads nothing personal for its
    /// findings; it then notes, from your own connection-types.toml, each Production-like type
    /// on which you turned a question off (ADR-098), which never fails it.
    Check {
        /// Repository directory (defaults to the one containing the current directory).
        path: Option<PathBuf>,
        /// Fail on warnings too.
        #[arg(long)]
        strict: bool,
    },
    /// Shows the latest entries of the MCP audit log.
    Audit {
        /// Number of entries to show.
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Tasks saved in the app: list them, run one now, or show its runs (ADR-089). Nothing
    /// runs on its own: to repeat a task, call `spelaiondb task run NAME` from cron or the
    /// Windows Task Scheduler.
    Task {
        #[command(subcommand)]
        action: task::TaskCommand,
    },
}
