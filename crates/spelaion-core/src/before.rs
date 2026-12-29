//! The program a network profile runs before its route opens (`[before]`, ADR-076): the only
//! place that starts it. It is a program and its arguments, never a line of shell; it is waited
//! for with a time limit, and at the limit or when the opening is dropped (the user cancels) it
//! is stopped with everything it started.
//!
//! What it wrote is for the person who connects: [`BeforeError`]'s text never has it, so what
//! goes to the app's log, a task's history, the audit log or an agent cannot either. Whoever
//! shows an error to that person asks for it with [`crate::OpenError::shown`].

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use spelaion_config::{BeforeProgram, INSIDE_REPOSITORY, ResolvedBefore, is_inside};
use spelaion_ssh::{Console, OnDrop, ProcessTree};
use tokio::process::Command;

use crate::Redactor;

/// The most kept of each of the program's outputs: their ends, which say what went wrong.
pub const BEFORE_OUTPUT_MAX: usize = 16 * 1024;

/// How long the end of the outputs is waited for once the program has exited: something it
/// left running (a VPN's own process) may hold them open for as long as it lives.
const OUTPUT_GRACE: Duration = Duration::from_millis(500);

/// Why a network profile's program did not let its route open. The texts name the program as
/// the profile writes it, and never have what it printed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BeforeError {
    #[error(
        "the network profile {profile:?} runs {program:?} before connecting, and it was not found"
    )]
    Missing { profile: String, program: String },

    #[error("the network profile {profile:?}: {INSIDE_REPOSITORY}")]
    InsideRepository { profile: String },

    #[error("the network profile {profile:?} could not start {program:?}: {message}")]
    Start {
        profile: String,
        program: String,
        message: String,
    },

    /// It exited with something other than 0; no code when it was stopped from outside.
    #[error("{program:?}, which the network profile {profile:?} runs before connecting, failed{}", exit(*code))]
    Exited {
        profile: String,
        program: String,
        code: Option<i32>,
        output: BeforeOutput,
    },

    #[error("{program:?}, which the network profile {profile:?} runs before connecting, did not finish in {} s{}", after.as_secs(), spelaion_config::stop_said(*stopped))]
    TimedOut {
        profile: String,
        program: String,
        after: Duration,
        /// With every process it started; not one that runs as another user (`sudo`).
        stopped: bool,
        output: BeforeOutput,
    },
}

fn exit(code: Option<i32>) -> String {
    match code {
        Some(code) => format!(" with exit code {code}"),
        None => " (it was stopped before it finished)".into(),
    }
}

impl BeforeError {
    /// What the program wrote, if it ran and wrote something.
    pub fn output(&self) -> Option<&BeforeOutput> {
        match self {
            BeforeError::Exited { output, .. } | BeforeError::TimedOut { output, .. } => {
                Some(output).filter(|o| !o.is_empty())
            }
            BeforeError::Missing { .. }
            | BeforeError::InsideRepository { .. }
            | BeforeError::Start { .. } => None,
        }
    }

    /// The error and, under it, what the program wrote: only for the person who connects.
    pub fn shown(&self) -> String {
        match self.output() {
            Some(output) => format!("{self}\n{}", output.text()),
            None => self.to_string(),
        }
    }
}

/// What the program wrote, bounded and already redacted. Its `Debug` does not show it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct BeforeOutput {
    stdout: String,
    stderr: String,
}

impl BeforeOutput {
    pub fn is_empty(&self) -> bool {
        self.stdout.is_empty() && self.stderr.is_empty()
    }

    /// Its error output and then its standard output.
    pub fn text(&self) -> String {
        [self.stderr.as_str(), self.stdout.as_str()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

impl std::fmt::Debug for BeforeOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "BeforeOutput({} characters)",
            self.stdout.chars().count() + self.stderr.chars().count()
        )
    }
}

/// The programs running now for a pool's routes, so the app's exit stops them: on Unix nothing
/// else would.
#[derive(Default)]
pub(crate) struct BeforeRuns {
    running: Mutex<Vec<(u64, ProcessTree)>>,
}

impl BeforeRuns {
    fn add(&self, tree: &ProcessTree) -> u64 {
        let mut running = self.running.lock().expect("lock poisoned");
        let id = running.last().map_or(0, |(id, _)| id + 1);
        running.push((id, tree.clone()));
        id
    }

    fn remove(&self, id: u64) {
        self.running
            .lock()
            .expect("lock poisoned")
            .retain(|(other, _)| *other != id);
    }

    pub(crate) async fn stop_all(&self) {
        let running: Vec<ProcessTree> = {
            let mut running = self.running.lock().expect("lock poisoned");
            running.drain(..).map(|(_, tree)| tree).collect()
        };
        for tree in &running {
            tree.kill();
        }
        // At once: each one that cannot be ended would add its own wait (SDB-825).
        let gone = running
            .iter()
            .map(|tree| tree.wait_gone(ProcessTree::STOP_WAIT));
        futures_util::future::join_all(gone).await;
    }
}

/// A program being waited for: dropped before it has exited, it is stopped with what it
/// started. Once it exits on its own, what it left running (a VPN's process) stays.
struct Waiting<'a> {
    tree: ProcessTree,
    runs: &'a BeforeRuns,
    id: u64,
    exited: bool,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.runs.remove(self.id);
        if !self.exited {
            self.tree.kill();
        }
    }
}

/// Runs a profile's program and waits for it. `Ok` has what it wrote, for a test's step.
pub(crate) async fn run_before(
    before: &ResolvedBefore,
    redactor: &Redactor,
    runs: &BeforeRuns,
) -> Result<BeforeOutput, BeforeError> {
    let profile = || before.profile.clone();
    let program = || before.written.clone();
    let start = |e: std::io::Error| BeforeError::Start {
        profile: profile(),
        program: program(),
        message: e.to_string(),
    };
    let found = find(&before.program, &path_folders()).ok_or_else(|| BeforeError::Missing {
        profile: profile(),
        program: program(),
    })?;
    // Again, now that it is found: a folder of the `PATH`, or a link, may lead there.
    if before
        .folder
        .as_deref()
        .is_some_and(|root| is_inside(&found, root))
    {
        return Err(BeforeError::InsideRepository { profile: profile() });
    }
    let mut command = Command::new(&found);
    command
        .args(&before.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Not the folder the app was started from, which may be a repository.
    if let Some(home) = spelaion_config::home_dir() {
        command.current_dir(home);
    }
    let (mut child, tree) =
        ProcessTree::spawn_with(&mut command, Console::Hidden, OnDrop::Leave).map_err(start)?;
    let mut waiting = Waiting {
        id: runs.add(&tree),
        tree,
        runs,
        exited: false,
    };
    let stdout = child.stdout.take().and_then(|out| {
        #[cfg(windows)]
        let out = out.into_owned_handle();
        #[cfg(unix)]
        let out = out.into_owned_fd();
        out.ok().map(|out| Tail::read(File::from(out)))
    });
    let stderr = child.stderr.take().and_then(|err| {
        #[cfg(windows)]
        let err = err.into_owned_handle();
        #[cfg(unix)]
        let err = err.into_owned_fd();
        err.ok().map(|err| Tail::read(File::from(err)))
    });

    let ended = tokio::time::timeout(before.timeout, waiting.tree.wait(&mut child)).await;
    let ended = match ended {
        Ok(Ok(status)) => {
            waiting.exited = true;
            Ok(status)
        }
        Ok(Err(e)) => return Err(start(e)),
        Err(_) => {
            let stopped = waiting.tree.stop(&mut child).await;
            Err(stopped)
        }
    };
    let grace = tokio::time::Instant::now() + OUTPUT_GRACE;
    let output = BeforeOutput {
        stdout: finish(stdout, grace, redactor).await,
        stderr: finish(stderr, grace, redactor).await,
    };
    match ended {
        // One stopped by the app's exit did not do its work, whatever its code says.
        Ok(status) if status.success() && !waiting.tree.killed() => Ok(output),
        Ok(status) => Err(BeforeError::Exited {
            profile: profile(),
            program: program(),
            code: status.code().filter(|_| !waiting.tree.killed()),
            output,
        }),
        Err(stopped) => Err(BeforeError::TimedOut {
            profile: profile(),
            program: program(),
            after: before.timeout,
            stopped,
            output,
        }),
    }
}

async fn finish(tail: Option<Tail>, grace: tokio::time::Instant, redactor: &Redactor) -> String {
    match tail {
        Some(tail) => redactor.redact(&tail.text(grace).await),
        None => String::new(),
    }
}

/// The end of one of the program's outputs, read apart: it goes on being read (and dropped)
/// while something the program left running writes there, so that is never blocked by it.
///
/// On a thread of its own, not a task: tokio reads a pipe on Windows in its blocking pool,
/// which a runtime waits for when it ends, so the MCP server and the CLI would not exit while
/// that lasted.
struct Tail {
    kept: Arc<Mutex<Kept>>,
    /// Closed when the output ends.
    reading: tokio::sync::oneshot::Receiver<()>,
}

#[derive(Default)]
struct Kept {
    bytes: Vec<u8>,
    cut: bool,
}

impl Kept {
    fn push(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
        if self.bytes.len() > BEFORE_OUTPUT_MAX {
            self.bytes.drain(..self.bytes.len() - BEFORE_OUTPUT_MAX);
            self.cut = true;
        }
    }

    /// As text. Where the start was cut, from the next whole line: a secret cut in two would
    /// not be recognised by the redactor.
    fn text(&self) -> String {
        let bytes = if self.cut {
            match self.bytes.iter().position(|b| *b == b'\n') {
                Some(end) => &self.bytes[end + 1..],
                None => &[],
            }
        } else {
            &self.bytes[..]
        };
        let text = plain(&String::from_utf8_lossy(bytes));
        match (self.cut, text.is_empty()) {
            (false, _) => text,
            (true, true) => "…".into(),
            (true, false) => format!("…\n{text}"),
        }
    }
}

impl Tail {
    fn read(mut output: File) -> Self {
        let kept = Arc::new(Mutex::new(Kept::default()));
        let into = kept.clone();
        let (ended, reading) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            loop {
                match output.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => into.lock().expect("lock poisoned").push(&buffer[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            drop(ended);
        });
        Self { kept, reading }
    }

    async fn text(mut self, grace: tokio::time::Instant) -> String {
        let _ = tokio::time::timeout_at(grace, &mut self.reading).await;
        self.kept.lock().expect("lock poisoned").text()
    }
}

/// What a program wrote, as plain text: without a terminal's colours and other sequences, nor
/// any other hidden character but line breaks and tabs.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1B}' {
            if chars.next_if_eq(&'[').is_some() {
                // A control sequence ends in a letter or one of a few signs.
                for c in chars.by_ref() {
                    if ('\u{40}'..='\u{7E}').contains(&c) {
                        break;
                    }
                }
            }
        } else if matches!(c, '\n' | '\t') || !spelaion_config::is_hidden_char(c) {
            out.push(c);
        }
    }
    out.trim_end().to_string()
}

fn path_folders() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default()
}

/// Where a program is: a path as given, or a name in the first of `folders` that has it. Never
/// the current directory: a folder of the `PATH` that is not absolute is left out.
fn find(program: &BeforeProgram, folders: &[PathBuf]) -> Option<PathBuf> {
    match program {
        BeforeProgram::File(path) => with_extension(path),
        BeforeProgram::OnPath(name) => folders
            .iter()
            .filter(|folder| folder.is_absolute())
            .find_map(|folder| with_extension(&folder.join(name))),
    }
}

/// `path` if it can be started; on Windows, also with one of the extensions of programs.
fn with_extension(path: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        const EXTENSIONS: [&str; 4] = ["exe", "com", "cmd", "bat"];
        let named = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXTENSIONS.iter().any(|known| e.eq_ignore_ascii_case(known)));
        // The Store's programs (`python`, `winget`) are links that only starting them follows.
        let there = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| !m.is_dir());
        if named && there(path) {
            return Some(path.to_path_buf());
        }
        EXTENSIONS.iter().find_map(|extension| {
            let mut full = path.as_os_str().to_os_string();
            full.push(".");
            full.push(extension);
            let full = PathBuf::from(full);
            there(&full).then_some(full)
        })
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .then(|| path.to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_end_of_an_output_is_kept_from_a_whole_line() {
        let mut kept = Kept::default();
        kept.push(b"short");
        assert_eq!(kept.text(), "short");
        let mut kept = Kept::default();
        kept.push(b"password=hunt");
        kept.push(&vec![b'x'; BEFORE_OUTPUT_MAX]);
        // One line longer than what is kept: none of it, since it may hold half a secret.
        assert_eq!(kept.text(), "…");
        kept.push(b"\nthe end\n");
        assert_eq!(kept.text(), "…\nthe end");
        assert!(kept.bytes.len() <= BEFORE_OUTPUT_MAX);
    }

    #[test]
    fn an_output_is_shown_as_plain_text() {
        assert_eq!(
            plain("\u{1B}[31mred\u{1B}[0m\r\n\tnext\u{202E}\u{0}\n\n"),
            "red\n\tnext"
        );
    }

    #[test]
    fn the_output_is_in_no_text_but_the_one_asked_for() {
        let error = BeforeError::Exited {
            profile: "vpn".into(),
            program: "tailscale".into(),
            code: Some(3),
            output: BeforeOutput {
                stdout: "to stdout".into(),
                stderr: "to stderr".into(),
            },
        };
        for text in [error.to_string(), format!("{error:?}")] {
            assert!(!text.contains("to std"), "{text}");
            assert!(text.contains("tailscale") && text.contains('3'), "{text}");
        }
        assert!(error.shown().ends_with("\nto stderr\nto stdout"));
    }

    /// Never from the current directory: neither a relative folder of the `PATH` nor an empty
    /// one is looked at.
    #[test]
    fn a_name_is_only_looked_for_in_absolute_folders() {
        let dir = std::env::temp_dir().join(format!("spelaion-before-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(if cfg!(windows) { "vpn.exe" } else { "vpn" });
        std::fs::write(&file, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let name = BeforeProgram::OnPath("vpn".into());
        let absolute = [PathBuf::new(), dir.clone()];
        assert_eq!(find(&name, &absolute), Some(file.clone()));
        assert_eq!(find(&BeforeProgram::File(dir.join("vpn")), &[]), Some(file));
        for folders in [vec![], vec![PathBuf::new()], vec![PathBuf::from(".")]] {
            assert_eq!(find(&name, &folders), None);
        }
        // A folder of that name is not a program.
        std::fs::create_dir(dir.join("folder")).unwrap();
        assert_eq!(find(&BeforeProgram::File(dir.join("folder")), &[]), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
