# ADR-102: Three open points of the compact workspace keep what the app does

- **Status:** Accepted
- **Date:** 2026-12-04 (Paco chose each answer after SDB-581, SDB-583 and SDB-584 were built)
- **Amends:** ADR-100, point 1 (Settings in the table of archetypes) and point 4 (the dialog
  footer's surface); settles ADR-100's first "Not decided here"
- **Builds on:** ADR-100 (four archetypes of the compact workspace), ADR-099 (compact panels),
  ADR-046 (a table's structure), ADR-062 (shared design tokens)
- **Decides:** SDB-585, SDB-606, SDB-608

## Context
Building ADR-100's archetypes left three questions that the mockups answered one way and the
app another:

- **One tab for a table's Data, Structure and DDL (SDB-585).** The table data mockup drew a
  Data / Structure / DDL switch inside one tab. Today each opens as a tab of its own, and
  ADR-100 left it open because it changes how tabs open, close, restore and split, not only how
  they look.
- **The dialog footer's surface (SDB-606).** ADR-100 puts the footer on "the quieter surface",
  and `DialogFooter` uses `--editor-bg`. In both themes that token is the same color as
  `--panel`, the dialog's own surface, so the footer is set apart only by the `--line` above it.
- **Settings (SDB-608).** ADR-100's table lists Settings as a full page, but the same ADR keeps
  wizard-sized modals at their size, and Settings is one: it opens over the workspace and closes
  with Escape or Ctrl+W. SDB-584 gave it the page's padding and title and left it a modal.

## Decision
1. **A table's Data, Structure and DDL stay tabs of their own.** The object tab archetype has
   no view switch. Opening a table's data or structure from the explorer, the palette or a link
   keeps opening its own tab, as today.
2. **The dialog footer is set apart by its line.** It stays on `--editor-bg` under a `--line`;
   no token of its own is added. While `--editor-bg` equals `--panel`, the line alone draws it,
   and that is enough. If the editor's surface ever changes, the footer follows it.
3. **Settings stays a wizard-sized modal**, with the full page's section list, title and
   padding inside it. In ADR-100's table, the full page archetype is followed by Tasks and any
   page the activity bar opens in place of the workspace, not by Settings; Settings follows the
   dialog row, as the other wizard-sized modals do.

## Alternatives
- **One tab with three views.** Fewer tabs for one table, as the mockup drew, but every path
  that opens a table's data or structure, the restored and split tabs, and their smoke steps
  would change for a shape the archetype does not need.
- **A footer surface token.** A slightly quieter fill would mark the footer more clearly, but
  it is one more token to define in both themes and keep at contrast, for a difference the line
  already shows.
- **Settings as a full page.** It would match the MCP page and Tasks, but it changes how
  Settings opens and closes (Escape, Ctrl+W, the commands that open it) and many smoke steps.

## Revisit if
People ask to switch between a table's data and structure without a second tab, a dialog's
footer is missed against its body in either theme, or Settings grows content that needs the
whole window.
