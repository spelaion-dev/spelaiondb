# Core: scripts, result tabs and data navigation

- `load_rows.rs` is "Load every row" and a page or row past the ones loaded (SDB-386): keyset
  pages of a paged query in order, cancellable with whole pages kept, after an estimate of the
  rows and memory; a table data tab's page N is its numbered page and its last page is counted
  (`table_data.rs`). `transpose.rs` makes the transposed view, rows shown as columns, a result
  of its own. `tests/result_jumps.rs` runs both paths on every engine.
  `variables.rs` (SDB-383) writes the editor's `${name}` variables into a script before
  anything else reads it, so the guard, the read-only checks and masking see the text that
  runs: values are written in as they are, only in code (`Dialect::code_ranges`), one
  statement at a time after splitting, and a value that ends its statement, starts another or
  opens a string or a comment it does not close is refused. A name is only looked up in the
  values given (the tab's, over its connection's in `spelaion-store`'s `connection_variables`):
  never the environment, and `${env:…}` is not a name. Agents have no variables. Like
  `classify.rs`, any change there needs tests that try to get around it (`tests/variables.rs`,
  on every dialect). `resolve.rs`'s `resolve_script` (ADR-078, SDB-467 and SDB-468) is the
  editor's run's reading: it walks the split script, `@set`/`@unset` change a copy of the values
  from their line on (the values given are never changed), each `@echo` is kept with the
  statement it comes before, and the command lines leave the text; every other statement is
  substituted with the values in force there, by the same checks. `@include` (only with a
  `ScriptTree`, the tab's file's; `None` is a console and refuses it) puts each statement of the
  included file in place on its own, closed by the first of `CLOSINGS` that splits back to just
  that statement, so nothing the file leaves open reaches past it; the whole text is then split
  again and must give exactly the statements written, or nothing runs. It also returns each
  statement's origin (file and line, for the guard's question and errors) and the files read
  with their hashes, which `check_included_files` compares just before the run starts.
  `include.rs` (in `.github/CODEOWNERS`) is the only place that decides which file an
  `@include` may read: refused as written first (absolute, `\`, `~`, `:`, `${`, device names,
  a part ending in a dot or a space), then canonical and inside the tree, still `.sql`, a file;
  read with `read_sql_file`'s rules, within `MAX_INCLUDE_DEPTH`, `MAX_INCLUDED_FILES` and
  `MAX_INCLUDED_BYTES`. A change there needs a test in `tests/include.rs` that tries to get
  around it, on Windows and on Unix. `missing_variables` is what the page asks for (not a name
  an earlier `@set` gives or an `@unset` removed, included files read too). `script.rs`'s
  `with_echoes` yields each echo and included file's name just before the statement after it
  starts (the trailing ones only when the run went through every statement). A `@set` whose
  value holds a `;` in code, as the dialect's `code_ranges` read the value alone (never an
  ad-hoc scan), adds `EchoLine::SetHoldsSemicolon` in the same place (SDB-668): since ADR-110
  the rest of its line is the value, so SQL after that `;` never runs, and the run says so.
  Any other `@` line stays in the text, for the session to refuse.
  `result_tabs.rs` (SDB-378) is each editor tab's result tabs over the `ResultStore`: which
  results a run replaces is decided there, never in the UI. A run frees the results that are
  not pinned, a run into a new tab frees none, a re-run of one result takes its place when
  its new rows start, and past the user's limit the oldest unpinned result of an earlier run
  is closed; a result with unsaved edits is never freed by a run. A pin is only an entry no
  run frees: closing the tab frees it. A tab's name is the user's, else its statement's first
  `--` comment line as the engine's dialect reads comments (`statement_title`). The app's run
  commands place every result through `begin_run` and `RunResults::observe`
  (`tests/kept_results.rs` runs it against a real session).
  `references.rs` follows foreign keys both ways from a row of a table data tab: the keys are
  read from the catalog again each time (the UI only names one), the values come from the
  stored result and the filter is `table_data::key_filter`'s; `tests/references.rs` follows
  composite, multi-level and self-referencing keys on every engine. A query's result follows
  keys too (SDB-93) once `query_key_table` matched it to one table (editing's rule,
  `edit::query_table`, without the read-only gate: following only reads); the result keeps
  that table, and `check_key_table`, called by the app's `follow_key` and `row_references`
  before anything else, refuses another table's keys or a table replaced since (its identity,
  SDB-433); a table data page is bound to its table too (SDB-440). A result with no table bound
  (a view's page) is read as a page of the table named, as before.
  `editability.rs` (ADR-099, point 8) tells the page whether a result's rows can be edited and,
  if not, why (`ReadOnlyReason`: the session's own reasons first, `Session::read_only_reason`,
  then the query rule's, mapped from `UpdateCopyError` with an exhaustive match). The app's
  `query_key_table` returns it with the matched table from one catalog read, and
  `table_editability` answers for a table data tab; the page draws the row edit bar only on
  `Editable`. The page asks for every ended query result, also one whose statement it cannot
  name alone (its run produced several results, or it kept no text): it sends no statement,
  and the core answers with the session's reason first, then the engine's or "not one table"
  (SDB-600); the page never words a reason itself. It decides nothing the edit itself does
  not check again. A new reason is a new
  variant in both the core's enum and the app's `ReadOnlyReasonItem`, with its words in the
  grid; tests: `tests/references.rs`, `tests/edit_source.rs`, `tests/read_only_connection.rs`
  and `tests/session_read_only.rs`.
  `data_search.rs` (ADR-043) searches a value in the tables the user chose: one `SELECT` per
  table written from the catalog and the columns' types, the value always bound as a parameter
  (`Connection::execute_bound`), each a read in the engine's read-only transaction in a session
  of its own, bounded (rows per table, total hits) and cancellable; `tests/data_search.rs` runs
  it on every engine, 50 tables cancelled mid-way included. ClickHouse (SDB-324) has its own
  forms (`toString`, `positionUTF8`, `substringUTF8`, a float or decimal cast by the column's
  type, since it compares no float with a decimal); it has no unique key nor transactions, so
  its hits are filtered by their values and its reads need none. Where any other server does
  not enforce the read-only transaction the search is refused, except where ADR-091 checked
  that its own statements cannot write (GreptimeDB: base tables only, a fixed list of
  functions; a change to the template keeps to that list):
  `ServerFamily::searches_without_read_only_transaction`, asked by `data_search` and by
  `open_data_search_connection`, which opens the search's session where `open_connection` refuses
  one that only reads; every other read stays refused on it. `data_search/greptime.rs` holds that
  server's SQL apart: right before each table it reads `information_schema.tables` and leaves
  out, as `TableStatus::NotSearched` with the reason, anything but a `BASE TABLE` of engine
  `mito` or `metric`; columns are searched by the type the catalog declares (the protocol calls a
  `varbinary` a string and a boolean a number, and either would fail the whole statement), so
  binary and JSON columns never are; and every column comes back as text, a timestamp key as
  UTC with its `Z`, so a hit's filter finds its row in any session time zone, and a `float` as
  the number its 32 bits hold. A number is cast to its column's own type (`number_type`), and
  a decimal column that cannot hold it is not searched: GreptimeDB fails the whole table's
  statement when the digits of two decimals do not fit in one. On every engine a hit's filter
  asks for a NULL in the row's key with `IS NULL` (`row_filter`; a foreign key's
  `table_data::key_filter` refuses one). A change there
  needs its tests that try to get around it (`tests/mysql_family.rs`,
  `the_statements_call_only_the_listed_functions`). Metadata search is the app's
  (`dbSearch.ts` over `catalog.ts`, which keeps each schema's columns once read).
  `schema_compare/` (ADR-070) compares two schemas of the same engine: `compare_support` says
  which sessions can (PostgreSQL, MySQL, MariaDB, SQL Server, SQLite and DuckDB proper; every
  other engine and fork with the reason), `snapshot.rs` reads a side only through the catalog
  reads the explorer and the structure forms use (`read_current` for tables), and `diff.rs`
  decides every difference in one place with the forms' rules (`same_type`, `typed`), pairing
  parts by name and then by what they are (SQL Server names constraints itself), and comparing
  view and routine sources with their own name and their own schema's qualifiers left out
  (`ddl::rename_defined`, `ddl::requalified`). `script.rs` writes the script that makes the
  target like the source from both snapshots, through the existing writers only (ADR-047's
  `alteration_plan` against the target's catalog, SQLite's rebuild included, `create_table_plan`,
  ADR-026's drops and `new_table_element_sql`, "Edit source"'s `replace_form`, and the engine's
  kept `CREATE TABLE` text on SQLite, MySQL and DuckDB), in an order the statements need (drops,
  alterations, new tables, columns, constraints, foreign keys, views and routines last), with a
  header of what cannot be undone, what is left in place and what is not scripted; SQL Server
  gets one batch per piece. It never runs anything; `tests/schema_compare.rs` runs known
  differences, and both round trips (without drops, and with drops keeping the target's rows),
  on every engine it serves.
  `column_stats.rs` counts a table data tab column's statistics on the server: statements
  written from the catalog's names, the tab's filter checked like a page, each one a read in
  the engine's read-only transaction (the export barrier) in a session of its own, sampled past
  100,000 rows; `tests/column_stats.rs` runs it on every engine. `column_top_values` is the same
  count of the most frequent values alone, for the custom filter's value picker: a masked
  column is refused before anything is read (`tests/masking.rs`).
  `table_filters.rs` is what a table data tab remembers (the filters used on a table, and the
  default one its tab opens with): local data in the store, so every filter is checked like a
  page's before it is kept and again each time it is read, and a stored default that no longer
  passes is handed back as refused, never as a filter. Like `table_data.rs`, any change there
  needs tests that try to get around it.
  `other_database.rs` (ADR-074, SDB-493) is a PostgreSQL connection's other databases, every
  decision in the core. `connection_databases` answers what a connection opens: its own
  database first, then what the server lists (`list_databases` on its own session) narrowed
  exactly to the file's `databases` (or all of them with `all_databases`); a plugin or a
  server that cannot list them leaves `OwnOnly` with the reason. `open_other_database` opens
  a new session (never a switch) from the connection's resolved definition with only
  `params.database` changed and the default schema unset (it is the own database's), through
  `open_connection`, so the route (the same `TunnelPool` entry), the read-only mode, masking,
  the type and the setup statements are the connection's. It refuses, each with its own
  `OtherDatabaseError`: an engine or a server family that is not PostgreSQL itself (asked to
  the server, never the file), a pooler, a file that names no other database, a name it does
  not name (exactly: PostgreSQL's names are case-sensitive), a name the server does not list
  for the user (templates included), and a database another connection with the same login
  (`session_source::same_login`, or its file's host, port and user when it does not resolve)
  has as its own, naming that connection. Agents never come here: the MCP server opens the
  file's `database` only. `change_session_database` (SDB-505) is a tab's change of database:
  refused while its session runs a script (`OtherDatabaseError::Running`), then
  `open_other_database`, which also goes back to the connection's own database, as its saved
  file opens it, from a session on another: the typed password goes with it only to the same login
  (`session_source::carried_password`), else `OpenError::PasswordRequired` before anything is
  reached (SDB-853, `tests/session_source.rs`). When that file does not resolve (a repository's
  change not reviewed, a variable not defined) and it still names the database as its own, it is
  `OtherDatabaseError::Unusable` with the reason, never `NotNamed` (SDB-865). Everything there is
  resolved with `Configuration::resolver`, which reads every open folder (`Configuration::open`), so
  a personal connection keeps what another folder tightens (ADR-075, SDB-876); never make a
  `Resolver` of its own in this file. `file_opens_database` is whether a file still
  opens a database, for restored tabs (`open_tabs.rs`, `RestoreNote::DatabaseMissing`).
  `tests/postgres_other_databases.rs` opens one through the two-hop
  tunnel and tries each refusal; `spelaion-mcp`'s tests keep an agent on `all_databases` to
  its own database.
  SQL Server goes through the same file (ADR-094, SDB-554): every engine test there is
  `Engine::opens_other_databases`, names are compared with `same_name` (exact on PostgreSQL,
  without regard to case on SQL Server; the session logs into the server's spelling), and
  `refusal` takes a SQL Server whose family is unset (SQL Server itself, SDB-313) and refuses
  Babelfish (`OtherDatabaseError::OtherFamily` names the engine). A SQL Server session is
  opened with its database in the login, never moved with `USE`: `open.rs`'s
  `stays_in_its_database` asks the server after the setup on a connection with other
  databases and a setup, and fails it with `SetupError::MovedDatabase` (a `USE` inside
  `EXEC(...)` moves nothing). `opens_databases_as_sessions` tells the desktop which
  connections must not `select_database` (its command refuses with
  `OPENS_DATABASES_AS_SESSIONS`, and `connect_from_session` skips the database it was given).
  `follow_session_context` still follows a tab whose user typed a `USE` (ADR-094's note).
  Tests: `tests/sqlserver_other_databases.rs` (two databases it creates, the two-hop tunnel,
  each refusal, the read-only barrier there, the setup check) and `spelaion-mcp`'s
  `an_agent_on_a_sql_server_connection_with_all_databases_reaches_only_its_own_database`.
