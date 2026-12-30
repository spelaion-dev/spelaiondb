//! The other databases of a PostgreSQL connection (ADR-074) or a SQL Server one (ADR-094):
//! which ones it opens, and opening a session on one of them. Every decision is here; the
//! explorer and the tabs only ask.
//!
//! - **What it opens** ([`connection_databases`]): its own database, and the others its file
//!   names (`databases`) or every one the server lists (`all_databases`), read from the
//!   driver's `list_databases` on its own session and narrowed to the file's names, compared
//!   exactly on PostgreSQL (its names are case-sensitive) and without regard to case on SQL
//!   Server (as its picker's filter always was, SDB-396). A plugin that cannot list them leaves
//!   the connection with its own database, with the reason.
//! - **Opening one** ([`open_other_database`]): a new session, never a switch (point 4). It is
//!   the connection's own resolved definition with only `ConnectParams.database` changed: the
//!   same host, user, password, TLS and route (the same tunnel of the pool, point 5), the same
//!   read-only mode, masking, connection type and setup statements, through
//!   [`crate::open_connection`] like every session. Its default schema is not set (it is the
//!   connection's own database's): it starts with the server's `search_path`.
//! - **Back on its own database** from a session on another one: as its saved file says now, which
//!   an edit may have moved to another login. The password typed for the open session goes with
//!   it only to the same login ([`carried_password`], SDB-853); every other way opens what the
//!   session itself was opened from, the login it was typed for.
//! - **Refused**, each with its own reason ([`OtherDatabaseError`]): an engine that opens no
//!   other database, a server that is not PostgreSQL itself or SQL Server itself (ADR-074
//!   point 7, ADR-094 point 6: Babelfish), a pooler (point 7), a file that names no other
//!   database, a name the file does not name, a name the server does not list, and a database
//!   another connection with the same login has as its own (point 3), which is named so the
//!   user opens that one instead.
//!
//! On SQL Server a session is opened with the database in its login, never moved with `USE`
//! (ADR-094 point 4); [`crate::open_connection`] fails a session whose setup moved it.
//!
//! Agents never come here (point 8): the MCP server opens the file's `database` only.

use std::sync::Arc;

use spelaion_config::{
    Config, ConnectionFile, ConnectionId, Engine, OtherDatabases, Password, ResolvedConnection,
    Resolver, SecretBackend, TrustStore, engine_options,
};

use crate::open::{Engines, OpenConnection, OpenError, OpenOptions, open_connection};
use crate::session_source::carried_password;
use crate::{ResultStore, ServerFamily};

/// The databases a connection opens, its own first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionDatabases {
    /// Only its own: its file names no other, or its engine opens none.
    Own(String),
    /// Its own, then the others it opens that the server lists, in the server's order.
    Several(Vec<String>),
    /// Only its own, because the others could not be listed (an older plugin, a refusal of the
    /// server's), with the reason to show.
    OwnOnly { database: String, reason: String },
}

impl ConnectionDatabases {
    /// Every name it opens, its own first.
    pub fn names(&self) -> Vec<String> {
        match self {
            Self::Own(database) | Self::OwnOnly { database, .. } => vec![database.clone()],
            Self::Several(names) => names.clone(),
        }
    }
}

/// Why a session on another database was not opened.
#[derive(Debug, thiserror::Error)]
pub enum OtherDatabaseError {
    /// Only a PostgreSQL or SQL Server connection opens other databases.
    #[error("only a PostgreSQL or SQL Server connection opens other databases of its server")]
    EngineOpensNone,
    /// The server is not PostgreSQL itself, or not SQL Server itself: its other databases are
    /// not checked yet.
    #[error(
        "this server is {family}, not {engine} itself: other databases of its server are not opened yet"
    )]
    OtherFamily { family: String, engine: String },
    /// A pooler routes by its own list of names, not the server's.
    #[error(
        "this connection goes through a pooler, which routes by its own list of names: it opens only its own database"
    )]
    Pooler,
    /// The file names no other database.
    #[error(
        "this connection opens only its own database: name the others in its `databases`, or set `all_databases`"
    )]
    NoneNamed,
    /// Not one of the names the file lists (compared exactly on PostgreSQL, whose names are
    /// case-sensitive; without regard to case on SQL Server).
    #[error("{database} is not one of the databases this connection names")]
    NotNamed { database: String },
    /// Not a database the server lists for this user (on PostgreSQL a template, one that
    /// refuses connections, one without `CONNECT`; on SQL Server one that is offline or that the
    /// login may not enter; or none of that name).
    #[error("{database} is not a database this server lists for this user")]
    NotListed { database: String },
    /// Another connection with the same login has it as its own database: it opens only as
    /// that connection, with that connection's settings.
    #[error("{database} has a connection of its own, {name}: open it there")]
    HasOwnConnection {
        database: String,
        connection: ConnectionId,
        name: String,
    },
    /// A script runs in the session: it is not cut short to change database (SDB-505).
    #[error("a script is running in this tab: cancel it, or wait for it, before changing database")]
    Running,
    /// Its own database opens as its saved file says, which asks for a password that was not
    /// typed for that login (SDB-853): the one typed for the open session is never sent there.
    #[error(
        "the connection was edited since this session was opened and needs its password again: disconnect it and connect to enter it"
    )]
    PasswordNeeded,
    /// The server's list could not be read, so the name could not be checked.
    #[error("the server's databases could not be listed: {0}")]
    Unlisted(String),
    #[error("{0}")]
    Open(#[from] OpenError),
}

impl OtherDatabaseError {
    /// The error for the person who connects: see [`OpenError::shown`].
    pub fn shown(&self) -> String {
        match self {
            OtherDatabaseError::Open(e) => e.shown(),
            OtherDatabaseError::EngineOpensNone
            | OtherDatabaseError::OtherFamily { .. }
            | OtherDatabaseError::Pooler
            | OtherDatabaseError::NoneNamed
            | OtherDatabaseError::NotNamed { .. }
            | OtherDatabaseError::NotListed { .. }
            | OtherDatabaseError::HasOwnConnection { .. }
            | OtherDatabaseError::Running
            | OtherDatabaseError::PasswordNeeded
            | OtherDatabaseError::Unlisted(_) => self.to_string(),
        }
    }
}

/// Whether a connection's file still opens `database` (ADR-074, ADR-094): its own, one its
/// `databases` names (exactly on PostgreSQL, without regard to case on SQL Server), or any under
/// `all_databases`. A restored tab that was on a database its file
/// no longer opens comes back on its connection's own, with a note (SDB-505). Under
/// `all_databases` the server's list decides when the tab connects.
pub fn file_opens_database(file: &ConnectionFile, database: &str) -> bool {
    file.database.as_deref() == Some(database)
        || (file.engine.opens_other_databases()
            && file.pooler.is_none()
            && (file.all_databases
                || file.databases.as_ref().is_some_and(|names| {
                    names.iter().any(|n| same_name(file.engine, n, database))
                })))
}

/// Whether `a` and `b` name the same database of `engine`'s server, as the file names them:
/// exactly on PostgreSQL, without regard to case on SQL Server (ADR-094 point 2).
fn same_name(engine: Engine, a: &str, b: &str) -> bool {
    if engine.database_names_ignore_case() {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// Whether this connection opens its other databases each in a session of its own (its file
/// names some, or all: ADR-074, ADR-094). Such a connection's tabs never change database with
/// `USE` on their session (`select_database`, ADR-094 point 4): the picker opens a session on the
/// one chosen ([`change_session_database`]). A SQL Server connection that opens only its own
/// database keeps its picker's `USE` (point 2).
pub fn opens_databases_as_sessions(resolved: &ResolvedConnection) -> bool {
    resolved.engine.opens_other_databases()
        && !matches!(resolved.other_databases, OtherDatabases::None)
}

/// Why `select_database` is refused on a connection that opens its databases as sessions.
pub const OPENS_DATABASES_AS_SESSIONS: &str = "this connection opens each of its databases in a session of its own: choose the database in the tab's database picker";

/// The databases `own` opens: its own, and the others its file names or the server lists.
pub async fn connection_databases(own: &OpenConnection) -> ConnectionDatabases {
    let database = own.resolved.params.database.clone();
    if !own.resolved.engine.opens_other_databases()
        || matches!(own.resolved.other_databases, OtherDatabases::None)
    {
        return ConnectionDatabases::Own(database);
    }
    if let Err(refusal) = server_refusal(own) {
        return ConnectionDatabases::OwnOnly {
            database,
            reason: refusal.to_string(),
        };
    }
    let listed = match own.session.connection().list_databases().await {
        Ok(listed) => listed,
        Err(e) => {
            return ConnectionDatabases::OwnOnly {
                database,
                reason: format!("the server's databases could not be listed: {e}"),
            };
        }
    };
    let engine = own.resolved.engine;
    let mut names = vec![database.clone()];
    names.extend(listed.into_iter().filter(|name| {
        !same_name(engine, name, &database) && named(engine, &own.resolved.other_databases, name)
    }));
    ConnectionDatabases::Several(names)
}

/// The configuration a connection was resolved from: its other connections are read from it,
/// to keep a database that has a connection of its own to that connection (ADR-074 point 3).
pub struct Configuration<'a> {
    pub config: &'a Config,
    pub trust: &'a TrustStore,
    pub backend: &'a dyn SecretBackend,
}

/// Opens a session on `database` of `own`'s connection, as ADR-074 allows, or says why not.
/// `configuration` is what `own` was resolved from. `options`
/// are those of a new session of `own` (its typed password, its tunnels), and `results` the
/// store its results go to. Asking for its own database opens it as the connection does, or
/// answers [`OtherDatabaseError::PasswordNeeded`] when its saved file asks for the password of
/// another login: the caller connects as anew.
pub async fn open_other_database(
    own: &OpenConnection,
    database: &str,
    configuration: &Configuration<'_>,
    engines: &Engines,
    options: OpenOptions,
    results: Arc<ResultStore>,
) -> Result<OpenConnection, OtherDatabaseError> {
    if database == own.resolved.params.database {
        return Ok(open_connection(own.resolved_now(), engines, options, results).await?);
    }
    // The connection's own database, asked from a session on another one (a tab's picker,
    // SDB-505): as its saved file opens it, its default schema included. That file may log in
    // elsewhere by now: only the same login takes the password typed for `own`.
    if let Some(saved) = saved(configuration, &own.resolved_now())
        && saved.params.database == database
    {
        let password = carried_password(&own.resolved, &saved, options.password.as_ref());
        if matches!(saved.password, Password::Prompt { .. }) && password.is_none() {
            return Err(OtherDatabaseError::PasswordNeeded);
        }
        let options = OpenOptions {
            password,
            ..options
        };
        return Ok(open_connection(saved, engines, options, results).await?);
    }
    server_refusal(own)?;
    let engine = own.resolved.engine;
    match &own.resolved.other_databases {
        OtherDatabases::None => return Err(OtherDatabaseError::NoneNamed),
        OtherDatabases::Named(names) if !names.iter().any(|n| same_name(engine, n, database)) => {
            return Err(OtherDatabaseError::NotNamed {
                database: database.to_string(),
            });
        }
        OtherDatabases::Named(_) | OtherDatabases::All => {}
    }
    if let Some((connection, name)) = owner(configuration, &own.resolved_now(), database) {
        return Err(OtherDatabaseError::HasOwnConnection {
            database: database.to_string(),
            connection,
            name,
        });
    }
    // Only what the server lists for this user: never a template or a database that refuses
    // connections, even under `all_databases`. On SQL Server the name the server lists is the
    // one the session logs into.
    let listed = own
        .session
        .connection()
        .list_databases()
        .await
        .map_err(|e| OtherDatabaseError::Unlisted(own.hide_secrets(&e.to_string())))?;
    let Some(listed) = listed
        .iter()
        .find(|n| n.as_str() == database)
        .or_else(|| listed.iter().find(|n| same_name(engine, n, database)))
    else {
        return Err(OtherDatabaseError::NotListed {
            database: database.to_string(),
        });
    };
    Ok(open_connection(
        on_database(&own.resolved_now(), listed),
        engines,
        options,
        results,
    )
    .await?)
}

/// A tab's change of database (ADR-074 point 4, SDB-505, ADR-094 point 4): a session the core
/// opened never changes database, so this opens a new session on `database` of `current`'s
/// connection, as
/// [`open_other_database`] does with its refusals, for the caller to put in `current`'s place.
/// Refused while `current` runs a script, waits on an error's answer, or is cancelling one:
/// nothing the user ran is cut short or run again. The caller asks about an open transaction
/// first; closing `current` rolls it back.
pub async fn change_session_database(
    current: &OpenConnection,
    database: &str,
    configuration: &Configuration<'_>,
    engines: &Engines,
    options: OpenOptions,
    results: Arc<ResultStore>,
) -> Result<OpenConnection, OtherDatabaseError> {
    match *current.session.run_state().borrow() {
        crate::RunState::Idle => {}
        crate::RunState::Running { .. }
        | crate::RunState::Paused { .. }
        | crate::RunState::Cancelling { .. } => return Err(OtherDatabaseError::Running),
    }
    open_other_database(current, database, configuration, engines, options, results).await
}

/// The connection `database` opens only as (ADR-074 point 3), if another one of the
/// configuration, with the same login as `own`'s, has it as its own database: the explorer
/// shows it as such and leads there instead of opening it. `None` for the database `own` is on
/// and for its connection's own (asked from a session on another database, a tab's picker,
/// SDB-505), which [`open_other_database`] opens as the saved file does whoever else has it.
pub fn database_owner(
    own: &OpenConnection,
    database: &str,
    configuration: &Configuration<'_>,
) -> Option<(ConnectionId, String)> {
    if database == own.resolved.params.database || !own.resolved.engine.opens_other_databases() {
        return None;
    }
    if saved(configuration, &own.resolved_now())
        .is_some_and(|saved| saved.params.database == database)
    {
        return None;
    }
    owner(configuration, &own.resolved_now(), database)
}

/// `own`'s connection as its saved file resolves, on its own database with its default schema.
fn saved(
    configuration: &Configuration<'_>,
    own: &ResolvedConnection,
) -> Option<ResolvedConnection> {
    Resolver::new(
        configuration.config,
        configuration.trust,
        configuration.backend,
    )
    .resolve(&own.id)
    .ok()
}

/// The connection's resolved definition on `database`: only the database changes, and the
/// default schema, which belongs to its own database (ADR-074 point 4), is left unset.
pub(crate) fn on_database(own: &ResolvedConnection, database: &str) -> ResolvedConnection {
    let mut resolved = own.clone();
    resolved.params.database = database.to_string();
    resolved.session.schema = None;
    resolved
}

/// What refuses any other database of `own`'s connection: its engine, a pooler, its server.
fn server_refusal(own: &OpenConnection) -> Result<(), OtherDatabaseError> {
    // The family was asked to the server when the connection opened, never taken from the
    // file (SDB-169).
    refusal(
        own.resolved.engine,
        own.resolved
            .params
            .options
            .contains_key(engine_options::POOLER),
        own.session.server_family(),
    )
}

fn refusal(
    engine: Engine,
    pooled: bool,
    family: Option<&ServerFamily>,
) -> Result<(), OtherDatabaseError> {
    if !engine.opens_other_databases() {
        return Err(OtherDatabaseError::EngineOpensNone);
    }
    if pooled {
        return Err(OtherDatabaseError::Pooler);
    }
    let other = |family: &str| OtherDatabaseError::OtherFamily {
        family: family.to_string(),
        engine: engine.label().to_string(),
    };
    if engine == Engine::Sqlserver {
        // Only Babelfish is told apart; a server that does not say is SQL Server itself
        // (SDB-313, ADR-094 point 6).
        return match family {
            None => Ok(()),
            Some(family) => Err(other(family.name())),
        };
    }
    match family {
        Some(ServerFamily::PostgreSql) => Ok(()),
        Some(family) => Err(other(family.name())),
        None => Err(other("a server whose kind could not be read")),
    }
}

/// Whether the file's choice takes `name` (exactly on PostgreSQL, without regard to case on SQL
/// Server).
fn named(engine: Engine, choice: &OtherDatabases, name: &str) -> bool {
    match choice {
        OtherDatabases::None => false,
        OtherDatabases::Named(names) => names.iter().any(|n| same_name(engine, n, name)),
        OtherDatabases::All => true,
    }
}

/// Another connection of the configuration, with the same login as `own` (engine, server,
/// user and route), whose own database is `database`. One that does not resolve (a repository
/// change not reviewed yet, a variable not defined) is compared by what its file says (engine,
/// host, port, user): when in doubt, the database stays with it.
fn owner(
    configuration: &Configuration<'_>,
    own: &ResolvedConnection,
    database: &str,
) -> Option<(ConnectionId, String)> {
    let resolver = Resolver::new(
        configuration.config,
        configuration.trust,
        configuration.backend,
    );
    configuration
        .config
        .connections
        .iter()
        .filter(|entry| entry.id != own.id && entry.file.engine == own.engine)
        .find(|entry| match resolver.resolve(&entry.id) {
            Ok(other) => {
                same_name(own.engine, &other.params.database, database)
                    && crate::session_source::same_login(own, &other)
            }
            Err(_) => {
                let file = &entry.file;
                file.database
                    .as_deref()
                    .is_some_and(|d| same_name(own.engine, d, database))
                    && file.host.as_deref() == Some(own.params.host.as_str())
                    && file.port.unwrap_or(own.params.port) == own.params.port
                    && file.user.as_deref() == Some(own.params.user.as_str())
            }
        })
        .map(|entry| (entry.id.clone(), entry.name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_postgresql_itself_without_a_pooler_opens_other_databases() {
        let postgres = ServerFamily::PostgreSql;
        assert!(refusal(Engine::Postgres, false, Some(&postgres)).is_ok());
        assert!(matches!(
            refusal(Engine::Mysql, false, Some(&ServerFamily::MySql)),
            Err(OtherDatabaseError::EngineOpensNone)
        ));
        assert!(matches!(
            refusal(Engine::Postgres, true, Some(&postgres)),
            Err(OtherDatabaseError::Pooler)
        ));
        for family in [
            ServerFamily::CockroachDb,
            ServerFamily::YugabyteDb,
            ServerFamily::RisingWave,
            ServerFamily::Materialize,
            ServerFamily::CrateDb,
            ServerFamily::Unchecked("Greenplum".into()),
        ] {
            let refused = refusal(Engine::Postgres, false, Some(&family));
            assert!(
                matches!(&refused, Err(OtherDatabaseError::OtherFamily { family: f, .. }) if f == family.name()),
                "{family:?}: {refused:?}"
            );
        }
        // A server whose kind could not be read is not taken for PostgreSQL.
        assert!(matches!(
            refusal(Engine::Postgres, false, None),
            Err(OtherDatabaseError::OtherFamily { .. })
        ));
    }

    #[test]
    fn sql_server_itself_opens_other_databases_and_babelfish_does_not() {
        // A SQL Server that does not say otherwise is SQL Server (SDB-313).
        assert!(refusal(Engine::Sqlserver, false, None).is_ok());
        let refused = refusal(Engine::Sqlserver, false, Some(&ServerFamily::Babelfish));
        assert!(
            matches!(&refused, Err(OtherDatabaseError::OtherFamily { family, engine })
                if family == "Babelfish" && engine == "SQL Server"),
            "{refused:?}"
        );
    }

    #[test]
    fn the_files_names_are_compared_exactly_on_postgresql() {
        let pg = Engine::Postgres;
        let list = OtherDatabases::Named(vec!["billing".into()]);
        assert!(named(pg, &list, "billing"));
        assert!(!named(pg, &list, "Billing"));
        assert!(!named(pg, &list, "billing "));
        assert!(named(pg, &OtherDatabases::All, "anything"));
        assert!(!named(pg, &OtherDatabases::None, "billing"));
    }

    #[test]
    fn the_files_names_are_compared_without_case_on_sql_server() {
        let mssql = Engine::Sqlserver;
        let list = OtherDatabases::Named(vec!["cert_cpt".into()]);
        assert!(named(mssql, &list, "cert_cpt"));
        assert!(named(mssql, &list, "Cert_CPT"));
        assert!(!named(mssql, &list, "cert_cpt "));
        assert!(!named(mssql, &list, "cert_luckia"));
        assert!(!named(mssql, &OtherDatabases::None, "cert_cpt"));
    }
}
