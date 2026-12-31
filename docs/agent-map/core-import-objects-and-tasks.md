# Core: import, object actions, backup and tasks

- `import/` loads a file or pasted text into a table (ADR-038): `source.rs` reads CSV, TSV, JSON
  arrays and Markdown tables as untrusted input (bounded records, columns and whole reads), and
  `xlsx.rs` a sheet of an XLSX file (SDB-390): every part's declared size, compression and
  ratio checked before it is unpacked, never more unpacked than declared and its CRC checked,
  no DOCTYPE, bounded nesting, tags, sheets, styles, shared strings, rows and columns, formulas
  never evaluated (their saved value, else their text); any change there needs tests that try to
  get around it (its own unit tests craft the workbooks; `tests/xlsx.rs` goes through Excel and
  back on every engine),
  `detect.rs` detects types and converts the few values servers disagree on, and `mod.rs` writes
  the DDL, checks read-only and the guard, and loads the rows in transactions through
  `Connection::insert_rows`, which takes them as columns of text (`TextRows`: Arrow, read as
  `&str`, never one `String` per cell, so they reach a plugin as they are; a copy's binary
  column into a connection with `insert_bytes` is a column of bytes, sent as hex by
  `table_copy` and decoded by the load, SDB-464) and binds every value (`COPY` on PostgreSQL, prepared inserts on
  MySQL, a TDS bulk load on SQL Server, the appender on DuckDB, TabSeparated data in the
  request's body on ClickHouse): never SQL text. ClickHouse has no transactions: `staged.rs`
  (ADR-066) loads into a table of our own (`__spelaion_import_` + a random UUID, created
  without `IF NOT EXISTS`) and puts it in place with one `RENAME TABLE` or `EXCHANGE TABLES`
  (the plan's `finish`), drops it on any failure or cancel, refuses appends and databases that
  are not `Atomic`, and lists the ones left behind (`leftovers`) without dropping them.
  `tests/import.rs` loads a million rows on every engine; any change there needs tests that try
  to get around it.
  `objects/` writes the explorer's object actions (ADR-026: qualified names, rename, drop,
  create, new index…) and the structure forms (ADR-047): `alter.rs` turns a form's columns into
  one script from the catalog read again each time, applied only as it was shown; `rebuild.rs`
  is SQLite's table rebuild; `create.rs` is the create table form; `source.rs` writes a view's or routine's
  definition as the statement that replaces it; `ddl.rs` edits the `CREATE TABLE` text SQLite and MySQL keep.
  `tests/object_actions.rs` runs each engine's statements on that engine.
  `objects/maintenance.rs` (SDB-392) writes the explorer's maintenance actions (VACUUM, ANALYZE,
  refresh, TRUNCATE options, triggers, CHECK / REPAIR / OPTIMIZE, rebuilds, integrity checks),
  each run as shown in a tab of its own; `tests/object_actions.rs` runs each and refuses each on a
  read-only connection.
  `objects/duplicate.rs` (SDB-394) writes the copy of a table in each engine's own form and says
  what it keeps; `tests/object_actions.rs` checks what it keeps on every engine.
  `objects/new_schema.rs` (ADR-117, SDB-698) is the new database form (MySQL, MariaDB: character
  set and collation) and new schema form (PostgreSQL: owner): `new_schema_form` says which an
  engine has (the others keep ADR-026's template), `new_schema_choices` reads the server's lists
  (MariaDB's `COLLATION_CHARACTER_SET_APPLICABILITY` and `@@character_set_collations` first), and
  `new_schema_plan` refuses any choice those lists lack before writing the statement. The
  statement runs only as shown (`apply_new_schema`), never read-only, confirmed where the
  safeguards ask, and goes into the history through `observe_run` around a generated run (no
  managed `BEGIN`). `tests/object_actions.rs` runs it on MySQL, MariaDB and PostgreSQL.
  `objects/users.rs` (ADR-048) creates roles, users and logins, changes their password, locks
  and drops them: the script shown and compared has `'***'` for the password, the real one is
  written only into the statement that runs (never recorded) and scrubbed from its errors; any
  change there needs tests that try to leak the password (`tests/users.rs`).
  `objects/privileges.rs` grants and revokes privileges globally, on a database, a schema, an
  object or a role's membership (only the privilege names the core lists for that scope, never
  typed SQL), and reads what an account has (PostgreSQL's ACLs, MySQL's `SHOW GRANTS`, SQL
  Server's permissions); `tests/privileges.rs` tries each grant by logging in as the account.
  `backup/` (ADR-049) runs the vendors' own tools against a connection's route
  (`open::open_route`: the shared tunnel's or Kubernetes forward's local end, no session):
  `tools.rs` finds `pg_dump`, `pg_restore`, `psql`, `mysqldump` and `mysql` (a chosen folder,
  else `PATH` and the installers' places) and reads their version, `args.rs` writes each tool's
  argument list (never the password: it goes in `PGPASSWORD` / `MYSQL_PWD`), `process.rs` starts
  the tool without a shell, writes its output to `<name>.part` (renamed when it succeeds), feeds
  a restore's file to it and passes every log line through the connection test's `Redactor`.
  A tool runs in a `ProcessTree`, so a cancel also stops what it started; the app's exit calls
  `stop_running_tools`, since on Unix nothing else would (SDB-830, `tests/backup_tools.rs`).
  No tool may ask for a password, since nobody could answer. PostgreSQL's get `--no-password` right
  behind each typed argument that makes them (`-W`, `args::never_asking`): the last one wins, so the
  backup is made with the connection's password (SDB-863). MySQL's have no such option:
  `args::refuse_password_prompt` refuses a bare `-p` before the tool starts (SDB-841).
  `spelaiondb task run` ends the same way when it is told to (`stop_when_told` in the CLI's
  `task.rs`, `tests/task.rs`): nothing on that path may wait for the server, a secret's command or
  whoever reads its output, so it writes with `say`, never `eprintln!`, which panics on a closed
  pipe. How a run ended is in the history within ten seconds, what `docker stop` gives.
  A restore is refused on a read-only connection and unless confirmed. `embedded.rs` is SQLite's
  `VACUUM INTO` and DuckDB's `EXPORT` / `IMPORT DATABASE` in a session of their own, and
  `run_file.rs` runs an `.sql` file there (ADR-036's decoding, the engine's splitter, statements
  done of the total, cancel; refused read-only or unconfirmed), tested in `tests/backup_files.rs`.
  `tests/backup.rs` dumps
  and restores PostgreSQL, MySQL and MariaDB through the two hops of `testing/docker` with the
  tools of the official images (`docker run`), or those in `SPELAION_TEST_DB_TOOLS`; any change
  there needs tests that try to leak the password.
  `task/` (ADR-089, SDB-33) saves an export, import, dump, restore, embedded copy, DuckDB import
  or `.sql` file run as a named task and runs it again. `document.rs` is the versioned JSON
  document, written from the core's own request types (their serde derives are its format:
  `task/tests.rs` pins version 1, so a change to `ExportFormat`, `CsvOptions`, `ParseOptions`,
  `DumpOptions` and the like that breaks it needs a new version and a reader for the old one),
  checked when saved and every time it is read back (a document that fails is unreadable and
  runs nothing), and `check_secrets` refuses any text holding one of the connection's resolved
  secrets or a secret-named `key=value` in a tool's arguments (`secrets_of`, the `Redactor`).
  A task's tools are `Detect` or a folder, never a program. `run.rs`: `resolve_connection` is
  the one way the app and the CLI resolve a task's connection (a repository one from its folder
  alone with the personal layer; a personal one with the folders the task recorded, through
  `Resolver::with_open_folders`); a document names its connection by its id, so a move of the
  connection rewrites it (`follow_moved_connections`, SDB-718); `run_task` records the run, asks for a prompt password before
  anything opens, prepares the run with the functions the dialogs call (`rerun_check` and
  `script_risks`, `plan_import`, `preview_dump`, `preview_restore`, `plan_sql_file`), stops for a
  yes exactly where the run by hand asks (`Questions::Ask` answers the question and records
  nothing; `Questions::Refuse`, the CLI, records it refused or failed), runs it in a session of
  its own through the same job functions and records the ending with the log, every line
  through the run's `Redactor`. An export never writes over a file (`free_path`). The tests
  with databases are `apps/cli/tests/task.rs` (the app's run and the real binary).
  `run_task_until` is for a program that must end soon after it is told to (`spelaiondb task run`,
  SDB-830): a run its cancel did not stop is dropped and recorded as cancelled. The command then
  stops its tools, plugins and tunnels itself and exits without returning, which would wait for what
  a stuck server holds (`apps/cli/tests/task.rs`, with a server that lets in and never answers).
  `conn_test.rs` is the connection test (ADR-032): one step at a time (resolve, proxy, each
  hop through `Tunnel::connect_observed`, Kubernetes, reaching the target with
  `Tunnel::probe`, login and session setup with the same safeguards as opening a session), its own
  tunnel, Stop that closes what it opened (its tunnel is not in the `TunnelPool`, so the app's exit
  ends the test itself, with `JobRegistry::end_all`, SDB-834), failures classified
  there and a `Redactor` every label, message and the diagnostics text pass through: any change
  there needs tests that try to leak a secret (`tests/conn_test.rs`). A hop's step carries
  what its key exchange agreed (`TestStep::agreed`, SDB-564), from `TunnelEvent::Agreed`, set
  as soon as the exchange ends so a hop that then fails to authenticate still shows it; the
  names pass through the `Redactor` too, and the diagnostics add an `Agreed:` line under the
  hop. The dialog's `ConnectionTestLog` shows them, never derived in the page. A connection's
  `connect_timeout` is the database's (`ConnectParams::connect_timeout`, held whole by
  `open.rs`); a tunnel file's is per SSH hop.
