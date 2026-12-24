//! Verification of each server's key against `known_hosts`.
//!
//! Post-quantum hybrid host keys (`ssh-mldsa44-ed25519`, SDB-639, the rule SpelaionSSH's ADR-029
//! sets for the files the two share): where the file that decides pins a hybrid key for a host,
//! only a hybrid pin authenticates it. The hop asks for the hybrid type alone, a classical key
//! is a changed key, and a server that has no hybrid key is refused the same way, never let in
//! by a classical line beside the hybrid one. Those lines stay in the file. SpelaionDB reads
//! hybrid lines and never writes one: the key it learns is the one the server presented, and a
//! host is learned only when no file names it. `ssh-mldsa87-p384` stays off until an OpenSSH
//! release has it: a line pinning it is refused like any key type SpelaionDB cannot read.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use data_encoding::BASE64;
use ring::hmac;
use russh::keys::{Algorithm, HashAlg, PublicKey, PublicKeyOrCertificate};

use crate::{HostInfo, Interaction, SshError};

/// The immutable entries of one team file. The pathname is kept for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KnownHostsFile {
    path: PathBuf,
    entries: Arc<[TeamEntry]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TeamEntry {
    line: usize,
    marker: Marker,
    patterns: String,
    kind: String,
    encoded: String,
    key: PublicKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Marker {
    Pin,
    Revoked,
    Authority,
}

impl Marker {
    fn parse(value: Option<&str>) -> Result<Self, &'static str> {
        match value {
            None => Ok(Self::Pin),
            Some("@revoked") => Ok(Self::Revoked),
            Some("@cert-authority") => Ok(Self::Authority),
            Some(_) => Err("unsupported known_hosts marker"),
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::Pin => "",
            Self::Revoked => "@revoked ",
            Self::Authority => "@cert-authority ",
        }
    }
}

impl KnownHostsFile {
    /// Read and parse one team file. A missing file is distinct from an unreadable one.
    pub fn read(path: PathBuf) -> io::Result<Option<Self>> {
        let metadata = match std::fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return match std::fs::symlink_metadata(&path) {
                    Err(missing) if missing.kind() == io::ErrorKind::NotFound => Ok(None),
                    _ => Err(error),
                };
            }
            Err(error) => return Err(error),
        };
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a regular file",
            ));
        }
        let bytes = std::fs::read(&path)?;
        let at = |line: usize, message: &str| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("line {line}: {message}"),
            )
        };
        let content = host_fields(&bytes).map_err(|line| at(line, "invalid host key entry"))?;
        let mut entries = Vec::new();
        for (index, line) in content.lines().enumerate() {
            if line.is_empty() {
                continue;
            }
            let n = index + 1;
            let (marker, patterns, mut fields) =
                entry(line).ok_or_else(|| at(n, "invalid host key entry"))?;
            let marker = Marker::parse(marker).map_err(|message| at(n, message))?;
            host_matches(patterns, "").map_err(|message| at(n, message))?;
            let (kind, encoded, key) = parse_key(&mut fields).map_err(|message| at(n, message))?;
            entries.push(TeamEntry {
                line: n,
                marker,
                patterns: patterns.into(),
                kind: kind.into(),
                encoded: encoded.into(),
                key,
            });
        }
        Ok(Some(Self {
            path,
            entries: entries.into(),
        }))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The fields reviewed by the user come from the entries used to verify a key.
    pub fn pin_fields(&self) -> impl Iterator<Item = (String, String)> + '_ {
        self.entries.iter().map(|entry| {
            let name = format!("{}{} {}", entry.marker.prefix(), entry.patterns, entry.kind);
            (name, entry.encoded.clone())
        })
    }

    fn check(&self, host: &str, port: u16, presented: &PublicKey) -> HostFile {
        let host = host_name(host, port);
        let mut pins = Pins::default();
        for entry in self.entries.iter() {
            if !host_matches(&entry.patterns, &host).expect("validated host pattern") {
                continue;
            }
            if let Some(refused) = pins.record(entry.marker, entry.line, &entry.key, presented) {
                return refused;
            }
        }
        pins.verdict()
    }

    fn algorithms(&self, host: &str, port: u16) -> Option<HostPins> {
        let host = host_name(host, port);
        let mut named = false;
        let mut pins = HostPins::default();
        for entry in self.entries.iter() {
            if host_matches(&entry.patterns, &host).expect("validated host pattern") {
                named = true;
                if entry.marker == Marker::Pin {
                    pins.add(entry.key.algorithm(), entry.line);
                }
            }
        }
        named.then(|| pins.hybrid_alone())
    }
}

/// Whether a key type is a post-quantum hybrid one: where a file pins one for a host, only it
/// authenticates the host (the module's rule).
pub(crate) fn is_hybrid(algorithm: &Algorithm) -> bool {
    matches!(algorithm, Algorithm::MlDsa44Ed25519)
}

/// The key types one file pins for a host, in line order, and the line of its first hybrid pin.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct HostPins {
    algorithms: Vec<Algorithm>,
    hybrid_line: Option<usize>,
}

impl HostPins {
    fn add(&mut self, algorithm: Algorithm, line: usize) {
        if algorithm == Algorithm::MlDsa87P384 {
            return;
        }
        if is_hybrid(&algorithm) {
            self.hybrid_line.get_or_insert(line);
        }
        if !self.algorithms.contains(&algorithm) {
            self.algorithms.push(algorithm);
        }
    }

    /// With a hybrid pin, only the hybrid types: the hop asks for nothing else.
    fn hybrid_alone(mut self) -> Self {
        if self.hybrid_line.is_some() {
            self.algorithms.retain(is_hybrid);
        }
        self
    }
}

/// The key types a hop asks its server for, from the file that decides ([`pinned`]), and,
/// when that file pins a hybrid key, where: a server that has none of the types asked for has
/// changed its key (the module's rule).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Pinned {
    pub(crate) algorithms: Vec<Algorithm>,
    pub(crate) hybrid: Option<(PathBuf, usize)>,
}

impl Pinned {
    fn from(file: &Path, pins: HostPins) -> Self {
        Self {
            hybrid: pins.hybrid_line.map(|line| (file.to_path_buf(), line)),
            algorithms: pins.algorithms,
        }
    }
}

/// Where fingerprints are looked up and stored.
#[derive(Debug, Clone)]
pub struct KnownHosts {
    /// The teams' `.spelaion/known_hosts`, reviewed in git (ADR-022): looked up first, so a
    /// newcomer's first connection is already verified. Read, never written. The caller
    /// passes each only from a trusted repository and only as the user trusted it: a folder's
    /// connection its own folder's, a personal one every open folder's (ADR-075). Every one is
    /// read, and a key any of them pins differently blocks.
    pub team_files: Vec<KnownHostsFile>,
    /// The user's `~/.ssh/known_hosts`: read, never written.
    pub user_file: Option<PathBuf>,
    /// SpelaionDB's own file, where accepted fingerprints are stored.
    pub app_file: PathBuf,
}

impl KnownHosts {
    /// `~/.ssh/known_hosts` + `<app_dir>/known_hosts`.
    pub fn for_user(app_dir: &Path) -> Self {
        let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let user_file =
            std::env::var_os(var).map(|home| PathBuf::from(home).join(".ssh").join("known_hosts"));
        Self {
            team_files: Vec::new(),
            user_file,
            app_file: app_dir.join("known_hosts"),
        }
    }

    /// The user's and SpelaionDB's: after the teams', the first that names the host decides. A
    /// key any of them revokes is refused, whichever file decides.
    fn own_files(&self) -> impl Iterator<Item = &PathBuf> {
        self.user_file.iter().chain(std::iter::once(&self.app_file))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum HostFile {
    Unknown,
    Trusted,
    Changed(usize),
    Refused(usize, String),
}

/// Comments may contain arbitrary bytes; host patterns and keys must be valid UTF-8.
fn host_fields(bytes: &[u8]) -> Result<String, usize> {
    let mut content = String::new();
    for (index, line) in bytes.split(|b| *b == b'\n').enumerate() {
        let mut fields = line
            .split(|b| b.is_ascii_whitespace())
            .filter(|v| !v.is_empty());
        if let Some(first) = fields.next().filter(|v| !v.starts_with(b"#")) {
            let first_text = std::str::from_utf8(first).map_err(|_| index + 1)?;
            content.push_str(first_text);
            let remaining = if first.starts_with(b"@") { 3 } else { 2 };
            for field in fields.take(remaining) {
                content.push(' ');
                content.push_str(std::str::from_utf8(field).map_err(|_| index + 1)?);
            }
        }
        content.push('\n');
    }
    Ok(content)
}

/// OpenSSH host patterns use `*` and `?`; brackets in a port-qualified host are literal.
fn wildcard_matches(pattern: &str, text: &str) -> bool {
    let (pattern, text) = (pattern.as_bytes(), text.as_bytes());
    let (mut p, mut t, mut star, mut matched) = (0, 0, None, 0);
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == b'?' || pattern[p].eq_ignore_ascii_case(&text[t])) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star = Some(p);
            p += 1;
            matched = t;
        } else if let Some(pos) = star {
            matched += 1;
            t = matched;
            p = pos + 1;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

fn host_matches(patterns: &str, host: &str) -> Result<bool, &'static str> {
    if let Some(encoded) = patterns.strip_prefix("|1|") {
        let (salt, digest) = encoded.split_once('|').ok_or("invalid hashed hostname")?;
        let salt = BASE64
            .decode(salt.as_bytes())
            .map_err(|_| "invalid hashed hostname")?;
        let digest = BASE64
            .decode(digest.as_bytes())
            .map_err(|_| "invalid hashed hostname")?;
        if salt.is_empty() || digest.len() != 20 {
            return Err("invalid hashed hostname");
        }
        let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
        return Ok(hmac::verify(&key, host.as_bytes(), &digest).is_ok()
            || hmac::verify(&key, host.to_ascii_lowercase().as_bytes(), &digest).is_ok());
    }
    let mut matched = false;
    for pattern in patterns.split(',') {
        if let Some(negated) = pattern.strip_prefix('!') {
            if wildcard_matches(negated, host) {
                return Ok(false);
            }
        } else if wildcard_matches(pattern, host) {
            matched = true;
        }
    }
    Ok(matched)
}

/// The host as `known_hosts` names it: `host`, or `[host]:port` off port 22.
fn host_name(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

/// A line's marker (`@revoked`…), its host patterns and the fields after them; `None` for a
/// blank line, a comment or a marker alone.
fn entry(line: &str) -> Option<(Option<&str>, &str, std::str::SplitWhitespace<'_>)> {
    let mut fields = line.split_whitespace();
    let first = fields.next().filter(|first| !first.starts_with('#'))?;
    if first.starts_with('@') {
        let patterns = fields.next()?;
        Some((Some(first), patterns, fields))
    } else {
        Some((None, first, fields))
    }
}

/// The key types pinned for a host in the file `verify` decides with (the first that names
/// it), so the server can be asked to present a key that file can verify: only the hybrid
/// ones when it pins a hybrid key. Only plain entries count (`@revoked` and `@cert-authority`
/// pin nothing). Empty when no file names the host, or when a file cannot be read: `verify`
/// then reports it.
pub(crate) fn pinned(known: &KnownHosts, host: &str, port: u16) -> Pinned {
    for file in &known.team_files {
        if let Some(pins) = file.algorithms(host, port) {
            return Pinned::from(&file.path, pins);
        }
    }
    for file in known.own_files() {
        let bytes = match std::fs::read(file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Pinned::default(),
        };
        let Ok(content) = host_fields(&bytes) else {
            return Pinned::default();
        };
        if let Some(pins) = pinned_in(&content, host, port) {
            return Pinned::from(file, pins);
        }
    }
    Pinned::default()
}

/// The key types of one file's plain entries for the host, in line order (only the hybrid ones
/// when it pins one); `None` when the file does not name it. A line `check_contents` refuses
/// makes the file decide too.
fn pinned_in(content: &str, host: &str, port: u16) -> Option<HostPins> {
    let host = host_name(host, port);
    let mut named = false;
    let mut pins = HostPins::default();
    for (index, line) in content.lines().enumerate() {
        let Some((marker, patterns, mut fields)) = entry(line) else {
            continue;
        };
        match host_matches(patterns, &host) {
            Ok(false) => continue,
            Ok(true) => named = true,
            Err(_) => {
                named = true;
                continue;
            }
        }
        if marker.is_some() {
            continue;
        }
        if let Some(kind) = fields.next().and_then(|k| k.parse::<Algorithm>().ok()) {
            pins.add(kind, index + 1);
        }
    }
    named.then(|| pins.hybrid_alone())
}

fn parse_key<'a>(
    fields: &mut std::str::SplitWhitespace<'a>,
) -> Result<(&'a str, &'a str, PublicKey), &'static str> {
    let (Some(kind), Some(encoded)) = (fields.next(), fields.next()) else {
        return Err("expected a host key type and public key");
    };
    match russh::keys::parse_public_key_base64(encoded) {
        // Off until an OpenSSH release has it (the module's rule).
        Ok(key) if key.algorithm() == Algorithm::MlDsa87P384 => {
            Err("invalid or unsupported host key")
        }
        Ok(key) if key.algorithm().as_str() == kind => Ok((kind, encoded, key)),
        _ => Err("invalid or unsupported host key"),
    }
}

const REVOKED: &str = "the server key is revoked";

/// What one file's lines for a host say of the key presented. Classical and hybrid pins are
/// counted apart: once a hybrid key is pinned, the classical pins no longer decide.
#[derive(Default)]
struct Pins {
    first_pin: Option<usize>,
    matched: bool,
    first_hybrid_pin: Option<usize>,
    hybrid_matched: bool,
    unsupported: Option<usize>,
}

impl Pins {
    fn record(
        &mut self,
        marker: Marker,
        line: usize,
        key: &PublicKey,
        presented: &PublicKey,
    ) -> Option<HostFile> {
        let matches = key.key_data() == presented.key_data();
        match marker {
            Marker::Pin if is_hybrid(&key.algorithm()) => {
                self.first_hybrid_pin.get_or_insert(line);
                self.hybrid_matched |= matches;
            }
            Marker::Pin => {
                self.first_pin.get_or_insert(line);
                self.matched |= matches;
            }
            Marker::Revoked if matches => {
                return Some(HostFile::Refused(line, REVOKED.into()));
            }
            Marker::Revoked | Marker::Authority => {
                self.unsupported.get_or_insert(line);
            }
        }
        None
    }

    fn verdict(self) -> HostFile {
        // A hybrid pin decides alone: a classical key presented beside it, even one a
        // classical line pins, is a changed key at the hybrid line.
        if let Some(line) = self.first_hybrid_pin {
            return if self.hybrid_matched {
                HostFile::Trusted
            } else {
                HostFile::Changed(line)
            };
        }
        if self.matched {
            HostFile::Trusted
        } else if let Some(line) = self.first_pin {
            HostFile::Changed(line)
        } else if let Some(line) = self.unsupported {
            HostFile::Refused(line, "no supported host key is pinned".into())
        } else {
            HostFile::Unknown
        }
    }
}

/// Check all host entries in one personal file, regardless of key algorithm or entry order.
fn check_contents(content: &str, host: &str, port: u16, presented: &PublicKey) -> HostFile {
    let host = host_name(host, port);
    let mut pins = Pins::default();
    for (index, line) in content.lines().enumerate() {
        let line_number = index + 1;
        let Some((marker, patterns, mut fields)) = entry(line) else {
            continue;
        };
        match host_matches(patterns, &host) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(message) => return HostFile::Refused(line_number, message.into()),
        }
        let marker = match Marker::parse(marker) {
            Ok(Marker::Authority) => {
                // Personal files can carry certificate authorities we cannot use.
                pins.unsupported.get_or_insert(line_number);
                continue;
            }
            Ok(marker) => marker,
            Err(message) => return HostFile::Refused(line_number, message.into()),
        };
        let (_, _, recorded) = match parse_key(&mut fields) {
            Ok(key) => key,
            Err(message) => return HostFile::Refused(line_number, message.into()),
        };
        if let Some(refused) = pins.record(marker, line_number, &recorded, presented) {
            return refused;
        }
    }
    pins.verdict()
}

/// Whether the key a line holds, which could not be read, is of another type than `presented`:
/// the type the line names is also the one its key begins with, as every encoded key does.
fn names_another_type(mut fields: std::str::SplitWhitespace<'_>, presented: &PublicKey) -> bool {
    let (Some(kind), Some(encoded)) = (fields.next(), fields.next()) else {
        return false;
    };
    let named = [&(kind.len() as u32).to_be_bytes(), kind.as_bytes()].concat();
    kind != presented.algorithm().as_str()
        && BASE64
            .decode(encoded.as_bytes())
            .is_ok_and(|key| key.starts_with(&named))
}

/// The first `@revoked` line of a file that refuses the key presented, and why: it names the
/// host with that key, or it cannot be read and might. Only for a file that does not decide:
/// nothing else it says counts, so no other line of it, broken or not, stops the host.
fn revoked_in(
    bytes: &[u8],
    host: &str,
    port: u16,
    presented: &PublicKey,
) -> Option<(usize, String)> {
    let host = host_name(host, port);
    let unreadable = |message: &str| Some(format!("this @revoked line cannot be read: {message}"));
    let refuses = |line: &[u8]| {
        let mut words = line
            .split(u8::is_ascii_whitespace)
            .filter(|w| !w.is_empty());
        if words.next() != Some(b"@revoked") {
            return None;
        }
        let Ok(content) = host_fields(line) else {
            return unreadable("invalid host key entry");
        };
        let (_, patterns, fields) = entry(&content)?;
        let named = host_matches(patterns, &host);
        if named == Ok(false) {
            return None;
        }
        match (parse_key(&mut fields.clone()), named) {
            (Ok((_, _, key)), _) if key.key_data() != presented.key_data() => None,
            (Ok(_), Ok(_)) => Some(REVOKED.to_string()),
            (Ok(_), Err(message)) => unreadable(message),
            (Err(_), _) if names_another_type(fields, presented) => None,
            (Err(message), _) => unreadable(message),
        }
    };
    bytes
        .split(|b| *b == b'\n')
        .enumerate()
        .find_map(|(index, line)| refuses(line).map(|why| (index + 1, why)))
}

/// One of the person's own files; `None` if it does not exist.
fn read_own(file: &Path, hop: usize, host: &str) -> Result<Option<Vec<u8>>, SshError> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(SshError::Hop {
            hop,
            host: host.to_string(),
            message: format!("could not read {}: {e}", file.display()),
        }),
    }
}

/// What one file says about a hop's key.
enum Decision {
    /// It pins the key presented, and no other for the host.
    Trusted,
    /// It does not name the host (or does not exist).
    Unknown,
    /// It pins another key, refuses the key, or cannot be read: the reason is in `outcome`.
    Stopped,
}

/// Reads one file and checks the presented key against it.
fn decide(
    file: &Path,
    hop: usize,
    host: &str,
    port: u16,
    key: &PublicKey,
    outcome: &Mutex<Option<SshError>>,
) -> Decision {
    let stop = |error: SshError| {
        *outcome.lock().expect("lock poisoned") = Some(error);
        Decision::Stopped
    };
    let bytes = match read_own(file, hop, host) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Decision::Unknown,
        Err(error) => return stop(error),
    };
    let content = match host_fields(&bytes) {
        Ok(content) => content,
        Err(line) => {
            return stop(SshError::Hop {
                hop,
                host: host.to_string(),
                message: format!("{}:{line}: invalid host key entry", file.display()),
            });
        }
    };
    decide_verdict(
        file,
        check_contents(&content, host, port, key),
        hop,
        host,
        outcome,
    )
}

fn decide_verdict(
    file: &Path,
    verdict: HostFile,
    hop: usize,
    host: &str,
    outcome: &Mutex<Option<SshError>>,
) -> Decision {
    let stop = |error: SshError| {
        *outcome.lock().expect("lock poisoned") = Some(error);
        Decision::Stopped
    };
    match verdict {
        HostFile::Trusted => Decision::Trusted,
        HostFile::Unknown => Decision::Unknown,
        HostFile::Changed(line) => stop(SshError::HostKeyChanged {
            hop,
            host: host.to_string(),
            file: file.to_path_buf(),
            line,
        }),
        HostFile::Refused(line, message) => stop(SshError::Hop {
            hop,
            host: host.to_string(),
            message: format!("{}:{line}: {message}", file.display()),
        }),
    }
}

/// Checks a hop's key. Returns `true` if it is accepted; otherwise leaves the reason in
/// `outcome` (russh only accepts a boolean).
pub(crate) async fn verify(
    known: &KnownHosts,
    ui: &Arc<dyn Interaction>,
    hop: usize,
    host: &str,
    port: u16,
    key: &PublicKeyOrCertificate,
    outcome: &Mutex<Option<SshError>>,
) -> bool {
    // With a host certificate, the public key it certifies is checked. Host authorities
    // (`@cert-authority`) are not supported yet.
    let key: PublicKey = match key {
        PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
        PublicKeyOrCertificate::Certificate(cert) => PublicKey::new(cert.public_key().clone(), ""),
    };
    let decide = |file: &PathBuf| decide(file, hop, host, port, &key, outcome);
    // Every team's file first, all of them (ADR-075): a key one pins differently blocks even
    // when another pins the one presented, so no open folder's pins can be outvoted. With one
    // folder open this is the first file, as before.
    let mut pinned_by_a_team = false;
    for file in &known.team_files {
        match decide_verdict(&file.path, file.check(host, port, &key), hop, host, outcome) {
            Decision::Trusted => pinned_by_a_team = true,
            Decision::Unknown => {}
            Decision::Stopped => return false,
        }
    }
    // Then the user's and SpelaionDB's: the first that names the host decides.
    let mut own = known.own_files();
    let mut trusted = pinned_by_a_team;
    while !trusted && let Some(file) = own.next() {
        match decide(file) {
            Decision::Trusted => trusted = true,
            Decision::Unknown => {}
            Decision::Stopped => return false,
        }
    }
    if trusted {
        // A pin does not bring back a revoked key: the files that did not get to decide are
        // read for that alone. One that exists and cannot be read refuses, since it may
        // revoke the key.
        for file in own {
            let refused = match read_own(file, hop, host) {
                Ok(bytes) => bytes
                    .and_then(|bytes| revoked_in(&bytes, host, port, &key))
                    .map(|(line, why)| SshError::Hop {
                        hop,
                        host: host.to_string(),
                        message: format!("{}:{line}: {why}", file.display()),
                    }),
                Err(error) => Some(error),
            };
            if refused.is_some() {
                *outcome.lock().expect("lock poisoned") = refused;
                return false;
            }
        }
        return true;
    }

    // SpelaionDB writes no hybrid line (SDB-639): a server no file names, which presents only a
    // hybrid key (it is asked for one last), is refused before anyone is asked.
    if is_hybrid(&key.algorithm()) {
        *outcome.lock().expect("lock poisoned") = Some(SshError::Hop {
            hop,
            host: host.to_string(),
            message: format!(
                "unknown server, and it presented only a post-quantum hybrid host key ({}), \
                 which SpelaionDB does not store: pin it in ~/.ssh/known_hosts or the team's \
                 .spelaion/known_hosts (for example by connecting once with OpenSSH 10.6 or later)",
                key.algorithm()
            ),
        });
        return false;
    }
    let info = HostInfo {
        hop,
        host: host.to_string(),
        port,
        algorithm: key.algorithm().to_string(),
        fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
    };
    if !ui.confirm_unknown_host(&info).await {
        *outcome.lock().expect("lock poisoned") = Some(SshError::HostKeyRejected {
            hop,
            host: host.to_string(),
        });
        return false;
    }
    if let Some(parent) = known.app_file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) =
        russh::keys::known_hosts::learn_known_hosts_path(host, port, &key, &known.app_file)
    {
        *outcome.lock().expect("lock poisoned") = Some(SshError::Hop {
            hop,
            host: host.to_string(),
            message: format!(
                "could not store the fingerprint in {}: {e}",
                known.app_file.display()
            ),
        });
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{
        HostFile, KnownHosts, KnownHostsFile, check_contents, host_fields, pinned, pinned_in,
    };
    use russh::keys::{Algorithm, EcdsaCurve};

    const ED: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
    const OTHER: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIA6rWI3G1sz07DnfFlrouTcysQlj2P+jpNSOEWD9OJ3X";
    const ECDSA: &str = "AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBHwf2HMM5TRXvo2SQJjsNkiDD5KqiiNjrGVv3UUh+mMT5RHxiRtOnlqvjhQtBq0VpmpCV/PwUdhOig4vkbqAcEc=";

    /// Two `ssh-mldsa44-ed25519` public keys made with OpenSSH 10.6's `ssh-keygen`.
    const HYBRID_KEYS: &str = include_str!("../tests/fixtures/hybrid_host_keys.pub");

    /// The `n`th hybrid key's base64.
    fn hybrid(n: usize) -> &'static str {
        HYBRID_KEYS
            .lines()
            .nth(n)
            .and_then(|line| line.split_whitespace().nth(1))
            .expect("a hybrid key")
    }

    fn key(encoded: &str) -> russh::keys::PublicKey {
        russh::keys::parse_public_key_base64(encoded).unwrap()
    }

    /// The key types a file pins for a host, as the hop asks for them.
    fn pinned_types(content: &str, host: &str, port: u16) -> Option<Vec<Algorithm>> {
        pinned_in(content, host, port).map(|pins| pins.algorithms)
    }

    #[test]
    fn a_hybrid_pin_alone_authenticates_the_host_and_keeps_the_classical_lines() {
        let (h, h2) = (hybrid(0), hybrid(1));
        assert_eq!(key(h).algorithm(), Algorithm::MlDsa44Ed25519);
        // A classical line before and after the hybrid one, as OpenSSH 10.6 leaves them.
        let mixed = format!(
            "server ssh-ed25519 {ED}\nserver ssh-mldsa44-ed25519 {h}\nserver ecdsa-sha2-nistp256 {ECDSA}\n"
        );
        assert_eq!(
            check_contents(&mixed, "server", 22, &key(h)),
            HostFile::Trusted
        );
        // The classical key a classical line pins no longer authenticates the host: a changed
        // key, at the hybrid line.
        assert_eq!(
            check_contents(&mixed, "server", 22, &key(ED)),
            HostFile::Changed(2)
        );
        assert_eq!(
            check_contents(&mixed, "server", 22, &key(h2)),
            HostFile::Changed(2)
        );
        // Another host's hybrid line changes nothing for this one.
        let elsewhere = format!("other ssh-mldsa44-ed25519 {h}\nserver ssh-ed25519 {ED}\n");
        assert_eq!(
            check_contents(&elsewhere, "server", 22, &key(ED)),
            HostFile::Trusted
        );
        // A revoked hybrid key is refused like any other.
        let revoked = format!("{mixed}@revoked server ssh-mldsa44-ed25519 {h}\n");
        assert!(matches!(
            check_contents(&revoked, "server", 22, &key(h)),
            HostFile::Refused(4, _)
        ));
        // A hybrid authority is read, and pins nothing, as any authority (SpelaionDB asks for
        // no host certificate).
        let authority = format!("@cert-authority server ssh-mldsa44-ed25519 {h}\n");
        assert!(matches!(
            check_contents(&authority, "server", 22, &key(h)),
            HostFile::Refused(1, _)
        ));
        assert_eq!(
            check_contents(&format!("{authority}{mixed}"), "server", 22, &key(h)),
            HostFile::Trusted
        );
    }

    #[test]
    fn a_team_file_applies_the_same_hybrid_rule() {
        let dir = std::env::temp_dir().join(format!("spelaion-hybrid-team-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("known_hosts");
        let h = hybrid(0);
        std::fs::write(
            &path,
            format!(
                "server ssh-ed25519 {ED}\nserver ssh-mldsa44-ed25519 {h}\n@cert-authority *.example.com ssh-mldsa44-ed25519 {h}\n"
            ),
        )
        .unwrap();
        let file = KnownHostsFile::read(path).unwrap().unwrap();
        assert_eq!(file.check("server", 22, &key(h)), HostFile::Trusted);
        assert_eq!(file.check("server", 22, &key(ED)), HostFile::Changed(2));
        assert_eq!(
            file.pin_fields().nth(1),
            Some(("server ssh-mldsa44-ed25519".into(), h.into()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pinned_hybrid_key_is_asked_for_alone() {
        let h = hybrid(0);
        let content = format!(
            "server ssh-ed25519 {ED}\nserver ssh-mldsa44-ed25519 {h}\nserver ecdsa-sha2-nistp256 {ECDSA}\nother ssh-ed25519 {ED}\n"
        );
        let pins = pinned_in(&content, "server", 22).unwrap();
        assert_eq!(pins.algorithms, [Algorithm::MlDsa44Ed25519]);
        assert_eq!(pins.hybrid_line, Some(2));
        assert_eq!(
            pinned_types(&content, "other", 22),
            Some(vec![Algorithm::Ed25519])
        );
        // In the file that decides: a team's that names the host wins over the user's hybrid.
        let dir =
            std::env::temp_dir().join(format!("spelaion-hybrid-asked-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let user = dir.join("user");
        std::fs::write(&user, &content).unwrap();
        let team = dir.join("team");
        std::fs::write(&team, format!("server ssh-ed25519 {ED}\n")).unwrap();
        let mut known = KnownHosts {
            team_files: Vec::new(),
            user_file: Some(user.clone()),
            app_file: dir.join("missing"),
        };
        let from_user = pinned(&known, "server", 22);
        assert_eq!(from_user.algorithms, [Algorithm::MlDsa44Ed25519]);
        assert_eq!(from_user.hybrid, Some((user, 2)));
        known.team_files = vec![KnownHostsFile::read(team).unwrap().unwrap()];
        let from_team = pinned(&known, "server", 22);
        assert_eq!(from_team.algorithms, [Algorithm::Ed25519]);
        assert_eq!(from_team.hybrid, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mldsa87_p384_stays_off() {
        // Not an OpenSSH key type yet: it is never asked for (nor pinned), and it is not the
        // hybrid type whose pin decides alone.
        let mut pins = super::HostPins::default();
        pins.add(Algorithm::MlDsa87P384, 1);
        assert!(pins.algorithms.is_empty());
        assert_eq!(pins.hybrid_line, None);
        assert!(!super::is_hybrid(&Algorithm::MlDsa87P384));
    }

    /// A server no file names, which presents only a hybrid key, is refused before the
    /// question: SpelaionDB writes no hybrid line.
    #[tokio::test]
    async fn an_unknown_hosts_hybrid_key_is_never_learned() {
        let dir =
            std::env::temp_dir().join(format!("spelaion-hybrid-unknown-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let known = KnownHosts {
            team_files: Vec::new(),
            user_file: None,
            app_file: dir.join("known_hosts"),
        };
        struct Accepts;
        #[async_trait::async_trait]
        impl crate::Interaction for Accepts {
            async fn confirm_unknown_host(&self, _host: &crate::HostInfo) -> bool {
                panic!("a hybrid key is refused before the question")
            }
            async fn ask_secret(&self, _request: &crate::SecretRequest) -> Option<crate::Secret> {
                None
            }
        }
        let ui: std::sync::Arc<dyn crate::Interaction> = std::sync::Arc::new(Accepts);
        let presented = russh::keys::PublicKeyOrCertificate::PublicKey {
            key: key(hybrid(0)),
            hash_alg: None,
        };
        let outcome = std::sync::Mutex::new(None);
        assert!(!super::verify(&known, &ui, 0, "server", 22, &presented, &outcome).await);
        match outcome.into_inner().unwrap() {
            Some(crate::SshError::Hop { message, .. }) => {
                assert!(message.contains("does not store"), "{message}")
            }
            other => panic!("{other:?}"),
        }
        assert!(!known.app_file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn matches_all_pins_and_reports_the_real_line() {
        let key = russh::keys::parse_public_key_base64(ED).unwrap();
        let content = format!(
            "# comment\n[server]:2222 ssh-ed25519 {OTHER}\n[server]:2222\tssh-ed25519   {ED} a comment\n"
        );
        assert_eq!(
            check_contents(&content, "server", 2222, &key),
            HostFile::Trusted
        );
        let different = format!("# comment\n[server]:2222 ecdsa-sha2-nistp256 {ECDSA}\n");
        assert_eq!(
            check_contents(&different, "server", 2222, &key),
            HostFile::Changed(2)
        );
        assert_eq!(
            check_contents(&different, "server", 22, &key),
            HostFile::Unknown
        );
    }

    #[test]
    fn hashes_patterns_and_negations_follow_host_identity() {
        let key = russh::keys::parse_public_key_base64(
            "AAAAC3NzaC1lZDI1NTE5AAAAILIG2T/B0l0gaqj3puu510tu9N1OkQ4znY3LYuEm5zCF",
        )
        .unwrap();
        let hashed = "|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak= ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILIG2T/B0l0gaqj3puu510tu9N1OkQ4znY3LYuEm5zCF\n";
        assert_eq!(
            check_contents(hashed, "example.com", 22, &key),
            HostFile::Trusted
        );
        assert_eq!(
            check_contents(hashed, "EXAMPLE.COM", 22, &key),
            HostFile::Trusted
        );
        let port_hash = "|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|cWdlgozUJaXmY2T4RZ/Zx2hQhyE= ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILIG2T/B0l0gaqj3puu510tu9N1OkQ4znY3LYuEm5zCF\n";
        assert_eq!(
            check_contents(port_hash, "EXAMPLE.COM", 2222, &key),
            HostFile::Trusted
        );
        assert_eq!(
            check_contents(port_hash, "example.com", 22, &key),
            HostFile::Unknown
        );
        assert_eq!(
            check_contents(hashed, "elsewhere.com", 22, &key),
            HostFile::Unknown
        );
        let patterns = format!("*.example.com,!bad.example.com ssh-ed25519 {OTHER}\n");
        assert_eq!(
            check_contents(&patterns, "GOOD.example.com", 22, &key),
            HostFile::Changed(1)
        );
        assert_eq!(
            check_contents(&patterns, "bad.example.com", 22, &key),
            HostFile::Unknown
        );
        let invalid_hash = "|1|YQ==|YQ== ssh-ed25519 AAAA\n";
        assert!(matches!(
            check_contents(invalid_hash, "example.com", 22, &key),
            HostFile::Refused(1, _)
        ));
    }

    #[test]
    fn invalid_revoked_and_unsupported_entries_never_authorize_a_host() {
        let key = russh::keys::parse_public_key_base64(ED).unwrap();
        let invalid = format!("server ssh-ed25519 {ED}\nserver ssh-ed25519 invalid\n");
        assert!(matches!(
            check_contents(&invalid, "server", 22, &key),
            HostFile::Refused(2, _)
        ));
        let revoked = format!("server ssh-ed25519 {ED}\n@revoked server ssh-ed25519 {ED}\n");
        assert!(matches!(
            check_contents(&revoked, "server", 22, &key),
            HostFile::Refused(2, _)
        ));
        let ca = format!("@cert-authority server ssh-ed25519 {ED}\n");
        assert!(matches!(
            check_contents(&ca, "server", 22, &key),
            HostFile::Refused(1, _)
        ));
        let with_pin = format!("{ca}server ssh-ed25519 {ED}\n");
        assert_eq!(
            check_contents(&with_pin, "server", 22, &key),
            HostFile::Trusted
        );
    }

    #[test]
    fn non_utf8_comments_are_ignored_but_invalid_fields_are_rejected() {
        let key = russh::keys::parse_public_key_base64(ED).unwrap();
        let mut bytes = b"# comment with non-utf8 \xff\nserver ssh-ed25519 ".to_vec();
        bytes.extend_from_slice(ED.as_bytes());
        bytes.extend_from_slice(b" comment with non-utf8 \xff\n");
        let content = host_fields(&bytes).unwrap();
        assert_eq!(
            check_contents(&content, "server", 22, &key),
            HostFile::Trusted
        );
        assert_eq!(host_fields(b"server ssh-ed25519 \xff\n"), Err(1));
    }

    const P256: Algorithm = Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP256,
    };
    const RSA: Algorithm = Algorithm::Rsa { hash: None };

    #[test]
    fn pinned_types_follow_the_hosts_lines_by_port_hash_wildcard_and_negation() {
        let content = format!(
            "# server ssh-ed25519 {ED}\n\
             server ecdsa-sha2-nistp256 {ECDSA}\n\
             [server]:2222 ssh-rsa AAAA\n\
             server,other ssh-rsa AAAA\n\
             server ecdsa-sha2-nistp256 {ECDSA}\n\
             *.example.com,!bad.example.com ssh-ed25519 {ED}\n\
             |1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak= ecdsa-sha2-nistp256 {ECDSA}\n\
             |1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|cWdlgozUJaXmY2T4RZ/Zx2hQhyE= ssh-rsa AAAA\n"
        );
        // In line order, each type once; another port is another host.
        assert_eq!(pinned_types(&content, "server", 22), Some(vec![P256, RSA]));
        assert_eq!(pinned_types(&content, "server", 2222), Some(vec![RSA]));
        assert_eq!(pinned_types(&content, "other", 22), Some(vec![RSA]));
        assert_eq!(
            pinned_types(&content, "GOOD.example.com", 22),
            Some(vec![Algorithm::Ed25519])
        );
        assert_eq!(pinned_types(&content, "bad.example.com", 22), None);
        // Hashed names, with and without a port (the same hashes as above).
        assert_eq!(pinned_types(&content, "example.com", 22), Some(vec![P256]));
        assert_eq!(pinned_types(&content, "example.com", 2222), Some(vec![RSA]));
        assert_eq!(pinned_types(&content, "nowhere", 22), None);
    }

    #[test]
    fn markers_pin_no_type_but_still_name_the_host() {
        let content = format!(
            "@revoked server ssh-rsa AAAA\n@cert-authority server ssh-ed25519 {ED}\n@revoked\n"
        );
        assert_eq!(pinned_types(&content, "server", 22), Some(vec![]));
        let with_pin = format!("{content}server ecdsa-sha2-nistp256 {ECDSA}\n");
        assert_eq!(pinned_types(&with_pin, "server", 22), Some(vec![P256]));
        // A line verify refuses (an invalid hash) makes the file decide, with nothing pinned.
        assert_eq!(
            pinned_types("|1|YQ==|YQ== ssh-rsa AAAA\n", "server", 22),
            Some(vec![])
        );
    }

    #[test]
    fn the_first_file_that_names_the_host_decides_its_types() {
        let dir = std::env::temp_dir().join(format!("spelaion-pinned-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let team = dir.join("team");
        let user = dir.join("user");
        std::fs::write(&team, format!("server ecdsa-sha2-nistp256 {ECDSA}\n")).unwrap();
        std::fs::write(
            &user,
            format!("server ssh-ed25519 {ED}\nelsewhere ssh-rsa AAAA\n"),
        )
        .unwrap();
        let known = KnownHosts {
            team_files: vec![KnownHostsFile::read(team).unwrap().unwrap()],
            user_file: Some(user),
            app_file: dir.join("missing"),
        };
        assert_eq!(pinned(&known, "server", 22).algorithms, [P256]);
        assert_eq!(pinned(&known, "elsewhere", 22).algorithms, [RSA]);
        assert!(pinned(&known, "unknown", 22).algorithms.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn verification_uses_the_same_immutable_entries_as_review() {
        let dir =
            std::env::temp_dir().join(format!("spelaion-reviewed-hosts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("team");
        let mut contents = format!("server ssh-ed25519 {ED}").into_bytes();
        contents.extend_from_slice(b" comment \xff\n");
        std::fs::write(&path, contents).unwrap();

        let reviewed = KnownHostsFile::read(path.clone()).unwrap().unwrap();
        assert_eq!(
            reviewed.pin_fields().collect::<Vec<_>>(),
            [("server ssh-ed25519".into(), ED.into())]
        );

        // The verifier only sees the parsed value already reviewed.
        std::fs::write(&path, format!("server ssh-ed25519 {OTHER}\n")).unwrap();
        let known = KnownHosts {
            team_files: vec![reviewed],
            user_file: None,
            app_file: dir.join("missing"),
        };
        let key = russh::keys::PublicKeyOrCertificate::PublicKey {
            key: russh::keys::parse_public_key_base64(ED).unwrap(),
            hash_alg: None,
        };
        let ui: std::sync::Arc<dyn crate::Interaction> = std::sync::Arc::new(crate::NonInteractive);
        let outcome = std::sync::Mutex::new(None);
        assert!(super::verify(&known, &ui, 0, "server", 22, &key, &outcome).await);
        assert!(outcome.into_inner().unwrap().is_none());
        assert!(!known.app_file.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What `verify` says of the key `ED` for `server`, with these teams' files (in order) and
    /// a user's file that pins `ED`; an unknown host is refused (no dialog).
    async fn verdict(
        team_files: Vec<std::path::PathBuf>,
        dir: &std::path::Path,
    ) -> Result<(), crate::SshError> {
        let user = dir.join("user");
        std::fs::write(&user, format!("server ssh-ed25519 {ED}\n")).unwrap();
        presenting_ed(&KnownHosts {
            team_files: team_files
                .into_iter()
                .map(|path| KnownHostsFile::read(path).unwrap().unwrap())
                .collect(),
            user_file: Some(user),
            app_file: dir.join("missing"),
        })
        .await
    }

    /// What `verify` says of the key `ED` for `server`; an unknown host is refused (no dialog).
    async fn presenting_ed(known: &KnownHosts) -> Result<(), crate::SshError> {
        let ui: std::sync::Arc<dyn crate::Interaction> = std::sync::Arc::new(crate::NonInteractive);
        let key = russh::keys::PublicKeyOrCertificate::PublicKey {
            key: russh::keys::parse_public_key_base64(ED).unwrap(),
            hash_alg: None,
        };
        let outcome = std::sync::Mutex::new(None);
        if super::verify(known, &ui, 0, "server", 22, &key, &outcome).await {
            Ok(())
        } else {
            Err(outcome.into_inner().unwrap().expect("a refusal says why"))
        }
    }

    /// With several folders open (ADR-075), every folder's file is read: a key any of them
    /// pins differently blocks, whichever comes first and whatever the others or the user's
    /// own file say. One folder's file decides as before.
    #[tokio::test]
    async fn a_key_any_open_folder_pins_differently_blocks() {
        let dir =
            std::env::temp_dir().join(format!("spelaion-folders-hosts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, content: String| {
            let path = dir.join(name);
            std::fs::write(&path, content).unwrap();
            path
        };
        let a = write("a", format!("server ssh-ed25519 {ED}\n"));
        let b = write("b", format!("server ssh-ed25519 {OTHER}\n"));
        let silent = write("silent", format!("elsewhere ssh-ed25519 {OTHER}\n"));
        let blocked_by = |result: Result<(), crate::SshError>, file: &std::path::Path| match result
        {
            Err(crate::SshError::HostKeyChanged { file: named, .. }) => assert_eq!(named, file),
            other => panic!(
                "expected a changed key in {}, got {other:?}",
                file.display()
            ),
        };

        // One folder: its pin decides, as before several could be open.
        verdict(vec![a.clone()], &dir).await.unwrap();
        blocked_by(verdict(vec![b.clone()], &dir).await, &b);
        // Two: the folder that pins another key blocks, in either order, even though the
        // other folder and the user's file pin the key presented.
        blocked_by(verdict(vec![a.clone(), b.clone()], &dir).await, &b);
        blocked_by(verdict(vec![b.clone(), a.clone()], &dir).await, &b);
        // A folder that does not name the host leaves it to the others.
        verdict(vec![silent.clone(), a.clone()], &dir)
            .await
            .unwrap();
        // No folder names it: the user's file decides, as before.
        verdict(vec![silent.clone()], &dir).await.unwrap();
        verdict(Vec::new(), &dir).await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder of files for one test, removed at its end.
    struct Files(std::path::PathBuf);

    impl Files {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("spelaion-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// The teams', the user's and SpelaionDB's files with these contents; `None`: no file.
        fn known(&self, team: Option<&str>, user: Option<&[u8]>, app: Option<&[u8]>) -> KnownHosts {
            let write = |name: &str, content: Option<&[u8]>| {
                let path = self.0.join(name);
                let _ = std::fs::remove_file(&path);
                if let Some(content) = content {
                    std::fs::write(&path, content).unwrap();
                }
                path
            };
            KnownHosts {
                team_files: team
                    .map(|team| write("team", Some(team.as_bytes())))
                    .map(|path| KnownHostsFile::read(path).unwrap().unwrap())
                    .into_iter()
                    .collect(),
                user_file: Some(write("user", user)),
                app_file: write("app", app),
            }
        }
    }

    impl Drop for Files {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The refusal of a line: it names the file and the line, and says `why`.
    fn refused_at(
        result: Result<(), crate::SshError>,
        file: &std::path::Path,
        line: usize,
        why: &str,
    ) {
        match result {
            Err(crate::SshError::Hop { message, .. }) => assert!(
                message.starts_with(&format!("{}:{line}: ", file.display()))
                    && message.contains(why),
                "{message}"
            ),
            other => panic!("expected {}:{line} to refuse: {other:?}", file.display()),
        }
    }

    /// A pin in the file that decides does not bring back a key another file revokes.
    #[tokio::test]
    async fn a_revoked_key_is_refused_whichever_file_revokes_it() {
        let files = Files::new("revoked-anywhere");
        let pin = format!("server ssh-ed25519 {ED}\n");
        let revoked = "the server key is revoked";
        // By name, for every host, and by a hashed name (`server`, as `ssh-keygen -H` writes it).
        for hosts in [
            "server",
            "*",
            "|1|c3BlbGFpb24tdGVzdC1zYWx0|MOod7BmCzvIwYqtu0P0VPmDSTJ8=",
        ] {
            let revoke = format!("# an old key\n@revoked {hosts} ssh-ed25519 {ED}\n");
            let revoke = revoke.as_bytes();

            // The team pins it; the user's file or SpelaionDB's revokes it.
            let known = files.known(Some(&pin), Some(revoke), None);
            let user = known.user_file.clone().unwrap();
            refused_at(presenting_ed(&known).await, &user, 2, revoked);
            let known = files.known(Some(&pin), Some(pin.as_bytes()), Some(revoke));
            refused_at(presenting_ed(&known).await, &known.app_file, 2, revoked);

            // The user's file pins it; SpelaionDB's revokes it.
            let known = files.known(None, Some(pin.as_bytes()), Some(revoke));
            refused_at(presenting_ed(&known).await, &known.app_file, 2, revoked);
        }
    }

    /// A line that may revoke the key presented, and cannot be read, refuses it; nothing else
    /// a file that does not decide holds stops a host another file pins.
    #[tokio::test]
    async fn a_file_that_does_not_decide_only_refuses_what_it_may_revoke() {
        let files = Files::new("revoked-lines");
        let pin = format!("server ssh-ed25519 {ED}\n");
        let not_utf8 = |text: &str| [text.as_bytes(), b"\xff\n"].concat();
        let future = data_encoding::BASE64.encode(b"\0\0\0\x0assh-future\0\0\0\x03key");

        for harmless in [
            format!("@revoked server ssh-ed25519 {OTHER}\n").into_bytes(),
            format!("@revoked elsewhere ssh-ed25519 {ED}\n").into_bytes(),
            format!("@revoked [server]:2222 ssh-ed25519 {ED}\n").into_bytes(),
            // Another key, though its hosts cannot be read.
            format!("@revoked |1|YQ==|YQ== ssh-ed25519 {OTHER}\n").into_bytes(),
            // A key type this build does not read is not the key presented.
            format!("@revoked server ssh-future {future}\n").into_bytes(),
            // A broken line of another host, and broken lines that revoke nothing.
            b"@revoked elsewhere ssh-ed25519 AAAA\n".to_vec(),
            b"server ssh-ed25519 AAAA\n|1|YQ==|YQ== ssh-ed25519 AAAA\n".to_vec(),
            not_utf8("server ssh-ed25519 "),
            not_utf8("# @revoked server ssh-ed25519 "),
            b"@revoked\n".to_vec(),
            // Pinned otherwise: the file that decides wins, as before.
            format!("server ssh-ed25519 {OTHER}\n").into_bytes(),
        ] {
            let said = String::from_utf8_lossy(&harmless).into_owned();
            let known = files.known(Some(&pin), Some(&harmless), Some(&harmless));
            assert!(presenting_ed(&known).await.is_ok(), "{said}");
            let known = files.known(None, Some(pin.as_bytes()), Some(&harmless));
            assert!(presenting_ed(&known).await.is_ok(), "{said}");
        }

        for broken in [
            b"@revoked server ssh-ed25519 AAAA\n".to_vec(),
            b"@revoked server\n".to_vec(),
            format!("@revoked server ssh-rsa {ED}\n").into_bytes(),
            format!("@revoked |1|YQ==|YQ== ssh-ed25519 {ED}\n").into_bytes(),
            not_utf8("@revoked server ssh-ed25519 "),
        ] {
            let known = files.known(Some(&pin), Some(&broken), None);
            let user = known.user_file.clone().unwrap();
            refused_at(presenting_ed(&known).await, &user, 1, "cannot be read");
        }
    }

    /// A file that exists and cannot be read may revoke the key: the host is refused, and the
    /// message names the file. One that does not exist revokes nothing.
    #[tokio::test]
    async fn a_file_that_cannot_be_read_refuses_a_host_another_pins() {
        let files = Files::new("revoked-unreadable");
        let pin = format!("server ssh-ed25519 {ED}\n");
        presenting_ed(&files.known(Some(&pin), None, None))
            .await
            .unwrap();
        // A folder in its place: reading it fails on every system.
        let folder = files.0.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        let known = KnownHosts {
            user_file: Some(folder.clone()),
            ..files.known(Some(&pin), None, None)
        };
        match presenting_ed(&known).await {
            Err(crate::SshError::Hop { message, .. }) => assert!(
                message.starts_with(&format!("could not read {}: ", folder.display())),
                "{message}"
            ),
            other => panic!("expected the unreadable file to refuse: {other:?}"),
        }
        // Another key than the pinned one is said as such, whatever else cannot be read.
        let known = KnownHosts {
            user_file: Some(folder),
            ..files.known(Some(&format!("server ssh-ed25519 {OTHER}\n")), None, None)
        };
        assert!(matches!(
            presenting_ed(&known).await,
            Err(crate::SshError::HostKeyChanged { line: 1, .. })
        ));
    }
}
