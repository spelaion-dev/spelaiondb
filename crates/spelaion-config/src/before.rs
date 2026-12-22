//! The `[before]` table of a network profile (ADR-076): one program run before the profile's
//! route opens. Here is what a file may say and what it means on this computer; the program is
//! started only by `spelaion-core`'s `before.rs`.
//!
//! It is a program and its arguments, never a line of shell. Only `${user.…}` variables are
//! expanded, each inside its own argument, and a repository profile's program is never a file
//! of the repository: trust pins the profile, not that file's content.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::load::{is_hidden_char, shown_text};
use crate::model::BeforeConfig;
use crate::vars::{expand, resolve_path};

/// A profile's program with its variables substituted, not yet looked for on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResolvedBefore {
    /// The network profile it belongs to.
    pub profile: String,
    /// The folder whose profile it is (its root); `None` for a personal one. The program may
    /// not be inside it: checked again when it is started, once it is found.
    pub folder: Option<PathBuf>,
    /// The program as the file writes it, for messages: no variable is expanded in it.
    pub written: String,
    pub program: BeforeProgram,
    pub args: Vec<String>,
    pub timeout: Duration,
}

/// Where a `[before]` program is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum BeforeProgram {
    /// A name, looked for in the folders of the `PATH`.
    OnPath(String),
    /// An absolute path (`~/` already expanded).
    File(PathBuf),
}

/// How a program is written, the same on every system: a team's file is read on all of them.
#[derive(Debug, PartialEq, Eq)]
enum Written {
    Name,
    /// Absolute on some system, or under the home folder.
    Rooted,
    /// Relative to a folder: refused, whichever folder it would be.
    Relative,
}

fn how_written(program: &str) -> Written {
    let bytes = program.as_bytes();
    let separator = |b: Option<&u8>| matches!(b, Some(b'/' | b'\\'));
    let home = bytes.first() == Some(&b'~') && separator(bytes.get(1));
    let drive = bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1) == Some(&b':')
        && separator(bytes.get(2));
    if home || drive || separator(bytes.first()) {
        Written::Rooted
    } else if program.contains(['/', '\\', ':']) || matches!(program, "." | "..") {
        Written::Relative
    } else {
        Written::Name
    }
}

const RELATIVE: &str = "before.program must be a program's name (found on the PATH), an absolute path or one under your home folder (~/…), not a path relative to a folder";

/// The load rules of `[before]`.
pub(crate) fn check_before(before: &BeforeConfig) -> Result<(), String> {
    let program = &before.program;
    if program.trim().is_empty() {
        return Err("before.program cannot be empty".into());
    }
    if program.trim() != program {
        return Err("before.program cannot start or end with spaces".into());
    }
    if before.args.len() > BeforeConfig::MAX_ARGS {
        return Err(format!(
            "before.args has at most {} arguments",
            BeforeConfig::MAX_ARGS
        ));
    }
    for (what, text) in std::iter::once(("before.program", program))
        .chain(before.args.iter().map(|arg| ("before.args", arg)))
    {
        if text.chars().count() > BeforeConfig::MAX_TEXT {
            return Err(format!(
                "each text of {what} is at most {} characters",
                BeforeConfig::MAX_TEXT
            ));
        }
        // The review of a repository shows them: nothing in them may hide the rest.
        if text.chars().any(is_hidden_char) {
            return Err(format!(
                "{what} cannot hold line breaks or hidden characters"
            ));
        }
        if let Some(other) = other_variable(text) {
            return Err(format!(
                "{what} only takes ${{user.…}} variables, not ${{{}}}",
                shown_text(other, 100)
            ));
        }
    }
    // One that starts with a variable is judged once it is expanded.
    if !program.starts_with("${") && how_written(program) == Written::Relative {
        return Err(RELATIVE.into());
    }
    if before
        .timeout
        .is_some_and(|s| s == 0 || s > BeforeConfig::MAX_TIMEOUT)
    {
        return Err(format!(
            "before.timeout is in seconds, from 1 to {}",
            BeforeConfig::MAX_TIMEOUT
        ));
    }
    Ok(())
}

/// The first `${…}` of a text that is not a `${user.…}`. An unclosed one is reported when it
/// is expanded.
fn other_variable(text: &str) -> Option<&str> {
    let mut rest = text;
    while let Some(pos) = rest.find('$') {
        rest = &rest[pos..];
        if let Some(after) = rest.strip_prefix("$$") {
            rest = after;
        } else if let Some(after) = rest.strip_prefix("${") {
            let end = after.find('}')?;
            if !after[..end].starts_with("user.") {
                return Some(&after[..end]);
            }
            rest = &after[end + 1..];
        } else {
            rest = &rest[1..];
        }
    }
    None
}

/// What a profile's `[before]` runs on this computer. `folder` is the repository whose profile
/// it is.
pub(crate) fn resolve_before(
    before: &BeforeConfig,
    profile: &str,
    folder: Option<&Path>,
    vars: &BTreeMap<String, String>,
) -> Result<ResolvedBefore, String> {
    let text = |value: &str| expand(value, vars, &|_| None);
    let program = text(&before.program)?;
    if program.trim().is_empty() {
        return Err("before.program is empty once its variables are replaced".into());
    }
    let program = match how_written(&program) {
        Written::Relative => return Err(RELATIVE.into()),
        Written::Name => BeforeProgram::OnPath(program),
        Written::Rooted => {
            // Only `~/` is resolved here; one that is still relative is another system's.
            let path = resolve_path(&program, Path::new(""));
            if !path.is_absolute() {
                return Err(format!(
                    "before.program {:?} is not a path on this system",
                    before.program
                ));
            }
            if folder.is_some_and(|root| is_inside(&path, root)) {
                return Err(INSIDE_REPOSITORY.into());
            }
            BeforeProgram::File(path)
        }
    };
    Ok(ResolvedBefore {
        profile: profile.to_string(),
        folder: folder.map(Path::to_path_buf),
        written: before.program.clone(),
        program,
        args: before
            .args
            .iter()
            .map(|arg| text(arg))
            .collect::<Result<_, _>>()?,
        timeout: Duration::from_secs(
            before
                .timeout
                .unwrap_or(BeforeConfig::DEFAULT_TIMEOUT)
                .into(),
        ),
    })
}

/// Why a repository profile's program is refused, wherever it is found to be so.
pub const INSIDE_REPOSITORY: &str = "before.program is inside the repository, where a pull could change what runs without a review: use a program installed on each computer (a name on the PATH, an absolute path or ~/…)";

/// Whether `path` is inside `root`: as written, and by where both really are when they exist
/// (another spelling of the same place, a link).
pub fn is_inside(path: &Path, root: &Path) -> bool {
    let canonical = |p: &Path| std::fs::canonicalize(p).ok();
    path.starts_with(root)
        || matches!(
            (canonical(path), canonical(root)),
            (Some(path), Some(root)) if path.starts_with(&root)
        )
}

/// A `[before]` on one line, to be shown and searched: the program and each argument, quoted
/// where its limits would not be seen.
pub(crate) fn before_line(before: &BeforeConfig) -> String {
    std::iter::once(&before.program)
        .chain(&before.args)
        .map(|text| {
            if text.is_empty() || text.contains([' ', '"', '\'']) {
                format!("\"{}\"", text.replace('"', "\\\""))
            } else {
                text.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether the program is a path that `spelaiondb check` can tell is a file of the repository.
pub(crate) fn written_as_path(before: &BeforeConfig) -> bool {
    how_written(&before.program) == Written::Rooted
}

/// The shell or interpreter a program is, if it is one: what it runs is in its arguments.
pub(crate) fn interpreter(program: &str) -> Option<&str> {
    const KNOWN: &[&str] = &[
        "sh",
        "bash",
        "dash",
        "zsh",
        "fish",
        "ksh",
        "csh",
        "tcsh",
        "busybox",
        "env",
        "cmd",
        "powershell",
        "pwsh",
        "wscript",
        "cscript",
        "osascript",
        "node",
        "deno",
        "bun",
        "perl",
        "ruby",
        "php",
        "lua",
        "java",
    ];
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let lower = name.to_ascii_lowercase();
    let stem = [".exe", ".com", ".cmd", ".bat"]
        .iter()
        .find_map(|ext| lower.strip_suffix(ext))
        .unwrap_or(&lower);
    // `python3.12`, `py`.
    (KNOWN.contains(&stem) || stem.starts_with("python") || stem == "py").then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn before(program: &str, args: &[&str]) -> BeforeConfig {
        BeforeConfig {
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            timeout: None,
        }
    }

    #[test]
    fn a_program_is_a_name_an_absolute_path_or_one_under_home() {
        for good in [
            "tailscale",
            "wg-quick",
            "/usr/bin/tailscale",
            r"C:\Program Files\Tailscale\tailscale.exe",
            "C:/tools/vpn.exe",
            "~/bin/vpn",
            "${user.vpn}",
        ] {
            assert_eq!(check_before(&before(good, &[])), Ok(()), "{good}");
        }
        for bad in [
            "",
            " tailscale",
            "./vpn.sh",
            "scripts/vpn.sh",
            r"scripts\vpn.bat",
            "../vpn",
            "..",
            "C:vpn.exe",
            "scripts/${user.vpn}",
            "vpn\nother",
            "vpn\u{202E}",
        ] {
            assert!(check_before(&before(bad, &[])).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_user_variables_and_plain_arguments_are_taken() {
        assert_eq!(
            check_before(&before("vpn", &["--as=${user.name}", "$${env:X}", ""])),
            Ok(())
        );
        for bad in ["${env:HOME}", "a${host}", "one\ntwo", "\u{200B}"] {
            assert!(check_before(&before("vpn", &[bad])).is_err(), "{bad:?}");
        }
        let many = BeforeConfig {
            args: vec!["x".into(); BeforeConfig::MAX_ARGS + 1],
            ..before("vpn", &[])
        };
        assert!(check_before(&many).is_err());
        for (seconds, good) in [(0, false), (1, true), (600, true), (601, false)] {
            let timed = BeforeConfig {
                timeout: Some(seconds),
                ..before("vpn", &[])
            };
            assert_eq!(check_before(&timed).is_ok(), good, "{seconds}");
        }
    }

    /// A value never becomes two arguments, and a variable cannot bring back what the load
    /// rules refuse.
    #[test]
    fn variables_are_expanded_inside_their_own_argument() {
        let vars = BTreeMap::from([
            ("who".to_string(), "ana --admin; rm".to_string()),
            ("relative".to_string(), "scripts/vpn.sh".to_string()),
            ("empty".to_string(), " ".to_string()),
        ]);
        let resolved = resolve_before(
            &before("vpn", &["up", "--as=${user.who}"]),
            "p",
            None,
            &vars,
        )
        .unwrap();
        assert_eq!(resolved.program, BeforeProgram::OnPath("vpn".into()));
        assert_eq!(resolved.args, ["up", "--as=ana --admin; rm"]);
        assert_eq!(resolved.timeout, Duration::from_secs(30));
        for program in ["${user.relative}", "${user.empty}", "${user.missing}"] {
            assert!(
                resolve_before(&before(program, &[]), "p", None, &vars).is_err(),
                "{program}"
            );
        }
    }

    #[test]
    fn interpreters_are_known_by_name_whatever_their_folder() {
        for program in [
            "sh",
            "/bin/bash",
            r"C:\Windows\System32\CMD.EXE",
            "python3.12",
        ] {
            assert!(interpreter(program).is_some(), "{program}");
        }
        for program in ["tailscale", "ssh", "shfmt", "aws"] {
            assert!(interpreter(program).is_none(), "{program}");
        }
    }
}
