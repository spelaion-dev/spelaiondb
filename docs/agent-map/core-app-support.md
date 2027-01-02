# Core: diagnostics, approvals, files and notebooks

- `panics.rs` (SDB-163): a panic is a bug, never swallowed. `install_panic_log` (the app and
  `spelaiondb mcp`) writes where each one happened to the app log, its message redacted and cut
  short; `catch_panic` turns one into an error for whoever waited. A run whose stream panics,
  or whose driver's stream ends without `Done` (an actor that died halfway), ends as a failed
  statement and the session is lost (ADR-028), never as a finished one (`tests/panics.rs`); an
  import whose reader panicked commits nothing more; an MCP tool call that panics answers an
  error and is audited as failed.
  `diagnostics.rs` (SDB-398) writes the report "Copy diagnostic info" and a failed screen's
  "Copy report" copy: the version, the system, the plugins, the engines in use and the last
  lines this run wrote to the app log. Every text that is not the app's own goes through its
  `Scrubber`: the connection test's `Redactor`, the audit's redaction, every text of every
  connection and network profile file, the user name, the home folder and other absolute paths,
  IP addresses and host names. The app sends nothing (the issue page opens only on a click, at a
  fixed address); any change there needs tests that try to leak a password, a host or a path.
  What is hidden by name has to be known (SDB-850): `KnownNames` learns every configuration that
  enters the desktop's `OpenFolders` (the personal one, a folder opened or read again) and the
  path of every folder, also of one that could not be read, and forgets none until the app ends.
  A new way for a configuration to come in learns it too. It is in memory only: never write it,
  nor show it. The log file outlives the app and `spelaiondb mcp` writes to it, so
  `AppLog::for_report` gives the lines written through this run's own `AppLog` and its clones,
  and of any other internal error only its time and its place in the source.
  The documentation links (SDB-759) open the same way: `docs_site.rs` in the desktop app has the
  only copy of their addresses, as `DocsPageItem`, and the page sends one of its names
  (`openDocs`, `DocsLink.tsx`). An installed version keeps its addresses, so
  `apps/desktop/scripts/docs-pages.test.mjs` fails when a page they name leaves `docs/guide/`.
  `browser.rs` starts the system's browser for them, the issue page and a map's attribution; a
  build with the `e2e` feature writes the address to the file `SPELAION_E2E_BROWSER` names
  instead, which is how the Windows smoke test's "Documentation" step reads it.
  `launch.rs` reads what the desktop app is asked to open from outside (SDB-397): a folder,
  `.sql` files (checked as a picked file is), a connection to select, a plan; nothing there
  connects or runs. `instance.rs` keeps one app per personal folder: a later launch hands its
  arguments to the running one over a local port, with a token from an owner-only file in the
  personal folder; any change there needs tests that try to hand over without it.
  `approval.rs` is the second kind of message on that port (ADR-071): `ask_approval` (the
  server's side) ends in exactly one `ApprovalOutcome` (approved with a `WriteApproval` made
  for that statement's fingerprint, denied with a note, nobody to ask, no answer in time), and
  dropping its future withdraws the request. `Approvals` (the app's side, given to
  `InstanceServer::serve_with_approvals`; plain `serve` answers approvals `no`) holds pending
  requests in memory, oldest first, at most `MAX_PENDING`; its `end` is the one transition of
  `ApprovalState`. The answer never carries SQL, and anything that is not a well-formed answer
  for this request and statement is never a yes. Changes need tests that forge an answer, a
  token or a version, and the handover test while a request waits.
  `approval/summary.rs` (`summarize`) is what the dialog says beside the statement: its kind
  and target as the parser reads it with the request's `engine`, computed by the app's own core
  when a request is admitted (`PendingApproval::summary`), never from the statement's comments.
  The user's approval settings are `spelaion_store::McpApprovalSettings` (`mcp.approval`,
  `mcp.approval_wait`, and the app's `mcp.approval_notify` and `mcp.approval_raise`), saved
  together by `QueryHistory::set_mcp_approval_settings`.
  `startup.rs` is what the desktop app says when it cannot start (SDB-283): no personal folder,
  a local store it cannot open (a newer version's is never started over: it says to update) or
  no window; the app shows it in a native dialog (`apps/desktop/src-tauri/src/startup.rs`, never
  a panic on the way to the window) and writes it to `app_log.rs`'s log
  (`<personal folder>/logs/spelaion.log`). "Start with a new local store" is
  `spelaion-store::set_aside`: the store and its `-wal`/`-shm` renamed to
  `state.db.broken-<date>`, never deleted or overwritten.
  The app log (SDB-31) has a level per entry (`LogLevel`: error, warning, info; an entry written
  before levels reads as an error) and is what Settings › Logs shows: `AppLog::read` (both files,
  newest first, filtered by level) and `AppLog::export`. Every entry is scrubbed when written and
  again when read (`app_log::scrub`: `audit::redact_secrets`, then the value after more names;
  both read them with `audit::after_name` and `audit::quoted_text`), so a password an error
  message carried never reaches the file,
  the viewer or an export. Callers still never pass SQL, data or secrets: the scrub is a second
  line. The desktop writes the start (version and system), and each connection that opens, has
  its login refused or fails, by id; and (SDB-537) a session lost (warning; "the tunnel of …
  went down" when its tunnel did) or closed as idle (info), from `watch_session`, the one place
  the app sees a session's health change; a reconnection of a lost tab (info, "through a new
  tunnel" when its tunnel had gone down), from `connect`; an update check that fails
  (warning, from `update.rs`'s `update_check`); and a
  plugin that fails to start or dies while running (error, by its program's name:
  `plugins::log_plugin_events`, installed by the app and `spelaiondb mcp`).
  `save_name.rs` keeps a save dialog's file name in step with the chosen file type (Linux's
  GTK dialogs, `apps/desktop/src-tauri/src/file_dialog.rs`).
  `sql_file.rs` reads and writes the editor's `.sql` files (ADR-036: UTF-8 with or without a
  BOM, UTF-16, Windows-1252, the file's line ending, temp file + rename through
  `spelaion-config::atomic_file`, which keeps the mode and follows links, a content hash that
  refuses to overwrite a file changed on disk); `open_tabs.rs` keeps the open tabs (`TabKeeper`
  writes them at most a second after a change) and checks them before they come back
  (`restore_tabs`): never results, secrets or session state, and nothing is run. A tab belongs
  to its connection's folder (ADR-075, SDB-501): `tab_scope` keeps a folder's connection's tab
  under that folder and a personal connection's, or one without a connection, under the
  window's empty key; `window_sets` splits a window's tabs that way, each with its place in the
  window (`open_tabs.window_position`), and gives every open folder a set, so a folder whose
  tabs were all closed keeps none while a closed folder keeps its own; `TabKeeper::update_window`
  writes them together (`Store::save_window_tabs`, one transaction). `restore_window_tabs` puts
  the open folders' and the window's sets back in the window's order (tabs kept before places
  existed after the others, folder by folder), each connection looked up only in the folder it
  was kept under. History and saved queries list every open folder's and the personal ones
  (`history_page`, `snippet_page` and the rest take the open folders' keys; each entry has its
  `workspace`). History records and reads go through `audit::redact_secrets`; its SQL marker
  scan includes all six ASCII SQL whitespace characters and flexible whitespace in
  `IDENTIFIED BY`, preserving the
  SQL string prefix (`N` or `E`). Where an address's credentials are is read in one place,
  `addresses.rs`, also for the connection test, which hides the user too. History exports
  use that same core masker.
  `notebook/` (ADR-087, SDB-36) reads and writes SQL notebooks: `format.rs` is the file format
  (a front matter block, `sql cell=<name>` fences, `<!-- cell -->` between two Markdown cells)
  and its round trip, which the tests hold (`write(parse(write(x))) == write(x)`); files go
  through `sql_file.rs`'s rules. `references.rs` expands a cell's `{{name}}` references into
  CTEs of the referenced cells' SQL, found with the dialect's `code_ranges`; a referenced cell
  must be one statement that `classify_read_only` reads as a query, so a reference never
  repeats a write; the expanded statement is what `check_run` and the history see. Never run a
  cell any other way. `values.rs` (SDB-536) is the one way in for a run: `prepare_cell` writes
  `${name}` variables (`variables::substitute_variables`) and then `:name` parameters
  (`params::bind_params`) into the target cell and every cell it references, before the CTE
  expansion, so point 9's check reads the final text; it answers which variables or parameters
  are missing first, and refuses a value that would add or remove a `{{reference}}`.
  `markdown.rs` reads Markdown cells into blocks that the page and `html.rs`'s export draw,
  never as HTML (raw HTML stays text, links are not followed); its readers are bounded (depth,
  a cell's size, searches for closing marks) and a change keeps the
  `deep_or_huge_input_stays_bounded` test. `html.rs` writes the export with every text escaped,
  a no-script policy, at most `MAX_EXPORT_ROWS` per result from the stored (masked) results,
  and a chart only as a `data:` image that passed `chart::is_plain_svg`. Results are never
  written into a notebook file, and a kept notebook tab (`open_tabs.notebook`) holds its
  document as text only. Tests: the modules' own and `tests/notebooks.rs` (every engine).
  `session_setup.rs` (ADR-037) applies a connection's `[session]` table every time a session
  opens (isolation level, default schema, setup statements), from `open_connection`; on a
  read-only connection, a Production type and sessions that only read
  (`OpenOptions::read_only_session`), every setup statement must first pass
  `classify_session_setup` in `classify.rs`: like `classify.rs`, any change there needs tests
  that try to get around it (`tests/session_setup.rs`).
  `file_folder.rs` (SDB-316) is a folder of CSV, TSV and Parquet files as a DuckDB connection
  (`file_folder = true`): the resolver makes it an in-memory database, always read-only, and
  `open_connection` (and the connection test) set its session up before anything else runs:
  `allowed_directories` is the folder alone, external access off, a view per file DuckDB's
  `glob` lists (names quoted by the dialect, paths as literals), then `lock_configuration`.
  Writing to the folder is refused by the read-only barrier, and agents never see it
  (`AgentView::FileFolder`). Any change there needs tests that try to read outside the folder
  or write to it (`tests/file_folder.rs`). dBase and FoxPro tables (`.dbf`, SDB-323) are views
  over the DuckDB plugin's `read_dbf`, which reads them through its own bounded reader and
  keeps to `allowed_directories` itself (the plugin's `src/read_dbf.rs`); their `.dbt`/`.fpt`
  memo files are no views. A plugin build without `read_dbf` leaves a `.dbf` in the report's
  skipped files.
