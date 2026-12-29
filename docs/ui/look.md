# Look: tokens, icons and motion

Part of the [Desktop UI guidelines](../ui-guidelines.md).

## Tokens

Use tokens, never literals. Outside the two token blocks, neither `styles.css` nor the canvas
code (`ResultGrid.tsx` reads the same variables) contains a color, font size, radius, shadow or
z-index literal. The exceptions are the engine logos' brand colors and the SQL syntax theme,
each in its own commented block. Nor does it use `!important`, except in the `[hidden]` rule,
which keeps a hidden element hidden whatever display its classes give it. A value that is
missing becomes a token named by its role, defined for both themes in the same change.

The result grid's canvas builds its fonts from `--font-ui` and the type scale (the header's
name at `--text-sm`, the line under it at `--text-xs`; the values at the user's size, the row
numbers never past `--text-md`) and fills its highlights with `--grid-edited`, `--grid-found`,
`--grid-found-current` and `--grid-deleted`. These are translucent, laid over the rows, and each
keeps the cell's text, plain or colored by its type, at 4.5:1 over a row and a striped row
(`contrast.test.mjs`). It reads the tokens once and again only when the theme or the interface
size changes, never per frame.

The tokens are the sizes at the normal interface size. The interface size (Settings ›
Appearance, SDB-389: 90% to 150%) draws the whole window at that scale with the webview's own
zoom, applied by the core when it is saved and before the window first shows: every CSS pixel
grows with it, tokens and any literal alike, and canvases draw at `devicePixelRatio`, which the
zoom raises (the grid repaints when it changes, `onPixelRatioChange`). So a screen scales
without code of its own, and nothing on the page computes sizes from the setting. The sizes the
user chooses (the editor's font size and line height, the results' font size) are at the normal
size and grow with the interface size; the editor's zoom (Ctrl+= / Ctrl+- / Ctrl+0) then
multiplies the editor's two. Nothing scales twice. Check a change at the largest size too: it
is the normal layout in a window two thirds as wide and as tall.

### Spacing

A 4px grid: `--space-2xs` 2px, `--space-xs` 4px, `--space-sm` 6px, `--space-md` 8px,
`--space-lg` 12px, `--space-xl` 16px, `--space-2xl` 24px, `--space-3xl` 32px. The 2px and 6px
steps are for the inside of dense controls (an icon and its label, a badge's padding). Related
things sit closer than unrelated ones: 4–8px inside a group, 12–16px between groups, 24px
between the sections of a page or dialog.

### Type

`--font-ui` is the system font (Segoe UI Variable, SF Pro, the desktop's font on Linux), with
no web fonts; `--font-code` is the monospace stack. Each size has a matching line height,
`--leading-xs` to `--leading-2xl`.

| Token | Size / line height | Used for |
|---|---|---|
| `--text-xs` | 11 / 16px | badges, captions, section labels, a grid column's type |
| `--text-sm` | 12 / 16px | secondary text, field labels, hints, metadata, the status bar |
| `--text-md` | 13 / 18px | the default: controls, menus, explorer, tabs, grid cells, SQL |
| `--text-lg` | 15 / 20px | dialog and panel titles |
| `--text-xl` | 18 / 24px | page titles, such as Settings |
| `--text-2xl` | 24 / 32px | the welcome screen's title only |

- Two weights: 400 and 600. No 500, 650, 700 or `bold`. Headings, `strong`, `b` and table headers
  get 600 from one base rule, never the browser's 700.
- Sentence case everywhere: titles, buttons, menu items, tabs and labels. Uppercase only for
  `--text-xs` section labels (600, `letter-spacing: 0.04em`); ADR-029's `PRODUCTION` badge in
  the editor's toolbar is the one other exception.
- Monospace for SQL, cell values, fingerprints and identifiers shown as code (type ids, paths
  in technical fields); proportional for names in the explorer, labels and prose.
- `font-variant-numeric: tabular-nums` for counts, durations, row numbers and sizes.
- Prose (dialog descriptions, help text) uses a 1.5 line height and lines of at most about 72
  characters.

### Color

Each role is defined for both themes:

| Role | Tokens | Rule |
|---|---|---|
| Surfaces | `--bg`, `--panel`, `--sidebar`, `--activity-bg` | flat; separate regions with a hairline or a change of surface, never both |
| Text | `--fg`, `--muted`, `--faint` | `--fg` and `--muted` reach 4.5:1 on every surface they appear on; `--faint` is for placeholders and disabled text, never for information |
| Lines | `--line`, `--line-strong`, `--line-field` | `--line` for dividers; `--line-strong` for the borders of secondary buttons and raised panels; `--line-field` for the border of every field (inputs, selects, text areas and what looks like one), 3:1 or more on panels, the side panel and pages, so where to type is seen without hovering it (SDB-739, `contrast.test.mjs`) |
| Interaction | `--hover`, `--accent`, `--accent-soft`, `--accent-text` | hover is a neutral tint; a selected row or item is `--accent-soft` with `--fg` text (its secondary text too: `--muted` and `--accent` fall under 4.5:1 on the fill); only the primary button is filled with the accent |
| Status | `--success`, `--warning`, `--danger`, `--info`, each with `-soft` and `-fg` | always beside text or an icon; `-fg` text reaches 4.5:1 on `-soft` |
| Connection types | `--tone-{neutral,green,blue,amber,red}`, each with `-soft` and `-fg` | ADR-029's fixed palette: no free colors, no stripes |
| Chart series | `--chart-1` … `--chart-8`, `--chart-other` | ADR-040's categorical palette, in fixed order (series 1 is always `--chart-1`); only for chart marks, never text, and never color alone: a legend, labels or a tooltip name every series |
| ER diagram palette | `--er-color-{gray,blue,green,amber,red,purple}`, each with `-soft` | ADR-084's named colors of a saved diagram's notes and groups: the outline and its soft fill, text on it stays `--fg`; a group always shows its name and a note its text, never color alone |
| Map | `--map-bg`, `--map-shape`, `--map-shape-fill`, `--map-hover`, `--map-point-ring` | ADR-045's map: the plain background, the shapes, the hovered shape (its row is also written as text) and the ring that keeps points visible over tiles |

- One accent, blue. Red is for destructive actions, errors and Production; amber for pending
  or risky states; green for connected and completed. Never use a status color as decoration.
- In the dark theme raised surfaces are lighter than the base, text is off-white rather than
  pure white, and the accent and tones are lighter variants, each rechecked for contrast.

### Shape, depth and size

- Radius: `--radius-sm` 4px (badges, chips, checkboxes, the grid's selection), `--radius-md`
  6px (buttons, inputs, tabs, list and menu items), `--radius-panel` 8px (the editor tab's two
  panels, a full page's panels and banners) and `--radius-lg` 10px (menus, popovers, dialogs, toasts); dots and spinners are round
  (`--radius-round`). A control that sits flush in a list or bar has no radius
  (`border-radius: initial`).
- A query tab is two panels (ADR-099): the SQL editor on `--editor-bg` and the results on
  `--panel`, each with a 1px `--line` border and `--radius-panel`, on the window's `--bg` with
  `--space-sm` (6px) between them and around them (`.editor-panels` in `EditorTab`). The gap
  between them is the separator: it stays a keyboard-resizable splitter and shows the accent on
  hover and focus. Results shown in their own window leave the bar that says so in the results'
  place, as a panel. A table data tab, a table's details, a result in its own window, the ER
  diagram, a notebook and the process monitor are one panel each (below). The tab strip is a
  panel too while a tab is open (ADR-106): a 1px `--line` border, `--radius-panel` and 6px around
  it; with no tab open it draws no border or surface and keeps its size. Nothing else in the
  workspace is a card yet: the explorer, lists, menus and dialogs keep the rules below. The side
  panel and the workspace are separated by their surfaces, with no line between them. History and
  saved queries, at the right of the workspace, are a panel too; a query tab's connection row has
  no surface or line of its own and lines up with the panels.
- The results are the raised panel (ADR-099): their border is `--line-strong` instead of
  `--line` and they cast `--shadow-panel`, the only shadow in the workspace below the overlays.
- An object tab is one panel (ADR-100, point 2), drawn on table data (`.object-panel` in
  `EditorTab`), a table's or view's details (its structure, Properties, Dependencies and the
  other sections), a result in its own window, the ER diagram, a notebook and the process
  monitor's views: below the tab strip with `--space-sm` (6px) around it and `--radius-panel`.
  Which panel each one is:

  | View | Panel |
  |---|---|
  | Table data, a result in its own window | raised: `--line-strong`, `--shadow-panel` (its content is a result grid) |
  | A table's or view's details (Columns, Constraints, Foreign keys, References, Indexes, Triggers, Properties, Partitions, Dependencies) | plain: `--line`, no shadow (`.object-panel-plain`) |
  | The ER diagram, a notebook, the process monitor (Processes, Locks, Dashboard, Settings) | plain: `--line`, no shadow (`.object-panel-plain`) |

  It has
  no connection row of its own: its bars are rows of the panel divided by a 1px `--line`, never
  boxes, in this order. The object bar (`--bar-h`): the connection's logo (`EngineIcon`), its
  name in `--muted`, its type badge, then the schema in `--muted` and the object at 600, the
  tab's state (Connected and the version, the first thing to shorten; Reconnect when the session
  is lost; the Read-only session chip), and at the right the result's tools. The filter bar:
  WHERE and ORDER BY as fields with their labels inside in `--text-xs` uppercase (600,
  `letter-spacing: 0.04em`), the field's focus ring around label and text, then Apply. The grid.
  The row edit bar, below the grid as in a query's results (ADR-108), on `--editor-bg` with a
  `--line` above it, only when the core says the rows can be edited: Add row, Duplicate,
  Delete and Revert at the left, Undo and Redo after a divider, then at the right the pending
  count as an amber badge (`--warning-soft` and `--warning-fg`, "1 pending change", with what
  each change is in its tooltip; "No pending changes" in `--muted` when there is none), Discard
  and Save changes (primary). The status line: the pages at the left (first, previous,
  the page's number, "rows 1–500 of 12,480", next, last, then rows per page, Count and Load every
  row…), and at the right how the rows can be edited, the rows and the time, on one line at
  1280×800 (SDB-614): the editability is a short label ("Editable", "Read-only", "Checking…")
  whose tooltip and accessible description are the core's whole answer ("Editable: changes are
  saved by the primary key", or "Read-only:" and the core's reason). Only in a window too
  narrow for both does the right part go under the pages, still at the right. Where the pages
  themselves do not fit, the rows per page, Count and Load every row… are in a menu beside them
  (SDB-736). In a window shorter than 560px (150 % in the smallest window) every bar stays on one
  line, the row edit bar's buttons are their icons with their names in the tooltips, and at least
  five rows are seen (SDB-737); a table data tab's object bar may take a second row (SDB-797,
  SDB-798), and then every bar's controls are `--control-sm`. In a window shorter than 600px, the
  row edit bar's buttons are their icons in a tab narrower than 400px too. While the next
  page or a refresh loads, the row edit bar's row keeps its height, so the grid does not move
  (SDB-613); whether the bar comes back is still the core's answer.
- A result in its own window (ADR-083) is the same raised panel filling the window: its object bar
  holds the connection's logo, name and type badge, then where the results come from ("Results of
  Query 1") at 600, the result picker (the result tabs' segmented control) only when the run holds
  several results or messages beside one (a notice, an echo, an error or a script's summary; not
  the "Statement 1: 3 rows" line every statement adds, which the rows already say), the
  result's tools, and Re-attach results at the right
  end; these two may take a second row together (SDB-801). Its row edit row is never drawn: its
  grid is read-only, and its status line says so
  before the rows and the time, with the short "Read-only" label whose tooltip and accessible
  description are the whole sentence ("Read-only here: edit the rows in the tab"). A paged query's pages stay
  under its grid.
- A table's details tab is the plain panel. Its object bar holds the connection's logo, name and
  type badge, `schema.object`, then the section's name (Columns, Properties…) at 600 after a
  `--line` divider, and at the right its tools: the count in `--muted`, Add… (primary), Edit
  columns… or Edit comment…, and Refresh. Below it, rows divided by a `--line` (`.object-row`,
  `--text-sm` in `--muted`): what the catalog says of the table (its size, index size and row
  estimate) with the section's notes, then the tab's state (an error, Reconnect, Loading…) and the
  actions on the chosen columns, each only when it has something; then the list, filling the
  rest of the panel without a border of its own.
- The ER diagram is the plain panel. Its object bar holds the connection's logo, name and type
  badge, the diagram's name at 600 (a saved diagram's, or "orders · ER diagram"), and at the
  right its tools: Refresh, Export, Save (primary) and its menu. Below it, the options row (the
  columns shown, Types, Comments, Add note, and the zoom at the right: zoom out, the percentage,
  zoom in, fit to screen), then the status row (the tables and relations, Unsaved changes and
  the diagram's notes, in `--muted` with a warning in `--warning-fg`), then a row for each
  problem (in `--danger`) and for Reconnect or Refresh after a reconnect, only when there is
  one; then the canvas, on `--bg`, filling the rest.
- A notebook is the plain panel. Its object bar holds the connection's logo, then its connection
  picker in place of the name (a notebook's connection can be changed), its type badge, the
  notebook's name at 600 (its tab's name), the database and schema pickers as an editor tab's
  toolbar has them (only for an engine that has them), the session's state (Reconnect when
  lost) and the transaction controls, and at the right its tools: Running cell_2… while Run
  all goes, Run all (primary; Cancel run while it goes), + SQL, + Markdown, Variables… and
  Export as HTML…. Below it, a row for each notice (the export's, the restore notes, a file it
  cannot read or write, Run all's summary with Dismiss), each only when it has something and
  never a banner; then the cells, on `--bg`, filling the rest.
- The process monitor is the plain panel, beside its connection list. Its object bar holds the
  connection's logo and type badge with its name at 600 (the connection is what it shows),
  then the views (Processes, Locks, Dashboard, Settings: the segmented control), and at the
  right the view's tools: when it last read, Auto refresh and Refresh (none on the dashboard,
  whose sampler is the core's). Below it, the view's filter bar (`--bar-h`: the search and its
  filters), a row for a problem (with Retry) and for the server's limited visibility, then the
  list with its details at the right, and its status line (the counts and what the list can
  see). The dashboard's sampling status and its failure are rows too, above its charts.
- The rest of the workspace is flat. Only layers above it cast a shadow: `--shadow-popover` for
  menus, popovers, tooltips and autocompletion, and `--shadow-dialog` for dialogs, with
  `--backdrop` behind modal ones; the history laid over the editor in a narrow window has
  `--shadow-panel-overlay`. Inside a bar, the one other shadow is `--shadow-segment`, which
  lifts the active segment of a segmented control (the result tabs, a dialog's `Segmented`) off
  its track. Cards and
  buttons have no shadow, and no selection is an accent edge.
- Selection is a soft fill (ADR-099): a selected row or item (the explorer's rows, the activity
  bar's open panel, the processes' connections, the Settings sections, the Tasks list, the cell
  panel's picked column, the result side actions, menus and pickers) is `--accent-soft` with
  `--radius-md`, inset 2–6px from its region's edges so the fill never touches them, and its
  text is `--fg`. A toggle that is on uses the same fill: one with text ("Aa", Match case in
  the grid's find) draws it in `--fg`, since `--accent` on the fill is under 4.5:1; an icon-only
  one (the explorer's header toggles, Run options, chart, transpose) may keep `--accent`, at
  3:1 or more (SDB-610, checked by `contrast.test.mjs`). Hover is `--hover`, never the
  selection's fill; the engine cards of the "Add connection" picker, whose border turns to the
  accent too, are the one exception. The muted details of a selected item (a shortcut, a schema)
  are `--fg` on the fill: a new list joins that rule in `styles.css` (SDB-738). Keyboard focus stays the
  accent outline (see Accessibility): it is not selection. The one accent edge left is the
  focused pane of a split (SDB-30), which marks where the keyboard goes, not a selection.
- Heights: `--control-sm` 24px (icon buttons in toolbars, inline controls), `--control-md`
  28px (buttons, inputs and selects) and `--control-lg` 32px (welcome and empty-state
  actions). Rows in lists, trees and menus are `--row-h` (26px); result grid rows are 24px to
  display more data with 12px text. Bars (the tab strip and the editor's and the
  results' toolbars) are `--bar-h` (36px).
- Stacking order, lowest first: `--z-sticky`, `--z-resizer` (the sidebar's separator over the
  editor's edge) and `--z-panel-overlay` (the history over the editor in a narrow window),
  `--z-grid-overlay` (the cell editor and the grid's notices), `--z-dropdown`, `--z-submenu` (a
  menu opened from another menu) and `--z-grid-find` (the grid's find and jump boxes),
  `--z-wizard` (the connection form, under the questions it opens), `--z-dialog`,
  `--z-approval` (an agent's write waiting for approval, ADR-071), `--z-popover`
  (a menu opened from a dialog shows above it), `--z-toast` and `--z-drag` (what is dragged
  under the pointer).

### Icons

- One outline set for the whole app: Lucide (`lucide-react`, ISC license) at 16px, 20px in the
  activity bar, in `currentColor`, centered in a square target of at least 24px. Its stroke is
  lighter than Lucide's default: 1.6 on the 24px grid, with round caps and joins (ADR-099), set
  once as `ICON_STROKE` in `components/Icons.tsx`; nothing sets an icon's stroke by hand. An
  icon Lucide lacks, or one drawn on a canvas (the result grid's sort arrows, and the key and
  link of its key columns),
  is drawn on the same 24px grid with that same stroke.
- A query tab's icon is a document with code (`file-code`), not a terminal prompt; the MCP
  page's, in the activity bar, is a plug (`plug`), not a chip.
- No text characters as icons (`+`, `×`, `⋯`, `▸`, `▾`): their size and weight change with
  the font and the system.
- Engine logos keep their brand colors; nothing else in the interface is multicolored. A
  multicolored logo is drawn as its file only in a theme where its edge reaches 3:1 (ADR-103:
  PostgreSQL in the light theme); otherwise its source's one-color version shows. A
  one-color logo is its file's shape as a mask, painted in its brand color, or in the shade
  (light theme) or tint (dark theme) of it that reaches 3:1 against `--sidebar`, `--panel`,
  `--bg` and `--accent-soft` over them (ADR-099); the values live in
  `src/assets/engines/marks.json` and `contrast.test.mjs` checks them (the rule is in
  `src/assets/engines/README.md`). An engine whose only mark cannot be read at 18px (Oracle's
  wordmark) shows the interface's database icon, as an engine without a mark does (ADR-105);
  a mark is never cropped or redrawn to fit.
- An icon without visible text has an accessible name and a tooltip with its name and
  shortcut.
- Every icon goes through `Icon` (`components/Icons.tsx`), by a name that says what it means
  there (`refresh`, `plan`), never an import from `lucide-react` in a component: the set, its
  size and its stroke stay in one place, and only the icons listed there reach the bundle. A
  toggle that is on may fill its icon (`filled`, a default's star); nothing else is filled.

### Motion

`--duration-fast` (120ms) for hover, press and color changes; `--duration-overlay` (180ms) for
an overlay appearing (opacity, and a move of at most 4px); always with `--ease-out`. Never
animate data, the grid, layout changes or anything while the user types. The one exception is
what the user moves by hand in the explorer (SDB-717): the lifted row settles where it was let
go, and the rows around it slide to their new places, once, in `--duration-overlay`, with
`transform` only. Under `prefers-reduced-motion` only opacity changes remain (a dragged row still
follows the pointer, and lands at once). A spinner appears only after 300ms.
