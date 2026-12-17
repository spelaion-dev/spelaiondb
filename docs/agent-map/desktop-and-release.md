# Desktop and release

- `apps/desktop`: Tauri 2 + React app. `src-tauri` is a thin adapter over the core; the
  command types are generated into `src/bindings.ts`
  (`cargo run -p spelaion-desktop --features bindings --bin export-bindings`; CI checks it is up to date).
  `fetch_window` is the only command outside tauri-specta (binary Arrow, cells already as
  text); its error is the generated `WindowErrorItem` (freed or failed, SDB-367), which the
  grid's row cache keeps per block instead of asking again at every paint, and a freed result
  shows "Run again" where the grid is. A result's end reaches the page as the
  `resultEnded` script event (`ResultEndItem`); `src/resultEnd.ts` words it, and the page never
  works it out from a statement's failure. Every other command is `#[command]` (`crates/spelaion-desktop-macros`), never
  `#[tauri::command]` by hand: it adds `#[specta::specta]` and runs an async command's body
  through `src-tauri/src/panics.rs`'s `guard`, so a command that panics answers the page with an
  error instead of leaving it waiting (SDB-163); an async command therefore returns `CmdResult`.
  Sync commands are caught by the invoke handler (`panics::catch_sync`). Our own canvas grid (`ResultGrid.tsx`): past the browsers' 33,554,428 px height cap
  its spacer stops at `MAX_SPACER_H` and the scroll is scaled to the rows (`src/grid/scroll.ts`),
  so a row position is always read with `contentTop` and set with `scrollToContent`, never with
  the container's `scrollTop`. App commands (name, shortcut, menus) are
  registered once in `src/commandRegistry.ts` and run through `src/commands.ts`: the tab and
  file menus, the activity bar, the welcome screen, the global shortcuts and the command palette
  (`CommandPalette.tsx`, Ctrl+Shift+P) all read it, and `scripts/commands.test.mjs` checks the
  menus against it. The keyboard shortcuts page (SDB-687): `docs/reference/shortcuts.md` is written from `COMMANDS` in `src/commandRegistry.ts` and the English locale by `scripts/docs-reference.mjs`; `scripts/docs-reference.test.mjs` (part of `npm run build`) fails when the page differs. After adding a command, renaming one or changing its keys, run `node scripts/docs-reference.mjs` in `apps/desktop` and commit the page. A command's name must be a plain English string (no `{{placeholder}}`), or the generator refuses it. The welcome screen (`components/WelcomeScreen.tsx`, ADR-100) writes its
  actions only as `<WelcomeButton command="…">` (the test reads them there) and its keys with
  `commandShortcut`; its recent lists are the core's recent connections (SDB-603:
  `recent_connections`, joined with the explorer's list by `recentConnections.ts`, tested by
  `scripts/recent-connections.test.mjs`; a row calls `newQueryOnConnection`, the explorer's path,
  never a connect of its own) and the core's recent files (`recentFiles` in `sqlFiles.ts`), and
  the smoke tests find it by `.welcome-panel`, `.welcome-actions button.primary` and the
  "Recent connections" and "Recent files" lists. A connection is "used" when `connect` or
  `connect_from_session` opens a session on it; agents, the CLI and connection tests do not
  count. The user can change a command's keys (SDB-447, ADR-064): read a command's
  keys with `commandKeys` (the user's or the default), never its `shortcut` alone, and bind the
  SQL editor's keys through `editorKeyBindings` (`editorActions.ts`). The user's changes come
  from the core (`shortcutPreferences.ts`), which checks the keys; the registry judges clashes
  by place (`shortcutClash`). The palette's objects are only what the explorer already read
  (`catalog.ts`).
  A table's or a view's actions live in `src/explorerActions.ts` (SDB-92): its explorer menu
  (`ObjectNode` in `Sidebar.tsx`, each item marked with `data-action`) and the palette's
  `relationActions` call the same functions, Rename…, Drop…, Duplicate table… and generated SQL
  open the same dialogs (`ExplorerDialogHost`), and the test compares the two lists. A new item
  in that menu goes in both, or in the test's list of menu-only items with its reason. The same
  holds for a schema's menu (`SchemaNode`, `schemaActions`) and a routine's, sequence's or
  trigger's (`SchemaObjectNode`, `schemaObjectActions`, SDB-441); a column's and an index's menus
  (`ColumnRow`, `IndexNode`) are compared too, all menu-only, since the palette does not list
  them. Every item of those menus carries its action (`data-action`), or the test fails. The
  palette's commands on the active result's selection send a `GridCommand` (`store.ts`) to its
  grid, which runs it like its menu (`runGridCommand` in `ResultGrid.tsx`).
  In the SQL editor, completion, Ctrl+click and hover resolve a name with one reader of the
  statement (`src/sqlCompletion.ts`: `completeSql` and `resolveName`, tested by
  `scripts/sql-completion.test.mjs` and `scripts/sql-names.test.mjs`) over the catalog the tab
  read in the background (`useCompletionCatalog.ts`): never a query per key or hover, and a
  name that is not certainly one table or column shows nothing. They are hints: nothing is run
  or decided from them. Smoke test against the real app:
  `node apps/desktop/e2e/smoke.mjs` (after building the app and the CLI in one command, so
  nothing is built twice: `npx tauri build --no-bundle -- -p spelaion-desktop -p
  spelaion-cli -p spelaion-plugin-fetch --features spelaion-desktop/e2e`; a release build on
  16 GB needs `CARGO_BUILD_JOBS=3`, see `CONTRIBUTING.md`).
  Its steps wait on what the app shows (an element or attribute, the grid's announcement of
  the selected cell as `firstCellShows` reads it, `settledBox` for a place to click,
  `twoFrames` before checking that something did not happen), not on a fixed
  `waitForTimeout`, which stays only where nothing observable says the moment has come
  (SDB-654).
  It drives WebView2 over CDP, so the whole test runs on **Windows** only. The app opens the
  debugging port itself, but only in a build with the `e2e` feature, which only the smoke's
  builds turn on and never a release. `open_main_window` passes WebView2 the switches named in
  `SPELAION_E2E_WEBVIEW2_ARGUMENTS`, after wry's own (`src-tauri/src/webview_args.rs`). It
  accepts only the smoke's switches: the port (1024–65535), `--disable-features`, and three
  backgrounding flags. Anything else stops the start with a message. Gating it keeps a shipped
  build from getting around an administrator's policy on WebView2's switches.
  `scripts/e2e-feature.test.mjs` checks that the gate is in the source, that the feature is off
  by default, and that only `smoke-windows.yml` turns it on.
  WebView2's own `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` is ignored on GitHub's Windows runners
  (SDB-155). Its window is moved
  left of every monitor as it opens and never takes the foreground (`SPELAION_E2E_OFFSCREEN`, read only by
  `open_main_window`), so the user's real mouse and keyboard cannot reach it; never make a step
  depend on the window being visible or focused (`SPELAION_E2E_SHOW_WINDOW=1` shows it). On **Linux**,
  `node apps/desktop/e2e/smoke-linux.mjs` drives the same release build through
  `tauri-driver` and WebKitWebDriver (`e2e/webdriver.mjs`, no dependencies): a shorter pass
  (start, trust, a query on every engine, the real clipboard both ways, an SSH tunnel, quitting
  with a transaction open), with what it needs in `CONTRIBUTING.md`. CI runs this Linux pass
  (`.github/workflows/smoke-linux.yml`, not a required check) on every pull request and push
  to `dev` that touches more than documentation: a release build on
  ubuntu with `testing/docker` up, under Xvfb with Openbox, so it takes the X11 paths (`xclip`
  for the clipboard, `wmctrl` for the close request). A failure names the step and uploads the
  screenshots and the log (artifact `smoke-linux`). It and `ci.yml`'s Linux job install their
  Ubuntu packages in the background through `.github/workflows/system-packages.sh` (apt's
  retries and timeouts, then a 20-minute wait that fails saying whether apt failed or the mirror
  was still slow; tested by `system-packages.test.sh`, SDB-427).
  `.github/workflows/smoke-windows.yml` runs on the same events as the Linux pass, on
  `windows-latest`, and runs `smoke.mjs` with
  `SPELAION_E2E_UNTIL="SQL files: Ctrl+O opens one"`, because the next step, "direct
  PostgreSQL", is the first that needs `testing/docker`, and the runner has no Linux containers.
  `smoke.mjs` refuses an UNTIL that is not a step's text. A failure prints
  `FAILED at step "…"`, which the job's error names, and uploads `failure.png` and the log (artifact
  `smoke-windows`, SDB-155). A step before the cut that starts needing a server makes this job
  fail. In that case, move the step after the cut, or move the cut. Never skip the step. The
  job sets the runner's screen to 1920×1080 first: at its own 1024×768, Windows shrinks the
  app's 1400×900 window, and steps that measure room (the cell viewer's width) fail. The
  steps after the cut are still run by hand (AGENTS.md), with `scripts/full-smoke.ps1`
  (SDB-620, `CONTRIBUTING.md`): it builds, starts the services, runs the smoke and removes only
  what that run created (containers by service name, never `down`; its `spelaion-e2e-*`
  folders). Windows PowerShell 5.1 reads it, so it stays pure ASCII; it derives the profile
  services from the host ports `smoke.mjs` names, so a step for a new profile service needs
  its port written in `smoke.mjs`, and `-DryRun` shows the list. SDB-622 made it safe to
  kill and to start twice: a named mutex (`Global\spelaion-full-smoke`) allows one run at a
  time; `target/full-smoke/run.json` holds the run's before-snapshot until its cleanup ends,
  and the next run finishes a killed run's cleanup from it (by the same rules, so anything
  new it must remove belongs in that record too); `build.json` records the commit and tree
  hash of the last build, which `-NoBuild` checks (`-AllowStaleBuild` overrides).
  `-ManualHalf` is `--from "direct PostgreSQL"`: if the CI cut moves, move that name with it.
  Runs from several checkouts at once (SDB-80): `smoke.mjs` picks a free debugging port
  (`SPELAION_E2E_PORT` overrides), reads the build from `SPELAION_E2E_EXE`, else
  `CARGO_TARGET_DIR`'s release, and the CLI beside it (`SPELAION_E2E_CLI` overrides). Its
  `preflight()` stops before the first step when the app is missing or, if the file being run
  still has a step from "direct PostgreSQL" on (up to `SPELAION_E2E_UNTIL`'s), when
  `testing/docker/keys` is missing or not in the `authorized_keys` of the checkout whose
  containers run (Compose's `working_dir` label); that name is the third copy of the CI cut.
  Each run writes `e2e-checkout.txt` in its temporary folder, and `full-smoke.ps1` removes only
  its own checkout's folders and stops only an app that opened its own `examples\demo`. Still
  shared between concurrent runs: the test servers' fixed tables, and `examples/demo` within one
  checkout.
  Step selection (SDB-618, `e2e/steps.mjs`, flags in `CONTRIBUTING.md`): `--list`, `--from`,
  `--only` and `--skip` parse `smoke.mjs` with TypeScript and run a copy without the steps left
  out. Without them nothing changes, and CI uses none (it keeps `SPELAION_E2E_UNTIL`). A step is
  a top-level `step("…")` and the code up to the next one. When a step reads what an earlier
  one leaves (a tab, a connection, a table, or a variable whose value comes from the page),
  declare it: `step("…", { needs: ["<part of that step's name>"] })`. The start and the trust
  are `{ setup: true }`. A statement labelled `shared:` at a step's top level runs even when
  that step is left out (the clipboard capture). A top-level `class` in a step is refused.
  `scripts/smoke-steps.test.mjs` (in `npm run build`) checks that every `needs` names one
  earlier step. It checks that five steps run alone with no unmet variable: SDB-504's
  databases, editing table data, SDB-109, SDB-386 and SDB-30's windows. It also checks that each
  selection's copy parses. After renaming a step, fix the `needs` that name it. A step run alone meets tabs and tree nodes that a full run would have closed. Find a tab by its exact name (`activeTabNamed`), never by a part of it (`orders` also matches a `big_orders` tab). The test also checks that every step run alone reads no variable that only a left-out step sets. macOS has neither (no
  WebDriver for WKWebView). `e2e/processes.mjs` closes windows and lists processes for both.
  Automatic updates (ADR-021): `src-tauri/src/update.rs` (Tauri's updater plugin, reading
  `latest.json` from the latest GitHub release, so releases are never pre-releases;
  `SPELAION_NO_UPDATES` switches them off, as the smoke test does). Update artifacts are signed only in the release workflow
  (`tauri.release.conf.json`, secret `TAURI_SIGNING_PRIVATE_KEY`); never commit a private key.
  Installers: `npx tauri build` (NSIS + MSI on Windows). The NSIS installer's hooks
  (`src-tauri/windows/installer-hooks.nsh`, SDB-648) close what runs the shipped `spelaiondb.exe`
  (an AI client's `spelaiondb mcp`) before installing or uninstalling, found by its path through
  the Restart Manager: Tauri's template only closes the app's own binary. Interactive installs ask;
  passive ones (the updater) and silent ones close it. Releases: pushing a tag `vX.Y.Z`
  runs `.github/workflows/release.yml` (installers for every OS, the `spelaiondb` CLI built once
  per platform by that platform's app job, which ships it inside the app and uploads its archive,
  SDB-129, so a change to the CLI's packaging goes in both app jobs, notes from
  `docs/releases/vX.Y.Z.md` plus every commit since the previous tag, from
  `scripts/release-notes.sh`, so commit subjects must read well in a changelog; it leaves out `fixup!`/`squash!` subjects and commits that only touch `docs/agent-map/` or `docs/ui-guidelines.md`); the tag must
  match the version in `Cargo.toml` and `tauri.conf.json`. Pushing a branch `release-test/<x>`
  runs the same workflow as a rehearsal: the same installers and CLI archives, uploaded as the
  run's artifacts and checked by `scripts/check-release-plugins.sh` (each pinned plugin next to
  `spelaiondb` with its pinned hash). Its jobs only read the repository, never name a secret and
  build without update artifacts (`tauri.rehearsal.conf.json`); only the tagged jobs have
  `contents: write`. Pushing such a branch is a maintainer's step, never an agent's.
- `docs/code-signing-policy.md` (ADR-063, SignPath Foundation's terms) lists what is signed,
  who builds and approves, and every system the app contacts by itself. A change that makes
  the app or `spelaiondb` contact a new host, or contact one at another moment, updates its
  privacy section in the same pull request. `scripts/release-notes.sh` ends every release's
  notes with a link to it; keep that line.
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
  date, available with its install ready, downloading or failed, or not installed by the app),
  so a failed download is installed again without a new check and its progress reaches the page
  (`UpdateChanged`); `update.rs` keeps the check, the signature and `SPELAION_NO_UPDATES`.
  `app_lifecycle.rs` holds quitting (`Quit`: idle, sent, asking, quitting; the window's event
  loop only touches atomics, never waits) and the folder switch (`Folder`, whose `FolderSwitch`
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
  to add or remove from.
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
- Split view (SDB-30): the editor area's layout is `useApp`'s `layout`, a `SplitLayout` union
  (`src/splitView.ts`: one tab, or two in panes `first` / `second`, side by side or one above the
  other, with the first pane's share), changed only through its transitions (`split`, `show`,
  `withoutTabs`, `resized`; tested by `scripts/split-view.test.mjs`). The focused pane is
  `activeTab`, nothing else: `setActiveTab` and `addTab` show the tab in the focused pane,
  `closeTabs` ends the split when a pane's tab closes. Each pane is an ordinary `TabPanel` (all
  stay mounted, as before), placed by `data-pane` in the workspace's grid, so a pane has its own
  session, results and connection row and nothing is shared between panes. The commands are
  `view.splitRight`, `view.splitDown`, `view.closeSplit` and `view.focusOtherPane`
  (`splitTab` and friends in `tabActions.ts`); none has default keys. The layout is not kept
  across restarts or a folder switch.
- Windows (SDB-30, ADR-083): every window is built by `build_window` in `lib.rs` (never a
  `WebviewWindowBuilder` elsewhere: WebView2 refuses a second webview with other switches) and
  registered in `src-tauri/src/windows.rs` (`Windows`: what each window shows, where its closing
  stands; its unit tests pin the transitions). The page reads its kind once in `main.tsx`
  (`windowContext.ts`); a results window renders `ResultsWindow.tsx` instead of `App`. Each
  window reads its personal preferences once at start (`preferences.ts`, the shortcuts, the
  snippets, the display format, the update check). Every command that saves one, and the
  settings import, ends with `preferences_sync::announce` (`PreferencesChanged`: which kinds
  changed, SDB-533, SDB-535); each window reads those again from the core
  (`preferenceSync.ts`, an exhaustive switch over `PreferenceKind`), and a setting it is still
  saving keeps what it shows (`savedSetting.changedElsewhere`). A new personal preference a
  window keeps gets a `PreferenceKind` and an announce in its setter, or a window opened earlier
  shows the old value and saves it back. The side panel is left out: each window's layout.
  Session
  keys come from `store.ts` (tabs) and `explorerSession` (explorer), both with `sessionPrefix()`:
  never write `meta:…` or `tab-${n}` by hand. A PostgreSQL or SQL Server connection that opens
  several databases (ADR-074, SDB-504, ADR-094) has a database level in the explorer
  (`DatabaseNode` in `Sidebar.tsx`), from `connection_databases` (`explorer_databases.rs`: the
  core's list and each database's owner connection). What hangs under a database rather than
  the connection is `belongsToDatabase` (PostgreSQL's extensions, SQL Server's users and
  roles); the own database's take the connection's account actions (`ownObjectNodes`), another
  database's are plain rows (`DatabaseObjectFolders`), since account actions run on the
  connection's own session. Another database's nodes take `onDatabase(key, name)`
  (`connectionIdentity.ts`) as their identity, so `explorerSession` and `catalogKey` give that
  database its own session and catalog entries through `connectionTag`, while everything keyed
  by the connection (`sameConnection`, filters, commands) ignores it; a tab opened from them
  connects from that session. `connect_database` opens it through the core's
  `open_other_database`; its `DesktopSession` is marked `other_database` (a session made from
  it, after an edit, is refused rather than opened on the own database) and records its
  `explorer_parent`, so `disconnect` of the connection's explorer session closes it too.
  A tab's database (SDB-505) is `Tab.database` (null for the connection's own), set from the
  source in `connectTabFromExplorer` and kept in `open_tabs.database`; every connect of an
  editor tab goes through `openTabSession` (`connect.ts`), which opens its connection then moves
  it to its database with `change_tab_database` (the core's `change_session_database`: refused
  mid-run, then `open_other_database`), or leaves it disconnected, never on another database.
  A new query on a connection (`newQueryOnConnection`) opens on the last database chosen in a
  tab's picker (SDB-636): `EditorTab` records the choice with `remember_tab_database` (its own
  forgets it) into the store's `last_databases`; `last_tab_database` gives it back only while
  the core's `file_opens_database` still says the file opens it, and otherwise forgets it and
  answers `missing` (the tab gets the `databaseMissing` note). The tab connects to its own
  database first and `moveToLastDatabase` moves it; a move that fails leaves it connected on its
  own, with a notice, never disconnected. A tab from a database's row or a restored tab is not
  affected. `last_databases` follows `move_connection_settings` and is forgotten on delete.
  `EditorTab`'s `TabDatabases` (`asking`, `none`, `several`) is the core's answer for PostgreSQL
  and SQL Server tabs; the `USE` picker (`usePicker`) shows only on MySQL, MariaDB and a SQL
  Server connection that answers `none`, so a SQL Server connection with other databases never
  offers `USE`, and its session picker shows the database the session is in
  (`tabDatabaseShown`, after a typed `USE`). The smoke's step "explorer: a SQL Server
  connection's databases" covers it against `testing/docker`.
  Bookmarks and table filters carry the database (`BookmarkItem.database`, the filters'
  commands' `database`), empty in the store for the connection's own. What is opened from
  another database acts on it (SDB-506): `openBackup`'s `database` (the row's session, the
  dialog's name), `addDiagramTab`'s `database` (from `sourceDatabase`), the ER diagram and table
  details connect through `openTabSession`, the data search's choices are catalog tags, and
  `PrivilegesDialog` takes the connection's `databases` and reads and writes grants in the
  chosen database's explorer session (`connect_database` is a no-op when it is already open). `DesktopSession::window` is set from the
  calling window in `connect` / `connect_from_session`; `close_window_sessions` closes one
  window's sessions. An event meant for one window is sent with `emit_to` and heard with
  `events.x(getCurrentWebviewWindow()).listen` (a plain `listen` hears every target): SSH
  questions (`AppInteraction::for_window`, the only constructor: `connect` and the tests take
  the calling window, a job the window of its source session's `DesktopSession::window`, SDB-522), `QuitRequested` and
  `LaunchRequested` (main only), `WindowCloseRequested`, `ResultsWindowClosed`. A tab and its
  results window talk through `resultsWindow.ts` (`sendMirror` / `serveRequests` on the tab's
  side, `ownerClient` on the other); a new callback of `Results` is a new `ResultsRequest`
  kind, handled in `EditorTab`'s bridge, whose `switch` ends in a `never` check. Only the main
  window restores and saves tabs, changes folder and checks for updates.
- A connection crosses to and from the page as its identity (ADR-075, SDB-495): every command
  that takes a connection takes a `ConnectionKeyItem` (its folder and its id), never the id's
  text, and reads it only through `connection_in` in `lib.rs`, which refuses a pair whose
  folder is not the connection's (or that names no connection). `ConnectionItem` carries the
  folder; bookmarks carry the identity. In the page the pair is a `ConnectionKey`
  (`src/connectionIdentity.ts`, pure and unit-tested; `connectionKey.ts` adds
  `connectionKey(id)`, the lookup for what still holds a bare id). The explorer, its sessions,
  `explorerActions.ts`, the catalog (`catalogKey`), the completion cache, and the dialogs and
  pickers the explorer opens all hold it: compare two with `sameConnection` (never `===` on
  objects, never `includes` on an array of them), and key text (maps, React keys, a
  `<select>`'s values, session keys) with `connectionTag`, read back only with
  `connectionOfTag`. An effect depends on the tag, not on the object. The explorer's window
  events carry the pair: send them with `schemasRefreshed`, `refreshExplorer` and
  `explorerSessionClosed` (`connect.ts`), never by hand. A tab holds both halves
  (`connectionId` and `connectionFolder`, ADR-075 point 7, SDB-502): read its identity with
  `tabConnection`, compare with `tabOnConnection`, and after an await check it with
  `stillOnConnection`; whatever changes a tab's connection sets both. The tab's connection
  picker's values are tags. The history and saved queries carry the stored `identity`
  (`ConnectionKeyItem::stored`: the store's scope and id) and reopen on that folder's
  connection; `add_connection` returns the new identity. Only a launch and the MCP page still
  look a bare id up with `connectionKey(id)`. The metadata search (`dbSearch.ts`) gets each
  connection as its tag.
- Open folders (ADR-075, SDB-500): `AppState::folders` (`src-tauri/src/open_folders.rs`) is
  the ordered list of open folders, at most `MAX_FOLDERS` (ten), each with its own `Config`
  (that folder alone with the personal layer) and its canonical root; the same root is never
  open twice. `AppState::config()` is the folder the page shows (the last one opened, or the
  personal layer alone), `open_configs()` every open folder's: a personal connection is
  resolved with `Resolver::with_open_folders` and its definition with
  `connection_definition_open` over them, a folder's connection only ever with its own.
  `reload` loads each folder again on its own and installs it only into the same opening of
  that folder. Each `DesktopSession` records its connection's folder; `close_folder` closes
  that folder's sessions and no other (`open_folders::sessions_of`), personal ones stay.
  Commands: `add_folder` (closes nothing; returns the folder's root and whether it was not
  open before), `close_folder`, `list_folders` (each with its trust and its own problems; the
  personal layer's once, as `personal_problems`, split by `Config::problems_of` in
  `spelaion-config`, SDB-530: with several folders the explorer lists them in one banner above
  the groups, with one folder `WorkspaceInfo::problems` still has all), `trust_workspace(root)`
  for any open folder (as opened or its canonical root), `repository_programs(root)` (what that
  folder's files can start, the list `TrustDialog` shows before Trust and waits for; the page
  never builds or filters it, SDB-507), and `open_workspace`, which closes
  every other open folder first (the page no longer calls it; kept for raw callers). In the
  page (SDB-502), `folders.ts`'s `addFolder` and `closeFolder` are the only ways folders
  change: from the folder menu, a recent folder, the palette, a launch, an explorer group's
  Close. Both run inside `tabPersistence.ts`'s `whileFoldersChange`, which writes the tabs
  first and sends none until the tabs on screen match the open folders again: adding puts the
  folder's kept tabs back (`restore_tabs_for_workspace(folder)`, each at its kept
  `position`), closing takes its tabs out without letting Ctrl+Shift+T reopen them. Closing
  asks only about that folder's tabs (`confirmLeaving`'s `among`). `confirmLeaving` (quitting,
  a folder closing, a connection window closing) also lists diagram tabs whose `diagramModified`
  is set, in their own words: diagram tabs are not restored, so their arrangement would be lost
  (SDB-521); closing the tab itself asks through `closeTabs`. The store's `openFolders`
  is refreshed with the connections (`refreshConnections`). The explorer groups by folder only
  with two or more open; a connection's folder-tree keys and drops carry its scope (its
  folder's root, `""` for personal: `scopeOf`, `data-drop-scope`), so it moves only among its
  own folder's folders. `folderNames.ts` (pure, tested) names folders and, where two share a
  name, connections in pickers (`useConnectionName`). `SaveInChoices.tsx` is the folder choice
  of the add and import forms. Adding or closing
  a folder is a switch of `AppState::folder` (SDB-377), so a connection started before lands
  nowhere. The open folders are remembered in `desktop-open-folders.json` and opened again at
  start (a launch that names a folder opens that one); `desktop-last-workspace.txt` is read
  once, to migrate. The unit tests of `open_folders.rs` pin the limit, the roots, the order,
  what is remembered and what a reload may replace. Tabs (SDB-501): the page sends the whole
  window with `save_tabs`, each tab with its connection's folder (`OpenTabItem::folder`), and
  the core keeps each under that folder or the window's key (`tab_scope`, `window_sets`);
  `restore_tabs_for_workspace` restores every open folder's and the window's, in the window's
  order. So a tab on a personal connection, or none, stays across a change of folder, and the
  page never names a folder key itself. History and saved queries list every open folder's
  (`library.rs`'s `open_scopes`). Every command that takes a connection finds it with
  `AppState::connection_config` (SDB-502): the configuration of the open folder its identity
  names (the shown one for a personal connection), then `connection_in`; never
  `connection_in(&state.config())`, which only knows the shown folder. Where a new or imported
  repository connection goes is `folder_config(repository)` (`add_connection`'s and the
  import's `repository`, the shown folder when none). The add / edit form reads the same folder
  (SDB-529, ADR-075 point 4): `AddConnection.tsx`'s `formFolder` (the edited connection's, the
  one chosen in "Save in", null for a personal one) goes as
  `repository` to `list_tunnels`, `list_connection_types`, `draft_tls_warning`,
  `connection_name_check` and a new connection's `test_connection`, which find it with `form_config` (`folder_config`) and test
  with `resolve_form_draft` (`with_open_folders`, as connecting). A personal connection's
  pickers (`personal: true` to `list_tunnels` and `list_connection_types`, SDB-659) list what
  connecting would use with every open folder: `personal_connection_profiles` (`folders.rs`,
  the resolver's own lookup: personal ones, then each profile exactly one open folder has) and
  `ConnectionTypes::load_open`; never a list of its own. A profile or type the newly
  chosen folder lacks is taken off and named in the form (`DroppedChoice`, `data-dropped`),
  never kept or turned into a label; the Kubernetes trust question and `trusted` are that
  folder's. The profile editor (`TunnelEditor`, `TunnelEditorMode.repository`) and every one of
  its commands (`tunnel_draft`, `test_tunnel`, `add_tunnel`, `update_tunnel`, `delete_tunnel`,
  the key passphrase commands, `KubeEditor::Profile`) take the open folder whose profile it is
  (`TunnelItem::repository`, `NetworkProfileItem::repository`; null: the shown folder) and
  work in `folder_config(repository)`, never `state.config()`, so that folder's trust and
  paths apply (SDB-659); Settings → Network lists every open folder's profiles
  (`network_profile_items`). Tests: `several_folders.rs`'s
  `several_folders_a_new_connection_draft_reads_only_the_folder_it_goes_into` and
  `several_folders_a_personal_connection_is_offered_the_profiles_connecting_would_use`,
  `lib.rs`'s `the_connection_form_reads_the_folder_chosen_in_save_in` and
  `another_open_folders_profiles_are_edited_in_that_folder` (Linux CI only), and the smoke's
  "several folders open" step. `list_connections` lists every open
  folder's connections and the personal ones once (`listed_connections`), each with its own
  folder's types, and a connection's sessions are told apart by folder as well as id. An
  "untrusted" outcome (`ConnectOutcome`, `ConnectionTestOutcome`, `EditorAccessOutcome`) names
  the folder it is about (`root`), which the page trusts: not always the shown one.
- The add / edit form's name (ADR-116, SDB-697): `nameTyped` turns on at the first edit of the
  field (typed, deleted or pasted, never reset), and from then on the pattern
  (`suggest_connection_name`) only sets the placeholder (`nameSuggestion`), never the value, so an
  emptied name stays empty; an edited connection never asks the pattern. A name in use comes
  from the core's `connection_name_check` (debounced, answer `ConnectionNameCheckItem`), kept
  with the inputs it was asked for (`nameCheckKey`) so an answer about an older name is never
  shown; the form never compares names. It shows under the field (`.field-error`, `role="alert"`,
  `aria-invalid` and `aria-describedby` on the input, whose name comes from its label alone
  through `labelId`) and disables Save. Smoke: the "name pattern" step.
- The editor's run reads a script's variables and client commands through the core before
  anything else (ADR-078, SDB-467 and SDB-468): `EditorTab.tsx`'s `withVariables` asks
  `script_variables` which values are missing (`missing_variables`) and then `resolve_script`,
  whose text is what runs and what the guard (`script_risks`, then `check_run`) reads. Both take
  the tab's file (`tab.file.path`, `null` for a console); `script_tree` (`lib.rs`) makes its
  `ScriptTree` from the open folders (`OpenFolders::paths`), and the reading runs on a blocking
  thread because `@include` reads files. Its `@echo` lines and included files' names travel in
  the run's options (`RunOptionsItem::echoes`) and come back as `ScriptEvent::Echo`,
  `ScriptEvent::Included` and `ScriptEvent::SetHoldsSemicolon` (a notice, SDB-668) when the run
  reaches each (`start_script`, through
  `spelaion_core::with_echoes`); the files it read travel as `RunOptionsItem::files`, and
  `start_script` refuses the run with `check_included_files` when one changed after the guard's
  question. The statements' origins stay in the page for the run: the risk dialog and a failed
  statement's message name an included statement's file and line. The page never resolves a
  command, and a command line it sent unresolved is refused by the session (SDB-466). Only the
  editor's runs do this: table data, notebook cells, plans and every other run send no echoes and
  resolve nothing.
- SQL notebooks (ADR-087, SDB-36): a notebook tab is a file tab (`tab.file`, `tab.sql`) with
  `tab.notebook` (`store.ts`): `sql` is the notebook's text as the core writes it from the cells
  (`notebook_text`, `notebook.ts`'s `syncNotebookText`, after each change and before every save),
  so saving, the changed-on-disk check, the unsaved mark, closing's question and kept tabs are
  `sqlFiles.ts`'s and ADR-036's; an opened or restored notebook reads its cells from its text
  (`parse_notebook`) and is not written again until a cell changes. `.md` paths open as notebooks
  (`openFilePath`). `NotebookTab.tsx` runs a cell as the editor runs a script: `expand_notebook_cell`
  (the core's CTE expansion with the session's dialect), `script_risks` and the confirmation,
  then `run_notebook_cell` (`notebook.rs`), which is `start_script` with the cell's results key
  (`cell_results_key`), so `check_run`, the history and the run options are the editor's; never
  run a cell's text any other way. Each cell's results are freed with the tab (`close_editor`
  frees its cells' keys too) or when the cell goes (`release_notebook_cell`). Markdown is drawn
  from `notebook_markdown`'s blocks as React text; links and images are never followed or
  fetched. The HTML export (`export_notebook_html`) sends result ids and a shown chart's SVG,
  never rows. A command that acts on an editor tab excludes notebooks (`editorTab` in
  `commands.ts` and the other kind checks); `fileTab` is the editor's or a notebook's.
- The frontend build checks token use in `styles.css` and the canvas code with
  `scripts/check-ui-tokens.mjs`. Its counted baseline records existing declarations; remove
  each fixed occurrence from `scripts/ui-tokens-baseline.json` in the same change.
  `node scripts/check-ui-tokens.mjs --print-baseline` prints the current counts for comparison.
  Its only `!important` exemption is `[hidden] { display: none !important }`.
  Pull request CI compares the counts with the base commit so an entry can only decrease.
  `scripts/contrast.test.mjs` checks text, icon and focus token pairs in both themes, the
  grid's translucent highlights blended over its rows, the soft selection (`--accent-soft`)
  blended over each surface a selected item sits on, and each one-color engine mark's
  `light` and `dark` color from `src/assets/engines/marks.json` at 3:1 on the surfaces marks
  are drawn on (ADR-099; the rule is in that folder's README). `EngineIcon` draws those marks as
  a CSS mask (`.engine-mark`, a `span`); a multicolored file (`colored`, ADR-103) replaces the
  mask by CSS in the themes it lists (`.engine-mark-file-light`/`-dark`). An
  engine in `without` (Oracle among them, ADR-105: its wordmark cannot be read at 18px) gets
  the database or folder `Icon`; `engine-marks.test.mjs` caps that list and fails on a file of
  `src/assets/engines/` that no engine shows.
- Selection is a soft fill, never an edge or a shadow (ADR-099): a selected or active item gets
  `--accent-soft` and `--radius-md`, inset from its region's edges by a margin (with the padding
  reduced by as much, so its content does not move), and hover stays `--hover`. A new list,
  tree or side panel follows that rule; a new surface under it gets a pair in the soft-selection
  test. Editor tabs are chips (`.tab` reserves a transparent border; `.tab.active` fills it with
  `--line`). The split's focused pane keeps its accent edge: it is focus, not selection.
- The grid's canvas reads its colors and fonts through `currentGridTheme()` in
  `ResultGrid.tsx`: one computed style per theme and device pixel ratio, cached under that key,
  never one per frame. A new color or font the canvas draws with goes into that object, read
  from a token defined in both themes.
- The result tabs (`ResultTabs.tsx`) are a segmented control (ADR-099): the name stays alone in
  `.result-tab-name` (the smoke test matches it exactly) and the count goes in
  `.result-tab-count`; the active segment is `.result-tab-item.active` (the name and its close
  button) or `.messages-tab.active`. Each fact of a run is said once (SDB-591): the count is
  `rowCountText` (`resultEnd.ts`: rows, "1 of 3 rows" when filtered, "(loading)"), and
  `.result-run-meta` (time and connection) is drawn only once the run has ended; `Results` puts
  the rows and the time in its `.statusline` only in `objectLayout` (the rows only when no result
  picker is drawn), so a SQL tab's status line holds the partial words, the summary and the error.
  The smoke tests wait for a run's end through `ROWS` and `RUN_TIME` in `e2e/cdpPage.mjs`
  (`rowCount` in `smoke-linux.mjs`), never on `.statusline` text for rows or time; a change to
  where those facts show changes those selectors. The grid outlines the active cell after its lines are drawn,
  so no separator covers the accent.
- The result's side panel (SDB-633): `.result-side-actions` in `ResultGrid.tsx` holds one
  button, "Cell value panel", which closes the panel or opens it through `openCellViewer`
  (always `viewerMode` "cell", as Enter does). Only an action that names a view sets another
  mode: the cell menu's Show references and Selection numbers (`openCalc`), a header's Group by
  this column and a header dropped on `.group-panel` (`openGroup`), and the panel's tabs. The
  tabs are `ViewerModes` (`CellViewer.tsx`), drawn by every view (`CellViewer`, its no-selection
  placeholder in `ResultGrid`, `ReferencesPanel`, `CalcPanel`, `GroupPanel`) in
  `.cell-viewer-controls`, from the one `viewerModes` list; they are toggle buttons with
  `.segment-control.viewer-tabs` classes, which the smoke test finds by role "button" in the
  "View" group (`showSideView`, `referencesOffered` in `e2e/smoke.mjs`). The Cell view's value
  toolbar is `.cell-viewer-toolbar`: the type's switches (or `.cell-viewer-label`) and
  `.cell-viewer-actions`, whose icon buttons keep the accessible names "Wrap text", "Copy value"
  and "Save to file…" the smoke tests click. The "cell viewer" smoke step checks the panel
  reopens on Cell and that its header neither overlaps nor clips at its narrowest width.
- A table data tab is the object tab archetype (ADR-100, point 2): `EditorTab` draws it without
  the connection row, as one `.object-panel` whose children are, in order, `.object-bar` (logo,
  connection, type badge, `schema.object`, the tab's status and chips, and `.object-tools`),
  `.table-bar` (`TableDataBar`: WHERE, ORDER BY, Apply) and the
  `.results-pane`. `Results` takes `objectLayout`: it draws no result tabs, portals its
  `.result-tools` into `.object-tools`, and ends with `.object-status` (`TablePager` at the left;
  `.object-status-end` at the right: `TableEditability`, the short label of `editabilityStatus`
  with its full text as tooltip and `aria-describedby`, then the `.statusline` with the rows and
  the time). The smoke test checks that line is one bar high at its window size (SDB-614).
  `Results` draws `.object-edit-row` itself, between the grid and `.object-status` (ADR-108; the
  tab gives it `objectLayout.editRow`: the ref, and the height to hold). `ResultGrid` portals the
  row edit bar into it (`editBarTarget`) only when the
  core says the rows can be edited, so the row is empty and hidden otherwise; while a page or a
  refresh loads (the grid unmounts), `EditorTab` keeps the row at the bar's last measured height
  (`.holding`, SDB-613), which decides nothing about editability, and `Results` draws the run's
  `ResultRunProgress` inside `.result-run-overlay` (no height; the row laid over the grid's top)
  instead of above the grid (before the tab has any result, `Results` draws `.result-loading` in the middle of the
  panel instead: "Connecting…" without a run, then the same progress, `centered`); the smoke test samples the edit row's height, the pane's top and
  `.grid-scroller`'s top every frame across Next page and Refresh. The query result's bar keeps its own place and order. The smoke test reads that order and the panel's border and
  shadow, and the result's id from `.result-view[data-result]` (there is no result tab). Header
  key marks come from the core: the primary key from `describe_table` (`primaryKey` prop), the
  foreign keys from `table_keys` (`keyColumns`), drawn with `PATHS.key` and `PATHS.link`; the
  active cell's accessible text adds `results.accessiblePrimaryKey` from the same `keyMarks`
  and the foreign key's `references.accessibleKey` (SDB-612).
- The other object tabs reuse those classes (SDB-611). `ObjectSource` (`ObjectBar.tsx`) draws
  the left of every `.object-bar` (logo, connection, type badge, `.object-name` with
  `title="schema.object"`); table data, `TableDetailsView` and `ResultsWindow` all use it.
  `ResultsWindow` is a raised `.object-panel` whose children are `.object-bar`
  and `.results-pane` (whose `.object-edit-row` stays empty: `editingState` is `detached`, ADR-083);
  it passes `objectLayout` with `tabs` (`.object-result-tabs`, where `Results` portals
  `ResultTabList` only when the run holds several results, or one result beside messages that
  say more than its statement's own line, `messagesSayMore` in `scriptRun.ts`, or while the
  messages are the active view), `tools`,
  `editBar`, no pager and `editabilityStatus(detached)`. `TableDetailsView` is
  `.object-panel.object-panel-plain` (`--line`, no shadow): `.object-bar` with `.object-section`
  and its tools in `.object-tools`, then `.object-row`s (statistics and notes, the tab's state,
  the selection's index actions) and `.table-details-scroll` last. The smoke test reads both
  panels' order, border and shadow (`sdb-611-*` screenshots) and finds a details tab's object by
  `.object-name[title="main.orders"]`.
- `ErDiagramView`, `NotebookTab` and `ProcessMonitor` are plain object panels too (SDB-615), each
  inside its `.object-panels` root (`.er-view`, `.notebook-tab`, `.process-monitor`, whose
  classes the smoke test and the code still use). `ObjectSource` takes `picker` (a notebook's
  connection `<select>`, drawn in place of `.object-connection`) and leaves out `name` when the
  connection is the object (the monitor: `.object-source-only`, its name at 600); its logo is
  the connection's `engineMark` with `engine` as the fallback, as the explorer draws it. The ER
  diagram's children: `.object-bar` (`.object-tools.er-toolbar`, the toolbar "Diagram"),
  `.er-options` (the toolbar "Diagram options"), `.er-status` (hidden while empty), the problem
  and Reconnect `.object-row`s, `.er-canvas` last. A notebook's: `.object-bar`
  (`.object-tools.notebook-actions`, "Notebook tools"), `.object-row`s for the notice, the
  restore notes, the file's problem and `.notebook-summary`, `.notebook-cells` last. The
  monitor's: `.object-bar` (the `Segmented` views, `.object-tools.process-tools`, "Process
  monitor tools", only off the dashboard), the view's `.process-toolbar`, the problem and
  limited-visibility `.object-row`s, then what the view draws (`LockView` and `SettingsView` in
  `ServerObservation.tsx` return their filter bar, `.process-content` and `.process-footer`;
  `ServerDashboard` is `.dashboard`, its status and failure `.object-row`s). Notices in these
  panels are rows, never `.banner`s. The smoke test's `assertPlainObjectPanel` checks each one's
  border, radius, shadow, first and last child and the absence of banners, and finds the
  monitor's connection by `.object-bar .object-connection`.
- Dialogs are drawn by `DialogFrame.tsx` (ADR-100, point 4): `DialogFrame` (title,
  `description`, `onClose`, `closeDisabled`, `footer`, `onKeyDown`, the body as children),
  `DialogFooter` (`secondary` at the left, the actions in `.modal-actions` at the right) and
  `DialogGroup`. The frame only draws: a dialog keeps its own Escape, focus and phases, and
  `onClose` is what its Escape does. The close button ("Close dialog") is the last element of the
  dialog, so `modalFocus.ts` still focuses what it did, and a smoke selector for a footer button
  named "Close" needs `exact: true`. A few exclusive options are `Segmented.tsx` (a radio group,
  `.segment-control`), drawn like the result tabs; it is the only segmented control (SDB-605
  moved the chart's kind, the process monitor's views, the ER diagram's columns and the search's
  mode onto it and removed the old bordered `.segmented`). The smoke test reaches each with
  `getByRole("radio", { name })` inside its `radiogroup`, and checks the arrows and Home on the
  ER diagram's columns and the monitor's views. The export dialog's format is that control for
  CSV, Excel, JSON and SQL plus "Other" with a select of the rest (`COMMON_FORMATS`); the smoke
  test picks it with `chooseExportFormat` and reads it with `exportFormat`. A form dialog keeps
  its `<form>` in the body (`.dialog-form`, with an id from `useId`) and the footer's submit
  button points at it with `form`; a step dialog (Import, Copy to another connection) builds
  its footer per step with an exhaustive `switch`. A confirmation over a dialog (restore, run a
  file) is a sibling `DialogFrame` after it. A dialog's own class sets only its width (and its
  body's gap through `.x .dialog-body`): padding, gap or overflow on `.modal.x` would undo the
  frame's. `onBackdropClick` closes on a press outside the dialog (OpenObjectDialog), and
  `describedBy` names a live part of the body as the description (ShortcutSettings' state,
  TheirPlugins' add warning). Only the wizards (AddConnection, TunnelEditor, Settings) and the
  command palette keep their own layout.
- User guide (ADR-114): a change to what a user sees in the app (a screen, a dialog, a menu, a shortcut, a setting) updates the matching page of `docs/guide/` in the same pull request; `docs/guide/README.md` says which page covers what. A new shortcut also goes into `docs/ui-guidelines.md`. When no page applies, the pull request says why.
