# Core: edits, plans, masking and cell values

- `pending.rs` keeps a table data page's pending edits (ADR-044): cells typed or changed in
  bulk, rows to delete and rows to insert, in the core with the stored result they refer to,
  each change a step undo and redo restore exactly; the stored result refuses to sort or filter
  while edits are pending, so a position keeps naming the same row (`tests/bulk_edits.rs`).
  `generate.rs` writes the explorer's "Generate SQL" for a table (SELECT by key or keys,
  INSERT, upsert or MERGE where the engine has one, UPDATE, DELETE) with the engine's quoting
  and `:named` placeholders; UPDATE and DELETE always carry a WHERE on what identifies a row
  (the primary key, else a unique constraint, else every column) (`tests/generated_sql.rs`).
  `plan/` is Visual EXPLAIN: each engine's reader (`postgres.rs`, `mysql.rs`, `sqlserver.rs`,
  `sqlite.rs`, `duckdb.rs`, `clickhouse.rs`) turns its plan into one tree, analysed the same
  way (ClickHouse's `EXPLAIN json = 1, indexes = 1, description = 1` is estimated only: no
  costs or rows, its indexes' granules tell a full read; `classify.rs` reads its option list
  so read-only connections and agents can explain); the plan's
  run (`run.rs`) is serialized and cancellable; `ANALYZE`, which runs the statement, needs a
  confirmation of its own and is off on a read-only connection; explicit runs are recorded in
  history; raw plan rows stay in the core, the page receives a bounded projection
  (`tests/plans*.rs`). `assistant.rs` builds "Copy for an assistant": a run plan keeps its
  statement (`with_statement`, never a saved one); literals are replaced fail-closed, with the
  dialect's own scanner for the statement and a strict reader for engine texts, which leaves
  out what it cannot tell apart; the text is bounded at whole steps. A new engine reader, or a
  new engine text on a node, needs a case in `assistant_tests.rs` with its literals
  (docs/execution-plans.md).
  `edit.rs` writes and applies the edits of a table data tab (ADR-014: primary key from the
  database, one transaction, one row per statement). Each stored result remembers the session
  that read it and that session's database (`ResultSource`; a statement that changed database
  leaves none), and edit statements are written only through an `EditTarget` from
  `Session::edit_target`, which refuses rows read through another session (another connection,
  a reconnected tab) or in another database; `tests/edit_source.rs` tries it on every engine.
  `editable_query_source` accepts columns and a wildcard qualified by the one table in FROM
  (its alias, else the end of its name as written; ADR-107, SDB-630) and refuses any other
  qualifier and an alias that renames columns: its unit tests list both sides.
  An editable query result also keeps the table it was matched to (`ResultTable`, SDB-433,
  ADR-061): the desktop's edit commands get their target and table only from
  `result_edit_table`, which refuses another table's name and an identity (`table_identity`)
  that changed since the result was found editable. A table data page is bound the same way
  when it runs the SELECT the core wrote for it (`table_pages.rs`, SDB-440): the session
  records each page statement it writes. `result_edit_table` refuses any result left unbound.
  Edits to a result must never trust a table name that the page passes.
  `masking.rs` is column masking (ADR-051): the session compiles the connection's rules
  (`spelaion-config::masking` combines its `[masking]`, the user's `user.toml` and its type's
  `mask_columns`; required patterns only add up) and `ResultStore` masks every batch as it
  arrives, keeping the originals aside for `StoredResult::reveal` only. Paths that skip the
  store (streaming exports, column statistics, the data search, `run_read_only`) apply
  `Session::masking` themselves; core reads it parses go through `run_parsed`. Like
  `classify.rs`, any change there needs tests that try to get around it (`tests/masking.rs`).
  Rules also match each column's origin (`ColumnMeta::origin`, ADR-052): PostgreSQL resolves
  it in the catalog when `ExecOptions::origins` asks, MySQL/MariaDB and SQLite report it
  directly; SQL Server, DuckDB and remote SQLite do not (a known limit).
  `value_view.rs` is the cell viewer's value, read from the stored result when the viewer opens
  (past `VIEW_LIMIT` only with "load anyway"): images recognised by their bytes (PNG, JPEG, GIF,
  WebP only, handed over as a `data:` URL; never SVG or HTML), XML pretty-printed as text, a value
  saved to a file byte for byte, and a file loaded into a cell as one `edit.rs` UPDATE by primary
  key; `tests/value_files.rs` runs it on every engine.
  `value_pick.rs` is the cell panel's value pickers (SDB-58): a date and time written with the
  column's precision as the grid shows it (UTC `+00` for a time zone, except SQL Server's
  `datetimeoffset`, written with its offset and up to seven digits like its `datetime2` and
  `time`; its `datetime` and `smalldatetime` rounded as the server does), the allowed values of an enum, a `SET` or a
  `CHECK (… IN (…))` read from the catalog (SQLite's from its `CREATE TABLE` text) only when
  exactly one list can be read reliably, and a foreign key's search: a checked page of the
  referenced table (never all of it), its filter written like "filter by this value". A pick is
  only a cell edit's text, applied by `edit.rs`; `tests/value_pickers.rs` reads every pick back
  on every engine, and searches a million-row table.
  `copy_in.rs` (SDB-162) sends the data after a script's `COPY … FROM STDIN`
  (`Dialect::copy_data`) as a plain `pg_dump` file has it: the session gives only the statement
  to the guard, the read-only checks and the history, and loads the rows through
  `Connection::insert_rows` a chunk at a time (COPY's default text format only, its column list
  required), in a transaction of its own unless the user's is open, so a cancel half-way leaves
  nothing. `cursor.rs` keeps a `COPY`'s data with it when a selection runs. `tests/copy_from_stdin.rs`
  restores a `pg_dump` of every common type and dumps it again identically, streams a million rows
  and cancels half-way. psql's `\copy` line is a meta-command, not a `COPY`: it has no data
  (`copy_stdio` is `None` for it), so the session refuses it before anything is sent (SDB-437).
  `copy_stdio` reads the words of PostgreSQL's one scanner (ADR-065, SDB-453), the splitter's
  own: if they disagreed on a statement's first word, text after its `;` could be taken both as
  COPY data and as SQL (SDB-439). A statement whose first code is not a word (punctuation, a
  string or a quoted name before the `copy`: `/\ncopy t from stdin;`) has no first word and no
  COPY data, since the server refuses it; its data lines are still held apart
  (`postgres::held_copy_data`), never SQL, and `refuse_statement` refuses the statement
  (SDB-513).
