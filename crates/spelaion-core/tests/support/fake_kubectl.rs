//! A stand-in for `kubectl port-forward`, for the Kubernetes tunnel tests that need no cluster
//! (ADR-015). Never shipped. It is called as the tunnel calls kubectl:
//! `[--kubeconfig <file>] [--context …] [--namespace …] port-forward --address 127.0.0.1
//! <resource> :<port>`, and the resource says what it does:
//!
//! - `svc/missing` fails as kubectl does for a resource that does not exist.
//! - `svc/gated` waits until a file named `release` exists next to the kubeconfig before it
//!   forwards, so a test can look at a tunnel whose kubectl has not listened yet.
//! - Anything else forwards at once.
//!
//! A resource ending in `+child` (`svc/postgres+child`, `svc/missing+child`) does the same
//! after it has started a child of its own, as kubectl starts a credential plugin: the child
//! listens on a local port and writes it to `child-<port>` next to the kubeconfig, so a test can
//! tell when it is gone.
//!
//! Forwarding, it listens on a free local port and says so as kubectl does. A connection to the
//! remote port 6379 ends it as a lost pod connection ends kubectl; one to 4000, which nothing
//! listens on in the pod, ends it too, with what a real kubectl 1.36 writes for that answer of a
//! node, or for the one that a file named `answer` next to the kubeconfig holds; any other
//! connection is closed and it keeps listening.

use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{ExitCode, Stdio};
use std::time::{Duration, Instant};

/// The remote port whose first connection ends the forward.
const ENDS_ON_CONNECTION: &str = "6379";

/// The remote port that nothing listens on in the pod.
const NOTHING_LISTENS: &str = "4000";

/// The argument that makes it the child: `__child <file>`.
const CHILD: &str = "__child";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some(CHILD) {
        return child(args.get(1).map(PathBuf::from));
    }
    let kubeconfig = args
        .iter()
        .position(|a| a == "--kubeconfig")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from);
    let Some(start) = args.iter().position(|a| a == "port-forward") else {
        eprintln!("fake kubectl: only port-forward is supported: {args:?}");
        return ExitCode::from(2);
    };
    let mut rest = args[start + 1..].iter();
    let mut positional = Vec::new();
    while let Some(arg) = rest.next() {
        if arg == "--address" {
            rest.next();
        } else {
            positional.push(arg.clone());
        }
    }
    let (Some(resource), Some(port)) = (positional.first(), positional.get(1)) else {
        eprintln!("fake kubectl: expected a resource and a port: {args:?}");
        return ExitCode::from(2);
    };
    let port = port.trim_start_matches(':').to_string();
    let resource = match resource.strip_suffix("+child") {
        Some(resource) => {
            let Some(dir) = kubeconfig.as_deref().and_then(Path::parent) else {
                eprintln!("fake kubectl: +child needs --kubeconfig");
                return ExitCode::from(2);
            };
            if let Err(e) = start_child(&dir.join(format!("child-{port}"))) {
                eprintln!("fake kubectl: could not start its child: {e}");
                return ExitCode::from(1);
            }
            resource
        }
        None => resource.as_str(),
    };
    if resource == "svc/missing" {
        eprintln!("Error from server (NotFound): services \"missing\" not found");
        return ExitCode::from(1);
    }
    if resource == "svc/gated" {
        let release = kubeconfig
            .as_deref()
            .and_then(|k| k.parent())
            .map(|dir| dir.join("release"));
        let Some(release) = release else {
            eprintln!("fake kubectl: svc/gated needs --kubeconfig");
            return ExitCode::from(2);
        };
        let started = Instant::now();
        while !release.exists() {
            if started.elapsed() > Duration::from_secs(60) {
                eprintln!("fake kubectl: never released");
                return ExitCode::from(1);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let listener = match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("fake kubectl: {e}");
            return ExitCode::from(1);
        }
    };
    let local = listener
        .local_addr()
        .expect("a bound listener has an address");
    println!("Forwarding from {local} -> {port}");
    let _ = std::io::stdout().flush();
    for connection in listener.incoming() {
        if connection.is_err() {
            continue;
        }
        if port == ENDS_ON_CONNECTION {
            eprintln!("error: lost connection to pod");
            return ExitCode::from(1);
        }
        println!("Handling connection for {port}");
        let _ = std::io::stdout().flush();
        if port == NOTHING_LISTENS {
            let answer = kubeconfig
                .as_deref()
                .and_then(Path::parent)
                .and_then(|dir| std::fs::read_to_string(dir.join("answer")).ok())
                .unwrap_or_else(|| {
                    format!(
                        r#"error forwarding port {port} to pod 0123abcd, uid : failed to connect to localhost:{port} inside namespace "0123abcd", IPv4: dial tcp4 127.0.0.1:{port}: connect: connection refused "#
                    )
                });
            let error = format!(
                "an error occurred forwarding {} -> {port}: {answer}",
                local.port()
            );
            eprintln!(
                r#"E1229 06:44:05.490587   44160 portforward.go:522] "Unhandled Error" err={error:?}"#
            );
            // The connection is closed after that, and then kubectl ends.
            drop(connection);
            eprintln!("error: lost connection to pod");
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

/// Starts this program as a child that writes its port to `file`, and waits until it has.
fn start_child(file: &Path) -> std::io::Result<()> {
    let _ = std::fs::remove_file(file);
    let mut command = std::process::Command::new(std::env::current_exe()?);
    command
        .arg(CHILD)
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    // Not waited for: it is left to whoever stops this program's tree.
    let _child = command.spawn()?;
    let started = Instant::now();
    while !file.exists() {
        if started.elapsed() > Duration::from_secs(20) {
            return Err(std::io::Error::other("the child never said its port"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

/// The child: listens on a free port, writes it to `file`, and stays (at most two minutes, so
/// a failing test leaves nothing for long).
fn child(file: Option<PathBuf>) -> ExitCode {
    let Some(file) = file else {
        return ExitCode::from(2);
    };
    let Ok(listener) = TcpListener::bind("127.0.0.1:0") else {
        return ExitCode::from(1);
    };
    let Ok(local) = listener.local_addr() else {
        return ExitCode::from(1);
    };
    // Written whole, then renamed: the file never holds half a port.
    let partial = file.with_extension("partial");
    if std::fs::write(&partial, local.port().to_string()).is_err()
        || std::fs::rename(&partial, &file).is_err()
    {
        return ExitCode::from(1);
    }
    // Connections are accepted and closed, so a test's checks never fill the queue.
    std::thread::spawn(move || for _ in listener.incoming() {});
    std::thread::sleep(Duration::from_secs(120));
    ExitCode::SUCCESS
}
