# Desktop UI guidelines

These guidelines set how SpelaionDB's desktop app looks and behaves: its look, where actions
and shortcuts go, and how dialogs, errors and long operations read. Read them before any UI
change. They apply to new work and to every part of a screen that a change touches; they do not
claim that every screen already meets them (the known gaps are Plane Backlog items). Accepted
ADRs and `AGENTS.md` take precedence.
The values live in `apps/desktop/src/styles.css`, in its `:root` and `:root[data-theme="dark"]`
blocks; this document names their roles and says how to use them.

## Direction

SpelaionDB is a database workbench, not a dashboard: people spend hours in it reading names,
SQL and data. The goal is an interface that is calm, clear, compact and current, and each of
those words is a rule:

- **Calm.** Neutral surfaces and one accent. Color only carries meaning: selection, focus, the
  primary action, status and a connection's type (ADR-029). No decorative gradients, shadows,
  cards or tinted panels.
- **Clear.** Hierarchy comes from size, weight and space, in that order, not from boxes, lines
  or color. Each surface has one obvious primary action. State is written as text, never shown
  by color alone.
- **Compact.** The explorer, the editor and the results fit together at 1280×800. Density
  comes from consistent heights and spacing, not from text smaller than 11px.
- **Quiet until needed.** Secondary actions appear on hover, focus or selection and are always
  reachable from the keyboard and the context menu. Advanced options start collapsed. Say
  things once: a connection picker that reads `Payments (sqlite, Payments)` says it twice.
- **Current.** The system font, one icon set, 6px corners, thin themed scrollbars, short
  motion, and a dark theme designed on its own terms rather than inverted.

Start every change from the user's task and its consequences. The current connection, database
or schema, selection, connection state, pending changes and primary action must be clear at a
glance. Keep frequent actions next to the work they affect and do not move established
controls for novelty: the editor's compact vertical action column stays.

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

- Two weights: 400 and 600. No 500, 650, 700 or `bold`.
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
| Lines | `--line`, `--line-strong` | `--line` for dividers; `--line-strong` for the borders of inputs, selects and secondary buttons, so a control is visible without hovering it |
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
  narrow for both does the right part go under the pages, still at the right. While the next
  page or a refresh loads, the row edit bar's row keeps its height, so the grid does not move
  (SDB-613); whether the bar comes back is still the core's answer.
- A result in its own window (ADR-083) is the same raised panel filling the window: its object bar
  holds the connection's logo, name and type badge, then where the results come from ("Results of
  Query 1") at 600, the result picker (the result tabs' segmented control) only when the run holds
  several results or messages beside one (a notice, an echo, an error or a script's summary; not
  the "Statement 1: 3 rows" line every statement adds, which the rows already say), the
  result's tools, and Re-attach results at the right
  end. Its row edit row is never drawn: its grid is read-only, and its status line says so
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
  selection's fill. Keyboard focus stays the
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
animate data, the grid, layout changes or anything while the user types. Under
`prefers-reduced-motion` only opacity changes remain. A spinner appears only after 300ms.

## Components

- **Buttons.** *Primary* (filled with the accent; at most one per dialog, page or toolbar
  region), *secondary* (the default: panel with a `--line-strong` border), *ghost* (no border:
  toolbars, icon buttons, inline actions) and *danger* (filled red; only the button that
  confirms a destructive action). A label is a verb that names the result ("Delete
  connection", "Run 3 statements"), never "OK" or "Yes", and ends with "…" (one character)
  when it opens a dialog that asks for more. A *split button* (SDB-446, the explorer's Add
  connection) keeps its main action in the button and puts the other ways to do it in a menu
  on a narrow arrow beside it (`.split-button`, `aria-haspopup="menu"`, named for what the menu
  holds: "More ways to add connections"); Enter or Down on the arrow opens the menu on its first
  item, Escape closes it back to the arrow. The two parts are one control: they touch, divided
  by a hairline (ADR-106).
- **Toolbars.** Ghost icon buttons grouped by task, groups separated by 12px or a single
  divider, never boxed. Text buttons only for the main action or where an icon would be
  ambiguous.
- **Tabs.** A tab has a dot only while it is connected (green) or connecting (amber), none
  otherwise (ADR-106). The editor's tabs are chips (ADR-099): the active one is `--panel` inside a 1px
  `--line` border with `--radius-md`, its label at 600 and its icon in the accent; the others
  have no surface (`--hover` on hover); the tab shown in the other pane of a split keeps the
  `--line` border with no surface. Every tab reserves its border, so none moves when it becomes
  active. The close button shows on the active tab and on hover or focus; `Ctrl+W` always
  closes the active tab.
- **Explorer, lists and trees.** 26px rows, a 16px icon and the name in `--text-md`. The name
  comes first: badges and metadata sit on the right and only take the room the name leaves, each
  shown whole or not at all, in order of importance, skipping one that does not fit without
  hiding a smaller one after it (never cut with an ellipsis). A type badge collapses to its dot
  when its name does not fit, and the dot always stays (the name gives way to it): the type is
  what tells environments apart. The row's tooltip says what every hidden mark says. Row actions
  show on hover, focus and selection, and are always in the context menu.
- **The explorer is one tree (ADR-099).** Connection folders are folders of the same tree as a
  schema's: the same row, chevron, folder icon, muted name, count of what they hold and
  indentation (`.connection-folder-row`); the whole row is where a dragged connection drops. With
  several folders open (ADR-075), each open folder's group title (its name in sentence case, at
  600, and its Close) stands above its tree. A connection row is its chevron, its engine logo
  with a dot on the corner only while it is connected in the explorer or a tab
  (`.connection-logo`: `--success` in a ring of `--sidebar`, none otherwise, ADR-106; the logo's
  accessible name and the row's tooltip say "Connected" or "Not connected"), its name, then its marks: the type's badge as everywhere (soft, Production's solid),
  collapsing to a dot of its tone when its name does not fit. A line at the bottom of the panel
  counts the connections ("1 connected · 5 connections"), whatever the filter shows.
- **Badges.** Soft: the tone's `-soft` background and `-fg` text, `--text-xs` at 600,
  `--radius-sm`, 2px by 6px of padding, the type's name in sentence case. Production's badge
  is the only solid one. One type badge per row at most; other flags (SSH, read-only) are
  neutral chips or icons with a tooltip.
- **Forms.** Labels above their fields in `--text-sm`; help under the field in `--muted`; an
  error under the field in red with an icon, saying what is wrong and how to fix it, keeping
  what was typed. A name another item already has is said there as it is typed, from the core's
  check, and disables Save ("A connection named “Orders” already exists here. Choose another
  name.", ADR-116); Save still checks it. A compact technical control without a visible label has an accessible name.
  Group fields with a heading and space rather than boxes: a `<fieldset>` keeps its meaning for
  assistive technology but draws no border.
- **Dialogs.** 400, 560 (a short form) or 760px wide; the connection form and other
  wizard-sized modals keep their size. A dialog has a header, a body and a footer (ADR-100,
  `DialogFrame` in `components/DialogFrame.tsx`): the header holds the title in `--text-lg`, at
  most one muted sentence of context under it (`description`) and the close button at the top
  right, which does what the dialog's Escape does and comes last in the DOM, so the control a
  dialog focuses first is never it; the body (`.dialog-body`, 24px at the sides) groups its
  fields by spacing, with a 1px `--line` between groups (`DialogGroup`: a fieldset with its
  legend when the group has a label, drawn without a box), never boxes; the footer
  (`DialogFooter`) is a bar on the quieter surface (`--editor-bg`) under a `--line`, which
  alone sets it apart while that surface equals `--panel` (ADR-102, no token of its own), with an
  optional secondary path at the left as a ghost text button ("Save as task…", ADR-089) and the
  actions at the right in `.modal-actions`, Cancel before the primary or danger action. A choice
  among a few exclusive options is the result tabs' segmented control (`Segmented`,
  `.segment-control`): a radio group whose arrows, Home and End move the choice, the chosen
  option on `--panel` with `--shadow-segment`. It is the app's one segmented control (SDB-605):
  the chart's kind, the process monitor's views, the ER diagram's columns and the search's mode
  use it too, never a bordered button row of their own (the result's side panel draws its tabs
  in its look, as toggle buttons: see the results panel below); in a toolbar row it sits on the row's
  middle line. Lists inside a dialog are rows divided by hairlines, not a card per item. A dialog
  whose fields are a form keeps the form in the body (`.dialog-form`) and its footer's submit
  button names it with `form`, so Enter still submits; a short form without a class of its own
  takes `.dialog-short` (560px). A confirmation asked over a dialog is a second `DialogFrame`
  drawn after it, not inside it.
- **Menus.** `--radius-lg`, `--shadow-popover`, 4px of padding, 26px items with a
  `--radius-md` hover, shortcuts right-aligned in `--muted`, 1px separators; destructive items
  come last, in red. Items come in groups by task, separated by a line, the most used first; the
  less used go into a submenu ("Selection ▸") at the end of their group, so a menu fits a
  720px-high window: about 20 rows at most. The arrows move within a menu, Right or Enter opens a
  submenu and its first item takes the focus, Left or Escape closes it. A context menu offers
  what a right click is expected to: the region's main action and the clipboard.
- **Empty states.** Centered in their region: an optional 24px icon in `--muted`, a one-line
  title, one sentence and at most one primary action. No illustrations. In a side panel the
  empty state sits in the bare region (`.empty`, see "Errors, empty and disabled states").
- **The welcome screen** (ADR-100, `WelcomeScreen`) is what the workspace shows with no tab
  open: a centered column about 520px wide straight on the window's `--bg`, with no panel or
  border around it (ADR-106). In order: the title
  in `--text-2xl`; one sentence; the welcome commands of the registry at `--control-lg`, New
  query first as the primary button with its shortcut inside it, then Add connection and Open
  file…; the recent connections (SDB-603: the core's list of the connections the user opened a
  session on, the newest five the explorer lists now) as one bordered list (`--line`,
  `--radius-md`), rows divided by `--line`, each the engine's logo, the name, the host (the id
  for a file database, never a connection string or a user) in `--muted`, the type's badge as
  ADR-029 draws it and when in `--muted` ("5 minutes ago", the date in its tooltip), opening a
  query on the connection on a click as the explorer's New query does; then the recent files
  (the core's list, as the file menu and the palette show it, only those still on disk) as a
  second list of the same shape, `--space-xl` below it, each a file icon, the name and the path
  in `--muted`, opening the file on a click; then one muted line of shortcuts, the registry's
  keys for the command palette and Open object by name. Every key it shows comes from the
  registry, so a changed shortcut shows there too. A list with nothing in it is not drawn. The
  column fits 1280×800; at smaller heights the lists scroll first, then the screen.
- **Full pages** (ADR-100, point 5; `components/FullPage.tsx`) are what the activity bar opens in
  place of the workspace: the MCP page and Tasks. A page fills the space beside the activity bar,
  without the explorer, on `--panel` with 24px of padding at the top and 32px at the sides
  (`.full-page`), its parts 16px apart. In order:
  - the header (`PageHeader`): the title in `--text-xl` (the page's one `h1`), one sentence in
    `--muted` of what the page is for, and at the right the page's state when it has one, as a
    status chip with its dot (`.status-chip-dot`: a ring of the chip's text color, filled with
    `.status-chip-dot-filled` while the state holds). The MCP page's is the core's
    `McpServerState` (ADR-104): "Not set up" (neutral, a ring), "Set up in 2 AI clients" or
    "Last call …" (success, filled), with a tooltip that says the app does not run the server.
    Never write that a server runs, is active or online unless the core knows it. Tasks has
    none;
  - the page's sections, when it has several (the MCP page's Configuration, Activity and
    Security), as a segmented control under the header (`Segmented` with `.page-sections`, the
    control described under **Dialogs**; the chosen option `--fg`, the others `--muted` on the
    `--bg` track), never
    underlined tabs or `--accent` text on the soft fill. A choice inside a section (the MCP
    activity's Events and Sessions) is the same control, as its panel's action;
  - a banner (`PageBanner`) for a state of the whole page: a soft fill at `--radius-panel`
    (`--warning-soft` with `--warning-fg` for a risk, as the missing `spelaiondb` command;
    `--danger-soft` with `--danger-fg` for a failure, as Tasks that could not be read), with
    its icon, its sentence and its action as a text button (Retry);
  - the content in panels (`PagePanel`): a 1px `--line` border, `--radius-panel`, no shadow, and
    a 40px header with the title (an `h2` in `--text-md` at 600) and at most one action at the
    right (Tasks' Run, the activity's views). The body has 12px of padding; a list or a table
    runs to the panel's edges, with rows divided by `--line` (`.page-list`). A list whose rows
    are selected (`.page-list-select`: the AI clients, the saved tasks) insets each row's soft
    fill 4px from the lines, and its secondary text turns `--fg` on it. A row has at most two
    buttons of its own; a state on it is a status chip (`.status-chip`: the status's `-soft`
    fill and `-fg` text, or `--muted` on `--bg` when neutral).

  Settings has the same section list at the left with the soft fill, and its section's title in
  `--text-xl` with 24px and 32px of padding, but stays the wizard-sized modal "A modal dialog"
  describes: it opens over the workspace and closes with Escape or Ctrl+W (ADR-102).
- **Scrollbars.** Thin and themed in every scrolling region, the grid included: a transparent
  track and a thumb from a token that widens on hover. Check them on WebKitGTK. One global rule
  in `styles.css` draws them from the `--scrollbar-*` tokens; a region never sets its own
  `scrollbar-width` or `scrollbar-color`, which would turn that rule off in WebView2.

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
  filter and its scope note, and only then the tabs, which scroll (SDB-629). A result tab keeps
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

## Where actions live

Each action has one home, named the same wherever it appears (menu item, tooltip, button).
Put a new action in the first place below that fits; a toolbar or hover button is a shortcut
to an action that is also in a context menu, never its only way in.

| Place | What goes there | Today |
|---|---|---|
| Editor action column | running and saving the tab's SQL | Run, named by what it will send as the core reads the cursor and selection ("Run statement", "Run selection", "Run selection…" when the selection holds several statements and the picker asks which, "Run script" with no connection; Cancel while running), Run script, Run options, Format, Save, Save as. The editor's menu (right click, the Menu key or Shift+F10, and the action column's ☰; SDB-438) repeats Run and Format and holds the rest, in groups: Run (named as here), Run in a new result tab, Explain query, and Run ▸ (Run script, Run from the cursor to the end, Variables…: the tab's and the connection's `${name}` values, and the `:name` parameters the tab remembers, SDB-383); Cut, Copy, Paste, Copy current statement, Select all; Format, Toggle line comment, Selection ▸ (block comment, upper and lower case, lines to a quoted list; select the current statement, all occurrences; fold, unfold) and Insert ▸ (the SELECT, INSERT and UPDATE snippets); Go to table, Reveal in explorer, and Go to ▸ (next and previous statement, matching bracket, the Outline of the script: a panel beside the editor, one row per statement as the core splits it, a click puts the cursor there); View ▸ (word wrap, zoom) and Session ▸ (Reconnect: a new session on request, nothing re-run; Read-only for this session, SDB-395: the barrier of a read-only connection for this tab's session, until it reconnects, shown as the Read-only session chip in the tab bar, whose click ends it). Each group and submenu is the command's `editorMenu` in `commandRegistry.ts` |
| Tab bar (connection row) | what the tab is connected to and its state | connection and database (or schema) pickers, status with Reconnect, type badge, transaction controls, the Read-only session chip; a table data tab has none: its object bar shows the connection, type badge, status with Reconnect and the chip, and what it shows is fixed |
| Results toolbar and grid | the active result and its selection | result tabs (each one's menu, on right click, the Menu key or Shift+F10: Run this result's query again, Pin / Unpin result, Rename result…, Reset name (only on a name the user gave it: the tab shows its comment's name or "Result N" again, SDB-407), Close result; a pinned tab shows a pin and no run replaces it; the active tab has a close button), Refresh (before Filter rows on table data and eligible single-statement results), filter, Export… (Save as task… beside its Export… for an export that runs again, ADR-089; CSV, Excel (XLSX: explorer tables as one workbook, a sheet each, SDB-390), TSV, JSON, NDJSON, SQL with its options and upserts for a table's export, Markdown, HTML, Parquet and Arrow; the file's name pattern and gzip under File name and compression, collapsed, SDB-391), chart (grid or chart of the result; Chart selected columns in the cell menu; the chart's own controls and Save image… above it), Transpose rows (the selected rows, or the current one, as columns: a read-only result of its own with the same copies and cell viewer; Transpose selected rows in the cell menu), Show results in a new window (SDB-30, ADR-083: the same panel over the same stored results, read-only, in a window of its own; the tab keeps its editor and one line with the run's status, Show results window and Re-attach results; the window's object bar has Re-attach results), maximize; a paged query's pages above the grid (first, previous, the page's number, next, last, Count, Load every row…: a later page loads the pages before it, the last one every row, with Cancel loading while it runs); row edits with Undo, Redo, Save changes and Discard above the grid, only on a result the core says can be edited; bulk edits of the selection in the cell menu (Set value…, Paste, Fill down, Set NULL, and under Change selected cells: trim, case, DEFAULT, a new UUID, now); copy, sort and filters in the grid's menus (every copy is the database's own text; Copy as displayed, in the cell menu's Copy submenu, copies what the grid shows and is there only while a display format shows values otherwise, SDB-385; Copy as SQL UPDATE writes one statement per selected row by the table's primary key, which the core decides as for edits and otherwise refuses with the reason in the grid's notice; Copy special… is a dialog of the delimiter, quote, row delimiter, NULL text, header and row numbers, whose choices the core keeps as the copy defaults, SDB-388); over a query result's column filters, Match all / Match any (two conditions or more) and Match case; in a table data tab's Custom filter…, Show the most frequent values, counted by the server on request to pick the value from (never a masked column's, ADR-051); in a table data tab, a foreign key cell's link and Open referenced row; the side panel (SDB-633), opened and closed by the one button of the strip at the grid's right edge, which opens it on its Cell view whatever view was used last (Enter and View value do the same), with its views as tabs, the only way to switch view inside it: Cell, Row, in a table data tab References (the active row's references; Show references in the cell menu), Numbers (the selection's numbers; Selection numbers in the cell menu) and Groups (Group rows: the columns are chosen in the panel, from a header's Group by this column or by dragging a header onto the open view; a group filters the grid to its rows); the Cell view's value toolbar: the type's own switch at the left (As stored / Formatted, Image / Hex, Map / Value and This value / Whole column for a geometry, ADR-045, tiles only from the server chosen in Settings), Wrap text, Copy value and Save to file… as icon buttons at the right; under the value, in an editable result, Load from file… and Set NULL as text and the value pickers (a date and time, the allowed values, a row of the referenced table); in a table data tab, Column statistics in the header menu; Reveal value of a masked cell in the cell menu (ADR-051: a popover, never the grid) |
| Table data tab (object bar, filter bar, status line) | the table whose rows the tab shows | the object bar holds the result's tools (Refresh, filter, Export…, chart, transpose) at its right; the filter bar holds WHERE, which remembers (local data, checked by the core each time it is read): typing or the down arrow lists the filters used on the table and its columns, ☆ saves the filter on screen as the table's default (the tab then opens with it, marked Default) and ★ drops it; ORDER BY, Apply; the status line holds the pages (first, previous, the page's number typed to jump, next, last: the last is counted first; "No primary key" says when a page is not exact), rows per page, Count, Load every row… (how many rows and roughly how much memory first; Show pages goes back) |
| Tab strip | tabs and files | new tab, the file menu (Open…, recent files: the app has no menu bar), each tab's context menu (its Split right and Split down put two tabs on screen at once, SDB-30: each pane is a tab with its own session and connection row, the focused one marked by an accent edge along its top and the other's tab in the strip by a `--line` border with no surface; a click in a pane, or Focus the other split pane in the palette, focuses it; choosing another tab in the strip shows it in the focused pane; Close split, or closing a pane's tab, goes back to one pane) |
| Explorer header | the explorer itself | the workspace's name with the folder's Open… menu and Hide side panel (both below); then collapse all folders, link with editor, connected only and add connection, the panel's one primary action (a filled split button: its arrow's menu holds Import connections from another client…, which opens the list of clients with what each one has on this computer, SDB-446); then the quick filter, a field always in the header with its shortcut (the registry's, Ctrl+Shift+F by default) inside it while it is empty: it finds connections by name, tag, type or host, forgiving a typo; focusing it shows the tag chips, Escape clears it and then closes it (ADR-099); the folder's Open… menu: Add folder… (beside the open folders, closing nothing), the open folders, each with Close (it asks what closing its sessions would lose), and the recent folders, each added on a click and with Remove from the list (SDB-397, ADR-075); with several folders open, each folder's group title has its Close too; Hide side panel at the right end, as on the processes' and the search's headers (SDB-451) |
| Explorer row menu | everything about that object or connection | open, generate SQL, copy names, filters, create (New table… opens ADR-047's form), Edit column… (a column, or the columns chosen with Ctrl+click: ADR-047's structure form), Edit source (a view, function or procedure, opened in the editor), Maintenance (SDB-392: a table's, a materialized view's or a SQLite / DuckDB schema's actions, each with its options and its SQL shown first, run in a new tab of its own), Duplicate table… (SDB-394: a new name and schema, its rows or not, what the copy keeps said first, run in a new tab of its own), Run… (a function or procedure: its call runs in a new tab after the parameter form), Import data… (a table, or a new table from a schema; an Excel workbook's sheet is chosen in its Options, SDB-390), Copy to another connection… (a table or view, ADR-069: the connection, schema and what to copy, then each column's type there and what it loses, what is not copied and the statements, shown first), ER diagram (of a schema; of a table's related tables, or of the tables chosen with Ctrl+click), Compare schemas… (a schema, ADR-070: another schema of a connection connected in the explorer, the core's report and its script opened in a new tab, never run from the dialog; shown disabled with the core's reason where the engine has no structure forms), New role… / New user… / New login… (a Roles, Users or Logins folder) and Change password…, Lock or unlock…, Privileges… (an account, ADR-048: the password shown as *** in the SQL; what it has, and a grant or revoke form), Move to folder… (also by dragging the connection onto a folder title), Rename…, Drop… (last, red); a connection's: New query, Open in a new window (SDB-30, ADR-083: its own window with its own tabs, explorer and sessions over the same core, offering only that connection; not from that window), Open object by name…, Refresh all schemas, Edit…, Configure filters…, New database… (MySQL, MariaDB) or New schema… (PostgreSQL) where the core has a form (ADR-117: the name, the server's character sets and collations with its defaults chosen first, a character set narrowing the collations and taking its default one, or the schema's owner among its roles; the SQL shown, Create database / Create schema runs it as shown, Open in editor the other way), New schema elsewhere (the template in a tab), Back up… and Restore… (ADR-049: the engine's own tools through the tunnel, or SQLite's and DuckDB's own commands, with their live log; a restore asks first), Run SQL file… (statements done of the total, after a confirmation; these two, and Import data… from a file, have Save as task… beside their main button, ADR-089), Duplicate, Copy, Paste connection, Move to folder…, Disconnect all and Disconnect all others (SDB-395: every tab's and the explorer's sessions, asking first what would be lost), Delete… (last, red); a connection whose TLS does not check its server shows a warning mark (SDB-395), also in its form and its connection test; a PostgreSQL connection's database row (ADR-074): New query (a tab on that database) and Disconnect, and a database with a connection of its own shows Open in that connection instead |
| Table node in the explorer | what the catalog says of one table | its folders (Columns, Constraints, Foreign keys, References, Indexes, Triggers, and Partitions when it is partitioned, with a node per partition), then Properties and Dependencies, which open as tabs (SDB-393): Properties lists the comment, owner, tablespace, engine… (Edit comment… opens the structure form), Dependencies what it uses and what uses it, or says the engine cannot tell |
| ER diagram tab | the diagram on screen | its object bar: read the tables again, Export (PNG, SVG, Mermaid, DBML), Save (a name is asked the first time; Ctrl+S too) and its menu: Save as…, Rename…, Lay out again, Delete saved diagram… (last, red; ADR-084); its options row: the columns shown (all, keys only, names only), types, comments, Add note, and zoom out / in, fit to screen at the right; a table's menu (right click): Focus on this table (a new diagram tab), Open data, Open structure (ADR-046), Group… (the selected tables, with a name and a color), Remove from group; a table that is gone: Remove from diagram; a note's: Edit note…, Delete note; a group's frame: Edit group…, Ungroup. A table not in the saved diagram is marked New until it is saved, one that is gone is outlined where it was and says so; the status line counts both and says Unsaved changes, and the tab shows its unsaved mark. Saved diagrams open from the command palette |
| Notebook tab | the notebook on screen (ADR-087) | its object bar: the connection's picker, type badge, the database and schema pickers (as an editor tab's), status with Reconnect and transaction controls, then at the right Run all (primary; Cancel run while it goes), add a SQL cell, add a Markdown cell, Variables… (the editor's dialog), Export as HTML…; a large cell result pages as the editor's (Load more, Count, Go to row); after Run all, a row of the panel sums it up (how many ran, the cell that stopped it and why, how many were not run); each cell's menu (right click, the Menu key or Shift+F10, and its ☰ button): Run cell and Show the SQL that runs (a SQL cell: its references written out as CTEs), Add SQL cell below, Add Markdown cell below, Move up, Move down, Delete cell (last, red; asks first when the cell has text); a SQL cell's header: its name (a click renames it; references use it), the cells it uses, grid or chart of its result, Run; a Markdown cell's Edit / Done. New notebook is in the file menu and the palette; Open… (Ctrl+O) opens a notebook's `.md` file; Ctrl+S and Save as save it like a SQL file. Opening one never connects or runs it |
| Plan view (a plan tab, or an editor's plan) | the plan on screen | its heading: Back to results (in an editor), Open saved plan, Copy for an assistant… (a dialog shows the core's bounded text and its size, literals replaced unless "Keep literals" is ticked; Copy or Close, nothing is sent; also in the palette while the tab shows a plan, no shortcut), Save raw plan… and Export table as CSV… |
| Activity bar | panels and pages | explorer, processes (its Processes, Locks, Dashboard and Settings views; ending a session from Locks uses the process actions; the Dashboard has no Auto refresh or Refresh: the core samples while it is shown, and the arrow keys move between a chart's samples), search (names from the explorer's catalog, values in chosen tables, ADR-043); history, saved queries, Tasks (ADR-089: a page like the MCP page, the saved tasks by folder; the selected one's Run, Edit…, Duplicate and Delete…, and its runs from the app and the command line with their logs; Run asks with the core's plan where the run by hand would), MCP and Settings at the bottom |
| Settings | preferences for every workspace | applied and saved as they change, with no Save button; Appearance holds the interface size (SDB-389: the whole window, see Tokens) and how the grid shows values (SDB-385: date, time and number formats, the display time zone, binary, colors by type, what the header shows and the results' own font size), display only: the core formats each window and keeps the database's text for everything else; Snippets: the user's own editor snippets (a snippet is made whole, so its form has Save and Cancel, and the core's refusal is shown in it) and the template of new scripts, saved when its box is left; Plugins (ADR-055): each plugin of ours with Install, Update to … or Remove (asks first when it is running), and Install from file…; a running plugin's memory, processor use and sessions, read again while the page is open, and Restart (SDB-399: its sessions are lost and nothing is run again; it asks first only when one of them has a transaction open); the "add connection" picker and a connection whose plugin is not installed send there; Updates: the version, and Report a problem (Copy diagnostic info, Open a GitHub issue; SDB-398, also in the palette); Keyboard shortcuts (SDB-447): every command of the registry with its keys, grouped by where they act (Anywhere, SQL editor, Result grid, then those without keys) and by category, found by its name or its keys as typed ("ctrl+enter") or as shown; each row's Change… opens "Press the new keys" (the keys in words as they are pressed, the core's reason when they are refused, the command that has them and Move keys to take them from it), Remove and Reset (when changed, marked Changed); Reset all asks first; the editor's clipboard reads "Kept by the editor" (ADR-064); Export and import (SDB-31): Export settings… and Import settings… (a file of the personal settings, never connections or passwords); an import shows what it changes inline, with Cancel and Import settings, before anything is written; Logs (SDB-31): the app log newest first, with Show (Everything, Warnings and errors, Errors only), Refresh and Export log…; the core scrubs it, so it never shows a password; Connections also holds Export personal connections… and Import connections from a file… (ADR-088): the connections, a password typed twice, then the save dialog; an import asks for the file's password, lists each item with what it does (and Replace for one already here) before anything is written, then what it did |
| Command palette | every app command, and the actions of connections and loaded objects | Ctrl+Shift+P: commands with their shortcuts, connections, the explorer's loaded objects (open data, open structure, new console and show in explorer; for a table or a view also the actions of its explorer menu that do not need its row, SDB-92: open as SQL, export, import, ER diagram of related tables, edit source, copy names, bookmark, duplicate, rename and drop with the core's SQL first, generate DDL and statements; for a schema, SDB-441: new console, set as the editor's schema, import into a new table, ER diagram, compare schemas, new table / view / sequence, copy names, bookmark, drop; for a routine, sequence or trigger: open definition, edit source, run, generate call, copy names, bookmark, drop), the active result's selection (copy as each format, copy special, copy as UPDATE, export), ER diagram of the current table or schema, the open folder's saved ER diagrams (ADR-084), recent files and recent folders (SDB-397) |

- App commands (the tab menu, the file menu, the activity bar, the welcome screen and the global
  shortcuts) are registered once in `commandRegistry.ts`, with their name and shortcut, and what
  they do is in `commands.ts`. A menu item of those menus is a `CommandMenuItem`, never a button
  written by hand, so the palette lists it too; `scripts/commands.test.mjs` compares the registry
  with the menus, the locales and this shortcut map.
- The palette lists objects only from what the explorer has already read (`catalog.ts`): it
  never asks a database for more: schemas, relations and other schema objects, not a table's
  columns or indexes, which stay in their rows' menus. An explorer row's menu and the palette
  call the same actions (`explorerActions.ts`); what needs the row itself (refresh, the filter,
  maintenance) stays in the menu. The grid's selection copies and exports from the palette
  too (SDB-441): the grid does it with its selection, and says to select cells when there is none.

- An option of one connection belongs in its form (Edit connection…), one of one tab in that tab
  (Run options), one of the whole app in Settings.
- A connection row has no action buttons of its own: its context menu (right click, the Menu
  key or Shift+F10) holds every action on it, each once, and double-click opens a new query.
  Its personal options, such as saving its query history, are in its form.
- A row shows at most two action buttons of its own; the rest is in its menu.
- An action's label says whether it runs SQL ("Drop…", which shows the SQL first), opens SQL
  for review ("Generate SELECT", "Open in editor"), changes a personal preference or writes to
  the shared project.

### Shortcuts

- A shortcut goes to a frequent action, following DBeaver in the explorer and grid (F2, F5,
  Delete, Ctrl+Shift+D) and VS Code in the editor and tabs. A destructive shortcut opens the
  same confirmation as its menu item (Delete opens the Drop dialog).
- Global shortcuts are the registry's (`commandRegistry.ts`, scope `global`), run by `App.tsx`'s
  one handler (and the Ctrl+Tab switcher in `TabBar.tsx`). They do nothing while a modal is
  open, and never take a key that a focused area uses.
- Focused areas (editor, grid, explorer, tab strip) handle their own keys and may give a key a
  local meaning: Ctrl+S in the grid saves pending edits, Ctrl+Z and Ctrl+Y undo and redo them; Ctrl+Shift+C copies with headers in the
  grid and qualified names in the explorer. Text inputs keep their own keys (Ctrl+Z, Ctrl+A).
- Handlers accept Ctrl or Cmd (`ctrlKey || metaKey`). Ctrl+Alt is AltGr on Windows: match
  `e.key`, so a key that AltGr turns into a character never fires the shortcut.
- Written with modifiers in the order Ctrl, Shift, Alt and keys as printed on the keyboard
  (`Ctrl+Shift+Enter`, `Shift+Alt+F`, `Delete`). Buttons show it in the tooltip, `Label
  (Shortcut)`; menus right-align it in `.menu-shortcut`. The keys come from the command's entry
  in `commandRegistry.ts`, or for a focused area's own key from `KEYS` there (or one constant
  next to its handler), never from a translated string: a string that mentions a key
  interpolates it (`{{shortcut}}`), and `scripts/commands.test.mjs` refuses one written in the
  locales (SDB-86). `shortcuts.ts` puts the keys in words for the reader: the interface's names
  for them (Spanish says Mayús, Intro, Supr) and ⌘ ⌥ ⇧ on macOS (`⇧⌘P`), where Cmd does what
  Ctrl does.
- A new shortcut is added to this map in the same change.
- **The user can change a command's keys** (SDB-447, ADR-064) in Settings › Keyboard shortcuts.
  This map lists the defaults; the registry answers the keys in effect (`commandKeys`), and every
  handler, the SQL editor's keymap, the menus, the palette and the tooltips read them, never a
  command's `shortcut` alone. A region's own keys (`KEYS`) and the editor's clipboard
  (`fixedKeys`) cannot be changed. The core refuses keys that type text, that dialogs, the
  editor or the system keep, or that AltGr produces. A clash is judged by where keys act: the
  same place, or anywhere.

| Where | Keys |
|---|---|
| Anywhere | Ctrl+Shift+P command palette · Ctrl+T new query · Ctrl+Shift+T reopen closed tab · Ctrl+W close tab (or Settings) · Ctrl+Shift+W close all · Ctrl+Alt+W close others · Ctrl+Alt+R close to the right · Ctrl+F2 rename tab · Ctrl+Alt+D duplicate tab · Ctrl+Alt+P pin tab · Ctrl+Tab / Ctrl+Shift+Tab recent tabs · Ctrl+PageDown / Ctrl+PageUp next / previous tab · Ctrl+Shift+PageDown / Ctrl+Shift+PageUp move the tab · Ctrl+O open SQL file · Ctrl+S save the file tab, the console's query by name, or the ER diagram · Ctrl+Shift+S save as file · Ctrl+Alt+M maximize results · Ctrl+Shift+D open object by name · Ctrl+Shift+F explorer filter · Ctrl+B hide the side panel, or bring back the one that was open · Ctrl+H search names and data · Ctrl+Alt+V import data from the clipboard into the active tab's connection · Ctrl+, Settings |
| SQL editor | Ctrl+Enter run selection or statement (a selection with several statements asks which: 1–9 runs that one alone, Enter all) · Ctrl+Shift+Enter run script · Ctrl+Alt+Enter run from the cursor to the end · Alt+Enter run the selection or statement in a new result tab · Shift+Alt+F format · Ctrl+click on a table's name opens its details, elsewhere it adds a cursor as Alt+click does · F12 go to the table under the cursor · Shift+Alt+E reveal it in the explorer · Alt+PageDown / Alt+PageUp next / previous statement · Ctrl+Shift+O outline of the script · hovering a name shows a table's columns or a column's type · Ctrl+/ line comment · Shift+Alt+A block comment · Alt+Z word wrap · Ctrl+Shift+[ fold selection · Ctrl+Shift+] unfold selection · Ctrl+Shift+\ matching bracket · Ctrl+Shift+Alt+U upper case · Ctrl+Shift+Alt+L lower case · Ctrl+Alt+Q lines to quoted list · Ctrl+Alt+S select statement · Ctrl+Alt+C copy statement · Ctrl+D select the next occurrence (selected text matches inside names; a word selected from the cursor matches whole words) · Ctrl+Shift+L select all occurrences by the same rule · Ctrl+Alt+1 SELECT snippet · Ctrl+Alt+2 INSERT snippet · Ctrl+Alt+3 UPDATE snippet · Ctrl+= (or Ctrl++) zoom in · Ctrl+- zoom out · Ctrl+0 back to 100% (the editor's zoom, remembered; the webview's own zoom keys are off) · Enter / Tab accept completion · Tab expand a snippet by its name (sel, ins, upd or one of your own) or next snippet field · Shift+Tab previous snippet field · Menu key / Shift+F10 editor actions · Ctrl+X cut · Ctrl+C copy · Ctrl+V paste · Ctrl+A select all · CodeMirror's defaults otherwise |
| Result grid | arrows, Home, End, PageUp, PageDown (Ctrl: to the edge; Shift: extend) · Ctrl+A all · Shift+Space rows · Ctrl+Space columns · Ctrl+click a row number adds or removes that row · Ctrl+C copy · Ctrl+Shift+C copy with headers · Enter cell viewer, Escape closes it · Ctrl+Enter or Ctrl+click open the row a foreign key cell references (table data tabs) · Ctrl+F find, F3 / Shift+F3 next / previous (Enter / Shift+Enter in the find box), Alt+C match case · Ctrl+Shift+J jump to column · Ctrl+G go to row (another page of a table data tab, or a paged query's rows loaded up to it) · click a header sorts by that column (again: descending, then the original order), Shift+click adds it as the next key of the sort, Ctrl+click selects the column |
| Notebook cell | Ctrl+Enter in a SQL cell runs it · Ctrl+Enter or Escape in a Markdown cell's text ends editing (double-click its text to edit it again) · Menu key / Shift+F10 the cell's menu |
| Map in the cell panel | arrows pan · + or = zoom in · - zoom out · 0 fit the shapes · drag to pan · wheel to zoom |
| ER diagram | arrows pan (Shift: further) · + or = zoom in · - zoom out · 0 fit to screen · 1 actual size · drag the background to pan · drag a table, a note or a group's frame to move it (a selected table moves the selection) · wheel to zoom · click a table to light up its relations, Ctrl+click or Shift+click adds it to the selection, Escape clears · double-click a note or a group's frame to edit it |
| Table data filter box | Down lists the filters used on the table and its columns · Up / Down move · Enter or Tab takes the one chosen (a filter is applied at once; Enter with none chosen applies what is typed) · Escape closes the list |
| Table data edits | F2 edit cell · Alt+Insert add row · Ctrl+Alt+Insert duplicate row · Delete or Alt+Delete delete rows · Ctrl+Z undo the last pending edit · Ctrl+Y or Ctrl+Shift+Z redo · Ctrl+Alt+Z revert the selected rows · Ctrl+Alt+N set NULL (a cell switches, a larger selection is set) · Ctrl+D fill down · Ctrl+V paste into the selected cells · Ctrl+S save changes · Ctrl+R discard all |
| Explorer row | Enter / Space expand · Ctrl+Enter or double-click open the overview (a connection: a new query) · Menu key / Shift+F10 a connection's menu · F5 refresh · F2 rename · Delete Drop… · Ctrl+C copy names (a connection row copies the connection) · Ctrl+Shift+C qualified names · Ctrl+V paste a connection |
| Tab strip | arrows, Home, End move between tabs · F2 rename · Menu key or Shift+F10 tab menu |
| Result tabs | F2 rename the focused result · Menu key or Shift+F10 its menu |
| Import dialog | Ctrl+V on the source step (outside a text field) pastes the clipboard's text as the source |
| Command palette | Up / Down, PageUp / PageDown move · Enter runs a command, or lists an object's actions · Escape or Backspace (empty box) goes back from an object's actions, Escape closes |
| Dialogs, menus, separators | Escape cancels the topmost · Enter submits a one-field dialog · Tab stays inside a modal · arrows resize a separator (Shift: bigger steps), Home / End to its limits |

## Dialogs and confirmations

- **A modal dialog** asks something the work cannot go on without (a password, a server
  fingerprint, query parameters, unsaved changes, an open transaction), confirms what loses
  data or reaches others, or holds a short form (rename, filters, a new element). Large forms
  (a connection, Settings) are wizard-sized modals.
- **Inline feedback** reports the result of an action where it was taken (see the next section).
  There are no toasts, and no dialog only to say something worked.
- **A banner** (`.banner`, `role="status"` or `alert`) holds a state of a whole region until it
  is resolved or dismissed: a failed load with Retry, restored-tab notes, an update, the MCP
  production warning. On a full page it is the page's soft banner (`PageBanner`, see "Full
  pages").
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
  may say how to avoid the loss ("To keep the changes, cancel and press Commit first").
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
  obvious, what to do: "Reconnect, then run it again: nothing is re-run on its own."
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

## Layout, keyboard and language

- Test the normal desktop layout and the configured minimum window size, including open side
  panels and long names. Important controls must remain reachable; wrap or scroll deliberately
  rather than clipping them. Resizable separators need a keyboard equivalent and visible focus.
- Prefer native controls and semantic HTML. Interactive elements need accessible names, a
  logical tab order and keyboard behavior matching their role. Avoid placing interactive
  elements inside other interactive elements.
- Keyboard focus is a 2px `--accent` outline with a 2px offset (inset in dense lists and the tab
  strip) on every focusable element. Never rely on hover alone for status, errors or the only
  way to act.
- Respect reduced motion. Do not use color as the sole indicator of status or risk.
- All UI strings go through the existing English and Spanish translations. Allow for longer
  translations and platform-specific rendering; do not put user-facing strings in CSS.

## App icon

The icon is the first thing anyone sees of the brand, at 16px in a taskbar as often as at
256px in an installer. It is the σ of σπήλαιον (a cave), the letter Spelaion starts with, drawn
as a database: a cylinder of stacked discs whose top disc, a ring with a bar to its right, is
the σ, lit from inside by a caver's lamp. The icon:

- has one bold silhouette that is recognizable at 16px and in a single color (system trays,
  monochrome taskbars);
- uses two brand colors and a neutral, in flat shapes: ink `#17233f` (the interface's accent
  blue, darkened), lamp amber `#f29d1d` and a limestone tile `#f1ece1`. No gradients, no gloss
  and no thin lines that vanish when small;
- keeps the σ whole. A database cylinder alone says "database" generically; the ring, its bar
  and the lamp are what make this one Spelaion's, so no size drops them;
- works as a family: every Spelaion product keeps the σ, its lamp, the tile and the colors, and
  changes one element. The brand's own mark is the σ alone, and SpelaionSSH (ADR-023) cuts its
  bar into the teeth of a key;
- has a single SVG source, `apps/desktop/src-tauri/icons/icon.svg`, from which `npm run icons`
  generates every size with `tauri icon`. Scaled down to 16px and 24px the mark blurs, so
  `icon.ico` carries those two sizes drawn on the pixel grid (`icon-16.svg` and `icon-24.svg`,
  next to the source): change the three together, and check the result on light and dark
  taskbars on Windows, macOS and Linux.

## Verification

For each UI change:

1. Run `npm run build` in `apps/desktop` and focused tests for changed behavior. Add regression
   coverage for new interaction behavior where practical.
2. Inspect the real Tauri app, not just source code, in light and dark themes and at a normal
   and constrained window size. Check relevant empty, loading, error, selected and disabled
   states with representative data. Use isolated test data and configuration. Put
   before-and-after screenshots of both themes in the pull request.
3. Check every color you add or change against its real backgrounds in both themes: 4.5:1 for
   text; 3:1 for icons, focus outlines and any border that alone shows a control's shape or
   state, such as a checkbox's.
4. Exercise keyboard focus, resizing, menus and dialogs, including nested dialogs where
   applicable. Check risky actions and unsaved changes without using a real production database.
5. Run `node e2e/smoke.mjs` after a Tauri build where supported. The current smoke test uses
   Windows/WebView2; report explicitly when it or a platform-specific check could not run.

Visual review and automated tests complement each other. A screenshot does not verify
accessibility, and a passing build or smoke test does not establish visual quality. Exercise
canvas-grid announcements and modal focus with an actual screen reader as well; semantic markup
alone does not demonstrate that the interaction is accessible.

Before committing, check that:

- no color, font size, radius, shadow or z-index is written outside the token blocks;
- each surface has at most one primary button, and no text character stands in for an icon;
- every action shown only on hover is also reachable from the keyboard and a context menu;
- a new action sits where "Where actions live" puts it, and a new shortcut is in the map and
  takes no key a focused area already uses;
- confirmations, errors and long operations read and behave as their sections say;
- every new string exists in English and Spanish;
- both themes were inspected, and anything that could not be checked is reported.
