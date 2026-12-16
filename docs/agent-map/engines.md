# Engines

- Engines reference (SDB-686): `docs/reference/engines.md` is written from `engine_catalog()` and from what the core says each engine can do (`Engine::is_sql`, `reads_as_standard_sql`, `has_read_barrier`, `runs_agent_writes`, `agent_plan_engines`) by `spelaion_core::reference`; `crates/spelaion-core/tests/engines_page.rs` fails when the page differs. A new engine in the catalog, or a change in one of those answers, needs `SPELAION_UPDATE_DOCS=1 cargo test -p spelaion-core --test core engines_page` and the page committed with it. The page is the same on every platform (LocalDB is always written as on Windows).
- **PostgreSQL is a plugin** (ADR-041, ADR-042): its driver is not in this workspace. It lives
  in `spelaion-dev/spelaiondb-plugin-postgres` with its type zoo (each type's text identical
  to `psql`'s; a new type is added there first), its TLS and client certificates (ADR-022)
  and the patched `tokio-postgres`, and this repository pins the release it ships
  (`plugins.toml`). The plugin does the TLS handshake itself, against the host name the core
  gives it with the tunnel's local address. Here, its tests run through that plugin,
  unchanged, `spelaion-ssh`'s tunnel tests included: the pinned build next to the program, or,
  in a development build, the one `SPELAION_DEV_PLUGIN_POSTGRES` points at.
- **MySQL and MariaDB are a plugin** (ADR-041, ADR-042): their driver is not in this
  workspace. It lives in `spelaion-dev/spelaiondb-plugin-mysql` (one program serves both
  engines) with its type zoo and the patched `mysql_async` (`verify-ca` skips the name check),
  and this repository pins the release it ships (`plugins.toml`). What is the core's stays
  here: the dialect (`spelaion-dialect`'s `mysql.rs`), the session's `sql_mode`
  (`sql_mode.rs`), and how a MySQL string that holds a backslash is written
  (`export::sql_literal`, `objects::ddl::mysql_string`; only the clipboard's copies write it
  as `'…'`, by the mode the session said, `export::copied_literal`). `DATE`, `DATETIME` and `TIMESTAMP`
  columns arrive as text with their native type (ADR-005 and ADR-006, 2026-11-12 notes): what
  needs them as dates reads them by native type through `temporal.rs`. Here, their tests run
  through that plugin, unchanged: the pinned build next to the program, or, in a development
  build, the one `SPELAION_DEV_PLUGIN_MYSQL` and `SPELAION_DEV_PLUGIN_MARIADB` point at.
- `crates/spelaion-sqlite-schema` (ADR-058): what every program that talks to SQLite shares,
  with no `rusqlite`, network or runtime: the catalog queries and how their rows become the
  contract's model (`catalog.rs`), and the dynamic typing (ADR-006, `typing.rs`: affinity,
  what the first batch holds, the type decided, `ResultBuilder` from storage-class values to
  Arrow batches). The SQLite driver's two transports and the libSQL plugin are built on it, so
  they show the same explorer and types; plugins take it by the plugin SDK's tag.
  The SQLite driver's `describe_table` reads column and table CHECK constraints from the stored
  CREATE TABLE in the catalog, including their names where given (`tests/sqlite.rs`).
- `crates/spelaion-driver-sqlite`: `rusqlite` in one thread per connection (an actor).
  Its catalog and typing are `spelaion-sqlite-schema`'s; `exec.rs` only reads rusqlite's
  values into it. Its tests need nothing external.
  **It stays compiled into the core** (ADR-041, "SQLite stays compiled in"): the core links
  SQLite for its store anyway, and the driver for a file on a server (`remote.rs`) is built on
  the same catalog queries and typing. Its plugin program (`src/bin`) is never shipped: it is
  how the protocol is tried with a real engine in this repository.
  `remote.rs` opens a file on a server (ADR-018) by running that server's `sqlite3 -safe`
  through `ConnectParams::remote` (an SSH exec channel on the tunnel's last hop,
  `spelaion-ssh::Tunnel::exec`): it must never let a dot-command or an incomplete statement
  reach the shell. Catalog queries and typing are `spelaion-sqlite-schema`'s. Tests against
  `testing/docker/sqlitehost` with `SPELAION_TEST_SSH`.
- **SQL Server is a plugin** (ADR-041, ADR-042): its driver is not in this workspace. It lives
  in `spelaion-dev/spelaiondb-plugin-sqlserver` with its tests and the patched `tiberius` it
  needs for cancel (a TDS Attention), and this repository pins the release it ships
  (`plugins.toml`). T-SQL batches are still split here (`spelaion-dialect`'s `sqlserver.rs`):
  the plugin receives each batch as one statement and may return several result sets. Here,
  its tests run through that plugin, unchanged, with `SPELAION_TEST_MSSQL=127.0.0.1:11433`:
  the pinned build next to the program, or, in a development build, the one
  `SPELAION_DEV_PLUGIN_SQLSERVER` points at. Its other databases (ADR-094) need nothing of
  the plugin beyond the database in `ConnectParams` (the TDS login) and `list_databases`.
  LocalDB (ADR-068) is a SQL Server connection
  whose host is `(localdb)\Instance` (`spelaion-config`'s `localdb_instance`): the plugin
  starts the instance with `SqlLocalDB` and speaks TDS through its pipe, no user means the
  Windows account, the configuration refuses tunnels, ports and certificates to verify, the
  connection test has no address step, and the picker's `localdb` kind exists only on
  Windows. Its real test is the plugin's `tests/localdb.rs` on a Windows machine with
  `SqlLocalDB` (GitHub's runners have it).
- **MongoDB is a plugin whose language is not SQL** (ADR-056): its driver lives in
  `spelaion-dev/spelaiondb-plugin-mongodb` (MongoDB and FerretDB), pinned in `plugins.toml`.
  Its language is the core's, in `spelaion-dialect`'s `mongodb.rs`: a closed subset of the
  shell's method calls, never run as JavaScript. `Dialect::reads_requests` marks such a
  language: the session turns each statement into its command document (`Dialect::to_request`)
  and sends it with `Connection::execute_request` (protocol 1.1), never the text; the guard reads
  the command (`Dialect::request_class`), so `db.c.drop()` and `db.runCommand({drop: "c"})` ask
  alike. `Engine::is_sql` is false for it: a connection file with `read_only` or `[session]` is
  refused when it loads, and agents never see it (`AgentView::EngineWithoutBarrier`), until its
  own barrier exists. Tests: `spelaion-core`'s `tests/mongodb.rs` with
  `SPELAION_TEST_MONGO=127.0.0.1:27017` (or `SPELAION_DEV_PLUGIN_MONGODB` in a development
  build). A `mongodb+srv` address is resolved by the core (`mongodb_srv.rs`: its DNS seed
  list, then TLS always on), and the plugin is given one routed endpoint: a plugin never
  discovers addresses that would bypass the connection's route.
- **Redis is a plugin whose language is not SQL** (ADR-056), the same way: its driver lives in
  `spelaion-dev/spelaiondb-plugin-redis` (Redis and Valkey), pinned in `plugins.toml`. Its
  language is `spelaion-dialect`'s `redis.rs`: one command per line, quoted as `redis-cli`
  quotes, sent as its argument list (`{"args": [...]}`). The core refuses what would change or
  hold the connection (`AUTH`, `SELECT`, transactions, subscriptions, blocking commands); the
  tab's database is chosen above the editor. The guard's lists name the reads and the writes;
  `KEYS`, scripts and anything unlisted are unknown, never a read. The explorer shows each
  database's keys (kind `collection`, the key's type as its comment), read with bounded `SCAN`
  pages by the plugin, and opens one with a bounded command of its type
  (`Dialect::browse_statement`). Tests: `spelaion-core`'s `tests/redis.rs` with
  `SPELAION_TEST_REDIS=127.0.0.1:16379` (or `SPELAION_DEV_PLUGIN_REDIS`).
- **Cassandra is a plugin whose language is shaped like SQL but is not SQL** (ADR-056): its
  driver lives in `spelaion-dev/spelaiondb-plugin-cassandra` (Cassandra and ScyllaDB), pinned in
  `plugins.toml`. CQL is sent as text, as SQL is, but `sqlparser` never reads it: its splitter
  (batches whole), quoting and guard lists are `spelaion-dialect`'s `cql.rs`, through
  `Dialect::statement_class` (what the guard makes of a statement of such a language) and
  `Dialect::refuse_statement` (what the session never sends: `USE`, the keyspace being chosen
  above the editor). `Engine::is_sql` is false for it, so read-only mode, session setup and
  agents are not offered, and its tables open with the core's bounded statement
  (`Dialect::browse_statement`), never the table data tab, which writes SQL. Tests:
  `spelaion-core`'s `tests/cassandra.rs` with `SPELAION_TEST_CASSANDRA=127.0.0.1:19142` (or
  `SPELAION_DEV_PLUGIN_CASSANDRA`).
- **TDengine is a plugin whose SQL is its own** (ADR-056), the same way as CQL: its driver lives
  in `spelaion-dev/spelaiondb-plugin-tdengine`, pinned in `plugins.toml`, and talks to
  taosAdapter's REST API (TDengine's own Rust connector pulls an unmaintained TLS stack, and
  nothing of TDengine's AGPL code is linked). Its splitter, quoting (backticks) and guard lists are
  `spelaion-dialect`'s `tdengine.rs`: a `DELETE` without a `WHERE` deletes every row, `KILL` and
  the cluster's commands drop, `USE` is refused. Through REST a result arrives whole and a cancel
  only stops waiting. The explorer shows super tables as partitioned tables and at most 1,000
  child tables per database. Tests: `spelaion-core`'s `tests/tdengine.rs` with
  `SPELAION_TEST_TDENGINE=127.0.0.1:16141` (or `SPELAION_DEV_PLUGIN_TDENGINE`).
- **OrientDB is a plugin whose SQL is its own** (ADR-056, SDB-346), the same way as TDengine:
  its driver lives in `spelaion-dev/spelaiondb-plugin-orientdb` and talks to OrientDB 3.2's HTTP
  API, one statement per request (`POST /command/<database>/sql`), one database per connection
  (`database` and `user` are required; no client certificate). The binary protocol is not used:
  no maintained Rust client speaks it. Gremlin is not offered: the core cannot read it.
  - What the core has of it: `Engine::Orientdb` (port 2480), `spelaion-dialect`'s
    `orientdb.rs` (its splitter, backtick quoting, guard lists through
    `Dialect::statement_class`, and `Dialect::refuse_statement` for `BEGIN`, `COMMIT` and
    `ROLLBACK` on their own: each request opens and closes the database, so a transaction
    cannot span two statements; a script block such as `IF (true) { BEGIN; …; COMMIT; }` is one
    statement, run in one request), `backslash_escapes` (literals escape `\` and `'` with a
    backslash: a doubled quote is a parse error there) and the picker's card.
  - Found against the server, and kept by the plugin's tests: a body sent as a form is
    URL-decoded (`+` a space, `%41` an `A`), so the plugin sends JSON only; the `sql` language
    refuses a second statement in a request; the plain listener does not answer a TLS hello
    for about 16 seconds (the plugin's `prefer` gives up after two); a class whose name holds a
    backslash broke the test database's schema (OrientDB's bug: never create one in a test).
  - No read barrier is offered (`has_read_barrier` false): the server keeps a `reader` role,
    but nothing in the core proves a connection's user has only that role, and server-side
    functions run as their own code. Read-only mode, session setup and agents are not offered.
  - The explorer: the database is the one schema; its classes come from `metadata:schema`
    (vertex classes `node_label`, edge classes `relationship_type`, the others `collection`;
    OrientDB's own classes left out) and open with `SELECT FROM \`Class\` LIMIT 200`.
  - Pinned in `plugins.toml` (0.1.0). Its picker card says a running query cannot be cancelled
    (`limitations.orientdb`: the HTTP API has no way to), and its form says what one request per
    statement means (`fields.orientdbHint`). It has no mark in Simple Icons or Devicon. Tests:
    `spelaion-core`'s `tests/orientdb.rs`, a binary of its own run in the warehouses' phase
    (`testing/docker`'s `orientdb`, `warehouse` profile, 768 MB), with
    `SPELAION_TEST_ORIENTDB=127.0.0.1:12480`; the dialect's in `spelaion-dialect` (its unit tests
    and `split_properties.rs`); the Windows smoke's OrientDB step.
- **CouchDB is a plugin whose language is the core's HTTP requests** (ADR-056, SDB-333): its
  driver lives in `spelaion-dev/spelaiondb-plugin-couchdb` (CouchDB 3's HTTP API, HTTP Basic;
  without a user, no header). The language is the one the search engines use,
  `spelaion-dialect`'s `http.rs` (a method, a plain path, a query and an optional JSON body, sent
  as `{"method", "path", "query", "body"}`), with CouchDB's own routes in `http/couchdb.rs`:
  - The guard: GET and HEAD read, unless a segment runs a design document's code (`_show`,
    `_list`, `_update`, `_rewrite`: unknown); POST reads only on the query routes (`_find`,
    `_explain`, `_all_docs`, views, `_changes`, `_bulk_get`…); deleting a database, a design
    document or an index and `_purge` drop; deleting a document is a write; changes to the
    server's configuration, nodes, sessions, `_users`, `_replicator`, replications and a
    database's `_security` are unknown. None of the search engines' rules apply to it (a
    document may have a field named `script`).
  - The explorer's contract with the plugin: each database is a schema (only the connection's
    `database` when it names one: `_all_dbs` is an administrator's), and its objects are
    `_all_docs`, `_design/<name>` and `_design/<name>/_view/<view>`, all `collection`. They open
    with a Mango `_find` of 200, the design document, and the view with `limit=200`; a name that
    would need escaping opens nothing (the core's paths are plain, so a database whose name holds
    `/` is browsed but not opened). Mango indexes are listed without views.
  - `Engine::Couchdb` (port 5984; `host` required, `user`, `password` and `database` optional,
    client certificates allowed). No read barrier, read-only mode, session setup or agents.
  - Pinned in `plugins.toml` (0.1.0). Its form says that a user who is not an administrator
    names a database (`fields.couchdbHint`); the editor's HTTP mode (`httpLanguage.ts`) suggests
    the explorer's paths. Its mark is Simple Icons' `apachecouchdb`. Tests: `spelaion-core`'s
    `tests/couchdb.rs`, a binary of its own run in CI's search and document phase with the
    bastions (`testing/docker`'s `couchdb`, `documents` profile, 384 MB), with
    `SPELAION_TEST_COUCHDB=127.0.0.1:15984`; the routes' unit tests in `http/couchdb.rs`;
    `spelaion-config`'s `tests/couchdb.rs`; the Windows smoke's CouchDB step. CouchDB locks a
    user out after a few failed logins: no test logs the administrator in with a wrong password.
- **SurrealDB is a plugin whose SurrealQL is its own** (ADR-056, SDB-334): its driver lives in
  `spelaion-dev/spelaiondb-plugin-surrealdb` and talks to SurrealDB 4's HTTP API, one statement
  (or one whole transaction) per request (`POST /sql`, the body as it is). A connection's
  `database` is `namespace/database` (`host`, `database` and `user` are required, the format is
  checked when the file loads; no client certificate). Every request names both in SurrealDB's
  headers, and where the user is defined: the plugin tries a root user, then the namespace's,
  then the database's, when the connection opens.
  - What the core has of it: `Engine::Surrealdb` (port 8000; `chooses_databases`: the tab's
    picker lists the namespaces' databases the user may see and moves the session, and
    `databases` narrows it; names are case-sensitive), `spelaion-dialect`'s `surrealdb.rs` (see
    `dialects.md`), `backslash_escapes` and the picker's card. The frontend's `databaseSwitching`
    (EditorTab.tsx) names it, so a tab shows the database picker.
  - Found against the server, and kept by the tests: nothing lasts past a request (`USE`, `LET`,
    a transaction), so the core sends a transaction whole and refuses a lone `USE`; the server
    parses a whole request before it runs any of it, so a request it cannot read runs nothing;
    an unterminated `BEGIN` is not run ("Missing COMMIT statement"); the request's outcome is
    its first error that says why, or its last result that is not `NULL`.
  - No read barrier is offered (`has_read_barrier` false): SurrealDB's `VIEWER` role exists,
    but nothing in the core proves a connection's user has only it, and custom functions run
    their own code. Read-only mode, session setup and agents are not offered.
  - The explorer: the database is the one schema; its tables come from `INFO FOR DB STRUCTURE`
    (`RELATION` tables `relationship_type`, the others `collection`) and open with
    `SELECT * FROM \`table\` LIMIT 200`. Its mark is Simple Icons'.
  - Pinned in `plugins.toml` (0.1.0). Its picker card says a running query cannot be cancelled
    (`limitations.surrealdb`), and its form says what a place and one request per statement
    mean (`fields.surrealdbHint`; the database's placeholder is `main/main`).
  - Tests: `spelaion-core`'s `tests/surrealdb.rs`, a binary of its own run in the search and
    document phase (`testing/docker`'s `surrealdb`, `documents` profile, 384 MB, with the two
    bastions), with `SPELAION_TEST_SURREALDB=127.0.0.1:18010`; the dialect's in
    `spelaion-dialect` (its unit tests and `split_properties.rs`); the Windows smoke's SurrealDB
    step.
- **Couchbase is a plugin whose SQL++ is its own** (ADR-056, SDB-332), the same way as
  OrientDB: its driver lives in `spelaion-dev/spelaiondb-plugin-couchbase` and talks to the
  cluster's Query Service (`POST /query/service`, 8093, 18093 with TLS), one statement per
  request, as JSON, with `request_plus` consistency. `user` is required; `database`, when set,
  is the one bucket the explorer shows (a statement names its keyspace as
  `bucket.scope.collection`); no client certificate. The key-value API, Search, Analytics and
  Eventing are not offered.
  - What the core has of it: `Engine::Couchbase` (port 8093), `spelaion-dialect`'s
    `couchbase.rs` (its splitter, backtick quoting, guard lists through
    `Dialect::statement_class`, `Dialect::refuse_statement` for transactions, and the bounded
    `SELECT META(d).id AS \`META().id\`, d.* … LIMIT 200` that opens a collection),
    `backslash_escapes` and the picker's card, with Simple Icons' mark. Pinned in `plugins.toml`
    (0.1.0); its form says what one request per statement and the optional bucket mean
    (`fields.couchbaseHint`).
  - Found against the server, and kept by the plugin's tests: a refused login and a missing role
    both come with HTTP 401 (code 2120 is the login, 13014 a role); a running request stops when
    its connection closes (the plugin cancels that way, with no role needed); a read sees the
    writes before it only through an index (a sequential scan and `COUNT(*)` alone lag); `INFER`
    and the catalog see new documents, scopes and collections a moment later; a collection
    dropped and created again under the same name is read as the old one for a while. Tests
    therefore make new names in a scope of their own per run and test, and wait for them.
  - No read barrier is offered (`has_read_barrier` false): Couchbase's RBAC has read-only roles,
    but nothing in the core proves a connection's user has only those. Read-only mode, session
    setup and agents are not offered.
  - The explorer: each bucket's scopes are schemas named `bucket.scope` (from `system:keyspaces`,
    which names a bucket's default collection by the bucket alone, and `system:scopes`, which
    leaves `_default` out), their collections `collection` objects; a collection is described by
    `INFER` over a sample of 1,000 documents with no sample values.
  - Tests: `spelaion-core`'s `tests/couchbase.rs`, a binary of its own run in the warehouses'
    phase (`testing/docker`'s `couchbase`, `warehouse` profile, 1 GB, set up by
    `couchbase/init.sh`), with `SPELAION_TEST_COUCHBASE=127.0.0.1:18093`; the dialect's in
    `spelaion-dialect` (its unit tests and `split_properties.rs`); the configuration's in
    `spelaion-config`'s `tests/couchbase.rs`; the Windows smoke's Couchbase step.
  - The core's tests create and drop indexes one at a time (`INDEX_CHANGES`), and each
    statement and explorer request there has a 60 s limit (SDB-567). On a bucket with no index,
    two builds at once can stall `CREATE PRIMARY INDEX`: the indexer retries the second one
    (`ErrPartialVbStart`) while the first opens the bucket's maintenance stream. The Query
    Service's own `timeout` is 0, no limit, so only the core's statement timeout ends such a
    wait. A new test that makes an index goes through `collection()`.
- **Harper is a plugin whose SQL is read by the core** (ADR-056, ADR-096, SDB-335): its driver
  lives in `spelaion-dev/spelaiondb-plugin-harper` and talks to Harper 5's operations API
  (`POST /`, 9925): each statement alone in the `sql` operation, the explorer through
  `describe_all` / `describe_database` / `describe_table`, the login checked with `user_info`;
  no administrative operation is ever sent. `user` is required; `database`, when set, is the one
  database the explorer shows; no client certificate.
  - What the core has of it: `Engine::Harper` (port 9925), `spelaion-dialect`'s `harper.rs`
    (AlaSQL's lexical rules, the first-word rule, guard lists, `browse_statement`),
    `backslash_escapes` and the picker's card (no mark in Simple Icons or Devicon, so the
    marks-less cap is one higher). Pinned in `plugins.toml` (0.1.0); its form says what one
    request per statement, no cancel and the optional database mean (`fields.harperHint`).
  - Found against the server (ADR-096 has them all): Harper runs only the first statement of a
    request and drops the rest without a word; a statement it cannot name by its first word
    fails with `unsupported SQL type`; a running query goes on after its client has gone (no
    cancel), and a heavy one can exhaust Node's heap and stop the server; a table name may hold
    `'`, which no SQL can write.
  - No read barrier is offered (`has_read_barrier` false): Harper's roles have per-table
    permissions, but nothing in the core proves a user holds only read ones, and a super user
    reads the `system` tables. Read-only mode, session setup and agents are not offered.
  - Tests: `spelaion-core`'s `tests/harper.rs`, a binary of its own run in the warehouses' phase
    (`testing/docker`'s `harper`, `warehouse` profile, 768 MB), with
    `SPELAION_TEST_HARPER=127.0.0.1:19925`; they make their databases and tables through the
    operations API, which SQL cannot. The dialect's in `spelaion-dialect` (its unit tests and
    `split_properties.rs`); the configuration's in `spelaion-config`'s `tests/harper.rs`; the
    Windows smoke's Harper step.
- **DuckDB is a plugin** (ADR-041, ADR-042): its driver is not in this workspace. It lives in
  `spelaion-dev/spelaiondb-plugin-duckdb` with its type zoo, and this repository pins the
  release it ships (`plugins.toml`). The core does not compile DuckDB. Here, DuckDB's tests
  run through that plugin, unchanged: the pinned build next to the program, or, in a
  development build, the one `SPELAION_DEV_PLUGIN_DUCKDB` points at (a build of the plugin's
  repository). Without either, a DuckDB connection fails saying which file is missing. One
  open per file shared by every session (ADR-016) holds because one plugin process serves
  them all.
- **ClickHouse only exists as a plugin** (ADR-041, stage 3): `spelaion-dev/spelaiondb-plugin-clickhouse`
  (its HTTP interface, one server-side session per connection that is never silently
  replaced, results as the server's `TabSeparatedWithNamesAndTypes` text), pinned in
  `plugins.toml`. What the core has of it: `Engine::Clickhouse`, `spelaion-dialect`'s
  `clickhouse.rs`, its rules in `classify.rs` (table functions that reach outside: `url`,
  `file`, `s3`, `remote`, `mysql`, `executable`…), `guard.rs` (`ALTER TABLE … DROP | CLEAR`)
  and its read barrier: no transactions, so the session's `readonly` setting
  (`readonly.rs`'s `clickhouse_read_only`), set once for agents' reads, exports, column
  statistics and read-only connections, and never set twice (a user whose profile is
  read-only cannot set it). It declares no transactions and no editing, and agents' writes
  are refused (`run_write` needs a transaction). Imports load into a table of our own put in
  place by one atomic rename (ADR-066: `import/staged.rs`; new tables only, `Atomic`
  databases only); the preview's `kept_whole`, from `staged::applies_to`, is what makes the
  import dialog show that line instead of "Commit every" (SDB-460), never the engine's name
  in React; a copy's plan carries the same answer as `CopyPlan::kept_whole`
  (`import::keeps_whole`), and the copy dialog shows that line in its review step (SDB-512). Data search writes its
  ClickHouse forms (`toString`, `positionCaseInsensitiveUTF8`, `substringUTF8`; its `String`
  is searched as text) and binds `{pN:String}`. Its plans are estimated only
  (`plan/clickhouse.rs`, `tests/plans_clickhouse.rs`; no ANALYZE). Its
  tests: `tests/clickhouse.rs` with `SPELAION_TEST_CLICKHOUSE=127.0.0.1:18123` (and
  `SPELAION_TEST_SSH` for the tunnel); `SPELAION_DEV_PLUGIN_CLICKHOUSE` in a development build.
  The test ClickHouse is plain HTTP, so every test connects with `TlsMode::Disable`, never the
  default `prefer`: the plugin up to 0.1.3 sometimes waited the whole connect timeout on
  `prefer`'s TLS greeting there, which was CI's "could not connect … within 15 s" (SDB-465;
  fixed in the plugin, whose own tests keep `prefer` on a plain port).
- **Trino and Presto are one plugin** (`spelaion-dev/spelaiondb-plugin-trino`, engines `trino`
  and `presto`: the same HTTP protocol, results polled page by page through `nextUri`, the
  session kept in the client), pinned in `plugins.toml`. One dialect for both
  (`spelaion-dialect`'s `trino.rs`, named `trino`, as MariaDB reads as `mysql`). Their read
  barrier is `START TRANSACTION READ ONLY`, which the server enforces for every catalog
  (`READ_ONLY_VIOLATION`), always rolled back (`readonly.rs`, the exports' `barrier`); the
  classifier refuses the `query` and `raw_query` table functions, which send their text to the
  database behind a catalog. The explorer's three levels are catalogs (its databases), schemas
  and tables. Declared off: the app's transaction controls (writes depend on each catalog's
  connector), editing, imports, plans and data search; agents' writes are refused; a read-only
  connection relies on the core's check (no session-wide read-only mode). Tests:
  `tests/trino.rs` with `SPELAION_TEST_TRINO=127.0.0.1:18080` and
  `SPELAION_TEST_PRESTO=127.0.0.1:18081`.
- **Oracle only exists as a plugin** (ADR-059): `spelaion-dev/spelaiondb-plugin-oracle`, on
  Oracle's pure-Rust thin driver `oracledb`, vendored and patched there (its
  `vendor/oracledb/PATCHED.md`: cancel, TLS checked against the host through a tunnel,
  nothing printed, no aws-lc), pinned in `plugins.toml`. What the core has of it:
  `Engine::Oracle` (`database` is the service name), `spelaion-dialect`'s `oracle.rs`
  (statements end at `;`, which is not sent; a PL/SQL unit keeps its `;`s until a line holding
  only `/`; `q'[…]'` strings), and `guard.rs`'s reading of a PL/SQL block it cannot parse
  (`oracle_unparsed_risk`: a risky word or dynamic SQL in an anonymous block asks; defining a
  unit asks nothing). It has **read-only connections and agents** (SDB-476), but only on a
  session that proves the barrier: `has_read_barrier` is now true and `read_only` loads. A
  session setting is never the barrier, because a function with an autonomous transaction writes
  from inside a `SELECT`, even in a read-only transaction (ADR-059's 2026-11-15 note), and undoes
  any session setting that would stop it (`DISABLE COMMIT IN PROCEDURE`, `READ_ONLY = TRUE`) with
  an `ALTER SESSION` of its own (the 2026-11-23 note; `tests/oracle.rs` keeps that evidence).
  Streaming exports, column statistics, the data search and "read-only for this session" run on
  a session that passed the check, and keep refusing with its sentence on every other (SDB-478):
  `export_stream::read_only_transaction`'s Oracle arm takes the read's own session's stored answer
  (`read_only_transaction_refusal`: refused when the check failed or never ran, `OracleBarrier`), asks the
  four database-wide answers again (`oracle_reads_allowed`), sends no `SET TRANSACTION` and ends
  by the transaction state (`end_oracle_read`); the toggle runs the whole check on the session
  itself (no transaction open, so its `ROLLBACK` probe changes nothing). Column statistics and the
  search write Oracle's SQL (`FETCH FIRST`, a derived table without `AS`, `:1`, `TO_NUMBER`,
  `DBMS_LOB.INSTR`). Tests: `tests/oracle_reads.rs`, and `export_stream`'s unit tests (no
  `ROLLBACK` or `SET TRANSACTION` is sent, which the server's own statistics cannot show). ADR-080 bases the barrier on a user the database keeps read-only;
  `testing/docker` has one (`spelaion_ro`), and `tests/oracle.rs` keeps what it refuses and the
  write a link to a writable user still lets through (ADR-080's note of 2026-11-28, which
  contradicts its point 8). ADR-092 supersedes ADR-080's points 3, 6, 7, 8 and 9: the barrier
  also needs a database with no link, no user Java, no `connect` host ACE for a non-Oracle
  principal and no library outside Oracle's schemas (asked of `SYS.DBA_DB_LINKS`,
  `SYS.DBA_OBJECTS`, `SYS.DBA_HOST_ACES` and `SYS.DBA_LIBRARIES`, read under a DBA's grant, at
  open and before each agent read; ADR-092's notes of 2026-11-28 and 2026-11-30, both accepted by
  Pablo), Oracle gets no `SET TRANSACTION READ ONLY`, and a read ends by the driver's transaction
  state, never by a `ROLLBACK`. It is on (SDB-476): `open_connection` proves the six answers per
  session (readonly.rs::`oracle_read_only`, surfaced as the typed `OracleReadOnly` the connection
  test reads), `run_read_only` re-checks the four dynamic answers before each agent read, and a read
  ends by the transaction state — idle reused, otherwise the session is closed (a read-only user
  cannot roll back). `testing/docker`'s `spelaion_ro` holds `SELECT_CATALOG_ROLE`, which the check
  needs to read the dictionary. The core's own
  layers are built ahead of the barrier (SDB-475): `classify.rs`'s read-only classifier has an
  Oracle arm (it refuses the packages, URI types and `@link` names that reach outside the
  database, in any part of a name and however written, and `SELECT … FOR UPDATE`), and
  `classify_session_setup` reads Oracle's `ALTER SESSION` from the tokens (sqlparser does not
  parse it), allowing only read-only-safe parameters and refusing `ENABLE COMMIT IN PROCEDURE`,
  `SET READ_ONLY`, `SET CONTAINER` and every `SET TRANSACTION`. These are a clear message, not the
  guarantee (ADR-020): a view or a definer's-rights function still hides a call or a link, as
  `tests/oracle.rs` shows; the barrier is the read-only user with no database link, not these
  names. Its tests:
  `tests/oracle.rs` with
  `SPELAION_TEST_ORACLE=127.0.0.1:11521` (and `SPELAION_TEST_SSH` for TLS through the two
  bastions); `SPELAION_DEV_PLUGIN_ORACLE` in a development build.
- **Firebird only exists as a plugin** (SDB-319): `spelaion-dev/spelaiondb-plugin-firebird`, on
  rsfbclient's pure Rust client, vendored and patched there (its `vendor/rsfbclient-rust/
  PATCHED.md`: the server's own text for NUMERIC, DECIMAL, DECFLOAT, DATE, TIME and the zoned
  types, every blob, `OCTETS` as bytes, a connect timeout, `SET TRANSACTION`'s transaction,
  nothing printed), pinned in `plugins.toml` (0.1.0). Its picker card says a running query
  cannot be cancelled yet: the client sends no `op_cancel` (SDB-547). What the core has of it:
  `Engine::Firebird` (`database` is the path on the server or an alias), `spelaion-dialect`'s
  `firebird.rs` (`SET TERM`, PSQL modules kept whole, `q'{…}'`), `guard.rs`'s
  `firebird_unparsed_risk` (an `EXECUTE BLOCK` asks for a risky word or `EXECUTE STATEMENT`;
  defining a module asks nothing), `SET TRANSACTION` as the transaction's begin
  (`transaction.rs`), OFFSET … FETCH instead of `LIMIT` (table pages, previews, column
  statistics, data search), and one schema, `default`, left out of the names it writes
  (`qualified`, `qualified_name`). Its read barrier (`has_read_barrier`): agents read in
  `SET TRANSACTION READ ONLY`, read back from `MON$TRANSACTIONS` before the statement
  (`Session::firebird_read_only`, also for streaming exports) and always rolled back; a
  read-only connection's plugin starts every transaction read-only and is read back at open
  (`session_setup::read_only_is_read_back`). The server refuses table writes in it, also in an
  autonomous transaction and through `EXECUTE STATEMENT … ON EXTERNAL`; **a sequence still
  moves on**: written out (`GEN_ID`, `NEXT VALUE FOR`) the classifier refuses it, but a function
  or procedure that calls it is a read to the classifier. Pablo accepted it, documented
  (SDB-319, 2026-11-30): the form's safety note (`fields.barrierNotes.firebird`) and the
  connections guide say so, and `tests/firebird.rs`'s
  `agents_read_firebird_in_a_read_only_transaction` keeps the evidence (a function's `GEN_ID`
  moves the sequence in an agent's read). Do not drop that test or the note without a decision. Its tests: `tests/firebird.rs` with
  `SPELAION_TEST_FIREBIRD=127.0.0.1:13150` and `SPELAION_DEV_PLUGIN_FIREBIRD`.
- **libSQL only exists as a plugin** (ADR-058): `spelaion-dev/spelaiondb-plugin-libsql` (Hrana
  over HTTP, a stream as the session; the token is the password), pinned in `plugins.toml`. Its
  results and explorer come from `spelaion-sqlite-schema` by the SDK's tag, so they are
  SQLite's. What the core has of it: `Engine::Libsql` (no database: a server serves one per
  address), SQLite's dialect and guard. Like Oracle, **no read-only mode and no agents**
  (`has_read_barrier`; ADR-058, point 4: no session barrier, and a read-only token is the
  server's), and no cancel. Its tests: `tests/libsql.rs` with `SPELAION_TEST_LIBSQL=127.0.0.1:18095`
  (and `SPELAION_TEST_SSH` and `SPELAION_TEST_SOCKS` for the tunnel and the proxy);
  `SPELAION_DEV_PLUGIN_LIBSQL` in a development build.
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
  values are written in, so a value ending in a backslash asks. No engine with a dialect of its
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
  password an OAuth access token (a core secret: a `cmd:` secret may run gcloud). What the core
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
  (its REST API v1), pinned at 0.1.0. Its picker card is supported; the form's Firestore branch
  (`AddConnection.tsx`, `firestore`) has no user, TLS tab or Kubernetes, shows the port and asks
  for no credential once an emulator address is typed, and the desktop stores a typed key through
  `spelaion_core::secret_to_keep` (four fields, ADR-095). What the core has:
  - `Engine::Firestore`; `database` is `projects/<p>/databases/<d>` (`spelaion-config`'s
    `google.rs`, `check_firestore`). **Without a `host` it is Google's own Firestore**: the
    resolver sets `firestore.googleapis.com`, port 443 and `verify-full`, and the file must
    name a `password` (a service account key or an access token). **With a host it is the
    emulator**, over plain HTTP: a `password`, a `user`, `[tls]` or the Google host typed by hand
    are refused (ADR-095, points 5, 6 and 8).
  - Google credentials (ADR-095), `spelaion-core`'s `google.rs`, called from `connect_driver`:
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
    the keychain. Bigtable takes this same model; Spanner keeps its own until SDB-557.
  - `spelaion-dialect`'s `firestore.rs`: the query builder of Firestore's libraries
    (`collection`, `collectionGroup`, `doc`, then `where`, `orderBy`, `limit`, `offset`,
    `select`, `get`), each statement the `runQuery` body or the document's name the plugin is
    sent, under the session's `current_database`. Everything reads; `request_class` says
    `Unknown` for anything it did not write. **No read-only mode and no agents** (ADR-056,
    point 6). Its tests: `tests/firestore.rs`, a binary of its own run in CI's search and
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
    it as it connects** (`gizmosql.rs`, `OpenError::RefusedServer`, in `connect_driver`, so the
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
  the core has of them: `Engine::H2` and
  `Engine::Hsqldb` (`is_file`: `database` is the file's path, no host, tunnel or login in the
  form), standard SQL under each name (`spelaion-dialect`, ADR-079), and **`jdbc.rs`, which
  builds every JDBC URL**: the engine's `file:` prefix and the file's absolute path without its
  extension (`.mv.db`; `.script`, `.properties`…), refusing a `;` (H2's `INIT` and every other
  setting come after one), a relative path, a shared folder or a control character before the
  plugin sees it (`connect_driver`, `create_file_database`); a connection without a user logs
  in as the engine's administrator (`sa`, `SA`). Any change to `jdbc.rs` needs a test that tries
  to get around it. **No read-only mode and no agents** (`has_read_barrier`): no dialect of ours
  and no barrier tested. What the bridge turns off inside a file (Java functions and triggers,
  H2's source code and linked tables, H2's file and network functions and HSQLDB's paths outside
  the database's folder, ADR-093) is the plugin's, with its own adversarial tests there. Its
  tests here: `spelaion-core`'s `tests/jdbc_bridge.rs` and `spelaion-config`'s
  `tests/jdbc_bridge.rs`, with `SPELAION_DEV_PLUGIN_H2` and `SPELAION_DEV_PLUGIN_HSQLDB` pointing at
  a build of the plugin, or the pinned build fetched (and a Java runtime); without the plugin the
  core's are skipped.
