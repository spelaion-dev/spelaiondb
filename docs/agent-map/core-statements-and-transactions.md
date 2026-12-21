# Core: statement barriers, transactions and result pages

- `classify.rs` and `readonly.rs` are the read-only mode barriers (ADR-008): any change
  there needs tests that try to get around them. A client command line (ADR-078, SDB-466) is
  refused wherever nothing resolves it: `classify.rs`'s `reject_client_command` (agents' reads,
  the read-only connection barrier, session setup's check) and `write.rs`'s `check_write` refuse
  a statement the engine's scanner reads as one, whatever the SQL parser would make of it, and
  the session refuses it (the dialect's `refuse_statement`) before every send path: a plan's
  EXPLAIN, COPY and a request included (`session.rs`). Only the editor's run will resolve
  commands (SDB-467). `tests/properties.rs` (SDB-156) generates
  them: a write or a refused function hidden in every place it can go is never a read, and a
  destructive statement never passes the guard unasked; it also checks the `:name` scanner
  (`params.rs`: only placeholders in code are found and bound, a value stays in its literal),
  that pasted text, any import file and any `.sql` file read without a panic, and that SQLite
  itself agrees with its splitter on where each statement ends. It also checks that the guard
  reads a statement's first word as the splitter does (ADR-065, SDB-452): a DROP, or an
  unreadable TRUNCATE, DELETE or UPDATE, first to the splitter is asked about, and a DROP asked
  about is first. What it has found and a card will fix is in `GUARD_KNOWN`, each entry let
  through only in its own shape; the fix takes its entry out. `guard.rs` lists the statements the app
  must confirm before running (DELETE/UPDATE without WHERE, DROP, TRUNCATE, and what the
  connection's type asks for: data changes on Production, every run where it confirms
  execution, ADR-029); `check_script` refuses unconfirmed risky scripts, so the UI never
  decides it. Its comments are the dialect's (`Lexical`, SDB-517/518): the first word is read
  after the comments the dialect's `code_ranges` leaves out, and the SQL parser reads the
  statement with them blanked, so neither a `#` the engine does not have nor a block comment
  nested on one side only hides a statement or invents one; never a comment list of its own. A
  read-only connection runs only reads, session settings and transaction control
  (ADR-053, `classify_read_only_connection`): `check_run` refuses anything else before the guard
  asks and whatever was confirmed, the session refuses it again (`Session::with_read_only`, set
  by `open_connection`), and `session_setup.rs` first sets PostgreSQL's, MySQL's and MariaDB's
  own read-only mode; `tests/read_only_connection.rs` tries to get around it on every engine.
  `session_read_only.rs` (SDB-395) puts one editor session behind the same barrier on request,
  only ever stricter (`tests/session_read_only.rs`). A statement the guard should not ask about
  on Production is one `classify_read_only` reads: a SHOW that only reads goes into
  `read_statement`'s list (SDB-561 added `SHOW [FULL] PROCESSLIST`; sqlparser reads most other
  MySQL `SHOW`s as `ShowVariable`). The MySQL/MariaDB `SHOW CREATE` forms sqlparser 0.63 does
  not parse (`DATABASE`/`SCHEMA`, `SEQUENCE`, `PACKAGE [BODY]`) are read from the tokens by
  `mysql_show_create`, exactly and with no comment; `SHOW CREATE USER` stays a question, since
  it prints a password hash. A SQL Server statement that only shows the server (ADR-112,
  SDB-566: a few `sp_` procedures, reporting `DBCC`s, display `SET`s) is not a read: the guard
  and smart commit skip it through `guard::only_shows_the_server` (`tsql_inspection.rs`, read
  token by token after `Lexical` blanks comments), never `classify_read_only`, so agents and
  read-only connections still refuse it. A new entry there comes with its refused shapes in
  `tsql_inspection.rs`'s tests and guard.rs's
  `looking_at_a_sql_server_asks_nothing_where_data_changes_are_confirmed`; name resolution is
  checked live in `tests/tsql_batches.rs`. `tls_warning.rs` decides the warning about a
  TLS mode that does not check the server on a host that is not this machine, for the form, the
  connection test and the explorer (`tests/tls_warning.rs`).
  A MySQL/MariaDB statement with executable comments (`/*!50001 … */`, `/*M! … */`) is
  checked by the guard with their bodies both run and skipped, as the server's version decides.
  A MySQL/MariaDB session whose `sql_mode` reads quotes otherwise (`NO_BACKSLASH_ESCAPES`,
  `ANSI_QUOTES`) has each statement also read as that mode reads it (`sql_mode::as_default_mode`,
  from `Dialect::sql_mode`): the guard asks if any reading is risky and a read-only connection
  refuses unless every reading passes; the default reading is always one of them.
  A SQL Server batch the parser cannot read (T-SQL needs no `;`) is read token by token: a
  `DROP`, `TRUNCATE`, `DELETE` or `UPDATE` word in it asks. The guard's first word is the
  dialect's scanner's where the dialect has one (`Dialect::first_word`, SDB-455: SQL Server);
  otherwise `Lexical` reads it through the dialect's `code_ranges`. `health.rs` keeps idle sessions alive, marks a session lost (ADR-028) and
  closes the ones a connection type says are idle too long, never with a transaction open
  (ADR-029): every use goes through its `Tracked` connection, and
  nothing is ever reconnected or re-run there. `transaction.rs` (ADR-031) is an editor tab's
  transaction: the state always comes from the driver (`Connection::transaction_state`, read
  after every statement), manual commit opens one with the engine's `BEGIN`, smart commit is a
  connection type safeguard, and `Session::close_needs_confirmation` is the check before
  closing a tab, disconnecting or quitting. The state is one enum, `TransactionLifecycle`
  (`transaction/lifecycle.rs`, SDB-372, ADR-060): not followed, or followed with a
  `CommitMode` (auto, manual, switched by smart commit) and a `TransactionPhase` (idle, open or
  failed, with its statement count and its `IdleRollback`); it changes only through its own
  methods. `idle_transaction.rs` (ADR-081) is the connection type's
  `close_idle_transaction_after`: `Session::roll_back_idle_transactions` counts from the last
  use (`Tracked::idle_since`; keep-alives and state reads are not uses), never while a run is
  going, paused or cancelling or anything holds the connection, marks the phase warned before
  the end, then holds the session as Commit does (`control`, `Tracked::try_hold`), asks the
  driver and runs the engine's `ROLLBACK`; a rollback that cannot run marks the session lost.
  Its test is `tests/transactions.rs`'s idle rollback on every engine.
  `TransactionStatus` is a read-only view made from it, and `closing_asks` is the one rule for
  "must closing ask" (`closing_asks_from_last_state` for the quit question, which leaves out a
  lost session). The page gets `TransactionStatusItem` (the state and the core's answers) and
  derives nothing; core-written statements use `run_generated`, never
  the manual-commit `BEGIN`; `tests/transactions.rs` runs it on every engine. `sort.rs` orders stored results
  (`results.rs` combines the sort, the text filter and the column filters of `filter.rs` into
  one view; `find.rs` is the grid's Ctrl+F over that view, matches served in windows;
  `selection_stats.rs` is the calc panel's numbers over a block of that view, from its bounds
  only, stopped by a newer one or a cancel; `group.rs` is the grouping panel the same way:
  the rows of that view counted by some columns (NULL a group of its own, a masked column by its
  mask, a bounded answer), and "filter to a group" written as column filters of `filter.rs`
  from one row of the group; `chart.rs` prepares a chart's points from that view,
  ADR-040: at most `MAX_CHART_POINTS`, rows combined by X, and it writes the saved PNG or SVG;
  `er/` is the ER diagram, ADR-046: the model read from the explorer's catalog, its layered layout
  computed once per model and display options, and its Mermaid and DBML text, which must parse
  with their own tools: `tests/er_diagram.rs` writes `apps/desktop/scripts/fixtures/er` and
  `scripts/er-text.test.mjs` parses them; `SPELAION_UPDATE_ER_FIXTURES=1` writes them again;
  `er/saved.rs` is a saved diagram, ADR-084: an arrangement (scope, display options, table
  positions, notes, groups) kept in the store as a versioned JSON document of its own types,
  checked when saved and every time it is read back, never applied in part; `layout::arrange`
  places it: placed tables where they were, new ones laid out among themselves below them,
  gone ones where they were, notes wrapped and groups framed by the core so the image exports
  match; `tests/er_diagram.rs` saves one on every engine and opens it again after reopening the
  store)
  and `cursor.rs` finds the statement under the editor's cursor, says what Run will send
  (`run_target`, the Run button's label) and writes the text of the statements picked from a
  selection or from the cursor to the end (`pick_statements`, `from_cursor`): the rest written
  over with spaces, and returned only if the engine's splitter reads in it exactly those
  statements (`tests/run_from_cursor.rs`, on every dialect); its `outline` (one entry per
  statement, bounded) and `neighbour_statement` are the editor's outline panel and its next /
  previous statement, from the same splitter. `progress.rs` thins a run's row
  counts to a few a second for the app (a big result streams hundreds of batches a second;
  every other event and the final count go through as they come). `table_data.rs` writes and checks
  the paged SELECT of the table data tab (the filter typed by the user cannot change it, and the
  primary key orders it after the user's order, ADR-054), writes the `ORDER BY` of its header
  sort from the table's own columns (`table_order_by`: the UI names columns, never writes SQL),
  and writes "filter by this value"
  conditions into its WHERE from the typed cell. `query_page.rs` pages an editor query only when
  each page can be fetched exactly (ADR-054): one table, its primary key in the result, keyset
  pages after the last row shown, never OFFSET; anything else runs once as written. The grid's
  sort of a paged query (a list of `SortKey`s, as the stored result's) is read again from the
  server the same way: its columns order the pages first and may hold NULLs, which the core
  writes last in both directions on every engine, in the `ORDER BY` and in the comparison that
  fetches the next page alike.
  `tests/query_pages.rs` writes between pages on every engine.
