//! Why the end of a tunnel did not reach its target (SDB-800).
//!
//! A forward's local end accepts the driver's connection before the way to the target is open, so
//! a driver only sees a connection that closes. What the SSH server, the proxy or AWS SSM said is
//! kept here for whoever opens the session ([`ForwardFailures`]).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::ChannelOpenFailure;
use tokio::sync::watch;

use crate::{SshError, Target};

/// How long a server's own words are waited for once its refusal arrived. russh hands them to the
/// session's handler right after it ends the opening, so they are there at once or never.
const WORDS_WAIT: Duration = Duration::from_millis(500);
/// The longest text of a server that is shown. A Kubernetes node's says the reason at its end,
/// after the names of the pod and of its network, some 500 characters in.
const LONGEST_ANSWER: usize = 1000;
/// How an answer that was cut ends.
pub const CUT: &str = " …";

/// Where a forward leaves why its last connection did not reach the target. Public for the
/// forwards that are not this crate's: Kubernetes' (`spelaion-core`).
#[derive(Clone)]
pub struct Failures(Arc<watch::Sender<Option<SshError>>>);

impl Default for Failures {
    fn default() -> Self {
        Self::new()
    }
}

impl Failures {
    pub fn new() -> Self {
        Self(Arc::new(watch::Sender::new(None)))
    }

    pub fn add(&self, error: SshError) {
        self.0.send_replace(Some(error));
    }

    /// What is added from now on.
    pub fn watch(&self) -> ForwardFailures {
        ForwardFailures {
            heard: self.0.subscribe(),
            _failures: self.clone(),
        }
    }
}

/// Why connections through a forward did not reach its target, since this was asked for
/// ([`crate::Tunnel::failures`]). The connections of every session that shares the forward count:
/// they all go to the same target.
pub struct ForwardFailures {
    heard: watch::Receiver<Option<SshError>>,
    /// Kept so that a tunnel that closes is not taken for a failure.
    _failures: Failures,
}

impl ForwardFailures {
    /// The latest one not told yet, or else the next one, whenever it comes: closing the tunnel
    /// is not one. Dropping the wait loses none.
    pub async fn next(&mut self) -> SshError {
        loop {
            if self.heard.changed().await.is_err() {
                return std::future::pending().await;
            }
            let failure = self.heard.borrow_and_update().clone();
            if let Some(error) = failure {
                return error;
            }
        }
    }
}

/// What a server said of a channel it did not open.
#[derive(Clone)]
enum Said {
    Words(String),
    /// Channels to other targets were opening too, and russh does not say which one it is about.
    Unclear,
}

struct Opening {
    id: u64,
    /// `None`: a channel to run a command, not to a target.
    target: Option<Target>,
    said: watch::Sender<Option<Said>>,
}

/// The channels being opened on a hop. russh ends an opening with a code alone and gives the
/// server's words to the session's handler with no way to tell which opening they are about, so
/// they are used only when every channel being opened goes to the same place.
#[derive(Clone, Default)]
pub(crate) struct Openings(Arc<Mutex<(u64, Vec<Opening>)>>);

/// A channel being opened, until it is dropped.
pub(crate) struct OpeningGuard {
    all: Openings,
    id: u64,
    said: watch::Receiver<Option<Said>>,
}

impl Openings {
    pub(crate) fn start(&self, target: Option<Target>) -> OpeningGuard {
        let (sender, said) = watch::channel(None);
        let mut openings = self.0.lock().expect("lock poisoned");
        openings.0 += 1;
        let id = openings.0;
        openings.1.push(Opening {
            id,
            target,
            said: sender,
        });
        OpeningGuard {
            all: self.clone(),
            id,
            said,
        }
    }

    /// The hop's handler heard why a channel was not opened.
    pub(crate) fn refused(&self, words: &str) {
        let openings = self.0.lock().expect("lock poisoned");
        let mut targets = openings.1.iter().map(|opening| &opening.target);
        let first = targets.next();
        let said = if targets.all(|target| Some(target) == first) {
            Said::Words(readable_answer(words))
        } else {
            Said::Unclear
        };
        for opening in &openings.1 {
            opening.said.send_replace(Some(said.clone()));
        }
    }
}

impl OpeningGuard {
    /// Why the server did not open the channel, as OpenSSH's client writes it: what its code means
    /// and then its own words, such as `connect failed: Connection refused`.
    pub(crate) async fn answer(mut self, reason: &ChannelOpenFailure) -> String {
        let said = tokio::time::timeout(WORDS_WAIT, self.said.wait_for(Option::is_some)).await;
        let words = match said {
            Ok(Ok(said)) => match &*said {
                Some(Said::Words(words)) => words.clone(),
                Some(Said::Unclear) | None => String::new(),
            },
            Ok(Err(_)) | Err(_) => String::new(),
        };
        let code = meaning(reason);
        if words.is_empty() {
            code
        } else if words.to_lowercase().starts_with(&code) {
            words
        } else {
            format!("{code}: {words}")
        }
    }
}

impl Drop for OpeningGuard {
    fn drop(&mut self) {
        if let Ok(mut openings) = self.all.0.lock() {
            openings.1.retain(|opening| opening.id != self.id);
        }
    }
}

fn meaning(reason: &ChannelOpenFailure) -> String {
    match reason {
        ChannelOpenFailure::AdministrativelyProhibited => "administratively prohibited".into(),
        ChannelOpenFailure::ConnectFailed => "connect failed".into(),
        ChannelOpenFailure::UnknownChannelType => "unknown channel type".into(),
        ChannelOpenFailure::ResourceShortage => "resource shortage".into(),
        ChannelOpenFailure::Other { code, .. } => format!("unknown reason ({code})"),
    }
}

/// Unicode's marks, embeddings, overrides and isolates of direction (`Bidi_Control`).
fn turns_text(c: char) -> bool {
    matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// `text` without the characters that turn the text around them, so that it cannot read as something
/// else.
pub fn without_turning_marks(text: &str) -> String {
    text.chars().filter(|c| !turns_text(*c)).collect()
}

/// A server's question as it is shown: its lines stay, and nothing that acts on whatever shows it,
/// such as a terminal, or that turns the text around (SDB-819).
pub(crate) fn readable_question(text: &str) -> String {
    text.chars()
        .filter(|c| matches!(c, '\n' | '\t') || !(c.is_control() || turns_text(*c)))
        .collect()
}

/// A server's text on one line, without control characters (it is also written on terminals) or
/// the ones that turn text around (it would read as something else), and
/// not longer than what is worth reading. It is cut between words, never inside one, and then ends
/// with [`CUT`]: whoever shows it replaces the secrets it knows, and has to know where the
/// beginning of one may be (SDB-807).
pub fn readable_answer(words: &str) -> String {
    let words = without_turning_marks(words);
    let mut line = String::new();
    let mut length = 0;
    for word in words.split(|c: char| c.is_whitespace() || c.is_control()) {
        if word.is_empty() {
            continue;
        }
        length += word.chars().count() + usize::from(!line.is_empty());
        if length > LONGEST_ANSWER {
            line.push_str(CUT);
            break;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    line
}

#[cfg(test)]
mod tests {
    use futures_util::FutureExt;

    use super::*;

    fn target(host: &str) -> Option<Target> {
        Some(Target {
            host: host.into(),
            port: 5432,
        })
    }

    /// Characters that turn the text around them would make an answer read as another one, and
    /// one inside a secret would keep it from being recognised.
    #[test]
    fn an_answer_has_no_character_that_turns_the_text_around() {
        let said = "bye\u{202e}txt.exe \u{2066}sec\u{200f}ret\u{2069} \u{61c}now\u{202c}";
        assert_eq!(readable_answer(said), "byetxt.exe secret now");
        // What is written from right to left stays.
        assert_eq!(readable_answer("\u{5d0}\u{5d1} 1"), "\u{5d0}\u{5d1} 1");
    }

    #[test]
    fn a_long_answer_is_cut_between_words() {
        let secret = "only-for-this-test";
        for before in LONGEST_ANSWER - 30..LONGEST_ANSWER + 5 {
            let answer = format!("no {} {secret} more", "x".repeat(before - 4));
            let shown = readable_answer(&answer);
            let kept = shown.strip_suffix(CUT).unwrap_or(&shown);
            assert!(kept.chars().count() <= LONGEST_ANSWER);
            assert!(answer.starts_with(kept));
            assert_eq!(kept.len() < answer.len(), shown.ends_with(CUT));
            assert!(shown.contains(secret) || !shown.contains("only"), "{shown}");
        }
        assert_eq!(readable_answer(&"x".repeat(LONGEST_ANSWER + 1)), CUT);
    }

    #[tokio::test]
    async fn the_servers_words_follow_what_its_code_means() {
        let openings = Openings::default();
        let failed = ChannelOpenFailure::ConnectFailed;
        for (words, answer) in [
            ("Connection refused", "connect failed: Connection refused"),
            ("Connect failed", "Connect failed"),
            ("", "connect failed"),
            (" a\u{1b}[31m\r\nb ", "connect failed: a [31m b"),
        ] {
            let opening = openings.start(target("db"));
            openings.refused(words);
            assert_eq!(opening.answer(&failed).await, answer);
        }
        // A server that says nothing more is not waited for beyond the limit.
        let opening = openings.start(target("db"));
        assert_eq!(opening.answer(&failed).await, "connect failed");
        let long = openings.start(target("db"));
        openings.refused(&"x".repeat(10_000));
        assert!(long.answer(&failed).await.len() <= LONGEST_ANSWER + "connect failed: ".len());
    }

    #[tokio::test]
    async fn one_targets_words_are_never_given_to_another() {
        let openings = Openings::default();
        let failed = ChannelOpenFailure::ConnectFailed;
        let first = openings.start(target("one"));
        let same = openings.start(target("one"));
        openings.refused("Connection refused");
        assert!(first.answer(&failed).await.ends_with("Connection refused"));
        assert!(same.answer(&failed).await.ends_with("Connection refused"));

        for other in [target("two"), None] {
            let first = openings.start(target("one"));
            let other = openings.start(other);
            openings.refused("Connection refused");
            assert_eq!(first.answer(&failed).await, "connect failed");
            assert_eq!(other.answer(&failed).await, "connect failed");
        }
    }

    #[tokio::test]
    async fn only_what_fails_from_now_on_is_told() {
        let failures = Failures::new();
        failures.add(SshError::Other("before".into()));
        let mut heard = failures.watch();
        assert!(heard.next().now_or_never().is_none());
        failures.add(SshError::Other("after".into()));
        assert_eq!(heard.next().await.to_string(), "tunnel: after");
        // Closing the tunnel is not a failure to reach the target.
        drop(failures);
        let waited = tokio::time::timeout(Duration::from_millis(50), heard.next()).await;
        assert!(waited.is_err());
    }
}
