# ADR-094: A SQL Server connection may open the other databases of its server, as ADR-074 lets PostgreSQL: the same keys, a session per database with the database in its login, and agents keep to the connection's own database

- **Status:** Accepted (implemented in SDB-554)
- **Date:** 2026-12-01 (recommended option, Pablo asked to start it 2026-12-01)
- **Extends:** ADR-074 (several PostgreSQL databases under one connection) to SQL Server. Each
  of its points holds for SQL Server as written unless a point below says otherwise.
- **Builds on:** ADR-017 (the SQL Server driver), ADR-020 (SQL Server's barrier), ADR-022 (trust
  pinned to content), ADR-037 (session setup), ADR-053 (read-only connections), ADR-061 (a
  result belongs to the session and database that read it)
- **Amends:** SDB-396's meaning of `databases` on SQL Server (`shown.rs`), only for what the
  explorer and a tab open; ADR-024 (the explorer of such a connection has a database level)
- **Decides:** SDB-554

## Context
Pablo reached a production SQL Server (RDS) through SSH. SpelaionDB showed one database: the
one the login lands in, `master` here, with its `rds_*` tables. DBeaver lists every database
of the server, each with its schemas. Today one connection file per database is the only way
to see another database in the explorer.

What the code does today on SQL Server, checked on `dev` (0.19.0):

- **The explorer** shows the schemas of the database its session (`meta:<id>`) is in, and,
  as server objects, the server's logins with the users and roles of that same database (the
  plugin's `list_server_objects`). It has no database level.
- **A tab** has a database picker: the plugin's `list_databases` (online databases the login
  may enter, `has_dbaccess`, the system ones last), narrowed by the file's `databases` when it
  has one (SDB-396, `shown.rs`, without regard to case). Choosing one runs `USE [name]` on the
  tab's own session (`select_database`). Temporary tables and the transaction stay; results
  read before are no longer editable (ADR-061).
- **`databases` is only what is shown.** The file says so (`shown.rs`: "never a permission"):
  a statement may still `USE` another database or name it in a three-part name
  (`other.dbo.t`), as the server allows. `all_databases` is refused off PostgreSQL
  (`load.rs`); `OtherDatabases` is always `None` off PostgreSQL (`resolve.rs`).
- **The barrier is the session's, not the database's.** SQL Server's read-only mode and
  agents' reads (ADR-020, ADR-053) are the classifier, an explicit transaction that always
  rolls back, and the refusal of four-part names (linked servers). `USE` is a session
  statement the classifier allows (`setup_statement`), and three-part names are allowed: a
  read-only session may read any database its login can enter, and stays read-only there.
- **The plugin already has what this needs.** `ConnectParams.database` goes into the TDS
  login (`Config::database`), so a session can start in any database without `USE`, and
  `list_databases` lists them. No plugin or protocol change is needed.
- **Babelfish** is told apart when a session opens (`ServerFamily::Babelfish`, SDB-313); a SQL
  Server that does not say so is SQL Server.
- **Azure SQL Database** has no `USE` between databases: only a login into the database works.
- **DBeaver** lists every database of a SQL Server connection by default; its
  `show-all-databases-azure` property turns that off (and is off by default only for Azure and
  Babelfish).

## Decision
1. **The same opt-in keys and the same rules as ADR-074, point 1.** A SQL Server connection
   file may name the other databases it opens, `databases = ["sales", "hr"]`, or set
   `all_databases = true` for every database the server lists for the login; one or the other,
   never both. With either, the connection opens those databases each in a session of its own,
   the explorer gets a database level and the tab's picker opens a session on the chosen one.
   Without either, the connection keeps exactly what it does today (point 2).
2. **What `databases` means on SQL Server from now on.** It becomes, as on PostgreSQL, the
   list of databases the connection opens; it stays the list of what is shown, so **an
   existing file shows the same databases it showed**:
   - **With `databases`:** the picker lists the same names it listed (the file's names that the
     server lists, matched without regard to case as `shown.rs` does today, and always the
     connection's own), and the explorer now shows those same databases as its database level.
     Choosing one in the picker opens a session on it (point 4) instead of `USE`. What the
     connection reaches does not widen: its picker already reached those names.
   - **Without `databases` and without `all_databases`:** nothing changes. No database level in
     the explorer; the picker lists every database the login may enter and changes database
     with `USE` on the tab's session, as now. Turning it into a session per database would
     change, for every existing SQL Server connection and without the user asking, what
     choosing a database does to the tab's temporary tables and transaction.
   - Names are matched without regard to case because that is what `shown.rs` does today and
     what SQL Server's default collations do; the session opens the name as the server lists
     it. On a server with a case-sensitive collation, a file that names `sales` opens `Sales`
     and `sales` if both exist: a known limit, written down here, never a way to a database the
     file does not name in some case.
3. **A database opened under a connection is that connection** (ADR-074 point 2): no
   per-database settings. `read_only`, the type and its safeguards, masking, `[mcp]`, the
   session setup and isolation level, TLS, timeouts, the keep-alive and the route are the
   file's and apply to every database alike. **Each database's session gets the barrier SQL
   Server already has**, because it opens through `open_connection` like every session: the
   classifier, the always-rolled-back transaction of agents' reads and read-only sessions, the
   four-part-name refusal. Nothing about the barrier is per database; it holds in any database
   the session is in, also after a `USE`.
4. **A session per database, with the database in its login, never `USE`.** The core opens
   another database exactly as ADR-074 point 4 says: the connection's resolved definition with
   only `ConnectParams.database` changed, through `open_connection` (same host, user,
   password, TLS and route, the same `TunnelPool` entry and forward). It never sends `USE` to
   move a session it opened onto another database. Why a session and not `USE`, on an engine
   that has `USE`:
   - the explorer reads several databases at once; with one session per database no catalog
     read depends on what another read did to the session's current database;
   - a tab's database is the database its session was opened on, so restoring a tab, the
     database in bookmarks and table filters, and ADR-061's check of where a result was read
     have one answer;
   - it works where `USE` does not (Azure SQL Database), and it is the PostgreSQL path, reused.
   Two consequences, settled:
   - **Session setup that moves the session.** A setup statement (ADR-037) may be `USE`. On a
     connection with `databases` or `all_databases`, the core checks, after the setup ran, that
     the session is still in the database it was opened on (`current_database`); a session
     that is not fails with that reason, on every database, the connection's own included. The
     check is on what the server says, not on the setup's text, so `EXEC('USE …')` is caught
     too.
   - **`USE` typed by the user** still runs, as the server allows: scripts written for other
     tools begin with it, and the barrier does not depend on the database. The picker shows
     the database the session is in, as it does today on SQL Server; choosing another opens a
     session on it, never a `USE`. A database reached that way that the connection does not
     open shows as the session's current database and is not offered in the list.
   - **In an editor tab**, changing the picker on a connection with either key is ADR-074's
     disconnect and connect: refused while a script runs, asked about like any disconnect
     while a transaction is open (ADR-031), nothing run again, earlier results no longer
     editable (ADR-061).
   - **The default schema** does not apply: SQL Server has no per-session schema
     (`has_session_schema` is false). **The isolation level** applies to every database; a
     database without snapshot isolation fails a `snapshot` transaction as the server says.
5. **A database that has a connection of its own opens only as that connection** (ADR-074
   point 3), with the same login comparison (`session_source::same_login`). It applies to what
   the core opens under a connection with either key: the explorer's row leads to the other
   connection, and the picker refuses it with that connection's name. On SQL Server this is
   what SpelaionDB opens, not a boundary: `USE` and three-part names reach any database the
   login may enter, as they do today. The only real boundary is the login's own permissions
   on the server.
6. **Where it applies** (ADR-074 point 7, for SQL Server): only a server that is SQL Server
   (the session's family is not `Babelfish`; a server that does not say is SQL Server, as
   SDB-313 decided). Babelfish's databases are an emulation over PostgreSQL's and are not
   checked; a Babelfish server keeps its own database and says why. LocalDB (ADR-068) is SQL
   Server: its sessions per database open more connections on its pipe, which is fine. SQL
   Server has no `pooler`. Refusals happen when the session opens, with the reason, never
   quietly.
7. **The server's list** is the plugin's `list_databases` on the connection's own session
   (ADR-074 point 6): online databases the login may enter, the system ones last. The core
   keeps the file's names when it has them, and always the connection's own. A server that
   does not answer leaves the connection with its own database and the reason.
8. **Agents keep to the connection's own database** (ADR-074 point 8): `list_connections`,
   the MCP tools and the MCP server's sessions are unchanged, and those sessions open the
   file's `database` only, whatever `databases` or `all_databases` say. As today on any SQL
   Server connection, an agent's read may still name another database in a three-part name or
   `USE` it, under the same barrier, as far as the login may; a database agents must not read
   needs a login without access to it. Refusing three-part names and `USE` in agents' reads
   would look like a boundary and is not one (views, synonyms and ownership chains cross
   databases on the server's side), so it is not done here.
9. **Identity, stores and the explorer** follow ADR-074 points 9 and 11 as built for
   PostgreSQL (SDB-504, SDB-505, SDB-506): no database in an id; history, completion,
   bookmarks, table filters and restored tabs carry the database; filters, variables, saved
   queries, the keychain entry and the agents' override stay per connection. **The explorer:**
   under the connection, its databases, its own first, then the server's order; each with its
   schemas and their folders, and with its users and database roles, which belong to that
   database and are read from its session. The server's logins stay under the connection,
   read from its own database's session. What is opened for one database from the explorer
   (the data search, ER diagrams, table details, privileges) takes that database, as on
   PostgreSQL.
10. **Trust** (ADR-022, ADR-074 point 10): `databases` and `all_databases` are fields of the
    file and are pinned. No existing trust snapshot changes, because no existing file changes.
    A pull that adds `all_databases` to a repository SQL Server connection, or changes its
    list, is shown and accepted before the connection resolves again. Tests try a changed
    list, a database outside it, one with a connection of its own, a Babelfish server, and a
    setup that moves the session.
11. **Imports** (ADR-074 point 12): a client's "show all databases" never becomes
    `all_databases`, and no import writes `databases` on SQL Server from such a setting. A
    DBeaver SQL Server connection shows all databases unless its `show-all-databases-azure` is
    false; when it shows them, the import lists "Show all databases (turn on all databases in
    the connection form)" as not imported (ADR-039), as for PostgreSQL. The user turns it on
    in the form.
12. **The form, copies and engine changes.** The form offers SQL Server what it offers
    PostgreSQL: its own database only, the named ones, or all; on SQL Server the first is
    today's behaviour (point 2). A copy or a paste keeps `databases` on SQL Server, as today
    (without it, the picker lists every database), and leaves `all_databases` out, as on
    PostgreSQL. Changing the engine keeps `databases` only between engines where it means the
    same, and never keeps `all_databases`.

## Alternatives
- **A session per database for every SQL Server connection, with or without the keys**
  (the most reasonable alternative): one model on SQL Server, no `USE` from the picker
  anywhere. It changes, for every existing connection without asking, what choosing a
  database does to a tab's temporary tables and open transaction, and point 5 would start
  refusing databases the picker opens today. It can follow as its own decision once the
  opt-in path has been used.
- **Keep `USE` for the picker, add only the explorer's level.** Least code, but the explorer
  would need a session per database anyway (point 4), and the picker and the explorer would
  open the same database two different ways with different refusals.
- **`databases` keeps meaning only what is shown, a new key for what opens.** Two lists of
  names on one file, with a rule for when they disagree; an existing file with `databases`
  would show one list in the picker and none in the explorer.
- **The database level for every SQL Server connection, as DBeaver does.** A server with
  hundreds of databases would fill every tree, and a repository connection would show more
  after an app update with nothing to review (ADR-074's reason for opt-in).
- **Refusing `USE` in tabs of a connection with either key.** It would keep a tab's session
  in its picker's database, but scripts from other tools start with `USE`, and the barrier does
  not need it (point 3).

## What would change this
- Users who want the picker to open sessions on connections without either key: the first
  alternative, as a new decision.
- A real per-database boundary for agents on SQL Server (a login per database, or the server's
  contained databases): an ADR of its own; never a statement check presented as one.
- Babelfish checked with logins into other databases: point 6 lets it in.
- Servers whose connection limit cannot take a session per expanded database: ADR-074's note
  (the explorer shares one session per database with the tabs' metadata).

## Work items if accepted
- Config: `all_databases` and `OtherDatabases` on SQL Server, the load rules (both keys
  together are refused; Babelfish is refused when the session opens, since the family is the
  server's answer, not the file's), copies, paste, engine change, trust tests (S).
- Core: `open_other_database` and `connection_databases` for SQL Server (the server-family
  refusal, case-insensitive names, the setup check of point 4), and tests against
  `testing/docker`'s SQL Server with a second database the test creates, that try each refusal
  and the read-only barrier in the other database (M).
- Desktop: the explorer's database level and where logins, users and roles hang; the tab's
  picker as disconnect and connect on a connection with either key; the form; the DBeaver
  import note; a Windows smoke step against `testing/docker`'s SQL Server with two databases (M).

## Notes

**2026-12-01: two facts found while implementing it (SDB-554); the decision does not change.**

- **A `USE` in dynamic SQL moves nothing.** Point 4 said the setup check catches
  `EXEC('USE …')`. SQL Server keeps such a `USE` to the batch `EXEC` runs: the session is back
  in its database when `EXEC` returns. The check asks the server where the session is after the
  setup, so it fails a setup that moved it (a plain `USE`) and lets this one pass, which is
  right (`crates/spelaion-core/tests/sqlserver_other_databases.rs`).
- **What follows a tab follows its session.** An export, a copy or a schema comparison run
  from an editor tab opens a session of its own from that tab's connection, so on a tab of
  another database it logs into that database. When the user moved the tab's session with a
  `USE` of their own, that session follows it with a `USE`, as it does today on every SQL
  Server connection: it is where the user is reading, not a database the core chose to open.
