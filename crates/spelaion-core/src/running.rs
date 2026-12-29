//! Whether other copies of this same installed program run (SDB-806). An update replaces the
//! program of all of them, and on Windows its installer closes them without asking: it installs
//! only when there is one.
//!
//! [`crate::instance`] keeps one app per personal folder, so another copy is one of another
//! folder (`SPELAION_USER_DIR`), or one that could not hand over to the first. That is why this
//! goes by the program and not by the folder: the installer closes whatever runs the file it
//! replaces.

use std::fs::{File, TryLockError};
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sha2::{Digest, Sha256};

/// How often a copy that could not share the lock tries again (SDB-809).
const TRIES_EVERY: Duration = Duration::from_millis(200);

/// This copy, which counts for the others until this goes, or the program ends however it ends.
pub struct Running(Arc<Lock>);

struct Lock {
    file: File,
    count: Mutex<Count>,
}

/// Where this copy is with the lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Count {
    /// It shares the lock, or its disk has no locks to share.
    Settled,
    /// Another copy had the lock for itself: this one does not count yet, and keeps trying.
    Waiting,
    /// It has the lock for itself.
    Alone,
    /// It ends, and never counts again.
    Gone,
}

impl Lock {
    fn count(&self) -> MutexGuard<'_, Count> {
        self.count.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Shares the lock with the other copies, or waits for its turn.
    fn share(&self) -> io::Result<Count> {
        match self.file.try_lock_shared() {
            Ok(()) => Ok(Count::Settled),
            Err(TryLockError::WouldBlock) => Ok(Count::Waiting),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// Shares the lock, trying behind until it has it when another copy keeps it for itself.
    fn settle(self: &Arc<Self>, count: &mut Count) -> io::Result<()> {
        // The thread of an earlier try goes on while this copy is still waiting.
        let trying = *count == Count::Waiting;
        let shared = self.share();
        *count = *shared.as_ref().unwrap_or(&Count::Settled);
        if !trying && *count == Count::Waiting {
            let lock = Arc::clone(self);
            std::thread::Builder::new()
                .name("running-copies".into())
                .spawn(move || lock.keep_trying())?;
        }
        shared.map(drop)
    }

    fn keep_trying(&self) {
        loop {
            std::thread::sleep(TRIES_EVERY);
            let mut count = self.count();
            if *count != Count::Waiting {
                return;
            }
            *count = self.share().unwrap_or(Count::Settled);
        }
    }
}

impl Running {
    /// Counts this copy of `program`. `shared` is a folder of the system's user, the same for
    /// every personal folder. One that starts while another is [`Alone`] counts as soon as that
    /// one no longer is.
    pub fn new(shared: &Path, program: &Path) -> io::Result<Self> {
        // One name for one file, however it was started.
        let program = std::fs::canonicalize(program)?;
        let name = Sha256::digest(program.as_os_str().as_encoded_bytes());
        let name: String = name[..8].iter().map(|byte| format!("{byte:02x}")).collect();
        std::fs::create_dir_all(shared)?;
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(shared.join(format!("running-{name}.lock")))?;
        let lock = Arc::new(Lock {
            file,
            count: Mutex::new(Count::Settled),
        });
        lock.settle(&mut lock.count())?;
        Ok(Self(lock))
    }

    /// `None` when another copy runs, or when this one is already [`Alone`]. A disk whose locks
    /// fail cannot tell, and is not a reason to have no update ever.
    pub fn alone(&self) -> Option<Alone<'_>> {
        let mut count = self.0.count();
        match *count {
            Count::Settled | Count::Waiting => {}
            Count::Alone | Count::Gone => return None,
        }
        // A shared lock is not made exclusive: it is let go and taken again.
        let _ = self.0.file.unlock();
        if matches!(self.0.file.try_lock(), Err(TryLockError::WouldBlock)) {
            let _ = self.0.settle(&mut count);
            return None;
        }
        *count = Count::Alone;
        // Going, it shares the lock again.
        Some(Alone { lock: &self.0 })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // The thread that tries may hold the file a moment longer.
        *self.0.count() = Count::Gone;
        let _ = self.0.file.unlock();
    }
}

/// No other copy runs, nor counts if it starts, until this goes.
pub struct Alone<'a> {
    lock: &'a Arc<Lock>,
}

impl Drop for Alone<'_> {
    fn drop(&mut self) {
        let mut count = self.lock.count();
        let _ = self.lock.file.unlock();
        let _ = self.lock.settle(&mut count);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Instant;

    use super::*;

    /// A folder with two programs, deleted at the end.
    struct Programs(PathBuf);

    impl Programs {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "spelaion-running-{name}-{}",
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(dir.join("sub")).unwrap();
            for program in ["app", "other-app"] {
                std::fs::write(dir.join(program), "").unwrap();
            }
            Self(dir)
        }

        fn start(&self, program: &str) -> Running {
            Running::new(&self.0.join("shared"), &self.0.join(program)).unwrap()
        }
    }

    impl Drop for Programs {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_copy_is_alone_only_while_no_other_runs() {
        let programs = Programs::new("alone");
        let one = programs.start("app");
        assert!(one.alone().is_some());
        // The same file by another way.
        let other = programs.start("sub/../app");
        // Asking changes nothing for either, however many times.
        for _ in 0..2 {
            assert!(one.alone().is_none());
            assert!(other.alone().is_none());
        }
        drop(other);
        assert!(one.alone().is_some());
    }

    #[test]
    fn a_copy_that_was_alone_counts_again() {
        let programs = Programs::new("again");
        let one = programs.start("app");
        drop(one.alone());
        let other = programs.start("app");
        assert!(other.alone().is_none());
    }

    /// A second one would let go of the lock of the first.
    #[test]
    fn a_copy_is_alone_for_one_update_at_a_time() {
        let programs = Programs::new("one");
        let one = programs.start("app");
        let alone = one.alone().unwrap();
        assert!(one.alone().is_none());
        drop(alone);
        assert!(one.alone().is_some());
    }

    /// SDB-809: it went uncounted, and the next try closed it without asking.
    #[test]
    fn a_copy_opened_during_an_update_that_failed_counts_afterwards() {
        let programs = Programs::new("during");
        let one = programs.start("app");
        let alone = one.alone().unwrap();
        let other = programs.start("app");
        assert!(other.alone().is_none());
        // The installer did not start.
        drop(alone);
        let asked = Instant::now();
        while one.alone().is_some() {
            assert!(
                asked.elapsed() < Duration::from_secs(10),
                "the other copy never counted"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(other);
        assert!(one.alone().is_some());
    }

    #[test]
    fn a_copy_that_ended_while_it_waited_never_counts() {
        let programs = Programs::new("ended");
        let one = programs.start("app");
        let alone = one.alone().unwrap();
        drop(programs.start("app"));
        drop(alone);
        let asked = Instant::now();
        while asked.elapsed() < TRIES_EVERY * 3 {
            assert!(one.alone().is_some());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Each may find the lock taken by the other as it goes to share it again.
    #[test]
    fn copies_that_ask_at_the_same_time_still_count_afterwards() {
        let programs = Programs::new("both");
        let copies = [(); 2].map(|()| programs.start("app"));
        std::thread::scope(|scope| {
            for copy in &copies {
                scope.spawn(|| (0..200).for_each(|_| drop(copy.alone())));
            }
        });
        std::thread::sleep(TRIES_EVERY * 3);
        for copy in &copies {
            assert!(copy.alone().is_none());
        }
    }

    /// The installer does not close it: it replaces another file.
    #[test]
    fn another_installed_program_does_not_count() {
        let programs = Programs::new("program");
        let one = programs.start("app");
        let _other = programs.start("other-app");
        assert!(one.alone().is_some());
    }
}
