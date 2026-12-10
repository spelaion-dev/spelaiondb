# ADR-108: Table data draws its row edit bar below the grid

- **Status:** Accepted
- **Date:** 2026-12-09 (SDB-631)
- **Amends:** ADR-100, point 2 (the order of an object tab's rows)

## Context
ADR-100, point 2, ordered an object tab's panel as object bar, filter bar, row edit bar, grid,
status line. A query's results draw the same actions under their grid, so the same buttons
(Add row, Duplicate, Delete, Revert, Undo, Redo, the pending count, Discard, Save changes) sat
above the rows in table data and below them in a query.

## Decision
1. **An object tab's rows are: the object bar, the filter bar, the grid, the row edit bar, the
   status line.** The row edit bar is below the grid, as in a query's results, on the editor's
   quieter surface (`--editor-bg`) with a `--line` above it.
2. Everything else about the bar stays as ADR-099 (point 8) and ADR-100 say: it is drawn only
   when the core says the rows can be edited, and while a page or a refresh loads its row keeps
   its height so the grid does not move (SDB-613). The status line keeps its one line at
   1280×800 (SDB-614).
3. The row is drawn by `Results`, between the grid and the status line, for every object tab
   (table data and a result in its own window, where it stays empty: ADR-083).

## Consequences
- `EditorTab` no longer draws the row among the panel's rows; it hands `Results` the ref and the
  height to hold.
- The smoke test reads the new order (`.grid-scroller`, `.object-edit-row`, `.object-status`).
