# Core: sessions, connections and results

- `crates/spelaion-core`: `open_connection` (resolved configuration → tunnel from the
  `TunnelPool` if any → driver → `Session`), `Session` (splits and runs scripts: stop,
  continue or ask on an error, with a statement timeout and a summary; the "ask" pause and its
  ticket are in `script.rs`, ADR-035; with `ScriptOptions::statement_savepoints`, the user's
  setting, a savepoint of the core's around each of the user's statements in a transaction on
  PostgreSQL rolls back only a failed one, ADR-086: never around transaction control, never in
  the history, `transaction::statement_savepoint` says which engines, `tests/script_runs.rs`)
  and `ResultStore` (results in the core, served in Arrow IPC windows).
  A run's `ScriptSummary::failures` lists its failed statements (`FailedStatement`: index, byte
  range and line in the text that ran, error; the first `LISTED_FAILURES`, SDB-570): every
  place that counts a failure goes through `ScriptSummary::fail`, `end_on_panic` included. The
  editor marks and lists them, and offers the rest only after a plain `ScriptStop::Failed`, so
  a stop says whether the transaction was aborted or rolled back in every mode, Stop included
  (ADR-035); `run_file.rs` returns the same list, its errors redacted.
  The `TunnelPool` shares one SSH chain between connections only when `tunnel_pool_key`
  (`open.rs`) is the same: the connection's layer, the folder whose profile it is, the teams'
  `known_hosts` snapshots used to verify it, including their entries and paths (ADR-075),
  its name, settings, proxy, SSM and hops. A new field of `ResolvedTunnel` that changes what
  the chain is or how it is verified goes into that key.
  Why a connection did not open is what a server, a proxy or kubectl said, which may repeat the
  secrets it was sent (SDB-810). `open_for`, `open_route` and `test_tunnel` end in
  `open_secrets::hidden`, which redacts every text from outside and keeps the variant, the codes
  and the configuration's names; a new error variant has to say there which of the two it is. Its
  `Redactor` knows the configuration's secrets, the typed password and the dialogs' answers, and
  those of the opening that made a shared tunnel (`PooledTunnel`). A password is learned with its
  user (`add_login`), so that `user:password` in base64 goes too, except inside a longer text
  that was encoded whole. `OpenConnection` keeps it: a lost session's reason (`Health::lose`,
  `Liveness`, `tunnel_down`) goes through it, and so must any other answer shown right after
  opening (`hide_secrets`). What the server answers about its catalog or its current database is
  hidden in one place, `Tracked::read`, for the explorer, the pickers, the agents and the dumps: a
  new method of `Connection` goes through it unless it runs a statement. Text from outside is
  never written with `{:?}` before it is redacted: a secret with a quote is escaped and no longer
  found. `tunnel_state` has the raw reason: never show or log it. What a server answers to a
  statement is shown as it is, except for the secrets a plugin was given, which its host takes
  out.
  A stored result's end is one type, `ResultEnd` (SDB-367, ADR-060): `Loading`, `Whole`, or
  `Partial(PartialReason)` (cancelled, failed, timed out, connection lost). Only `session.rs`
  sets it, where a statement's stream stops (and `end_on_panic` for a run that panics), and it
  announces it with `CoreEvent::ResultEnded` before the statement's own end; a partial result
  keeps its rows and is still sorted, filtered and charted as the rows it has (SDB-275). Ask
  `StoredResult::end()`, never the statement's messages. A freed result is `ResultFreed`
  (`ResultStore::stored`), one typed error with one text. `src/result_end_tests.rs` pins every
  ending.
  `catalog.rs` lists the engines of the "add connection" picker (planned ones included); a
  server that speaks another engine's protocol is a kind of that engine's connection there
  (CockroachDB, YugabyteDB and TimescaleDB are PostgreSQL connections, SDB-169, and so is
  RisingWave, SDB-302, which gets no agents: a view hides its table functions that reach
  other servers from the classifier, ADR-020's 2026-11-23 note; Materialize, SDB-303, which
  gets no agents either: its read-only transaction lets DDL through; and CrateDB, SDB-304,
  which has no transactions: like RisingWave, its editor sessions follow none, ADR-031's
  2026-11-23 note; TiDB, OceanBase
  and SingleStore are MySQL connections, SDB-170, and so is GreptimeDB, SDB-344, whose rows the
  MySQL plugin keys by primary key and time index, and an append-only table by nothing, and
  StarRocks, SDB-310, whose primary keys the plugin reads from `information_schema.columns`
  and whose imports and data search it refuses, since it prepares neither), and
  `server_family.rs` reads which server a PostgreSQL or MySQL session reached from the server:
  one that does not enforce its engine's read-only transaction or session mode gets no agents,
  streaming reads or read-only connections, nor a data search except GreptimeDB's own (ADR-091,
  `core-scripts-and-navigation.md`) (unchecked PostgreSQL forks neither), and a
  read-only connection's session mode is read back from the server after it is set (a MySQL
  fork that names itself as MySQL is caught there). A MySQL transaction's read-only
  mode cannot be read back, so a fork that accepts it and writes anyway must be recognised by
  its version (GreptimeDB; Databend, whose version only says MySQL and its own release, SDB-350;
  StarRocks, a MySQL connection in the picker whose comment is only its release and commit, by
  asking its own `current_version()`, SDB-310). `ServerFamily::opens_transactions` is false where
  `START TRANSACTION` and `autocommit = 0` open nothing (CrateDB, GreptimeDB, StarRocks, and
  RisingWave's read-write `BEGIN`, SDB-304): the
  session does not follow transactions there, so manual commit is refused rather than offered.
  On a SQL Server connection it tells only Babelfish apart (`@@VERSION`, SDB-313, ADR-020's
  note): its transactions hold, but its T-SQL reaches PostgreSQL's functions past SQL Server's
  rolled-back transaction, so it gets no agents, read-only connections or streaming reads
  (`tests/babelfish.rs`, against `testing/docker/babelfish`).
  Like `readonly.rs`, any change
  there needs tests that try to get around it (`tests/postgres_family.rs` and
  `tests/mysql_family.rs`, against `testing/docker/pg-family` and `mysql-family`, and GreptimeDB
  in the main project's `warehouse` profile, which CI runs).
  `cleartext.rs` (SDB-396) decides whether a driver may answer MySQL's `mysql_clear_password`,
  which sends the password as typed: only over TLS that checks the server's certificate or
  through an SSH tunnel with hops (a proxy, SSM or Kubernetes alone is refused), asked in
  `open::connect_through`, the one gate every connection goes through, before the driver is
  called; like `classify.rs`, any change there needs tests that try to get around it
  (`tests/cleartext.rs`). A server that was not reached (SDB-790) is read there too, for every
  engine: `unreached.rs` finds the system's error in the driver's text by its code, never by
  its words, which are in the system's language, and leaves each cause once. That text, in
  English, goes to logs, agents, the command line and the connection test;
  `OpenError::not_reached` gives the app the reason, the host and the port of the server that
  was dialled (the database, or the SSH server or proxy before it) and the system's words
  apart. A plugin needs nothing for it but `DriverError::Connection` with the system error's
  text as Rust writes it. Through a tunnel the driver only sees its local end close
  (SDB-800), and some go on trying until the limit (MongoDB's): `open::connect_through` waits for
  the forward's own failure beside the driver (`Tunnel::failures`) and ends with it, so no plugin
  looks for the reason, and `OpenError::beyond_tunnel` gives the app the server that was not
  reached, who tried (`TunnelEnd`) and its answer. Kubernetes too (SDB-805, `kube.rs`). Tests:
  `tests/unreached.rs`, which asks every engine whose plugin is here, through an SSH server and a
  proxy of its own too, and two drivers of its own where no plugin is. `shown.rs` narrows every list of databases a session gives to the
  connection's `databases` and its own database (and MySQL's and MariaDB's schemas, which are
  its databases), in `health.rs`'s `Tracked`: what is shown, never a permission
  (`tests/shown_databases.rs`). Behind a pooler in transaction mode the session is marked
  (`Session::is_transaction_pooled`) and `objects::set_active_schema` refuses with why; the
  PostgreSQL plugin then prepares nothing by name. `tests/pgbouncer.rs` runs PostgreSQL
  through `testing/docker`'s PgBouncer (`SPELAION_TEST_PGBOUNCER=127.0.0.1:16432`), a
  connection without the setting included, which must lose a statement there.
  `session_source.rs` (SDB-426) decides whether a session made from another one (a tab
  opened from the explorer, a details or diagram tab, the process monitor; the app's
  `connect_from_session`) may reuse that session's resolved connection: only while the
  `ConnectionDefinition` it was opened from (`spelaion-config`'s `definition.rs`, no secrets)
  is still the configuration's. After a saved edit the saved file is resolved again, and the
  typed password goes with it only to the same login on the same route (`carried_password`), on
  Kubernetes read from the same `kubeconfig` (SDB-860; `same_login` alone leaves that out, since
  ADR-074 point 3 asks it whether a database may be another connection's). A weaker TLS mode on
  the same server does not ask again;
  otherwise the tab connects as a new one does. Nothing is run again (`tests/session_source.rs`).
