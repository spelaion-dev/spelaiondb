//! What happens when the core, the app or the MCP server panics (SDB-163). A panic is a bug: it
//! is never swallowed. Where it happened goes to the app log ([`install_panic_log`]); the caller
//! that was waiting gets an error ([`catch_panic`], [`INTERNAL_ERROR`]) instead of an answer
//! that never comes, and everything else keeps working.
//!
//! A panic's message can hold a value or a secret (`expect` on a connection string, a cell):
//! the log and standard error keep its place, and its message only redacted ([`hidden`]) and cut
//! short. The error the user or the agent sees never holds it.

use std::future::Future;
use std::io::Write as _;
use std::panic::AssertUnwindSafe;

use futures_util::FutureExt as _;

use crate::AppLog;

/// What a caller is told when what it waited for panicked. The place of the panic is in the
/// app log; its message is never shown.
pub const INTERNAL_ERROR: &str =
    "an internal error stopped it (a bug in SpelaionDB): where it happened is in the app log";

/// How a panic's log entry starts; its place follows.
const ENTRY: &str = "internal error (panic) at ";

/// The most of a panic's message the log keeps, after redaction.
const MESSAGE_MAX: usize = 300;

/// Runs `future`; if it panics, returns [`Panicked`] instead of unwinding into the caller. The
/// panic itself is reported by the panic hook ([`install_panic_log`]) before this returns.
pub async fn catch_panic<T>(future: impl Future<Output = T>) -> Result<T, Panicked> {
    AssertUnwindSafe(future)
        .catch_unwind()
        .await
        .map_err(|_| Panicked)
}

/// What [`catch_panic`] returns for a panic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{INTERNAL_ERROR}")]
pub struct Panicked;

/// Replaces the process's panic hook with one that writes where each panic happened to `log`
/// (and to standard error), its message redacted. Called once at the start of the app and of
/// `spelaiondb mcp`. The default hook is not kept: it would print the message as it is.
pub fn install_panic_log(log: Option<AppLog>) {
    std::panic::set_hook(Box::new(move |info| {
        let entry = panic_entry(info);
        // Never `eprintln!`: whoever read standard error may be gone, and a panic here aborts.
        let _ = writeln!(std::io::stderr(), "{entry}");
        if let Some(log) = &log
            && let Err(e) = log.append(crate::LogLevel::Error, &entry)
        {
            let path = log.path().display();
            let _ = writeln!(std::io::stderr(), "could not write the log {path}: {e}");
        }
    }));
}

/// The log entry for a panic: its place, its thread and its message, redacted and cut short.
fn panic_entry(info: &std::panic::PanicHookInfo<'_>) -> String {
    let place = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_else(|| "an unknown place".into());
    let thread = std::thread::current();
    let thread = thread.name().unwrap_or("unnamed");
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_default();
    format!(
        "{ENTRY}{place}, thread {thread}: {}",
        shorten(&hidden(&message))
    )
}

/// Where in the source the panic of a log entry happened (`file:line:column`); `None` for any
/// other entry, and for a panic without a known place.
pub(crate) fn place_in(entry: &str) -> Option<&str> {
    let (place, _) = entry.strip_prefix(ENTRY)?.split_once(", thread ")?;
    let mut parts = place.rsplitn(3, ':');
    let number = |part: Option<&str>| {
        part.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let known = number(parts.next())
        && number(parts.next())
        && parts
            .next()
            .is_some_and(|file| file.ends_with(".rs") && !file.contains(char::is_whitespace));
    known.then_some(place)
}

/// `message` without what looks like a secret, by the rules of the app log and those of the
/// connection test. No connection's own secrets are known here.
fn hidden(message: &str) -> String {
    crate::Redactor::new().redact(&crate::app_log::scrub(message))
}

/// `text` on one line, at most [`MESSAGE_MAX`] characters.
fn shorten(text: &str) -> String {
    let one_line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut chars = one_line.chars();
    let mut out: String = chars.by_ref().take(MESSAGE_MAX).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_panic_becomes_an_error_and_a_normal_end_passes_through() {
        assert_eq!(catch_panic(async { 7 }).await, Ok(7));
        let caught = catch_panic(async {
            if std::hint::black_box(true) {
                panic!("the value postgres://ann:hunter2@db/shop");
            }
        })
        .await;
        assert_eq!(caught, Err(Panicked));
        assert!(!Panicked.to_string().contains("hunter2"));
    }

    /// The entry goes to the app log and to standard error, which an MCP client may keep: it has
    /// nothing that the app log or the connection test would hide. One test for all of it, since
    /// the hook is the process's.
    #[test]
    fn the_log_entry_keeps_the_place_and_hides_secrets() {
        let entry = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let seen = entry.clone();
        // Only this thread's panic is recorded: other tests may panic on purpose meanwhile.
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if std::thread::current().name() == Some("panics-worker") {
                *seen.lock().unwrap() = panic_entry(info);
            }
        }));
        let messages = [
            (
                "could not connect to postgres://ann:hunter2@db/shop\nsecond line",
                "could not connect to postgres://***@db/shop second line",
            ),
            ("refused token=abc123 at once", "refused token=*** at once"),
            (
                "sent Authorization: Bearer abc123def",
                "sent Authorization: Bearer ***",
            ),
            ("PGPASSWORD=abc123 psql", "PGPASSWORD=*** psql"),
            ("api_key: abc123", "api_key: ***"),
        ];
        let entries = messages.map(|(message, _)| {
            let result = std::thread::Builder::new()
                .name("panics-worker".into())
                .spawn(move || panic!("{message}"))
                .unwrap()
                .join();
            assert!(result.is_err());
            entry.lock().unwrap().clone()
        });
        std::panic::set_hook(previous);
        for (entry, (_, shown)) in entries.iter().zip(messages) {
            assert!(entry.contains("panics.rs:"), "{entry}");
            let end = format!("thread panics-worker: {shown}");
            assert!(entry.ends_with(&end), "{entry}");
        }
    }

    /// The place goes into a report as it is: only what this file writes is one.
    #[test]
    fn only_a_panic_s_own_entry_has_a_place() {
        let place = "crates/spelaion-core/src/session.rs:120:9";
        assert_eq!(
            place_in(&format!("{ENTRY}{place}, thread tokio-1: boom")),
            Some(place)
        );
        for entry in [
            // Another entry that quotes one.
            "could not connect to x: internal error (panic) at gone.rs:1:2, thread main: boom",
            // Not all of it.
            "internal error (panic) at gone.rs:1:2",
            "internal error (panic) at an unknown place, thread main: boom",
            // No line, or no column.
            "internal error (panic) at gone.rs:x:2, thread main: boom",
            "internal error (panic) at gone.rs:1:x, thread main: boom",
            "internal error (panic) at gone.rs::2, thread main: boom",
            // Not one of our sources.
            "internal error (panic) at gone.sql:1:2, thread main: boom",
            "internal error (panic) at my work/gone.rs:1:2, thread main: boom",
        ] {
            assert_eq!(place_in(entry), None, "{entry}");
        }
    }

    #[test]
    fn long_messages_are_cut_short() {
        let long = "x".repeat(MESSAGE_MAX * 2);
        let short = shorten(&long);
        assert_eq!(short.chars().count(), MESSAGE_MAX + 1);
        assert!(short.ends_with('…'));
    }
}
