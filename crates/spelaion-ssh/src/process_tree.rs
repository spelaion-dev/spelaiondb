//! A program we start and every process it starts in turn, stopped together. The AWS CLI starts
//! the Session Manager plugin (ADR-050), a hop's command (ADR-007's `ProxyCommand`) runs through
//! a shell that starts `ssh -W`, `cloudflared` or `aws ssm`, and `kubectl` may start credential
//! plugins (ADR-015): killing only the program we started would leave those running, holding
//! ports and sessions open.
//!
//! On Unix the program leads its own process group; on Windows it is put in a job object that
//! ends every process still in it when it is closed, with `taskkill /T` as the fallback when
//! Windows refuses a job. Both through safe APIs: nothing here needs `unsafe`.

use std::io;
#[cfg(windows)]
use std::path::PathBuf;
#[cfg(windows)]
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::process::{Child, Command};

/// How long [`ProcessTree::stop`] waits for the processes to be gone once they are killed.
pub const STOP_WAIT: Duration = Duration::from_secs(5);

/// A started program and every process it starts. Clones are the same tree; once the last one
/// is dropped, what is left of the tree is stopped (without waiting).
#[derive(Clone)]
pub struct ProcessTree {
    inner: Arc<Inner>,
}

struct Inner {
    /// The program's id, to stop it by when Windows refused a job.
    #[cfg(windows)]
    pid: Option<u32>,
    /// The program leads its own process group (`process_group(0)`): every process it starts is
    /// in it unless it leaves on purpose, and the group exists while any of them does.
    #[cfg(unix)]
    group: Option<rustix::process::Pid>,
    /// A job the program is put in as soon as it starts, so what it starts later is in it too.
    /// It kills whatever is still in it when it is closed: when the tree is dropped, and when
    /// the app ends however it ends. `None` if Windows refused one (a parent job that forbids
    /// it); `taskkill /T` still stops the tree then, and a stop waits only for the program.
    #[cfg(windows)]
    job: Option<win32job::Job>,
}

impl ProcessTree {
    /// Starts `command` at the head of a tree of its own (on Unix, the leader of a new process
    /// group; on Windows, in a new job). The child is also killed when it is dropped.
    pub fn spawn(command: &mut Command) -> io::Result<(Child, ProcessTree)> {
        #[cfg(unix)]
        command.process_group(0);
        let child = command.kill_on_drop(true).spawn()?;
        let tree = ProcessTree::of(&child);
        Ok((child, tree))
    }

    fn of(child: &Child) -> ProcessTree {
        let pid = child.id();
        #[cfg(unix)]
        let inner = Inner {
            group: pid.and_then(group_of),
        };
        #[cfg(windows)]
        let inner = {
            let job = child.raw_handle().and_then(|handle| {
                let mut limits = win32job::ExtendedLimitInfo::new();
                limits.limit_kill_on_job_close();
                let job = win32job::Job::create_with_limit_info(&limits).ok()?;
                // A handle is an address-sized value; the job only passes it to Windows.
                job.assign_process(handle as isize).ok()?;
                Some(job)
            });
            Inner { pid, job }
        };
        ProcessTree {
            inner: Arc::new(inner),
        }
    }

    /// Stops what is left of the program and everything it started, without waiting.
    pub fn kill(&self) {
        self.inner.kill();
    }

    /// Whether any process of the tree is still there. Killed processes leave in their own
    /// time: a killed process may still hold its port until the system has ended it.
    pub fn alive(&self) -> bool {
        self.inner.alive()
    }

    /// Waits, at most `bound`, until no process of the tree is left.
    pub async fn wait_gone(&self, bound: Duration) {
        let deadline = tokio::time::Instant::now() + bound;
        while self.alive() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Stops the tree and waits until it is gone: the program, `child`, which is ours to reap,
    /// and then every other process it started (at most [`STOP_WAIT`] for those), which nobody
    /// waits for otherwise.
    pub async fn stop(&self, child: &mut Child) {
        self.kill();
        let _ = child.kill().await;
        // What it started while it was being killed.
        self.kill();
        self.wait_gone(STOP_WAIT).await;
    }
}

impl Inner {
    /// Only processes still in the tree: never by the program's id once it may have been reaped
    /// and reused, except with no job on Windows, as before there was one.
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
                // Every process in the job, so one whose parent is gone is reached too.
                let ids: Vec<u32> = job
                    .query_process_id_list()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|id| u32::try_from(id).ok())
                    .collect();
                taskkill(&ids);
            }
            // No job: the program's tree, by its id.
            None => {
                if let Some(pid) = self.pid {
                    taskkill(&[pid]);
                }
            }
        }
    }

    fn alive(&self) -> bool {
        #[cfg(unix)]
        {
            // A process has ended (its sockets closed) before it leaves its group.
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

impl Drop for Inner {
    fn drop(&mut self) {
        // On Windows closing the job (dropped with `self`) ends what is in it; with no job, the
        // program's own `kill_on_drop` is all there is, since its id may already be reused.
        #[cfg(unix)]
        self.kill();
    }
}

/// The process group the program leads (`process_group(0)`): its id is the group's.
#[cfg(unix)]
fn group_of(pid: u32) -> Option<rustix::process::Pid> {
    i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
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
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let mut command = std::process::Command::new(system.join("System32").join("taskkill.exe"));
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
    use std::process::Stdio;

    use super::*;

    /// A program that starts a child of its own and waits for it, as the AWS CLI does the
    /// plugin. On Windows the child writes its first line to `ready` once it has started.
    fn parent_with_child(ready: &std::path::Path) -> Command {
        #[cfg(windows)]
        {
            // `cmd` reads its command line as written: quoted by Rust, the path's quotes would
            // reach it escaped.
            let mut command = Command::new("cmd");
            command.raw_arg(format!(
                "/d /c ping -n 60 127.0.0.1 > \"{}\"",
                ready.display()
            ));
            command
        }
        #[cfg(unix)]
        {
            let _ = ready;
            // `; true` keeps the shell waiting for `sleep` instead of becoming it.
            let mut command = Command::new("sh");
            command.args(["-c", "sleep 60; true"]);
            command
        }
    }

    /// The tree knows the grandchild too (which is not our child): killing reaches it, and
    /// waiting ends only once it is gone.
    #[tokio::test]
    async fn a_stopped_tree_is_waited_for_to_the_last_process() {
        let dir = std::env::temp_dir().join(format!("spelaion-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ready = dir.join("child-started.txt");
        let (mut child, tree) = ProcessTree::spawn(
            parent_with_child(&ready)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
        .unwrap();
        assert!(tree.alive());
        #[cfg(windows)]
        {
            // `ping` started by `cmd` is in the job without being put there.
            let job = tree.inner.job.as_ref().expect("a job for the program");
            let mut both = false;
            for _ in 0..500 {
                if job
                    .query_basic_and_io_accounting_info()
                    .unwrap()
                    .active_processes
                    == 2
                {
                    both = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(both, "the grandchild is in the job");
            // In the job is not started yet: until the grandchild has attached to the console
            // it inherits, killing its parent takes that console away and the grandchild dies
            // while starting (SDB-264). Wait for its first line, written once it has started.
            let mut started = false;
            for _ in 0..500 {
                if std::fs::metadata(&ready).is_ok_and(|m| m.len() > 0) {
                    started = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(started, "the grandchild has started");
        }
        #[cfg(unix)]
        tokio::time::sleep(Duration::from_millis(200)).await;
        // The parent alone ends (a program that exited on its own): its child is still the
        // tree's.
        child.kill().await.unwrap();
        assert!(tree.alive(), "the orphaned grandchild is still in the tree");
        tree.kill();
        tree.wait_gone(Duration::from_secs(10)).await;
        assert!(!tree.alive(), "a process of the tree outlived the wait");
        let _ = std::fs::remove_dir_all(dir);
    }
}
