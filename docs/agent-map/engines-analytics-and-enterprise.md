# Engines: DuckDB, ClickHouse, Trino, Oracle, Firebird and libSQL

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
  nothing printed, `op_cancel` from another thread with the wire encrypted or not), pinned in
  `plugins.toml` (0.1.1). A running statement is cancelled (SDB-547); its picker card tells no
  limitation. What the core has of it:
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
