//! Secret references: the configuration stores where the secret is, never its value.

use std::fmt;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::str::FromStr;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use spelaion_driver_api::Secret;

/// How long a secret's command may run (`cmd:`, which the cloud token presets are, and `op read`
/// for `op://`) before it and every process it started are stopped. The connection's
/// `connect_timeout` only covers the database's answer, so without this a command that waits
/// for input, a browser sign-in or a network that does not answer would hang the connect, and an
/// agent's MCP call with it. 30 seconds, as `kubectl`'s start has: a cloud CLI that refreshes its
/// token (`aws`, `az`, `gcloud`) or a 1Password approval takes a few seconds, well within it.
pub const SECRET_COMMAND_LIMIT: Duration = Duration::from_secs(30);

/// Once a command that ran out of time is killed, how long its processes are waited for.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// How often a running command is looked at.
const POLL: Duration = Duration::from_millis(10);

/// Why a secret's command gave no secret. Never holds its standard output, which is the secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    /// It could not start, it failed (its exit code and standard error) or it printed something
    /// that is not text.
    Failed(String),
    /// It did not finish within `limit`: it was stopped, with every process it started.
    TimedOut { limit: Duration },
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::Failed(message) => f.write_str(message),
            CommandError::TimedOut { limit } => write!(
                f,
                "did not finish within {} seconds and was stopped",
                limit.as_secs()
            ),
        }
    }
}

impl From<String> for CommandError {
    fn from(message: String) -> Self {
        CommandError::Failed(message)
    }
}

/// Service under which secrets are stored in the system keychain.
/// The brand's: a tunnel password saved once serves every product of the family (ADR-023).
pub const KEYCHAIN_SERVICE: &str = "Spelaion";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretRef {
    /// System keychain (Credential Manager, Keychain, Secret Service). Without a name, the
    /// entry is derived from the connection identifier.
    Keychain(Option<String>),
    /// Environment variable.
    Env(String),
    /// 1Password, through its CLI: `op read op://…`.
    OnePassword(String),
    /// Standard output of a shell command.
    Command(String),
    /// Ask the user when connecting.
    Prompt,
}

impl FromStr for SecretRef {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        Ok(match s {
            "keychain" => SecretRef::Keychain(None),
            "prompt" => SecretRef::Prompt,
            _ if s.starts_with("op://") => SecretRef::OnePassword(s.to_string()),
            _ => match s.split_once(':') {
                Some(("keychain", name)) if !name.is_empty() => {
                    SecretRef::Keychain(Some(name.to_string()))
                }
                Some(("env", var)) if !var.is_empty() => SecretRef::Env(var.to_string()),
                Some(("cmd", command)) if !command.trim().is_empty() => {
                    SecretRef::Command(command.trim().to_string())
                }
                Some(("vault", _)) => {
                    return Err("Vault is not supported yet; use env:, op:// or cmd:".into());
                }
                _ => {
                    return Err(format!(
                        "unknown reference {s:?}: use keychain, keychain:<name>, env:<VAR>, op://…, cmd:<command> or prompt"
                    ));
                }
            },
        })
    }
}

impl fmt::Display for SecretRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecretRef::Keychain(None) => f.write_str("keychain"),
            SecretRef::Keychain(Some(name)) => write!(f, "keychain:{name}"),
            SecretRef::Env(var) => write!(f, "env:{var}"),
            SecretRef::OnePassword(uri) => f.write_str(uri),
            SecretRef::Command(cmd) => write!(f, "cmd:{cmd}"),
            SecretRef::Prompt => f.write_str("prompt"),
        }
    }
}

/// Access to the outside world to resolve secrets. In production it is [`SystemBackend`];
/// in tests, an in-memory one.
pub trait SecretBackend: Send + Sync {
    /// `Ok(None)` if the entry does not exist.
    fn keychain_get(&self, account: &str) -> Result<Option<String>, String>;
    /// Writes an entry. Callers go through [`store`], which also reads it back.
    fn keychain_set(&self, account: &str, secret: &str) -> Result<(), String>;
    /// Deletes an entry; does not fail if it does not exist.
    fn keychain_delete(&self, account: &str) -> Result<(), String>;
    fn env(&self, name: &str) -> Option<String>;
    /// Runs a program and returns its standard output, within the backend's time limit
    /// ([`SECRET_COMMAND_LIMIT`] for the system's).
    fn run(&self, program: &str, args: &[&str]) -> Result<String, CommandError>;
    /// Runs a shell command (`sh -c` or `cmd /C`) and returns its standard output, within the
    /// backend's time limit ([`SECRET_COMMAND_LIMIT`] for the system's).
    fn run_shell(&self, command: &str) -> Result<String, CommandError>;
    /// Whether there is a system keychain at all. Without one (Linux with no Secret Service
    /// running) a keychain password is asked when connecting instead of read, and nothing
    /// can be remembered. A keychain that exists but fails (locked, refused) is still an
    /// error: only its absence is.
    fn keychain_available(&self) -> bool {
        true
    }
    /// Reads an entry another application wrote in the system keychain (`service` and
    /// `account` as that application named them), to import its connections. Only for an
    /// import the user asked for, with passwords; `Ok(None)` when there is no such entry or
    /// no way to read it here. The default reads nothing.
    fn other_app_keychain_get(
        &self,
        _service: &str,
        _account: &str,
    ) -> Result<Option<String>, String> {
        Ok(None)
    }
}

/// A secret another application stored as bytes: UTF-8, as the JetBrains IDEs write it, or
/// nothing. Trailing NULs are dropped.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
pub(crate) fn decode_other_app_secret(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    Some(text.trim_end_matches('\0').to_string())
}

/// Why the keychain cannot be used when there is none, for every message that mentions it.
pub const KEYCHAIN_UNAVAILABLE: &str = "no system keychain is available (on Linux a Secret Service such as GNOME Keyring, KWallet or KeePassXC must be running); until there is one, passwords are asked when connecting";

/// What a keychain that answered a write with success but does not hold the password
/// afterwards is told as: the write is reported as failed, never trusted.
pub const KEYCHAIN_NOT_KEPT: &str = "the system keychain accepted the password but does not have it, so nothing was saved: check the keychain (on Linux, that the Secret Service's default collection exists and is unlocked) and try again";

/// Stores a password in the keychain and reads it back. A store that answers `Ok` and keeps
/// nothing (or something else) is an error like any other keychain failure, so no caller can
/// tell the user a password was saved when it was not. Every write of a password goes
/// through here, never through [`SecretBackend::keychain_set`] directly. The value read back
/// is only compared in memory and dropped.
pub(crate) fn store(
    backend: &dyn SecretBackend,
    account: &str,
    secret: &str,
) -> Result<(), String> {
    backend.keychain_set(account, secret)?;
    let stored = backend
        .keychain_get(account)
        .map_err(|message| format!("{KEYCHAIN_NOT_KEPT} (reading it back failed: {message})"))?
        .map(Secret::new);
    match stored {
        Some(stored) if stored.expose() == secret => Ok(()),
        Some(_) | None => Err(KEYCHAIN_NOT_KEPT.to_string()),
    }
}

/// Whether the keychain holds an entry for `account`, without its value: for a form to say
/// whether a password is stored. No keychain, or one that fails, holds nothing it can use.
pub(crate) fn is_stored(backend: &dyn SecretBackend, account: &str) -> bool {
    backend.keychain_available() && matches!(backend.keychain_get(account), Ok(Some(_)))
}

/// Forgets a keychain entry. Without a keychain there is nothing it could reach, so that is
/// not an error: deleting or editing a connection or a tunnel must not fail because of it.
pub(crate) fn forget(backend: &dyn SecretBackend, account: &str) -> Result<(), String> {
    if !backend.keychain_available() {
        return Ok(());
    }
    backend.keychain_delete(account)
}

/// The passphrase remembered for the SSH key file at `key` (ADR-090), if there is a keychain
/// and it holds one. A keychain that fails to answer holds nothing usable: the person is asked.
pub fn remembered_key_passphrase(
    backend: &dyn SecretBackend,
    key: &std::path::Path,
) -> Option<Secret> {
    if !backend.keychain_available() {
        return None;
    }
    backend
        .keychain_get(&crate::accounts::key_passphrase_account(key))
        .ok()
        .flatten()
        .map(Secret::new)
}

/// Remembers the passphrase of the SSH key file at `key`, once it decrypted the key: written
/// through [`store`], so a keychain that keeps nothing is an error.
pub fn remember_key_passphrase(
    backend: &dyn SecretBackend,
    key: &std::path::Path,
    passphrase: &Secret,
) -> Result<(), String> {
    if !backend.keychain_available() {
        return Err(KEYCHAIN_UNAVAILABLE.to_string());
    }
    store(
        backend,
        &crate::accounts::key_passphrase_account(key),
        passphrase.expose(),
    )
}

/// Forgets the passphrase remembered for the SSH key file at `key`; nothing to forget is not an
/// error.
pub fn forget_key_passphrase(
    backend: &dyn SecretBackend,
    key: &std::path::Path,
) -> Result<(), String> {
    forget(backend, &crate::accounts::key_passphrase_account(key))
}

/// Whether a passphrase is remembered for the SSH key file at `key`, without reading it out:
/// for the SSH settings to offer to forget it.
pub fn key_passphrase_remembered(backend: &dyn SecretBackend, key: &std::path::Path) -> bool {
    is_stored(backend, &crate::accounts::key_passphrase_account(key))
}

/// The system's real keychain, environment and commands, which are stopped after
/// [`SECRET_COMMAND_LIMIT`].
pub struct SystemBackend;

/// Picks the platform's keychain store. Only a success is kept: a Secret Service started
/// after the app (or unlocked later) is found on the next use, without restarting.
fn ensure_store() -> Result<(), String> {
    static STORE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if STORE.get().is_some() {
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    let store = windows_native_keyring_store::Store::new();
    #[cfg(target_os = "macos")]
    let store = apple_native_keyring_store::keychain::Store::new();
    #[cfg(all(unix, not(target_os = "macos")))]
    let store = dbus_secret_service_keyring_store::Store::new();
    let store = store.map_err(|e| format!("{KEYCHAIN_UNAVAILABLE}: {e}"))?;
    // Two threads may both get here first: they set the same kind of store, harmlessly.
    keyring_core::set_default_store(store);
    let _ = STORE.set(());
    Ok(())
}

fn keychain_entry(account: &str) -> Result<keyring_core::Entry, String> {
    ensure_store()?;
    keyring_core::Entry::new(KEYCHAIN_SERVICE, account).map_err(|e| e.to_string())
}

/// An entry of a given service (the current one, or the one before ADR-023).
fn service_entry(service: &str, account: &str) -> Result<keyring_core::Entry, String> {
    // Picks the store first.
    keychain_entry(account)?;
    keyring_core::Entry::new(service, account).map_err(|e| e.to_string())
}

impl SecretBackend for SystemBackend {
    fn keychain_get(&self, account: &str) -> Result<Option<String>, String> {
        // An entry saved before the rename is found under the old service and copied.
        crate::migrate::keychain_get_or_migrate(
            account,
            KEYCHAIN_SERVICE,
            |service, account| match service_entry(service, account)?.get_password() {
                Ok(secret) => Ok(Some(secret)),
                Err(keyring_core::Error::NoEntry) => Ok(None),
                Err(e) => Err(e.to_string()),
            },
            |service, account, secret| {
                service_entry(service, account)?
                    .set_password(secret)
                    .map_err(|e| e.to_string())
            },
        )
    }

    fn keychain_set(&self, account: &str, secret: &str) -> Result<(), String> {
        keychain_entry(account)?
            .set_password(secret)
            .map_err(|e| e.to_string())
    }

    fn keychain_delete(&self, account: &str) -> Result<(), String> {
        match keychain_entry(account)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn keychain_available(&self) -> bool {
        ensure_store().is_ok()
    }

    fn other_app_keychain_get(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Option<String>, String> {
        // Only the macOS keychain: it finds a generic password by service and account, the
        // system asks the user before handing over another application's entry, and it is the
        // one place a JetBrains IDE puts passwords there. On Windows the IDEs keep them in their
        // own KeePass database, and Secret Service items of other applications carry their own
        // attributes, which this store does not search by: nothing is read there.
        #[cfg(target_os = "macos")]
        {
            ensure_store()?;
            match keyring_core::Entry::new(service, account)
                .map_err(|e| e.to_string())?
                .get_secret()
            {
                Ok(bytes) => Ok(decode_other_app_secret(&bytes)),
                Err(keyring_core::Error::NoEntry) => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (service, account);
            Ok(None)
        }
    }

    fn env(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<String, CommandError> {
        run_program(program, args, SECRET_COMMAND_LIMIT)
    }

    fn run_shell(&self, command: &str) -> Result<String, CommandError> {
        run_shell(command, SECRET_COMMAND_LIMIT)
    }
}

/// [`SystemBackend`] with the time limit for secrets' commands given by its caller (the MCP
/// server's options): always [`SECRET_COMMAND_LIMIT`] except in tests, which cannot wait for it.
#[derive(Debug, Clone, Copy)]
pub struct SystemBackendWithLimit {
    pub command_limit: Duration,
}

impl SecretBackend for SystemBackendWithLimit {
    fn keychain_get(&self, account: &str) -> Result<Option<String>, String> {
        SystemBackend.keychain_get(account)
    }

    fn keychain_set(&self, account: &str, secret: &str) -> Result<(), String> {
        SystemBackend.keychain_set(account, secret)
    }

    fn keychain_delete(&self, account: &str) -> Result<(), String> {
        SystemBackend.keychain_delete(account)
    }

    fn keychain_available(&self) -> bool {
        SystemBackend.keychain_available()
    }

    fn other_app_keychain_get(
        &self,
        service: &str,
        account: &str,
    ) -> Result<Option<String>, String> {
        SystemBackend.other_app_keychain_get(service, account)
    }

    fn env(&self, name: &str) -> Option<String> {
        SystemBackend.env(name)
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<String, CommandError> {
        run_program(program, args, self.command_limit)
    }

    fn run_shell(&self, command: &str) -> Result<String, CommandError> {
        run_shell(command, self.command_limit)
    }
}

fn run_program(program: &str, args: &[&str], limit: Duration) -> Result<String, CommandError> {
    let mut command = Command::new(program);
    command.args(args);
    capture(program, command, limit).0
}

fn run_shell(command: &str, limit: Duration) -> Result<String, CommandError> {
    let (program, process) = shell(command);
    capture(program, process, limit).0
}

/// `cmd /C` on Windows, `sh -c` elsewhere, and the name its errors give it.
fn shell(command: &str) -> (&'static str, Command) {
    // On Windows the command is passed without re-escaping: Rust escapes quotes as `\"`,
    // which `cmd.exe` does not understand.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut process = Command::new("cmd");
        process.arg("/C").raw_arg(command);
        ("cmd", process)
    }
    #[cfg(not(windows))]
    {
        let mut process = Command::new("sh");
        process.args(["-c", command]);
        ("sh", process)
    }
}

/// Which of the command's outputs a reader thread read.
enum Stream {
    Out,
    Err,
}

/// Runs and returns stdout; on failure, the exit code and stderr (never stdout, which could
/// contain the secret). Once `limit` passes, the program and every process it started are
/// killed and it fails with [`CommandError::TimedOut`], whatever it printed. Also returns the
/// program's process tree, for tests to see that nothing of it is left.
fn capture(
    program: &str,
    mut command: Command,
    limit: Duration,
) -> (Result<String, CommandError>, Option<Tree>) {
    let could_not_run =
        |e: std::io::Error| CommandError::Failed(format!("could not run {program}: {e}"));
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // The program leads a process group of its own, which every process it starts joins.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    // No console window flashes up when the desktop app, which has none, runs it.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let deadline = Instant::now() + limit;
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => return (Err(could_not_run(e)), None),
    };
    let tree = Tree::of(&child);
    // Both outputs are read on threads of their own, so the wait has a bound: a process the
    // program started may hold a pipe open after the program ended, or was killed (on Windows a
    // grandchild inherits it), and a read to its end would wait as long as that process lives.
    // A thread still reading when the command is given up ends when the pipe closes; what it
    // read is dropped with it, never returned.
    let (sender, outputs) = mpsc::channel();
    let readers = [
        child
            .stdout
            .take()
            .map(|pipe| read_apart(pipe, Stream::Out, sender.clone())),
        child
            .stderr
            .take()
            .map(|pipe| read_apart(pipe, Stream::Err, sender.clone())),
    ];
    drop(sender);
    if let Some(Err(e)) = readers.into_iter().flatten().find(Result::is_err) {
        stop(&tree, &mut child);
        return (Err(could_not_run(e)), Some(tree));
    }
    let mut stdout = None;
    let mut stderr = None;
    let mut status = None;
    loop {
        if status.is_none() {
            match child.try_wait() {
                Ok(exited) => status = exited,
                Err(e) => {
                    stop(&tree, &mut child);
                    return (Err(could_not_run(e)), Some(tree));
                }
            }
        }
        // Done once it exited and both outputs were read to their end, as `output()` is.
        match (status, stdout, stderr) {
            (Some(status), Some(out), Some(err)) => {
                return (finish(program, status, out, err), Some(tree));
            }
            (s, out, err) => (status, stdout, stderr) = (s, out, err),
        }
        let now = Instant::now();
        if now >= deadline {
            stop(&tree, &mut child);
            return (Err(CommandError::TimedOut { limit }), Some(tree));
        }
        match outputs.recv_timeout(POLL.min(deadline - now)) {
            Ok((Stream::Out, read)) => stdout = Some(read),
            Ok((Stream::Err, read)) => stderr = Some(read),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            // Both outputs were read: only the exit is waited for.
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                std::thread::sleep(POLL.min(deadline.saturating_duration_since(now)));
            }
        }
    }
}

/// A command that ended, as `output()` would have told it: its standard output trimmed of its
/// last line ending, or why not (never with its standard output).
fn finish(
    program: &str,
    status: std::process::ExitStatus,
    stdout: std::io::Result<Vec<u8>>,
    stderr: std::io::Result<Vec<u8>>,
) -> Result<String, CommandError> {
    let could_not_run = |e: std::io::Error| format!("could not run {program}: {e}");
    let stdout = stdout.map_err(could_not_run)?;
    let stderr = stderr.map_err(could_not_run)?;
    if !status.success() {
        // The command's error may contain hints, but never the secret (stdout).
        let stderr = String::from_utf8_lossy(&stderr);
        return Err(CommandError::Failed(format!(
            "{program} exited with {status}: {}",
            stderr.trim()
        )));
    }
    let stdout = String::from_utf8(stdout)
        .map_err(|_| format!("{program} returned bytes that are not text"))?;
    Ok(stdout.trim_end_matches(['\r', '\n']).to_string())
}

/// Reads `pipe` to its end on a thread of its own and sends what it read.
fn read_apart(
    mut pipe: impl Read + Send + 'static,
    stream: Stream,
    sender: mpsc::Sender<(Stream, std::io::Result<Vec<u8>>)>,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("secret-command-output".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            let read = pipe.read_to_end(&mut bytes).map(|_| bytes);
            // Nobody listens any more once the command was given up.
            let _ = sender.send((stream, read));
        })
        .map(drop)
}

/// Kills the program and everything it started, reaps the program and waits (at most
/// [`STOP_WAIT`]) until no process of the tree is left. Never waits for the outputs.
fn stop(tree: &Tree, child: &mut Child) {
    tree.kill();
    let _ = child.kill();
    let deadline = Instant::now() + STOP_WAIT;
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
        std::thread::sleep(POLL);
    }
    // What it started while it was being killed.
    tree.kill();
    while tree.alive() && Instant::now() < deadline {
        std::thread::sleep(POLL);
    }
}

/// A secret's command and every process it starts: its process group on Unix, a job object on
/// Windows (`taskkill /T` by its id when Windows refuses one). Only what ran out of time is
/// killed: a command that finishes leaves what it started as it always did.
///
/// spelaion-ssh's `ssm.rs` stops the AWS CLI the same way, asynchronously; this one waits on the
/// calling thread, as secrets are resolved from synchronous code.
struct Tree {
    /// The program leads its own process group (`process_group(0)`), whose id is its own.
    #[cfg(unix)]
    group: Option<rustix::process::Pid>,
    /// The program's id, to stop its tree by when Windows refused a job.
    #[cfg(windows)]
    pid: u32,
    /// A job the program is put in as soon as it starts, so what it starts later is in it too.
    /// It ends what is in it only once [`Tree::kill`] asked it to, when it is closed.
    #[cfg(windows)]
    job: Option<win32job::Job>,
}

impl Tree {
    fn of(child: &Child) -> Tree {
        #[cfg(unix)]
        {
            Tree {
                group: i32::try_from(child.id())
                    .ok()
                    .and_then(rustix::process::Pid::from_raw),
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            // A handle is an address-sized value; the job only passes it to Windows.
            let handle = child.as_raw_handle() as isize;
            let job = win32job::Job::create()
                .ok()
                .filter(|job| job.assign_process(handle).is_ok());
            Tree {
                pid: child.id(),
                job,
            }
        }
    }

    /// Kills what is left of the tree, without waiting.
    fn kill(&self) {
        #[cfg(unix)]
        if let Some(group) = self.group
            && self.alive()
        {
            // A group with a process in it keeps its id: it cannot be someone else's.
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        #[cfg(windows)]
        match &self.job {
            Some(job) => {
                // Closing the job (when the tree is dropped) now ends whatever is still in it.
                let mut limits = win32job::ExtendedLimitInfo::new();
                limits.limit_kill_on_job_close();
                let _ = job.set_extended_limit_info(&limits);
                // Every process in the job, so one whose parent is gone is reached too.
                let ids: Vec<u32> = job
                    .query_process_id_list()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|id| u32::try_from(id).ok())
                    .collect();
                taskkill(&ids);
            }
            // The program has not been dropped yet, so its id is still its own.
            None => taskkill(&[self.pid]),
        }
    }

    /// Whether any process of the tree is still there.
    fn alive(&self) -> bool {
        #[cfg(unix)]
        {
            self.group
                .is_some_and(|group| rustix::process::test_kill_process_group(group).is_ok())
        }
        #[cfg(windows)]
        {
            self.job.as_ref().is_some_and(|job| {
                job.query_basic_and_io_accounting_info()
                    .is_ok_and(|info| info.active_processes > 0)
            })
        }
    }
}

/// `taskkill /F /T` on these processes and everything they started.
#[cfg(windows)]
fn taskkill(ids: &[u32]) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if ids.is_empty() {
        return;
    }
    let system = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
    let mut command = Command::new(system.join("System32").join("taskkill.exe"));
    for id in ids {
        command.args(["/PID", &id.to_string()]);
    }
    let _ = command
        .args(["/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_reference_form() {
        assert_eq!("keychain".parse(), Ok(SecretRef::Keychain(None)));
        assert_eq!(
            "keychain:orders".parse(),
            Ok(SecretRef::Keychain(Some("orders".into())))
        );
        assert_eq!(
            "env:PGPASSWORD".parse(),
            Ok(SecretRef::Env("PGPASSWORD".into()))
        );
        assert_eq!(
            "op://Infra/orders/password".parse(),
            Ok(SecretRef::OnePassword("op://Infra/orders/password".into()))
        );
        assert_eq!(
            "cmd: pass show db".parse(),
            Ok(SecretRef::Command("pass show db".into()))
        );
        assert_eq!("prompt".parse(), Ok(SecretRef::Prompt));
        assert!(
            "vault://kv/x"
                .parse::<SecretRef>()
                .unwrap_err()
                .contains("Vault")
        );
        assert!(
            "hunter2"
                .parse::<SecretRef>()
                .unwrap_err()
                .contains("unknown")
        );
        assert!("env:".parse::<SecretRef>().is_err());
    }

    #[test]
    fn display_round_trips() {
        for s in [
            "keychain",
            "keychain:a",
            "env:X",
            "op://a/b/c",
            "cmd:echo hi",
            "prompt",
        ] {
            assert_eq!(s.parse::<SecretRef>().unwrap().to_string(), s);
        }
    }

    /// Runs `command` in the shell a `cmd:` secret runs in, within `limit`, and how long it took.
    fn shell_within(
        command: &str,
        limit: Duration,
    ) -> (Result<String, CommandError>, Tree, Duration) {
        let started = Instant::now();
        let (program, process) = shell(command);
        let (result, tree) = capture(program, process, limit);
        let tree = tree.expect("the command started");
        #[cfg(windows)]
        assert!(tree.job.is_some(), "the command is in a job");
        (result, tree, started.elapsed())
    }

    /// What a test command that ran out of time must have left: an error that says so, in about
    /// the limit, and no process at all.
    fn assert_stopped(result: &Result<String, CommandError>, tree: &Tree, took: Duration) {
        assert_eq!(result, &Err(CommandError::TimedOut { limit: LIMIT }));
        assert!(took >= LIMIT, "it ran its time: {took:?}");
        assert!(
            took < LIMIT + STOP_WAIT,
            "it stopped soon after the limit: {took:?}"
        );
        assert!(!tree.alive(), "a process of the command is still running");
    }

    /// Long enough for `cmd` or `sh` to start and print a line on a busy machine; the commands
    /// that must run out of it run for a minute.
    const LIMIT: Duration = Duration::from_secs(2);

    #[cfg(windows)]
    const HANG: &str = "ping -n 60 127.0.0.1 >nul";
    // `; true` keeps the shell waiting for `sleep` instead of becoming it.
    #[cfg(unix)]
    const HANG: &str = "sleep 60; true";

    #[test]
    fn a_command_that_finishes_behaves_as_before() {
        let (result, tree, _) = shell_within("echo fake-s3cret", Duration::from_secs(20));
        assert_eq!(result, Ok("fake-s3cret".to_string()));
        assert!(!tree.alive());
        // Only the last line ending goes, as before.
        #[cfg(windows)]
        let two_lines = "echo one& echo two";
        #[cfg(unix)]
        let two_lines = "printf 'one\\ntwo\\n\\n'";
        let (result, _, _) = shell_within(two_lines, Duration::from_secs(20));
        #[cfg(windows)]
        assert_eq!(result, Ok("one\r\ntwo".to_string()));
        #[cfg(unix)]
        assert_eq!(result, Ok("one\ntwo".to_string()));
        // A failure says the exit code and standard error, never standard output.
        #[cfg(windows)]
        let failing = "echo fake-s3cret& echo no such entry 1>&2& exit 3";
        #[cfg(unix)]
        let failing = "echo fake-s3cret; echo no such entry >&2; exit 3";
        let (result, _, _) = shell_within(failing, Duration::from_secs(20));
        let Err(CommandError::Failed(message)) = result else {
            panic!("the command failed: {result:?}");
        };
        let program = if cfg!(windows) { "cmd" } else { "sh" };
        assert!(
            message.starts_with(&format!("{program} exited with")),
            "{message}"
        );
        assert!(message.ends_with("no such entry"), "{message}");
        assert!(!message.contains("s3cret"), "{message}");
        // A program that does not exist.
        let result = run_program("spelaion-no-such-program", &[], LIMIT);
        let Err(CommandError::Failed(message)) = result else {
            panic!("it could not run: {result:?}");
        };
        assert!(
            message.starts_with("could not run spelaion-no-such-program"),
            "{message}"
        );
    }

    /// The shell waits for a program it started: both are stopped.
    #[test]
    fn a_command_past_its_limit_is_stopped_with_what_it_started() {
        let (result, tree, took) = shell_within(HANG, LIMIT);
        assert_stopped(&result, &tree, took);
        assert_eq!(
            result.unwrap_err().to_string(),
            "did not finish within 2 seconds and was stopped"
        );
    }

    /// What it printed before it hung is part of the secret: none of it is told.
    #[test]
    fn a_command_that_prints_part_of_its_secret_and_hangs_shows_none_of_it() {
        #[cfg(windows)]
        let command = format!("echo fake-s3cret-part& {HANG}");
        #[cfg(unix)]
        let command = format!("printf fake-s3cret-part; {HANG}");
        let (result, tree, took) = shell_within(&command, LIMIT);
        assert_stopped(&result, &tree, took);
        let error = result.unwrap_err();
        assert!(!error.to_string().contains("s3cret"), "{error}");
        assert!(!format!("{error:?}").contains("s3cret"), "{error:?}");
    }

    /// The shell ends at once, but a program it left in the background still holds its output
    /// (on Windows a grandchild inherits the pipe): reading to its end would wait for that
    /// program, so the limit stops it too.
    #[test]
    fn a_program_left_holding_the_output_is_stopped_at_the_limit() {
        #[cfg(windows)]
        let command = "start /b ping -n 60 127.0.0.1& echo fake-s3cret";
        #[cfg(unix)]
        let command = "sleep 60 & echo fake-s3cret";
        let (result, tree, took) = shell_within(command, LIMIT);
        assert_stopped(&result, &tree, took);
    }

    #[test]
    fn other_apps_secrets_are_read_as_utf8() {
        assert_eq!(
            decode_other_app_secret(b"fake-pass").as_deref(),
            Some("fake-pass")
        );
        assert_eq!(
            decode_other_app_secret("pässword".as_bytes()).as_deref(),
            Some("pässword")
        );
        assert_eq!(decode_other_app_secret(b"abcd\0").as_deref(), Some("abcd"));
        assert!(decode_other_app_secret(&[0xff, 0xfe, 0xfd]).is_none());
    }
}
