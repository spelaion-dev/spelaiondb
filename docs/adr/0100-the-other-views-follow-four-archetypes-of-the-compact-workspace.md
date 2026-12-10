# ADR-100: The other views follow four archetypes of the compact workspace

- **Status:** Accepted (point 5's example of the MCP page's state amended by ADR-104: the app
  cannot know the server runs)
- **Date:** 2026-12-03 (Paco approved mockups of the four archetypes, in both themes, after
  ADR-099's editor tab)
- **Amends:** the [Desktop UI guidelines](../ui-guidelines.md) where they describe table data,
  empty states, dialogs and full pages
- **Builds on:** ADR-099 (compact panels and a softer shape), ADR-062 (plain CSS and shared
  design tokens), ADR-029 (connection types and their badges), ADR-010 (the canvas result grid)
- **Decides:** SDB-573

## Context
ADR-099 decided how the editor tab looks: the current palette, the editor and the results as two
compact panels, the results raised, soft selection, a lighter icon stroke. It was drawn on one
screen. The app has some 55 views, and redrawing each one before building it would take longer
than building it, while most of them are the same few shapes with different content.

The views were grouped by shape, and one view of each group was mocked up in both themes with
ADR-099's rules: table data (an object opened in a tab), the welcome screen (an empty state), the
Export dialog (a dialog) and the MCP page (a full page). Those four mockups are the archetypes
this ADR records; the other views follow the one they look like.

## Decision
1. **Every view follows one of four archetypes**, with ADR-099's palette, radii, selection and
   icons:

   | Archetype | Drawn on | Followed by |
   |---|---|---|
   | Object tab | table data | a table's or view's structure (ADR-046), Properties and Dependencies, the ER diagram, a notebook, a result in its own window (ADR-083), the process monitor's views |
   | Empty state | the welcome screen | an empty tab, an empty explorer, an empty side panel (history, saved queries, search), a screen that failed to render (SDB-398) |
   | Dialog | Export… | every modal dialog and confirmation; the connection form and other wizard-sized modals keep their size |
   | Full page | the MCP page | Tasks, Settings, and any page the activity bar opens in place of the workspace |

   A view that looks like none of them is mocked up first and gets an ADR of its own before its
   look changes.
2. **An object tab is one panel** below the tab strip, with ADR-099's `--radius-panel` and 6px
   around it. When its content is a result grid (table data, a result in its own window) it is
   the raised panel ADR-099 gives the results (`--line-strong`, `--shadow-panel`, the grid's
   header surface, row numbers and column separators); otherwise (a structure form, the ER
   diagram) it has a `--line` border and no shadow. Its bars are rows of the panel divided by a
   1px `--line`, not boxes of their own, in this order:
   - the object bar: what is shown (the connection's logo, name, schema and object) and the
     tab's tools (Refresh, Export…), where "Where actions live" puts them;
   - the table data bar: WHERE and ORDER BY as fields labeled inside in `--text-xs` uppercase,
     then Apply;
   - the row edit bar, on the editor's quieter surface (`--editor-bg`): row operations (Add row,
     Duplicate, Delete) at the left, Undo and Redo, then at the right the pending count as an
     amber badge ("1 pending change"), Discard and Save changes (primary). It is drawn only when
     the core says the rows can be edited (ADR-099, point 8);
   - the grid: a primary key column's header shows a key icon and a foreign key's a link icon
     (also on its cells, as the link to the referenced row); a cell with a pending edit is filled
     with `--grid-edited`;
   - the status line: the pages (first, previous, "Rows 1–500 of 12,480", next, last) at the
     left, and at the right how the rows can be edited and the time.
3. **An empty state is a centered column** in the region it fills (a `--line` panel without
   shadow in the workspace, the bare region in a side panel). On the welcome screen it is about
   520px wide: the title in `--text-2xl`, one sentence, the actions at `--control-lg` with New
   query primary and its shortcut inside the button, the recent items as one bordered list with
   rows divided by `--line` (logo, name, detail, the type badge as ADR-029 says, when), and one
   muted line of shortcuts. Every other empty state keeps the guidelines' `.empty`: what is
   missing and how to get it, one sentence, at most one action. No illustrations.
4. **A dialog has a header, a body and a footer.** It keeps `--radius-lg`, `--shadow-dialog` and
   `--backdrop`, and 560px for a short form. The header holds the title in `--text-lg`, one
   muted sentence under it and the close button. The body groups its fields by spacing, with a
   1px `--line` between groups and no boxes or fieldsets; a choice among a few exclusive options
   (an export's format) is the same segmented control as the result tabs. The footer is a bar on
   the quieter surface under a `--line`: a secondary path at the left as a text button ("Save as
   task…", ADR-089), then Cancel and the action at the right, as the guidelines' confirmations
   say.
5. **A full page has a header and panels.** It fills the space beside the activity bar, without
   the explorer, with 24px of padding at the top and 32px at the sides. The header holds the
   title in `--text-xl`, one sentence of what the page is for, and at the right the page's
   state when it has one (the MCP server's "Running on stdio" as a status chip with its dot).
   The page's sections are a segmented control under the header, not underlined tabs; Settings
   keeps its list of sections at the left, selected with ADR-099's soft fill. A banner is a
   soft fill (`--warning-soft` for a risk, as the MCP production warning) with its icon, its
   sentence and its action as a text button, at `--radius-panel`. The content is in `--line`
   panels without shadow: each with a 40px header (its title, and one action at the right),
   lists divided by `--line`, at most two buttons of its own per row as the guidelines say.
6. **The guidelines and the smoke test change with the code.** As ADR-099, point 9, says: each
   archetype is built in its own pull requests, each one updating `docs/ui-guidelines.md` for
   what it changes, defining any new token in both themes and keeping `contrast.test.mjs`
   passing. The Windows smoke test's screenshots of the changed views are part of checking them.

## Not decided here
- **A switch between a table's Data, Structure and DDL inside one tab.** The table data mockup
  draws one; today each opens as its own tab. Whether they become views of one tab changes how
  tabs open and close, not only how they look, and is its own item.
- **The content of each page.** The MCP page's mockup shows a list of clients with Install and
  Remove and a block of configuration to copy; what the page offers stays as the MCP's ADRs
  decide. This ADR decides its shape only.

## Alternatives
- **Mock up every view before building.** The most exact, but about fifty screens of drawings
  that would go stale as soon as the first archetype was built and adjusted.
- **No archetypes: apply ADR-099's tokens and let each view follow.** Faster, but the tokens
  alone do not say where an edit bar goes or how a page is laid out, and each view would answer
  differently.
- **Every view as a raised panel.** Tried on the MCP page: with several shadows on one page none
  of them stands out, and ADR-099 keeps the one workspace shadow for results.

## Revisit if
A view in the table above turns out not to fit its archetype once built, or the object tab's
stacked bars (object, filter, edit) leave too few rows of the grid at 1280×800 at the normal
interface size.
