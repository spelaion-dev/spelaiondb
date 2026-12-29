# Engines: engines read as standard SQL, graph, cloud and JDBC

- **An engine read as standard SQL gets no data changes from the core** (ADR-079, point 5,
  SDB-548): Flight SQL, GizmoSQL, H2, HSQLDB and an external engine whose manifest names no
  core dialect (`Engine::reads_as_standard_sql`, `Engines::standard_reading_of`; Dremio has its
  own dialect, so it is not one of them).
  `open_connection` wraps their connection in `standard_reading.rs`'s, whose capabilities say no
  transactions, plans, editable results, `insert_rows`, `insert_bytes` or bound values **whatever
  the plugin declares**, and whose `insert_rows` and `execute_bound` refuse; the session refuses
  every edit (`Session::edit_target`, `EditError::StandardReading`) and an import says why
  (`import/mod.rs`). The explorer and the palette hide "Import data…" from the core's
  `ObjectActionsItem.import_rows`. Tests: `standard_reading.rs`'s (a plugin that declares
  everything), and `tests/jdbc_bridge.rs` (it passes through the bridge 0.1.0, which declared
  `insert_rows`, and through 0.1.1, which does not).
- **Arrow Flight SQL is one plugin** (`spelaion-dev/spelaiondb-plugin-flightsql`): a generic
  `flightsql` engine for any server that speaks it, and `dremio` and `gizmosql` by name, its
  results Arrow straight from the server (results on another server are refused). `flightsql`
  and `gizmosql` read as standard SQL under their own names (`spelaion-dialect`'s
  `standard.rs`: Trino's splitter, a name no barrier answers to). **Dremio has its own lexical
  dialect** (`dremio.rs`, SDB-472): the standard reading plus Calcite's line comments, still a
  name no barrier answers to. What Dremio OSS 26.0.5 showed, each finding with the statement
  that showed it (kept as `tests/dremio_reading.rs` in the plugin's repository):
  - Strings are standard: `SELECT 'a''b'` gives `a'b`, and `SELECT 'C:\data\'` gives
    `C:\data\`. `SELECT 'a\'b'` is refused: a backslash escapes nothing.
  - Names are standard: `SELECT 1 AS "x""y"` names the column `x"y`.
    ``SELECT 1 AS `x` ``, `SELECT 1 AS [x]`, `SELECT $$a; b$$`, `SELECT $t$a$t$` and
    `SELECT E'a\nb'` are refused.
  - Block comments are standard: `SELECT /* outer /* inner */ still */ 1` is refused (they do not
    nest). `SELECT 1 # c` is refused (`#` is no comment), and so is a `/*+` hint.
  - **`//` starts a line comment**: `SELECT 1 AS a // it's; DROP TABLE c` returns one column.
  - **A line comment ends at a carriage return too**: `SELECT 1 AS a -- c\r, 2 AS b` (and the
    same with `//`) returns two columns.
  - Read as standard SQL, those two hid statements: Dremio dropped the table for
    `// '\nDROP TABLE t --'` (no statement to the standard reading, which takes `'…` for a
    string) and for `-- c\rDROP TABLE t /*\nSELECT 1 */` (a `SELECT` to it). With `dremio.rs`
    the guard reads `drop` first and asks (`guard.rs`'s
    `a_drop_behind_dremios_line_comments_asks`).
  - One statement per request: `SELECT 1; SELECT 2` is refused ("Dremio only supports single
    statement execution"); `SELECT 1;` and `SELECT 1;;` run.
  - What changes data: `CREATE TABLE`, `CREATE TABLE … AS`, `INSERT`, `INSERT … WITH`, `UPDATE`,
    `DELETE`, `TRUNCATE`, `ALTER TABLE`, `DROP TABLE` (in `$scratch`), `ALTER SESSION`,
    `ALTER SYSTEM`, `CREATE FUNCTION` and `DROP FUNCTION`. Every one starts with its verb;
    `WITH … INSERT` is refused. `CREATE VIEW` in `$scratch` is refused (filesystem views).
  - **No barrier of its own**: `BEGIN`, `START TRANSACTION READ ONLY` and
    `SET TRANSACTION READ ONLY` are refused. `sys.options` has no read-only option. The open
    source edition refuses `CREATE USER` and `GRANT` ("only supported in Enterprise
    Edition"), so not even a user with only reads can be made. A read-only mode or agents for
    Dremio would be a decision of its own, with its ADR (ADR-079, point 2), and nothing here
    asks for one.
  - **A query Dremio cancels for memory is its error, not a lost connection**: Dremio says so
    with gRPC's `Unavailable` ("Query was cancelled because it exceeded the memory limits set
    by the administrator."), and the next statement runs. Since the plugin's 0.1.3 (SDB-553) a
    status the server sent is a database error and the session stays; only a status tonic made
    of a transport failure loses the connection.

  **They have no read barrier of ours** (`Engine::has_read_barrier`,
  false for them as for MongoDB and Redis): `read_only` is refused when the file loads, agents
  never see them (`AgentView::EngineWithoutBarrier`) and the form offers neither (the engine
  list's `read_barrier`). **Where servers leave the standard, the guard asks** (ADR-079,
  point 6, SDB-469): `Dialect::standard_reading` is true only for this reading (`flightsql` and
  `gizmosql`, H2 and HSQLDB through the JDBC bridge, and someone else's plugin whose manifest
  names no dialect: `ExternalDialect` answers with the reading it borrows). Dremio's own dialect
  is not this reading: Dremio reads `\'` and `$$` as the standard does (SDB-472), so it is not
  asked. On this reading a
  statement holding a backslash right before a quote (`\'`, `\"`) or a dollar quote (`$$`,
  `$tag$`) asks before the script runs, on every connection type (`Risk::OtherReading`, unless
  the statement asks for worse; `guard.rs`'s `other_reading_marker`). The markers are looked
  for in the raw text, inside strings and comments too, and in what the splitter skips (each
  statement answers for the text since the previous one, the last for the rest), after `:name`
  values are written in, so a value ending in a backslash asks. Where the server is not known
  (`flightsql`, a plugin that names no dialect) a lone carriage return in a `--` comment, with
  more text after it, asks too (SDB-666; see "Where a line comment ends" in `dialects.md`). No engine with a dialect of its
  own is asked anything new (`tests/properties.rs`, `guard.rs`'s tests). **Known differences
  that are not marked**, because ordinary text does not hold them: a `;` or a quote inside a
  backticked (`` `a;b` ``) or bracketed (`[a;b]`) name, which the standard reading takes for
  code; `#` comments (MySQL's family, Hive), which it takes for code; and nested block comments
  (`/* /* */ */`, PostgreSQL's family and DuckDB), which it ends at the first `*/`. Tests:
  `tests/flightsql.rs` with
  `SPELAION_TEST_GIZMOSQL=127.0.0.1:31337` (GizmoSQL, as `gizmosql` and `flightsql`); Dremio is
  tested in the plugin's repository. **InfluxDB 3** is a kind of `flightsql` connection in the
  picker (`catalog.rs`): the plugin sends the connection's database as a `database` header on
  every call, which InfluxDB chooses its database by; `tests/influxdb.rs` with
  `SPELAION_TEST_INFLUXDB=127.0.0.1:18181` (no authentication: a token login is not done yet).
- **The engines read as standard SQL say so to the user** (ADR-079, SDB-470):
  `Engine::reads_as_standard_sql` (`flightsql`, `gizmosql`, `h2`, `hsqldb`, and an external
  engine whose manifest names no core dialect; not `dremio`, whose dialect is its own) is the
  engine list's `standard_reading`,
  and the form adds a sentence under *Safety* for them only. The guide's "Connections read as
  standard SQL" (`docs/guide/connections-standard-sql.md`) says what is read, what is not offered and the
  known differences of ADR-079, point 6. A new engine read with `StandardDialect` goes into that
  match too (`catalog.rs`'s test lists them).
- **Neo4j is a plugin whose language is not SQL** (ADR-056): `spelaion-dev/spelaiondb-plugin-neo4j`
  (its HTTP Query API, user and password in HTTP Basic; each statement its own transaction),
  pinned in `plugins.toml`. Its language is `spelaion-dialect`'s `neo4j.rs`: Cypher split at `;`
  outside strings, backticked names and comments, each statement sent as
  `{"database", "statement"}` in the session's database. The guard reads the clauses: any
  `DELETE` asks as a delete, `DROP` as a drop; a write clause is a write, and a procedure
  (`CALL x.y`) and anything unlisted are unknown, never a read. Nodes, relationships, paths,
  lists and maps arrive as JSON cells. The explorer shows each database's node labels and
  relationship types (`ObjectKind::NodeLabel`, `RelationshipType`), opened with a bounded
  `MATCH` (`Dialect::browse_statement`). Like MongoDB and Redis, no read-only mode, no agents
  and no session setup, and no cancel. Tests: `spelaion-core`'s `tests/neo4j.rs` with
  `SPELAION_TEST_NEO4J=127.0.0.1:17474` (and `SPELAION_TEST_SSH` and `SPELAION_TEST_SOCKS`);
  `SPELAION_DEV_PLUGIN_NEO4J` in a development build.
- **Databend only exists as a plugin** (SDB-351): `spelaion-dev/spelaiondb-plugin-databend` (its
  HTTP query API: pages through `next_uri`, the session kept by the client, a cancel by
  `kill_uri`), pinned in `plugins.toml`. What the core has of it: `Engine::Databend`,
  `spelaion-dialect`'s `databend.rs` (Databend's own lexer: backslash escapes in `'…'` and
  `"…"`, backticks without escapes, block comments that do not nest, `$$` bodies, names quoted
  in double quotes), the guard through sqlparser's generic dialect, and its databases as the
  explorer's schemas and the editor's schema, as MySQL's (`objects/mod.rs`). Reached through
  MySQL's protocol instead, it is recognised by its version (`server_family.rs`, SDB-350).
  **No read-only mode and no agents**: it accepts MySQL's read-only modes and writes anyway
  (`has_read_barrier`). Its tests: `tests/databend.rs` with `SPELAION_TEST_DATABEND=127.0.0.1:18320`
  (and `SPELAION_TEST_SSH` and `SPELAION_TEST_SOCKS`); `SPELAION_DEV_PLUGIN_DATABEND` in a
  development build.
- **Spanner only exists as a plugin** (SDB-352): `spelaion-dev/spelaiondb-plugin-spanner` (its
  REST API, GoogleSQL: a session per connection, queries as single-use reads, `BEGIN`/`COMMIT`/
  `ROLLBACK` driving a read-write transaction, DDL through the admin API), pinned in
  `plugins.toml`. A connection's `database` is `projects/<p>/instances/<i>/databases/<d>` and its
  credential is Google's (ADR-095, SDB-557): see Firestore's below, which Spanner shares. Its
  rules are `check_spanner` in `spelaion-config`'s `google.rs`; unlike Firestore's, a file may
  name Google's host (files written before name it) and use Kubernetes to reach an emulator,
  whose host it then names too (a network profile is not in the file: the resolver refuses
  Google's host through one).
  What the core
  has of it: `Engine::Spanner`, `spelaion-dialect`'s `spanner.rs` (GoogleSQL's lexer: backslash
  escapes, triple-quoted strings, `#` comments, backtick names), the guard through sqlparser's
  BigQuery dialect, and its default schema, which has no name, shown as `default` and left out of
  the names the core writes (`objects::qualified_name`). **No read-only mode and no agents** yet
  (`has_read_barrier`): Spanner enforces read-only transactions, but making them a barrier needs an
  ADR. No cancel (the REST API cannot). Its tests: `tests/spanner.rs` with
  `SPELAION_TEST_SPANNER=127.0.0.1:19021` (Google's emulator; the tests create its instance and
  database), and `SPELAION_TEST_SSH` and `SPELAION_TEST_SOCKS`; `SPELAION_DEV_PLUGIN_SPANNER` in a
  development build. Google itself is not tested.
- **Firestore only exists as a plugin** (SDB-336): `spelaion-dev/spelaiondb-plugin-firestore`
  (its REST API v1), pinned at 0.1.2. Its picker card is supported; the form's Firestore branch
  (`AddConnection.tsx`, `firestore`) has no user, TLS tab or Kubernetes, shows the port and asks
  for no credential once an emulator address is typed, and the desktop stores a typed key through
  `spelaion_core::secret_to_keep` (four fields, ADR-095). What the core has:
  - `Engine::Firestore`; `database` is `projects/<p>/databases/<d>` (`spelaion-config`'s
    `google.rs`, `check_firestore`). **Without a `host` it is Google's own Firestore**: the
    resolver sets `firestore.googleapis.com`, port 443 and `verify-full`, and the file must
    name a `password` (a service account key or an access token). **With a host it is the
    emulator**, over plain HTTP: a `password`, a `user`, `[tls]` or the Google host typed by hand
    are refused (ADR-095, points 5, 6 and 8).
  - Google credentials (ADR-095), `spelaion-core`'s `google.rs`, called from `connect_through`:
    `prepare` turns the password into a token (a key's JSON is parsed and a one-hour
    self-signed JWT is signed with `ring`, `aud` = `https://firestore.googleapis.com/`; anything
    else must look like an OAuth token, a path is refused), and `renewable` checks the plugin
    takes `renew_password` (protocol 1.5) right after connecting, then wraps the session in
    `Renewing`, whose task signs a new token every 50 minutes (a minute after a failure) until
    the session drops. An access token from an `env:`, `op://` or `cmd:` reference is renewed
    the same way: `prepare` takes the resolver's `PasswordRenewal` and the task reads it again
    on a blocking thread every 50 minutes, stopping for good when trust or the file no longer
    allow it (`spelaion-config`'s `renewal.rs`); a keychain or `prompt` token is not renewed.
    The check right after connecting sends the token the plugin connected with, so nothing is
    signed or run twice for one connect. `tests/google_renewal.rs` opens a `cmd:` session on a
    recording driver past an hour with tokio's paused clock (the command prints a new token
    each run). `compact_service_account_key` is what a form stores in
    the keychain. Bigtable takes this same model; Spanner took it in SDB-557.
  - `spelaion-dialect`'s `firestore.rs`: the query builder of Firestore's libraries
    (`collection`, `collectionGroup`, `doc`, then `where`, `orderBy`, `limit`, `offset`,
    `select`, `get`), each statement the `runQuery` body or the document's name the plugin is
    sent, under the session's `current_database`. Writes (SDB-558) are of one document each, and
    nothing follows them: `doc(…).set`, `.update` and `.delete` are a `commit` with one write
    (`set` with `merge` and `update` carry an `updateMask`; an empty mask changes nothing, no mask
    replaces the document), `collection(…).add` is a `create`, whose id the server gives, so that
    reading a statement twice gives the same request. All are `Write` to `request_class`, which
    says `Unknown` for anything it did not write: a new kind of write or a new key of one goes
    into `commit_is_known` and into the plugin's own check. The libraries' special values (SDB-778,
    `Special`, `Field`) are read only as what `set` or `update` gives a field: `serverTimestamp`,
    `increment`, `arrayUnion` and `arrayRemove` are the write's `updateTransforms` (plugin 0.1.2)
    and **never in the `updateMask`**, which stays even when it is empty; `deleteField` is a path in
    the mask without a value. `add` refuses them: `createDocument` has no transforms, and an id made
    up in the core would differ between two readings of one statement. The reading refuses a date or
    a time that does not exist (the emulator stores February 30 as March 2), a whole number outside
    64 bits (it would be sent rounded), a list given to `arrayUnion` or `arrayRemove` (the emulator
    keeps a list inside another, Firestore does not) and more than `MAX_DEPTH` (20) levels in a
    value or an `update` path: whatever calls itself on a value must stay under that bound. The plugin sends a write once, and a cancel after it left, or any error but a 4xx, says that it may
    have been applied. **No
    read-only mode and no agents** (ADR-056, point 6). Its tests: `tests/firestore.rs`, a binary of its own run in CI's search and
    document phase (the default phase has no room for the emulator's JVM), with
    `SPELAION_TEST_FIRESTORE=127.0.0.1:18085` and `SPELAION_DEV_PLUGIN_FIRESTORE` in a
    development build. Google itself is not tested.
- **GizmoSQL's backends** (SDB-473, ADR-079's note of 2026-11-30). GizmoSQL 1.42.3 serves DuckDB
  or SQLite and says which in its server name and version, which the plugin gives as
  `server_version` (`gizmosql duckdb v1.5.6`, `gizmosql sqlite 3`). Each finding is a test in
  `spelaion-core`'s `tests/flightsql.rs`, one text sent as one query request through the plugin:
  - **The SQLite backend runs every statement twice**, once at `GetFlightInfo` and again at
    `DoGet`: one `INSERT INTO t VALUES (1)` leaves two rows, `UPDATE t SET a = a + 10` adds 20,
    and `CREATE TABLE` answers "already exists" while the table is there. So **the core refuses
    it as it connects** (`gizmosql.rs`, `OpenError::RefusedServer`, in `connect_through`, so the
    connection test says the same), on all three Flight SQL engines, since it may be reached as
    `flightsql`. A server that says anything else is connected to as before.
  - **The DuckDB backend runs every statement of one request** (`SELECT 1; DROP TABLE t` returns
    1 and drops `t`). So `SELECT E'\''; DROP TABLE t; --'`, one SELECT to the standard reading,
    drops `t` there (`E'\''` is a string to DuckDB): ADR-079's question for a backslash before a
    quote is what stands between such a text and its hidden statements. Its reading otherwise:
    `''` doubles a quote, a backslash is no escape (`'C:\data\'` is a string), `E'a\'b'` is
    `a'b`, `$$…$$` and `$tag$…$tag$` are strings, block comments nest, and backquotes, brackets
    and `#` are errors.
  - **The SQLite backend runs only the first statement of a request** (`SELECT 1; DROP TABLE t`
    leaves `t`) and reads SQLite's SQL: backquoted and bracketed names, no `E''` strings, no nested
    comments, no `#`, and `$` starts a parameter, not a string. **Every client shares one
    connection**: a temporary table one client makes is another's.
  - **No read barrier on either.** DuckDB's `BEGIN TRANSACTION READ ONLY` refuses a write, but
    `COMMIT; CREATE TABLE …` in one request ends it and writes. SQLite has no read-only
    transaction, and its `PRAGMA query_only` would be every client's (not tried as a barrier: a
    write after it left the client that set it waiting). `Engine::has_read_barrier` stays false
    for `gizmosql`.
  - So GizmoSQL keeps the standard reading under its own name: the backend can be told from
    `server_version`, but reading DuckDB's SQL by it would not remove the risk point 6's markers
    cover. The tests need `SPELAION_TEST_GIZMOSQL` (DuckDB) and `SPELAION_TEST_GIZMOSQL_SQLITE`
    (testing/docker's `gizmosql-sqlite`, 127.0.0.1:31338).
- **HiveServer2's engines are one plugin** (`spelaion-dev/spelaiondb-plugin-hive`, SDB-176):
  `hive`, `spark` (Spark's Thrift server), `kyuubi` and `impala`, over HiveServer2's Thrift
  service (SASL `PLAIN`, or no SASL for Impala without a password; no Kerberos yet), pinned in
  `plugins.toml`. A Cloudera cluster's Hive and Impala are these engines. Each reads as HiveQL
  under its own name (`spelaion-dialect`'s `hive.rs`: backquoted names, strings in both quotes
  with backslash escapes), and the guard parses them with sqlparser's Hive dialect and also asks
  before what replaces data without deleting it first (`guard.rs`'s `hive_risk`: `OVERWRITE`
  anywhere, `ALTER TABLE … DROP`). **They have no read barrier of ours** (no read-only session
  or transaction they enforce), as for the Flight SQL engines: no read-only mode, no agents.
  Tests: `tests/hive.rs` with `SPELAION_TEST_HIVE=127.0.0.1:11010` (Hive, and `SPELAION_TEST_SSH`
  for the tunnel); Spark, Kyuubi and Impala are tested in the plugin's repository.
- **H2 and HSQLDB are files opened through the JDBC bridge** (ADR-059, SDB-317):
  `spelaion-dev/spelaiondb-plugin-jdbc`, one plugin for both (engines `h2` and `hsqldb`), a
  native launcher that checks the bridge's jar and starts the user's Java runtime (17 or later)
  on it, pinned in `plugins.toml` (0.1.0). The picker's cards are `catalog.rs`'s; the form
  says what the bridge needs (`AddConnection.tsx`'s `JDBC_BRIDGED`, `fields.jdbcHint`), and the
  Windows smoke has a step that makes an H2 file through it (it needs a Java runtime). What
  the core has of them: `Engine::H2` and `Engine::Hsqldb` (`is_file`: `database` is the file's
  path, no host or tunnel), standard SQL under each name (`spelaion-dialect`, ADR-079), and
  **`jdbc.rs`, which builds every JDBC URL**: the engine's `file:` prefix and the file's absolute path without its
  extension (`.mv.db`; `.script`, `.properties`…), refusing a `;` (H2's `INIT` and every other
  setting come after one), a relative path, a shared folder or a control character before the
  plugin sees it (`connect_through`, `create_file_database`); a connection without a user logs
  in as the engine's administrator (`sa`, `SA`). **Their files have users of their own**
  (SDB-544): `Engine::file_has_users` (H2, HSQLDB) and `Engine::takes_login` (every server and
  those two) decide where `user` and `password` go. The loader refuses either on SQLite and
  DuckDB; the draft keeps them and `add_connection` stores a `keychain` password only where
  `takes_login`; an engine change between files keeps the login for H2 ↔ HSQLDB and drops it
  for SQLite or DuckDB. The form shows its login fieldset from `EngineItem.file_admin` (the
  administrator's name, from `jdbc::default_user`), and shares the password fields with the
  server form (`secretFields`). The user and password go to the plugin beside the URL, never in
  it. Tests: both crates' `tests/jdbc_bridge.rs` (a file whose administrator has a password,
  another user, the keychain, the refusals) and the Windows smoke's H2 step. Any change to
  `jdbc.rs` needs a test that tries to get around it. **No read-only mode and no agents**
  (`has_read_barrier`): no dialect of ours and no barrier tested. What the bridge turns off
  inside a file (Java functions and triggers, H2's source code and linked tables, H2's file and
  network functions and HSQLDB's paths outside the database's folder, ADR-093) is the
  plugin's, with its own adversarial tests there. Its tests here: `spelaion-core`'s
  `tests/jdbc_bridge.rs` and `spelaion-config`'s `tests/jdbc_bridge.rs`, with
  `SPELAION_DEV_PLUGIN_H2` and `SPELAION_DEV_PLUGIN_HSQLDB` pointing at a build of the plugin, or
  the pinned build fetched (and a Java runtime); without the plugin the core's are skipped.
