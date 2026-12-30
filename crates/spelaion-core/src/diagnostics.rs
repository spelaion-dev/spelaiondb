//! Diagnostics for bug reports (SDB-398): the text "Copy diagnostic info" and a failed screen's
//! "Copy report" put on the clipboard. The app never sends it anywhere: the user copies it.
//!
//! Everything in it that does not come from the app itself (a plugin's state, a screen's error,
//! the app log's last lines) goes through [`Scrubber`]: the connection test's [`Redactor`]
//! (passwords, URL credentials, `Authorization` headers, `password=` values), the audit's
//! literal redaction (what the panic log uses), every text of every connection and network
//! profile file (names, hosts, users, databases, files), the computer's user name, the home
//! folder and any other absolute path, IP addresses and host names. Too much hidden is a report
//! that asks one more question; too little is a leak.
//!
//! What is hidden by name has to be known ([`KnownNames`]): it is that of everything opened since
//! the app started, open or not any more, so the report carries only the log lines this run wrote
//! ([`crate::AppLog::for_report`], SDB-850).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::ReportLog;
use crate::conn_test::{REDACTED, Redactor};

/// What stands for a host name or an IP address.
const HOST: &str = "<host>";
/// What stands for a path outside the app's own folders.
const PATH: &str = "<path>";
/// What stands for the personal folder (the app's own: its log, store and plugins).
const PERSONAL: &str = "<personal folder>";

/// Endings that make a dotted word a file name, not a host: source places of a panic
/// (`src/session.rs:12:5`) and the app's own files stay readable.
const FILE_ENDINGS: &[&str] = &[
    "rs", "ts", "tsx", "js", "mjs", "json", "toml", "log", "db", "sql", "md", "txt", "csv", "tsv",
    "parquet", "duckdb", "sqlite", "exe", "dll", "so", "dylib", "png", "svg", "html", "css", "yml",
    "yaml", "lock", "gz", "zip",
];

/// What the files let the user choose among, as they write it: ways to log in through SSH, where
/// a password comes from, proxy types, TLS modes, pooler modes, isolation levels and what agents
/// may write.
const CHOICES: &[&str] = &[
    "agent",
    "key",
    "password",
    "keyboard-interactive",
    "prompt",
    "keychain",
    "socks5",
    "socks4",
    "http",
    "disable",
    "prefer",
    "require",
    "verify-ca",
    "verify-full",
    "session",
    "transaction",
    "read-uncommitted",
    "read-committed",
    "repeatable-read",
    "serializable",
    "snapshot",
    "deny",
    "confirm",
    "allow",
];

/// One plugin, as the Plugins page shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginLine {
    pub name: String,
    /// The build its engines start, if any.
    pub version: Option<String>,
    /// Where that build comes from, or why none starts.
    pub state: String,
}

/// A screen that failed (the page's error boundary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenFailure {
    /// Which screen: `explorer`, `tab`, `settings`…
    pub screen: String,
    /// The error's name and message.
    pub error: String,
    /// Where it happened: the components' stack.
    pub stack: String,
}

/// What a report is made of, besides the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticsInput {
    pub app_version: String,
    pub plugins: Vec<PluginLine>,
    /// Engines with sessions open now, and how many: engine names only, never a connection's.
    pub engines_in_use: Vec<(String, u32)>,
    pub failure: Option<ScreenFailure>,
}

/// The names a report hides (SDB-850): the texts of every connection and network profile this run
/// of the app has read, of the personal folder and of every folder opened, and where those are.
/// It only grows: a folder that closed, or a connection that is another one now, is still in the
/// log. It lives in memory and is never written.
#[derive(Default)]
pub struct KnownNames {
    texts: BTreeSet<String>,
    /// Folders and files, as they may be written (`spellings`).
    paths: BTreeSet<String>,
}

/// Only how many it knows: they are what must not be told.
impl std::fmt::Debug for KnownNames {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "KnownNames({})", self.texts.len() + self.paths.len())
    }
}

impl KnownNames {
    /// Learns what `config` holds: its folder's connections and network profiles and the personal
    /// ones, as their files say it and with their variables in place.
    pub fn learn(&mut self, config: &spelaion_config::Config) {
        self.learn_files(&config.connections, &config.tunnels, &config.user.vars);
        if let Some(root) = &config.workspace_root {
            self.learn_path(root);
        }
    }

    /// Learns where a folder is, or a file: also one that could not be read.
    pub fn learn_path(&mut self, path: &Path) {
        self.paths.extend(spellings(path));
    }

    fn learn_files(
        &mut self,
        connections: &[spelaion_config::ConnectionEntry],
        tunnels: &[spelaion_config::TunnelEntry],
        vars: &BTreeMap<String, String>,
    ) {
        let mut add = |value: &str| {
            self.add(value);
            // The log has what `${user.…}` and `${env:…}` stand for.
            if value.contains("${")
                && let Ok(real) =
                    spelaion_config::expand_variables(value, vars, &|name| std::env::var(name).ok())
            {
                self.add(&real);
            }
        };
        vars.values().for_each(|value| add(value));
        for connection in connections {
            add(&connection.id.to_string());
            add(&connection.id.path);
            add(&connection.name());
            strings_of(&connection.file, &mut add);
        }
        for tunnel in tunnels {
            add(&tunnel.name);
            strings_of(&tunnel.file, &mut add);
        }
        for file in connections
            .iter()
            .map(|connection| &connection.file_path)
            .chain(tunnels.iter().map(|tunnel| &tunnel.file_path))
        {
            self.learn_path(file);
        }
    }

    fn add(&mut self, value: &str) {
        let value = value.trim();
        if !tells_something(value) {
            return;
        }
        self.texts.insert(value.to_string());
        // A path inside a folder may be written with the other slash.
        if value.contains(['/', '\\']) {
            self.texts.insert(value.replace('\\', "/"));
            self.texts.insert(value.replace('/', "\\"));
        }
    }
}

/// Whether hiding `value` hides something of the user's.
fn tells_something(value: &str) -> bool {
    // An engine's name stays (the report lists engines); a single character would only blur the
    // text. The app's own name tells nothing about the user (the demo's bastions log in as
    // `spelaion`), and hiding it would hide the plugins' names and the log's file.
    // `path` is the placeholder's own word: what follows it would show again. A choice of our
    // files is not a name either, and the text needs it: `password` says that a secret follows,
    // and `session` is part of our sources' names.
    let ours = ["spelaion", "spelaiondb", "path"]
        .iter()
        .chain(CHOICES)
        .any(|name| value.eq_ignore_ascii_case(name));
    let engine = spelaion_config::Engine::ALL
        .iter()
        .any(|engine| engine.as_str() == value);
    value.chars().count() >= 2 && !engine && !ours
}

/// Takes out of a text what could tell who the user is or what they connect to.
pub struct Scrubber {
    redactor: Redactor,
    /// Folders and files replaced by a placeholder, longest first: `(path, placeholder)`.
    paths: Vec<(String, &'static str)>,
}

impl Scrubber {
    /// A scrubber that hides `names`, `user_dir` (shown as the personal folder), `home` (`~`)
    /// and the computer's `user_name`.
    pub fn new(
        names: &KnownNames,
        user_dir: &Path,
        home: Option<&Path>,
        user_name: Option<&str>,
    ) -> Self {
        let redactor = Redactor::new();
        let mut texts: Vec<&str> = names.texts.iter().map(String::as_str).collect();
        texts.extend(
            user_name
                .map(str::trim)
                .filter(|name| tells_something(name)),
        );
        // The redactor keeps them longest first: in that order, it has nothing to move.
        texts.sort_by_key(|text| std::cmp::Reverse(text.len()));
        for text in texts {
            redactor.add(text);
        }
        let mut paths: Vec<(String, &'static str)> = names
            .paths
            .iter()
            .map(|path| (path.clone(), PATH))
            .collect();
        for (folder, placeholder) in [(Some(user_dir), PERSONAL), (home, "~")] {
            paths.extend(
                folder
                    .into_iter()
                    .flat_map(spellings)
                    .map(|path| (path, placeholder)),
            );
        }
        paths.sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
        Self { redactor, paths }
    }

    /// `text` with nothing personal left: see the module's description.
    pub fn scrub(&self, text: &str) -> String {
        let mut out = text.to_string();
        // Paths first: the user name inside a home path becomes `~`, not `C:\Users\***`.
        for (path, placeholder) in &self.paths {
            out = replace_path(&out, path, placeholder);
        }
        let out = self.redactor.redact(&out);
        let out = crate::audit::redact_secrets(&out);
        let out = scrub_absolute_paths(&out);
        scrub_hosts(&out)
    }
}

/// Every text value inside `value` once serialised (a connection or network profile file).
fn strings_of(value: &impl serde::Serialize, add: &mut impl FnMut(&str)) {
    fn walk(value: &serde_json::Value, add: &mut impl FnMut(&str)) {
        match value {
            serde_json::Value::String(text) => add(text),
            serde_json::Value::Array(items) => items.iter().for_each(|item| walk(item, add)),
            serde_json::Value::Object(fields) => fields.values().for_each(|field| walk(field, add)),
            serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
            }
        }
    }
    if let Ok(value) = serde_json::to_value(value) {
        walk(&value, add);
    }
}

/// A path as it may be written: as given and without Windows' `\\?\`, with either slash, and with
/// none at the end.
fn spellings(path: &Path) -> BTreeSet<String> {
    let text = path.display().to_string();
    let text = text.trim_end_matches(['/', '\\']);
    let plain = match text.strip_prefix(r"\\?\") {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}"),
            None => rest.to_string(),
        },
        None => text.to_string(),
    };
    [text, plain.as_str()]
        .into_iter()
        .filter(|text| text.chars().count() >= 3)
        .flat_map(|text| {
            [
                text.to_string(),
                text.replace('\\', "/"),
                text.replace('/', "\\"),
            ]
        })
        .collect()
}

/// Every occurrence of `path` in `text`, compared without case (Windows paths), replaced. Where
/// its last name goes on (`C:\Work\acme-old`), it is another path, hidden as one.
fn replace_path(text: &str, path: &str, placeholder: &str) -> String {
    let lower_text = text.to_lowercase();
    let lower_path = path.to_lowercase();
    // Lower-casing changed a length: compare as written.
    let (searched, wanted) = if lower_text.len() == text.len() && lower_path.len() == path.len() {
        (lower_text.as_str(), lower_path.as_str())
    } else {
        (text, path)
    };
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = searched[at..].find(wanted) {
        out.push_str(&text[at..at + found]);
        at += found + wanted.len();
        let goes_on = text[at..]
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '-' | '_'));
        out.push_str(if goes_on { PATH } else { placeholder });
    }
    out.push_str(&text[at..]);
    out
}

/// Characters that end a path or a host name inside a sentence.
fn ends_word(c: char) -> bool {
    c.is_whitespace() || "\"'`<>()[]{},;|".contains(c)
}

/// Absolute paths that are left (`C:\…`, `\\server\…`, `/home/…`) become [`PATH`], and so does
/// what follows a path that is one already. A relative path (a panic's
/// `crates/…/src/x.rs:1:2`) stays.
fn scrub_absolute_paths(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let hidden: Vec<char> = PATH.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        // Inside a known folder: its folders and files are the user's too.
        if chars[i..].starts_with(&hidden) {
            let mut end = i + hidden.len();
            while end < chars.len() && !ends_word(chars[end]) {
                end += 1;
            }
            let rest: String = chars[i + hidden.len()..end].iter().collect();
            out.push_str(PATH);
            out.push_str(place_of(&rest));
            i = end;
            continue;
        }
        // Not right after a placeholder (`<personal folder>/logs`): that path is the app's.
        let starts_word =
            i == 0 || (ends_word(chars[i - 1]) && chars[i - 1] != '>') || chars[i - 1] == '=';
        let drive = starts_word
            && chars[i].is_ascii_alphabetic()
            && chars.get(i + 1) == Some(&':')
            && matches!(chars.get(i + 2), Some('\\' | '/'));
        let unc = starts_word && chars[i] == '\\' && chars.get(i + 1) == Some(&'\\');
        // A path inside the home folder, once that is `~`: its folders are the user's too.
        let home = starts_word && chars[i] == '~' && matches!(chars.get(i + 1), Some('\\' | '/'));
        // `/x/…`: a slash, a letter, and another slash later in the same word. Not `//`
        // (a URL's), which the host scrubbing handles.
        let unix = starts_word
            && chars[i] == '/'
            && chars
                .get(i + 1)
                .is_some_and(|c| c.is_alphanumeric() || *c == '.')
            && chars[i + 1..]
                .iter()
                .take_while(|c| !ends_word(**c))
                .any(|c| *c == '/');
        if drive || unc || unix || home {
            let mut end = i;
            while end < chars.len() && !ends_word(chars[end]) {
                end += 1;
            }
            // A place in a file (`…\x.rs:12:5`) keeps its line and column.
            let word: String = chars[i..end].iter().collect();
            out.push_str(PATH);
            out.push_str(place_of(&word));
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// The place after a path: `path:12:5` → `:12:5`; a path without one → ``.
fn place_of(word: &str) -> &str {
    let mut cut = word.len();
    let mut rest = word;
    for _ in 0..2 {
        match rest.rfind(':') {
            Some(at)
                if at + 1 < rest.len() && rest[at + 1..].chars().all(|c| c.is_ascii_digit()) =>
            {
                cut = at;
                rest = &rest[..at];
            }
            _ => break,
        }
    }
    &word[cut..]
}

/// IP addresses and host names become [`HOST`]: a dotted word whose last part is letters
/// (`db.example.com`, `localhost.localdomain`) and that is not a file name, or four numbers
/// (`10.0.0.12`), or a bracketed IPv6 address. Versions (`0.10.0`) stay.
fn scrub_hosts(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if !word.is_empty() {
            out.push_str(&host_word(word));
            word.clear();
        }
    };
    for c in text.chars() {
        if c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '[' | ']' | ':' | '%') {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// One word, with any host or address in it hidden. A word may carry a port or a place after
/// a colon (`db.example.com:5432`, `src/x.rs:1:2`), kept as they are.
fn host_word(word: &str) -> String {
    if let Some(inside) = word.strip_prefix('[')
        && let Some(close) = inside.find(']')
        && inside[..close].contains(':')
    {
        return format!("{HOST}{}", &inside[close + 1..]);
    }
    let (name, rest) = match word.find(':') {
        // `scheme:` or `C:`-like words are not hosts.
        Some(at) if at > 0 => word.split_at(at),
        Some(_) | None => (word, ""),
    };
    let trimmed = name.trim_end_matches('.');
    if trimmed.eq_ignore_ascii_case("localhost") {
        return format!("{HOST}{}{rest}", &name[trimmed.len()..]);
    }
    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.len() < 2 || parts.iter().any(|part| part.is_empty()) {
        return word.to_string();
    }
    let numbers = parts
        .iter()
        .all(|part| part.chars().all(|c| c.is_ascii_digit()));
    if numbers {
        // Four numbers is an IPv4 address; fewer is a version.
        return if parts.len() == 4 {
            format!("{HOST}{}{rest}", &name[trimmed.len()..])
        } else {
            word.to_string()
        };
    }
    let last = parts[parts.len() - 1];
    let letters = last.len() >= 2 && last.chars().all(|c| c.is_ascii_alphabetic());
    if !letters || FILE_ENDINGS.contains(&last.to_ascii_lowercase().as_str()) {
        return word.to_string();
    }
    format!("{HOST}{}{rest}", &name[trimmed.len()..])
}

/// The report: the app's version and system, its plugins, the engines in use, the failed
/// screen if any and what `log` has for it, every outside text scrubbed.
pub fn report(input: &DiagnosticsInput, log: &ReportLog, scrubber: &Scrubber) -> String {
    let mut out = String::new();
    out.push_str("SpelaionDB diagnostic info\n");
    out.push_str(&format!("Version: {}\n", input.app_version));
    out.push_str(&format!(
        "System: {} {} ({})\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::env::consts::FAMILY
    ));
    if let Some(failure) = &input.failure {
        out.push_str("\nScreen that failed: ");
        out.push_str(&scrubber.scrub(one_line(&failure.screen)));
        out.push('\n');
        out.push_str(&format!(
            "Error: {}\n",
            scrubber.scrub(one_line(&failure.error))
        ));
        for line in failure
            .stack
            .lines()
            .filter(|l| !l.trim().is_empty())
            .take(30)
        {
            out.push_str(&format!("  {}\n", scrubber.scrub(line.trim())));
        }
    }
    out.push_str("\nPlugins:\n");
    if input.plugins.is_empty() {
        out.push_str("  none\n");
    }
    for plugin in &input.plugins {
        // A plugin's name and version are the pins' and the store's (checked), not the user's.
        let version = plugin.version.as_deref().unwrap_or("-");
        out.push_str(&format!(
            "  {} {}: {}\n",
            one_line(&plugin.name),
            one_line(version),
            scrubber.scrub(one_line(&plugin.state))
        ));
    }
    out.push_str("\nEngines in use: ");
    if input.engines_in_use.is_empty() {
        out.push_str("none\n");
    } else {
        let engines: Vec<String> = input
            .engines_in_use
            .iter()
            .map(|(engine, sessions)| format!("{} ({sessions})", scrubber.scrub(engine)))
            .collect();
        out.push_str(&engines.join(", "));
        out.push('\n');
    }
    out.push_str(&format!(
        "\nLast lines of the app log since the app started ({}):\n",
        log.lines.len()
    ));
    if log.lines.is_empty() {
        out.push_str("  none\n");
    }
    for line in &log.lines {
        out.push_str(&format!("  {}\n", scrubber.scrub(line)));
    }
    if !log.earlier_panics.is_empty() {
        out.push_str("\nOther internal errors in the app log, only where they happened:\n");
    }
    for line in &log.earlier_panics {
        out.push_str(&format!("  {}\n", scrubber.scrub(line)));
    }
    out.push_str(&format!(
        "\nNames, hosts, users, file paths and secrets are replaced ({REDACTED}, {HOST}, {PATH}, ~).\n"
    ));
    out
}

/// The first line of `text`.
fn one_line(text: &str) -> &str {
    text.lines().next().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use spelaion_config::{ConnectionEntry, ConnectionFile, ConnectionId, Engine, Source};

    fn connection(id: &str, toml: &str) -> ConnectionEntry {
        let file: ConnectionFile = toml::from_str(toml).unwrap();
        ConnectionEntry {
            id: ConnectionId {
                source: Source::Workspace,
                path: id.into(),
            },
            file_path: PathBuf::from(format!("C:\\Work\\acme\\.spelaion\\connections\\{id}.toml")),
            file,
        }
    }

    fn connections() -> Vec<ConnectionEntry> {
        vec![connection(
            "billing",
            r#"
                schema_version = 1
                name = "Billing replica"
                engine = "postgres"
                host = "pg-billing-7.internal.acme.example"
                database = "ledger_live"
                user = "svc_reports"
                tags = ["finance"]
            "#,
        )]
    }

    fn known(
        connections: &[ConnectionEntry],
        tunnels: &[spelaion_config::TunnelEntry],
        folders: &[&str],
    ) -> KnownNames {
        let mut names = KnownNames::default();
        names.learn_files(connections, tunnels, &BTreeMap::new());
        for folder in folders {
            names.learn_path(Path::new(folder));
        }
        names
    }

    /// On Ann's computer.
    fn scrubber_of(names: &KnownNames) -> Scrubber {
        Scrubber::new(
            names,
            Path::new("C:\\Users\\ann\\.spelaion"),
            Some(Path::new("C:\\Users\\ann")),
            Some("ann"),
        )
    }

    fn scrubber() -> Scrubber {
        scrubber_of(&known(&connections(), &[], &["C:\\Work\\acme"]))
    }

    fn log_of(lines: &[&str]) -> ReportLog {
        ReportLog {
            lines: lines.iter().map(|line| (*line).to_string()).collect(),
            earlier_panics: Vec::new(),
        }
    }

    fn input() -> DiagnosticsInput {
        DiagnosticsInput {
            app_version: "0.11.0".into(),
            plugins: vec![PluginLine {
                name: "spelaiondb-plugin-postgres".into(),
                version: Some("0.3.1".into()),
                state: "in use (pinned)".into(),
            }],
            engines_in_use: vec![("postgres".into(), 2), ("sqlite".into(), 1)],
            failure: None,
        }
    }

    /// Everything that must never reach a report.
    const LEAKS: &[&str] = &[
        "hunter2",
        "s3cr3t-T0ken",
        "pg-billing-7.internal.acme.example",
        "internal.acme.example",
        "10.20.30.40",
        "fe80::1",
        "Billing replica",
        "ledger_live",
        "svc_reports",
        "C:\\Users\\ann",
        "C:/Users/ann",
        "Users\\ann",
        "ann",
        "/home/bob",
        "Work\\acme",
        "acme",
        "finance",
        "db.partner.example.org",
        // Folders under the home folder are the user's too, and so is `localhost`'s use.
        "Documents",
        "AppData",
        "orders.sql",
        "localhost",
    ];

    fn assert_clean(report: &str) {
        let words: Vec<&str> = report.split(|c: char| !c.is_alphanumeric()).collect();
        for leak in LEAKS {
            // A short one as a word: "ann" is in "cannot".
            let leaked = if leak.chars().all(char::is_alphanumeric) && leak.len() < 5 {
                words.contains(leak)
            } else {
                report.contains(leak)
            };
            assert!(!leaked, "{leak:?} leaked into:\n{report}");
        }
    }

    #[test]
    fn a_report_keeps_the_version_the_plugins_and_the_engines() {
        let report = report(&input(), &ReportLog::default(), &scrubber());
        assert!(report.contains("Version: 0.11.0"), "{report}");
        assert!(report.contains(std::env::consts::OS));
        assert!(
            report.contains("spelaiondb-plugin-postgres 0.3.1: in use (pinned)"),
            "{report}"
        );
        assert!(
            report.contains("Engines in use: postgres (2), sqlite (1)"),
            "{report}"
        );
        assert!(
            report.contains("Last lines of the app log since the app started (0):\n  none"),
            "{report}"
        );
        assert!(!report.contains("Other internal errors"), "{report}");
    }

    #[test]
    fn passwords_hosts_and_home_folders_in_the_log_never_reach_the_report() {
        let log = log_of(&[
            "1700000000000 could not connect to postgres://svc_reports:hunter2@pg-billing-7.internal.acme.example:5432/ledger_live",
            "1700000000001 PGPASSWORD=hunter2 pg_dump --host 10.20.30.40",
            "1700000000002 Authorization: Bearer s3cr3t-T0ken",
            "1700000000003 password = 'hunter2' token=s3cr3t-T0ken",
            "1700000000004 could not read C:\\Users\\ann\\Documents\\orders.sql: denied",
            "1700000000005 could not read C:/Users/ann/Documents/orders.sql",
            "1700000000006 could not open /home/bob/data/prod.duckdb",
            "1700000000007 tunnel through [fe80::1]:22 and db.partner.example.org failed",
            "1700000000008 connection Billing replica (billing) lost",
            "1700000000009 opened C:\\Work\\acme\\.spelaion\\connections\\billing.toml for ann",
            "1700000000010 tags: finance",
            "1700000000013 kubectl port-forward to localhost:15432",
            "1700000000011 internal error (panic) at crates/spelaion-core/src/session.rs:120:9, thread tokio-1: boom",
            "1700000000012 wrote C:\\Users\\ann\\.spelaion\\logs\\spelaion.log",
        ]);
        let report = report(&input(), &log, &scrubber());
        assert_clean(&report);
        // What helps a report stays: the place of a panic, the app's own folder as a
        // placeholder, the version, ports.
        assert!(
            report.contains("crates/spelaion-core/src/session.rs:120:9"),
            "{report}"
        );
        assert!(
            report.contains("<personal folder>\\logs\\spelaion.log"),
            "{report}"
        );
        assert!(report.contains(":5432"), "{report}");
        assert!(report.contains("<host>"));
        assert!(report.contains("<path>"));
        assert!(report.contains("Version: 0.11.0"));
    }

    #[test]
    fn a_failed_screen_and_a_plugin_state_are_scrubbed_too() {
        let mut input = input();
        input.failure = Some(ScreenFailure {
            screen: "explorer".into(),
            error: "TypeError: cannot read 'host' of pg-billing-7.internal.acme.example (hunter2)\nsecond line".into(),
            stack: "at Row (C:\\Users\\ann\\AppData\\Local\\app.js:1:2)\nat Explorer (http://tauri.localhost/assets/index.js:3:4)".into(),
        });
        input.plugins.push(PluginLine {
            name: "spelaiondb-plugin-duckdb".into(),
            version: None,
            state:
                "missing: C:\\Users\\ann\\AppData\\Local\\SpelaionDB\\spelaiondb-plugin-duckdb.exe"
                    .into(),
        });
        let scrubber = scrubber();
        scrubber.redactor.add("hunter2");
        let report = report(&input, &ReportLog::default(), &scrubber);
        assert_clean(&report);
        assert!(report.contains("Screen that failed: explorer"), "{report}");
        assert!(report.contains("TypeError: cannot read"), "{report}");
        assert!(!report.contains("second line"));
        assert!(
            report.contains("spelaiondb-plugin-duckdb -: missing: <path>"),
            "{report}"
        );
    }

    #[test]
    fn a_network_profile_s_bastions_and_users_are_hidden() {
        let file: spelaion_config::TunnelFile = toml::from_str(
            r#"
                schema_version = 1
                [[hops]]
                host = "jumpbox"
                user = "deploy_ops"
                auth = ["key"]
                identity_file = "keys/ops_ed25519"
            "#,
        )
        .unwrap();
        let tunnel = spelaion_config::TunnelEntry {
            source: Source::User,
            name: "prod-hops".into(),
            file_path: PathBuf::from("/home/bob/.spelaion/tunnels/prod-hops.toml"),
            file,
        };
        let scrubber = Scrubber::new(
            &known(&[], &[tunnel], &[]),
            Path::new("/home/bob/.spelaion"),
            Some(Path::new("/home/bob")),
            Some("bob"),
        );
        let line = "ssh to jumpbox as deploy_ops with keys/ops_ed25519 through prod-hops (bob)";
        let scrubbed = scrubber.scrub(line);
        for leak in ["jumpbox", "deploy_ops", "ops_ed25519", "prod-hops", "bob"] {
            assert!(!scrubbed.contains(leak), "{leak} in {scrubbed}");
        }
        assert_eq!(
            scrubber.scrub("/home/bob/.spelaion/logs/spelaion.log"),
            "<personal folder>/logs/spelaion.log"
        );
    }

    #[test]
    fn a_user_named_like_the_app_does_not_hide_the_app_s_own_words() {
        // The demo's bastions log in as `spelaion`.
        let file: spelaion_config::TunnelFile = toml::from_str(
            "schema_version = 1\n[[hops]]\nhost = \"bastion9\"\nuser = \"spelaion\"\nauth = [\"key\"]\n",
        )
        .unwrap();
        let tunnel = spelaion_config::TunnelEntry {
            source: Source::User,
            name: "demo-hops".into(),
            file_path: PathBuf::from("tunnels/demo-hops.toml"),
            file,
        };
        let scrubber = Scrubber::new(&known(&[], &[tunnel], &[]), Path::new("/tmp/u"), None, None);
        assert_eq!(
            scrubber.scrub("spelaiondb-plugin-duckdb wrote spelaion.log via bastion9"),
            "spelaiondb-plugin-duckdb wrote spelaion.log via ***"
        );
        let mut input = input();
        input.plugins[0].name = "spelaiondb-plugin-postgres".into();
        assert!(
            report(&input, &ReportLog::default(), &scrubber)
                .contains("  spelaiondb-plugin-postgres 0.3.1:")
        );
    }

    /// The choices our own files offer are not the user's names. Hidden as such, they took with
    /// them the word that says a secret follows, and what a report is read for.
    #[test]
    fn the_choices_a_file_offers_are_not_learned_as_names() {
        let connections = [
            ("disable", "session", "read-uncommitted", "deny"),
            ("prefer", "transaction", "read-committed", "confirm"),
            ("require", "session", "repeatable-read", "allow"),
            ("verify-ca", "transaction", "serializable", "deny"),
            ("verify-full", "session", "snapshot", "deny"),
        ]
        .map(|(tls, pooler, isolation, writes)| {
            connection(
                "billing",
                &format!(
                    "schema_version = 1\nengine = \"postgres\"\nhost = \"srv-one\"\npooler = \"{pooler}\"\npassword = {{ secret = \"prompt\" }}\n[tls]\nmode = \"{tls}\"\n[session]\nisolation = \"{isolation}\"\n[mcp]\nwrites = \"{writes}\"\n"
                ),
            )
        });
        let tunnels = ["socks5", "socks4", "http"].map(|proxy| {
            let file = toml::from_str(&format!(
                "schema_version = 1\n[proxy]\ntype = \"{proxy}\"\nhost = \"gate\"\nport = 1080\npassword = {{ secret = \"keychain\" }}\n[[hops]]\nhost = \"jumpbox\"\nuser = \"ops\"\nauth = [\"agent\", \"key\", \"password\", \"keyboard-interactive\"]\n"
            ))
            .unwrap();
            spelaion_config::TunnelEntry {
                source: Source::Workspace,
                name: "to-prod".into(),
                file_path: PathBuf::from("tunnels/to-prod.toml"),
                file,
            }
        });
        let scrubber = scrubber_of(&known(&connections, &tunnels, &[]));
        for kept in [
            "password authentication failed",
            "agent, key, password and keyboard-interactive were tried",
            "asked with prompt, read from the keychain",
            "a socks5, socks4 or http proxy",
            "disable, prefer, require, verify-ca, verify-full",
            "src/session.rs:120:9 in a transaction",
            "read-uncommitted, read-committed, repeatable-read, serializable, snapshot",
            "deny, confirm, allow",
        ] {
            assert_eq!(scrubber.scrub(kept), kept);
        }
        // What names a secret stays, so the secret is still found: in the log and in the error
        // of a screen that failed.
        let said = "srv-one refused ops: password=hunter2";
        let mut input = input();
        input.failure = Some(ScreenFailure {
            screen: "explorer".into(),
            error: said.into(),
            stack: said.into(),
        });
        let report = report(&input, &log_of(&[said]), &scrubber);
        assert_eq!(
            report.matches("*** refused ***: password=***\n").count(),
            3,
            "{report}"
        );
        assert!(!report.contains("hunter2"), "{report}");
    }

    #[test]
    fn engine_names_and_versions_are_not_mistaken_for_secrets_or_hosts() {
        let scrubber = scrubber();
        for kept in [
            "postgres",
            "0.10.0",
            "v0.11.0",
            "spelaion.log",
            "src/x.rs:1:2",
            "Cargo.toml",
            "5432",
        ] {
            assert_eq!(scrubber.scrub(kept), kept);
        }
        assert_eq!(scrubber.scrub("db.example.com:5432"), "<host>:5432");
        assert_eq!(scrubber.scrub("192.168.1.10"), "<host>");
        assert_eq!(scrubber.scrub("at D:\\data\\x.duckdb:3:1"), "at <path>:3:1");
        assert!(
            Engine::ALL
                .iter()
                .all(|e| scrubber.scrub(e.as_str()) == e.as_str())
        );
    }

    /// SDB-850: the names of every configuration learned are hidden, whichever was the last, and
    /// one that is not as it was, or is not open any more, hides what it said before.
    #[test]
    fn the_names_of_everything_opened_are_hidden_and_none_is_forgotten() {
        let base = std::env::temp_dir().join(format!("spelaion-known-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let user = base.join("user");
        let write = |folder: &str, id: &str, host: &str| {
            let folder = base.join(folder);
            let connections = folder.join(".spelaion").join("connections");
            std::fs::create_dir_all(&connections).unwrap();
            std::fs::write(
                connections.join(format!("{id}.toml")),
                format!(
                    "schema_version = 1\nname = \"Books of {id}\"\nengine = \"postgres\"\nhost = \"{host}\"\nuser = \"${{user.login}}\"\ndatabase = \"db_{id}_${{env:CARGO_PKG_NAME}}\"\n"
                ),
            )
            .unwrap();
            spelaion_config::load(Some(&folder), &user)
        };
        std::fs::create_dir_all(user.join("connections")).unwrap();
        std::fs::write(
            user.join("user.toml"),
            "schema_version = 1\n[vars]\nlogin = \"ann_dba\"\n",
        )
        .unwrap();
        std::fs::write(
            user.join("connections").join("own.toml"),
            "schema_version = 1\nengine = \"mysql\"\nhost = \"srv-own\"\nuser = \"root\"\n",
        )
        .unwrap();
        let mut names = KnownNames::default();
        names.learn(&write("One Ltd", "ledger", "srv-one"));
        names.learn(&write("One Ltd", "ledger", "srv-one-moved"));
        names.learn(&write("Two Ltd", "payroll", "srv-two"));
        // Remembered from the last run, and its disk did not answer.
        names.learn_path(&base.join("Three Ltd"));

        let scrubber = Scrubber::new(&names, &user, None, None);
        // Cargo sets it for the tests: the database's name has a variable of the system.
        let package = std::env::var("CARGO_PKG_NAME").unwrap();
        let inside = |folder: &str| base.join(folder).join("notes").join("x.sql");
        let log = [
            format!("could not connect to ledger: srv-one refused ann_dba on db_ledger_{package}"),
            format!(
                "could not connect to payroll: srv-two refused ann_dba on db_payroll_{package}"
            ),
            "reconnected to Books of ledger at srv-one-moved".to_string(),
            "lost the session of ~/own: srv-own went away".to_string(),
            format!("opened {}", inside("One Ltd").display()),
            format!("opened {}", inside("Two Ltd").display()),
            format!("no answer from {}", inside("Three Ltd").display()),
        ];
        for line in &log {
            let scrubbed = scrubber.scrub(line);
            for leak in [
                "ledger", "payroll", "srv-", "moved", "ann_dba", "own", "Ltd", "notes", "x.sql",
                &package,
            ] {
                assert!(!scrubbed.contains(leak), "{leak} in {scrubbed}");
            }
        }
        assert_eq!(
            scrubber.scrub(&log[0]),
            "could not connect to ***: *** refused *** on ***"
        );
        // What it knows is never told by itself.
        assert!(!format!("{names:?}").contains("srv"), "{names:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_known_folder_is_hidden_however_it_is_written_with_all_that_is_inside_it() {
        let scrubber = scrubber_of(&known(
            &[connection(
                "billing",
                "schema_version = 1\nengine = \"sqlite\"\ndatabase = \"my data/shop one.db\"\n",
            )],
            &[],
            &[
                r"\\?\C:\Clients\Acme Corp",
                r"\\?\UNC\nas\Team Share\books",
                r"C:\Users\ann\Big Client",
            ],
        ));
        for (line, clean) in [
            (r"read C:\Clients\Acme Corp\q.sql now", "read <path> now"),
            (r"read c:/clients/acme corp/q.sql now", "read <path> now"),
            (
                r"at file:///C:/Clients/Acme Corp/x.rs:12:5",
                "at file:///<path>:12:5",
            ),
            (
                r"read C:\Clients\Acme Corp-old\q.sql now",
                "read <path> now",
            ),
            (r"read \\nas\Team Share\books\q.sql now", "read <path> now"),
            (
                r"open C:\Clients\Acme Corp\my data\shop one.db now",
                "open <path> now",
            ),
            // Inside the home folder, or beside it.
            (r"read C:\Users\ann\Big Client\q.sql now", "read <path> now"),
            (r"read C:\Users\anna\q.sql now", "read <path> now"),
            // The app's own folder is told, not the names of the connections in it.
            (
                r"wrote C:\Users\ann\.spelaion\logs\spelaion.log",
                r"wrote <personal folder>\logs\spelaion.log",
            ),
        ] {
            assert_eq!(scrubber.scrub(line), clean, "{line}");
        }
        let mut names = KnownNames::default();
        names.learn_path(Path::new(
            r"C:\Users\ann\.spelaion\connections\big client.toml",
        ));
        assert_eq!(
            scrubber_of(&names)
                .scrub(r"C:\Users\ann\.spelaion\connections\big client.toml:3:1 is wrong"),
            "<path>:3:1 is wrong"
        );
    }

    #[test]
    fn the_internal_errors_of_another_run_are_told_by_their_place() {
        let mut log = log_of(&["2026-12-30T10:00:00.000Z INFO SpelaionDB 0.19.0 started"]);
        log.earlier_panics = vec![
            "2026-12-29T10:00:00.000Z crates/spelaion-core/src/session.rs:120:9".to_string(),
            r"2026-12-29T11:00:00.000Z C:\build\acme\src\main.rs:3:7".to_string(),
        ];
        let report = report(&input(), &log, &scrubber());
        assert!(
            report.contains(
                "Last lines of the app log since the app started (1):\n  2026-12-30T10:00:00.000Z INFO SpelaionDB 0.19.0 started\n\nOther internal errors in the app log, only where they happened:\n  2026-12-29T10:00:00.000Z crates/spelaion-core/src/session.rs:120:9\n  2026-12-29T11:00:00.000Z <path>:3:7\n"
            ),
            "{report}"
        );
        assert_clean(&report);
    }
}
