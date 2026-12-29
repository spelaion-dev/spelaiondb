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

use sha2::{Digest, Sha256};

/// This copy, which counts for the others until this goes, or the program ends however it ends.
pub struct Running {
    lock: File,
}

impl Running {
    /// Counts this copy of `program`. `shared` is a folder of the system's user, the same for
    /// every personal folder. One that starts while another is [`Alone`] does not count.
    pub fn new(shared: &Path, program: &Path) -> io::Result<Self> {
        // One name for one file, however it was started.
        let program = std::fs::canonicalize(program)?;
        let name = Sha256::digest(program.as_os_str().as_encoded_bytes());
        let name: String = name[..8].iter().map(|byte| format!("{byte:02x}")).collect();
        std::fs::create_dir_all(shared)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(shared.join(format!("running-{name}.lock")))?;
        match lock.try_lock_shared() {
            Ok(()) | Err(TryLockError::WouldBlock) => Ok(Self { lock }),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// `None` when another copy runs. A disk whose locks fail cannot tell, and is not a reason to
    /// have no update ever.
    pub fn alone(&self) -> Option<Alone<'_>> {
        // A shared lock is not made exclusive: it is let go and taken again.
        let _ = self.lock.unlock();
        let another = matches!(self.lock.try_lock(), Err(TryLockError::WouldBlock));
        // Going, it shares the lock again.
        let this = Alone { lock: &self.lock };
        (!another).then_some(this)
    }
}

/// No other copy runs, nor counts if it starts, until this goes.
pub struct Alone<'a> {
    lock: &'a File,
}

impl Drop for Alone<'_> {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
        let _ = self.lock.try_lock_shared();
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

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

    /// The installer does not close it: it replaces another file.
    #[test]
    fn another_installed_program_does_not_count() {
        let programs = Programs::new("program");
        let one = programs.start("app");
        let _other = programs.start("other-app");
        assert!(one.alone().is_some());
    }
}
