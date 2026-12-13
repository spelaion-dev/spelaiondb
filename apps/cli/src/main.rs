//! `spelaiondb`: MCP server and configuration utilities.
//!
//! For an agent (Claude Code, Claude Desktop…): `{"command": "spelaiondb", "args": ["mcp"]}`.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use clap::{Parser, Subcommand};
use spelaion_config::{
    ProgramKind, RepositoryPrograms, Severity, Source, TrustStore, check_workspace,
    default_user_dir, find_workspace, load, repository_programs,
};
use spelaion_store::{Decision, Store};

mod task;

#[derive(Parser)]
#[command(
    name = "spelaiondb",
    version,
    about = "SpelaionDB from the command line"
)]
struct Cli {
    /// Personal configuration directory (defaults to the system one).
    #[arg(long, global = true, env = "SPELAION_USER_DIR")]
    user_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Opens a saved PostgreSQL, MySQL, MariaDB, SQL Server, SQLite or DuckDB execution plan
    /// locally, without connecting or executing SQL.
    Plan {
        path: PathBuf,
        /// Export the complete normalized table as formula-safe CSV instead of JSON.
        #[arg(long)]
        csv: Option<PathBuf>,
        /// Node offset of the bounded JSON page.
        #[arg(long, default_value_t = 0)]
        offset: usize,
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

/// `spelaiondb check`: prints each finding and fails when it must (ADR-022), then a note for
/// each Production-like type on which this user turned a question off (ADR-098). The notes
/// never change the exit status.
fn check(path: Option<PathBuf>, strict: bool, personal: Option<PathBuf>) -> Result<()> {
    let start = workspace_or_cwd(path)?;
    let root = find_workspace(&start).ok_or_else(|| {
        anyhow!(
            "{} is not inside a repository with .spelaion/",
            start.display()
        )
    })?;
    let findings = check_workspace(&root);
    let (mut errors, mut warnings) = (0, 0);
    for finding in &findings {
        let shown = finding.path.strip_prefix(&root).unwrap_or(&finding.path);
        let label = match finding.severity {
            Severity::Error => {
                errors += 1;
                "error"
            }
            Severity::Warning => {
                warnings += 1;
                "warning"
            }
        };
        println!("{}: {label}: {}", shown.display(), finding.message);
    }
    println!(
        "{}: {errors} error(s), {warnings} warning(s)",
        spelaion_config::workspace_dir(&root).display()
    );
    if let Some(dir) = personal.filter(|dir| dir.is_dir()) {
        let config = load(Some(&root), &dir);
        if let Ok(trust) = TrustStore::load(&dir) {
            for note in spelaion_config::personal_waiver_notes(&config, &trust) {
                println!("note: {note}");
            }
        }
    }
    if errors > 0 || (strict && warnings > 0) {
        return Err(anyhow!("the check failed"));
    }
    Ok(())
}

/// What a repository's files can start, as `spelaiondb trust` prints it before trusting: the
/// file, the key, what it starts and the text as written (bounded and with hidden characters
/// escaped by the configuration crate). Files that did not load are said apart, so a list that
/// may miss something never reads as "starts no program".
fn programs_text(list: &RepositoryPrograms) -> String {
    let mut out = String::new();
    if list.programs.is_empty() {
        if list.unread.is_empty() {
            out.push_str("Its connection and tunnel files start no program.\n");
        }
    } else {
        out.push_str("Its files can start these programs once it is trusted:\n");
        for item in &list.programs {
            let text = match &item.text {
                Some(text) => text.as_str(),
                None => "(not set: the usual program)",
            };
            out.push_str(&format!(
                "  {} {}: {}: {text}\n",
                item.file,
                item.key,
                program_kind_text(item.kind)
            ));
        }
    }
    if !list.unread.is_empty() {
        out.push_str("These files could not be read, so what they start is not listed:\n");
        for file in &list.unread {
            out.push_str(&format!("  {}: {}\n", file.file, file.problem));
        }
    }
    out
}

fn program_kind_text(kind: ProgramKind) -> &'static str {
    match kind {
        ProgramKind::SecretCommand => "a shell command, for a password",
        ProgramKind::OnePassword => "1Password's CLI (op), for a password",
        ProgramKind::HopCommand => "a shell command, as the way to the SSH server",
        ProgramKind::Kubectl => "kubectl",
        ProgramKind::Kubeconfig => "a kubeconfig, whose credential plugins kubectl runs",
        ProgramKind::AwsCli => "the AWS CLI, for an SSM session",
        ProgramKind::RemoteSqlite3 => "sqlite3, on the tunnel's last server",
        ProgramKind::LocalDb => "SqlLocalDB, to start the LocalDB instance",
        ProgramKind::Java => "Java, through SpelaionDB's JDBC bridge",
        ProgramKind::ExternalPlugin => "a plugin you added, for this engine",
    }
}

fn user_dir(cli: &Cli) -> Result<PathBuf> {
    let dir = match &cli.user_dir {
        Some(dir) => dir.clone(),
        None => {
            let dir = default_user_dir()
                .ok_or_else(|| anyhow!("the configuration directory cannot be found"))?;
            // First start after the rename (ADR-023): the old personal folder is copied, not
            // moved.
            if let Some(old) = spelaion_config::legacy_user_dir()
                && let Err(e) = spelaion_config::migrate_user_dir(&old, &dir)
            {
                eprintln!("could not copy the old personal folder: {e}");
            }
            dir
        }
    };
    // Query history and audit live there: other local users must not read them. On stderr:
    // in `spelaiondb mcp`, stdout is the protocol.
    if let Err(e) = spelaion_config::ensure_private_dir(&dir) {
        eprintln!("could not make the personal folder private: {e}");
    }
    Ok(dir)
}

fn workspace_or_cwd(path: Option<PathBuf>) -> Result<PathBuf> {
    match path {
        Some(p) => Ok(p),
        None => std::env::current_dir().context("reading the current directory"),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Command::Plan {
        path,
        csv,
        offset,
        limit,
    } = &cli.command
    {
        let plans = spelaion_core::plan::PlanStore::new();
        let summary = plans.insert(spelaion_core::plan::read_plan(path)?)?;
        if let Some(csv) = csv {
            plans.export_csv(summary.id, &Default::default(), csv, &Default::default())?;
        } else {
            println!("{}", plans.tool_json(summary.id, *offset, *limit, 60_000)?);
        }
        return Ok(());
    }
    // Checking a repository needs no personal directory (it runs in CI): it is only read, when
    // it exists, for the notes about this user's own waivers (ADR-098).
    if let Command::Check { path, strict } = cli.command {
        let personal = cli.user_dir.clone().or_else(default_user_dir);
        return check(path, strict, personal);
    }
    let user_dir = user_dir(&cli)?;
    match cli.command {
        Command::Plan { .. } => unreachable!("handled above"),
        Command::Check { .. } => unreachable!("handled above"),
        Command::Mcp {
            workspace,
            timeout,
            read_only,
        } => {
            // stdout is the protocol channel: notices go to stderr. Where a panic happens goes
            // there and to the app log (SDB-163); the tool call that panicked answers an error.
            // A plugin that fails to start or dies is written to the app log too (SDB-537).
            let log = spelaion_core::AppLog::in_user_dir(&user_dir);
            spelaion_core::install_panic_log(Some(log.clone()));
            spelaion_core::plugins::log_plugin_events(log);
            let options = spelaion_mcp::ServerOptions {
                workspace: Some(workspace_or_cwd(workspace)?),
                user_dir,
                timeout: Duration::from_secs(timeout),
                read_only,
                secret_command_limit: spelaion_config::SECRET_COMMAND_LIMIT,
            };
            spelaion_mcp::serve_stdio(options)
                .await
                .map_err(|e| anyhow!(e))
        }
        Command::Connections { workspace } => {
            let config = load(Some(&workspace_or_cwd(workspace)?), &user_dir);
            let trust = TrustStore::load(&user_dir)?;
            if let Some(root) = &config.workspace_root {
                let status = if trust.is_trusted(root) {
                    "trusted"
                } else {
                    "NOT TRUSTED (spelaiondb trust)"
                };
                println!("Repository: {} — {status}", root.display());
            }
            for c in &config.connections {
                let origin = match c.id.source {
                    Source::Workspace => "repo",
                    Source::User => "personal",
                };
                let mcp = if c.file.mcp.exposed {
                    "exposed to the MCP"
                } else {
                    "not exposed"
                };
                println!(
                    "{:<30} {:<9} {:<9} {} — {mcp}",
                    c.id.to_string(),
                    c.file.engine.as_str(),
                    origin,
                    c.name()
                );
                // Its tags and the user's description, indented under it.
                if !c.file.tags.is_empty() {
                    println!("    tags: {}", c.file.tags.join(", "));
                }
                for line in c.file.description.as_deref().unwrap_or_default().lines() {
                    println!("    {}", line.trim_end());
                }
            }
            for problem in &config.problems {
                eprintln!("problem: {problem}");
            }
            Ok(())
        }
        Command::Trust { path, revoke } => {
            let start = workspace_or_cwd(path)?;
            let root = find_workspace(&start).ok_or_else(|| {
                anyhow!(
                    "{} is not inside a repository with .spelaion/",
                    start.display()
                )
            })?;
            if revoke {
                TrustStore::update(&user_dir, |trust| trust.revoke(&root))?;
                println!("Trust revoked for {}", root.display());
            } else {
                let config = load(Some(&root), &user_dir);
                // What its files can start, read as written, before it is trusted (ADR-076,
                // point 7): the same list the app's trust dialog shows.
                if let Some(programs) = repository_programs(&config) {
                    print!("{}", programs_text(&programs));
                }
                let changes = TrustStore::update(&user_dir, |trust| trust.trust(&config))?;
                for change in &changes {
                    println!("Accepted: {change}");
                }
                println!(
                    "{} is now trusted as it is: its connections can resolve secrets and run the commands in its configuration. A later change to one of them is asked about again.",
                    root.display()
                );
            }
            Ok(())
        }
        Command::Task { action } => {
            spelaion_core::install_panic_log(Some(spelaion_core::AppLog::in_user_dir(&user_dir)));
            task::command(&user_dir, action).await
        }
        Command::Audit { limit } => {
            let store = Store::open(&spelaion_config::state_db(&user_dir))?;
            // Secrets in statements are masked, as on the app's MCP page (ADR-033).
            for e in store
                .recent(limit)?
                .iter()
                .map(spelaion_core::audit::redacted)
            {
                let decision = match e.decision {
                    Decision::Executed => "executed",
                    Decision::Rejected => "REJECTED",
                    Decision::Failed => "failed",
                    Decision::Cleared => "log cleared",
                    Decision::Unknown => "unknown",
                };
                let detail = e.detail.map(|d| format!(" — {d}")).unwrap_or_default();
                println!(
                    "[{}] {} · {} · {decision}: {}{detail}",
                    e.at_ms, e.client, e.connection, e.statement
                );
            }
            Ok(())
        }
    }
}
