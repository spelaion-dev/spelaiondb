//! A program we start and every process it starts in turn, stopped together. The AWS CLI starts
//! the Session Manager plugin (ADR-050), a hop's command (ADR-007's `ProxyCommand`) runs through
//! a shell that starts `ssh -W`, `cloudflared` or `aws ssm`, and `kubectl` may start credential
//! plugins (ADR-015): killing only the program we started would leave those running, holding
//! ports and sessions open.
//!
//! On Unix the program leads its own process group; on Windows it is put in a job object that
//! ends every process still in it when it is closed. Both through safe APIs: nothing here needs
//! `unsafe`.
//!
//! **Nothing is stopped by an id that may be another program's by then** (SDB-814). On Unix a
//! group is stopped by its id, the program's, which the system may give away once the program is
//! reaped and its group is empty: it is stopped only while the program is not reaped, and whoever
//! may still stop the tree waits with [`ProcessTree::ended`], which does not reap it, or with
//! [`ProcessTree::wait`] when nothing is to be stopped after it. When Windows refuses a job, only
//! the program itself is stopped, and what it started is left running: the only ways to that are
//! its id and its parent's, and neither is safe.
//!
//! On Windows a program starts suspended and runs once it is in its job (SDB-810): one that ran
//! before could start a child that no stop would ever reach.
//!
//! A job counts no process that is ending, though it may hold its ports a moment more. So a stop
//! notes the processes of a job before it closes it, and waits until each one has ended.
//!
//! A job is stopped by closing it, never by the ids of the processes in it (SDB-807). Only the
//! program's id is kept for us while we hold it; the others', such as that of the console Windows
//! starts for each program, may be another program's by the time they are used.
//!
//! Tunnels start their programs with [`ProcessTree::spawn`] (tokio); a secret's command, run from
//! synchronous code, with [`ProcessTree::spawn_sync`] and [`ProcessTree::stop_sync`].

use std::cell::RefCell;
use std::io;
#[cfg(windows)]
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, OwnedHandle};
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, Instant};

use tokio::process::{Child, Command};
use tokio::task::JoinHandle;

/// How long [`ProcessTree::stop`] waits for the processes to be gone once they are killed.
pub const STOP_WAIT: Duration = Duration::from_secs(5);

/// How long the output of a program that was stopped is waited for: all it wrote is there already.
const OUTPUT_WAIT: Duration = Duration::from_secs(1);

/// How often [`ProcessTree::wait_gone`] and [`ProcessTree::stop_sync`] look again.
const POLL: Duration = Duration::from_millis(10);

/// How often a program that could not be ended is looked at, to reap it once it ends.
#[cfg(unix)]
const REAP_POLL: Duration = Duration::from_secs(1);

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

/// Every program a thread waits for ([`ProcessTree::spawn_sync`]): nothing else can reach them.
static WAITED: LazyLock<WaitedPrograms> = LazyLock::new(WaitedPrograms::default);

thread_local! {
    /// Whose work this thread does now ([`WaitedPrograms::run`]).
    static WORK: RefCell<Option<WaitedPrograms>> = const { RefCell::new(None) };
}

/// The programs that one piece of synchronous work starts and waits for (a connection's secrets,
/// each with its command), so whoever no longer wants its result stops them: a thread that waits
/// cannot be stopped itself (SDB-855). Clones are the same work.
#[derive(Clone, Default)]
pub struct WaitedPrograms {
    waited: Arc<Mutex<Waited>>,
}

#[derive(Default)]
struct Waited {
    trees: Vec<Weak<Inner>>,
    /// How many are starting: not in `trees` yet. The lock is not held meanwhile, since a folder
    /// of the `PATH` that does not answer keeps one there without end (SDB-855).
    starting: usize,
    /// No other one starts: nobody wants them any more.
    ended: bool,
}

/// A program that is starting, counted in [`Waited::starting`] until it is dropped.
struct Starting(WaitedPrograms);

impl Starting {
    /// It started: it is known from now on. Whether it may go on.
    fn started(self, tree: &ProcessTree) -> bool {
        let mut waited = self.0.lock();
        waited.trees.retain(|tree| tree.strong_count() > 0);
        waited.trees.push(Arc::downgrade(&tree.inner));
        !waited.ended
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        self.0.lock().starting -= 1;
    }
}

impl WaitedPrograms {
    fn lock(&self) -> std::sync::MutexGuard<'_, Waited> {
        self.waited.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Does `work` on this thread: the programs it starts with [`ProcessTree::spawn_sync`] are
    /// stopped by [`WaitedPrograms::stop`].
    pub fn run<T>(&self, work: impl FnOnce() -> T) -> T {
        /// Puts back what the thread did before, also after a panic: threads are used again.
        struct Before(Option<WaitedPrograms>);
        impl Drop for Before {
            fn drop(&mut self) {
                WORK.set(self.0.take());
            }
        }
        let _before = Before(WORK.replace(Some(self.clone())));
        work()
    }

    /// Stops the programs that run, with what each started, and lets no other start. Without
    /// waiting: the thread that waits for each one sees it end. One that is starting is stopped by
    /// that thread as soon as it has started.
    pub fn stop(&self) {
        for tree in self.end() {
            tree.kill();
        }
    }

    fn end(&self) -> Vec<ProcessTree> {
        let mut waited = self.lock();
        waited.ended = true;
        let trees = waited.trees.iter().filter_map(Weak::upgrade);
        trees.map(|inner| ProcessTree { inner }).collect()
    }

    /// [`WaitedPrograms::stop`], and waits at most `bound` until nothing of them is left.
    async fn stop_and_wait(&self, bound: Duration) {
        let deadline = tokio::time::Instant::now() + bound;
        self.stop();
        while self.lock().starting > 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(POLL).await;
        }
        for tree in self.end() {
            tree.kill();
            tree.wait_gone(deadline.saturating_duration_since(tokio::time::Instant::now()))
                .await;
        }
    }

    fn starting(&self) -> io::Result<Starting> {
        let mut waited = self.lock();
        if waited.ended {
            return Err(io::Error::other("it was stopped before it started"));
        }
        waited.starting += 1;
        Ok(Starting(self.clone()))
    }
}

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
    /// The program itself, stopped alone when Windows refused a job.
    #[cfg(windows)]
    program: Program,
    /// Held while the program is reaped and while its group is stopped, so that neither happens
    /// in the middle of the other.
    #[cfg(unix)]
    reaping: Mutex<()>,
    /// The program leads its own process group (`process_group(0)`): every process it starts is
    /// in it unless it leaves on purpose, and the group exists while any of them does.
    #[cfg(unix)]
    group: Option<rustix::process::Pid>,
    /// The jobs the program is put in before it runs, so whatever it starts is in them too.
    /// `None` if Windows refused them (a parent job that forbids it): only the program is stopped
    /// and waited for then.
    #[cfg(windows)]
    jobs: Option<Jobs>,
}

/// The program, by its id.
#[cfg(windows)]
struct Program {
    pid: u32,
    /// While this is open Windows gives the id to no other program, even once this one ended.
    _held: OwnedHandle,
}

#[cfg(windows)]
impl Program {
    /// Stops it and nothing it started. One that ended is left as it is.
    fn stop(&self) {
        use winsafe::{HPROCESS, co};
        if let Ok(program) = HPROCESS::OpenProcess(co::PROCESS::TERMINATE, false, self.pid) {
            let _ = program.TerminateProcess(1);
        }
    }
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
    /// also killed when it is dropped, and on Unix reaped: drop the tree before it, or what the
    /// program started is left. On Windows `console` replaces the command's own creation flags.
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
    /// [`ProcessTree::end_waited`] and the [`WaitedPrograms`] of the thread's work stop it too, for
    /// as long as a clone of its tree is held.
    pub fn spawn_sync(
        command: &mut std::process::Command,
        console: Console,
        on_drop: OnDrop,
    ) -> io::Result<(std::process::Child, ProcessTree)> {
        // Counted while it starts: none starts unseen by whoever stops them.
        let everyone = WAITED.starting()?;
        let work = WORK.with_borrow(|work| work.as_ref().map(WaitedPrograms::starting));
        let work = work.transpose()?;
        let (child, tree) = ProcessTree::start_sync(command, console, on_drop)?;
        let wanted = everyone.started(&tree);
        if !work.is_none_or(|work| work.started(&tree)) || !wanted {
            tree.stop_sync(child);
            return Err(io::Error::other("it was stopped while it started"));
        }
        Ok((child, tree))
    }

    /// Stops every program that a thread of this one waits for (a secret's command), with what
    /// each started, and lets no other start: for whoever is about to end this program, which
    /// would leave them running and without their time limit (SDB-830).
    pub async fn end_waited() {
        WAITED.stop_and_wait(STOP_WAIT).await;
    }

    fn start_sync(
        command: &mut std::process::Command,
        console: Console,
        on_drop: OnDrop,
    ) -> io::Result<(std::process::Child, ProcessTree)> {
        #[cfg(test)]
        tests::LATE.with(|late| std::thread::sleep(late.get()));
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
                reaping: Mutex::new(()),
                group: pid.and_then(group_of),
            }),
        }
    }

    /// Puts `program`, started suspended, in its jobs, and lets it run.
    #[cfg(windows)]
    fn run(pid: u32, program: BorrowedHandle<'_>, on_drop: OnDrop) -> io::Result<ProcessTree> {
        let jobs = Jobs::of(program, on_drop).ok();
        let held = Program {
            pid,
            _held: program.try_clone_to_owned()?,
        };
        process_wrap::tokio::resume_process(program)?;
        Ok(ProcessTree {
            inner: Arc::new(Inner {
                killed: AtomicBool::new(false),
                program: held,
                jobs,
            }),
        })
    }

    /// Stops what is left of the program and everything it started, without waiting. On Unix only
    /// while the program is not reaped: after that its id may be another program's.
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

    /// Waits until the program, `child`, has ended. On Unix it is not reaped, so its id is still
    /// its own and what it left can be stopped.
    pub async fn ended(&self, child: &mut Child) {
        #[cfg(windows)]
        let _ = child.wait().await;
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            let _ = child;
            // Asked for before looking, so an end in between is not missed.
            let mut ends = signal(SignalKind::child()).ok();
            while self.inner.running() {
                match &mut ends {
                    Some(ends) => drop(ends.recv().await),
                    None => tokio::time::sleep(POLL).await,
                }
            }
        }
    }

    /// Waits for the program, `child`, and gives how it ended. What it left is not stopped by
    /// anything after this on Unix: whoever may stop it waits with [`ProcessTree::ended`].
    pub async fn wait(&self, child: &mut Child) -> io::Result<ExitStatus> {
        self.ended(child).await;
        #[cfg(unix)]
        {
            let _reaping = self.inner.reaping.lock().expect("lock poisoned");
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
        }
        child.wait().await
    }

    /// Stops the tree and waits until it is gone: the program, `child`, which is ours to reap,
    /// and then every other process it started, which nobody waits for otherwise. At most
    /// [`STOP_WAIT`] for all of them: one that runs as another user (`sudo`) is not ours to end, and
    /// it is left. On Unix `child` must not be reaped yet, or what it left is not stopped.
    ///
    /// Whether nothing of it is left: `false` too when Windows refused a job, which leaves no way
    /// to know what the program started.
    pub async fn stop(&self, child: &mut Child) -> bool {
        let deadline = tokio::time::Instant::now() + STOP_WAIT;
        self.kill();
        if !refused() {
            let _ = child.start_kill();
        }
        let _ = tokio::time::timeout_at(deadline, self.ended(child)).await;
        // What it started while it was being killed, before the program is reaped.
        self.kill();
        let _ = tokio::time::timeout_at(deadline, self.wait(child)).await;
        self.wait_gone(deadline.saturating_duration_since(tokio::time::Instant::now()))
            .await;
        self.inner.known_gone()
    }

    /// Stops a tree whose program closed its output, which is how most of them end: it is let
    /// end on its own first, so that it says why, but one that goes on is not waited for beyond
    /// [`STOP_WAIT`] (SDB-818).
    pub async fn stop_closed(&self, child: &mut Child) {
        let _ = tokio::time::timeout(STOP_WAIT, self.ended(child)).await;
        // What the program left behind, before it is reaped (SDB-814).
        self.stop(child).await;
    }

    /// Waits until `reader`, the task that reads an output of a stopped program, has read it all.
    /// Not for ever: what could not be stopped may hold that output open (SDB-818).
    pub async fn output_read(reader: JoinHandle<()>) {
        let reading = reader.abort_handle();
        if tokio::time::timeout(OUTPUT_WAIT, reader).await.is_err() {
            reading.abort();
        }
    }

    /// [`ProcessTree::stop`] for a program started with [`ProcessTree::spawn_sync`], waiting on
    /// the calling thread: the program is reaped (at most [`STOP_WAIT`] for the program and the
    /// rest together). Never touches the program's outputs. One that could not be ended is reaped
    /// once it ends: `std` leaves that to us.
    pub fn stop_sync(&self, mut child: std::process::Child) -> bool {
        self.kill();
        if !refused() {
            let _ = child.kill();
        }
        let deadline = Instant::now() + STOP_WAIT;
        #[cfg(unix)]
        while self.inner.running() && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        #[cfg(windows)]
        while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        // What it started while it was being killed, before the program is reaped.
        self.kill();
        #[cfg(unix)]
        if !self.reap(&mut child) {
            let tree = self.clone();
            // Without a thread for it, it stays unreaped until the app closes.
            let _ = std::thread::Builder::new()
                .name("reap-program".into())
                .spawn(move || {
                    while !tree.reap(&mut child) {
                        std::thread::sleep(REAP_POLL);
                    }
                });
        }
        while self.alive() && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
        self.inner.known_gone()
    }

    /// Reaps the program if it has ended. `false` while it runs.
    #[cfg(unix)]
    fn reap(&self, child: &mut std::process::Child) -> bool {
        let _reaping = self.inner.reaping.lock().expect("lock poisoned");
        !matches!(child.try_wait(), Ok(None))
    }
}

/// Whether a test asks for a system that refuses to end a program.
fn refused() -> bool {
    #[cfg(test)]
    return tests::REFUSED.get();
    #[cfg(not(test))]
    false
}

/// Asks for a system that refuses to end a program, on this thread, or no longer.
#[cfg(test)]
pub(crate) fn refuse_to_end(refuse: bool) {
    tests::REFUSED.set(refuse);
}

impl Inner {
    /// Looks at the program without reaping it: whether it has ended. An error once it was reaped,
    /// when its id is no longer ours.
    #[cfg(unix)]
    fn has_ended(&self) -> io::Result<bool> {
        use rustix::process::{WaitId, WaitIdOptions, waitid};
        let program = self.group.ok_or(io::ErrorKind::NotFound)?;
        let look = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        // macOS has also answered for a program that is only suspended.
        Ok(waitid(WaitId::Pid(program), look)?.is_some_and(|how| !how.stopped() && !how.trapped()))
    }

    #[cfg(unix)]
    fn running(&self) -> bool {
        matches!(self.has_ended(), Ok(false))
    }

    /// Only processes still in the tree: never by an id that may be another program's by now.
    fn kill(&self) {
        // Before anything ends, so it is known by whoever then sees the program's exit.
        self.killed.store(true, Ordering::SeqCst);
        if refused() {
            return;
        }
        #[cfg(unix)]
        {
            let _reaping = self.reaping.lock().expect("lock poisoned");
            if let Some(group) = self.group
                && self.has_ended().is_ok()
            {
                // The program is not reaped, so its id, its group's, cannot be someone else's.
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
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
                    self.program.stop();
                }
            }
            None => self.program.stop(),
        }
    }

    fn alive(&self) -> bool {
        #[cfg(unix)]
        {
            // A process has ended (its sockets closed) before it leaves its group.
            self.group.is_some_and(|group| {
                is_left(rustix::process::test_kill_process_group(group)) && !only_ended(group)
            })
        }
        #[cfg(windows)]
        {
            self.jobs.as_ref().is_some_and(Jobs::alive)
        }
    }

    /// Whether no process of the tree is left, and that can be told.
    fn known_gone(&self) -> bool {
        #[cfg(windows)]
        if self.jobs.is_none() {
            return false;
        }
        !self.alive()
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // On Windows closing the job (dropped with `self`) ends what is in it if its limit says
        // so; with no job, the program's own `kill_on_drop` is all there is.
        #[cfg(unix)]
        match self.on_drop {
            OnDrop::Stop => self.kill(),
            OnDrop::Leave => {}
        }
    }
}

/// What asking a group for a signal says of it. One that may not be sent any (`sudo` runs as
/// another user) is there all the same (SDB-818).
#[cfg(unix)]
fn is_left(asked: rustix::io::Result<()>) -> bool {
    asked != Err(rustix::io::Errno::SRCH)
}

/// Whether every process left in `group` has ended and only waits for its parent to collect it.
/// What a program started belongs to the system's first process once the program is gone, and in a
/// container that is any program, which may never collect it (SDB-855). `false` when it cannot be
/// told: where there is no `/proc`, that first process always does.
#[cfg(unix)]
fn only_ended(group: rustix::process::Pid) -> bool {
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return false;
    };
    let group = group.as_raw_nonzero().to_string();
    let mut found = false;
    for process in processes.flatten() {
        if !process.file_name().as_encoded_bytes()[0].is_ascii_digit() {
            continue;
        }
        // `id (name) state parent group …`: a name may have anything in it, also `)`.
        let Ok(stat) = std::fs::read(process.path().join("stat")) else {
            continue;
        };
        let stat = String::from_utf8_lossy(&stat);
        let Some((_, after)) = stat.rsplit_once(')') else {
            continue;
        };
        let mut fields = after.split_whitespace();
        let (state, of) = (fields.next(), fields.nth(1));
        if of == Some(group.as_str()) {
            if !matches!(state, Some("Z" | "X")) {
                return false;
            }
            found = true;
        }
    }
    found
}

/// The process group the program leads (`process_group(0)`): its id is the group's.
#[cfg(unix)]
fn group_of(pid: u32) -> Option<rustix::process::Pid> {
    i32::try_from(pid)
        .ok()
        .and_then(rustix::process::Pid::from_raw)
}

#[cfg(test)]
mod tests {
    use std::process::Stdio;

    use super::*;
    use tokio::io::AsyncReadExt as _;

    thread_local! {
        /// How long the thread that starts a program takes to get to its jobs.
        pub(super) static LATE: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
        /// Whether the system refuses to end a program, as one that runs as another user.
        pub(super) static REFUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// `sudo` in a network profile's program: the connection waited for it for ever (SDB-814).
    #[tokio::test]
    async fn a_program_that_cannot_be_ended_is_not_waited_for_without_end() {
        #[cfg(windows)]
        let mut command = {
            let mut command = Command::new("ping");
            command.args(["-n", "60", "127.0.0.1"]);
            command
        };
        #[cfg(unix)]
        let mut command = {
            let mut command = Command::new("sleep");
            command.arg("60");
            command
        };
        command.stdin(Stdio::null()).stdout(Stdio::null());
        let (mut child, tree) = ProcessTree::spawn(&mut command, Console::Hidden).unwrap();
        REFUSED.set(true);
        let stopped = tokio::time::timeout(STOP_WAIT * 2, tree.stop(&mut child)).await;
        REFUSED.set(false);
        let stopped = stopped.expect("it was waited for longer than the limit");
        assert!(!stopped, "a stop that ended nothing says so");
        assert!(tree.alive(), "nothing ended it");
        // One that is ours is ended.
        assert!(tree.stop(&mut child).await);
        assert!(!tree.alive(), "a process of the tree outlived the stop");
    }

    /// A program that closes its output and goes on, and something that keeps an output open: both
    /// were waited for without end (SDB-818).
    #[tokio::test]
    async fn a_closed_output_is_no_wait_without_end() {
        let dir = std::env::temp_dir().join(format!("spelaion-closed-{}", std::process::id()));
        let mut command = parent_with_child(&dir);
        command.stdin(Stdio::null()).stdout(Stdio::null());
        let (mut child, tree) = ProcessTree::spawn(&mut command, Console::Hidden).unwrap();
        let stopped = tokio::time::timeout(STOP_WAIT * 2, tree.stop_closed(&mut child)).await;
        assert!(stopped.is_ok(), "a program that goes on was waited for");
        assert!(!tree.alive(), "it was stopped");
        let _ = std::fs::remove_file(&dir);

        let reader = tokio::spawn(std::future::pending());
        let reading = reader.abort_handle();
        let read = ProcessTree::output_read(reader);
        let read = tokio::time::timeout(OUTPUT_WAIT * 5, read).await;
        assert!(read.is_ok(), "an output that never closes was waited for");
        tokio::task::yield_now().await;
        assert!(reading.is_finished(), "nobody reads it any more");
    }

    /// "Not permitted" was taken for "gone", so a `sudo` that went on was said to be stopped.
    #[cfg(unix)]
    #[test]
    fn a_group_that_may_not_be_signalled_is_still_there() {
        use rustix::io::Errno;
        assert!(is_left(Ok(())));
        assert!(is_left(Err(Errno::PERM)));
        assert!(!is_left(Err(Errno::SRCH)));
    }

    /// A synchronous stop that cannot end the program says so, and the program is reaped when it
    /// ends, not when the app does (SDB-818).
    #[cfg(unix)]
    #[test]
    fn a_program_that_outlives_a_synchronous_stop_is_reaped_when_it_ends() {
        let mut command = std::process::Command::new("sleep");
        command.arg("60").stdin(Stdio::null()).stdout(Stdio::null());
        let (child, tree) =
            ProcessTree::spawn_sync(&mut command, Console::Hidden, OnDrop::Leave).unwrap();
        REFUSED.set(true);
        let stopped = tree.stop_sync(child);
        REFUSED.set(false);
        assert!(!stopped && tree.alive(), "nothing ended it");
        tree.kill();
        let killed = Instant::now();
        while tree.inner.has_ended().is_ok() {
            assert!(killed.elapsed() < REAP_POLL * 10, "it was never reaped");
            std::thread::sleep(POLL);
        }
    }

    /// A program that is only suspended has not ended, whatever the system answers about it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_suspended_program_has_not_ended() {
        use rustix::process::{Signal, kill_process_group};
        let mut command = Command::new("sleep");
        command.arg("60").stdin(Stdio::null()).stdout(Stdio::null());
        let (mut child, tree) = ProcessTree::spawn(&mut command, Console::Hidden).unwrap();
        kill_process_group(tree.inner.group.unwrap(), Signal::STOP).unwrap();
        let ended = tokio::time::timeout(Duration::from_millis(500), tree.ended(&mut child));
        assert!(ended.await.is_err(), "a suspended program counted as ended");
        assert!(
            tree.stop(&mut child).await,
            "a suspended program is stopped"
        );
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

    /// Windows refused the jobs: only the program is stopped. What it started could be found only
    /// by ids that may be another program's by then, so it goes on (SDB-814).
    #[cfg(windows)]
    #[tokio::test]
    async fn with_no_job_only_the_program_is_stopped() {
        let mut command = Command::new("cmd");
        command
            .raw_arg("/d /c ping -n 4 127.0.0.1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        // Letting go of these jobs ends nothing: the program goes on.
        let (mut child, mut tree) =
            ProcessTree::spawn_with(&mut command, Console::Hidden, OnDrop::Leave).unwrap();
        Arc::get_mut(&mut tree.inner).unwrap().jobs = None;
        let mut output = child.stdout.take().unwrap();
        // The program's child writes: it has started.
        output.read_u8().await.unwrap();
        // Another holder of the tree, which has no `child` to stop it by.
        tree.kill();
        let status = tokio::time::timeout(Duration::from_secs(20), child.wait()).await;
        assert_eq!(status.expect("it was stopped").unwrap().code(), Some(1));
        let stopped = tree.stop(&mut child).await;
        assert!(
            !stopped,
            "what it started may be left, and nothing can tell"
        );
        let mut rest = Vec::new();
        output.read_to_end(&mut rest).await.unwrap();
        let rest = String::from_utf8_lossy(&rest);
        // Its last lines, some seconds later: nothing but the numbers is the same everywhere.
        assert!(rest.contains("(0%"), "it was looked for by an id: {rest}");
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

    /// A program that leaves another running, which writes a line at once and one more after two
    /// seconds: the second says that it was let live, without asking for it by its id.
    #[cfg(unix)]
    fn leaves_another() -> std::process::Command {
        let mut command = std::process::Command::new("sh");
        command
            .args(["-c", "(echo started; sleep 2; echo late) &"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        command
    }

    /// A program that ended on its own is waited for without giving its id away, so what it left
    /// is stopped; also by a drop, when the tree goes before the program (SDB-814).
    #[cfg(unix)]
    #[tokio::test]
    async fn what_an_ended_program_left_is_stopped_before_it_is_reaped() {
        for dropped in [false, true] {
            let mut command = Command::from(leaves_another());
            let (mut child, tree) = ProcessTree::spawn(&mut command, Console::Hidden).unwrap();
            let mut output = child.stdout.take().unwrap();
            let mut first = [0; 8];
            output.read_exact(&mut first).await.unwrap();
            assert_eq!(&first, b"started\n");
            tree.ended(&mut child).await;
            assert!(
                tree.inner.has_ended().unwrap(),
                "it ended and is not reaped"
            );
            if dropped {
                drop(tree);
            } else {
                tree.stop(&mut child).await;
                assert!(tree.inner.has_ended().is_err(), "the stop reaps it");
                assert!(!tree.alive(), "a process of the tree outlived the stop");
            }
            let mut rest = String::new();
            output.read_to_string(&mut rest).await.unwrap();
            assert_eq!(rest, "", "what it left went on");
        }
    }

    /// Once the program is reaped its id, its group's, may be another program's: whoever has it
    /// is let live, whatever asks for the stop (SDB-814). Here it is what the program left.
    #[cfg(unix)]
    #[tokio::test]
    async fn nothing_is_stopped_by_the_id_of_a_program_already_reaped() {
        use std::io::Read as _;
        let mut written = String::new();
        let (mut child, tree) =
            ProcessTree::spawn_sync(&mut leaves_another(), Console::Hidden, OnDrop::Stop).unwrap();
        child.wait().unwrap();
        let mut output = child.stdout.take().unwrap();
        tree.kill();
        tree.stop_sync(child);
        drop(tree);
        output.read_to_string(&mut written).unwrap();
        assert_eq!(written, "started\nlate\n", "it was stopped by the id");

        written.clear();
        let mut command = Command::from(leaves_another());
        let (mut child, tree) = ProcessTree::spawn(&mut command, Console::Hidden).unwrap();
        let mut output = child.stdout.take().unwrap();
        child.wait().await.unwrap();
        tree.stop(&mut child).await;
        drop(tree);
        output.read_to_string(&mut written).await.unwrap();
        assert_eq!(written, "started\nlate\n", "it was stopped by the id");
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
        let (child, tree) =
            ProcessTree::spawn_sync(&mut command, Console::Hidden, OnDrop::Leave).unwrap();
        #[cfg(windows)]
        assert!(tree.inner.jobs.is_some(), "the program is in a job");
        assert!(tree.alive());
        let started = Instant::now();
        assert!(tree.stop_sync(child), "a process outlived the stop");
        #[cfg(unix)]
        assert!(tree.inner.has_ended().is_err(), "the program was reaped");
        assert!(started.elapsed() < STOP_WAIT, "{:?}", started.elapsed());
    }

    /// A program that goes on for a minute, for synchronous code.
    fn goes_on() -> std::process::Command {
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
        command
    }

    fn start(
        command: &mut std::process::Command,
    ) -> io::Result<(std::process::Child, ProcessTree)> {
        ProcessTree::spawn_sync(command, Console::Hidden, OnDrop::Leave)
    }

    /// What a piece of work waits for is stopped and no more starts, and nobody else's is
    /// (SDB-855).
    #[test]
    fn the_programs_of_one_work_are_stopped_and_no_others() {
        let programs = WaitedPrograms::default();
        let (other, others) = start(&mut goes_on()).unwrap();
        let (mut child, tree) = programs.run(|| start(&mut goes_on())).unwrap();
        programs.stop();
        child.wait().unwrap();
        assert!(tree.killed() && !others.killed());
        assert!(programs.run(|| start(&mut goes_on())).is_err(), "one more");
        // The thread is nobody's again, also after a panic.
        let panicked = std::panic::catch_unwind(|| programs.run(|| panic!("on purpose")));
        assert!(panicked.is_err());
        let (another, tree) = start(&mut goes_on()).unwrap();
        assert!(tree.stop_sync(another) && others.stop_sync(other));
    }

    /// A folder of the `PATH` that does not answer holds the start of one program: the others
    /// start all the same, and whoever stops them does not wait for it (SDB-855).
    #[tokio::test]
    async fn a_program_slow_to_start_holds_no_other() {
        let programs = WaitedPrograms::default();
        let slow = programs.clone();
        let starts = std::thread::spawn(move || {
            LATE.set(Duration::from_secs(3));
            slow.run(|| start(&mut goes_on())).map(|_| ())
        });
        let asked = Instant::now();
        while programs.lock().starting == 0 {
            assert!(asked.elapsed() < Duration::from_secs(2), "it never began");
            std::thread::sleep(POLL);
        }
        let asked = Instant::now();
        let (child, tree) = start(&mut goes_on()).unwrap();
        assert!(
            asked.elapsed() < Duration::from_secs(2),
            "{:?}",
            asked.elapsed()
        );
        assert!(tree.stop_sync(child));
        // It is given time to start, and to be stopped, but not without end.
        let asked = Instant::now();
        programs.stop_and_wait(Duration::from_millis(200)).await;
        assert!(
            asked.elapsed() < Duration::from_secs(1),
            "{:?}",
            asked.elapsed()
        );
        assert!(!starts.is_finished());
        programs.stop_and_wait(STOP_WAIT * 2).await;
        assert_eq!(programs.lock().starting, 0);
        assert!(starts.join().unwrap().is_err(), "it went on");
    }

    /// In a container nobody may collect what a stopped program leaves behind: it has ended all
    /// the same, and was waited for until the limit (SDB-855). Here it is this program's to
    /// collect, which does not.
    #[cfg(target_os = "linux")]
    #[test]
    fn what_ended_and_nobody_collects_is_not_waited_for() {
        rustix::process::set_child_subreaper(Some(rustix::process::getpid())).unwrap();
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "sleep 60 & sleep 60; true"]);
        command.stdin(Stdio::null()).stdout(Stdio::null());
        let (child, tree) = start(&mut command).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(tree.alive());
        let started = Instant::now();
        let stopped = tree.stop_sync(child);
        rustix::process::set_child_subreaper(None).unwrap();
        let group = tree.inner.group.unwrap();
        assert!(
            is_left(rustix::process::test_kill_process_group(group)),
            "they were collected, so this shows nothing"
        );
        assert!(stopped, "they had ended");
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
        child.start_kill().unwrap();
        tree.ended(&mut child).await;
        assert!(tree.alive(), "the orphaned grandchild is still in the tree");
        #[cfg(windows)]
        assert!(ping_is_in_the_job(&tree), "and it is not only the console");
        // On Unix the parent is in its group until it is reaped, which this does.
        tree.stop(&mut child).await;
        assert!(!tree.alive(), "a process of the tree outlived the stop");
        let _ = std::fs::remove_dir_all(dir);
    }
}
