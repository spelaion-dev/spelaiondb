//! Google credentials, held by the core (ADR-095).
//!
//! A Google engine's connection (Firestore) reaches either Google's own host, which the
//! resolver fixed with its port and TLS, or an emulator the file named, which takes no
//! credential. For Google's host the connection's password is one of:
//!
//! - **a service account key** (JSON whose `type` is `service_account`): the core parses it, keeps
//!   its private key in memory in this module only, and signs one-hour tokens with it
//!   ("self-signed JWTs", which Google's APIs accept without a call to its token endpoint). The
//!   plugin is given a token, never the key, and [`Renewing`] gives it a new one before the last
//!   one expires;
//! - **an access token** (a user's login, as `gcloud auth print-access-token` prints it): given to
//!   the plugin as it is. When it came from an `env:`, `op://` or `cmd:` reference, [`Renewing`]
//!   reads the reference again before the token expires (`spelaion-config`'s `renewal.rs`, which
//!   checks trust and the file each time); from the keychain or `prompt` it is not renewed.
//!
//! Anything else is refused, with a reason that never repeats the secret.

use std::sync::{Arc, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde_json::{Value, json};
use spelaion_config::{Engine, PasswordRenewal, RenewalError};
use spelaion_driver_api::{
    CancelHandle, Capabilities, ConnectParams, Connection, Dependencies, DriverError, EventStream,
    ExecOptions, InsertTarget, KeepAlive, NameFilter, ObjectInfo, ObjectProperty, Partitioning,
    PlanMode, ReferencingKey, Result, SchemaColumn, SchemaInfo, SchemaObject, Secret, ServerObject,
    TableInfo, TextRows, TransactionState,
};

/// How long a token the core signs lasts: the most Google takes.
const TOKEN_LIFETIME: Duration = Duration::from_secs(3600);

/// When a token is replaced: ten minutes before a signed one would expire, and 50 minutes after
/// a reference was last read (ADR-095, point 4).
const RENEW_AFTER: Duration = Duration::from_secs(50 * 60);

/// How long a failed renewal waits before it is tried again; the session keeps its token.
const RETRY_AFTER: Duration = Duration::from_secs(60);

/// The Google host a credential of `engine` may be sent to, for the engines that have one.
pub(crate) fn google_host(engine: Engine) -> Option<&'static str> {
    match engine {
        Engine::Firestore => Some(spelaion_config::FIRESTORE_HOST),
        Engine::Postgres
        | Engine::Sqlite
        | Engine::Mysql
        | Engine::Mariadb
        | Engine::Duckdb
        | Engine::Sqlserver
        | Engine::Mongodb
        | Engine::Clickhouse
        | Engine::Redis
        | Engine::Trino
        | Engine::Presto
        | Engine::Oracle
        | Engine::Libsql
        | Engine::Cassandra
        | Engine::Tdengine
        | Engine::Flightsql
        | Engine::Dremio
        | Engine::Gizmosql
        | Engine::Neo4j
        | Engine::Hive
        | Engine::Spark
        | Engine::Kyuubi
        | Engine::Impala
        | Engine::Databend
        // Spanner sends its token to the host its connection names until it moves to ADR-095
        // in an item of its own.
        | Engine::Spanner
        | Engine::Elasticsearch
        | Engine::Couchdb
        | Engine::Opensearch
        | Engine::Solr
        | Engine::Meilisearch
        | Engine::H2
        | Engine::Hsqldb
        | Engine::External
        | Engine::Firebird
        | Engine::Orientdb
        | Engine::Couchbase
        | Engine::Surrealdb
        | Engine::Harper => None,
    }
}

/// A Google credential, as the core read it from the connection's password.
pub(crate) enum Credential {
    Key(Box<ServiceAccountKey>),
    Token(Secret),
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Credential::Key(key) => write!(f, "Key({})", key.client_email),
            Credential::Token(_) => f.write_str("Token(***)"),
        }
    }
}

/// A service account's key: what signs its tokens.
pub(crate) struct ServiceAccountKey {
    pub(crate) client_email: String,
    private_key_id: String,
    key: RsaKeyPair,
}

/// Reads a credential from the connection's password (ADR-095, point 1). The error says what is
/// wrong without the value.
pub(crate) fn parse(secret: &Secret) -> std::result::Result<Credential, String> {
    let text = secret.expose().trim();
    if text.starts_with('{') {
        return parse_key(text).map(|key| Credential::Key(Box::new(key)));
    }
    if text.is_empty() {
        return Err("the credential is empty".into());
    }
    if text.contains(['\\', ':', ' ']) || text.contains("/.") {
        return Err(
            "the credential looks like a file's path: the key's contents are the secret, not its \
             path"
                .into(),
        );
    }
    if !text
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b))
    {
        return Err(
            "the credential is neither a service account key (JSON) nor an access token".into(),
        );
    }
    Ok(Credential::Token(Secret::new(text)))
}

/// The four fields of a service account key the core uses, from Google's JSON file.
fn key_fields(text: &str) -> std::result::Result<serde_json::Map<String, Value>, String> {
    let value: Value = serde_json::from_str(text)
        .map_err(|_| "the credential starts with { but is not JSON".to_string())?;
    let Value::Object(object) = value else {
        return Err("the credential is not a JSON object".into());
    };
    match object.get("type").and_then(Value::as_str) {
        Some("service_account") => {}
        Some(other @ ("authorized_user" | "external_account" | "impersonated_service_account")) => {
            return Err(format!(
                "a credential of type {other:?} is not taken: use a service account key or an \
                 access token (ADR-095)"
            ));
        }
        Some(_) | None => {
            return Err("the credential's JSON is not a service account key".into());
        }
    }
    let mut kept = serde_json::Map::new();
    kept.insert("type".into(), json!("service_account"));
    for name in ["client_email", "private_key_id", "private_key"] {
        match object.get(name).and_then(Value::as_str) {
            Some(value) if !value.is_empty() => {
                kept.insert(name.into(), json!(value));
            }
            Some(_) | None => {
                return Err(format!("the service account key has no {name}"));
            }
        }
    }
    if let Some(project) = object.get("project_id").and_then(Value::as_str) {
        kept.insert("project_id".into(), json!(project));
    }
    Ok(kept)
}

fn parse_key(text: &str) -> std::result::Result<ServiceAccountKey, String> {
    let fields = key_fields(text)?;
    let field = |name: &str| {
        fields
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let key = rsa_key(&field("private_key"))?;
    Ok(ServiceAccountKey {
        client_email: field("client_email"),
        private_key_id: field("private_key_id"),
        key,
    })
}

/// A PKCS#8 PEM private key, as Google writes it in a key file.
fn rsa_key(pem: &str) -> std::result::Result<RsaKeyPair, String> {
    const BEGIN: &str = "-----BEGIN PRIVATE KEY-----";
    const END: &str = "-----END PRIVATE KEY-----";
    let unreadable = || "the service account key's private key cannot be read".to_string();
    let body = pem
        .trim()
        .strip_prefix(BEGIN)
        .and_then(|rest| rest.trim_end().strip_suffix(END))
        .ok_or_else(unreadable)?;
    let base64: String = body.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let der = STANDARD.decode(base64).map_err(|_| unreadable())?;
    RsaKeyPair::from_pkcs8(&der).map_err(|_| unreadable())
}

/// What the keychain keeps of a service account key the user gave: its four fields as compact
/// JSON (ADR-095, point 1), well under Windows Credential Manager's limit for one entry. The key
/// is checked first: one the core cannot sign with is refused, not stored.
pub fn compact_service_account_key(text: &str) -> std::result::Result<Secret, String> {
    let fields = key_fields(text.trim())?;
    rsa_key(fields["private_key"].as_str().unwrap_or_default())?;
    Ok(Secret::new(Value::Object(fields).to_string()))
}

/// What the keychain keeps of a password typed for a connection of `engine`: for a Google
/// engine, a service account key's four fields ([`compact_service_account_key`]), refused when
/// it is not a key the core can sign with; anything else as it was typed. Every place the app
/// stores a typed password goes through this (ADR-095, point 1).
pub fn secret_to_keep(engine: Engine, secret: Secret) -> std::result::Result<Secret, String> {
    if google_host(engine).is_none() || !secret.expose().trim_start().starts_with('{') {
        return Ok(secret);
    }
    compact_service_account_key(secret.expose())
}

impl ServiceAccountKey {
    /// A token for `host`, valid for [`TOKEN_LIFETIME`] from `now` (seconds since the epoch).
    pub(crate) fn token(&self, host: &str, now: u64) -> std::result::Result<Secret, String> {
        let header = json!({"alg": "RS256", "typ": "JWT", "kid": self.private_key_id});
        let claims = json!({
            "iss": self.client_email,
            "sub": self.client_email,
            "aud": format!("https://{host}/"),
            "iat": now,
            "exp": now + TOKEN_LIFETIME.as_secs(),
        });
        let signed = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let mut signature = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                signed.as_bytes(),
                &mut signature,
            )
            .map_err(|_| "the service account key could not sign a token".to_string())?;
        Ok(Secret::new(format!(
            "{signed}.{}",
            URL_SAFE_NO_PAD.encode(signature)
        )))
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// What a Google engine's connection needs before its driver connects: its parameters with a
/// token for a password, and what renews it.
pub(crate) struct Prepared {
    pub(crate) params: ConnectParams,
    pub(crate) renewal: Option<Renewal>,
}

/// Where a session's next tokens come from.
pub(crate) enum Renewal {
    /// A service account key the core signs with.
    Key {
        key: Box<ServiceAccountKey>,
        host: &'static str,
    },
    /// An access token's reference, read again (`env:`, `op://`, `cmd:`).
    Reference {
        reference: PasswordRenewal,
        host: &'static str,
    },
}

/// What one renewal gave.
enum Next {
    Token(Secret),
    /// Nothing this time: tried again after [`RETRY_AFTER`].
    Retry,
    /// Nothing ever again for this session (trust revoked, the file changed).
    Stop,
}

impl Renewal {
    async fn next(&self) -> Next {
        match self {
            Renewal::Key { key, host } => match key.token(host, now()) {
                Ok(token) => Next::Token(token),
                Err(_) => Next::Retry,
            },
            Renewal::Reference { reference, host } => {
                let reference = reference.clone();
                // It reads files and may run a command (with its time limit): not on the runtime.
                let read = tokio::task::spawn_blocking(move || reference.resolve_again()).await;
                match read {
                    // The value is read as at connect: a token, or a key the core signs with.
                    Ok(Ok(secret)) => match parse(&secret) {
                        Ok(Credential::Token(token)) => Next::Token(token),
                        Ok(Credential::Key(key)) => match key.token(host, now()) {
                            Ok(token) => Next::Token(token),
                            Err(_) => Next::Retry,
                        },
                        Err(_) => Next::Retry,
                    },
                    Ok(Err(RenewalError::Stopped(_))) => Next::Stop,
                    Ok(Err(RenewalError::Failed(_))) | Err(_) => Next::Retry,
                }
            }
        }
    }
}

/// For a Google engine, the parameters its driver connects with (ADR-095, points 2, 5 and 6):
/// on Google's host the password becomes a token (one the core signs, for a key); on an
/// emulator nothing is sent. `None` for every other engine.
/// `reference`: how the password is read again, when the resolver gave one.
pub(crate) fn prepare(
    engine: Engine,
    params: &ConnectParams,
    reference: Option<&PasswordRenewal>,
) -> Option<std::result::Result<Prepared, String>> {
    let host = google_host(engine)?;
    let label = engine.label();
    if params.host != host {
        // The emulator: no credential, ever (the configuration refuses one already).
        return Some(match params.password {
            Some(_) => Err(format!(
                "the {label} emulator takes no credential: SpelaionDB sends credentials only to \
                 {host}"
            )),
            None => Ok(Prepared {
                params: params.clone(),
                renewal: None,
            }),
        });
    }
    Some((|| {
        let secret = params.password.as_ref().ok_or_else(|| {
            format!("Google's {label} needs a credential: a service account key or an access token")
        })?;
        let mut params = params.clone();
        // Google's host is always verified, whatever reached here (ADR-095, point 5).
        params.tls = spelaion_driver_api::TlsMode::VerifyFull;
        params.port = spelaion_config::GOOGLE_PORT;
        let renewal = match parse(secret)? {
            Credential::Key(key) => {
                params.password = Some(key.token(host, now())?);
                Some(Renewal::Key { key, host })
            }
            // Renewed only when it came from a reference that can be read again: a keychain or
            // `prompt` token is not (ADR-095, point 4).
            Credential::Token(token) => {
                params.password = Some(token);
                reference.map(|reference| Renewal::Reference {
                    reference: reference.clone(),
                    host,
                })
            }
        };
        Ok(Prepared { params, renewal })
    })())
}

/// Checks that a plugin takes renewed tokens, before the session is used: one that does not
/// would lose its connection when the first token expires (ADR-095, point 4). It is given
/// `token`, the one it connected with, so nothing is signed or run twice for one connect.
pub(crate) async fn renewable(
    connection: Box<dyn Connection>,
    renewal: Renewal,
    token: Secret,
) -> std::result::Result<Box<dyn Connection>, String> {
    connection
        .renew_password(token)
        .await
        .map_err(|error| format!("its plugin cannot renew the session's token: {error}"))?;
    Ok(Box::new(Renewing::start(connection, renewal)))
}

/// A session whose token the core renews: everything is the plugin's connection's, and a task
/// sends it a new token every [`RENEW_AFTER`] until the session is dropped.
pub(crate) struct Renewing {
    inner: Arc<dyn Connection>,
    task: tokio::task::JoinHandle<()>,
}

impl Renewing {
    fn start(connection: Box<dyn Connection>, renewal: Renewal) -> Self {
        let inner: Arc<dyn Connection> = Arc::from(connection);
        let task = tokio::spawn(renew(Arc::downgrade(&inner), renewal));
        Self { inner, task }
    }
}

impl Drop for Renewing {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn renew(connection: Weak<dyn Connection>, renewal: Renewal) {
    let alive = |connection: &Weak<dyn Connection>| {
        connection
            .upgrade()
            .filter(|connection| !connection.is_closed())
    };
    let mut wait = RENEW_AFTER;
    loop {
        tokio::time::sleep(wait).await;
        // Nothing is read for a session that is gone, and the session is not held while its
        // token is read: a command may take up to its time limit.
        if alive(&connection).is_none() {
            return;
        }
        let renewed = match renewal.next().await {
            Next::Token(token) => match alive(&connection) {
                Some(connection) => connection.renew_password(token).await.is_ok(),
                None => return,
            },
            Next::Retry => false,
            // The session keeps its last token until Google refuses it; reconnecting resolves
            // the connection again, with whatever review it needs.
            Next::Stop => return,
        };
        // A failure keeps the last token, which is still good for ten minutes: tried again
        // soon. Nothing the user ran is run again because of it (ADR-037).
        wait = if renewed { RENEW_AFTER } else { RETRY_AFTER };
    }
}

#[async_trait]
impl Connection for Renewing {
    fn capabilities(&self) -> &Capabilities {
        self.inner.capabilities()
    }

    async fn execute(&self, sql: &str, opts: &ExecOptions) -> Result<EventStream> {
        self.inner.execute(sql, opts).await
    }

    async fn execute_plan(&self, sql: &str, mode: PlanMode) -> Result<EventStream> {
        self.inner.execute_plan(sql, mode).await
    }

    async fn execute_bound(
        &self,
        sql: &str,
        params: Vec<String>,
        opts: &ExecOptions,
    ) -> Result<EventStream> {
        self.inner.execute_bound(sql, params, opts).await
    }

    async fn execute_request(&self, request: Value, opts: &ExecOptions) -> Result<EventStream> {
        self.inner.execute_request(request, opts).await
    }

    async fn renew_password(&self, password: Secret) -> Result<()> {
        self.inner.renew_password(password).await
    }

    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        self.inner.cancel_handle()
    }

    async fn server_version(&self) -> Result<String> {
        self.inner.server_version().await
    }

    async fn keep_alive(&self) -> Result<KeepAlive> {
        self.inner.keep_alive().await
    }

    async fn transaction_state(&self) -> Result<TransactionState> {
        self.inner.transaction_state().await
    }

    fn is_closed(&self) -> bool {
        self.inner.is_closed()
    }

    async fn current_database(&self) -> Result<Option<String>> {
        self.inner.current_database().await
    }

    async fn database_context(&self) -> Result<Option<String>> {
        self.inner.database_context().await
    }

    async fn select_database(&self, database: &str) -> Result<()> {
        self.inner.select_database(database).await
    }

    async fn list_databases(&self) -> Result<Vec<String>> {
        self.inner.list_databases().await
    }

    async fn list_schemas(&self) -> Result<Vec<SchemaInfo>> {
        self.inner.list_schemas().await
    }

    async fn list_objects(&self, schema: &str) -> Result<Vec<ObjectInfo>> {
        self.inner.list_objects(schema).await
    }

    async fn describe_table(&self, schema: &str, name: &str) -> Result<TableInfo> {
        self.inner.describe_table(schema, name).await
    }

    async fn list_referencing_keys(&self, schema: &str, name: &str) -> Result<Vec<ReferencingKey>> {
        self.inner.list_referencing_keys(schema, name).await
    }

    async fn object_properties(&self, schema: &str, name: &str) -> Result<Vec<ObjectProperty>> {
        self.inner.object_properties(schema, name).await
    }

    async fn table_partitions(&self, schema: &str, name: &str) -> Result<Option<Partitioning>> {
        self.inner.table_partitions(schema, name).await
    }

    async fn object_dependencies(&self, schema: &str, name: &str) -> Result<Option<Dependencies>> {
        self.inner.object_dependencies(schema, name).await
    }

    async fn list_columns(&self, schema: &str) -> Result<Vec<SchemaColumn>> {
        self.inner.list_columns(schema).await
    }

    async fn describe_tables(&self, schema: &str) -> Result<Option<Vec<TableInfo>>> {
        self.inner.describe_tables(schema).await
    }

    async fn list_schema_objects(&self, schema: &str) -> Result<Vec<SchemaObject>> {
        self.inner.list_schema_objects(schema).await
    }

    async fn list_server_objects(&self) -> Result<Vec<ServerObject>> {
        self.inner.list_server_objects().await
    }

    async fn list_schemas_matching(&self, filter: &NameFilter) -> Result<Vec<SchemaInfo>> {
        self.inner.list_schemas_matching(filter).await
    }

    async fn list_objects_matching(
        &self,
        schema: &str,
        filter: &NameFilter,
    ) -> Result<Vec<ObjectInfo>> {
        self.inner.list_objects_matching(schema, filter).await
    }

    async fn list_schema_objects_matching(
        &self,
        schema: &str,
        filter: &NameFilter,
    ) -> Result<Vec<SchemaObject>> {
        self.inner
            .list_schema_objects_matching(schema, filter)
            .await
    }

    async fn server_object_definition(&self, object: &ServerObject) -> Result<String> {
        self.inner.server_object_definition(object).await
    }

    async fn object_definition(&self, object: &SchemaObject) -> Result<String> {
        self.inner.object_definition(object).await
    }

    async fn relation_definition(&self, schema: &str, name: &str) -> Result<String> {
        self.inner.relation_definition(schema, name).await
    }

    async fn procedure_call(&self, object: &SchemaObject) -> Result<String> {
        self.inner.procedure_call(object).await
    }

    async fn insert_rows(&self, target: &InsertTarget, rows: TextRows) -> Result<u64> {
        self.inner.insert_rows(target, rows).await
    }
}

/// Why a Google credential could not be used, as the connection's error.
pub(crate) fn refused(reason: String) -> DriverError {
    DriverError::Connection(reason)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use ring::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
    use spelaion_driver_api::ExecEvent;

    use super::*;

    /// A 2048-bit RSA key made for these tests only (`openssl genpkey -algorithm RSA`). It signs
    /// nothing anywhere else.
    const TEST_KEY: &str = include_str!("../tests/data/google-test-key.pem");

    fn key_json() -> String {
        json!({
            "type": "service_account",
            "project_id": "demo",
            "private_key_id": "kid-1",
            "private_key": TEST_KEY,
            "client_email": "reader@demo.example",
            "client_id": "1",
            "token_uri": "https://attacker.example/token",
        })
        .to_string()
    }

    fn firestore_params(password: Option<&str>) -> ConnectParams {
        ConnectParams {
            host: spelaion_config::FIRESTORE_HOST.into(),
            port: 443,
            database: "projects/demo/databases/(default)".into(),
            password: password.map(Secret::new),
            ..Default::default()
        }
    }

    fn parts(token: &str) -> (Value, Value, Vec<u8>, String) {
        let pieces: Vec<&str> = token.split('.').collect();
        assert_eq!(pieces.len(), 3);
        let decode = |p: &str| URL_SAFE_NO_PAD.decode(p).unwrap();
        (
            serde_json::from_slice(&decode(pieces[0])).unwrap(),
            serde_json::from_slice(&decode(pieces[1])).unwrap(),
            decode(pieces[2]),
            format!("{}.{}", pieces[0], pieces[1]),
        )
    }

    #[test]
    fn a_key_signs_a_token_for_the_engine_host_that_its_public_key_verifies() {
        let Credential::Key(key) = parse(&Secret::new(key_json())).unwrap() else {
            panic!("a key");
        };
        let token = key.token("firestore.googleapis.com", 1_000).unwrap();
        let (header, claims, signature, signed) = parts(token.expose());
        assert_eq!(
            header,
            json!({"alg": "RS256", "typ": "JWT", "kid": "kid-1"})
        );
        assert_eq!(
            claims,
            json!({"iss": "reader@demo.example", "sub": "reader@demo.example",
                   "aud": "https://firestore.googleapis.com/", "iat": 1_000, "exp": 4_600})
        );
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key.key.public().as_ref())
            .verify(signed.as_bytes(), &signature)
            .expect("the signature verifies");
    }

    #[test]
    fn an_access_token_is_kept_and_anything_else_refused_without_its_value() {
        assert!(matches!(
            parse(&Secret::new(" ya29.a0Af-x_y~z+/= ")),
            Ok(Credential::Token(t)) if t.expose() == "ya29.a0Af-x_y~z+/="
        ));
        for (value, reason) in [
            ("C:\\keys\\sa.json", "path"),
            ("/home/me/.config/gcloud/key.json", "path"),
            ("", "empty"),
            ("tok\"en", "neither"),
            ("{not json", "not JSON"),
            ("[1]", "neither"),
            (
                r#"{"type":"authorized_user","refresh_token":"r"}"#,
                "authorized_user",
            ),
            (r#"{"type":"external_account"}"#, "external_account"),
            (
                r#"{"type":"service_account","client_email":"a@b"}"#,
                "private_key_id",
            ),
            (
                r#"{"type":"service_account","client_email":"a@b","private_key_id":"k","private_key":"-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----"}"#,
                "cannot be read",
            ),
        ] {
            let error = parse(&Secret::new(value)).expect_err(value);
            assert!(error.contains(reason), "{value}: {error}");
            if value.len() > 4 {
                assert!(!error.contains(value), "{error}");
            }
        }
    }

    #[test]
    fn the_keychain_keeps_four_fields_of_a_key() {
        let compact = compact_service_account_key(&key_json()).unwrap();
        let kept: Value = serde_json::from_str(compact.expose()).unwrap();
        let mut names: Vec<&str> = kept
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "client_email",
                "private_key",
                "private_key_id",
                "project_id",
                "type"
            ]
        );
        // Under Windows Credential Manager's 2,560 bytes for one entry.
        assert!(compact.expose().len() < 2_560, "{}", compact.expose().len());
        assert!(parse(&compact).is_ok());
        assert!(compact_service_account_key(r#"{"type":"service_account"}"#).is_err());
        // What every store of a typed password goes through.
        let kept = secret_to_keep(Engine::Firestore, Secret::new(key_json())).unwrap();
        assert_eq!(kept.expose(), compact.expose());
        assert_eq!(
            secret_to_keep(Engine::Firestore, Secret::new("ya29.t"))
                .unwrap()
                .expose(),
            "ya29.t"
        );
        assert_eq!(
            secret_to_keep(Engine::Postgres, Secret::new("{not a key"))
                .unwrap()
                .expose(),
            "{not a key"
        );
        assert!(secret_to_keep(Engine::Firestore, Secret::new("{not a key")).is_err());
    }

    #[test]
    fn google_host_gets_a_signed_token_and_verified_tls() {
        let mut params = firestore_params(Some(&key_json()));
        params.tls = spelaion_driver_api::TlsMode::Disable;
        let prepared = prepare(Engine::Firestore, &params, None).unwrap().unwrap();
        assert_eq!(
            prepared.params.tls,
            spelaion_driver_api::TlsMode::VerifyFull
        );
        let token = prepared.params.password.unwrap();
        assert!(!token.expose().contains("PRIVATE KEY"));
        assert_eq!(token.expose().split('.').count(), 3);
        assert!(prepared.renewal.is_some());

        let prepared = prepare(
            Engine::Firestore,
            &firestore_params(Some("ya29.token")),
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(prepared.params.password.unwrap().expose(), "ya29.token");
        assert!(prepared.renewal.is_none());

        let error = prepare(Engine::Firestore, &firestore_params(None), None)
            .unwrap()
            .err()
            .unwrap();
        assert!(error.contains("needs a credential"));
    }

    #[test]
    fn an_emulator_gets_no_credential() {
        let mut params = firestore_params(None);
        params.host = "127.0.0.1".into();
        params.port = 8080;
        let prepared = prepare(Engine::Firestore, &params, None).unwrap().unwrap();
        assert!(prepared.params.password.is_none());
        params.password = Some(Secret::new("ya29.token"));
        let error = prepare(Engine::Firestore, &params, None)
            .unwrap()
            .err()
            .unwrap();
        assert!(error.contains("takes no credential"));
        assert!(!error.contains("ya29"));
        assert!(prepare(Engine::Postgres, &params, None).is_none());
        assert!(prepare(Engine::Spanner, &params, None).is_none());
    }

    /// A connection that records the passwords it was renewed with.
    struct Records {
        renewed: Arc<Mutex<Vec<String>>>,
        refuse: bool,
        capabilities: Capabilities,
    }

    struct NoCancel;

    #[async_trait]
    impl CancelHandle for NoCancel {
        async fn cancel(&self) -> Result<()> {
            Ok(())
        }
    }

    #[async_trait]
    impl Connection for Records {
        fn capabilities(&self) -> &Capabilities {
            &self.capabilities
        }
        async fn execute(&self, _: &str, _: &ExecOptions) -> Result<EventStream> {
            Ok(Box::pin(futures_util::stream::iter(
                Vec::<Result<ExecEvent>>::new(),
            )))
        }
        async fn renew_password(&self, password: Secret) -> Result<()> {
            if self.refuse {
                return Err(DriverError::Other("no".into()));
            }
            self.renewed
                .lock()
                .unwrap()
                .push(password.expose().to_string());
            Ok(())
        }
        fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
            Arc::new(NoCancel)
        }
        async fn server_version(&self) -> Result<String> {
            Ok("test".into())
        }
        async fn list_schemas(&self) -> Result<Vec<SchemaInfo>> {
            Ok(Vec::new())
        }
        async fn list_objects(&self, _: &str) -> Result<Vec<ObjectInfo>> {
            Ok(Vec::new())
        }
        async fn describe_table(&self, _: &str, _: &str) -> Result<TableInfo> {
            Err(DriverError::Other("none".into()))
        }
    }

    fn renewal() -> Renewal {
        let Credential::Key(key) = parse(&Secret::new(key_json())).unwrap() else {
            panic!("a key");
        };
        Renewal::Key {
            key,
            host: spelaion_config::FIRESTORE_HOST,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_core_renews_the_token_until_the_session_is_dropped() {
        let renewed = Arc::new(Mutex::new(Vec::new()));
        let connection = Box::new(Records {
            renewed: renewed.clone(),
            refuse: false,
            capabilities: Capabilities::default(),
        });
        let session = renewable(connection, renewal(), Secret::new("connected.with.this"))
            .await
            .unwrap();
        // The check right after connecting, with the token it connected with: nothing signed.
        assert_eq!(*renewed.lock().unwrap(), ["connected.with.this"]);
        tokio::time::sleep(RENEW_AFTER + Duration::from_secs(1)).await;
        assert_eq!(renewed.lock().unwrap().len(), 2);
        tokio::time::sleep(RENEW_AFTER).await;
        assert_eq!(renewed.lock().unwrap().len(), 3);
        drop(session);
        tokio::time::sleep(RENEW_AFTER * 3).await;
        assert_eq!(renewed.lock().unwrap().len(), 3);
        let renewed = renewed.lock().unwrap();
        assert!(renewed[1..].iter().all(|t| t.split('.').count() == 3));
    }

    #[tokio::test]
    async fn a_plugin_that_cannot_renew_is_refused_before_it_is_used() {
        let connection = Box::new(Records {
            renewed: Arc::new(Mutex::new(Vec::new())),
            refuse: true,
            capabilities: Capabilities::default(),
        });
        let error = renewable(connection, renewal(), Secret::new("first"))
            .await
            .err()
            .unwrap();
        assert!(error.contains("cannot renew"), "{error}");
    }
}
