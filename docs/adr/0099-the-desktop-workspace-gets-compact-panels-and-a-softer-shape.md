# ADR-099: The desktop workspace gets compact panels and a softer shape

- **Status:** Accepted (point 6 amended by ADR-105: Oracle shows the interface's database icon,
  since its only mark cannot be read at 18px)
- **Date:** 2026-12-03 (Paco chose this direction after reviewing a mockup of the editor tab in
  both themes, over a warmer palette and over flat regions without panels)
- **Amends:** the [Desktop UI guidelines](../ui-guidelines.md) where they make the workspace
  flat, mark selection and active tabs with a 2px accent edge, use Lucide's default stroke and
  keep every engine logo in its brand colors
- **Builds on:** ADR-062 (plain CSS and shared design tokens), ADR-029 (connection types and
  their badges), ADR-010 (the canvas result grid)
- **Decides:** SDB-572

## Context
A review of the desktop app's 55 views, in both themes, found a solid and consistent base that
reads as dated and cold: near-square corners, a 2px accent bar for every selection, results that
look like the rest of the window although they are what the user came for, and engine logos
that disappear in the dark theme (SQLite's and MariaDB's marks are a dark blue on a near-black
surface; PostgreSQL's turns into a light blob). It also found controls that look usable when
they are not: the row edit bar (Add row, Delete, Save changes…) shows in full on a read-only
query result.

Three directions were drawn on the editor tab and compared:
1. a warm palette with large radii and pill-shaped controls, after the feel of other current
   desktop apps: rejected, the colors no longer read as SpelaionDB and an orange accent would
   clash with the amber and red that mean pending and Production (ADR-029);
2. the current palette with the workspace flat, regions divided by lines only: rejected, the
   editor and the results run into each other;
3. the current palette with the editor and the results as two compact panels, softer corners
   and the results raised above the editor: chosen.

## Decision
1. **The palette does not change.** The color tokens of both themes stay as they are; no token
   is renamed. The accent stays blue, red stays Production and destructive actions, amber stays
   pending and risky states.
2. **The editor tab is two panels.** The editor and the results are each a panel: the
   `--panel` surface (the editor on a quieter one, `--editor-bg`), a 1px `--line` border, a new
   `--radius-panel` of 8px, 6px (`--space-sm`) between them and around them. The separator
   between them is that gap and stays a keyboard-resizable splitter (ADR-062). Nothing else in
   the workspace becomes a card: lists, menus and dialogs keep the guidelines' rules.
3. **The results are the raised panel.** The results panel's border is `--line-strong` and it
   casts a new `--shadow-panel`, the only shadow in the workspace below the overlays. Its
   header holds the result tabs as a segmented control (the active one on `--panel` with
   `--shadow-segment`, each with its count: "6 rows", "1" message), then the run's time and
   connection, then the toolbar. The grid gets its own header surface (`--grid-header`, already
   a token), a row number column on that surface, 1px column separators in `--grid-line` and the
   active cell outlined with the accent. These are canvas drawing changes and read the tokens as
   the guidelines say; nothing moves into React state.
4. **Selection is a soft fill, not an edge.** A selected row or item in the explorer, the
   activity bar and lists is `--accent-soft` with `--radius-md` and a 2–6px inset from the
   region's edges. `--shadow-selected-row`, `--shadow-active-tab` and `--shadow-active-side` are
   removed with their last use. An editor tab is a chip: the active one is `--panel` with a
   `--line` border and `--radius-md`, the others have no surface; the close button rule stays.
5. **Icons get a lighter stroke.** Lucide stays the only set and `Icon` the only way in; its
   stroke width becomes 1.6 (one constant in `components/Icons.tsx`), with round caps and
   joins. The query tab's icon becomes a document with code, no longer a terminal prompt, and the
   MCP page's a plug, no longer a chip.
6. **One-color engine marks follow the theme.** A logo that is a single color (the Simple
   Icons marks in `src/assets/engines/README.md`: SQLite, MariaDB, DuckDB…) is drawn in its brand color in
   the light theme and in a lighter tint of it, checked at 3:1 against `--sidebar`, in the dark
   theme. Multicolor logos (Devicon's PostgreSQL, MySQL…) keep their colors in both. The files
   are unchanged; this is how they are drawn.
7. **The explorer is one tree.** The header keeps the workspace and the explorer's tools, with
   the Add connection split button (SDB-446) as the panel's one primary action, then the filter
   field with its shortcut. Connection folders are folders of the same tree. A connection shows
   its logo with a status dot on its corner (connected or not, also said in the row's tooltip),
   its name, and its type badge as the guidelines and ADR-029 say: Production stays the only
   solid badge. A line at the bottom of the panel counts the open connections.
8. **A read-only result shows no edit bar.** When the core says a result cannot be edited, the
   row edit controls are not drawn; the status line says "Read-only" and why ("a query
   result", "the connection is read-only"). An editable result keeps the bar as it is.
9. **The guidelines change with the code.** Each part above updates `docs/ui-guidelines.md` in
   the pull request that implements it, so the guidelines never describe a screen that does not
   exist. New tokens are defined for both themes in that same change (ADR-062), and
   `contrast.test.mjs` covers the new text and logo colors.

## Alternatives
- **The warm palette (direction 1).** It changes how the app feels more than anything else, but
  every color token, the syntax theme, the chart palette (ADR-040) and the ER palette (ADR-084)
  would move with it, and the accent would collide with the status colors.
- **Flat regions (direction 2).** Closest to the current app and to the guidelines as written,
  but it does not fix the review's main finding: the results do not stand out.
- **Larger radii (12px panels, pill controls).** Tried in the mockup; too soft for a dense
  workbench and it costs space at 1280×800.

## Revisit if
The panels' gaps and borders push the editor, explorer and results out of 1280×800 at the
normal interface size, or a screen-reader or contrast check finds the soft selection harder to
see than the accent edge it replaces.
