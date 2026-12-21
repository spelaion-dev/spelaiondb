//! What a plugin's process uses (SDB-399): its memory and the processor time it has taken,
//! read from the operating system for that one process, with no privilege beyond what the
//! app already has over the child it started, and no `unsafe` (the workspace forbids it):
//!
//! - Windows: the process is put in a job object when it starts, and what it starts is in that
//!   job too (SDB-546: the JDBC bridge's launcher cannot become the Java runtime there, as it
//!   does elsewhere, so it starts it as a child, in a job of its own nested in this one). The
//!   processor time is the job's, which counts every process in it, nested jobs and ended
//!   processes included. The memory is the working set of every process in the job: the
//!   plugin's own through `GetProcessMemoryInfo`, the others' from `tasklist`, since opening
//!   another process by its id has no safe call. All of it through `win32job`'s safe calls;
//! - Linux: `/proc/<pid>/statm` and `/proc/<pid>/stat`, with the page size and the clock's
//!   ticks from `rustix`;
//! - macOS and the other Unix systems: `ps -o rss=,time= -p <pid>`.
//!
//! A number that cannot be read is `None`, never a guess.

use std::process::Child;
use std::time::{Duration, Instant};

/// Reads one process's numbers; made when it starts.
pub(crate) struct Meter {
    pid: u32,
    started: Instant,
    /// The job the process is in, for its processor time (Windows).
    #[cfg(windows)]
    job: Option<win32job::Job>,
}

/// One reading.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Reading {
    pub memory_bytes: Option<u64>,
    pub cpu: Option<Duration>,
}

impl Meter {
    pub(crate) fn new(child: &Child) -> Self {
        Self {
            pid: child.id(),
            started: Instant::now(),
            #[cfg(windows)]
            job: windows::job_for(child),
        }
    }

    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    pub(crate) fn uptime(&self) -> Duration {
        self.started.elapsed()
    }

    /// Reads the process's numbers. `child` must still be held by its owner, so the process
    /// (and on Windows its handle) is the one this meter was made for.
    pub(crate) fn read(&self, child: &Child) -> Reading {
        #[cfg(windows)]
        {
            windows::read(child, self.job.as_ref())
        }
        #[cfg(target_os = "linux")]
        {
            let _ = child;
            linux::read(self.pid)
        }
        #[cfg(all(unix, not(target_os = "linux")))]
        {
            let _ = child;
            ps::read(self.pid)
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::Reading;
    use std::os::windows::io::AsRawHandle as _;
    use std::process::Child;
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::{Duration, Instant};

    /// A job of its own for the process, to read its processor time. Nothing is limited and
    /// closing the job does not end the process.
    pub(super) fn job_for(child: &Child) -> Option<win32job::Job> {
        let job = win32job::Job::create().ok()?;
        job.assign_process(child.as_raw_handle() as isize).ok()?;
        Some(job)
    }

    pub(super) fn read(child: &Child, job: Option<&win32job::Job>) -> Reading {
        let own = win32job::utils::get_process_memory_info(child.as_raw_handle() as isize)
            .ok()
            .map(|counters| counters.working_set_size as u64);
        let memory = match job {
            // Without its job, what the plugin started cannot be found: its own is all there is.
            None => own,
            Some(job) => own.and_then(|own| Some(own + others_memory(job, child.id())?)),
        };
        let cpu = job
            .and_then(|job| job.query_basic_and_io_accounting_info().ok())
            .map(|info| info.total_user_time + info.total_kernel_time);
        Reading {
            memory_bytes: memory,
            cpu,
        }
    }

    /// The working sets of the job's other processes, added up; `None` if one cannot be read.
    /// One that has ended since the job's list was read counts nothing.
    fn others_memory(job: &win32job::Job, own: u32) -> Option<u64> {
        let mut others = Vec::new();
        for pid in job.query_process_id_list().ok()? {
            let Ok(pid) = u32::try_from(pid) else {
                return None;
            };
            if pid != own {
                others.push(pid);
            }
        }
        if others.is_empty() {
            return Some(0);
        }
        let listing = listing(&others)?;
        others.iter().try_fold(0, |total, &pid| {
            Some(total + super::tasklist_working_set(&listing, pid)?)
        })
    }

    /// How long one list of the system's processes serves the readings that follow it.
    const LISTING_FOR: Duration = Duration::from_secs(1);

    /// Every process of the system, as `tasklist` lists them (the system's own, by its full
    /// path). It takes about a second to run, so the plugins read in a row share one list
    /// (SDB-710); it is read again when it is old or lacks one of `pids`.
    fn listing(pids: &[u32]) -> Option<Arc<str>> {
        static LAST: Mutex<Option<(Instant, Arc<str>)>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((taken, text)) = &*last
            && taken.elapsed() < LISTING_FOR
            && pids.iter().all(|&pid| super::tasklist_lists(text, pid))
        {
            return Some(text.clone());
        }
        let text: Arc<str> = tasklist()?.into();
        *last = Some((Instant::now(), text.clone()));
        Some(text)
    }

    fn tasklist() -> Option<String> {
        use std::os::windows::process::CommandExt as _;
        // No console window: the app has none.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let system_root = std::env::var_os("SystemRoot")
            .unwrap_or_else(|| std::ffi::OsString::from(r"C:\Windows"));
        let program = std::path::Path::new(&system_root)
            .join("System32")
            .join("tasklist.exe");
        let output = std::process::Command::new(program)
            .args(["/FO", "CSV", "/NH"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()
            .filter(|output| output.status.success())?;
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// Whether `tasklist /FO CSV /NH`'s output has a line for the process: its id is the second
/// field.
#[cfg(any(test, windows))]
pub(crate) fn tasklist_lists(output: &str, pid: u32) -> bool {
    let pid = pid.to_string();
    output
        .lines()
        .any(|line| line.split("\",\"").nth(1) == Some(pid.as_str()))
}

/// A process's working set in `tasklist /FO CSV /NH`'s output: its "Mem Usage" in KiB, written
/// with the system's own digit grouping (`1,652 K`, `1.652 KB`). No line for the process (its
/// output is then a message in the system's language) means it has ended: nothing.
#[cfg(any(test, windows))]
pub(crate) fn tasklist_working_set(output: &str, pid: u32) -> Option<u64> {
    let pid = pid.to_string();
    for line in output.lines() {
        let fields: Vec<&str> = line
            .trim()
            .strip_prefix('"')
            .and_then(|line| line.strip_suffix('"'))
            .map(|line| line.split("\",\"").collect())
            .unwrap_or_default();
        // Name, process id, session name, session number, memory.
        if fields.len() == 5 && fields[1] == pid {
            let digits: String = fields[4].chars().filter(char::is_ascii_digit).collect();
            return digits.parse::<u64>().ok().map(|kib| kib * 1024);
        }
    }
    Some(0)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Reading;
    use std::time::Duration;

    pub(super) fn read(pid: u32) -> Reading {
        let memory = std::fs::read_to_string(format!("/proc/{pid}/statm"))
            .ok()
            .and_then(|text| resident_pages(&text))
            .map(|pages| pages * rustix::param::page_size() as u64);
        let cpu = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|text| cpu_ticks(&text))
            .and_then(|ticks| {
                let per_second = rustix::param::clock_ticks_per_second();
                (per_second > 0).then(|| Duration::from_secs_f64(ticks as f64 / per_second as f64))
            });
        Reading {
            memory_bytes: memory,
            cpu,
        }
    }

    /// `statm`'s second field: the resident pages.
    pub(super) fn resident_pages(statm: &str) -> Option<u64> {
        statm.split_whitespace().nth(1)?.parse().ok()
    }

    /// `stat`'s user and system ticks (fields 14 and 15), read after the program's name, which
    /// is in parentheses and may hold spaces.
    pub(super) fn cpu_ticks(stat: &str) -> Option<u64> {
        let after_name = &stat[stat.rfind(')')? + 1..];
        let fields: Vec<&str> = after_name.split_whitespace().collect();
        // After the name, field 3 (the state) is the first: 14 and 15 are at 11 and 12.
        let user: u64 = fields.get(11)?.parse().ok()?;
        let system: u64 = fields.get(12)?.parse().ok()?;
        Some(user + system)
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
mod ps {
    use super::Reading;

    pub(super) fn read(pid: u32) -> Reading {
        let output = std::process::Command::new("ps")
            .args(["-o", "rss=,time=", "-p", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output();
        let text = output
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .unwrap_or_default();
        let mut words = text.split_whitespace();
        let memory = words
            .next()
            .and_then(|kib| kib.parse::<u64>().ok())
            .map(|kib| kib * 1024);
        let cpu = words.next().and_then(super::parse_ps_time);
        Reading {
            memory_bytes: memory,
            cpu,
        }
    }
}

/// `ps`'s processor time: `[[dd-]hh:]mm:ss[.ss]`.
#[cfg(any(test, all(unix, not(target_os = "linux"))))]
pub(crate) fn parse_ps_time(text: &str) -> Option<Duration> {
    let (days, rest) = match text.split_once('-') {
        Some((days, rest)) => (days.parse::<u64>().ok()?, rest),
        None => (0, text),
    };
    let parts: Vec<&str> = rest.split(':').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let seconds: f64 = parts.last()?.parse().ok()?;
    let mut total = seconds;
    for (i, part) in parts.iter().rev().skip(1).enumerate() {
        let value: f64 = part.parse().ok()?;
        total += value * if i == 0 { 60.0 } else { 3600.0 };
    }
    total += days as f64 * 86_400.0;
    (total.is_finite() && total >= 0.0).then(|| Duration::from_secs_f64(total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ps_times_are_read_in_every_form() {
        assert_eq!(parse_ps_time("00:03"), Some(Duration::from_secs(3)));
        assert_eq!(
            parse_ps_time("1:02.50"),
            Some(Duration::from_secs_f64(62.5))
        );
        assert_eq!(parse_ps_time("01:00:01"), Some(Duration::from_secs(3601)));
        assert_eq!(
            parse_ps_time("2-00:00:00"),
            Some(Duration::from_secs(172_800))
        );
        assert_eq!(parse_ps_time("x"), None);
        assert_eq!(parse_ps_time("1:2:3:4"), None);
    }

    #[test]
    fn tasklist_memory_is_read_in_any_language() {
        let english = "\"java.exe\",\"4242\",\"Console\",\"1\",\"123,456 K\"\r\n";
        assert_eq!(tasklist_working_set(english, 4242), Some(123_456 * 1024));
        assert!(tasklist_lists(english, 4242) && !tasklist_lists(english, 42));
        let spanish = "\"java, the runtime.exe\",\"77\",\"Console\",\"1\",\"1.652 KB\"\r\n";
        assert_eq!(tasklist_working_set(spanish, 77), Some(1652 * 1024));
        // Another process's line, or the message that none matches: it has ended.
        assert_eq!(tasklist_working_set(english, 7), Some(0));
        assert_eq!(
            tasklist_working_set("INFO: No tasks are running which match the criteria.", 7),
            Some(0)
        );
        // A line for it whose memory says nothing.
        assert_eq!(
            tasklist_working_set("\"x.exe\",\"7\",\"Console\",\"1\",\"N/A\"", 7),
            None
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_files_are_read_even_with_spaces_in_the_name() {
        assert_eq!(linux::resident_pages("12345 678 90 1 0 2 0\n"), Some(678));
        let stat =
            "4242 (spelaion plugin (x)) S 1 4242 4242 0 -1 4194304 100 0 0 0 7 3 0 0 20 0 9 0";
        assert_eq!(linux::cpu_ticks(stat), Some(10));
    }
}
