# Engines: PostgreSQL, MySQL, SQLite and SQL Server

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
  as `'…'`, by the mode the session said, `export::copied_literal`, and what runs on GreptimeDB,
  which has no mode, `export::session_literal`). `DATE`, `DATETIME` and `TIMESTAMP`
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
