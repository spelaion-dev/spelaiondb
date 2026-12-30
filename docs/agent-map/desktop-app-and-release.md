# Desktop: the app and its release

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
  count. The explorer's "Recent connections" section (SDB-708, `RecentSection` in `Sidebar.tsx`)
  lists the same ones, `explorer.recentConnections` of them, narrowed by the explorer's filters;
  its rows are not `ConnectionNode`s, so nothing is expanded twice. The core's commands that
  change the list emit `RecentConnectionsChanged`, which the section reads it again on. The user can change a command's keys (SDB-447, ADR-064): read a command's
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
  or decided from them.
  The functions it suggests are the core's (`suggested_functions.rs`, SDB-753), read once per
  engine (`suggestedFunctions.ts`), never CodeMirror's `builtin` words: on MySQL and SQLite those
  are commands of the console. They come from the agents' lists (ADR-072), plus what a parser
  reads as syntax (`CAST`); PostgreSQL has a shorter list of its own, without the functions behind
  operators and types, made by `scripts/suggested-functions-postgres.sh` after the agents' one.
  DuckDB and Oracle have no agents' list: theirs are made from each engine's catalog by
  `scripts/suggested-functions-duckdb.sh` and `scripts/suggested-functions-oracle.sh`, and
  `tests/session_duckdb.rs` and `tests/oracle.rs` check every name against the engine, so a
  plugin or server that drops one fails there: run the script again.
  Changing what is suggested never changes what an agent may call. `completeSql` offers them only
  where a value can start (`valueFollows`) and never for a finished keyword, because Enter accepts
  the first suggestion: `x IS null` must not become `NULLIF`, nor a new column's name in a `CREATE
  TABLE` a function. Smoke test against the real app:
  `node apps/desktop/e2e/smoke.mjs` (after building the app and the CLI in one command, so
  nothing is built twice: `npx tauri build --no-bundle -- -p spelaion-desktop -p
  spelaion-cli -p spelaion-plugin-fetch --features spelaion-desktop/e2e`; a release build on
  16 GB needs `CARGO_BUILD_JOBS=3`, see `CONTRIBUTING.md`).
  Its steps wait on what the app shows (an element or attribute, the grid's announcement of
  the selected cell as `firstCellShows` reads it, `settledBox` for a place to click,
  `twoFrames` before checking that something did not happen), not on a fixed
  `waitForTimeout`, which stays only where nothing observable says the moment has come
  (SDB-654). The editor's list of suggestions is on screen before it takes Tab, Enter or the
  arrows: wait as the "editor suggestions" step does (SDB-776).
  A step about who gets which password needs no `testing/docker`: `e2e/fakePostgres.mjs` is a
  PostgreSQL that asks for a password, keeps every login it was sent and lists its databases
  (SDB-853).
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
  its own checkout's folders and stops only an app that opened its own `examples\demo`. What a
  run makes on testing/docker's servers carries its suffix (SDB-664): `own("<name>")` gives
  `<name>_r<pid in base 36, 7 wide>`; the fixed width keeps one run's name from being the start
  of another's, since steps find rows by the text they contain. A new step that creates
  anything on a shared server names it with `own()` (MySQL tables several steps read are
  module-level constants), finds it by that name rather than by "the first row" or a count, and
  leaves its drop to `e2e/run-objects.mjs`, which `smoke.mjs`'s last `finally` calls after the
  app has closed: on the SQL servers it drops whatever the catalogs list with the suffix, on the
  others the names it knows (OrientDB's class, Couchbase's key, SurrealDB's table and database,
  the Firestore emulator's project), so a step that adds an object of a new kind there adds it
  there too. Still shared: `examples/demo` within one checkout, and the fixtures the servers
  start with, which the steps only read.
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
  macOS's menu bar is Tauri's default with our own Quit (`mac_menu.rs`, SDB-823), which asks what
  the main window's close button asks (`ask_to_quit`); Tauri's calls `terminate:` and ends at once,
  as the Dock's Quit and the system turning off still do. ⌘Q again before the page answered does
  nothing (SDB-830): only the close button's second press ends an app whose page is frozen. No pull
  request's CI builds the app on macOS: the file's rule is tested on every system, but try a change
  to the menu itself on a Mac.
  Automatic updates (ADR-021): `src-tauri/src/update.rs` (Tauri's updater plugin, reading
  `latest.json` from the latest GitHub release, so releases are never pre-releases;
  `SPELAION_NO_UPDATES` switches them off, as the smoke test does). It installs only when no other
  copy of the same program runs (SDB-806): `spelaion-core::running` counts them by the program's
  path, not by personal folder, and `update::install_alone` holds quitting and shows the windows
  again when the installer does not start. Before that it waits for `InstallQuestion` (SDB-809):
  `InstallRequested` goes to the main window whichever window installs, since only its page can
  ask over every window, and `connect.ts`'s `answerInstallRequest` answers with `update_answer`
  through the same `mayEnd` as quitting. `endQuestions.ts` asks one question at a time, so an
  update waits while quitting is asked about, and has the tabs written before a yes: on Windows the
  installer ends the app without `RunEvent::Exit`, so `update_check` also writes them in the
  plugin's `on_before_exit`; that write and the one of `RunEvent::Exit` wait at most 5 seconds
  (`keep_before_end`). Tabs with text that cannot be written, or not in 5
  seconds, are one more question, never a silent loss nor a wait without end (`mayLoseTabs`,
  SDB-816), also with no connection open and when the kept tabs could not be read at the start, since
  none is written over them (`tabSender.stop`, SDB-820). The start says so (`askUnreadTabs`): read them
  again, go on without them, or give them up (`tabSender.replace`). After a page that loads again with
  a full disk, the core may still hold tabs this page cannot name (`losesUnseen`). It names only the tabs
  whose text is nowhere else, a file deleted from the disk included (`tabsToLose`, `files_missing`), and
  closing a folder asks it for the folder's tabs (`mayCloseFolderTabs`). A notebook whose text cannot be made
  is asked about whatever the disk does (`mayLoseNotebooks`, SDB-824). A main page that loads again answers no (`windows::page_starts`), or the update would
  stay downloading (SDB-813), and every page says once it listens (`window_listens`, `answerAskedBefore`): the main one
  gets the question that was sent before, a connection window that loaded again with its question open
  gets it too (`AskedBeforeItem::close`), a page whose whole app failed says that it no longer listens, and a connection window that does not listen yet is closed
  without asking, since it has no text of the person's (`Windows::listens`, SDB-820). A connection window is told that it is for an update
  (`WindowCloseRequested::install`), and its question says so. With nothing at risk nothing is
  asked: the click on "Install and restart" was the yes. So work started while macOS asks for the
  administrator's password is not asked about: it is a moment, with the system's own dialog in
  front, and asking again once the program was replaced could only delay the restart. A copy that finds the lock taken keeps trying for it
  (`running.rs`'s `Count`). These tests run in CI's Linux job only.
  Update artifacts are signed only in the release workflow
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
  `scripts/release-notes.sh`, so commit subjects must read well in a changelog; it leaves out `fixup!`/`squash!` subjects and commits that only touch `docs/agent-map/`, `docs/ui-guidelines.md` or `docs/ui/`); the tag must
  match the version in `Cargo.toml` and `tauri.conf.json`. Pushing a branch `release-test/<x>`
  runs the same workflow as a rehearsal: the same installers and CLI archives, uploaded as the
  run's artifacts and checked by `scripts/check-release-plugins.sh` (each pinned plugin next to
  `spelaiondb` with its pinned hash, and, on Windows, an app and a `spelaiondb.exe` that need no
  DLL of the Visual C++ Redistributable: Tauri links that runtime into the app and
  `apps/cli/build.rs` into the CLI, SDB-803). A tag's Windows job runs the same script before
  the release is published. The rehearsal's jobs only read the repository, never name a secret and
  build without update artifacts (`tauri.rehearsal.conf.json`); only the tagged jobs have
  `contents: write`. Pushing such a branch is a maintainer's step, never an agent's.
- `docs/code-signing-policy.md` (ADR-063, SignPath Foundation's terms) lists what is signed,
  who builds and approves, and every system the app contacts by itself. A change that makes
  the app or `spelaiondb` contact a new host, or contact one at another moment, updates its
  privacy section in the same pull request. `scripts/release-notes.sh` ends every release's
  notes with a link to it; keep that line.
