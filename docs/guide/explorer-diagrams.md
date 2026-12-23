# ER diagrams

An ER diagram draws tables, their columns and the foreign keys between them. Right-click in the
[schema explorer](explorer.md) and choose:

- **ER diagram** on a schema: every table in it;
- **ER diagram of related tables** on a table: that table and the ones its keys join it to;
- **ER diagram of 3 tables** with several tables selected: those.

Above the diagram, choose to show **All columns**, **Keys only** or **Names only**, with their
**Types** and **Comments** or without. **Export** writes it as a PNG or SVG image, Mermaid or DBML.

## Look around

Drag the background to move the view, and turn the wheel to zoom. Click a table to light up its
relations; **Ctrl+click** adds another to the selection. Right-click a table to open its data or its
structure, or to draw a diagram of that table and the ones around it.

## Arrange it and save it

Drag a table to move it: its relations follow. **Add note** writes a note on the diagram, and
**Group…**, in a table's menu, puts a named frame around the selected tables. Double-click a note
or a group's frame to edit it.

**Save** (or **Ctrl+S**) keeps the diagram on this computer under a name. The command palette
(**Ctrl+Shift+P**) opens it again, with new tables marked and the ones no longer in the database
shown as such. **Lay out again**, in the menu beside **Save**, undoes what you moved.

## With the keyboard

Press **Tab** until the diagram has a border of its own, then:

| Keys | Action |
| --- | --- |
| **PageDown**, **PageUp** | Go to the next or the previous table, note or group. A ring marks it, and a screen reader says its name. **Home** and **End** go to the first and the last. |
| **Shift+PageDown**, **Shift+PageUp** | Go to it and keep the tables already selected. |
| Arrows | Move it, with the other selected tables. With **Shift**, in bigger steps. |
| **Shift+F10** or the Menu key | Open its menu. |
| **Enter** | Edit it, when it is a note or a group. |
| **Escape** | Let it go. The arrows then move the view. |
| **+**, **-**, **0**, **1** | Zoom in, zoom out, fit the whole diagram, actual size. |
