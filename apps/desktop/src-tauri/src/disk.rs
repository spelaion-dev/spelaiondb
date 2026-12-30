//! Asking a disk that may not answer, as a network drive that is gone (SDB-836). Nothing can
//! stop a call that waits for such a disk: its thread stays until the system gives up. So one
//! thread at a time asks each [`Disk`], however many want to know, and nobody waits for it
//! longer than they say.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::future::join_all;
use tokio::sync::{Mutex as Turn, OwnedMutexGuard};
use tokio::time::{Instant, timeout_at};

/// How long a folder's disk has to answer: enough for one that was asleep, not for a network
/// drive that is gone (SDB-830).
pub const WAIT: Duration = Duration::from_secs(10);

/// How long a list waits to say whether what it names is still there.
pub const LIST_WAIT: Duration = Duration::from_secs(2);

/// How long an answer of a disk holds for the next who ask whether it answers.
const NOW: Duration = Duration::from_secs(1);

/// What is looked at on one disk, by one thread at a time.
#[derive(Debug, Clone, Default)]
pub struct Disk(Arc<Asked>);

#[derive(Debug, Default)]
struct Asked {
    turn: Arc<Turn<()>>,
    /// When the look that has the turn began.
    since: Mutex<Option<Instant>>,
    /// When it last answered [`Disk::answers`].
    answered: Mutex<Option<Instant>>,
}

impl Asked {
    fn since(&self) -> Option<Instant> {
        *self.since.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set_since(&self, since: Option<Instant>) {
        *self.since.lock().unwrap_or_else(PoisonError::into_inner) = since;
    }

    fn answered(&self) -> MutexGuard<'_, Option<Instant>> {
        self.answered.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn answered_now(&self) -> bool {
        self.answered().is_some_and(|at| at.elapsed() < NOW)
    }
}

/// A look that has the turn. The next one can look when it ends, also if it panicked.
struct Looking {
    asked: Arc<Asked>,
    _turn: OwnedMutexGuard<()>,
}

impl Drop for Looking {
    fn drop(&mut self) {
        self.asked.set_since(None);
    }
}

impl Disk {
    /// What `look` says, or nothing when one look, this one or the one it waits for, takes longer
    /// than `wait`: what it says later is not used.
    pub async fn ask<T: Send + 'static>(
        &self,
        wait: Duration,
        look: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        let turn = loop {
            let since = self.0.since();
            let until = since.unwrap_or_else(Instant::now) + wait;
            match timeout_at(until, self.0.turn.clone().lock_owned()).await {
                Ok(turn) => break turn,
                Err(_) if since.is_some() && self.0.since() == since => return None,
                // Others looked meanwhile, and the disk answered them.
                Err(_) => {}
            }
        };
        let since = Instant::now();
        self.0.set_since(Some(since));
        let looking = Looking {
            asked: self.0.clone(),
            _turn: turn,
        };
        let seen = tokio::task::spawn_blocking(move || {
            let _looking = looking;
            look()
        });
        timeout_at(since + wait, seen).await.ok()?.ok()
    }

    /// Whether the disk answers now, as `look` says, within [`WAIT`]. Many ask at once, so what it
    /// said a moment ago is enough.
    pub async fn answers(&self, look: impl FnOnce() -> bool + Send + 'static) -> bool {
        if self.0.answered_now() {
            return true;
        }
        let asked = self.0.clone();
        let look = move || {
            if asked.answered_now() {
                return true;
            }
            let answers = look();
            *asked.answered() = answers.then(Instant::now);
            answers
        };
        self.ask(WAIT, look).await == Some(true)
    }
}

/// The paths of the lists that are looked at now ([`of_path`]).
static PATHS: LazyLock<Mutex<BTreeMap<String, Disk>>> = LazyLock::new(Mutex::default);

/// What asks for `path`, the same one while somebody does.
fn of_path(path: &str) -> Disk {
    let mut paths = PATHS.lock().unwrap_or_else(PoisonError::into_inner);
    paths.retain(|_, disk| Arc::strong_count(&disk.0) > 1);
    paths.entry(path.to_owned()).or_default().clone()
}

/// Which of a list's `paths` are there, as `is_there` says, in the same order. One whose disk does
/// not answer in [`LIST_WAIT`] is, as far as is known: opening it says that it does not.
pub async fn still_there(paths: &[String], is_there: fn(&Path) -> bool) -> Vec<bool> {
    let looks = paths.iter().map(|path| async move {
        let looked = PathBuf::from(path);
        let disk = of_path(path);
        let there = disk.ask(LIST_WAIT, move || is_there(&looked)).await;
        there.unwrap_or(true)
    });
    join_all(looks).await
}

/// Whether `error` says that the disk is out of reach, and nothing of what is in it.
pub fn out_of_reach(error: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    if matches!(
        error.kind(),
        ErrorKind::TimedOut
            | ErrorKind::HostUnreachable
            | ErrorKind::NetworkUnreachable
            | ErrorKind::NetworkDown
            | ErrorKind::NotConnected
            | ErrorKind::StaleNetworkFileHandle
    ) {
        return true;
    }
    // Windows' network errors: some are "not found" to Rust.
    cfg!(windows)
        && matches!(
            error.raw_os_error(),
            // Not ready; the server is not listening, not found, busy or gone; the network
            // failed, its name is gone or not found; it took too long; there is none, or no way.
            Some(21 | 51 | 53 | 54 | 55 | 59 | 64 | 67 | 121 | 1222 | 1231 | 1232)
        )
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    use super::*;

    const SHORT: Duration = Duration::from_millis(100);

    /// A look that waits, as for a network drive that is gone, until `answers` is dropped.
    fn stuck() -> (mpsc::Sender<()>, impl FnOnce() + Send + 'static) {
        let (answers, waits) = mpsc::channel::<()>();
        (answers, move || {
            let _ = waits.recv();
        })
    }

    #[tokio::test]
    async fn one_thread_waits_for_a_disk_that_does_not_answer_whoever_asks() {
        let disk = Disk::default();
        let (answers, look) = stuck();
        assert_eq!(disk.ask(SHORT, look).await, None);

        let looks = Arc::new(AtomicUsize::new(0));
        let asked = std::time::Instant::now();
        for _ in 0..50 {
            let looks = looks.clone();
            let look = move || looks.fetch_add(1, Ordering::SeqCst);
            assert_eq!(disk.ask(SHORT, look).await, None);
        }
        assert_eq!(looks.load(Ordering::SeqCst), 0, "no other thread");
        assert!(asked.elapsed() < SHORT * 10, "nobody waits for it again");

        // It is back.
        drop(answers);
        assert_eq!(disk.ask(Duration::from_secs(20), || 1).await, Some(1));
    }

    #[tokio::test]
    async fn a_slow_disk_that_answers_is_never_given_up_for_those_that_wait() {
        let disk = Disk::default();
        let wait = Duration::from_secs(2);
        // Together they take longer than one may.
        let looks = (0..12).map(|n| {
            let disk = disk.clone();
            async move {
                let look = move || {
                    std::thread::sleep(Duration::from_millis(250));
                    n
                };
                disk.ask(wait, look).await
            }
        });
        let seen = join_all(looks).await;
        assert_eq!(seen, (0..12).map(Some).collect::<Vec<_>>());
    }

    #[tokio::test]
    async fn a_look_that_panics_leaves_the_turn() {
        let disk = Disk::default();
        let none = disk.ask(SHORT * 10, || -> u8 { panic!("a look") }).await;
        assert_eq!(none, None);
        assert_eq!(disk.ask(SHORT * 10, || 1).await, Some(1));
    }

    #[tokio::test]
    async fn an_answer_holds_for_those_that_ask_at_once_and_not_for_longer() {
        let disk = Disk::default();
        let looks = Arc::new(AtomicUsize::new(0));
        let ask = |answers: bool| {
            let (disk, looks) = (disk.clone(), looks.clone());
            async move {
                let look = move || {
                    looks.fetch_add(1, Ordering::SeqCst);
                    answers
                };
                disk.answers(look).await
            }
        };
        assert!(
            join_all((0..20).map(|_| ask(true)))
                .await
                .iter()
                .all(|a| *a)
        );
        assert_eq!(looks.load(Ordering::SeqCst), 1);
        tokio::time::sleep(NOW).await;
        assert!(!ask(false).await);
        assert!(!ask(false).await, "a disk out of reach is asked each time");
        assert_eq!(looks.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_list_says_what_is_gone_and_does_not_wait_for_a_disk() {
        let is_there = |path: &Path| match path.to_str() {
            Some("gone") => false,
            Some("stuck") => {
                std::thread::sleep(LIST_WAIT * 2);
                false
            }
            _ => true,
        };
        let paths = ["there", "stuck", "gone"].map(str::to_owned);
        let asked = std::time::Instant::now();
        assert_eq!(still_there(&paths, is_there).await, [true, true, false]);
        assert!(asked.elapsed() < LIST_WAIT * 2);
    }

    #[test]
    fn a_path_is_the_same_disk_while_somebody_asks() {
        let first = of_path("/one");
        assert!(Arc::ptr_eq(&first.0, &of_path("/one").0));
        assert!(!Arc::ptr_eq(&first.0, &of_path("/other").0));
    }

    #[test]
    fn a_folder_that_is_not_there_is_not_a_disk_out_of_reach() {
        let gone = std::env::temp_dir().join("spelaion-no-such-folder/at-all");
        assert!(!out_of_reach(&std::fs::metadata(gone).unwrap_err()));
        assert!(out_of_reach(&std::io::ErrorKind::TimedOut.into()));
        #[cfg(windows)]
        for network in [53, 64, 67, 1231] {
            assert!(out_of_reach(&std::io::Error::from_raw_os_error(network)));
        }
    }
}
