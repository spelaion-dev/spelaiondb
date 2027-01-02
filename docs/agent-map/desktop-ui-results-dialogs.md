# Desktop: styling, results, object tabs and dialogs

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
  are drawn on (ADR-099; the rule is in that folder's README). It also checks the fields' border
  (`--line-field`), muted text under `--hover`, the details of a selected item (`--fg`, one rule
  that names every such list), that only the engine cards hover with the selection's fill, and the
  explorer's focus ring and Production icon. `EngineIcon` draws those marks as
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
  the connection row, as one `.object-panel` whose children are, in order, `.object-bar`
  (`.object-lead` with the logo, connection, type badge, `schema.object`, the tab's status and
  chips, then `.object-tools`; the lead is `display: contents` except when the connection is lost,
  where it is one row; the tools can go under it, then and beside a type badge or the Read-only
  session chip, and `EditorTab` then marks the bar `.two-rows` so that a short window's bars give
  it height, SDB-797 and SDB-798),
  `.table-bar` (`TableDataBar`: WHERE, ORDER BY, Apply) and the
  `.results-pane`. `Results` takes `objectLayout`: it draws no result tabs, portals its
  `.result-tools` into `.object-tools`, and ends with `.object-status` (`TablePager` at the left;
  `.object-status-end` at the right: `TableEditability`, the short label of `editabilityStatus`
  with its full text as tooltip and `aria-describedby`, then the `.statusline` with the rows and
  the time). The smoke test checks that line is one bar high at its window size (SDB-614).
  `Results` draws `.object-edit-row` itself, between the grid and `.object-status` (ADR-108; the
  tab gives it `objectLayout.editRow`: the ref, and the height to hold). `ResultGrid` portals the
  row edit bar into it (`editBarTarget`) only when the
  core says the rows can be edited, or while edits of them are still kept (`keptEdits`, which
  `EditorTab` gives in place of `editing`: drawn, with Discard alone, SDB-884), so the row is
  empty and hidden otherwise; while a page or a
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
  `ResultsWindow` is a raised `.object-panel` whose children are `.object-bar` (`.object-lead`
  with the source and the result picker, then `.object-end` with `.object-tools` and Re-attach
  results, which goes to a second row as one, SDB-801)
  and `.results-pane` (whose `.object-edit-row` stays empty: `editingState` is `detached`, ADR-083);
  it passes `objectLayout` with `tabs` (`.object-result-tabs`, where `Results` portals
  `ResultTabList` only when the run holds several results, or one result beside messages that
  say more than its statement's own line, `messagesSayMore` in `scriptRun.ts`, or while the
  messages are the active view), `tools`,
  `editBar`, no pager and `editabilityStatus(detached)`. `TableDetailsView` is
  `.object-panel.object-panel-plain` (`--line`, no shadow): `.object-bar` with `.object-section`
  and its tools in `.object-tools`, then `.object-row`s (statistics and notes, the tab's state,
  the selection's index actions) and `.table-details-scroll` last. What an engine cannot tell
  never reads as an empty list (SDB-775): with no partitions or dependencies told, the note says
  it and there is no list or count; with no dependency listed and some kinds untracked, the body
  is `tableDetails.unrecorded`, not "No items to show.", also with no count. The smoke test reads both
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
