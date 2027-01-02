# Workspace and data

Part of the [Desktop UI guidelines](../ui-guidelines.md).

## Workspace and data

- Keep the workspace identity readable separately from explorer tools. Long names and paths
  may truncate in compact regions, but provide a way to inspect the full value.
- In results, separate row operations from saving or discarding pending changes. Make pending
  changes visible and say when edits are not yet written. Preserve the core's confirmation,
  transaction and read-only rules.
- Keep a tab's transaction mode and its driver-reported transaction state visible, and make
  Commit, Rollback and the consequences of closing an open transaction clear (ADR-031). Never
  infer transaction state or decide its safeguards in the UI. When the core warns that an idle
  transaction is rolled back soon (ADR-081), the TX badge says when ("TX idle · rolls back at
  …", soft danger) with Commit and Rollback beside it; the rollback itself is said once in a
  dismissible banner of the tab, with how many statements were undone.
- Commit and Rollback are whole and in sight at every window size, whatever else the row holds
  (SDB-789). A query tab's connection row gives way around them: the connection's version is the
  first thing to shorten, then the connection, database and schema pickers, and what still does
  not fit goes to a second row. A notebook's object bar wraps the same way, and Commit and
  Rollback move together.
- Reconnect, when the connection is lost, and a notebook's tools are whole and in sight at every
  window size too (SDB-793): what the lost state says wraps onto more lines, and the tools go to
  another row of the object bar.
- A table data tab whose connection is lost keeps its result's tools (Refresh, the filter,
  Export…, chart, transpose) whole and apart from one another beside Reconnect (SDB-797): where
  the object bar has no room for all of it, the tools go to a second row. In a narrower tab the
  names are cut first, then what the state says, whose tooltip has all of it.
- With the connection on they are whole and apart at every window size too (SDB-798): the state is
  cut first, then the filter narrows, then the names are cut. The connection's type badge and the
  Read-only session chip are never cut: where not even the least of the rest fits beside them, the
  tools go to a second row.
- In a results window the tools and Re-attach results are whole and apart too, each button's name
  on one line (SDB-801): where the least of the names and of the result picker does not fit beside
  them, both go together to a second row.
- State a filter's scope where it matters: the current table page, loaded query rows, or the
  full result. Do not imply a local result filter searches data that has not been loaded.
  Keep filtering, copying and exporting consistent with the core's view of the result.
- A cell panel must distinguish editable values from read-only values and `NULL` from an empty
  string. Make the selected column and row clear, and expose row and cell actions to keyboard
  users as well as pointer users.
- The result's side panel (SDB-633) draws its header in rows. First what it shows (in the Cell
  view the column's name, then its type · row · length in `--muted`) with Close at the right;
  then its tabs (`ViewerModes`) on a row of their own across the panel, in the segmented
  control's look, the same order and look in every view, wrapping to a second line at the
  panel's narrowest rather than clipping; the Cell view adds a third row, the value toolbar:
  the type's own switch, or the value area's name ("Value", "Edit value") in `--muted` when it
  has none, at the left, and the `--control-sm` icon buttons Wrap text (`aria-pressed`), Copy
  value (its icon a check and its tooltip "Copied" once copied, announced by a status) and Save
  to file… at the right, which never wrap or shrink. The tabs stay toggle buttons
  (`aria-pressed`), not `Segmented`'s radios: choosing one gives the focus back to the grid, so
  the arrow keys keep moving through cells.
- The results panel's header (ADR-099) holds, in this order: the result tabs as a segmented
  control (a track on `--bg` with `--radius-md`; the active result, with its close button, or
  the messages on `--panel` with `--shadow-segment`; each tab with its count, "6 rows" for a
  result, "1 of 3 rows" while a filter hides some, "500 rows (loading)" while more arrive, and
  how many messages for Messages), then the run's time and connection in `--muted` once the run
  has ended (the first thing to shorten when the bar is narrow), then the result toolbar, detach
  and maximize at the end. A narrow header shortens the time and connection, then the toolbar's
  filter and its scope note, and only then the tabs, which scroll (SDB-629). The buttons keep their
  size and never cover one another: where not even they fit, the last ones go under the first
  (SDB-736). A result tab keeps
  its menu, pin, rename (F2) and close button whatever it looks like.
- Each fact of a run shows once (SDB-591): the rows in the result tab, the time in the header.
  The status line under a SQL tab's grid says only what neither says: a partial result's words
  (SDB-367), a script's summary ("2 OK, 0 failed, 0 not run") and the error's first line. An
  object tab, which has no results header (a table's data, a result window), says the rows and
  the time in its status line; a result window whose picker is drawn leaves the rows to it.
- Hovering a time value in the grid (table data and query results) shows a tooltip with the
  date in UTC (SDB-632): "2026-11-16 20:07:16 UTC" for a timestamp with a time zone, "… (no time
  zone)" for one without (shown as it is, never converted), "… UTC (Unix time, read as seconds)"
  or "… milliseconds" for an integer in a column named like a time. It never uses the display
  time zone or this computer's, follows the user's timestamp pattern, and a masked column or a
  cell with a pending edit has none. The core converts it; the page only chooses the words.
- The row edit bar (Add row, Duplicate, Delete, Revert, Undo, Redo, Save changes, Discard) is
  drawn only on a result the core says can be edited (ADR-099, point 8): the page reads the
  core's `EditabilityItem` and decides nothing itself. A read-only result draws no edit
  controls; its line under the grid says "Read-only:" and the core's reason in words ("the
  connection is read-only", "this tab's session is read-only", "a query result that is not a
  plain SELECT of one table", "the table has no primary key, so its rows cannot be told
  apart"…). Until the core answers, the bar is drawn disabled with "Checking editability…";
  results in a window of their own say "Read-only" in their status line, with "Read-only here:
  edit the rows in the tab" in its tooltip and accessible description. The cell
  menu's edit actions keep their places and are disabled on a read-only result. On a query
  result the bar is under the grid, and the read-only line is in the grid's footer, left of the
  selection's numbers, so nothing empty sits between the grid and it; a table data tab draws the bar as a
  row of its panel above the grid and says how its rows can be edited, "Checking editability…"
  included, in its status line (see "Shape, depth and size").
- Pending edits whose rows can no longer be edited (the session was lost, or a new one did not
  read them) stay drawn, and the bar offers Discard and the count of changes, nothing else
  (SDB-884): they block a new run until they are discarded, so the way to do it is always on
  screen. "Disconnect and discard" discards them itself.
- The grid draws its header and its row number column on `--grid-header`, 1px row and column
  separators in `--grid-line`, and the active cell outlined with `--accent` over those lines.
  A column of the table's primary key shows a key before its name in the header, and a column
  of one of its foreign keys a link (ADR-100), both in `--muted`; the link is also drawn at the
  right of each of its cells, where a click opens the referenced row. The marks come from the
  core (the table's description and its keys), never from the column names, and the active
  cell's announcement says them in words: "Primary key." and the foreign key's "Foreign key:
  Ctrl+Enter opens the referenced row." (SDB-612). A cell with a pending edit is filled with
  `--grid-edited`.
- The result grid remains backed by the core and rendered as a canvas (ADR-010). Keyboard
  support alone does not make its contents accessible to screen readers: provide an accessible
  way to reach headers, values and selection when working on that area, without moving result
  data into React state.
