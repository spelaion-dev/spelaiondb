//! What a repository's connection and tunnel files would start on this computer, or name as a
//! program, listed for the first "trust this repository" question (ADR-022, ADR-076 point 7).
//!
//! The list is read from the files as written and nothing else (ADR-022): no `${…}` variable is
//! expanded, no secret is read, no program is started and no path is looked at, in the
//! repository or outside it. It only shows more before the user trusts: what trusting pins is
//! [`crate::TrustStore`]'s and does not change. A connection or tunnel file that did not load
//! is listed apart, so a list that may be missing something never reads as empty.

use std::path::Path;

use crate::load::{Config, Source, shown_text, workspace_dir};
use crate::model::{ConnectionFile, Engine, HopConfig, SecretSpec, TunnelFile, localdb_instance};
use crate::secrets::SecretRef;

/// The longest text of a file shown for one item, in characters; longer ones end in `…`.
pub const PROGRAM_TEXT_SHOWN: usize = 300;

/// The longest file name or problem shown, in characters.
const FILE_SHOWN: usize = 200;

/// What a key makes this computer start, or names as a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramKind {
    /// A `cmd:` secret: a line of shell run on this computer when connecting.
    SecretCommand,
    /// An `op://` secret: 1Password's CLI (`op read`) run on this computer.
    OnePassword,
    /// A hop's `command`: a line of shell run on this computer as the SSH transport.
    HopCommand,
    /// A network profile's `[before]`: a program run on this computer before the route opens
    /// (ADR-076). Its text has the arguments too.
    BeforeRoute,
    /// The `kubectl` executable run on this computer (ADR-015, ADR-050).
    Kubectl,
    /// A kubeconfig file, which can make `kubectl` run the credential plugins it names.
    Kubeconfig,
    /// The AWS CLI run on this computer for an SSM session (ADR-050).
    AwsCli,
    /// The `sqlite3` program run on the tunnel's last server (ADR-018).
    RemoteSqlite3,
    /// Microsoft's `SqlLocalDB`, run on this computer to start a LocalDB instance (ADR-068).
    LocalDb,
    /// This computer's Java runtime, started with SpelaionDB's JDBC bridge (ADR-059).
    Java,
    /// A plugin the user added themselves, which serves this engine (ADR-055, point 5).
    ExternalPlugin,
}

/// One key of a repository file that starts a program or names one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryProgram {
    /// The file, relative to the repository root, with `/` between folders.
    pub file: String,
    /// The key, as the review of a change names it (`password.secret`, `hops.0.command`…).
    pub key: String,
    pub kind: ProgramKind,
    /// The text as written, at most [`PROGRAM_TEXT_SHOWN`] characters, hidden characters
    /// escaped. `None`: the key is not written, so the kind's own program runs (`kubectl`,
    /// `aws` or `sqlite3` found as usual).
    pub text: Option<String>,
}

/// A repository connection or tunnel file that did not load: what it would start is unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadFile {
    /// The file, relative to the repository root.
    pub file: String,
    /// Why it did not load, bounded and with hidden characters escaped.
    pub problem: String,
}

/// What a repository's files can start, for the first trust question.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryPrograms {
    pub programs: Vec<RepositoryProgram>,
    /// Connection and tunnel files that did not load. When there are some, the list may be
    /// missing what they start, and nobody may say the repository starts no program.
    pub unread: Vec<UnreadFile>,
}

impl RepositoryPrograms {
    /// Whether the repository's files certainly start no program: none listed, and every
    /// connection and tunnel file read.
    pub fn starts_nothing(&self) -> bool {
        self.programs.is_empty() && self.unread.is_empty()
    }
}

/// What the connection and tunnel files of the repository open in `config` would start, read
/// from the files as loaded (see the module's notes). `None` without a repository.
pub fn repository_programs(config: &Config) -> Option<RepositoryPrograms> {
    let root = config.workspace_root.as_deref()?;
    let mut out = RepositoryPrograms::default();
    let repository_kubernetes_profiles: Vec<&str> = config
        .tunnels
        .iter()
        .filter(|t| t.source == Source::Workspace && t.file.kubernetes.is_some())
        .map(|t| t.name.as_str())
        .collect();
    for entry in config
        .connections
        .iter()
        .filter(|c| c.id.source == Source::Workspace)
    {
        let file = relative(root, &entry.file_path);
        let profile_runs_kubectl = entry
            .file
            .tunnel
            .as_deref()
            .is_some_and(|name| repository_kubernetes_profiles.contains(&name));
        connection_programs(&file, &entry.file, profile_runs_kubectl, &mut out.programs);
    }
    for entry in config
        .tunnels
        .iter()
        .filter(|t| t.source == Source::Workspace)
    {
        let file = relative(root, &entry.file_path);
        tunnel_programs(&file, &entry.file, &mut out.programs);
    }
    let dir = workspace_dir(root);
    let (connections, tunnels) = (dir.join("connections"), dir.join("tunnels"));
    for problem in config.problems.iter().filter(|p| p.blocks()) {
        if problem.file.starts_with(&connections) || problem.file.starts_with(&tunnels) {
            out.unread.push(UnreadFile {
                file: relative(root, &problem.file),
                problem: shown_text(&problem.message, FILE_SHOWN),
            });
        }
    }
    Some(out)
}

fn relative(root: &Path, path: &Path) -> String {
    let path = path.strip_prefix(root).unwrap_or(path);
    let text = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    shown_text(&text, FILE_SHOWN)
}

fn push(
    out: &mut Vec<RepositoryProgram>,
    file: &str,
    key: impl Into<String>,
    kind: ProgramKind,
    text: Option<&str>,
) {
    out.push(RepositoryProgram {
        file: file.to_string(),
        key: key.into(),
        kind,
        text: text.map(|t| shown_text(t, PROGRAM_TEXT_SHOWN)),
    });
}

/// A secret reference that runs a program: `cmd:` and `op://`. Read as the resolver reads it
/// (`SecretRef`), never resolved. One that does not parse runs nothing: it fails to resolve.
fn secret_program(out: &mut Vec<RepositoryProgram>, file: &str, key: &str, spec: &SecretSpec) {
    let kind = match spec.secret.parse::<SecretRef>() {
        Ok(SecretRef::Command(_)) => ProgramKind::SecretCommand,
        Ok(SecretRef::OnePassword(_)) => ProgramKind::OnePassword,
        Ok(SecretRef::Keychain(_) | SecretRef::Env(_) | SecretRef::Prompt) | Err(_) => return,
    };
    push(
        out,
        file,
        format!("{key}.secret"),
        kind,
        Some(spec.secret.as_str()),
    );
}

fn connection_programs(
    file: &str,
    connection: &ConnectionFile,
    profile_runs_kubectl: bool,
    out: &mut Vec<RepositoryProgram>,
) {
    if let Some(spec) = &connection.password {
        secret_program(out, file, "password", spec);
    }
    if let Some(kubernetes) = &connection.kubernetes {
        match &kubernetes.kubectl {
            Some(kubectl) => push(
                out,
                file,
                "kubernetes.kubectl",
                ProgramKind::Kubectl,
                Some(kubectl),
            ),
            // The repository's Kubernetes profile lists its own `kubectl`.
            None if profile_runs_kubectl => {}
            None => push(out, file, "kubernetes.kubectl", ProgramKind::Kubectl, None),
        }
        if let Some(kubeconfig) = &kubernetes.kubeconfig {
            push(
                out,
                file,
                "kubernetes.kubeconfig",
                ProgramKind::Kubeconfig,
                Some(kubeconfig),
            );
        }
    }
    // A SQLite file behind a tunnel is opened by `sqlite3` on the last hop, named or not.
    let remote_sqlite = connection.engine == Engine::Sqlite && connection.tunnel.is_some();
    if connection.sqlite3.is_some() || remote_sqlite {
        push(
            out,
            file,
            "sqlite3",
            ProgramKind::RemoteSqlite3,
            connection.sqlite3.as_deref(),
        );
    }
    if let Some(host) = connection.host.as_deref()
        && localdb_instance(connection.engine, Some(host)).is_some()
    {
        push(out, file, "host", ProgramKind::LocalDb, Some(host));
    }
    if connection.engine == Engine::H2 || connection.engine == Engine::Hsqldb {
        push(
            out,
            file,
            "engine",
            ProgramKind::Java,
            Some(connection.engine.as_str()),
        );
    }
    if connection.engine == Engine::External {
        push(
            out,
            file,
            "external_engine",
            ProgramKind::ExternalPlugin,
            Some(connection.external_engine.as_deref().unwrap_or_default()),
        );
    }
}

fn tunnel_programs(file: &str, tunnel: &TunnelFile, out: &mut Vec<RepositoryProgram>) {
    if let Some(before) = &tunnel.before {
        push(
            out,
            file,
            "before.program",
            ProgramKind::BeforeRoute,
            Some(&crate::before::before_line(before)),
        );
    }
    if let Some(proxy) = &tunnel.proxy
        && let Some(spec) = &proxy.password
    {
        secret_program(out, file, "proxy.password", spec);
    }
    if let Some(ssm) = &tunnel.ssm {
        push(
            out,
            file,
            "ssm.aws",
            ProgramKind::AwsCli,
            ssm.aws.as_deref(),
        );
    }
    if let Some(kubernetes) = &tunnel.kubernetes {
        push(
            out,
            file,
            "kubernetes.kubectl",
            ProgramKind::Kubectl,
            kubernetes.kubectl.as_deref(),
        );
        if let Some(kubeconfig) = &kubernetes.kubeconfig {
            push(
                out,
                file,
                "kubernetes.kubeconfig",
                ProgramKind::Kubeconfig,
                Some(kubeconfig),
            );
        }
    }
    for (i, hop) in tunnel.hops.iter().enumerate() {
        hop_programs(file, i, hop, out);
    }
}

fn hop_programs(file: &str, i: usize, hop: &HopConfig, out: &mut Vec<RepositoryProgram>) {
    if let Some(command) = &hop.command {
        push(
            out,
            file,
            format!("hops.{i}.command"),
            ProgramKind::HopCommand,
            Some(command),
        );
    }
    if let Some(spec) = &hop.password {
        secret_program(out, file, &format!("hops.{i}.password"), spec);
    }
}
