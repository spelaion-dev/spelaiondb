# SQL notebooks

A notebook keeps an investigation together: Markdown text with your reasoning, and named SQL
cells between it, run on one connection. It is a Markdown file (`.md`), so GitHub and any editor
show it as a document and a diff shows the SQL and the text that changed (ADR-087).

**New notebook** is in the file menu and the command palette; **Open…** (**Ctrl+O**) opens a
notebook's `.md` file, and **Ctrl+S** saves it like a `.sql` file. Opening a notebook never
connects or runs anything: a cell runs only when you run it.

## Cells

- **Run a SQL cell** with **Ctrl+Enter** in it, or its Run button. **Run all** runs every SQL
  cell from the top and stops at the first one that fails, is cancelled or whose confirmation
  you decline, then sums up what ran.
- **A cell can use another's result:** write `{{name}}` where a table name goes. The other
  cell's query runs again inside this one, as a CTE, so it reads today's rows, not the ones
  shown above it. Only a cell holding exactly one query can be used this way.
- **Show the SQL that runs** (the cell's menu) shows the statement as it will run, with its
  values written in and the cells it uses as CTEs.
- Each cell shows its results below it, as a grid or a chart. Results are never written into the
  notebook file; **Export as HTML…** writes them to a file of their own when you want to share
  them.

## The database and the schema

The notebook's connection row has the same selectors as a query tab: the database on MySQL,
MariaDB, SQL Server and PostgreSQL (see [Choosing the database of a tab](editor-databases.md)),
and the schema on PostgreSQL and DuckDB, which sets where cells find unqualified names. Every
cell runs on the database and schema chosen there. Choosing another database never runs a cell
again, and the pages of the results on screen can no longer be fetched.

The notebook file keeps neither: a notebook opened from its file starts on its connection's own
database and schema. A notebook tab kept across a restart comes back on its database, as a query
tab does.

## Variables and parameters

SQL cells take `${name}` variables and `:name` placeholders as a query tab does (see
[Running SQL](editor.md#use-placeholders) and
[Variables and included files in scripts](editor-scripts.md)):

```sql
select * from ${schema}.orders where placed_at >= :since
```

- **A `${name}` without a value is asked for** the first time and kept for the notebook tab;
  **Variables…** in the notebook's tools shows and changes the tab's values and the ones saved
  for the connection. The tab's value wins over the connection's.
- **A `:name` placeholder is asked for on every run**, with its last value offered again.
- Values go into each cell the run brings along: a cell that uses `{{other}}` asks for the
  values of `other` too. The cells used this way must still be exactly one query once their
  values are written in, and a value can never add a `{{name}}` of its own.
- **The notebook file never keeps a value**, as a `.sql` file does not: share a notebook without
  sharing what you typed into it. The values are forgotten when the tab closes, except the
  variables saved for the connection.
- `@set`, `@echo` and `@include` lines are for scripts in query tabs, not for cells.

## Large results

A cell whose query is a plain `SELECT` of one table with a primary key shows its first page and
pages the rest exactly like a query tab: **Count**, the next and previous pages, a page number,
**Go to row** (**Ctrl+G**) and **Load every row**, each page read after the last row shown, by its
key (see [Working with results](results.md)). Any other query shows the rows it returns, as
before. Changing the rows per page or sorting by a header reads the cell's query again from its
first page, without asking for its values again.
