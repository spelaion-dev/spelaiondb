# Driver contract

- `crates/spelaion-driver-api`: driver contract (ADR-005). Engines are becoming plugins in
  their own processes, each in its own repository (ADR-041, ADR-042, after v0.9): anything
  added to this contract must be able to travel as a message (owned data; no closures, trait
  objects or streams in parameters), and `spelaion-core/src` names a driver crate only in
  `open.rs`, where `Engines` is built (its unit tests take a driver from `open::test_driver`).
  **No test names a driver crate either**: the core's tests take an engine's driver from
  `crates/spelaion-core/tests/engines/mod.rs` (`engines::postgres()`, `engines::create_database`),
  which is `Engines::builtin()`, and the tests of `spelaion-ssh` and `apps/cli` ask the core the
  same way, so an engine's tests run unchanged through its plugin (ADR-041's gate).
  A database that is a file (SQLite, DuckDB) is created by its driver (`Driver::create_database`,
  `Engines::create_file_database`), never by calling a driver crate.
  Results in Arrow with
  `spelaion.logical` / `spelaion.native_type` metadata per column; `Value` for single cells.
  The explorer's folders (ADR-024): `list_objects` (relations), `list_schema_objects`,
  `list_server_objects` and `object_definition`, the last three in each driver's `objects.rs`
  (SQLite's in `spelaion-sqlite-schema`'s `catalog.rs`); each driver's test file checks them against its engine.
  `list_referencing_keys` is `describe_table`'s foreign keys seen from the other side: the keys
  of every table that point to one (in each driver's `introspect.rs`). `object_properties`,
  `table_partitions` and `object_dependencies` (SDB-393, protocol 1.2) are a relation's owner,
  tablespace, engine…, how it is partitioned, and what it uses and what uses it: their defaults
  tell none (no properties, `None`), and dependencies an engine cannot tell are `None`, never an
  empty list; `Dependencies::untracked` names the kinds it does not record. A plugin of an older
  protocol is not asked (`spelaion-plugin-host`). `spelaion-core`'s `tests/object_details.rs`
  fails when a pinned build stops telling any of the three. A property name a driver or a plugin
  sends that is new needs its label in `properties` of both `shell.json`: without one the app
  shows the name as it came. SQLite's are `spelaion-sqlite-schema`'s
  `details.rs` (a view's tables read from the program `EXPLAIN` shows, by root page).
  Protocol 1.3 (ADR-082) adds the schema object kinds `sink`, `connection` and `secret`, the
  server object kinds `cluster` and `cluster_replica` (Materialize's), and
  `server_object_definition`, asked only for the kinds `ServerObjectKind::has_definition` names.
  The host never asks an older plugin for it; the SDK (`serve.rs`, `speaks`) leaves the new
  kinds out of the lists it sends a core that chose 1.2 or older, which could not read them.
  A new kind is a new minor version this way: the kind, the SDK's filter, the host's guard, the
  spec's table and `spelaion-test-plugin`'s cases (`tests/protocol.rs`), then a `plugin-sdk-v*`
  tag the plugins move to.
  `describe_tables` (SDB-220, protocol 1.4) is every table of a schema, each exactly as
  `describe_table` describes it, in a few catalog queries: the ER diagram reads a schema with it
  (`spelaion-core`'s `er::read_model`, each table on its own when it answers `None` or fails,
  and for a listed table it did not bring). Its default is `None`; the host answers `None` for
  a plugin below 1.4, and `health.rs`'s wrapper passes it on. SQLite's is
  `spelaion-sqlite-schema`'s `tables_sql` and `tables` (five queries over `pragma_*`, which
  libSQL's plugin uses too); SQLite over SSH (`remote.rs`) keeps the default. The PostgreSQL,
  MySQL, SQL Server, DuckDB, Oracle and libSQL plugins have it (SDB-524). A driver
  that adds one checks it against `describe_table` table by table in its own tests
  (SQLite's in `tests/sqlite.rs`; every engine's in the core's `tests/er_diagram.rs`), and
  `spelaion-plugin-host`'s `conformance.rs` compares it with `describe_table` (up to 100 tables
  of the first schema that is not a system one) in every plugin's own CI.
  `renew_password` (ADR-095, protocol 1.5) gives an open session a new password for the
  requests it starts from then on: the core renews a Google token with it. Its default refuses;
  the host refuses it for a plugin below 1.5 and adds the new password to the secrets it takes
  out of that plugin's output. A wrapper that sits between `google.rs`'s `Renewing` and the
  plugin must pass it on (`Renewing` holds the plugin's connection directly).
  `list_columns` is every
  column of a schema in one catalog query (metadata search, ADR-043), and `execute_bound` runs
  one read with text values bound to `bound_placeholder`'s placeholders (MySQL binds them to
  user variables with a prepared `SET`, then reads with the text protocol; on GreptimeDB, which
  has none, the read itself is prepared with a `?` per placeholder the dialect's scanner finds,
  so its columns must all be text, ADR-091;
  `Capabilities::bound_params` is false for SQLite over SSH). `insert_rows`'s `TextRows` columns
  are text, or bytes (`ColumnKind::Bytes`, read with `TextRows::cell`; `get` panics on one) for a
  driver whose `Capabilities::insert_bytes` is true, which binds them as its binary type (SDB-464,
  protocol 1.3); the host never sends bytes to a plugin below 1.3 or without it. A new SQL driver
  sets it and its test loads every byte.
  `Dialect::code_ranges` is what lies outside a script's strings, quoted names and comments, as
  that engine's splitter reads them (each dialect builds it from its splitter's own pieces with
  `code_ranges`): the editor's `:name` placeholders (`spelaion-core`'s `params.rs`) are looked
  for only there. `Dialect::copy_data` is the data that belongs to a statement and follows it
  in the script (PostgreSQL's `COPY … FROM STDIN` rows up to a line `\.`, SDB-162): the
  splitter skips it and `code_ranges` leaves it out, so it is never a statement, a placeholder
  or the guard's to read. A psql meta-command line, which PostgreSQL's splitter reads as a
  statement of its own, is code as a whole in its `code_ranges`, with no strings or comments
  in it (SDB-436): a quote there never hides the next statement's placeholder.
  `thread_cancel` is the cancel of the engines that run on a thread of their own (DuckDB, local
  SQLite): their interrupt only reaches the statement running at that moment, so a cancel is
  remembered for everything sent before it (a queued statement never starts, a running one is
  interrupted again until it ends) and never reaches what is sent after it. Every cancel test
  is bounded with `tokio::time::timeout`, so a lost cancel fails in seconds.
