use std::fmt;
use std::path::{Path, PathBuf};

/// A problem in a configuration file, with its position so the editor can show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub file: PathBuf,
    /// Line and column (1-based), if known.
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub message: String,
    pub kind: ProblemKind,
}

/// Whether a problem changes what the configuration says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemKind {
    /// Something did not load or was dropped (a file, a value): what connections resolve to
    /// may not be what the user wrote. Whatever must fail closed does (the MCP server exposes
    /// nothing).
    Error,
    /// Only informs: what the app uses loaded as written, and nothing was dropped or replaced
    /// (the old `.spelunk/` folder, for example).
    Notice,
}

impl ConfigError {
    pub fn new(file: &Path, message: impl Into<String>) -> Self {
        Self {
            file: file.to_path_buf(),
            line: None,
            column: None,
            message: message.into(),
            kind: ProblemKind::Error,
        }
    }

    /// A problem that only informs ([`ProblemKind::Notice`]): use it only when every file
    /// still loaded as written.
    pub fn notice(file: &Path, message: impl Into<String>) -> Self {
        Self {
            kind: ProblemKind::Notice,
            ..Self::new(file, message)
        }
    }

    /// Whether whatever must fail closed on a broken configuration must do so for this.
    pub fn blocks(&self) -> bool {
        match self.kind {
            ProblemKind::Error => true,
            ProblemKind::Notice => false,
        }
    }

    /// Error with the position of a byte range within the file contents.
    pub fn at(file: &Path, content: &str, offset: usize, message: impl Into<String>) -> Self {
        let before = &content[..offset.min(content.len())];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        Self {
            file: file.to_path_buf(),
            line: Some(line),
            column: Some(column),
            message: message.into(),
            kind: ProblemKind::Error,
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A draft that names no file yet has nothing to put before its message.
        if self.file.as_os_str().is_empty() {
            return f.write_str(&self.message);
        }
        write!(f, "{}", self.file.display())?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
            if let Some(column) = self.column {
                write!(f, ":{column}")?;
            }
        }
        write!(f, ": {}", self.message)
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretProviderKind {
    Keychain,
    Environment,
    OnePassword,
    Command,
}

impl fmt::Display for SecretProviderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Keychain => "keychain",
            Self::Environment => "environment",
            Self::OnePassword => "1Password",
            Self::Command => "command",
        })
    }
}

/// Why a connection could not be resolved for connecting.
#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    /// The connection comes from a repository the user has not trusted yet.
    #[error("you must trust the repository {} before its secrets or commands can be used", root.display())]
    Untrusted { root: PathBuf },

    /// A repository connection or tunnel is new or changed since the user trusted the
    /// repository (ADR-022): nothing was resolved.
    #[error("{change}. Review the change in SpelaionDB or with `spelaiondb trust` before using it")]
    Changed {
        root: PathBuf,
        change: crate::trust::ItemChange,
    },

    /// The connection (or its tunnel) uses `${user.…}` variables the user has not defined:
    /// all of them, so they can be asked for at once (ADR-022). Nothing was resolved.
    #[error(
        "this connection needs {}: add {} to the [vars] section of your user.toml, or open SpelaionDB to fill {} in",
        names.iter().map(|n| format!("${{user.{n}}}")).collect::<Vec<_>>().join(", "),
        if names.len() == 1 { "it" } else { "them" },
        if names.len() == 1 { "it" } else { "them" }
    )]
    MissingVariables { names: Vec<String> },

    #[error("{0}")]
    Config(#[from] ConfigError),

    #[error("secret {reference}: {message}")]
    Secret { reference: String, message: String },

    /// Resolution failed at a provider boundary. Never retains the reference, command, or
    /// helper diagnostic, because this error may be returned to an MCP client and audited.
    #[error("the configured {provider} secret provider failed")]
    SecretProvider { provider: SecretProviderKind },

    /// A secret's command did not finish within its time limit
    /// ([`crate::SECRET_COMMAND_LIMIT`]); `stopped` as in [`crate::CommandError::TimedOut`]. Like
    /// [`ResolveError::SecretProvider`], it keeps nothing of the reference or what the command
    /// printed.
    #[error(
        "the configured {provider} secret provider did not finish within {} seconds{}",
        limit.as_secs(),
        crate::stop_said(*stopped)
    )]
    SecretProviderTimedOut {
        provider: SecretProviderKind,
        limit: std::time::Duration,
        stopped: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_failure_presentation_contains_only_the_provider_kind() {
        let error = ResolveError::SecretProvider {
            provider: SecretProviderKind::Command,
        };
        let public = error.to_string();
        assert_eq!(public, "the configured command secret provider failed");
        assert!(!public.contains("cmd:"));
        assert!(!public.contains("stderr"));
    }
}
