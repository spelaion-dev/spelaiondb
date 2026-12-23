# Core: server observation, value display and export

- Server observation (the process monitor's other views): `observe.rs` runs each statement
  only after `classify_read_only` accepts it, as session metadata; `locks.rs` reads each
  engine's locks and waits and builds the blocking tree (ending a blocker always goes through
  `processes.rs`'s `control_process`), `server_settings.rs` the settings, variables and status,
  `table_stats.rs` a table's sizes and row estimate from the catalog; `tests/server_observation.rs`
  makes one session wait for another's row lock on every engine and checks the pair.
  What the monitor hands the page is bounded (SDB-652): each lock statement asks for one more
  than `LOCK_LIMIT`, waiting locks first (one `UPDATE` holds a lock per row), and says
  `truncated`; a statement over `PROCESS_SQL_LIMIT` is cut and its digest goes into the
  process's identity, so `control_process` still tells two apart (the page never opens a cut
  statement in a query); every read is cancelled after `MONITOR_TIMEOUT`.
  `dashboard.rs` (SDB-192) is the monitor's live dashboard: a sampler job the core owns
  (ADR-060), one `DashboardState` with its `DashboardPhase` (sampling, paused, failed, stopped)
  published on a watch and moved only by its task. It reads one statement per sample through
  `observe::read` (PostgreSQL's `pg_stat_activity`, `pg_stat_database` and WAL position, MySQL's
  and MariaDB's `SHOW GLOBAL STATUS`, SQL Server's `sys.dm_os_performance_counters`), turns
  counters into rates, keeps the last 360 samples in memory only, reads nothing while hidden
  (`set_visible`), holds its session weakly and stops when its handle is dropped. The desktop's
  `dashboard.rs` keeps one sampler per monitor session and only forwards its state;
  `tests/server_dashboard.rs` samples around known work on every engine.
  `geometry.rs` (ADR-045) reads geometry values into GeoJSON for the cell panel's map: PostGIS's
  EWKB (its hexadecimal text), MySQL's SRID + WKB, SpatiaLite's and GeoPackage's blobs,
  DuckDB's WKB and SQL Server's CLR serialization (MS-SSCLRT, SDB-213), as untrusted bytes
  (counts checked before allocating, bounded nesting, read to the last byte); `column_map` puts
  a column of the current view on one map, bounded. SQL Server's geometry and geography are
  serialized alike but geography stores latitude first: the plugin names a CLR column's type
  (`geometry`, `geography`), and that decides. An older plugin says `udt` for every CLR type:
  then a value at SRID 0 is geometry (geography always has an SRID), and one with an SRID is
  never guessed: it is not drawn, and `MapNote::SqlServerTypeUnknown` (the cell) and
  `ColumnMap::type_unknown` (the column) say why. A text cell whose whole value is well-known
  text (WKT, or EWKT with `SRID=…;`, as `ST_AsText` and `ST_AsEWKT` write it; SDB-214) is read
  too, in any column, with the same bounds (nesting, finite coordinates, one geometry and
  nothing after it).
  `tests/geometry.rs` converts each engine's points, lines and polygons (PostGIS in the test
  PostgreSQL's `spelaion_gis` database). The tile server is a personal preference
  (`spelaion-store`'s `map.rs`), off by default and checked before it is saved, its
  attribution's link too (`check_attribution_link`). `tiles.rs` fetches every tile (ADR-085):
  the page asks by view and `z/x/y`, the core builds the address from the stored server and
  refuses with tiles off; a disk cache next to `state.db` honours `Cache-Control`, `Expires` and
  `ETag` (7 days when unreadable) with conditional requests; two requests at a time, 300 per map
  view; only PNG, JPEG or WebP; `OPENSTREETMAP` is the one preset, chosen only by the user. The
  transport is `crates/spelaion-tile-http` (its User-Agent `TILE_USER_AGENT`, no referrer or
  cookies, `https://` or `http://` to this computer, redirects only to `https://`), tested
  against a local server in `tests/local_server.rs`: **no test ever asks an outside host**.
  `display.rs` (SDB-385) is how the grid shows values: `strftime` patterns for dates, times
  and timestamps, a number's marks, a display time zone (jiff; values without a zone are never
  converted) and how binary reads. Display only: `window_ipc` serves each cell as the database
  prints it and, next to it, as it is shown, and the grid draws the second; copies, exports,
  filters, value pickers, edits and Ctrl+F keep the database's text (`displayed_text` is the
  one copy of what is shown, asked for explicitly). A masked column is never formatted.
  `window_ipc` also carries a third set of columns, the hover text of a time value (SDB-632):
  `Display::tip` writes `how|date` (`utc` for a timestamp with a zone or an offset, `none` for
  one without a zone, `seconds` or `millis` for an `Int` in a column whose name says a time,
  between 1980 and 2100); always UTC, never the display zone, in the user's timestamp pattern;
  `RowCache.tip` reads it and the grid sets it as the `title` of `.grid-scroller` on mouse move
  (`results.timeTip.*`). The window is three equal parts: stored, shown, tips.
  `tests/value_display.rs` formats every engine's types and writes a filter from a formatted
  cell.
  `export.rs` formats copies and exports (HTML, IN lists, column names); `tests/grid_engines.rs`
  runs those conditions, lists and names on every engine. Its `sql_literal` writes every
  literal the core writes (bound `:name` values, edits, copies, filters): where a backslash
  escapes in a string (`spelaion_dialect::backslash_escapes`, checked against each splitter),
  `\` and `'` go escaped with one, so no value ends its literal early (SDB-435); MySQL's go
  as hex when they hold a backslash. What runs on a session (`:name` values, edits, filters,
  query pages) is written with `session_literal`: the same, except on a server without a
  `sql_mode` (GreptimeDB), which cannot read that hex and gets the escaped string (SDB-726).
  No caller escapes values itself.
  "Copy special…" (SDB-388) is `export.rs`'s `copy_special` (delimiter, quote, row delimiter,
  NULL text, header, row numbers; the choices are the copy defaults, `History::copy_defaults`,
  checked before they are saved), and copy as UPDATE is its `copy_updates`, through an
  `UpdateTable` only `edit.rs`'s `update_copy_table` makes, by the rule of edits (ADR-014:
  the table and its primary key from the catalog, rows read through this session, a query
  only as a plain SELECT of one table, an engine without transactions refused); a masked
  column in the key or the selection is refused, never written from the mask.
  `tests/copy_updates.rs` runs the copied UPDATEs on every engine and reads the rows back.
  `export.rs` also holds the CSV options and formula escaping of files;
  `export_defaults.rs` (SDB-66) is what the export dialog offers when it opens: the last
  export's format, CSV, file name, gzip, SQL and JSON choices, saved as personal settings
  (`spelaion-store`'s `export.rs`) only once `ExportDefaults::check` accepts them (what an
  export would accept) and read back part by part, a part this version cannot use at its
  default (formula escaping is on for a new user, and a damaged flag reads as on);
  `table_copy/` (SDB-35, ADR-069) copies tables between connections: `types.rs` maps a source
  column (logical and native type) to a portable kind and that kind to each target engine's type,
  naming every loss (`Loss`); `values.rs` writes each value as the canonical text the target
  reads; `run.rs` plans and runs a copy: the source read through `export_stream`'s
  `read_only_transaction` (its own cancel, passed on from the job's), the rows loaded by the
  import's `resolve_columns` and `run_resolved` (so its guard, transactions, #473's cancel rule
  and ClickHouse's staging hold), binary and masked columns refused until left out. The read and
  the load run at once, so a copy within one embedded file is refused up front
  (`CopyError::SameFile`, by `Session::database_file`, which `open_connection` names). Any change
  needs its unit tests (`types_tests.rs`), the every-pair copy test (`tests/copy_engines.rs`,
  49 pairs of seven engines, data compared) and `tests/copy_same_file.rs`.
  `export_stream.rs` streams a query, a table data tab or explorer tables to a file
  (ADR-034): only a single read is ever run again, in its own session and inside the engine's
  read-only transaction, one batch held at a time; like `readonly.rs`, any change there needs
  tests that try to get around it (`tests/export_stream.rs`).
  Its formats (SDB-391): the text ones are `RowWriter`'s (with `SqlOptions`: rows per INSERT,
  the schema, keyword and name case, and an upsert in each engine's form by the primary key
  the core reads from the catalog, only for a table's export; `JsonOptions`: ISO dates, JSON
  columns as JSON; NDJSON), and Parquet and Arrow IPC are `export_binary.rs`'s, written a
  batch at a time (a Parquet row group per batch), typed from each column's logical and native
  type (a decimal with a declared precision is a `Decimal128`, otherwise exact text). gzip
  wraps the `.part` file (Parquet compresses its column chunks instead), and
  `FileNamePattern` names the files (`{table}`, `{schema}`, `{database}`, `{date}`, `{time}`,
  `{timestamp}`), made safe by `file_name`. `tests/export_formats.rs` reads every format back
  on every engine, runs an upsert twice and checks masked columns.
  XLSX (SDB-390) is `export_xlsx.rs`'s, streamed the same way: a sheet is a zip entry (the
  `zip` crate, deflate only) written as its rows arrive, strings inline (no shared-strings
  table grows), and past Excel's 1,048,576 rows a sheet goes on in `name (2)`. Numbers,
  booleans, dates, times and timestamps are real cells only when Excel holds them exactly (an
  integer up to 2^53, a decimal a double holds digit for digit, a date from 1900-03-01); anything
  else is its text, and a value longer than a cell holds stops the export naming the column.
  Explorer tables as XLSX are one workbook, a sheet each (`export_tables`' `export_workbook`).
