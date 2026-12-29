# Dialogs, errors and long operations

Part of the [Desktop UI guidelines](../ui-guidelines.md).

## Dialogs and confirmations

- **A modal dialog** asks something the work cannot go on without (a password, a server
  fingerprint, query parameters, unsaved changes, an open transaction), confirms what loses
  data or reaches others, or holds a short form (rename, filters, a new element). Large forms
  (a connection, Settings) are wizard-sized modals.
- **Inline feedback** reports the result of an action where it was taken (see the next section).
  There are no toasts, and no dialog only to say something worked.
- **A banner** (`.banner`, `role="status"` or `alert`) holds a state of a whole region until it
  is resolved or dismissed: a failed load with Retry, restored-tab notes, a window that had to
  load again and the transactions that ended (SDB-791), an update, the MCP production warning. On
  a full page it is the page's soft banner (`PageBanner`, see "Full pages").
- **A screen that fails to render** (SDB-398) shows its own panel in its place, never a blank
  window (`ScreenBoundary`: the explorer, each tab, the process monitor, the MCP page, Settings,
  and the whole app as the last resort): what failed, "Reload this screen" (primary), "Copy
  report" (the core's scrubbed report) and "Open a GitHub issue" (the empty bug report form in
  the browser, only on a click). The rest of the app keeps working.
- **A system notification** only tells that a long run finished while the app was in the
  background (opt-in, ADR-035), or that an agent's write waits for the person's approval
  (ADR-071: on by default, switched in the MCP page's Security, sent only when the window is not
  in front, with a request for attention in the taskbar or dock), never with SQL, data or error
  text. Native dialogs only choose
  files and folders, always through `dialogs.ts`: on Linux it opens GTK's chooser over the
  window, starting in the file's folder or the workspace, with the saved name's extension
  following the chosen type (`src-tauri/src/file_dialog.rs`). The one other native dialog is the
  startup error, shown when the app cannot open its window or its local store and so has no page
  to say it in (SDB-283, `src-tauri/src/startup.rs`): its text and buttons come from the core
  (`spelaion-core`'s `startup.rs`), Quit first and focused, closing it quits, and it follows the
  wording below.

A confirmation reads:

- **Title:** a question that names the action, and the target when it is short: "Delete
  connection?", "Reload orders.sql from disk?", "Close with an open transaction?".
- **Body:** what will happen and to what: the connection by name, the file, who else is
  affected ("your team will lose it too when you commit the change"), what is lost and what is
  not ("Nothing has run yet."). Show the SQL the core will run, when it gives one. A muted line
  may say how to avoid the loss ("To keep the changes, cancel and press Commit first"). Every Drop
  dialog has `DropFacts` above the SQL (SDB-742): the connection with its type's badge, the
  database, the schema and a line of what is lost with that kind of object (`dropLoss.ts`: a
  table's rows, only the definition of a view, no rows with an index).
- **Buttons:** Cancel first, the action last, named by what it does: "Close and roll back",
  "Clear the log", "Don't save" / "Save", "Run anyway". Never OK, Yes, No or Confirm. Only the
  button that loses data or cannot be undone is danger; when a run is confirmed only because
  the connection's type asks (ADR-029), its button is secondary ("Run").
- **Keyboard:** the safe choice has the focus in a destructive confirmation, so Enter by habit
  never drops or deletes; a form focuses its first field; a non-destructive choice focuses its
  primary answer. Escape is the safe choice (Cancel; Stop for a paused script).
- **Always a dialog**, never a button that changes to "Click again to delete". Closing or
  leaving never drops typed text, unsaved SQL or pending edits without one. Deleting something
  the app keeps (a saved query, a network profile, a connection type) uses `ConfirmDelete`
  (SDB-89): "Delete …?", the target by name and what is lost, the connections that use it,
  Cancel focused and the danger button named by its action. When the core would refuse (a
  profile a connection still goes through), it says why and offers only Cancel.
- **While it runs**, its buttons are disabled, the action reads "Running…" or "Deleting…" and
  Escape does nothing. If it fails, the dialog stays open with the error inside it
  (`role="alert"`) and what was typed is kept. A dialog that shows the core's script and then
  applies it uses `usePreviewThenApply`, and one that runs a job uses `useJobPhase`
  (`useDialogState.ts`), started with the job's `startJob()`; a value it loads is a `Loaded<T>` (`dialogState.ts`), never flags
  beside each other (ADR-060).
- **The approval of an agent's write** (ADR-071, `ApprovalDialog.tsx`) is the one dialog that
  opens on its own: in the main window only, one request at a time, oldest first, above every
  other dialog (`--z-approval`). Title "Approve this write by an agent?", one sentence naming the
  client "that calls itself" so; then the connection with its type's badge, the folder, the
  kind and target as the core read them, on PostgreSQL and SQL Server "Rows it would change" as
  "About N rows" (tabular) followed by "(the database's estimate from its plan, not a count)",
  never called a count and absent when the core sent none, the client and the time left (`m:ss`,
  tabular), the
  whole statement in `.approval-statement` (monospace, scrolling, never cut, left to right, every
  control, bidirectional or invisible character as a `U+202E` escape on `--warning-soft`, with a
  line counting them) and the optional note. Buttons: "Deny and make every agent read-only" at
  the left, then Deny and Approve; none is primary. The focus starts on Deny, and Approve has no
  key of its own and is never the default: an Enter or Space meant for another window denies,
  never approves. Escape and the close button put the request aside, still waiting in the
  Activity tab's "N writes waiting for your approval" panel, with the same Deny and Approve.
  When the agent stops waiting it says so ("The agent stopped waiting", "Nothing ran."), with
  Close. Names from the request (connection, client, target) are drawn on one line with the
  same escapes.
- Dialogs opened over a form (trust, password, fingerprint) take Escape first; only the topmost
  closes, and focus returns to what opened it (`modalFocus.ts`). Never decide a safeguard in
  React: dialogs show what the core decided (`check_script`, ADR-008, ADR-029).
- **The frame** (ADR-100) draws a dialog and changes none of the rules above: Escape, the focus
  and what each button does stay the dialog's, and its close button is the dialog's Escape (the
  safe choice; disabled while it runs). Export…, `ConfirmDelete` and the questions in
  `Dialogs.tsx` (password, trust, repository changes, variables, parameters, statements, risks,
  a paused script, a choice, open transactions, SSH questions) and every other dialog are on it;
  only the wizards (the connection form, the tunnel editor, Settings) and the command palette
  draw their own frame.

## Errors, empty and disabled states

Loading, empty, populated, disabled, success and error are all states to design.

- **Wording:** "Could not *action*: *detail*" (`Could not connect: …`, `Could not save
  orders.sql`), the detail as the core gave it, never reworded or dropped. Then, when it is not
  obvious, what to do: "Reconnect, then run it again: nothing is re-run on its own." The one
  detail the page words itself is a server that was not reached (`notReachedText`, SDB-790):
  the core gives the reason, the host and the port, and the operating system's own words, in
  the system's language, come last and once: "db.example:3306 was not found: check the server's
  name. The system says: …". The same for a server that the end of a tunnel could not reach
  (`beyondTunnelText`, SDB-800): both are named, and what the SSH server, the proxy, AWS SSM or
  the Kubernetes node (SDB-805) answered comes last, as it arrived: "The SSH server
  bastion.example:22 could not connect to db.internal:5432: check that host and port, as that
  server sees them. It answered: …".
- **Next to the cause:** under the field for validation; inside the dialog, above its buttons,
  for a dialog's action; in the results' Messages (with Detail, Hint and Code) and one line in
  the status line for a query; under the row (`row-note`) in the explorer; in the tab bar
  (`notice`) for an action of the tab; in a banner with Retry when a region could not load. A
  lost connection shows "Connection lost" in the tab with Reconnect.
- An error's own text (a query's in the Messages, a script's in its error dialog, a failed
  notebook cell's) is an error box (`.error-box`): `--danger-fg` on `--danger-soft`, the pair of
  the danger banner, never `--danger` on the accent's soft fill.
- Never only in a tooltip, a color or the console. An error goes away when the user changes what
  caused it or retries.
- **A result cut short** (a cancel, an error, a timeout or a lost connection after some rows,
  SDB-367) says so in the status line, in words: "Partial: cancelled after 120,000 rows". The
  calc panel, the chart and the export dialog repeat that they work on a partial result. A result
  the core no longer keeps says so where the grid is, with "Run again".
- **Disabled actions** say why when it is not obvious, in their tooltip or a note: "Apply or
  discard the pending changes first", "The connection is read-only: the SQL can only be opened
  in the editor."
- **Empty states** (`.empty`, centered, muted) say what is missing and how to get it: "Write a
  query and press Ctrl+Enter.", "No saved queries yet. Ctrl+S in an editor tab saves its SQL."
  Nothing yet and nothing matching are different texts ("No matching queries."), and loading is
  its own state ("Loading history…"), so an empty state never shows while data is coming.

## Long operations

Query runs, table pages, query counts, exports, connection tests, explorer loads and kubectl
lookups follow the same rules:

- **Start:** a status text at once ("Running…", "Refreshing…", "Loading databases…"); a spinner,
  if any, only after 300ms.
- **Progress:** what is really known, never an invented percentage: each statement's message,
  rows written and size, table 2 of 5, each step of a connection test with its time. Editor
  and table data queries show elapsed time and Cancel query in a row below the results toolbar,
  beside the running state; on a table data tab that row lies over the top of the grid instead
  of taking room, so paging and Refresh never move the grid. A table data tab that has no grid
  yet (connecting, then its first page) shows the spinner, "Connecting…" or the running state
  and Cancel query in the middle of the panel, never the "Write a query" hint. Screen readers announce status
  changes without announcing each tick.
- **Cancel:** what reaches a server or writes a file can be cancelled from where it started:
  Run becomes Cancel in the same place, an export dialog has Cancel export. The button is
  secondary, named "Cancel" plus the object where it stands alone, and asks the core
  (`cancel` for a query; `cancelJob` with the job's ticket for anything else, through
  `startJob` in `src/jobs.ts`); the UI shows what the core reports ("Query cancelled", "Export
  cancelled: no file was written."), not what it assumes.
- **Meanwhile:** the rest of the app stays usable: other tabs, the explorer, and the editor's
  text. On the busy tab, only what would conflict is disabled (Run script, Run options, the
  database picker, paging, edits); a tab that is running shows a spinner in the strip, and
  closing it asks first ("Close and cancel").
- **End:** the result appears where it started (the result tab's rows, the header's time, the
  status line's summary; an object tab's status line holds its rows and time).
  Nothing is re-run on its own after a reconnect.
