//! A stand-in for what a hop's command (ADR-007's `ProxyCommand`) runs, such as `cloudflared` or
//! `aws ssm`, for the tests that check a tunnel stops it with everything it started (SDB-511).
//! Never shipped. Called as `spelaion-test-fake-hop <folder> <mode> [host:port]`, it first starts
//! a child of its own, as those programs do, and then:
//!
//! - `fail`: says why on its error output, answers with what is not SSH and exits, leaving its
//!   child running.
//! - `hang`: stays without a word, as a command that never reaches the bastion.
//! - `relay <host:port>`: carries its standard input and output to that address, as `ssh -W`.
//!
//! It and its child each listen on a local port and write it to `hop` and `child` in the folder
//! (and it its own process id to `hop-pid`), so a test can tell when each is gone.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{ExitCode, Stdio};
use std::time::{Duration, Instant};

/// The argument that makes it the child: `__child <file>`.
const CHILD: &str = "__child";

/// How long anything here stays at most, so a failing test leaves nothing for long.
const AT_MOST: Duration = Duration::from_secs(120);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(first), Some(mode)) = (args.first(), args.get(1)) else {
        eprintln!("fake hop: expected a folder and a mode: {args:?}");
        return ExitCode::from(2);
    };
    if first == CHILD {
        return match listen(Path::new(mode)) {
            Ok(()) => {
                std::thread::sleep(AT_MOST);
                ExitCode::SUCCESS
            }
            Err(_) => ExitCode::from(1),
        };
    }
    let dir = PathBuf::from(first);
    if let Err(e) = start_child(&dir.join("child")) {
        eprintln!("fake hop: could not start its child: {e}");
        return ExitCode::from(1);
    }
    let _ = std::fs::write(dir.join("hop-pid"), std::process::id().to_string());
    let Ok(()) = listen(&dir.join("hop")) else {
        eprintln!("fake hop: could not listen");
        return ExitCode::from(1);
    };
    match mode.as_str() {
        "fail" => {
            eprintln!("fake hop: cannot reach the bastion");
            // A version line too long to be SSH's, so the handshake fails at once: the end of
            // the output may never come, since on Windows the child holds it open too.
            println!("SSH-2.0-{}\r", "A".repeat(300));
            let _ = std::io::stdout().flush();
            ExitCode::from(1)
        }
        "hang" => {
            std::thread::sleep(AT_MOST);
            ExitCode::SUCCESS
        }
        "relay" => match args.get(2).map(|to| TcpStream::connect(to.as_str())) {
            Some(Ok(stream)) => relay(stream),
            Some(Err(e)) => {
                eprintln!("fake hop: {e}");
                ExitCode::from(1)
            }
            None => {
                eprintln!("fake hop: relay needs host:port");
                ExitCode::from(2)
            }
        },
        other => {
            eprintln!("fake hop: unknown mode {other:?}");
            ExitCode::from(2)
        }
    }
}

/// Listens on a free local port and writes it to `file` (whole, then renamed). Connections are
/// accepted and closed, so a test's checks never fill the queue of waiting ones.
fn listen(file: &Path) -> std::io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let partial = file.with_extension("partial");
    std::fs::write(&partial, listener.local_addr()?.port().to_string())?;
    std::fs::rename(&partial, file)?;
    std::thread::spawn(move || for _ in listener.incoming() {});
    Ok(())
}

/// Starts this program as a child that writes its port to `file`, and waits until it has.
fn start_child(file: &Path) -> std::io::Result<()> {
    let _ = std::fs::remove_file(file);
    let mut command = std::process::Command::new(std::env::current_exe()?);
    // Its standard streams are not the hop's: the hop's output ends when the hop does.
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

/// Carries standard input to `stream` and `stream` to standard output, until either ends.
fn relay(stream: TcpStream) -> ExitCode {
    let Ok(mut to_server) = stream.try_clone() else {
        return ExitCode::from(1);
    };
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 16 * 1024];
        while let Ok(n) = stdin.read(&mut buf) {
            if n == 0 || to_server.write_all(&buf[..n]).is_err() {
                break;
            }
        }
        let _ = to_server.shutdown(std::net::Shutdown::Write);
    });
    let mut from_server = stream;
    let mut stdout = std::io::stdout();
    let mut buf = [0u8; 16 * 1024];
    while let Ok(n) = from_server.read(&mut buf) {
        if n == 0 || stdout.write_all(&buf[..n]).is_err() || stdout.flush().is_err() {
            break;
        }
    }
    ExitCode::SUCCESS
}
