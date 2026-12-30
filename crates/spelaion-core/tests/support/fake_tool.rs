//! A stand-in for `pg_dump`, for `tests/backup_tools.rs`: copied into a folder under that name, or
//! under `mysqldump`'s where nothing may start it but to ask its version.
//! Never shipped. It says a version, and a backup in directory format never ends: the program
//! starts a worker, as `pg_dump --jobs` does on Unix, and both stay.
//!
//! The worker listens on a local port and writes it to `worker`, beside the backup, so a test can
//! tell when it is gone.

use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

const WORKER: &str = "__worker";

/// The arguments it was started with, one in each line, beside the backup.
const ARGUMENTS: &str = "arguments";

/// How long anything here stays at most, so a failing test leaves nothing for long.
const AT_MOST: Duration = Duration::from_secs(60);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--version") {
        let mysql = std::env::current_exe()
            .is_ok_and(|exe| exe.file_stem().is_some_and(|name| name == "mysqldump"));
        println!(
            "{}",
            if mysql {
                "mysqldump  Ver 8.4.13 for Linux on x86_64"
            } else {
                "pg_dump (PostgreSQL) 17.2"
            }
        );
        return ExitCode::SUCCESS;
    }
    if let [first, beside] = args.as_slice()
        && first == WORKER
    {
        return worker(Path::new(beside));
    }
    let Some(folder) = args.iter().find_map(|arg| arg.strip_prefix("--file=")) else {
        eprintln!("fake pg_dump: only the directory format: {args:?}");
        return ExitCode::from(2);
    };
    match dump(Path::new(folder), &args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("fake pg_dump: {e}");
            ExitCode::from(2)
        }
    }
}

fn dump(folder: &Path, args: &[String]) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let beside = folder.parent().unwrap_or(folder);
    std::fs::write(beside.join(ARGUMENTS), args.join("\n"))?;
    std::fs::write(folder.join("1.dat"), "half of a table")?;
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg(WORKER)
        .arg(beside)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let _worker = command.spawn()?;
    std::thread::sleep(AT_MOST);
    Ok(())
}

fn worker(beside: &Path) -> ExitCode {
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
        return ExitCode::from(1);
    };
    let Ok(address) = listener.local_addr() else {
        return ExitCode::from(1);
    };
    // Written apart and renamed, so a test never reads half of it.
    let half = beside.join("worker-half");
    if std::fs::write(&half, address.port().to_string()).is_err()
        || std::fs::rename(&half, beside.join("worker")).is_err()
    {
        return ExitCode::from(1);
    }
    // Each connection is taken: with a full queue of them the port would look closed.
    std::thread::spawn(move || {
        for connection in listener.incoming() {
            drop(connection);
        }
    });
    std::thread::sleep(AT_MOST);
    ExitCode::SUCCESS
}
