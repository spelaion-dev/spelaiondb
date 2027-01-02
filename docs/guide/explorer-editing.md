# Editing data in a table

In a table data tab of a table with a primary key, double-click a cell (or press **F2**) to
change it. Tables without a primary key are read-only.

| Action | How |
| --- | --- |
| Change a cell | Double-click it, or **F2** |
| Set `NULL` | Right-click → **Set NULL** |
| Delete a row | Right-click → **Delete row**, or **Del** |
| Undo a change | Right-click → **Revert changes** |
| Add a row | **Add row** opens a form; empty fields take the column default |

## Apply or discard

Changes stay pending, drawn in the grid (edited cells highlighted, deleted rows struck through),
until **Save changes** or **Discard**. Paging and filtering wait meanwhile.

If the connection is lost before you save, the changes stay on screen, but they can no longer be
saved: SpelaionDB only changes rows that the same connection read. Note down what you need, press
**Discard** and load the rows again.

- SpelaionDB writes the `UPDATE` and `DELETE` statements by primary key (read from the
  database, with the key values of the loaded rows) and the `INSERT`s, and checks each typed
  value against its column type.
- Everything is applied in one transaction: if a statement does not affect exactly one row (the
  row changed or vanished meanwhile), nothing is applied.
- Production connections show the statements for confirmation first, and read-only connections
  refuse.

## Pick a value instead of typing it

The cell panel (**Enter**) offers what the database says the column allows:

- **Dates and times:** a date, a time, the fraction of a second the column keeps and, for a
  column with a time zone, the offset you picked it in (it is saved in UTC, as the grid shows
  it). **Now** (or **Today**) fills in this moment.
- **Allowed values:** the values of a PostgreSQL, MySQL, MariaDB or DuckDB enum, the values of a
  MySQL or MariaDB `SET` (any of them at once), or the list of a `CHECK (column IN (…))`.
- **Foreign keys:** a search of the referenced table, 50 rows at a time with **Next** and
  **Previous**, matching its key and a few of its text columns. Click a row to write its key. It
  never loads the whole table.

What is picked becomes the cell's pending change, written as the grid will show it once saved,
and is applied with the others.
