# ADR-107: A query result's columns may be qualified by its table's alias or name

- **Status:** Accepted (implemented in SDB-630)
- **Date:** 2026-12-08 (Pablo reported that a filtered SELECT could not be edited, only
  `SELECT *`)
- **Amends:** ADR-061, point 2 ("a list of direct, unqualified column names")
- **Builds on:** ADR-061 (editing plain single-table query results)
- **Decides:** SDB-630

## Context

ADR-061, point 2, lets a query result be edited when its `SELECT` projects `*` or a list of
direct, unqualified column names from one table. A query written with an alias names its
columns through it: `SELECT c.id, c.name FROM customers c WHERE c.country = 'ES'` or
`SELECT c.* FROM customers c`. Those results stayed read-only, which users took for "a
filtered result cannot be edited". With one table in `FROM`, `c.name` names the same column as
`name`; DBeaver edits such results.

## Decision

1. **A column or wildcard may be qualified by the one table in `FROM`.** When the table has an
   alias, the qualifier is that alias (the engines refuse the table's name then). Otherwise it
   is the end of the table's name as the query writes it: `customers.name`, or
   `shop.customers.name` for `FROM shop.customers`. A qualified wildcard (`c.*`) counts as `*`
   and, like it, stands alone in the projection.
2. **Any other qualifier leaves the result read-only:** another alias or table, a qualifier
   with more parts than the table's name in the query (`shop.customers.id` for
   `FROM customers`: it is not certain to be the same table), and a quoted qualifier that
   differs from a quoted alias. Unquoted names compare without ASCII case, as the engines fold
   or ignore it.
3. **An alias that renames the table's columns** (`FROM customers c(a, b)`) leaves the result
   read-only, qualified or not: its result columns no longer carry the table's names.
4. **Everything else in ADR-061 holds.** The primary key must be in the result and no column
   may appear twice (`c.id, id` is a column twice); expressions, column aliases, joins, common
   table expressions, `DISTINCT` and grouping stay read-only. A result without its key says
   so through `ReadOnlyReason::KeyNotInResult`, whose wording tells the user to add the key's
   columns.

## Verification

- `editable_query_source`'s unit tests (`crates/spelaion-core/src/edit.rs`) cover the
  qualifiers accepted and refused.
- [Query eligibility tests](../../crates/spelaion-core/tests/session_sqlite.rs) and
  [edit provenance tests](../../crates/spelaion-core/tests/edit_source.rs) edit and add a row
  to an aliased result on PostgreSQL, MySQL, MariaDB, SQL Server, SQLite and DuckDB.
- The desktop smoke test's "editing a simple query result" step also edits an aliased query.

## Revisit if

A qualifier that names the table through its database or a longer path than the query's
`FROM` turns out to be common: the core could compare it with the table it resolved from the
catalog instead of with the query's text.
