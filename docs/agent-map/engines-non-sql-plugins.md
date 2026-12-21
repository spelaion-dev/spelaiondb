# Engines: plugins with their own language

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
    (SessionPickers.tsx) names it, so a tab shows the database picker.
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
