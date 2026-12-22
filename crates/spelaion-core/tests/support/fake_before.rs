//! A stand-in for the program a network profile runs before its route opens (`[before]`,
//! ADR-076), for `tests/before.rs`. Never shipped. Called as
//! `spelaion-test-fake-before <folder> <mode> [text…]`, it adds a line to `runs` in the folder,
//! writes its arguments (one per line) to `args` and its working folder to `cwd`, and then:
//!
//! - `ok`: writes each text to its standard output and exits with 0.
//! - `fail`: writes each text to its error output and exits with 3.
//! - `hang`: starts a child of its own and stays.
//! - `leave`: starts a child of its own, which keeps its outputs open, and exits with 0, as a
//!   program that leaves a VPN's process running.
//!
//! The child listens on a local port and writes it to `child`, so a test can tell when it is
//! gone; it ends when `release` appears in the folder.

use std::io::Write;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

const CHILD: &str = "__child";

/// How long anything here stays at most, so a failing test leaves nothing for long.
const AT_MOST: Duration = Duration::from_secs(60);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(first), Some(mode)) = (args.first(), args.get(1)) else {
        eprintln!("fake before: expected a folder and a mode: {args:?}");
        return ExitCode::from(2);
    };
    if first == CHILD {
        return child(Path::new(mode));
    }
    let dir = Path::new(first);
    let _ = std::fs::write(dir.join("args"), args.join("\n"));
    if let Ok(cwd) = std::env::current_dir() {
        let _ = std::fs::write(dir.join("cwd"), cwd.display().to_string());
    }
    let ran = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("runs"))
        .and_then(|mut runs| runs.write_all(b"ran\n"));
    if let Err(e) = ran {
        eprintln!("fake before: {e}");
        return ExitCode::from(2);
    }
    match mode.as_str() {
        "ok" => {
            for text in &args[2..] {
                println!("{text}");
            }
            // Long enough for another opening to ask for the route meanwhile.
            std::thread::sleep(Duration::from_millis(200));
            ExitCode::SUCCESS
        }
        "fail" => {
            for text in &args[2..] {
                eprintln!("{text}");
            }
            ExitCode::from(3)
        }
        "hang" | "leave" => {
            if let Err(e) = start_child(dir) {
                eprintln!("fake before: could not start its child: {e}");
                return ExitCode::from(2);
            }
            println!("child started");
            if mode == "hang" {
                std::thread::sleep(AT_MOST);
            }
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("fake before: unknown mode {other}");
            ExitCode::from(2)
        }
    }
}

fn child(dir: &Path) -> ExitCode {
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
        return ExitCode::from(1);
    };
    let Ok(address) = listener.local_addr() else {
        return ExitCode::from(1);
    };
    // Written apart and renamed, so a test never reads half of it.
    let half = dir.join("child-half");
    if std::fs::write(&half, address.port().to_string()).is_err()
        || std::fs::rename(&half, dir.join("child")).is_err()
    {
        return ExitCode::from(1);
    }
    let started = Instant::now();
    while started.elapsed() < AT_MOST && !dir.join("release").exists() {
        std::thread::sleep(Duration::from_millis(20));
    }
    ExitCode::SUCCESS
}

fn start_child(dir: &Path) -> std::io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    // Its outputs are this program's, as a daemon that does not close them.
    command.arg(CHILD).arg(dir).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let _child = command.spawn()?;
    let started = Instant::now();
    while !dir.join("child").exists() {
        if started.elapsed() > Duration::from_secs(20) {
            return Err(std::io::Error::other("the child never said its port"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}
