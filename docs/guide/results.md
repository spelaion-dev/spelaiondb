# Working with results

## Select and copy

Select cells by clicking and dragging, with Shift and the arrow keys, by clicking row numbers
(whole rows) or with Ctrl+A.

- **Ctrl+C** copies the selection as tab-separated text, ready for a spreadsheet;
  **Ctrl+Shift+C** adds the column names.
- The right-click menu also copies as CSV, JSON, a single SQL `INSERT`, a Markdown table or an SQL
  `IN` list (`(1, 2, 3)`).
- Up to 100,000 rows can be copied at once.

## Export

**Export ▾** writes the whole result to a CSV (which Excel opens with its accents), TSV, JSON,
SQL `INSERT` or Markdown file. It works with millions of rows, and a cancelled export leaves no
half-written file. To run the same export again later, save it as a [task](tasks.md).

## Arrange the columns

- Drag the edge of a column header to resize it; double-click the edge to fit it to its values.
- A header's right-click menu hides the column or freezes the first column; **Columns…** chooses
  which columns are shown.
- **Ctrl+Shift+J** jumps to a column by name.

Running the query again or refreshing keeps the widths, hidden columns and frozen column; a
result with other columns starts afresh.

## Sort and filter

- **Click a column header** to sort the loaded rows ascending, then descending, then back to the
  server's order. Numbers sort by value, dates by date, and NULLs go last.
- **Filter rows**, above the grid, keeps the rows where some cell contains the text, ignoring
  case. The status line shows how many are left ("15 of 50,000 rows"); **Esc** clears it.
- **Filter ▸**, in a cell's right-click menu, keeps the rows whose column is `=`, `<>`, `>` or `<`
  that cell's value, is `LIKE` it, or `IS NULL`. **Custom filter…** picks any column, operator
  and value. Filters add up, show above the grid with a × each, and **Reset filters** removes
  them all.

Sorting and filtering work on the rows already loaded, so they also work where a `WHERE` cannot
go, such as `SHOW FULL PROCESSLIST`. Copies and exports follow the order and the filters.

## The side panel

**Enter**, a double-click or the panel button at the right edge of the grid opens the side panel
on the active cell. **Esc** or the same button closes it; the arrow keys keep moving through
cells while it is open. Its tabs:

| Tab | Shows |
| --- | --- |
| **Cell** | The full value: JSON pretty-printed, binary as a hex dump, long text with its line breaks, images and maps. Copy it, wrap it or save it to a file. |
| **Row** | Every column of the active row, one under the other. |
| **References** | In a table data tab, the rows the active row points to and the rows that point to it. |
| **Numbers** | The count, sum and more of the selection. |
| **Groups** | The rows counted by the columns you choose. Drag a header onto it, or choose **Group by this column**. |
