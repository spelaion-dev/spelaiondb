//! A program we start and every process it starts in turn, stopped together. The AWS CLI starts
//! the Session Manager plugin (ADR-050), a hop's command (ADR-007's `ProxyCommand`) runs through
//! a shell that starts `ssh -W`, `cloudflared` or `aws ssm`, and `kubectl` may start credential
//! plugins (ADR-015): killing only the program we started would leave those running, holding
//! ports and sessions open.
//!
//! On Unix the program leads its own process group; on Windows it is put in a job object that
//! ends every process still in it when it is closed, with `taskkill /T` as the fallback when
//! Windows refuses a job. Both through safe APIs: nothing here needs `unsafe`.
//!
//! On Windows a program starts suspended and runs once it is in its job (SDB-810): one that ran
//! before could start a child that no stop would ever reach.
//!
//! A job counts no process that is ending, though it may hold its ports a moment more. So a stop
//! notes the processes of a job before it closes it, and waits until each one has ended.
//!
//! A job is stopped by closing it, never by the ids of the processes in it (SDB-807). Only the
//! program's id is kept for us while we hold it; the others', such as that of the console Windows
//! starts for each program, may be another program's by the time `taskkill` gets to them. Nor does
//! closing a job block the thread, as waiting for `taskkill` does.
//!
//! Tunnels start their programs with [`ProcessTree::spawn`] (tokio); a secret's command, run from
//! synchronous code, with [`ProcessTree::spawn_sync`] and [`ProcessTree::stop_sync`].

use std::io;
#[cfg(windows)]
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, OwnedHandle};
#[cfg(windows)]
use std::path::PathBuf;
#[cfg(windows)]
use std::process::Stdio;
use std::sync::Arc;
#[cfg(windows)]
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::process::{Child, Command};

/// How long [`ProcessTree::stop`] waits for the processes to be gone once they are killed.
pub const STOP_WAIT: Duration = Duration::from_secs(5);

/// How often [`ProcessTree::wait_gone`] and [`ProcessTree::stop_sync`] look again.
const POLL: Duration = Duration::from_millis(10);

/// What dropping the last clone of a [`ProcessTree`] does with the processes still in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnDrop {
    /// They are stopped (without waiting): a tunnel's programs, which nothing else may outlive.
    Stop,
    /// They are left running, as a program that finishes leaves what it started; only
    /// [`ProcessTree::kill`] (or a stop) ends them. A secret's command (`gpg-agent`, a CLI's
    /// session daemon).
    Leave,
}

/// The console of a started program, on Windows only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Console {
    /// None that anyone sees: the desktop app has none, and a window must not flash up.
    Hidden,
    /// Ours when we have one, where the program may ask something (a hop's `ssh -W`).
    Shared,
}

#[cfg(windows)]
impl Console {
    /// The creation flags of a program with this console, which is not to run yet.
    fn suspended(self) -> u32 {
        const CREATE_SUSPENDED: u32 = 0x0000_0004;
        match self {
            Console::Hidden => CREATE_NO_WINDOW | CREATE_SUSPENDED,
            Console::Shared => CREATE_SUSPENDED,
        }
    }
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A started program and every process it starts. Clones are the same tree; once the last one
/// is dropped, what is left of the tree is stopped (without waiting) or left, as its [`OnDrop`]
/// says.
#[derive(Clone)]
pub struct ProcessTree {
    inner: Arc<Inner>,
}

struct Inner {
    killed: AtomicBool,
    /// Whether dropping stops what is left. On Windows the job's own kill-on-close limit says it.
    #[cfg(unix)]
    on_drop: OnDrop,
    /// How to stop the program when Windows refused a job.
    #[cfg(windows)]
    by_id: Mutex<Option<ById>>,
    /// The program leads its own process group (`process_group(0)`): every process it starts is
    /// in it unless it leaves on purpose, and the group exists while any of them does.
    #[cfg(unix)]
    group: Option<rustix::process::Pid>,
    /// The jobs the program is put in before it runs, so whatever it starts is in them too.
    /// `None` if Windows refused them (a parent job that forbids it); `taskkill /T` still stops
    /// the tree then, and a stop waits only for the program.
    #[cfg(windows)]
    jobs: Option<Jobs>,
}

/// A program that is in no job, stopped by its id: once at most, and not after it is gone.
#[cfg(windows)]
struct ById {
    pid: u32,
    /// While this is open Windows gives the id to no other program, even once this one ended.
    _held: OwnedHandle,
    taskkill: fn(u32),
}

#[cfg(windows)]
struct Jobs {
    /// Says whether any process of the tree is left, also once the other one is closed.
    all: win32job::Job,
    /// What was in the jobs when they were closed: `all` leaves out a process as soon as it
    /// begins to end.
    ending: Mutex<Vec<Process>>,
    /// Nested in `all`. With [`OnDrop::Stop`] it kills whatever is still in it when it is closed:
    /// when the tree is dropped, and when the app ends however it ends; with [`OnDrop::Leave`]
    /// only once [`Inner::kill`] asked it to. `None` once killed: nothing can start in it then.
    ends: Mutex<Option<win32job::Job>>,
}

#[cfg(windows)]
impl Jobs {
    fn of(program: BorrowedHandle<'_>, on_drop: OnDrop) -> Result<Jobs, win32job::JobError> {
        let all = win32job::Job::create()?;
        let ends = match on_drop {
            OnDrop::Stop => win32job::Job::create_with_limit_info(&kill_on_close())?,
            OnDrop::Leave => win32job::Job::create()?,
        };
        // A handle is an address-sized value; the job only passes it to Windows.
        let program = program.as_raw_handle() as isize;
        all.assign_process(program)?;
        ends.assign_process(program)?;
        Ok(Jobs {
            all,
            ending: Mutex::new(Vec::new()),
            ends: Mutex::new(Some(ends)),
        })
    }

    /// Notes what is in the jobs, to wait for it once they are closed.
    fn note_processes(&self) {
        let mut ending = self.ending.lock().expect("lock poisoned");
        // Again for what one of them started meanwhile, but not for ever.
        for _ in 0..3 {
            // Too many for one list, for example: the job's count is all there is then.
            let ids = self.all.query_process_id_list().unwrap_or_default();
            let new: Vec<Process> = ids
                .into_iter()
                .filter_map(|id| u32::try_from(id).ok())
                .filter(|id| !ending.iter().any(|process| process.id == *id))
                .filter_map(Process::running)
                .collect();
            if new.is_empty() {
                return;
            }
            ending.extend(new);
        }
    }

    /// Whether any process is in the jobs, or was as they were closed and has not ended yet.
    fn alive(&self) -> bool {
        let mut ending = self.ending.lock().expect("lock poisoned");
        ending.retain(Process::is_running);
        !ending.is_empty()
            || self
                .all
                .query_basic_and_io_accounting_info()
                .is_ok_and(|info| info.active_processes > 0)
    }
}

/// A process of a tree, only ever waited for. Its start tells it from another program that is
/// given its id later.
#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Process {
    id: u32,
    started: winsafe::FILETIME,
}

#[cfg(windows)]
impl Process {
    /// The one with this id now; `None` when it has ended, or is not ours to open.
    fn running(id: u32) -> Option<Process> {
        use winsafe::{HPROCESS, co};
        let access = co::PROCESS::SYNCHRONIZE | co::PROCESS::QUERY_LIMITED_INFORMATION;
        let process = HPROCESS::OpenProcess(access, false, id).ok()?;
        // Windows says it has ended once it holds nothing: its ports are closed.
        if process.WaitForSingleObject(Some(0)) == Ok(co::WAIT::OBJECT_0) {
            return None;
        }
        let (started, ..) = process.GetProcessTimes().ok()?;
        Some(Process { id, started })
    }

    fn is_running(&self) -> bool {
        Process::running(self.id) == Some(*self)
    }
}

#[cfg(windows)]
fn kill_on_close() -> win32job::ExtendedLimitInfo {
    let mut limits = win32job::ExtendedLimitInfo::new();
    limits.limit_kill_on_job_close();
    limits
}

impl ProcessTree {
    /// How long a stop waits for the processes to be gone once they are killed.
    pub const STOP_WAIT: Duration = STOP_WAIT;

    /// Starts `command` at the head of a tree of its own (on Unix, the leader of a new process
    /// group; on Windows, in a new job), stopped when dropped ([`OnDrop::Stop`]). The child is
    /// also killed when it is dropped. On Windows `console` replaces the command's own creation
    /// flags.
    pub fn spawn(command: &mut Command, console: Console) -> io::Result<(Child, ProcessTree)> {
        ProcessTree::spawn_with(command, console, OnDrop::Stop)
    }

    /// [`ProcessTree::spawn`], saying what a drop does with what is left. With
    /// [`OnDrop::Leave`] whoever waits for the program stops the tree if it gives up; a dropped
    /// child is killed all the same.
    pub fn spawn_with(
        command: &mut Command,
        console: Console,
        on_drop: OnDrop,
    ) -> io::Result<(Child, ProcessTree)> {
        #[cfg(unix)]
        let _ = console;
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(console.suspended());
        let child = command.kill_on_drop(true).spawn()?;
        #[cfg(test)]
        tests::LATE.with(|late| std::thread::sleep(late.get()));
        #[cfg(unix)]
        let tree = ProcessTree::of(child.id(), on_drop);
        // On an error the program, which never ran, is killed with the child that is dropped.
        #[cfg(windows)]
        let tree = {
            use process_wrap::tokio::ChildWrapper;
            let (Some(pid), Some(program)) = (child.id(), child.process_handle()) else {
                return Err(io::Error::other("the program ended before it ran"));
            };
            ProcessTree::run(pid, program, on_drop)?
        };
        Ok((child, tree))
    }

    /// [`ProcessTree::spawn`] for synchronous code, with `std`'s process: stop it with
    /// [`ProcessTree::stop_sync`]. The child is not killed when it is dropped (`std` never does).
    pub fn spawn_sync(
        command: &mut std::process::Command,
        console: Console,
        on_drop: OnDrop,
    ) -> io::Result<(std::process::Child, ProcessTree)> {
        #[cfg(unix)]
        {
            let _ = console;
            std::os::unix::process::CommandExt::process_group(command, 0);
            let child = command.spawn()?;
            let tree = ProcessTree::of(Some(child.id()), on_drop);
            Ok((child, tree))
        }
        #[cfg(windows)]
        {
            std::os::windows::process::CommandExt::creation_flags(command, console.suspended());
            let mut child = command.spawn()?;
            match ProcessTree::run(child.id(), child.as_handle(), on_drop) {
                Ok(tree) => Ok((child, tree)),
                Err(e) => {
                    // It never ran, and `std` does not kill it when it is dropped.
                    let _ = child.kill();
                    let _ = child.wait();
                    Err(e)
                }
            }
        }
    }

    #[cfg(unix)]
    fn of(pid: Option<u32>, on_drop: OnDrop) -> ProcessTree {
        ProcessTree {
            inner: Arc::new(Inner {
                killed: AtomicBool::new(false),
                on_drop,
                group: pid.and_then(group_of),
            }),
        }
    }

    /// Puts `program`, started suspended, in its jobs, and lets it run.
    #[cfg(windows)]
    fn run(pid: u32, program: BorrowedHandle<'_>, on_drop: OnDrop) -> io::Result<ProcessTree> {
        let jobs = Jobs::of(program, on_drop).ok();
        let by_id = ById {
            pid,
            _held: program.try_clone_to_owned()?,
            taskkill,
        };
        process_wrap::tokio::resume_process(program)?;
        Ok(ProcessTree {
            inner: Arc::new(Inner {
                killed: AtomicBool::new(false),
                by_id: Mutex::new(Some(by_id)),
                jobs,
            }),
        })
    }

    /// Stops what is left of the program and everything it started, without waiting.
    pub fn kill(&self) {
        self.inner.kill();
    }

    /// Whether it was stopped by us. Whoever reads the program's exit code asks this too: on
    /// Windows one ended with its job has the code 0, as one that finished well.
    pub fn killed(&self) -> bool {
        self.inner.killed.load(Ordering::SeqCst)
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
            tokio::time::sleep(POLL).await;
        }
    }

    /// Stops the tree and waits until it is gone: the program, `child`, which is ours to reap,
    /// and then every other process it started (at most [`STOP_WAIT`] for those), which nobody
    /// waits for otherwise.
    pub async fn stop(&self, child: &mut Child) {
        if !matches!(child.try_wait(), Ok(None)) {
            self.inner.program_ended();
        }
        self.kill();
        let _ = child.kill().await;
        // What it started while it was being killed.
        self.kill();
        self.wait_gone(STOP_WAIT).await;
    }

    /// [`ProcessTree::stop`] for a program started with [`ProcessTree::spawn_sync`], waiting on
    /// the calling thread: the program is reaped (at most [`STOP_WAIT`] for the program and the
    /// rest together). Never touches the program's outputs.
    pub fn stop_sync(&self, child: &mut std::process::Child) {
        if !matches!(child.try_wait(), Ok(None)) {
            self.inner.program_ended();
        }
        self.kill();
        let _ = child.kill();
        let deadline = Instant::now() + STOP_WAIT;
        while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        // What it started while it was being killed.
        self.kill();
        while self.alive() && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
    }
}

impl Inner {
    /// The program was seen to end: its id says nothing any more, not even of what it started.
    fn program_ended(&self) {
        #[cfg(windows)]
        drop(self.by_id.lock().expect("lock poisoned").take());
    }

    #[cfg(windows)]
    fn kill_by_id(&self) {
        let program = self.by_id.lock().expect("lock poisoned").take();
        if let Some(program) = program {
            (program.taskkill)(program.pid);
        }
    }

    /// Only processes still in the tree: never by an id that may be another program's by now.
    fn kill(&self) {
        // Before anything ends, so it is known by whoever then sees the program's exit.
        self.killed.store(true, Ordering::SeqCst);
        #[cfg(unix)]
        if let Some(group) = self.group
            && self.alive()
        {
            // A group with a process in it keeps its id: it cannot be someone else's.
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        #[cfg(windows)]
        match &self.jobs {
            Some(jobs) => {
                jobs.note_processes();
                let ends = jobs.ends.lock().expect("lock poisoned").take();
                // Closing it, at the end of this block, ends whatever is still in it, also with
                // `OnDrop::Leave` and also a process whose parent is gone. Were Windows to refuse
                // the limit, closing it would end nothing.
                if let Some(job) = ends
                    && job.set_extended_limit_info(&kill_on_close()).is_err()
                {
                    self.kill_by_id();
                }
            }
            // No job: the program's tree, by its id.
            None => self.kill_by_id(),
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
            self.jobs.as_ref().is_some_and(Jobs::alive)
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // On Windows closing the job (dropped with `self`) ends what is in it if its limit says
        // so; with no job, the program's own `kill_on_drop` is all there is, since its id may
        // already be reused.
        #[cfg(unix)]
        match self.on_drop {
            OnDrop::Stop => self.kill(),
            OnDrop::Leave => {}
        }
    }
}

/// The process group the program leads (`process_group(0)`): its id is the group's.
#[cfg(unix)]
fn group_of(pid: u32) -> Option<rustix::process::Pid> {
    i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
}

/// `taskkill /F /T` on this process and everything it started.
#[cfg(windows)]
fn taskkill(pid: u32) {
    use std::os::windows::process::CommandExt;
    let system = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let _ = std::process::Command::new(system.join("System32").join("taskkill.exe"))
        .args(["/PID", &pid.to_string(), "/T", "/F"])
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
    #[cfg(windows)]
    use tokio::io::AsyncReadExt as _;

    thread_local! {
        /// How long the thread that starts a program takes to get to its jobs.
        pub(super) static LATE: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
        /// The ids that would have been stopped by [`taskkill`].
        #[cfg(windows)]
        static STOPPED_BY_ID: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// A program is not let run until it is in its jobs, however long that takes: a child it
    /// starts at once is in them too, and is stopped with it (SDB-810).
    #[cfg(windows)]
    #[tokio::test]
    async fn a_child_started_at_once_does_not_escape_the_jobs() {
        for on_drop in [OnDrop::Stop, OnDrop::Leave] {
            LATE.set(Duration::from_secs(1));
            let mut command = Command::new("cmd");
            command.raw_arg("/d /c ping -n 15 127.0.0.1");
            command.stdin(Stdio::null()).stdout(Stdio::piped());
            let (mut child, tree) =
                ProcessTree::spawn_with(&mut command, Console::Hidden, on_drop).unwrap();
            LATE.set(Duration::ZERO);
            assert!(tree.inner.jobs.is_some(), "jobs for the program");
            // The child writes: it has started. What it writes to closes when it ends.
            let mut written = child.stdout.take().unwrap();
            written.read_u8().await.unwrap();
            let started = Instant::now();
            tree.stop(&mut child).await;
            // It would wait as long for a child in one job only.
            assert!(started.elapsed() < STOP_WAIT, "{:?}", started.elapsed());
            let mut rest = Vec::new();
            let closed = written.read_to_end(&mut rest);
            let closed = tokio::time::timeout(Duration::from_secs(3), closed).await;
            assert!(closed.is_ok(), "{on_drop:?}: the child outlived the stop");
        }
    }

    /// Windows refused the jobs: the program is stopped by its id once, while it is ours, and
    /// never once it is gone, when the id may be another program's (SDB-810).
    #[cfg(windows)]
    #[tokio::test]
    async fn with_no_job_an_id_is_never_used_once_its_program_is_gone() {
        let start = |line: &str| {
            let mut command = Command::new("cmd");
            command
                .raw_arg(line)
                .stdin(Stdio::null())
                .stdout(Stdio::null());
            // Letting go of these jobs ends nothing: the program goes on.
            let (child, mut tree) =
                ProcessTree::spawn_with(&mut command, Console::Hidden, OnDrop::Leave).unwrap();
            let inner = Arc::get_mut(&mut tree.inner).unwrap();
            inner.jobs = None;
            inner.by_id.get_mut().unwrap().as_mut().unwrap().taskkill =
                |pid| STOPPED_BY_ID.with_borrow_mut(|ids| ids.push(pid));
            (child, tree)
        };
        let (mut child, tree) = start("/d /c exit 0");
        child.wait().await.unwrap();
        tree.stop(&mut child).await;
        assert_eq!(STOPPED_BY_ID.take(), Vec::<u32>::new());
        assert!(tree.killed());
        let (mut child, tree) = start("/d /c ping -n 4 127.0.0.1 >nul");
        let pid = child.id().unwrap();
        tree.stop(&mut child).await;
        tree.kill();
        assert_eq!(STOPPED_BY_ID.take(), [pid]);
    }

    /// A job counts no process that is ending, which still has its ports for a moment (SDB-810):
    /// a stop waits until each one has ended. The program is gone here, so nothing else takes
    /// the time that hides it.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_stop_waits_until_the_last_process_has_ended_and_not_only_left_its_job() {
        use winsafe::{HPROCESS, co};
        for _ in 0..10 {
            let mut command = Command::new("cmd");
            command.raw_arg("/d /c start /b ping -n 15 127.0.0.1");
            command.stdin(Stdio::null()).stdout(Stdio::piped());
            let (mut child, tree) = ProcessTree::spawn(&mut command, Console::Hidden).unwrap();
            let mut written = child.stdout.take().unwrap();
            written.read_u8().await.unwrap();
            child.wait().await.unwrap();
            let left = tree
                .inner
                .jobs
                .as_ref()
                .unwrap()
                .all
                .query_process_id_list();
            let left = left.unwrap();
            assert!(!left.is_empty(), "the child goes on without its parent");
            tree.stop(&mut child).await;
            for id in left {
                // One that cannot be opened is gone.
                let ended = HPROCESS::OpenProcess(co::PROCESS::SYNCHRONIZE, false, id as u32)
                    .map_or(true, |process| {
                        process.WaitForSingleObject(Some(0)) == Ok(co::WAIT::OBJECT_0)
                    });
                assert!(ended, "a process was still ending");
            }
        }
    }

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

    /// Whether [`parent_with_child`]'s child is in the job that says who is left. It is looked for
    /// by its program and never counted: the console's process (`conhost`) is in the job too.
    #[cfg(windows)]
    fn ping_is_in_the_job(tree: &ProcessTree) -> bool {
        use winsafe::{HPROCESS, co};
        let job = &tree.inner.jobs.as_ref().expect("a job for the program").all;
        let ids = job.query_process_id_list().unwrap();
        ids.into_iter().any(|id| {
            let access = co::PROCESS::QUERY_LIMITED_INFORMATION;
            HPROCESS::OpenProcess(access, false, id as u32)
                .and_then(|process| process.QueryFullProcessImageName(co::PROCESS_NAME::WIN32))
                .is_ok_and(|path| path.to_ascii_lowercase().ends_with("\\ping.exe"))
        })
    }

    /// The synchronous entry point (a secret's command) puts the program in a tree too, and a
    /// stop on the calling thread leaves none of it.
    #[test]
    fn a_synchronous_tree_is_stopped_to_the_last_process() {
        #[cfg(windows)]
        let mut command = {
            use std::os::windows::process::CommandExt;
            let mut command = std::process::Command::new("cmd");
            command.raw_arg("/d /c ping -n 60 127.0.0.1 >nul");
            command
        };
        #[cfg(unix)]
        let mut command = {
            let mut command = std::process::Command::new("sh");
            command.args(["-c", "sleep 60; true"]);
            command
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (mut child, tree) =
            ProcessTree::spawn_sync(&mut command, Console::Hidden, OnDrop::Leave).unwrap();
        #[cfg(windows)]
        assert!(tree.inner.jobs.is_some(), "the program is in a job");
        assert!(tree.alive());
        let started = Instant::now();
        tree.stop_sync(&mut child);
        assert!(!tree.alive(), "a process of the tree outlived the stop");
        assert!(
            matches!(child.try_wait(), Ok(Some(_))),
            "the program was reaped"
        );
        assert!(started.elapsed() < STOP_WAIT, "{:?}", started.elapsed());
    }

    /// `taskkill` ends a process with the code 1; a job that is closed, with 0. By their ids,
    /// `taskkill` ended other programs that had been given them since (SDB-807).
    #[cfg(windows)]
    #[tokio::test]
    async fn a_tree_is_stopped_through_its_job_and_not_by_the_ids_in_it() {
        for on_drop in [OnDrop::Stop, OnDrop::Leave] {
            let mut command = Command::new("cmd");
            command.raw_arg("/d /c ping -n 60 127.0.0.1 >nul");
            command.stdin(Stdio::null()).stdout(Stdio::null());
            let (mut child, tree) =
                ProcessTree::spawn_with(&mut command, Console::Hidden, on_drop).unwrap();
            assert!(!tree.killed());
            tree.kill();
            assert!(tree.killed(), "its code alone says that it finished well");
            let status = tokio::time::timeout(Duration::from_secs(20), child.wait()).await;
            assert_eq!(status.expect("it was stopped").unwrap().code(), Some(0));
            tree.wait_gone(Duration::from_secs(10)).await;
            assert!(!tree.alive(), "a process of the tree outlived the stop");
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
            Console::Hidden,
        )
        .unwrap();
        assert!(tree.alive());
        #[cfg(windows)]
        {
            // Until the grandchild has attached to the console it inherits, killing its parent
            // takes that console away and the grandchild dies while starting (SDB-264). Wait for
            // its first line, written once it has started.
            let waited = Instant::now();
            while !std::fs::metadata(&ready).is_ok_and(|m| m.len() > 0) {
                assert!(
                    waited.elapsed() < Duration::from_secs(20),
                    "the grandchild has started"
                );
                tokio::time::sleep(POLL).await;
            }
            // `ping` started by `cmd` is in the job without being put there.
            assert!(ping_is_in_the_job(&tree), "the grandchild is in the job");
        }
        #[cfg(unix)]
        tokio::time::sleep(Duration::from_millis(200)).await;
        // The parent alone ends (a program that exited on its own): its child is still the
        // tree's.
        child.kill().await.unwrap();
        assert!(tree.alive(), "the orphaned grandchild is still in the tree");
        #[cfg(windows)]
        assert!(ping_is_in_the_job(&tree), "and it is not only the console");
        tree.kill();
        tree.wait_gone(Duration::from_secs(10)).await;
        assert!(!tree.alive(), "a process of the tree outlived the wait");
        let _ = std::fs::remove_dir_all(dir);
    }
}
