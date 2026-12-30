# Desktop: layout, state and full pages

- The side column (SDB-451): what it shows is `sidebarSection` alone (`store.ts`; `null` is
  hidden, `"mcp"` is the page that has no column), and `sidePanelToRestore` is only the panel
  that Ctrl+B brings back. `view.sidePanel` (Ctrl+B, `sidePanel.ts`) toggles it and moves the
  focus from a panel being hidden to that panel's activity-bar icon; the header's Hide side panel
  (`SidePanelButtons.tsx`) runs it. Showing a panel is otherwise its activity-bar icon, as before.
  Whether it is hidden and its width are personal preferences through the core
  (`get_side_panel` / `set_side_panel`, `spelaion-store`'s `side_panel.rs`, which owns the
  width limits); `App.tsx` restores them once the preferences are read and saves them as they
  change. It appears and disappears at once: no slide.
- Lifecycles in the app (ADR-060): `src-tauri` hands on the core's state types, and the page
  reads them from `bindings.ts`; it does not rebuild a state from events or derive it from
  flags. A state that exists only in the page (a dialog's phase, a value being loaded) is a
  discriminated union whose `switch` ends in a `never` check. The shared ones are in
  `src/dialogState.ts` (`Loaded<T>`, "preview, then apply", a job's phase; reducers tested by
  `scripts/dialog-state.test.mjs`) and their hooks in `src/useDialogState.ts`
  (`usePreviewThenApply`, `useJobPhase`, `confirmShown`): a new dialog uses them, not its own
  preview, error, busy or id flags. The hooks only show: what may run is still the core's
  check (ADR-047, ADR-008). The search panel's data search is one phase in `src/searchRun.ts`.
  "New database…" / "New schema…" (ADR-117, SDB-698) is `NewSchemaDialog.tsx`, opened from the
  connection menu when `ObjectActionsItem.newSchema` is not `template` (the menu's label follows
  it); it loads the core's lists once (`new_schema_choices`), and its preview and Create go
  through `usePreviewThenApply` and `confirmShown` like the create table form; Create calls
  `apply_new_schema`, which records the history with the session's `HistoryScope`, then the
  explorer reads the connection again. The smoke step "new database" grants the test user that
  one database through root and takes it back.
Schema compare (ADR-070) is `SchemaCompareDialog.tsx`, opened from a schema's explorer menu
  and the palette (`src/schemaCompare.ts`): the menu item is disabled with the core's reason
  (`schema_compare_support`); `src-tauri/src/schema_compare.rs` opens a read-only session per
  side under one job, keeps the core's comparison by its job id until the dialog forgets it, and
  writes the script against the target's explorer session; the page holds only the report, and
  "Open script" opens it in a new editor tab on the target, never run.
  The app's own lifecycles (the registry of running work, a tab's connection, the dialogs, the
  update, the folder switch, quitting) are SDB-369, SDB-371, SDB-375 and SDB-377.
  SDB-371: a tab's connection is one union, `Tab.connectionState` (`src/tabState.ts`'s
  `TabConnection`: disconnected with why the last attempt failed, connecting, connected with its
  version, transaction and "read-only for this session", lost, idle-closed), so a transaction or
  a read-only mark cannot outlive its session. It changes only through the store's
  `setConnection`, `setTransaction` and `setSessionReadOnly` with `tabState.ts`'s transitions
  (`connectedWith`, `connectFailed`, `sessionLost`…), and `openSession` returns the version and
  the transaction together. Components read a tab's connection, its run (`isRunning`,
  `cancelling`, `runStateOf`) and its edits only through `tabState.ts`'s selectors ("busy",
  "can start a run" — what the Run button and the palette both use —, "lost", "connection in
  use", "open for the explorer", "a question is open"); `scripts/tab-state.test.mjs` fails the
  build when a file other than `tabState.ts` or `store.ts` reads the raw fields or writes a
  connection state by hand.
  SDB-110: a run's progress changes its tab several times a second, so nothing that is always
  mounted subscribes to `s.tabs` itself. `App` and `TabBar` take the tabs' ids
  (`useShallow`), each `TabPanel` and `TabItem` reads its own tab (the item only the plain values
  it shows), and the explorer reads `connectedConnections` and a string of the active tab. A run
  update then re-renders only that tab's panel: measure a change here by counting renders with
  several tabs open, as SDB-110's pull request did.
  The explorer is one tree (ADR-099, SDB-579): `Sidebar`'s `connected` (the explorer's session
  open, or a connected tab's connection) is the one rule behind a row's status dot (drawn only while true, ADR-106)
  (`.connection-logo`, named "Connected" / "Not connected") and the count at the panel's bottom
  (`explorerCount`); connection folders are `.connection-folder-row` rows that carry the drop
  data (`data-drop-folder`, `data-drop-scope`). The quick filter is always in the header; it is
  open while `explorerFilter` is not null (`.explorer-filter.open`, which the smoke waits on), and
  its shortcut hint is the registry's keys for `view.explorerFilter`, never written by hand.
  An editor tab's run state reaches the page as the `runChanged` event (`RunStateItem`,
  forwarded by `forward_run` only while the session is the tab's, SDB-370) and is kept as the
  tab's `runState`: the status line says "Paused at statement 3" and "Cancelling…" from it
  (`src/runState.ts`), and Cancel is offered again only once the core no longer says it is
  cancelling. A statement's ending is `StatementEndItem`; `ScriptFinished` carries only its
  summary.
  A Run the user presses (the editor's runs and Explain, by button, shortcut or palette) goes
  through `pressRun` in `EditorTab.tsx`, never straight to `run` (SDB-525): `src/runWait.ts`
  decides from what blocks the tab, read live (`blockNow`). The session opening, the database
  list after connecting, the history saving and a view being restored make one run wait, said
  in the toolbar with Don't run, and it runs once, the text as pressed; a folder change is said,
  never waited for; the session closing drops it with a word (ADR-028). Internal runs (a
  result's rerun, pages, refreshes) keep calling `run`. `scripts/run-wait.test.mjs` tests it.
  SDB-377: the update's state is `src-tauri/src/update_state.rs` (unknown, switched off, up to
  date, available with its install ready, downloading, failed or refused because another copy is
  open, or not installed by the app),
  so a failed download is installed again without a new check and its progress reaches the page
  (`UpdateChanged`); one the person declined when asked (SDB-809) is ready again, with no
  failure; `update.rs` keeps the check, the signature and `SPELAION_NO_UPDATES`.
  `app_lifecycle.rs` holds quitting (`Quit`: idle, sent, asking, quitting, installing an
  update, when no window closes; the window's event loop only touches atomics, never waits) and
  the folder switch (`Folder`, whose `FolderSwitch`
  guard settles it when dropped, so a failed or panicking switch never leaves the app unable to
  change folder). After a plugin change only new connections use the new engines; a session
  already open keeps its plugin process until it is closed (ADR-055), on purpose.
  Copying a table to another connection (ADR-069) is `src-tauri/src/table_copy.rs` and
  `CopyDialog.tsx`: the dialog connects the target's explorer session as the explorer would
  (`openSession`), the plan opens a reading session of its own on the source (never the
  explorer's: ClickHouse's read barrier is a session setting that stays), and the run opens one
  for each side, a `Copy` job.
  Running work (exports, data searches, column statistics, imports, copies, backups, restores, file
  runs, connection tests, row loads, plugin installs) is one registry, `AppState.jobs`
  (`src-tauri/src/jobs.rs` over the core's `JobRegistry`, SDB-369): a job command takes a
  `job: Channel<JobTicket>` and sends the ticket (an id the registry made, and the kind) when
  the job starts; the page never makes an id (`src/jobs.ts`' `startJob` holds a Cancel pressed
  before the ticket arrives; `useJobPhase` and `searchRun.ts` keep the `Job`) and stops any job
  with `cancelJob(id, kind)`. A new job is one `jobs::start` call, held until it ends; no map
  to add or remove from. A new kind says in `JobKind::leaves_half_done` whether ending the app asks
  about it (ADR-121): `work_cut_by_ending` lists those running, and `connect.ts`'s `mayCutWork` asks
  before any window closes. Work that cannot be cancelled but writes is listed without a ticket: a
  file through `jobs::write_listed` (SDB-830), and a command that changes a database holds
  `state.jobs.start(JobKind::DatabaseChange)` (SDB-841). A new command of either sort does the same. A main window whose page does not
  listen yet closes only when nothing can be lost, running work included (`nothing_to_lose`).
  Saved tasks (ADR-089, SDB-33): `src-tauri/src/tasks.rs` only converts. `save_task` turns a
  dialog's request item (the same `ExportFileOptions`, `ImportRequestItem`, `BackupRequestItem`,
  `RestoreRequestItem`, `EmbeddedBackupItem` or file path it runs with) into the core's
  `TaskDocument` on the session's connection key (and, for a personal connection, the open
  folders' roots), with the session's resolved connection and typed password as the judges of
  `check_secrets`; a name another task has comes back as `nameTaken` and is replaced only with
  its id. `run_task` is a `Task` job over `spelaion_core::task::run_task` with
  `Questions::Ask`: a password or a yes comes back as the outcome, nothing recorded, and the
  page starts it again with the answer (`password` lives for that run only). The page is
  `TasksPage.tsx` (a page like the MCP page: `isPage` in `store.ts`), the dialogs' button is
  `SaveTaskDialog.tsx` (`useSaveTask`); the Windows smoke test's "saved tasks" step saves an
  export, runs it from the view and from `spelaiondb task run`, and reads both runs back.
- Full pages (ADR-100, point 5) are drawn by `FullPage.tsx`: `PageHeader` (the `h1`, one
  sentence, an optional `state` at the right), `PageBanner` (`warning` or `danger`, its action a
  text button) and `PagePanel` (a `--line` panel with a 40px header: an `h2` title and one
  `action`; `as="aside"` or `"nav"` keeps a landmark, named by its title). The MCP page and Tasks
  use them on `.full-page`; Settings stays the wizard-sized modal (`SettingsDialog`) with only
  its padding aligned. The MCP page's sections and the activity's Events / Sessions are
  `Segmented` (`Segmented.tsx`, a radio group, the same file as SDB-583's dialogs), so the smoke
  test reaches them with `getByRole("radio", { name, exact: true })`, never `tab`; the MCP step
  checks the header, the sections and a panel's 40px header and takes `sdb-584-mcp-page-light`
  and `-dark`. Kept for the smoke test: `.mcp-page`, the "AI clients" list of `role="group"`
  rows, `.mcp-state`, `.mcp-client-path`, `.mcp-cli code`, the "Manual configuration for …"
  complementary, `tr[data-connection]`, `.tasks-page`, `.tasks-folder-name`, `[data-task]`, Run
  (now the task panel's header action), `.tasks-result` and `.tasks-run[data-origin]`.
  `contrast.test.mjs` checks the segmented control's pairs and that no full-page rule draws
  `--accent` text on `--accent-soft` (SDB-594).
- An agent's write waiting for the person's approval (ADR-071, SDB-482): `src-tauri/src/approvals.rs`
  is a thin adapter over the core's `Approvals`, kept in `AppState` and served on the instance
  port (`launch::serve` calls `serve_with_approvals`). `forward` sends `ApprovalsChanged` to the
  main window; `pending_approvals`, `approval_state` and `answer_approval` (whose
  `denyAndMakeReadOnly` turns read-only mode on first) only list and pass the click on;
  `announce_approval` sends the notification, the request for attention and the raise the
  user's settings ask for (nothing under `SPELAION_E2E_OFFSCREEN`). The page (`approvals.ts`'s
  `usePendingApprovals`, `components/ApprovalDialog.tsx`, the Activity tab's pending panel)
  keeps no request in the store and reads every state as its generated type. The dialog's "Rows
  it would change" (`EstimatedRows`) draws the request's `estimatedRows`, which the core computed
  (SDB-638), labelled as an estimate, and nothing when it is `null` (every engine but PostgreSQL
  and SQL Server). What is drawn of
  the statement is `approvalText.ts` (`statementPieces`: escapes for control, bidirectional and
  invisible characters, nothing cut), tested by `scripts/approval-text.test.mjs`, which also
  checks that Approve is never primary, focused or keyed and that the focus starts on Deny.
  Any change there keeps those tests and the smoke step "an agent's write waits for the
  person's approval" (Enter and Space deny, Approve runs, Deny returns the note, the Activity's
  Approve and Deny, Deny and make every agent read-only, the agent that stopped waiting; no
  estimate on SQLite), and the step "the approval of an agent's write on PostgreSQL shows the
  rows it would change, as an estimate" (SDB-638: the figure, nothing changed by asking for it,
  no figure when the plan fails).
