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

## Topics

The rest is split into topic files under `docs/ui/`, so that pull requests rarely edit the same
one. Read the ones your change touches, and always the verification steps. Search them all with
`rg -in 'search term' docs/ui docs/ui-guidelines.md`. A rule goes in the file of its topic; a
file past about 300 lines is split.

| File | Sections |
|---|---|
| [`look.md`](ui/look.md) | Tokens: Spacing, Type, Color, Shape, depth and size, Icons, Motion |
| [`components.md`](ui/components.md) | Components |
| [`workspace.md`](ui/workspace.md) | Workspace and data |
| [`actions.md`](ui/actions.md) | Where actions live, Shortcuts (the shortcut map) |
| [`dialogs-and-states.md`](ui/dialogs-and-states.md) | Dialogs and confirmations; Errors, empty and disabled states; Long operations |
| [`layout-icon-verification.md`](ui/layout-icon-verification.md) | Layout, keyboard and language; App icon; Verification |
