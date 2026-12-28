# Components

Part of the [Desktop UI guidelines](../ui-guidelines.md).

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
  what tells environments apart. A type the core says is production collapses to an icon instead,
  so its shape tells it and not only its color (SDB-735), and the type's name stays for screen
  readers. The row's tooltip says what every hidden mark says. Row actions
  show on hover, focus and selection, and are always in the context menu.
- **The explorer's keyboard (SDB-731).** It is one Tab stop with the roles of a tree. Every row is
  a `TreeRow` (its name, what it opens, whether it is open), what it holds is in `TreeChildren`,
  and `treeKeys.ts` moves between the rows; a button inside a row is `tabIndex={-1}` and has
  another way from the keyboard (the row's own keys, its menu).
- **The explorer is one tree (ADR-099).** Connection folders are folders of the same tree as a
  schema's: the same row, chevron, folder icon, muted name, count of what they hold and
  indentation (`.connection-folder-row`); empty folders show too, unless something is filtered.
  Dragging a connection or a folder (SDB-717, `explorerDrag.ts`) lifts its row: a copy
  (`.explorer-ghost`) follows the pointer and the row is dimmed (`.dragged`). The whole block of
  the folder it would drop into, with everything in it, is the target and is marked
  (`.drop-into`); another scope's blocks go quiet (`.no-drop`), and "No folder" stays in reach at
  the bottom of the tree without moving a row. Every drag has its menu item (Move to folder…). With
  several folders open (ADR-075), each open folder's group title (its name in sentence case, at
  600, and its Close) stands above its tree. A connection row is its chevron, its engine logo
  with a dot on the corner only while it is connected in the explorer or a tab
  (`.connection-logo`: `--success` in a ring of `--sidebar`, none otherwise, ADR-106; the logo's
  accessible name and the row's tooltip say "Connected" or "Not connected"), its name, then its marks: the type's badge as everywhere (soft, Production's solid),
  collapsing to a dot of its tone, or Production's icon, when its name does not fit. A line at the bottom of the panel
  counts the connections ("1 connected · 5 connections"), whatever the filter shows.
- **Badges.** Soft: the tone's `-soft` background and `-fg` text, `--text-xs` at 600,
  `--radius-sm`, 2px by 6px of padding, the type's name in sentence case. Production's badge
  is the only solid one. One type badge per row at most; other flags (SSH, read-only) are
  neutral chips or icons with a tooltip.
- **Forms.** Labels above their fields in `--text-sm`; help under the field in `--muted`; an
  error under the field in red with an icon, saying what is wrong and how to fix it, keeping
  what was typed. A name another item already has is said there as it is typed, from the core's
  check, and disables Save ("A connection named “Orders” already exists here. Choose another
  name.", ADR-116); Save still checks it. Save and Test connection are never disabled for a field
  not filled in: they mark every one the core says is missing or cannot be used, with what to
  type, open the first one's tab and put the focus in it (SDB-741). A compact technical control without a visible label has an accessible name.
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
  come last, in red, after a line ("Drop…" too). Items come in groups by task, separated by a line, the most used first; the
  less used go into a submenu ("Selection", with a chevron at the right) at the end of their group,
  so a menu fits a 720px-high window: about 20 rows at most. A menu opens with the focus on its
  first item. The arrows, Home and End move within it, Right or Enter opens a submenu and its first
  item takes the focus, Left or Escape closes it. Escape or Tab closes the menu, and the focus goes
  back to what opened it, also after a dialog that one of its items opened (`menuKeys.ts`, SDB-732).
  A bar that does not fit puts its last actions in a menu of its own: "More actions" in the
  editor's action column, where Run and Cancel always stay out (SDB-744). A context menu offers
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
    `--muted` of what the page is for, followed by the link to its page of the guide when it has
    one (`DocsLink`, SDB-759: "Documentation", as the MCP page), and at the right the page's
    state when it has one, as a status chip with its dot (`.status-chip-dot`: a ring of the
    chip's text color, filled with `.status-chip-dot-filled` while the state holds). The MCP
    page's is the core's `McpServerState` (ADR-104): "Not set up" (neutral, a ring), "Set up in
    2 AI clients" or "Last call …" (success, filled), with a tooltip that says the app does not
    run the server.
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
  In a small window its section list scrolls apart from the page, with the open section in sight
  (SDB-750).
- **Scrollbars.** Thin and themed in every scrolling region, the grid included: a transparent
  track and a thumb from a token that widens on hover. Check them on WebKitGTK. One global rule
  in `styles.css` draws them from the `--scrollbar-*` tokens; a region never sets its own
  `scrollbar-width` or `scrollbar-color`, which would turn that rule off in WebView2.
