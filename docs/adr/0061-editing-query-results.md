# ADR-061: Editing plain single-table query results

- **Status:** Accepted (implemented; point 2 amended by ADR-107: columns and a wildcard may be
  qualified by the table's alias or name)
- **Date:** 2026-11-20
- **Supersedes:** the restriction to table data tabs in [ADR-014](0014-editing-table-data.md)
- **Builds on:** [ADR-029](0029-connection-types.md), [ADR-031](0031-transactions.md),
  [ADR-044](0044-pending-edits-in-the-core.md) and [ADR-053](0053-read-only-connections-refuse-writes.md)

## Context

A plain `SELECT` of a single table can show the same rows and key columns as a table data tab.
The desktop already lets users edit those rows from the editor grid. SDB-41 records the rules
the implementation uses to decide which results qualify and which rows an edit refers to.

## Decision

1. **The core decides which query results qualify.** After a run with a single result finishes,
   the desktop asks the core to match that result to a table once, for both editing and following
   foreign keys. Editing also requires a writable connection and session. The core supports query
   result editing for the PostgreSQL, MySQL (including MariaDB), SQL Server, SQLite and DuckDB
   dialects.
2. **One plain `SELECT` projects columns from one table.** `editable_query_source` accepts `*`
   without modifiers or a list of direct, unqualified column names. The query can still
   filter, order or limit the rows. Joins, derived tables, common table expressions,
   set operations, grouping, `DISTINCT`, projected expressions and column aliases leave a
   result read-only. The source name has at most a schema qualifier.
3. **The table and key come from the catalog.** The core requires a single matching table or
   partitioned table. For unqualified names, PostgreSQL and SQL Server use the server's name
   resolution, MySQL and MariaDB use the current database, and SQLite and DuckDB require a
   unique catalog match. If PostgreSQL resolves an unqualified name to a temporary table,
   the result stays read-only. DuckDB refuses qualified names and unqualified names shared
   by a temporary table or view. The result must contain every primary key column, with
   each returned column present in the table and appearing only once. Views and keyless
   tables stay read-only. Using all values of a keyless row to match it could affect several rows.
4. **The stored result belongs to the session and database that read it (SDB-137).**
   `ResultSource` records the core's session ID and database context. The core checks this
   provenance when deciding editability and when generating statements for pending edits or
   a file loaded into a cell. A different connection or a reconnect gives the tab a new session
   ID. When a result's database context cannot be established, its source is unknown and the
   result is read-only. Table name resolution still uses the session and catalog at the time
   of the eligibility check.

   **The stored result keeps the table it was matched to (SDB-433).** The first time the core
   finds a result editable, it records the table's qualified name and the engine's identity
   for it in the stored result (`ResultTable`): the `oid` on PostgreSQL, `object_id` and
   `create_date` on SQL Server, `table_oid` in the current database on DuckDB, the schema's
   `schema_version` on SQLite and `CREATE_TIME` on MySQL and MariaDB. A later eligibility check
   never moves the result to another table. Before previewing or applying edits, or loading a
   file into a cell, `result_edit_table` refuses a table name other than the recorded one and
   reads the identity again: a table that was dropped, replaced or cannot be identified
   refuses the edit until the query runs again. Where the engine gives no identity, the result
   stays read-only. Two limits are accepted: SQLite's `schema_version` moves on any schema
   change in that database, so an unrelated `CREATE INDEX` also asks for the query again; and
   MySQL and MariaDB expose no table id without the `PROCESS` privilege, so a table dropped and
   created again in the same second as the original, with the read in between, is not told
   apart. The identity is read when the eligibility check runs, which the desktop asks for as
   soon as the run finishes.

   **Table data pages are bound by the core too (SDB-440).** When the core writes a table data
   page's SELECT (`table_page_sql_by_key`, or `table_rows_sql_by_key` for every row), the
   session records that statement with its table and identity. A run that sends exactly that
   statement binds the results it creates to that table. On an engine that keeps no identity
   for a table, the name alone is recorded. A name that holds no single table, such as a view,
   or whose identity cannot be read, is not recorded, so its page stays read-only.
   `result_edit_table` refuses every result the core has not bound, so a page cannot name a
   table for rows the core did not read from it.
5. **Positions refer to the view the user edited (SDB-138).** Pending edits belong to the stored
   result. While they are pending, the core refuses changes to its sort, text filter or column
   filters, including removing a filter. Appending a page is allowed when it preserves the
   positions of existing rows. `edit_statements` takes UPDATE and DELETE keys from the stored
   typed values at those positions.
6. **Changes follow the table data editing flow.** The core generates statements against the
   qualified table and reads its primary key from the catalog again. The read-only check and
   any required data-change confirmation apply before writing. ADR-014 and ADR-031 govern the
   edit transaction and the affected-row checks. After Apply, the desktop reruns the query to
   refresh that result.

## Verification

- [Query eligibility tests](../../crates/spelaion-core/tests/session_sqlite.rs) check a plain
  projection, missing keys, duplicate result columns, views, joins and ambiguous names.
- [Edit provenance tests](../../crates/spelaion-core/tests/edit_source.rs) cover different
  sessions and database changes, and that edits stop once the table is dropped or replaced
  (SDB-433). They also check that a table data page is bound to its table and stops once the
  table is replaced, and that an unbound query result is refused even when it names its table
  (SDB-440). [Pending edit tests](../../crates/spelaion-core/src/pending.rs)
  cover filter and sort changes and the append of a page without moving edited rows.
- The [desktop smoke test](../../apps/desktop/e2e/smoke.mjs) edits a simple query result and
  checks that a join's result stays read-only.

## Revisit if

Users need to edit results from joins or views and the core can establish a single writable
target with a complete, unambiguous key for each row.
