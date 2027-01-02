//! The desktop app's log file: what went wrong and where, in a file a report can attach
//! (SDB-283), and what the log viewer in Settings shows (SDB-31). Only what the app chooses to
//! write goes here: paths, connection ids and error messages, never SQL, data or secrets. Every
//! entry is scrubbed as it is written and again as it is read ([`scrub`]), in case an error
//! message carried a password anyway.
//!
//! It lives in the personal folder (`logs/spelaion.log`), private like the rest of it; when there
//! is no personal folder, in the system's temporary folder. It is kept small: past
//! [`MAX_LOG_BYTES`] the file becomes `spelaion.log.1` (replacing the previous one) and a new one
//! starts.
//!
//! It outlives the app, and `spelaiondb mcp` and saved tasks write to it too: a report takes from
//! it only what this run wrote, which is kept in memory ([`AppLog::for_report`], SDB-850).
//!
//! An entry is one line, `<time> <LEVEL> <message>`, with the message's later lines indented by
//! four spaces. Entries written before there were levels (before 0.18) have none and read as
//! errors: the log held only failures then.

use std::collections::VecDeque;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use spelaion_config::atomic_file::{AtomicWriter, NewFileMode};

/// The size past which the log starts over, keeping the previous file as `.1`.
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// The most entries [`AppLog::read`] returns.
pub const MAX_LOG_ENTRIES: usize = 5_000;

/// How many of the last lines this run wrote a report carries.
pub const REPORT_LINES: usize = 40;

/// How many of the internal errors this run did not write a report carries.
const REPORT_EARLIER: usize = 5;

const FILE_NAME: &str = "spelaion.log";
const CONTINUATION: &str = "    ";

/// How much an entry matters, from the most to the least.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Error,
    Warning,
    Info,
}

impl LogLevel {
    /// The word written in the file.
    pub fn as_str(self) -> &'static str {
        match self {
            LogLevel::Error => "ERROR",
            LogLevel::Warning => "WARN",
            LogLevel::Info => "INFO",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        match word {
            "ERROR" => Some(LogLevel::Error),
            "WARN" => Some(LogLevel::Warning),
            "INFO" => Some(LogLevel::Info),
            _ => None,
        }
    }
}

/// One entry of the log, as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// When it was written (UTC, ISO 8601).
    pub time: String,
    pub level: LogLevel,
    /// The message, its lines joined with `\n`, scrubbed.
    pub message: String,
}

/// The entries a read keeps, and how many of each level the log has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogPage {
    /// Newest first, at most [`MAX_LOG_ENTRIES`].
    pub entries: Vec<LogEntry>,
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
}

/// What a report takes from the log (`diagnostics.rs`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReportLog {
    /// The last lines this run wrote, oldest first, at most [`REPORT_LINES`].
    pub lines: Vec<String>,
    /// The last internal errors someone else wrote (an earlier run, the MCP server), oldest
    /// first: when, and where in the source. Not their message: this run does not know which
    /// names it would have to hide in it.
    pub earlier_panics: Vec<String>,
}

/// The log's file, and what this run wrote to it: a clone writes to the same.
#[derive(Debug, Clone)]
pub struct AppLog {
    path: PathBuf,
    /// The last lines written through this log and its clones, at most [`REPORT_LINES`].
    run: Arc<Mutex<VecDeque<String>>>,
}

impl AppLog {
    /// The log in the personal folder `user_dir`.
    pub fn in_user_dir(user_dir: &Path) -> Self {
        Self::at(user_dir.join("logs").join(FILE_NAME))
    }

    /// The log when there is no personal folder to keep it in.
    pub fn without_user_dir() -> Self {
        Self::at(std::env::temp_dir().join(FILE_NAME))
    }

    fn at(path: PathBuf) -> Self {
        Self {
            path,
            run: Arc::default(),
        }
    }

    /// The log file's full path, to tell the user where it is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn previous_path(&self) -> PathBuf {
        let mut previous = self.path.as_os_str().to_owned();
        previous.push(".1");
        PathBuf::from(previous)
    }

    /// Adds `message` as one entry of `level`, with the time (UTC), scrubbed. Its lines after
    /// the first are indented, so an entry never reads as two.
    pub fn append(&self, level: LogLevel, message: &str) -> std::io::Result<()> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        let entry = format!(
            "{} {} {}\n",
            crate::audit::iso_time(now),
            level.as_str(),
            scrub(message.trim_end()).replace('\n', &format!("\n{CONTINUATION}"))
        );
        // First, so that a report has it even when the file cannot be written.
        self.keep(&entry);
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        if std::fs::metadata(&self.path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
            std::fs::rename(&self.path, self.previous_path())?;
        }
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?
            .write_all(entry.as_bytes())
    }

    /// Keeps `entry`'s lines as this run's. A panic writes here too: a lock someone panicked
    /// with is taken all the same.
    fn keep(&self, entry: &str) {
        let mut run = self.run.lock().unwrap_or_else(PoisonError::into_inner);
        run.extend(entry.lines().map(str::to_string));
        let extra = run.len().saturating_sub(REPORT_LINES);
        run.drain(..extra);
    }

    /// What a report takes from the log: the last lines this run wrote, and where the internal
    /// errors that others wrote happened. A log that cannot be read has none of those.
    pub fn for_report(&self) -> ReportLog {
        let lines: Vec<String> = {
            let run = self.run.lock().unwrap_or_else(PoisonError::into_inner);
            run.iter().cloned().collect()
        };
        let mut earlier_panics: Vec<String> = self
            .entries()
            .unwrap_or_default()
            .iter()
            .rev()
            .filter_map(|entry| {
                let place = crate::panics::place_in(&entry.message)?;
                let start = format!("{} {} ", entry.time, entry.level.as_str());
                let ours = lines
                    .iter()
                    .any(|line| line.strip_prefix(&start) == Some(entry.message.as_str()));
                (!ours).then(|| format!("{} {place}", entry.time))
            })
            .take(REPORT_EARLIER)
            .collect();
        earlier_panics.reverse();
        ReportLog {
            lines,
            earlier_panics,
        }
    }

    /// Every entry of the log and of the previous file, oldest first, scrubbed. A file that
    /// does not exist reads as none.
    fn entries(&self) -> std::io::Result<Vec<LogEntry>> {
        let mut entries = Vec::new();
        for path in [self.previous_path(), self.path.clone()] {
            match std::fs::read(&path) {
                Ok(bytes) => parse_entries(&String::from_utf8_lossy(&bytes), &mut entries),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(entries)
    }

    /// The entries of `level` or more important, newest first, and how many of each level
    /// there are.
    pub fn read(&self, level: LogLevel) -> std::io::Result<LogPage> {
        let all = self.entries()?;
        let mut page = LogPage::default();
        for entry in &all {
            match entry.level {
                LogLevel::Error => page.errors += 1,
                LogLevel::Warning => page.warnings += 1,
                LogLevel::Info => page.infos += 1,
            }
        }
        page.entries = all
            .into_iter()
            .rev()
            .filter(|entry| entry.level <= level)
            .take(MAX_LOG_ENTRIES)
            .collect();
        Ok(page)
    }

    /// Writes the entries of `level` or more important to `path`, oldest first, in the log's
    /// own format (replacing it whole, or not at all). How many were written.
    pub fn export(&self, level: LogLevel, path: &Path) -> std::io::Result<usize> {
        let entries: Vec<LogEntry> = self
            .entries()?
            .into_iter()
            .filter(|entry| entry.level <= level)
            .collect();
        let mut writer = AtomicWriter::create(path, NewFileMode::OwnerOnly)?;
        for entry in &entries {
            writeln!(
                writer,
                "{} {} {}",
                entry.time,
                entry.level.as_str(),
                entry.message.replace('\n', &format!("\n{CONTINUATION}"))
            )?;
        }
        writer.commit()?;
        Ok(entries.len())
    }
}

/// Reads the entries of one file's text into `entries`.
fn parse_entries(text: &str, entries: &mut Vec<LogEntry>) {
    let mut current: Option<LogEntry> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(CONTINUATION)
            && let Some(entry) = current.as_mut()
        {
            entry.message.push('\n');
            entry.message.push_str(&scrub(rest));
            continue;
        }
        if let Some(entry) = current.take() {
            entries.push(entry);
        }
        let (time, rest) = line.split_once(' ').unwrap_or((line, ""));
        if !looks_like_time(time) {
            // Not an entry this log wrote (a damaged line): kept as an error, so nothing in the
            // file is hidden from the viewer.
            current = Some(LogEntry {
                time: String::new(),
                level: LogLevel::Error,
                message: scrub(line),
            });
            continue;
        }
        let (level, message) = match rest.split_once(' ') {
            Some((word, message)) if LogLevel::parse(word).is_some() => {
                (LogLevel::parse(word).unwrap_or(LogLevel::Error), message)
            }
            _ if LogLevel::parse(rest).is_some() => {
                (LogLevel::parse(rest).unwrap_or(LogLevel::Error), "")
            }
            _ => (LogLevel::Error, rest),
        };
        current = Some(LogEntry {
            time: time.to_string(),
            level,
            message: scrub(message),
        });
    }
    if let Some(entry) = current {
        entries.push(entry);
    }
}

fn looks_like_time(word: &str) -> bool {
    word.len() >= 20
        && word.ends_with('Z')
        && word.as_bytes().get(10) == Some(&b'T')
        && word.as_bytes()[..4].iter().all(u8::is_ascii_digit)
}

/// Words after which a value is a secret, as `password=…`, `pwd: …` or `token …`.
const SECRET_KEYS: [&str; 6] = ["password", "passwd", "pwd", "secret", "token", "passphrase"];

/// `text` with what looks like a secret masked: the quoted literals and URL passwords
/// [`crate::audit::redact_secrets`] masks, and the value after `password=`, `pwd:`, `token=`…,
/// with its name in quotes or not: up to its closing quote, or without one up to a space, `;`, `&`
/// or `,`. A heuristic that catches what error messages and
/// connection strings usually carry; the app never writes a secret on purpose.
pub fn scrub(text: &str) -> String {
    let text = crate::audit::redact_secrets(text);
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut around = crate::audit::Around::default();
    let mut i = 0;
    while i < bytes.len() {
        around.read_to(bytes, i);
        let key = SECRET_KEYS.iter().find(|key| {
            lower.as_bytes()[i..].starts_with(key.as_bytes())
                && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
        });
        let Some(key) = key else {
            i += 1;
            continue;
        };
        let mut j = i + key.len();
        // `password_hash` or `tokens` are other words.
        if bytes
            .get(j)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            i = j;
            continue;
        }
        let Some(after) = crate::audit::after_name(&text, around.name_start..j) else {
            i = j;
            continue;
        };
        if let Some(value) = crate::audit::quoted_text(&text, after.value) {
            let inside = &text[value.inside.clone()];
            if !inside.is_empty() && inside != "***" {
                out.push_str(&text[copied..value.inside.start]);
                out.push_str("***");
                copied = value.inside.end;
            }
            i = value.end;
            around.skip_to(i);
            continue;
        }
        let start = after.value;
        if !after.quoted && text[j..start].contains(['\n', '\r']) {
            // A sentence that ends in the name, and another line.
            i = start;
            continue;
        }
        // An object or a list, whose names are read on their own.
        if after.quoted && matches!(bytes.get(start), Some(b'{' | b'[')) {
            i = start + 1;
            continue;
        }
        j = start;
        while j < bytes.len()
            && !matches!(bytes[j], b' ' | b';' | b'&' | b',' | b'\n' | b'\r')
            && !(after.quoted && matches!(bytes[j], b'}' | b']'))
        {
            j += 1;
        }
        let value = &text[start..j];
        // JSON's own words.
        let of_json = after.quoted && matches!(value, "null" | "true" | "false");
        if value.is_empty() || value == "***" || of_json {
            i = j.max(i + 1);
            continue;
        }
        out.push_str(&text[copied..start]);
        out.push_str("***");
        copied = j;
        i = j;
    }
    out.push_str(&text[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("spelaion-app-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn entries_are_appended_with_the_time_the_level_and_their_lines_indented() {
        let dir = scratch("append");
        let log = AppLog::in_user_dir(&dir);
        assert_eq!(log.path(), dir.join("logs").join("spelaion.log"));
        log.append(LogLevel::Info, "first").unwrap();
        log.append(LogLevel::Error, "second\nmore of it\n").unwrap();
        let text = std::fs::read_to_string(log.path()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(lines[0].ends_with("Z INFO first"), "{text}");
        assert!(lines[1].ends_with("Z ERROR second"), "{text}");
        assert_eq!(lines[2], "    more of it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_full_log_starts_over_keeping_the_previous_one() {
        let dir = scratch("rotate");
        let log = AppLog::in_user_dir(&dir);
        std::fs::create_dir_all(log.path().parent().unwrap()).unwrap();
        std::fs::write(log.path(), vec![b'x'; MAX_LOG_BYTES as usize + 1]).unwrap();
        log.append(LogLevel::Warning, "after").unwrap();
        let text = std::fs::read_to_string(log.path()).unwrap();
        assert!(text.ends_with("Z WARN after\n"), "{text}");
        let previous = dir.join("logs").join("spelaion.log.1");
        assert_eq!(
            std::fs::metadata(previous).unwrap().len(),
            MAX_LOG_BYTES + 1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_viewer_reads_both_files_newest_first_and_filters_by_level() {
        let dir = scratch("read");
        let log = AppLog::in_user_dir(&dir);
        std::fs::create_dir_all(log.path().parent().unwrap()).unwrap();
        // The previous file, written before there were levels: its entries read as errors.
        std::fs::write(
            log.previous_path(),
            "2026-11-01T10:00:00.000Z the app could not start\n    because of this\n",
        )
        .unwrap();
        log.append(LogLevel::Info, "started").unwrap();
        log.append(LogLevel::Warning, "connection failed").unwrap();
        log.append(LogLevel::Error, "panicked").unwrap();

        let all = log.read(LogLevel::Info).unwrap();
        assert_eq!((all.errors, all.warnings, all.infos), (2, 1, 1));
        let messages: Vec<&str> = all.entries.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "panicked",
                "connection failed",
                "started",
                "the app could not start\nbecause of this"
            ]
        );
        let warnings = log.read(LogLevel::Warning).unwrap();
        assert_eq!(warnings.entries.len(), 3);
        let errors = log.read(LogLevel::Error).unwrap();
        assert!(errors.entries.iter().all(|e| e.level == LogLevel::Error));
        assert_eq!(errors.entries.len(), 2);

        let exported = dir.join("exported.log");
        assert_eq!(log.export(LogLevel::Warning, &exported).unwrap(), 3);
        let text = std::fs::read_to_string(&exported).unwrap();
        assert!(
            text.contains("ERROR the app could not start\n    because of this\n"),
            "{text}"
        );
        assert!(!text.contains("INFO started"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_report_has_this_runs_lines_and_only_the_place_of_the_internal_errors_of_others() {
        let dir = scratch("report");
        let earlier = AppLog::in_user_dir(&dir);
        earlier
            .append(LogLevel::Warning, "could not connect to old-host")
            .unwrap();
        let internal = |place: &str, message: &str| {
            format!("internal error (panic) at {place}, thread main: {message}")
        };
        for i in 0..6 {
            let place = format!("crates/spelaion-core/src/session.rs:{i}:9");
            earlier
                .append(LogLevel::Error, &internal(&place, "old-customer"))
                .unwrap();
        }
        // No place, and a server's words that only look like one.
        earlier
            .append(
                LogLevel::Error,
                &internal("an unknown place", "old-customer"),
            )
            .unwrap();
        earlier
            .append(
                LogLevel::Warning,
                "could not connect to x: internal error (panic) at old-server, thread 1: no",
            )
            .unwrap();

        let log = AppLog::in_user_dir(&dir);
        assert!(log.for_report().lines.is_empty());
        // A clone (the panic hook's, the plugins') is the same run.
        let ours = internal("crates/spelaion-core/src/open.rs:7:1", "ours");
        log.clone().append(LogLevel::Error, &ours).unwrap();
        log.append(LogLevel::Info, "connected\nto two lines")
            .unwrap();
        // Another program of the app, which writes to the same file meanwhile.
        earlier
            .append(LogLevel::Warning, "lost other-host")
            .unwrap();

        let report = log.for_report();
        assert_eq!(report.lines.len(), 3, "{report:?}");
        assert!(report.lines[0].ends_with(&format!("Z ERROR {ours}")));
        assert!(report.lines[1].ends_with("Z INFO connected"));
        assert_eq!(report.lines[2], "    to two lines");
        let places: Vec<&str> = report
            .earlier_panics
            .iter()
            .filter_map(|line| line.split_once("Z ").map(|(_, place)| place))
            .collect();
        assert_eq!(
            places,
            (1..6)
                .map(|i| format!("crates/spelaion-core/src/session.rs:{i}:9"))
                .collect::<Vec<_>>()
        );
        // The viewer still has everything.
        assert_eq!(log.read(LogLevel::Info).unwrap().entries.len(), 12);

        for i in 0..REPORT_LINES {
            log.append(LogLevel::Info, &format!("line {i}")).unwrap();
        }
        let lines = log.for_report().lines;
        assert_eq!(lines.len(), REPORT_LINES);
        assert!(lines[0].ends_with("line 0"), "{lines:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_report_has_what_could_not_be_written_to_the_file() {
        let dir = scratch("unwritable");
        std::fs::create_dir_all(&dir).unwrap();
        // A file where the folder of the logs should be.
        std::fs::write(dir.join("logs"), "").unwrap();
        let log = AppLog::in_user_dir(&dir);
        assert!(log.append(LogLevel::Error, "the disk is full").is_err());
        let report = log.for_report();
        assert_eq!(report.lines.len(), 1);
        assert!(report.lines[0].ends_with("Z ERROR the disk is full"));
        assert!(report.earlier_panics.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_log_that_does_not_exist_reads_as_empty() {
        let dir = scratch("missing");
        let page = AppLog::in_user_dir(&dir).read(LogLevel::Info).unwrap();
        assert_eq!(page, LogPage::default());
    }

    #[test]
    fn secrets_never_reach_the_file_nor_the_viewer() {
        let dir = scratch("secrets");
        let log = AppLog::in_user_dir(&dir);
        log.append(
            LogLevel::Warning,
            "could not connect: Server=db;User Id=sa;Password=hunter2;Encrypt=true\nurl postgres://app:s3cret@db/orders, token: abc123 pwd = p4ss",
        )
        .unwrap();
        let text = std::fs::read_to_string(log.path()).unwrap();
        for secret in ["hunter2", "s3cret", "abc123", "p4ss"] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
        assert!(text.contains("Password=***;Encrypt=true"), "{text}");
        // A line someone else wrote into the file is scrubbed when read.
        std::fs::write(
            log.path(),
            "2026-11-26T10:00:00.000Z ERROR connect failed: password=topsecret\n",
        )
        .unwrap();
        let page = log.read(LogLevel::Info).unwrap();
        assert_eq!(page.entries[0].message, "connect failed: password=***");
        for (line, expect) in [
            (r#"{"password":"a b","n":1}"#, r#"{"password":"***","n":1}"#),
            (r#"{"passphrase" : "a\"b;c"}"#, r#"{"passphrase" : "***"}"#),
            ("{'passwd': 'a b', 'n': 1}", "{'passwd': '***', 'n': 1}"),
            (
                r#"said {\"access_token\":\"a\\\"b c\",\"n\":1}"#,
                r#"said {\"access_token\":\"***\",\"n\":1}"#,
            ),
            (
                "{\n  \"access_token\":\n    \"a b\"\n}",
                "{\n  \"access_token\":\n    \"***\"\n}",
            ),
            (
                r#"Config { passphrase: Some("a b"), port: 1 }"#,
                r#"Config { passphrase: Some("***"), port: 1 }"#,
            ),
            ("passphrase = 'a b' at 1", "passphrase = '***' at 1"),
            (r#"{"pwd":12345}"#, r#"{"pwd":***}"#),
            (r#"{"passwd":"cut here"#, r#"{"passwd":"***"#),
            (
                r#"{"secret":{"passwd":"x y","n":1}}"#,
                r#"{"secret":{"passwd":"***","n":1}}"#,
            ),
            (
                r#"{"passwd":null,"token":"","n":"kept"}"#,
                r#"{"passwd":null,"token":"","n":"kept"}"#,
            ),
            (
                "at http://es1:9200,http://user:pw@es2:9200: refused",
                "at http://es1:9200,http://user:***@es2:9200: refused",
            ),
            (
                "at http://es1:9200,http://es2:9200;password=p@x;a=b",
                "at http://es1:9200,http://es2:***;a=b",
            ),
            (r#"{"the passwd":"a b"}"#, r#"{"the passwd":"***"}"#),
            ("no passphrase:\nkept", "no passphrase:\nkept"),
            (
                "the name \"passwd\" is taken",
                "the name \"passwd\" is taken",
            ),
        ] {
            assert_eq!(scrub(line), expect, "{line}");
            assert_eq!(scrub(expect), expect, "{line}");
        }
        // Words that only start like a secret's name are left alone.
        assert_eq!(
            scrub("password_hash: x, tokens=3"),
            "password_hash: x, tokens=3"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
