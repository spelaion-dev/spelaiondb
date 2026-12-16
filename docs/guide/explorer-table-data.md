# Opening table data and generating SQL

## Open a table's data

Double-click a table or view (or **View rows**) to open its **table data tab**:

- pages of 100 to 5,000 rows, moved with ◀ ▶;
- a `WHERE` and an `ORDER BY` you type;
- header clicks that sort in the server;
- **Count** for the exact number of matching rows.

SpelaionDB writes `SELECT * … LIMIT n OFFSET m` and checks it is still one plain `SELECT` of
that table, so nothing typed in the filter can run another statement or load the whole table.

**Open as SQL** puts `SELECT * … LIMIT 100` in a new SQL tab instead. To change the rows in the
tab, see [Editing data in a table](explorer-editing.md).

## Generate SQL for a table or view

Right-click a table or view and choose what to generate. Nothing runs until you replace the
placeholders and run it. SpelaionDB writes each statement with the engine's quoting and `:name`
placeholders for the values.

| Choose | You get |
| --- | --- |
| `SELECT` | every column |
| `SELECT … WHERE key =` / `WHERE key IN` | one row / several rows (tables) |
| `INSERT` | an insert of every column |
| Upsert | `INSERT … ON CONFLICT … DO UPDATE` (PostgreSQL, SQLite, DuckDB) or `ON DUPLICATE KEY UPDATE` (MySQL, MariaDB) |
| `MERGE` | PostgreSQL, SQL Server and DuckDB |
| `UPDATE`, `DELETE` | by key |
| `UPDATE … FROM`, `DELETE … USING` | with a source of `:values` (`SELECT :id AS id, …`), to replace by a real table. SQLite has no `DELETE … USING`. |

The key is the primary key; without one, a unique key (one whose columns cannot be NULL
first); without either, every column, and the SQL says so.

**Ctrl+click** several tables or views: their menu then generates a `JOIN` (`FROM a, b WHERE …`)
or an `INNER JOIN` of them on the foreign keys between them.

A procedure's menu has **Generate CALL**: its input parameters as `:name` placeholders, and its
output ones collected (`NULL` in PostgreSQL's `CALL`, `@variables` in MySQL and MariaDB,
`DECLARE … OUTPUT` in SQL Server) and shown after the call.

## Read the definition of an object

- **Generate DDL** in the right-click menu of a table or view opens its `CREATE` statement: the
  engine's own text where it keeps one (MySQL, MariaDB, SQLite, DuckDB), composed from the
  catalog for PostgreSQL and SQL Server, with constraints, indexes and comments.
- Double-click a function, trigger, sequence or type (or **Generate DDL** in its menu) to open
  its `CREATE` statement in a new tab. Nothing runs.
